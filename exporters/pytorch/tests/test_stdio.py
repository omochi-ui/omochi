import json
import os
import subprocess
import sys
import unittest
from contextlib import redirect_stdout
from io import StringIO
from unittest.mock import patch

from omochi_torch import StepTiming, close, report
from omochi_torch.metrics import PHASES
from omochi_ui import A2uiSnapshot


class StdioTests(unittest.TestCase):
    def run_trainer(self, stdout):
        return subprocess.run(
            [
                sys.executable,
                "-c",
                """
from omochi_torch import close, report

for epoch in (1, 2):
    report(epoch=epoch, step=epoch, train_loss=1 / epoch, device="cpu")
close()
report(epoch=3, step=3, train_loss=0.25, device="cpu")
""",
            ],
            env={**os.environ, "OMOCHI_TORCH_STDIO": "1"},
            input=b"",
            stdout=stdout,
            stderr=subprocess.PIPE,
            check=True,
            timeout=30,
        )

    def test_closed_action_input_allows_updates_and_a_new_run(self):
        result = self.run_trainer(subprocess.PIPE)
        frames = [json.loads(line) for line in result.stdout.splitlines()]
        snapshot = A2uiSnapshot()
        for frame in frames:
            snapshot.apply(frame)
        self.assertEqual(snapshot.surface_ids(), [])
        surfaces = [
            m["createSurface"]["surfaceId"] for m in frames if "createSurface" in m
        ]
        self.assertEqual(surfaces, ["Training", "Training"])
        epochs = [
            component["text"]
            for m in frames
            for component in m.get("updateComponents", {}).get("components", [])
            if component.get("text", "").startswith("Epoch: ")
        ]
        self.assertEqual(epochs, ["Epoch: 1", "Epoch: 2", "Epoch: 3"])

    def test_broken_output_allows_later_epochs_and_clean_exit(self):
        reader, writer = os.pipe()
        os.close(reader)
        with os.fdopen(writer, "wb") as output:
            self.run_trainer(output)

    def test_host_can_capture_stdout_without_a_file_descriptor(self):
        output = StringIO()
        timing = StepTiming(1)
        timing.durations.update(dict.fromkeys(PHASES, 1.0))
        with (
            patch.dict(os.environ, OMOCHI_TORCH_STDIO="1"),
            patch("omochi_torch.cuda_rows", return_value={"GPU 0": "50%"}),
        ):
            try:
                with redirect_stdout(output):
                    report(epoch=1, step=1, train_loss=1, timing=timing)
            finally:
                close()
        deleted = [
            frame["deleteSurface"]["surfaceId"]
            for frame in map(json.loads, output.getvalue().splitlines())
            if "deleteSurface" in frame
        ]
        self.assertEqual(deleted, ["Training", "GPU", "Step timing"])
