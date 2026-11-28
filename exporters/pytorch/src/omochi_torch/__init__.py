"""Report current metrics once per epoch from an ordinary training loop."""

import asyncio
import atexit
import json
import os
import sys
import threading
from contextlib import nullcontext
from datetime import UTC, datetime
from io import UnsupportedOperation
from uuid import uuid4

from omochi_ui import LocalServerTransport

from .metrics import StepTiming, TrainingSurfaces, cuda_rows

__all__ = ["StepTiming", "close", "report"]


class _StdioRun:
    def __init__(self):
        self.surfaces = TrainingSurfaces()
        self.output = sys.stdout
        self.published = ()
        self.closed = False

    def publish(self, training, gpu, timing):
        if self.closed:
            return
        messages = self.surfaces.report(training, gpu, timing)
        self._write(messages)
        self.published = tuple(self.surfaces.runtimes)

    def _write(self, messages):
        if getattr(self.output, "closed", False):
            self.closed = True
            return
        try:
            fd = self.output.fileno()
        except (AttributeError, UnsupportedOperation):
            fd = None
        try:
            # A failed flush must not leave bytes pending on the trainer's sys.stdout.
            with (
                nullcontext(self.output)
                if fd is None
                else open(fd, "w", encoding="utf-8", closefd=False)
            ) as out:
                for message in messages:
                    line = json.dumps(
                        message, separators=(",", ":"), ensure_ascii=False
                    )
                    out.write(line + "\n")
                out.flush()
        except BrokenPipeError:
            self.closed = True

    def close(self):
        if self.closed:
            return
        self.closed = True
        if self.published:
            self._write(
                {"version": "v0.9", "deleteSurface": {"surfaceId": surface}}
                for surface in self.published
            )


class _LocalRun:
    def __init__(self):
        self.surfaces = TrainingSurfaces()
        self.transport = LocalServerTransport(
            os.environ.get("OMOCHI_TORCH_RUN_ID") or f"training-{uuid4().hex}",
            name=os.environ.get("OMOCHI_TORCH_NAME") or "PyTorch training",
        )
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(
            target=self.loop.run_forever, name="omochi-torch", daemon=True
        )
        self.thread.start()
        self.reader = None

    async def _consume(self):
        # These surfaces are read-only. Drain input so an unused queue cannot grow.
        async for _ in self.transport.receive():
            pass

    def publish(self, training, gpu, timing):
        self.submit(self._publish(training, gpu, timing))

    async def _publish(self, training, gpu, timing):
        if self.reader is not None and self.reader.done():
            self.reader.result()
            raise RuntimeError("A2UI connection closed")
        for message in self.surfaces.report(training, gpu, timing):
            await self.transport.send(message)
        if self.reader is None:
            self.reader = asyncio.create_task(self._consume())

    def submit(self, coroutine):
        return asyncio.run_coroutine_threadsafe(coroutine, self.loop).result()

    async def _shutdown(self):
        if self.reader is not None:
            self.reader.cancel()
            await asyncio.gather(self.reader, return_exceptions=True)
        await self.transport.stop_receiving()

    def close(self):
        try:
            self.submit(self._shutdown())
        finally:
            self.loop.call_soon_threadsafe(self.loop.stop)
            self.thread.join()
            self.loop.close()


_run = None
_lock = threading.Lock()


def report(
    *,
    epoch: int,
    step: int,
    train_loss: float,
    validation_loss: float | None = None,
    gradient_norm: float | None = None,
    learning_rate: float | None = None,
    status: str = "Training",
    timing: StepTiming | None = None,
    device=None,
) -> None:
    """Publish one coherent report. Optional surfaces appear when their metrics are available."""
    global _run
    training = {"Status": status, "Epoch": epoch, "Step": step}
    for label, value in (
        ("Train loss", train_loss),
        ("Validation loss", validation_loss),
        ("Gradient norm", gradient_norm),
        ("Learning rate", learning_rate),
    ):
        if value is not None:
            training[label] = f"{float(value):.6g}"
    training["Last updated (UTC)"] = datetime.now(UTC).isoformat(timespec="seconds")
    gpu = cuda_rows(device)
    with _lock:
        first_report = _run is None
        if first_report:
            _run = (
                _StdioRun()
                if os.environ.get("OMOCHI_TORCH_STDIO") == "1"
                else _LocalRun()
            )
        try:
            _run.publish(training, gpu, timing)
            if first_report:
                # Native IPC registers its teardown when first loaded. Unpublish first.
                atexit.register(close)
        except BaseException:
            atexit.unregister(close)
            run, _run = _run, None
            run.close()
            raise


def close() -> None:
    """Unpublish the current training run. The next report starts a new run."""
    global _run
    with _lock:
        if _run is not None:
            atexit.unregister(close)
            run, _run = _run, None
            run.close()


def _after_fork():
    # Worker processes do not own the parent training thread or its publication.
    global _run, _lock
    _run = None
    _lock = threading.Lock()


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_after_fork)
