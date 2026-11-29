from __future__ import annotations

import asyncio
import json
import sys
from abc import ABC, abstractmethod
from collections.abc import AsyncIterator, Awaitable, Callable
from contextlib import aclosing
from typing import Any

from .receive_queue import ReceiveQueue, ReceiveQueueOverflowError
from .resources import is_resource
from .snapshot import validate_message_surface_id

# Matches the native stdio LinesCodec limit: UTF-8 bytes before the LF delimiter.
MAX_FRAME_BYTES = 4 * 1024 * 1024


async def resource_messages(transport, source):
    queue = ReceiveQueue()
    source = aiter(source)

    async def pump():
        try:
            async for message in source:
                if transport.resources and is_resource(message):
                    if message.get("kind") == "request":
                        await transport.send(transport.resources.respond(message))
                else:
                    queue.put_nowait(message)
        except Exception as error:  # noqa: BLE001 - forward source failures to the consumer.
            queue.finish(error, discard=isinstance(error, ReceiveQueueOverflowError))
        finally:
            queue.finish()
            close = getattr(source, "aclose", None)
            if close is not None:
                await close()

    task = asyncio.create_task(pump())
    try:
        while (message := await queue.get()) is not None:
            yield message
    finally:
        queue.finish(discard=True)
        task.cancel()
        await asyncio.gather(task, return_exceptions=True)


class Transport(ABC):
    resources = None

    def __init__(self):
        self.capabilities: set[str] = set()

    @abstractmethod
    async def send(self, message: dict[str, Any]) -> None: ...

    @abstractmethod
    def receive(self) -> AsyncIterator[dict[str, Any]]: ...

    async def stop_receiving(self) -> None:
        """Runtime lifecycle hook for transports that own a listener."""


class StdioTransport(Transport):
    """Newline-delimited JSON over stdin/stdout."""

    def __init__(self, *, capabilities: set[str] | None = None):
        self.capabilities = capabilities or set()

    async def send(self, message: dict[str, Any]) -> None:
        validate_message_surface_id(message)
        line = json.dumps(message, separators=(",", ":"), ensure_ascii=False)
        # A JSONL write is small and stdout's text wrapper is not reliably safe
        # to drive from multiple executor threads while stdin is also blocked.
        self._write(line)

    @staticmethod
    def _write(line: str) -> None:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()

    async def receive(self) -> AsyncIterator[dict[str, Any]]:
        async with aclosing(resource_messages(self, self._receive())) as messages:
            async for message in messages:
                yield message

    async def _receive(self) -> AsyncIterator[dict[str, Any]]:
        reader = asyncio.StreamReader(limit=MAX_FRAME_BYTES)
        protocol = asyncio.StreamReaderProtocol(reader)
        loop = asyncio.get_running_loop()
        pipe, _ = await loop.connect_read_pipe(lambda: protocol, sys.stdin)
        try:
            while line := await reader.readline():
                text = line.decode()
                if text.strip():
                    yield json.loads(text)
        finally:
            pipe.close()


class CallbackTransport(Transport):
    """Adapts any WebSocket-like integration without coupling the core to a library."""

    def __init__(
        self,
        send: Callable[[dict[str, Any]], Awaitable[None]],
        receive: Callable[[], AsyncIterator[dict[str, Any]]],
        *,
        capabilities: set[str] | None = None,
    ):
        self._send = send
        self._receive = receive
        self.capabilities = capabilities or set()

    async def send(self, message: dict[str, Any]) -> None:
        validate_message_surface_id(message)
        await self._send(message)

    def receive(self) -> AsyncIterator[dict[str, Any]]:
        return resource_messages(self, self._receive())


class WebSocketTransport(CallbackTransport):
    """Wraps an object exposing async send(str) and async iteration of messages."""

    def __init__(self, socket: Any, *, capabilities: set[str] | None = None):
        async def send(message: dict[str, Any]) -> None:
            await socket.send(
                json.dumps(message, separators=(",", ":"), ensure_ascii=False)
            )

        async def receive() -> AsyncIterator[dict[str, Any]]:
            async for message in socket:
                yield json.loads(message)

        super().__init__(send, receive, capabilities=capabilities)
