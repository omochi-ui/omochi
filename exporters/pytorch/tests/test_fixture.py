import json
import unittest
from pathlib import Path

from omochi_torch.metrics import PHASES, StepTiming, TrainingSurfaces

ROOT = Path(__file__).resolve().parents[3]


def sequence():
    surfaces = TrainingSurfaces()
    training = {
        "Status": "Training",
        "Epoch": 1,
        "Step": 5,
        "Train loss": "1.234",
        "Validation loss": "1.5",
        "Gradient norm": "4.5",
        "Learning rate": "0.01",
        "Last updated (UTC)": "2026-11-01T12:00:00+00:00",
    }
    initial = surfaces.report(training, {}, None)
    timing = StepTiming(10)
    timing.durations.update(zip(PHASES, (0.1, 2, 4, 1), strict=True))
    training.update({"Epoch": 2, "Step": 10, "Train loss": "0.75"})
    return {
        "initial": initial,
        "update": surfaces.report(
            training, {"GPU 0 · Example": "80% · 512 / 1024 MiB"}, timing
        ),
    }


class FixtureTests(unittest.TestCase):
    def test_reports_match_renderer_fixture(self):
        fixture = json.loads((ROOT / "spec/fixtures/exporters.json").read_bytes())
        self.assertEqual(sequence(), fixture["training"])
