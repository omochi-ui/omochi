import json
import unittest
from pathlib import Path
from typing import Any

from omochi_ui.errors import DeclarationError
from omochi_ui.ir import Declaration, Node, Slot
from omochi_ui.reconcile import Reconciler
from omochi_ui.v1 import component_id, expression


def fixture(name: str) -> Any:
    return json.loads(
        (
            Path(__file__).parents[4] / "spec/fixtures/a2ui-v1" / f"{name}.json"
        ).read_text()
    )


def node(value: dict[str, Any]) -> Node:
    return Node(
        value["key"],
        value["component"],
        value["props"],
        [
            Slot(
                slot["path"],
                slot["kind"],
                [node(child) for child in slot["nodes"]],
                slot.get("dataPath"),
            )
            for slot in value.get("slots", [])
        ],
    )


class WireTests(unittest.TestCase):
    def test_ids_and_expressions(self) -> None:
        for case in fixture("component-ids"):
            self.assertEqual(component_id(case["key"]), case["id"])
        for case in fixture("expressions"):
            self.assertEqual(expression(case["input"]), case["expected"])

    def test_slot_replaces_placeholder_reference(self) -> None:
        child = Node("a", "Text", {"text": "x"})
        root = Node(
            "root",
            "Card",
            {"child": "placeholder"},
            [Slot("/child", "single", [child])],
        )
        result = Reconciler(version="1.0").render(
            Declaration("main", fixture("basic")["declaration"]["catalogId"], root, {})
        )
        nodes = result[1]["updateComponents"]["components"]
        self.assertEqual(
            next(n for n in nodes if n["id"] == "root")["child"], component_id("a")
        )

    def test_catalog_sites(self) -> None:
        custom = fixture("basic")["custom"]
        children = [Node("a", "Empty"), Node("b", "Badge", custom["props"])]
        root = Node("root", "Column", {}, [Slot("/children", "list", children)])
        declaration = Declaration("main", "urn:test:catalog", root, {})
        r = Reconciler(version="1.0")
        sites = (
            ("Badge", "metadata", "literal"),
            ("Badge", "targets.*", "child"),
            ("Badge", "accessibility", "literal"),
            ("Badge", "accessibility.label", "child"),
            ("Badge", "checks", "literal"),
            ("Badge", "panels.*.child", "child"),
            ("Badge", "panels.*.title", "expression"),
            ("Badge", "action.event.context", "fields"),
            ("Badge", "children", "children"),
            ("Badge", "dynamic", "expression"),
            ("Badge", "binding", "binding"),
            ("Badge", "nullableBinding", "nullable-binding"),
            ("Badge", "wrapped", "expression"),
            ("Badge", "wrapped.args.query", "binding"),
        )
        messages = r.render(declaration, sites)
        for props in custom["invalidProps"]:
            children[1].props = props
            with self.assertRaises(DeclarationError):
                r.render(declaration, sites)
        children[1].props = custom["props"]
        self.assertEqual(r.render(declaration, sites), [])
        self.assertEqual(
            messages[1]["updateComponents"]["components"][1], custom["expected"]
        )

    def test_reconcile(self) -> None:
        basic = fixture("basic")
        ir = basic["declaration"]
        declaration = Declaration(
            ir["surfaceId"], ir["catalogId"], node(ir["root"]), ir["data"], ir["locals"]
        )
        reconciler = Reconciler(version="1.0")
        self.assertEqual(reconciler.render(declaration), basic["initialMessages"])
        for patch in fixture("invalid")["declarations"]:
            bad = Declaration(
                ir["surfaceId"],
                ir["catalogId"],
                node({**ir["root"], **patch}),
                patch.get("data", ir["data"]),
                patch.get("locals", ir["locals"]),
            )
            with self.assertRaises(DeclarationError):
                reconciler.render(bad)
            self.assertEqual(reconciler.render(declaration), [])
        refs = Declaration(
            ir["surfaceId"],
            ir["catalogId"],
            node(basic["references"]),
            ir["data"],
            ir["locals"],
        )
        self.assertEqual(
            reconciler.render(refs)[0]["updateComponents"]["components"],
            basic["expectedReferences"],
        )
        reconciler.render(declaration)
        nodes = declaration.root.slots[0].nodes
        nodes.append(nodes[0])
        with self.assertRaises(DeclarationError):
            reconciler.render(declaration)
        nodes.pop()
        self.assertEqual(reconciler.render(declaration), [])
        self.assertEqual(
            reconciler.close("main"),
            [{"version": "1.0", "deleteSurface": {"surfaceId": "main"}}],
        )
