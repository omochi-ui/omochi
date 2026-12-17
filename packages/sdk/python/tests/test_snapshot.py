import json
import unittest
from pathlib import Path

from omochi_ui import A2uiSnapshot

FIXTURE = json.loads(
    (
        Path(__file__).resolve().parents[4] / "spec" / "fixtures" / "snapshot.json"
    ).read_text()
)


class SnapshotTest(unittest.TestCase):
    def test_materializes_the_shared_fixture(self) -> None:
        snapshot = A2uiSnapshot()
        for message in FIXTURE["messages"]:
            snapshot.apply(message)
        self.assertEqual(snapshot.messages(), FIXTURE["snapshot"])

    def test_materializes_gap_boundary_leaf(self) -> None:
        snapshot = A2uiSnapshot()
        snapshot.apply(FIXTURE["messages"][0])
        snapshot.apply(FIXTURE["acceptedGapBoundary"])
        model = snapshot.messages()[-1]["updateDataModel"]["value"]
        self.assertIs(model["items"][10_000][10_000], True)

    def test_rejected_updates_preserve_replay(self) -> None:
        fixture = FIXTURE["rejectedUpdates"]
        for rejected in fixture["cases"]:
            with self.subTest(name=rejected["name"]):
                snapshot = A2uiSnapshot()
                for message in fixture["messages"]:
                    snapshot.apply(message)
                before = snapshot.messages()
                with self.assertRaises(ValueError):
                    snapshot.apply(rejected["message"])
                self.assertEqual(snapshot.messages(), before)
                replay = A2uiSnapshot()
                for message in snapshot.messages():
                    replay.apply(message)
                self.assertEqual(replay.messages(), before)
                for message in fixture["recoveryMessages"]:
                    snapshot.apply(message)
                self.assertEqual(snapshot.messages(), fixture["snapshot"])

    def test_rejects_duplicate_and_unknown_surfaces(self) -> None:
        snapshot = A2uiSnapshot()
        snapshot.apply(
            {
                "version": "1.0",
                "createSurface": {"surfaceId": "main", "catalogId": "test"},
            }
        )
        with self.assertRaises(ValueError):
            snapshot.apply(
                {
                    "version": "1.0",
                    "createSurface": {"surfaceId": "main", "catalogId": "test"},
                }
            )
        with self.assertRaises(ValueError):
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateComponents": {"surfaceId": "other", "components": []},
                }
            )

    def test_rejects_a_missing_value_without_changing_replay(self) -> None:
        snapshot = A2uiSnapshot()
        snapshot.apply(
            {
                "version": "1.0",
                "createSurface": {"surfaceId": "main", "catalogId": "test"},
            }
        )
        snapshot.apply(
            {
                "version": "1.0",
                "updateDataModel": {
                    "surfaceId": "main",
                    "path": "/",
                    "value": {"a": 1},
                },
            }
        )
        before = snapshot.messages()
        with self.assertRaises(ValueError):
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateDataModel": {"surfaceId": "main", "path": "/"},
                }
            )
        self.assertEqual(snapshot.messages(), before)


if __name__ == "__main__":
    unittest.main()
