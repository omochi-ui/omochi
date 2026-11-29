import unittest
from unittest.mock import patch

from omochi_torch.metrics import PHASES, StepTiming, TrainingSurfaces, cuda_rows


class TrainingTests(unittest.TestCase):
    def test_visible_devices_report_independently(self):
        import torch

        with (
            patch.object(torch.cuda, "is_initialized", return_value=True),
            patch.object(torch.cuda, "device_count", return_value=2),
            patch.object(torch.cuda, "utilization", side_effect=[17, 86]),
            patch.object(
                torch.cuda, "mem_get_info", return_value=(512 << 20, 1024 << 20)
            ),
            patch.object(torch.cuda, "get_device_name", return_value="GPU"),
        ):
            self.assertEqual(
                cuda_rows(),
                {
                    "GPU 0 · GPU": "17% · 512 / 1024 MiB",
                    "GPU 1 · GPU": "86% · 512 / 1024 MiB",
                },
            )
            self.assertEqual(cuda_rows("cpu"), {})

    def test_optional_surfaces_appear_when_sampled(self):
        ui = TrainingSurfaces()

        def creates(messages):
            return [
                m["createSurface"]["surfaceId"]
                for m in messages
                if "createSurface" in m
            ]

        self.assertEqual(creates(ui.report({"Epoch": 1}, {}, None)), ["Training"])
        timing = StepTiming(3)
        for phase in PHASES:
            with timing.measure(phase):
                pass
        updates = ui.report({"Epoch": 2}, {"GPU 0": "25%"}, timing)
        self.assertEqual(creates(updates), ["GPU", "Step timing"])
        self.assertEqual(set(timing.durations), set(PHASES))
        updates = ui.report({"Epoch": 3}, {}, None)
        self.assertIn(
            {"version": "v0.9", "deleteSurface": {"surfaceId": "GPU"}}, updates
        )


if __name__ == "__main__":
    unittest.main()
