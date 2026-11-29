import hashlib
import hmac
import json
import os
import subprocess
import sys
import unittest
from pathlib import Path

from aiohttp.test_utils import AioHTTPTestCase
from omochi_ui import A2uiSnapshot
from omochi_webhook.inbox import HISTORY_LIMIT, Notification, build_inbox, grafana_alert
from omochi_webhook.server import MAX_BODY, receiver

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


class StandaloneStreamTests(unittest.TestCase):
    def test_stdio_command_writes_only_a2ui_server_messages(self):
        result = subprocess.run(
            [sys.executable, "-m", "omochi_webhook.server", "--stdio", "--port", "0"],
            env={
                **os.environ,
                "GITHUB_WEBHOOK_SECRET": "test",
                "GRAFANA_WEBHOOK_TOKEN": "test",
            },
            input=b"",
            capture_output=True,
            check=True,
            timeout=10,
        )
        messages = [json.loads(line) for line in result.stdout.splitlines()]
        self.assertEqual(messages[0]["createSurface"]["surfaceId"], "main")
        snapshot = A2uiSnapshot()
        for message in messages:
            snapshot.apply(message)


class WebhookTests(AioHTTPTestCase):
    async def get_application(self):
        self.runtime = build_inbox()
        return receiver(self.runtime, b"github-test", b"grafana-test")

    async def post_github(self, raw, **headers):
        signature = hmac.new(b"github-test", raw, hashlib.sha256).hexdigest()
        return await self.client.post(
            "/github",
            data=raw,
            headers={
                "X-GitHub-Event": "push",
                "X-Hub-Signature-256": "sha256=" + signature,
                **headers,
            },
        )

    async def test_push_with_empty_commit_message(self):
        push = json.loads((EXAMPLES / "github.json").read_bytes())
        push["commits"][0]["message"] = ""
        response = await self.post_github(json.dumps(push).encode())
        self.assertEqual(response.status, 202)
        receipt = self.runtime.state.history[0]
        self.assertEqual(receipt.notification.details[0], push["commits"][0]["id"][:12])

    async def test_authenticated_deliveries(self):
        raw = (EXAMPLES / "github.json").read_bytes()
        self.assertEqual((await self.post_github(raw)).status, 202)
        data = json.loads((EXAMPLES / "grafana.json").read_bytes())
        for status in ("firing", "resolved"):
            data["status"] = status
            response = await self.client.post(
                "/grafana", json=data, headers={"Authorization": "Bearer grafana-test"}
            )
            self.assertEqual(response.status, 202)
        history = self.runtime.state.history
        self.assertEqual(len(history), 3)
        self.assertIn("resolved", history[0].notification.headline)
        self.assertIn("firing", history[1].notification.headline)
        self.assertIn("zone = west", history[1].notification.details)
        self.assertIn("Fridge back in range", history[1].notification.details)
        self.assertIn("refs/heads/main", history[2].notification.headline)
        self.assertIn("Add soup recipe", history[2].notification.details[0])
        self.assertTrue(history[2].notification.compare_url.startswith("https://"))

    async def test_failures_leave_history_empty(self):
        raw = (EXAMPLES / "github.json").read_bytes()
        self.assertEqual(
            (await self.post_github(raw, **{"X-Hub-Signature-256": "wrong"})).status,
            401,
        )
        self.assertEqual((await self.post_github(b" " * (MAX_BODY + 1))).status, 413)
        self.assertEqual(
            (await self.post_github(raw, **{"X-GitHub-Event": "ping"})).status, 400
        )
        self.assertEqual((await self.post_github(b"{}")).status, 400)
        self.assertEqual((await self.client.post("/grafana", json={})).status, 401)
        self.assertEqual(len(self.runtime.state.history), 0)

    async def test_eviction_does_not_retarget_stale_action(self):
        note = grafana_alert(json.loads((EXAMPLES / "grafana.json").read_bytes()))
        inbox = self.runtime.state
        for _ in range(HISTORY_LIMIT + 1):
            inbox.add(note)
        await self.runtime.invoke("select", 1)
        self.assertIsNone(inbox.selected)
        self.assertEqual(len(inbox.history), HISTORY_LIMIT)

    async def test_eviction_purges_replay_as_well_as_history(self):
        snapshot = A2uiSnapshot()
        inbox = self.runtime.state
        inbox.add(
            Notification("GitHub", "expired title", "1 commit", ("expired detail",))
        )
        inbox.selected = 1
        for message in self.runtime.render():
            snapshot.apply(message)
        for _ in range(HISTORY_LIMIT):
            inbox.add(Notification("Grafana", "current", "1 alert", ()))
        for message in self.runtime.render():
            snapshot.apply(message)
        replay = json.dumps(snapshot.messages())
        self.assertNotIn("expired", replay)
        self.assertIn("current", replay)


if __name__ == "__main__":
    unittest.main()
