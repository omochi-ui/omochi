from __future__ import annotations

import json
import unittest
from pathlib import Path

from omochi_ui import App
from omochi_ui.errors import DeclarationError
from omochi_ui.ir import Declaration, Node, Slot
from omochi_ui.reconcile import STANDARD_CATALOG, Reconciler


def declaration(value):
    return Declaration(
        surface_id="main",
        catalog_id=STANDARD_CATALOG,
        root=Node(
            "root",
            "Button",
            {
                "action": {"event": {"name": "set", "context": {"input": value}}},
            },
            [Slot("/child", "single", [Node("label", "Text", {"text": "Set"})])],
        ),
        data={"value": value},
        locals={"form": {"initial": {"draft": value}, "resetKey": value}},
    )


class ReconcileTests(unittest.TestCase):
    def test_nonempty_surface_ids_are_preserved(self) -> None:
        app = App({})
        with self.assertRaises(DeclarationError):
            app.surface("")(lambda _ui, _state: None)
        model = declaration(1)
        model.surface_id = ""
        with self.assertRaises(DeclarationError):
            Reconciler().render(model)
        for surface_id in (" ", "__proto__", " draft/a "):
            app.surface(surface_id)(lambda _ui, _state: None)
        runtime = app.build()
        for surface_id in (" ", "__proto__", " draft/a "):
            self.assertEqual(
                runtime.render(surface_id)[0]["createSurface"]["surfaceId"], surface_id
            )

    def test_shared_local_reset_key_presence(self):
        fixture = json.loads(
            (
                Path(__file__).parents[4] / "spec/fixtures/reconciliation.json"
            ).read_text()
        )
        for case in fixture["localResetCases"]:
            with self.subTest(case=case["name"]):
                reconciler = Reconciler(version="1.0")
                before = declaration("unchanged")
                before.locals = {"form": case["before"]}
                after = declaration("unchanged")
                after.locals = {"form": case["after"]}
                reconciler.render(before)
                self.assertEqual(reconciler.render(after), case["expectedMessages"])
                self.assertEqual(reconciler.render(after), [])

                state = {"local": case["before"]}
                app = App(state, version="1.0")

                @app.surface("main")
                def main(ui, current):
                    local = current["local"]
                    if "resetKey" in local:
                        ui.local("form", local["initial"], reset_key=local["resetKey"])
                    else:
                        ui.local("form", local["initial"])
                    ui.text("Unchanged", key="label")

                runtime = app.build()
                runtime.render()
                state["local"] = case["after"]
                self.assertEqual(runtime.render(), case["expectedMessages"])
                self.assertEqual(runtime.render(), [])

    def test_shared_json_type_changes(self):
        fixture = json.loads(
            (
                Path(__file__).parents[4] / "spec/fixtures/reconciliation.json"
            ).read_text()
        )
        for case in fixture["cases"]:
            with self.subTest(case=case["name"]):
                reconciler = Reconciler(version="1.0")
                reconciler.render(declaration(case["before"]))
                messages = reconciler.render(declaration(case["after"]))
                # JSON text makes the assertion distinguish false/0 and true/1 too.
                self.assertEqual(
                    json.dumps(messages, sort_keys=True),
                    json.dumps(case["expectedMessages"], sort_keys=True),
                )
                self.assertEqual(reconciler.render(declaration(case["after"])), [])

    def test_equivalent_json_numbers_do_not_emit_updates(self):
        for before, after in [
            (0, 0.0),
            (1.0, 1),
            ({"nested": [1, 0.0]}, {"nested": [1.0, 0]}),
        ]:
            with self.subTest(before=before, after=after):
                reconciler = Reconciler(version="1.0")
                reconciler.render(declaration(before))
                self.assertEqual(reconciler.render(declaration(after)), [])


if __name__ == "__main__":
    unittest.main()
