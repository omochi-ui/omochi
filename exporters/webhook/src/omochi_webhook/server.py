import argparse
import asyncio
import hashlib
import hmac
import json
import os

from aiohttp import web
from omochi_ui import LocalServerTransport, StdioTransport

from .inbox import build_inbox, github_push, grafana_alert

MAX_BODY = 64 * 1024


class InboxStdioTransport(StdioTransport):
    """The standalone inbox exports A2UI only and has no media resources."""

    async def send(self, message):
        if message.get("omochi") != "resources/1":
            await super().send(message)


def receiver(runtime, github_secret: bytes, grafana_token: bytes):
    if not github_secret or not grafana_token:
        raise ValueError("both webhook credentials are required")
    app = web.Application(
        client_max_size=MAX_BODY + 1, handler_args={"auto_decompress": False}
    )

    async def receive(request):
        if request.headers.get("Content-Encoding", "identity").lower() != "identity":
            raise web.HTTPUnsupportedMediaType()
        if request.content_length is not None and request.content_length > MAX_BODY:
            raise web.HTTPRequestEntityTooLarge(
                max_size=MAX_BODY, actual_size=request.content_length
            )
        github = request.path == "/github"
        if not github:
            supplied = request.headers.get("Authorization", "").encode()
            if not hmac.compare_digest(b"Bearer " + grafana_token, supplied):
                raise web.HTTPUnauthorized()
        raw = await request.read()
        if len(raw) > MAX_BODY:
            raise web.HTTPRequestEntityTooLarge(max_size=MAX_BODY, actual_size=len(raw))
        if github:
            expected = (
                b"sha256="
                + hmac.new(github_secret, raw, hashlib.sha256).hexdigest().encode()
            )
            if not hmac.compare_digest(
                expected, request.headers.get("X-Hub-Signature-256", "").encode()
            ):
                raise web.HTTPUnauthorized()
            if request.headers.get("X-GitHub-Event") != "push":
                raise web.HTTPBadRequest(text="expected a push event")
        try:
            data = json.loads(raw)
            if not isinstance(data, dict):
                raise TypeError("expected notification object")
            notification = github_push(data) if github else grafana_alert(data)
        except (ValueError, KeyError, TypeError, RecursionError):
            raise web.HTTPBadRequest(text="invalid notification") from None
        await runtime.update(lambda inbox: inbox.add(notification))
        return web.Response(status=202)

    app.router.add_post("/github", receive)
    app.router.add_post("/grafana", receive)
    return app


async def serve(args, github_secret, grafana_token):
    runtime = build_inbox()
    transport = (
        InboxStdioTransport()
        if args.stdio
        else LocalServerTransport(args.service_id, name="Webhook inbox")
    )
    runner = web.AppRunner(receiver(runtime, github_secret, grafana_token))
    await runner.setup()
    try:
        await web.TCPSite(runner, args.host, args.port).start()
        await runtime.start(transport)
    finally:
        await runner.cleanup()


def main():
    parser = argparse.ArgumentParser(
        description="Publish a GitHub/Grafana webhook inbox"
    )
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--service-id", default="webhook-inbox")
    parser.add_argument(
        "--stdio", action="store_true", help="A2UI JSONL for a standalone renderer"
    )
    args = parser.parse_args()
    credentials = [
        os.environ.get(key, "").encode()
        for key in ("GITHUB_WEBHOOK_SECRET", "GRAFANA_WEBHOOK_TOKEN")
    ]
    if not all(credentials):
        parser.error("set GITHUB_WEBHOOK_SECRET and GRAFANA_WEBHOOK_TOKEN")
    try:
        asyncio.run(serve(args, *credentials))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
