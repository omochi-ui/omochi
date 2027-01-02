import json
import unittest
from pathlib import Path

from omochi_webhook.inbox import build_inbox, github_push, grafana_alert

ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = ROOT / "exporters/webhook/examples"


async def sequence():
    runtime = build_inbox()
    messages = {"empty": runtime.render()}
    for number, (source, parse) in enumerate(
        (("github", github_push), ("grafana", grafana_alert)), start=1
    ):
        note = parse(json.loads((EXAMPLES / f"{source}.json").read_bytes()))
        messages[source] = await runtime.update(
            lambda state, note=note: state.add(note, "2026-11-01T12:00:00+00:00")
        )
        action = {
            "version": "1.0",
            "action": {
                "name": "select",
                "surfaceId": "main",
                "sourceComponentId": "x" + f"receipt-{number}".encode().hex(),
                "context": {"input": number},
                "timestamp": "2026-11-01T12:00:00Z",
            },
        }
        messages[source + "Action"] = action
        messages[source + "Details"] = await runtime.handle(action)
    return messages


class FixtureTests(unittest.IsolatedAsyncioTestCase):
    async def test_receipts_and_selection_match_renderer_fixture(self):
        fixture = json.loads((ROOT / "spec/fixtures/exporters.json").read_bytes())
        self.assertEqual(await sequence(), fixture["webhook"])
