import json
import unittest
from contextlib import ExitStack
from copy import deepcopy
from enum import IntEnum, StrEnum
from pathlib import Path
from typing import Any, TypedDict

from omochi_ui import BASIC_CATALOG, MERGE_OBJECTS_CAPABILITY, UI, merge_objects, schema
from omochi_ui.catalog import Catalog
from omochi_ui.errors import CapabilityError, DeclarationError
from omochi_ui.expression import Expr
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
    def test_build_detaches_choices_and_selected_values(self) -> None:
        options = [{"label": "a", "value": "a"}]
        values = ["a"]
        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        ui.choice_picker("letters", options=options, default=values)
        declaration = ui.build()
        options[0] = {"label": "b", "value": "b"}
        values[0] = "b"

        messages = Reconciler(version="1.0").render(declaration)
        picker = next(
            item
            for item in messages[1]["updateComponents"]["components"]
            if item["component"] == "ChoicePicker"
        )
        self.assertEqual(picker["options"], [{"label": "a", "value": "a"}])
        self.assertEqual(
            messages[-1]["updateDataModel"]["value"]["inputs"]["letters"], ["a"]
        )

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

    def test_builder_tracks_custom_button_input(self) -> None:
        from omochi_ui import Action

        ui = UI("main", Catalog("urn:test:catalog", "Custom"), lambda *_: "")
        shape = schema.object_({"key": schema.string()})
        ui.button(
            "OK", Action("ok").call(merge_objects(shape, shape.input({"key": "A"})))
        )
        declaration = ui.build()
        with self.assertRaises(CapabilityError):
            Reconciler().render(declaration)
        messages = Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0").render(
            declaration
        )
        nodes = messages[1]["updateComponents"]["components"]
        button = next(n for n in nodes if n["component"] == "Button")
        self.assertIn("@call", button["action"]["event"]["context"]["input"])

    def test_literal_button_action_overrides_helper(self) -> None:
        from omochi_ui import Action

        catalog = Catalog(
            "urn:test:catalog", "Custom", wire_sites=(("Button", "action", "literal"),)
        )
        ui = UI("main", catalog, lambda *_: "")
        ui.button("Go", Action("go").call({"path": "/ordinary"}))
        messages = Reconciler(version="1.0").render(ui.build(), catalog.wire_sites)
        nodes = messages[1]["updateComponents"]["components"]
        button = next(n for n in nodes if n["component"] == "Button")
        self.assertEqual(
            button["action"]["event"]["context"]["input"], {"path": "/ordinary"}
        )

    def test_slider_rejects_non_numeric_default(self) -> None:
        ui = UI("main", BASIC_CATALOG, lambda *_: "")
        bad: Any = "oops"
        with self.assertRaises(DeclarationError):
            ui.slider("qty", 0, 10, default=bad)

    def test_catalog_sites(self) -> None:
        custom = fixture("basic")["custom"]
        children = [Node("a", "Empty"), Node("b", "Badge", custom["props"])]
        root = Node("root", "Column", {}, [Slot("/children", "list", children)])
        declaration = Declaration("main", "urn:test:catalog", root, {})
        r = Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0")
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

    def test_custom_template_call_positions(self) -> None:
        case = fixture("basic")["customTemplate"]
        declaration = Declaration("main", "urn:test:catalog", node(case["root"]), {})
        sites = (
            ("Badge", "checks", "literal"),
            ("Badge", "checks.*.condition", "expression"),
            ("Badge", "label", "expression"),
            ("Badge", "tap.functionCall", "expression"),
            ("Badge", "tap.event.context", "fields"),
        )
        reconciler = Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0")
        messages = reconciler.render(declaration, sites)
        self.assertEqual(
            messages[1]["updateComponents"]["components"][0], case["expected"]
        )
        item = declaration.root.slots[0].nodes[0]
        good = item.props
        for props in case["invalidProps"]:
            item.props = props
            with self.assertRaises(DeclarationError):
                reconciler.render(declaration, sites)
            item.props = good
            self.assertEqual(reconciler.render(declaration, sites), [])

    def test_reconcile(self) -> None:
        basic = fixture("basic")
        ir = basic["declaration"]
        declaration = Declaration(
            ir["surfaceId"], ir["catalogId"], node(ir["root"]), ir["data"], ir["locals"]
        )
        reconciler = Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0")
        self.assertEqual(reconciler.render(declaration), basic["initialMessages"])
        invalid = fixture("invalid")
        field = next(c["root"] for c in fixture("catalog") if "patterns" in c)
        patterns = [
            {**field, "slots": [], "props": {**field["props"], "validationRegexp": pat}}
            for pat in invalid["patterns"]
        ]
        for patch in invalid["declarations"] + patterns:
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

    def test_read_bindings_belong_to_their_render(self) -> None:
        for completed in (False, True):
            source = UI("a", BASIC_CATALOG, lambda *_: "unused")
            flag = source.local("visible", True).bind()
            if completed:
                source.build()
            for prop in ("checks", "accessibility"):
                with self.subTest(completed=completed, prop=prop):
                    target = UI("b", BASIC_CATALOG, lambda *_: "unused")
                    target.local("visible", False)
                    with self.assertRaisesRegex(DeclarationError, "render"):
                        if prop == "checks":
                            target.text_field(
                                "name", label="Name", checks=[{"condition": flag}]
                            )
                        else:
                            target.text("Hello", accessibility={"hidden": flag})
                        target.build()

        ui = UI("b", BASIC_CATALOG, lambda *_: "unused")
        ui.text("Hello", accessibility={"hidden": {"path": "/visible"}})
        messages = Reconciler(version="1.0").render(ui.build())
        text = messages[1]["updateComponents"]["components"][0]
        self.assertEqual(text["@accessibility"]["hidden"], {"@path": "/visible"})

    def test_built_props_are_detached_after_binding_validation(self) -> None:
        source = UI("a", BASIC_CATALOG, lambda *_: "unused")
        foreign = source.local("expired", True).bind()
        source.build()
        target = UI("b", BASIC_CATALOG, lambda *_: "unused")
        visible = target.local("visible", False).bind()
        checks = [{"condition": visible}]
        access = {"hidden": visible}
        target.text_field("name", label="Name", checks=checks, accessibility=access)
        declaration = target.build()
        checks[0]["condition"] = foreign
        access["hidden"] = foreign
        messages = Reconciler(version="1.0").render(declaration)
        field = messages[1]["updateComponents"]["components"][0]
        self.assertEqual(field["@checks"][0]["condition"], {"@path": "/$local/visible"})
        self.assertEqual(
            field["@accessibility"]["hidden"], {"@path": "/$local/visible"}
        )

    def test_layout_and_metadata_depth_are_independent(self) -> None:
        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        nested: Any = "x"
        for _ in range(110):
            nested = {"x": nested}
        with ExitStack() as stack:
            for _ in range(47):
                stack.enter_context(ui.column())
            ui.text("x", metadata={"extensions": {"details": nested}})
        declaration = ui.build()
        nested["x"] = "changed"
        messages = Reconciler(version="1.0").render(declaration)
        components = messages[1]["updateComponents"]["components"]
        self.assertEqual(len(components), 49)
        details = components[0]["@metadata"]["extensions"]["details"]
        for _ in range(110):
            details = details["x"]
        self.assertEqual(details, "x")

    def test_structured_validation_binding(self) -> None:
        class Status(TypedDict):
            valid: bool
            message: str
            code: str

        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        initial: Status = {"valid": False, "message": "Invalid", "code": "INVALID"}
        status = ui.local("status", initial)
        ui.text_field("name", label="Name", checks=[{"condition": status.bind()}])
        ok = ui.local("ok", True)
        ui.text("Hello", accessibility={"hidden": ok.bind()})
        messages = Reconciler(version="1.0").render(ui.build())
        field = messages[1]["updateComponents"]["components"][0]
        self.assertEqual(field["@checks"], [{"condition": {"@path": "/$local/status"}}])
        text = messages[1]["updateComponents"]["components"][1]
        self.assertEqual(text["@accessibility"], {"hidden": {"@path": "/$local/ok"}})
        self.assertEqual(
            messages[2]["updateDataModel"]["value"]["$local"]["status"], initial
        )

    def test_check_arguments_are_encoded_before_render(self) -> None:
        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        name = ui.local("name", "abc")
        args: dict[str, Any] = {"value": name.value()}
        ui.text_field(
            "input",
            label="Name",
            checks=[{"condition": {"call": "required", "args": args}}],
        )
        args["bad"] = object()
        with self.assertRaises(DeclarationError):
            ui.build()
        del args["bad"]
        declaration = ui.build()
        r = Reconciler(version="1.0")
        messages = json.loads(json.dumps(r.render(declaration)))
        checks = messages[1]["updateComponents"]["components"][0]["@checks"]
        self.assertEqual(
            checks[0]["condition"]["args"], {"value": {"@path": "/$local/name"}}
        )
        self.assertEqual(r.render(declaration), [])

    def test_check_merges_require_capability_and_preserve_message(self) -> None:
        class Copy(StrEnum):
            MISSING = "Name required"

        result = schema.object_({"valid": schema.boolean()})
        merge = merge_objects(result, result.input({"valid": False}))
        for condition in (merge, {"call": "required", "args": {"value": merge}}):
            ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
            rule: Any = {"condition": condition, "message": Copy.MISSING}
            ui.text_field("name", label="Name", checks=[rule])
            built = ui.build()
            root = Node(
                "root", "TextField", {"label": "Name", "value": "", "checks": [rule]}
            )
            for declaration in (built, Declaration("main", BASIC_CATALOG.id, root, {})):
                with self.assertRaises(CapabilityError):
                    Reconciler(version="1.0").render(declaration)
                r = Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0")
                field = r.render(declaration)[1]["updateComponents"]["components"][0]
                self.assertEqual(field["@checks"][0]["message"], "Name required")

    def test_metadata_is_not_an_expression(self) -> None:
        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        metadata = fixture("basic")["custom"]["props"]["@metadata"]
        ui.text("Hello", metadata=metadata)
        declaration = ui.build()
        self.assertFalse(declaration.required_capabilities)
        update = Reconciler(version="1.0").render(declaration)[1]["updateComponents"]
        self.assertEqual(update["components"][0]["@metadata"], metadata)

    def test_basic_call_results_in_boolean_slots(self) -> None:
        def call(name: str, value: Any) -> dict[str, Any]:
            return {"call": name, "args": {"value": value}}

        def render(value: Any, condition: Any) -> None:
            root = Node(
                "root",
                "CheckBox",
                {"label": "Save", "value": value, "checks": [{"condition": condition}]},
            )
            Reconciler({MERGE_OBJECTS_CAPABILITY}, version="1.0").render(
                Declaration("main", BASIC_CATALOG.id, root, {})
            )

        text = call("formatString", "hi")
        valid = call("not", call("required", text))
        render(True, valid)
        render(text, call("not", text))
        render(True, {**call("customValidator", "ok"), "returnType": "boolean"})
        with self.assertRaises(DeclarationError):
            render(True, text)
        merge = {"call": "omochiMergeObjects", "args": {"objects": []}}
        render(True, call("required", merge))
        for value, condition in [(merge, valid), (True, call("not", merge))]:
            with self.assertRaises(DeclarationError):
                render(value, condition)

    def test_dynamic_props_share_argument_encoding(self) -> None:
        class Pattern(StrEnum):
            LETTER = "a"

        class Limit(IntEnum):
            ONE = 1

        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        flag = ui.local("flag", True)
        hidden: Any = {
            "call": "not",
            "args": {"value": flag.value()},
            "returnType": "boolean",
        }
        checks: Any = [
            {
                "condition": {
                    "call": name,
                    "args": {"value": "abc", key: value},
                    "returnType": "validationResult",
                }
            }
            for name, key, value in [
                ("regex", "pattern", Pattern.LETTER),
                ("length", "min", Limit.ONE),
            ]
        ]
        ui.text_field(
            "name", label="Name", checks=checks, accessibility={"hidden": hidden}
        )
        field = Reconciler(version="1.0").render(ui.build())[1]["updateComponents"][
            "components"
        ][0]
        self.assertEqual(
            field["@accessibility"]["hidden"]["args"]["value"],
            {"@path": "/$local/flag"},
        )
        args = [rule["condition"]["args"] for rule in field["@checks"]]
        self.assertIs(type(args[0]["pattern"]), str)
        self.assertIs(type(args[1]["min"]), int)

    def test_raw_check_arguments_are_validated_before_reconciliation(self) -> None:
        args: dict[str, Any] = {"value": object()}
        root = Node(
            "root",
            "TextField",
            {
                "label": "Name",
                "value": {"path": "/name"},
                "checks": [{"condition": {"call": "required", "args": args}}],
            },
        )
        declaration = Declaration("main", BASIC_CATALOG.id, root, {"name": "Ada"})
        renderer = Reconciler(version="1.0")
        with self.assertRaises(DeclarationError):
            renderer.render(declaration)
        args["value"] = Expr[str]("/name")
        messages = json.loads(json.dumps(renderer.render(declaration)))
        field = messages[1]["updateComponents"]["components"][0]
        self.assertEqual(
            field["@checks"][0]["condition"]["args"], {"value": {"@path": "/name"}}
        )
        self.assertEqual(renderer.render(declaration), [])

    def test_custom_checks_can_be_literal_values(self) -> None:
        class State(IntEnum):
            READY = 1

        catalog: Catalog[Any] = Catalog(
            "urn:test:catalog", "Test", wire_sites=(("Badge", "checks", "literal"),)
        )
        ui = UI("main", catalog, lambda *_: "unused")
        ui.component("Badge", key="badge", checks=State.READY)
        messages = Reconciler(version="1.0").render(ui.build(), catalog.wire_sites)
        components = json.loads(json.dumps(messages))[1]["updateComponents"][
            "components"
        ]
        self.assertEqual(components[0]["checks"], 1)

    def test_slider_accepts_int_enum_and_rejects_invalid_numbers(self) -> None:
        class Level(IntEnum):
            MID = 2

        ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
        ui.component("Slider", key="level", max=3, value=Level.MID)
        messages = Reconciler(version="1.0").render(ui.build())
        value = messages[1]["updateComponents"]["components"][0]["value"]
        self.assertIs(type(value), int)
        self.assertEqual(value, 2)

        for invalid in (True, float("nan"), float("inf"), -float("inf")):
            with self.subTest(invalid=invalid), self.assertRaises(DeclarationError):
                ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
                ui.component("Slider", key="level", max=3, value=invalid)
                Reconciler(version="1.0").render(ui.build())

    def test_catalog(self) -> None:
        cases = fixture("catalog")
        field = next(c for c in cases if "patterns" in c)
        for pattern in field["patterns"]:
            copy = deepcopy(field)
            copy["root"]["props"]["validationRegexp"] = pattern
            copy["expected"][0]["@checks"][0]["condition"]["args"]["pattern"] = pattern
            cases.append(copy)
        for case in [*cases, fixture("basic")["voidAction"]]:
            ir = fixture("basic")["declaration"]
            declaration = Declaration("main", ir["catalogId"], node(case["root"]), {})
            messages = Reconciler(version="1.0").render(declaration)
            self.assertEqual(
                messages[1]["updateComponents"]["components"], case["expected"]
            )
