import json
import unittest
from contextlib import ExitStack
from copy import deepcopy
from dataclasses import replace
from decimal import Decimal
from enum import IntEnum, StrEnum
from itertools import permutations, product
from pathlib import Path
from typing import Any, TypedDict

from omochi_ui import (
    BASIC_CATALOG,
    MERGE_OBJECTS_CAPABILITY,
    STANDARD_CATALOG,
    UI,
    merge_objects,
    schema,
)
from omochi_ui.catalog import Catalog
from omochi_ui.errors import CapabilityError, DeclarationError, ProtocolError
from omochi_ui.expression import Expr
from omochi_ui.ir import Declaration, Node, Slot
from omochi_ui.reconcile import Reconciler
from omochi_ui.snapshot import A2uiSnapshot
from omochi_ui.v1 import _can_supply, component_id, expression, validate_client


def fixture(name: str) -> Any:
    return json.loads(
        (
            Path(__file__).parents[4] / "spec/fixtures/a2ui-v1" / f"{name}.json"
        ).read_text()
    )


def node(value: dict[str, Any] | str) -> Node:
    if isinstance(value, str):
        return node(fixture("draft-views")[value])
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
            ("Badge", "@checks.*.condition", "expression"),
            ("Badge", "panels.*.child", "child"),
            ("Badge", "panels.*.title", "expression"),
            ("Badge", "action.event.context", "fields"),
            ("Badge", "children", "children"),
            ("Badge", "dynamic", "expression"),
            ("Badge", "catalogId", "literal"),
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

    def test_merge_conflict_skips_unrelated_provider_choices(self) -> None:
        # Every group needs exactly one provider. Only 0 can satisfy the
        # triangle, even when the earlier groups have many alternatives.
        groups = [[i, 0, i + 2] for i in range(8, 80, 4)]
        groups.extend([[2, 0, 4], [2, 0, 6], [4, 0, 6]])
        visits = 0

        class Implications(list[int]):
            def __iter__(self):
                nonlocal visits
                visits += 1
                return super().__iter__()

        edges = [Implications() for _ in range(80)]
        for group in groups:
            for path in group:
                edges[path].extend(peer ^ 1 for peer in group if peer != path)
        for order in (groups, groups[::-1]):
            visits = 0
            self.assertTrue(_can_supply(edges, order))
            self.assertLess(visits, 4 * len(groups))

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

    def test_timestamp_contract(self) -> None:
        frame = fixture("actions")[0]
        for test in fixture("invalid")["timestamps"]:
            frame["action"]["timestamp"] = test["value"]
            if test["valid"]:
                validate_client(frame, {"main"}, "demo")
            else:
                with self.assertRaises(ProtocolError):
                    validate_client(frame, {"main"}, "demo")

    def test_tuple_replay_and_combined_depth(self) -> None:
        snapshot = A2uiSnapshot()
        rows = ({"n": 1},)
        create = fixture("snapshot")["messages"][0]
        create["createSurface"]["dataModel"] = {"rows": rows}
        snapshot.apply(create)
        rows[0]["n"] = 42
        first = snapshot.messages()[-1]["updateDataModel"]["value"]["rows"]
        self.assertEqual(first, [{"n": 1}])
        first[0]["n"] = 75
        self.assertEqual(
            snapshot.messages()[-1]["updateDataModel"]["value"]["rows"], [{"n": 1}]
        )

        ir = fixture("basic")["declaration"]
        r = Reconciler(version="1.0")

        def render(data: dict[str, Any]) -> Any:
            return r.render(
                Declaration("main", ir["catalogId"], node(ir["root"]), data)
            )

        render({"z": 0})
        deep: Any = 0
        for _ in range(124):
            deep = {"child": deep}
        with self.assertRaisesRegex(DeclarationError, "depth"):
            render({"a": deep, "z": 1})
        self.assertEqual(
            [m["updateDataModel"]["path"] for m in render({"a": 1, "z": 1})],
            ["/a", "/z"],
        )

    def test_generation_metadata(self) -> None:
        snapshot = A2uiSnapshot()
        case = fixture("snapshot")["generations"]
        for message in case["messages"]:
            snapshot.apply(message)
        self.assertEqual(snapshot.messages(), case["replay"])

    def test_replay_depth(self) -> None:
        def nested(depth: int) -> Any:
            value: Any = 1
            for _ in range(depth):
                value = {"a": value}
            return value

        create = {"surfaceId": "s", "catalogId": "custom"}

        def message(component: bool, inline: bool, depth: int) -> dict[str, Any]:
            if component:
                node = {"id": "root", "component": "Panel", "payload": nested(depth)}
                body: dict[str, Any] = {"components": [node]}
            elif inline:
                body = {"dataModel": nested(depth)}
            else:
                body = {"path": "/a" * depth, "value": 1}
            if inline:
                return {"version": "1.0", "createSurface": {**create, **body}}
            kind = "updateComponents" if component else "updateDataModel"
            return {"version": "1.0", kind: {"surfaceId": "s", **body}}

        for component, limit in [(False, 124), (True, 122)]:
            for inline in [True, False]:
                snapshot = A2uiSnapshot()
                if not inline:
                    snapshot.apply({"version": "1.0", "createSurface": create})
                before = snapshot.messages()
                with self.assertRaisesRegex(ValueError, "depth"):
                    snapshot.apply(message(component, inline, limit + 1))
                self.assertEqual(snapshot.messages(), before)
                snapshot.apply(message(component, inline, limit))
                self.assertEqual(len(snapshot.messages()), 2)

    def test_static_custom_fields(self) -> None:
        snapshot = A2uiSnapshot()
        components = [
            {
                "component": "Inspector",
                "id": "root",
                "catalogId": "other",
                "payload": {"@call": "marker", "catalogId": "other"},
            }
        ]
        snapshot.apply(
            {
                "version": "1.0",
                "createSurface": {
                    "surfaceId": "s",
                    "catalogId": "custom",
                    "components": components,
                },
            }
        )
        self.assertEqual(
            snapshot.messages()[1]["updateComponents"]["components"], components
        )

    def test_component_depth_rejection_does_not_advance_data(self) -> None:
        reconciler = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()

        def render(depth: int, z: int) -> list[dict[str, Any]]:
            detail: Any = "hi"
            for _ in range(depth):
                detail = [detail]
            props = {"text": "label", "metadata": {"extensions": {"detail": detail}}}
            return reconciler.render(
                Declaration(
                    "main",
                    fixture("basic")["declaration"]["catalogId"],
                    Node("root", "Text", props),
                    {"z": z},
                )
            )

        for message in render(0, 0):
            snapshot.apply(message)
        with self.assertRaisesRegex(DeclarationError, "replay depth"):
            render(121, 1)
        retry = render(0, 1)
        self.assertEqual(len(retry), 1)
        self.assertEqual(retry[0]["updateDataModel"]["value"], 1)
        for message in retry + render(120, 2):
            snapshot.apply(message)
        self.assertEqual(snapshot.messages()[-1]["updateDataModel"]["value"]["z"], 2)

    def test_rejected_name_preserves_unsent_data(self) -> None:
        r = Reconciler(version="1.0")
        d = Declaration("main", "urn:test", Node("root", "Panel"), {"z": 0})
        snapshot = A2uiSnapshot()
        for message in r.render(d):
            snapshot.apply(message)
        d.data["z"] = 1
        for name in ("Surface", "bad-name"):
            d.root.component = name
            with self.assertRaises(DeclarationError):
                r.render(d)
        d.root.component = "Panel"
        for message in r.render(d):
            snapshot.apply(message)
        self.assertEqual(snapshot.messages()[-1]["updateDataModel"]["value"]["z"], 1)

    def test_explicit_any_return_hint_does_not_restrict_a_url(self) -> None:
        root = node(fixture("snapshot")["unknownUrlRoot"])
        messages = Reconciler(version="1.0").render(
            Declaration("main", STANDARD_CATALOG, root, {})
        )
        root = next(
            c
            for c in messages[1]["updateComponents"]["components"]
            if c["id"] == "root"
        )
        self.assertEqual(
            root["action"]["functionCall"]["args"]["url"],
            {"@call": "myCheck", "args": {"value": "x"}},
        )

    def test_rejected_basic_declaration_preserves_unsent_data(self) -> None:
        r = Reconciler({"omochi.mergeObjects/1"}, version="1.0")
        case = fixture("snapshot")
        root = node(case["mergedRoot"])
        d = Declaration("main", STANDARD_CATALOG, root, {"n": 0})
        with self.assertRaises(CapabilityError):
            Reconciler(version="1.0").render(d)
        r.render(d)
        d.data["n"] = 1
        for invalid in case["invalidRoots"]:
            d.root = node(invalid)
            with self.subTest(invalid=invalid), self.assertRaises(DeclarationError):
                r.render(d)
        d.root = root
        self.assertEqual(
            r.render(d),
            [
                {
                    "version": "1.0",
                    "updateDataModel": {"surfaceId": "main", "path": "/n", "value": 1},
                }
            ],
        )

    def test_basic_number_arguments_accept_numeric_subclasses(self) -> None:
        class Level(IntEnum):
            MID = 2

        class Ratio(float):
            pass

        def render(value: Any) -> Any:
            ui = UI("main", BASIC_CATALOG, lambda *_: "unused")
            ui.text(
                {
                    "call": "formatNumber",
                    "args": {"value": value},
                    "returnType": "string",
                }
            )
            messages = Reconciler(version="1.0").render(ui.build())
            return messages[1]["updateComponents"]["components"][0]["text"]["args"][
                "value"
            ]

        self.assertEqual(render(Level.MID), 2)
        self.assertEqual(render(Ratio(1.5)), 1.5)
        for invalid in (True, 10**309, float("nan"), float("inf"), -float("inf")):
            with self.subTest(invalid=invalid), self.assertRaises(DeclarationError):
                render(invalid)

    def test_index_scope_follows_every_ordinary_path(self) -> None:
        case = fixture("snapshot")
        scope = case["indexScope"]
        create = case["messages"][0]["createSurface"]
        snapshot = A2uiSnapshot()

        def initial(components: list[Any]) -> dict[str, Any]:
            return {
                "version": "1.0",
                "createSurface": {**create, "components": components},
            }

        def update(components: list[Any]) -> None:
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateComponents": {"surfaceId": "main", "components": components},
                }
            )

        snapshot.apply(initial(scope["initial"]))
        replay = snapshot.messages()
        for node in scope["invalid"]:
            nodes = [node if v["id"] == node["id"] else v for v in scope["initial"]]
            with self.assertRaises(ValueError):
                A2uiSnapshot().apply(initial(nodes))
            with self.assertRaises(ValueError):
                update([node])
            self.assertEqual(snapshot.messages(), replay)
        update(scope["corrected"])

    def test_basic_cycles_use_the_entire_batch(self) -> None:
        case = fixture("snapshot")
        graph = case["graph"]
        snapshot = A2uiSnapshot()
        create = case["messages"][0]["createSurface"]

        def apply(nodes: list[Any], *, inline: bool = False) -> None:
            kind = "createSurface" if inline else "updateComponents"
            body = create if inline else {"surfaceId": "main"}
            snapshot.apply({"version": "1.0", kind: {**body, "components": nodes}})

        with self.assertRaises(ValueError):
            apply([graph["initial"][1], *graph["cycle"]], inline=True)
        apply(graph["initial"], inline=True)
        replay = snapshot.messages()
        with self.assertRaises(ValueError):
            apply(graph["cycle"])
        self.assertEqual(snapshot.messages(), replay)
        apply(graph["reversed"])
        self.assertEqual(
            snapshot.messages()[1]["updateComponents"]["components"],
            [graph["initial"][0], *reversed(graph["reversed"])],
        )

    def test_nonfinite_data_does_not_commit_a_local_reset(self) -> None:
        r = Reconciler(version="1.0")
        d = Declaration(
            "main", STANDARD_CATALOG, Node("root", "Text", {"text": "A"}), {}
        )
        snapshot = A2uiSnapshot()

        def render(initial: Any, reset: int) -> list[dict[str, Any]]:
            d.locals = {"amount": {"initial": initial, "resetKey": reset}}
            return r.render(d)

        with self.assertRaises(DeclarationError):
            render([float("inf")], 0)
        d.data = {"x": 0}
        for m in render(1, 0):
            snapshot.apply(m)
        d.data["x"] = 1
        with self.assertRaises(DeclarationError):
            render(float("nan"), 0)
        (patch,) = render(2, 0)
        self.assertEqual(patch["updateDataModel"]["path"], "/x")
        snapshot.apply(patch)
        replay = snapshot.messages()
        for initial in (
            float("inf"),
            -float("inf"),
            float("nan"),
            {"nested": [float("inf")]},
        ):
            with self.assertRaises(DeclarationError):
                render(initial, 1)
            with self.assertRaises(ValueError):
                snapshot.apply(
                    {
                        "version": "1.0",
                        "updateDataModel": {
                            "surfaceId": "main",
                            "path": "/$local/amount",
                            "value": initial,
                        },
                    }
                )
            self.assertEqual(snapshot.messages(), replay)
        self.assertEqual(
            render(2, 1),
            [
                {
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "main",
                        "path": "/$local/amount",
                        "value": 2,
                    },
                }
            ],
        )

    def test_invalid_call_preserves_unsent_data(self) -> None:
        case = fixture("snapshot")
        ir = fixture("basic")["declaration"]
        root = node(ir["root"])
        r = Reconciler({"omochi.mergeObjects/1"}, version="1.0")
        d = Declaration("main", ir["catalogId"], root, {"counter": 0})
        snapshot = A2uiSnapshot()
        for message in r.render(d):
            snapshot.apply(message)
        d.data["counter"] = 1
        context = root.slots[0].nodes[-1].props["action"]["event"]["context"]
        for value in case["invalidInputs"]:
            context["input"] = value
            with self.assertRaises(DeclarationError):
                r.render(d)
        context["input"] = case["retryInput"]
        for message in r.render(d):
            snapshot.apply(message)
        self.assertEqual(
            snapshot.messages()[-1]["updateDataModel"]["value"]["counter"], 1
        )

    def test_sparse_patches_charge_only_new_null_gaps(self) -> None:
        for case in fixture("snapshot")["sparsePatches"]:
            snapshot = A2uiSnapshot()
            snapshot.apply(
                {
                    "version": "1.0",
                    "createSurface": {
                        "surfaceId": "s",
                        "catalogId": "test",
                        "dataModel": case["root"],
                    },
                }
            )
            patch = {
                "version": "1.0",
                "updateDataModel": {"surfaceId": "s", "path": case["path"], "value": 5},
            }
            if case["accepted"]:
                snapshot.apply(patch)
            else:
                before = snapshot.messages()
                with self.assertRaises(ValueError):
                    snapshot.apply(patch)
                self.assertEqual(snapshot.messages(), before)

    def test_binding_path_lengths(self) -> None:
        case = fixture("snapshot")
        for entry in case["bindingPathLengths"]:
            with self.subTest(entry=entry):
                snapshot = A2uiSnapshot()
                snapshot.apply(case["messages"][0])
                prefix = ("/" if entry["absolute"] else "") + ("x" * 1024 + "/") * 7
                path = prefix + "x" * (entry["bytes"] - len(prefix))
                message = {
                    "version": "1.0",
                    "updateComponents": {
                        "surfaceId": "main",
                        "components": [
                            {"id": "root", "component": "Text", "text": {"@path": path}}
                        ],
                    },
                }
                if entry["accepted"]:
                    snapshot.apply(message)
                else:
                    with self.assertRaises(ValueError):
                        snapshot.apply(message)

    def test_template_path_key_lengths(self) -> None:
        case = fixture("snapshot")
        nodes = {
            "version": "1.0",
            "updateComponents": {
                "surfaceId": "main",
                "components": [
                    {
                        "id": "root",
                        "component": "Column",
                        "children": {"path": "/rows", "componentId": "inner"},
                    },
                    {
                        "id": "inner",
                        "component": "Column",
                        "children": {"path": "items", "componentId": "leaf"},
                    },
                    {"id": "leaf", "component": "Text", "text": "Leaf"},
                ],
            },
        }
        for entry in case["templatePathKeyLengths"]:
            data = {"rows": {"あ" * entry["length"]: {"items": [{}]}}}
            model = {
                "version": "1.0",
                "updateDataModel": {"surfaceId": "main", "path": "/", "value": data},
            }
            for initial, update in ((nodes, model), (model, nodes)):
                with self.subTest(entry=entry, kind=next(reversed(update))):
                    snapshot = A2uiSnapshot()
                    snapshot.apply(case["messages"][0])
                    snapshot.apply(initial)
                    before = snapshot.messages()
                    if entry["accepted"]:
                        snapshot.apply(update)
                    else:
                        with self.assertRaisesRegex(
                            ValueError, "resolved template path"
                        ):
                            snapshot.apply(update)
                        self.assertEqual(snapshot.messages(), before)

    def test_resolved_template_bindings_and_expansion_limit(self) -> None:
        case = fixture("snapshot")

        def check(leaf: dict[str, Any], rows: Any, accepted: bool) -> None:
            snapshot = A2uiSnapshot()
            snapshot.apply(case["messages"][0])
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateComponents": {
                        "surfaceId": "main",
                        "components": [
                            {
                                "id": "root",
                                "component": "Column",
                                "children": {"path": "/rows", "componentId": "leaf"},
                            },
                            leaf,
                        ],
                    },
                }
            )
            before = snapshot.messages()
            update = {
                "version": "1.0",
                "updateDataModel": {
                    "surfaceId": "main",
                    "path": "/rows",
                    "value": rows,
                },
            }
            if accepted:
                snapshot.apply(update)
            else:
                with self.assertRaisesRegex(
                    ValueError,
                    "resolved (binding|template) path|template expansion limit",
                ):
                    snapshot.apply(update)
                self.assertEqual(snapshot.messages(), before)

        for entry in case["templateBindingDepths"]:
            path = ("/" if entry["absolute"] else "") + "/".join(
                ["x"] * entry["segments"]
            )
            check(
                {
                    "id": "leaf",
                    "component": "TextField",
                    "label": "Row",
                    "value": {"@path": path},
                },
                [{}],
                entry["accepted"],
            )
        for entry in case["templateTraversal"]:
            data = {str(i): None for i in range(entry["rows"])}
            if entry["unsafeKey"]:
                data["constructor"] = None
            check(
                {"id": "leaf", "component": "Text", "text": "row"},
                data,
                entry["accepted"],
            )

    def test_render_validates_template_update_order_before_advancing_baseline(
        self,
    ) -> None:
        lengths = fixture("snapshot")["templatePathKeyLengths"]
        invalid = next(entry["length"] for entry in lengths if not entry["accepted"])
        root = Node("root", "Text", {"text": "before"})
        oversized = {"あ" * invalid: "tea"}
        declaration = Declaration(
            "main", STANDARD_CATALOG, root, {"rows": oversized, "other": oversized}
        )
        reconciler = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()
        for message in reconciler.render(declaration):
            snapshot.apply(message)
        declaration.root = Node(
            "root",
            "List",
            {},
            [
                Slot(
                    "/children",
                    "template",
                    [Node("leaf", "Text", {"text": "row"})],
                    "/rows",
                )
            ],
        )
        for _ in range(2):
            with self.assertRaisesRegex(DeclarationError, "resolved template path"):
                reconciler.render(declaration)
        declaration.data = {"rows": ["tea"], "other": oversized}
        updates = reconciler.render(declaration)
        self.assertEqual(len(updates), 2)
        self.assertIn("updateDataModel", updates[0])
        for message in updates:
            snapshot.apply(message)
        declaration.root.slots[0].data_path = "/other"
        declaration.data = {"rows": oversized, "other": ["coffee"]}
        transition = reconciler.render(declaration)
        self.assertEqual(len(transition), 3)
        self.assertEqual(transition[0]["updateDataModel"]["path"], "/other")
        self.assertIn("updateComponents", transition[1])
        self.assertEqual(transition[2]["updateDataModel"]["path"], "/rows")
        for message in transition:
            snapshot.apply(message)
        self.assertEqual(reconciler.render(declaration), [])
        declaration.root.slots[0].data_path = "/rows"
        declaration.data = {"rows": ["tea"], "other": oversized}
        reverse = reconciler.render(declaration)
        self.assertEqual(reverse[0]["updateDataModel"]["path"], "/rows")
        self.assertIn("updateComponents", reverse[1])
        self.assertEqual(reverse[2]["updateDataModel"]["path"], "/other")
        for message in reverse:
            snapshot.apply(message)
        self.assertEqual(reconciler.render(declaration), [])

    def test_local_tuple_replays_as_array(self) -> None:
        r = Reconciler(version="1.0")
        d = Declaration(
            "main",
            STANDARD_CATALOG,
            Node("root", "Text", {"text": "Loading"}),
            {},
            locals={"rows": {"initial": tuple(range(100)), "resetKey": 1}},
        )
        r.render(d)
        leaf = Node("leaf", "Text", {"text": "row"})
        for key in ["inner", "root"]:
            leaf = Node(
                key, "List", {}, [Slot("/children", "template", [leaf], "/$local/rows")]
            )
        d.root = leaf
        for _ in range(2):
            with self.assertRaisesRegex(DeclarationError, "expansion limit"):
                r.render(d)

    def test_retry_independent_template_patch(self) -> None:
        case = fixture("snapshot")["templateBacktrack"]

        def rows(key: str, path: str) -> Node:
            return Node(
                key,
                "List",
                {},
                [
                    Slot(
                        "/children",
                        "template",
                        [Node(key + "text", "Text", {"text": "row"})],
                        path,
                    )
                ],
            )

        b = rows("b", "/b/0/old")
        root = Node(
            "root",
            "Column",
            {},
            [
                Slot(
                    "/children",
                    "list",
                    [rows("a", case["path"]), b, node(case["sibling"])],
                )
            ],
        )
        d = Declaration(
            "main",
            STANDARD_CATALOG,
            root,
            {
                "d": [],
                "a": {"rows": []},
                "b": [{"old": [], "new": [None] * case["full"]}],
            },
        )
        d.data.update({f"c{i}": 0 for i in range(case["scalars"])})
        r = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()
        for message in r.render(d):
            snapshot.apply(message)
        b.slots[0].data_path = "/b/0/new"
        d.data = {
            "d": [],
            **{f"c{i}": 1 for i in range(case["scalars"])},
            **{f"new{i}": 1 for i in range(case["scalars"])},
            "a": {
                "rows": [None] * case["half"],
                **{f"x{i}": i for i in range(case["scalars"])},
            },
            "b": [{"old": [None] * case["half"], "new": []}],
        }
        for message in r.render(d):
            snapshot.apply(message)
        self.assertEqual(r.render(d), [])

    def test_backtrack_through_whole_model_template(self) -> None:
        def rows(key: str, path: str, child: Node) -> Node:
            return Node(key, "List", {}, [Slot("/children", "template", [child], path)])

        case = fixture("snapshot")["templateBacktrack"]
        leaf = rows("inner", "old", Node("text", "Text", {"text": "row"}))
        root = rows("root", ".", rows("middle", ".", leaf))
        d = Declaration(
            "main",
            STANDARD_CATALOG,
            root,
            {"a": [], "b": [{"old": [], "new": [None] * case["wholeModel"]}]},
        )
        r = Reconciler(version="1.0")
        replay = A2uiSnapshot()
        for message in r.render(d):
            replay.apply(message)
        leaf.slots[0].data_path = "new"
        d.data = {
            "a": [{"old": [None] * case["half"], "new": [None] * case["half"]}],
            "b": [{"old": [None] * case["half"], "new": []}],
        }
        for message in r.render(d):
            replay.apply(message)
        self.assertEqual(r.render(d), [])

    def test_render_orders_component_prefixes_and_template_capacity(self) -> None:
        case = fixture("snapshot")["templateTransition"]
        leaf = Node("leaf", "Text", {"text": "row"})
        inner = Node(
            "inner", "List", {}, [Slot("/children", "template", [leaf], "/few")]
        )
        root = Node(
            "root", "List", {}, [Slot("/children", "template", [inner], "/many")]
        )
        declaration = Declaration(
            "main",
            STANDARD_CATALOG,
            root,
            {
                "many": [None] * case["outer"],
                "few": [None] * case["inner"],
            },
        )
        reconciler = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()
        for message in reconciler.render(declaration):
            snapshot.apply(message)
        root.slots[0].data_path = "/few"
        inner.slots[0].data_path = "/many"
        (batch,) = reconciler.render(declaration)
        updates = batch["updateComponents"]["components"]
        self.assertEqual(updates[0]["id"], "root")
        for node in updates:
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateComponents": {"surfaceId": "main", "components": [node]},
                }
            )
        declaration.root = Node(
            "root",
            "Column",
            {"children": ["leaf"] * (case["maxChildren"] + 1)},
            [Slot("/children/0", "single", [leaf])],
        )
        for candidate in (reconciler, Reconciler(version="1.0")):
            with self.assertRaisesRegex(DeclarationError, "expansion limit"):
                candidate.render(declaration)
        declaration.root.props["children"].pop()
        for message in reconciler.render(declaration):
            snapshot.apply(message)

        declaration.root = Node(
            "root", "List", {}, [Slot("/children", "template", [leaf], "/rows")]
        )
        rows = {f"row{k}": 1 for k in range(case["maxChildren"] - 1)}
        declaration.data = {"rows": {**rows, case["oldRow"]: 1}}
        for message in reconciler.render(declaration):
            snapshot.apply(message)
        declaration.data = {"rows": {**rows, case["newRow"]: 1}}
        changes = reconciler.render(declaration)
        self.assertEqual(
            [message["updateDataModel"]["path"] for message in changes],
            [f"/rows/{case['oldRow']}", f"/rows/{case['newRow']}"],
        )
        for message in changes:
            snapshot.apply(message)

    def test_component_order_checks_path_depth_and_middle_shrink(self) -> None:
        case = fixture("snapshot")["templateComponentOrdering"]
        leaf = Node("leaf", "Text", {"text": "row"})

        def listing(key: str, path: str) -> Node:
            child = (
                leaf if key == "root" else Node(key + "Leaf", "Text", {"text": "row"})
            )
            return Node(key, "List", {}, [Slot("/children", "template", [child], path)])

        left, middle, right = (
            listing("left", "/empty"),
            listing("middle", "/large"),
            listing("right", "/empty"),
        )
        declaration = Declaration(
            "main",
            STANDARD_CATALOG,
            Node(
                "root", "Column", {}, [Slot("/children", "list", [left, middle, right])]
            ),
            {
                "empty": [],
                "large": [None] * case["shrinks"],
                "grow": [None] * case["grows"],
            },
        )
        r = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()
        for message in r.render(declaration):
            snapshot.apply(message)
        left.slots[0].data_path = right.slots[0].data_path = "/grow"
        middle.slots[0].data_path = "/empty"
        (batch,) = r.render(declaration)
        components = batch["updateComponents"]["components"]
        self.assertEqual(components[0]["children"]["path"], "/empty")
        for node in components:
            snapshot.apply(
                {
                    "version": "1.0",
                    "updateComponents": {"surfaceId": "main", "components": [node]},
                }
            )

        declaration.root = listing("root", "/small")
        declaration.data = {"small": [{}]}
        leaf.props["text"] = {"path": "v"}
        for message in r.render(declaration):
            snapshot.apply(message)
        maximum = case["maxRelativeDepth"]
        leaf.props["text"] = {"path": "/".join(["v"] * (maximum + 1))}
        for _ in range(2):
            with self.assertRaisesRegex(
                DeclarationError, "invalid resolved binding path"
            ):
                r.render(declaration)
        leaf.props["text"] = {"path": "/".join(["v"] * maximum)}
        (accepted,) = r.render(declaration)
        snapshot.apply(accepted)

    def test_component_order_revisits_a_prefix_without_a_continuation(self) -> None:
        case = fixture("snapshot")["templateComponentOrdering"]
        blocked = case["blockedPrefixes"]
        invalid = {"あ" * 342: None}

        def items(prefix: str) -> dict:
            return {
                f"c{bit}": invalid if f"{prefix}{bit}" in blocked else []
                for bit in (0, 1)
            }

        data = {
            f"b{bit}": [
                {"name": str(bit), "a0": [items(f"{bit}0")], "a1": [items(f"{bit}1")]}
            ]
            for bit in (0, 1)
        }

        def listing(key: str, path: str, child: Node) -> Node:
            return Node(key, "List", {}, [Slot("/children", "template", [child], path)])

        def tree(bit: int, add_text: bool, relative: bool = False) -> Node:
            return listing(
                "root",
                f"/b{bit}",
                Node(
                    "column",
                    "Column",
                    {},
                    [
                        Slot(
                            "/children",
                            "list",
                            [
                                *(
                                    Node(
                                        f"text{i}",
                                        "Text",
                                        {
                                            "text": case["relativeText"]
                                            if relative
                                            else str(bit)
                                        },
                                    )
                                    for i in range(
                                        0
                                        if add_text and bit == 0
                                        else case["unrelatedTexts"]
                                    )
                                ),
                                listing(
                                    "a",
                                    f"a{bit}",
                                    listing(
                                        "c",
                                        f"c{bit}",
                                        Node("leaf", "Text", {"text": "row"}),
                                    ),
                                ),
                            ],
                        )
                    ],
                ),
            )

        for add_text, relative in ((False, False), (True, False), (False, True)):
            declaration = Declaration("main", STANDARD_CATALOG, tree(0, add_text), data)
            r = Reconciler(version="1.0")
            snapshot = A2uiSnapshot()
            for message in r.render(declaration):
                snapshot.apply(message)
            declaration.root = tree(1, add_text, relative)
            (batch,) = r.render(declaration)
            updates = batch["updateComponents"]["components"]
            self.assertEqual(
                [
                    node["children"]["path"]
                    for node in updates
                    if node["component"] == "List"
                ],
                ["a1", "c1", "/b1"],
            )
            self.assertEqual(
                sum(node["component"] == "Text" for node in updates),
                case["unrelatedTexts"],
            )
            for node in updates:
                snapshot.apply(
                    {
                        "version": "1.0",
                        "updateComponents": {"surfaceId": "main", "components": [node]},
                    }
                )
            self.assertEqual(r.render(declaration), [])

    def test_replay(self) -> None:
        snapshot = A2uiSnapshot()
        case = fixture("snapshot")
        for message in case["messages"]:
            snapshot.apply(message)
        snapshot.apply(case["contextMap"])
        snapshot.apply(case["mergedChecks"])
        replay = snapshot.messages()
        self.assertEqual(replay[2]["updateDataModel"]["value"], case["expectedData"])
        custom = A2uiSnapshot()
        custom.apply(case["customChecks"]["valid"])
        before = custom.messages()
        for message in case["customChecks"]["invalid"]:
            with self.subTest(message=message), self.assertRaises(ValueError):
                custom.apply(message)
            self.assertEqual(custom.messages(), before)
        for component in case["invalidComponents"]:
            with self.subTest(component=component), self.assertRaises(ValueError):
                snapshot.apply(
                    {
                        "version": "1.0",
                        "updateComponents": {
                            "surfaceId": "main",
                            "components": [component],
                        },
                    }
                )
            self.assertEqual(snapshot.messages(), replay)
        invalid = fixture("invalid")
        for message in invalid["schema"] + invalid["state"] + case["messages"][:1]:
            with self.assertRaises(ValueError):
                snapshot.apply(message)
            self.assertEqual(snapshot.messages(), replay)
        fresh = A2uiSnapshot()
        for message in replay:
            fresh.apply(message)
        self.assertEqual(fresh.messages(), replay)
        for _ in range(2):
            fresh.apply({"version": "1.0", "deleteSurface": {"surfaceId": "main"}})
        fresh.apply(
            {
                "version": "1.0",
                "createSurface": {"surfaceId": "main", "catalogId": "test"},
            }
        )
        self.assertEqual(len(fresh.messages()), 1)

    def test_tuple_rows_preserve_unsubmitted_input(self) -> None:
        root = Node(
            "root", "TextField", {"label": "Name", "value": {"path": "/rows/0/name"}}
        )
        original = {"name": "Initial"}
        declaration = Declaration(
            "main",
            fixture("basic")["declaration"]["catalogId"],
            root,
            {"rows": (original,)},
        )
        reconciler = Reconciler(version="1.0")
        reconciler.render(declaration)
        declaration.data = {"rows": ({**original, "optional": None},)}
        with self.assertRaises(DeclarationError):
            reconciler.render(declaration)
        declaration.data = {"rows": [original]}
        self.assertEqual(reconciler.render(declaration), [])

    def test_custom_nested_slot_preserves_relative_draft(self) -> None:
        field = Node(
            "field", "TextField", {"label": "Name", "value": {"path": "profile/name"}}
        )
        root = Node(
            "root",
            "Badge",
            {"panels": [{}]},
            [Slot("/panels/0/child", "single", [field])],
        )
        declaration = Declaration("main", "urn:test:catalog", root, {"profile": {}})
        sites = (
            ("Badge", "panels.*.child", "child"),
            ("TextField", "value", "expression"),
        )
        reconciler = Reconciler(version="1.0")
        reconciler.render(declaration, sites)
        declaration.data = {"profile": {"optional": None}}
        with self.assertRaises(DeclarationError):
            reconciler.render(declaration, sites)

    def test_protected_array_index_limit_preserves_pending_edits(self) -> None:
        rows: list[Any] = [{"name": "Alice"}] + [0] * 10001
        declaration = Declaration(
            "main",
            fixture("basic")["declaration"]["catalogId"],
            Node(
                "root",
                "TextField",
                {"label": "Name", "value": {"path": "/rows/0/name"}},
            ),
            {"rows": rows},
        )
        r = Reconciler(version="1.0")
        client = A2uiSnapshot()
        for message in r.render(declaration):
            client.apply(message)
        rows[10000] = rows[10001] = 1
        for _ in range(2):
            with self.assertRaises(DeclarationError):
                r.render(declaration)
        rows[10001] = 0
        changes = r.render(declaration)
        self.assertEqual(
            changes,
            [
                {
                    "version": "1.0",
                    "updateDataModel": {
                        "surfaceId": "main",
                        "path": "/rows/10000",
                        "value": 1,
                    },
                }
            ],
        )
        client.apply(changes[0])

    def test_generated_action_protects_arguments_after_editor_closes(self) -> None:
        action = fixture("basic")["customAction"]
        sites = (
            ("Form", "value", "expression"),
            ("Form", "summary.functionCall", "expression"),
            ("Form", "summary.event.userMessage", "expression"),
            ("Form", "onSave", "literal"),
            ("Form", "onSave.functionCall", "expression"),
            ("Form", "onSave.event", "literal"),
            ("Form", "onSave.event.userMessage", "expression"),
            ("Form", "onSave.event.context", "fields"),
        )
        reconciler = Reconciler(version="1.0")

        def render(root: str, data: str) -> list[dict[str, Any]]:
            declaration = Declaration(
                "main", "urn:test:form", node(action[root]), action[data]
            )
            return reconciler.render(declaration, sites)

        render("editor", "before")
        with self.assertRaises(DeclarationError):
            render("checkRead", "rejected")
        with self.assertRaises(DeclarationError):
            render("labelRead", "rejected")
        with self.assertRaises(DeclarationError):
            render("confirmMessage", "rejected")
        with self.assertRaises(DeclarationError):
            render("confirm", "rejected")
        self.assertEqual(render("confirm", "after"), action["messages"])
        with self.assertRaises(DeclarationError):
            render("confirm", "rejected")
        render("display", "rejected")

    def test_nested_draft_delivery_validates_path_before_replay(self) -> None:
        root = node(fixture("draft-delivery")["views"]["nested"]["root"])
        r = Reconciler(version="1.0")
        d = Declaration(
            "main",
            STANDARD_CATALOG,
            root,
            {"rows": [{"n": i, "items": [{"name": str(i), "s": 0}]} for i in range(2)]},
        )
        r.render(d)
        d.data["rows"][0]["n"] = 2
        d.data["x" * 1025] = 1
        with self.assertRaises(DeclarationError):
            r.render(d)
        del d.data["x" * 1025]
        d.data["x" * 1024] = 1
        patches = {
            m["updateDataModel"]["path"]: m["updateDataModel"]["value"]
            for m in r.render(d)
        }
        self.assertEqual(patches, {"/rows/0/n": 2, "/" + "x" * 1024: 1})

    def test_draft_delivery_rechecks_only_possible_row_collisions(self) -> None:
        from unittest.mock import patch

        from omochi_ui.reconcile import _InputHistory, _update_at_pointer

        root = node(fixture("draft-delivery")["views"]["nested"]["root"])
        rows = [
            {
                "n": 0,
                "items": [{"name": str(i)}],
            }
            for i in range(400)
        ]
        declaration = Declaration("main", STANDARD_CATALOG, root, {"rows": rows})
        reconciler = Reconciler(version="1.0")
        reconciler.render(declaration)
        for row in rows[1:-1]:
            row["n"] = 1
        checkpoints = []
        retain_templates = _InputHistory.retain_templates

        def track(history, before, after, *, before_patch=False):
            if before_patch:
                checkpoints.append(True)
            return retain_templates(history, before, after, before_patch=before_patch)

        with (
            patch.object(_InputHistory, "retain_templates", track),
            patch(
                "omochi_ui.reconcile._update_at_pointer", wraps=_update_at_pointer
            ) as replay,
        ):
            messages = reconciler.render(declaration)
        self.assertEqual(len(messages), 398)
        self.assertEqual(checkpoints, [])
        self.assertEqual(replay.call_count, 0)

    def test_replay_anonymous_row_shifts_without_cloning_the_model(self) -> None:
        from unittest.mock import patch

        from omochi_ui.reconcile import _InputHistory, _update_at_pointer

        root = node(fixture("draft-delivery")["views"]["nested"]["root"])
        rows = [{"n": i, "items": [{"name": "x"}]} for i in range(400)]
        before = Declaration("main", STANDARD_CATALOG, root, {"rows": rows})
        after = replace(
            before, data={"rows": [{**row, "n": i + 1} for i, row in enumerate(rows)]}
        )
        reconciler = Reconciler(version="1.0")
        reconciler.render(before)
        retain = _InputHistory.retain_templates
        full_checks = 0

        def track(history, before, after, *, before_patch=False):
            nonlocal full_checks
            if before_patch:
                full_checks += 1
            return retain(history, before, after, before_patch=before_patch)

        with (
            patch.object(_InputHistory, "retain_templates", track),
            patch(
                "omochi_ui.reconcile._update_at_pointer", wraps=_update_at_pointer
            ) as replay,
        ):
            messages = reconciler.render(after)
        self.assertEqual(len(messages), len(rows))
        self.assertGreaterEqual(replay.call_count, len(rows))
        self.assertEqual(full_checks, 0)
        self.assertTrue(
            all(
                call.kwargs.get("owned") or call.kwargs.get("copy_path")
                for call in replay.call_args_list
            )
        )

    def test_row_id_validation_uses_live_template_registrations(self) -> None:
        cases = fixture("draft-delivery")["mapIdChanges"]
        prospective = Reconciler(version="1.0")
        writer = Declaration(
            "main",
            STANDARD_CATALOG,
            node(cases["prospectiveWriter"]),
            cases["prospectiveBefore"],
        )
        prospective.render(writer)
        prospect = replace(
            writer,
            root=node(cases["prospectiveRoot"]),
            data=cases["prospectiveAfter"],
        )
        self.assertTrue(prospective.render(prospect))
        prospective.sync_data("main", cases["prospectiveConfirmed"])
        self.assertEqual(
            [m["updateDataModel"] for m in prospective.render(prospect)],
            [{"surfaceId": "main", "path": "/n", "value": 0}],
        )
        r = Reconciler(version="1.0")
        mounted = Declaration(
            "main", STANDARD_CATALOG, node(cases["readOnlyRoot"]), cases["hidden"]
        )
        r.render(mounted)
        hidden = replace(mounted, root=node("loadingText"))
        r.render(hidden)
        r.sync_data("main", cases["confirmed"])
        self.assertEqual(
            [m["updateDataModel"] for m in r.render(hidden)],
            [{"surfaceId": "main", "path": "/n", "value": 0}],
        )

        r = Reconciler(version="1.0")
        before = Declaration(
            "main", STANDARD_CATALOG, node("mapWithName"), cases["beforeRedirect"]
        )
        r.render(before)
        redirect = replace(
            before, root=node("redirectMap"), data=cases["unsafeRedirect"]
        )
        with self.assertRaisesRegex(DeclarationError, "integer row ID"):
            r.render(redirect)
        self.assertEqual(r.render(before), [])
        safe = replace(redirect, data=cases["safeRedirect"])
        self.assertTrue(r.render(safe))
        self.assertEqual(r.render(safe), [])

    def test_row_ownership_for_vacancies_and_prospective_rows(self) -> None:
        delivery = fixture("draft-delivery")
        cases, maps = delivery["rowVacancies"], delivery["mapIdChanges"]
        root = node(delivery["views"]["absolute"]["root"])
        for hidden in (False, True):
            reconciler = Reconciler(version="1.0")
            before = Declaration("main", STANDARD_CATALOG, root, cases["named"])
            reconciler.render(before)
            target = replace(before, root=node("loadingText")) if hidden else before
            if hidden:
                reconciler.render(target)
            changes = reconciler.render(replace(target, data=cases["namedFilled"]))
            self.assertEqual(
                [m["updateDataModel"] for m in changes],
                [
                    {"surfaceId": "main", "path": "/rows/A/id", "value": "A"},
                    {"surfaceId": "main", "path": "/rows/A/caption", "value": "note"},
                ],
            )

        standalone = Reconciler(version="1.0")
        old_field = Declaration(
            "main", STANDARD_CATALOG, node(cases["standaloneWriter"]), cases["named"]
        )
        standalone.render(old_field)
        with self.assertRaisesRegex(DeclarationError, "edited row identity changed"):
            standalone.render(
                replace(
                    old_field,
                    root=node(cases["namedWriter"]),
                    data=cases["namedFilled"],
                )
            )
        self.assertEqual(standalone.render(old_field), [])
        history = cases["retainedMapHistory"]

        def screen(step: list[str]) -> Declaration:
            view, data = step
            return replace(old_field, root=node(cases[view]), data=cases[data])

        for step in history["history"]:
            standalone.render(screen(step))
        with self.assertRaisesRegex(DeclarationError, history["error"]):
            standalone.render(screen(history["next"]))
        with self.assertRaisesRegex(DeclarationError, history["error"]):
            standalone.render(screen(history["display"]))
        with self.assertRaisesRegex(DeclarationError, history["error"]):
            standalone.render(screen(history["label"]))
        self.assertEqual(standalone.render(screen(history["history"][-1])), [])
        standalone.render(screen(history["static"]))

        for unsafe in (True, False):
            runtime = Reconciler(version="1.0")
            before = Declaration(
                "main",
                STANDARD_CATALOG,
                node(delivery["views"]["nested"]["root"]),
                cases["nestedNamedBefore" if unsafe else "nestedNamedSafeBefore"],
            )
            after = replace(
                before,
                data=cases["nestedNamedUnsafe" if unsafe else "nestedNamedSafeAfter"],
            )
            runtime.render(before)
            if unsafe:
                with self.assertRaisesRegex(
                    DeclarationError, "ambiguous intermediate array rows"
                ):
                    runtime.render(after)
                self.assertEqual(runtime.render(before), [])
            else:
                self.assertEqual(
                    [
                        (p["path"], p["value"])
                        for m in runtime.render(after)
                        if (p := m.get("updateDataModel"))
                    ],
                    [("/rows/0/items/A/id", "A"), ("/rows/0/items/A/caption", "note")],
                )

        for synchronized in (False, True):
            reconciler = Reconciler(version="1.0")
            before = Declaration("main", STANDARD_CATALOG, root, cases["array"])
            reconciler.render(before)
            hidden = replace(before, root=node("loadingText"))
            reconciler.render(hidden)
            filled = replace(hidden, data=cases["arrayFilled"])
            if synchronized:
                reconciler.sync_data("main", filled.data)
            else:
                reconciler.render(filled)
            self.assertTrue(
                reconciler.render(replace(filled, data=cases["arrayReplaced"]))
            )

        reconciler = Reconciler(version="1.0")
        writer = Declaration(
            "main",
            STANDARD_CATALOG,
            node(maps["prospectiveWriter"]),
            maps["prospectiveBefore"],
        )
        reconciler.render(writer)
        rejected = replace(
            writer, root=node(maps["prospectiveRoot"]), data=cases["collectionChanged"]
        )
        with self.assertRaisesRegex(DeclarationError, "integer row ID"):
            reconciler.render(rejected)
        self.assertEqual(reconciler.render(writer), [])

        writer = replace(writer, data=cases["parentBefore"])
        writer.root.props["value"]["path"] = "/parent/rows/0/name"
        view = replace(writer, root=node(maps["prospectiveRoot"]))
        view.root.slots[0].data_path = "/parent/rows"
        reconciler = Reconciler(version="1.0")
        reconciler.render(writer)
        reconciler.render(view)
        reconciler.sync_data("main", cases["parentConfirmed"])
        self.assertEqual(reconciler.render(view), [])

    def test_replays_python_tuple_rows_after_sync(self) -> None:
        root = node(fixture("draft-delivery")["views"]["nested"]["root"])
        rows = [{"n": 0, "items": [{"name": str(i)}]} for i in range(4)]
        rows[0]["id"] = 0
        rows[1]["id"] = 1
        rows[2]["items"] = rows[3]["items"]
        rows[3]["n"] = 1
        before = Declaration("main", STANDARD_CATALOG, root, {"rows": rows})
        after = deepcopy(rows)
        after[1]["n"] = 1
        after[2]["n"] = 1
        after[3]["n"] = 2

        def render(container):
            reconciler = Reconciler(version="1.0")
            reconciler.render(before)
            reconciler.sync_data("main", {"rows": container})
            messages = reconciler.render(replace(before, data={"rows": after}))
            return [message["updateDataModel"]["path"] for message in messages]

        self.assertEqual(render(rows), ["/rows/1/n", "/rows/3/n", "/rows/2/n"])
        self.assertEqual(render(tuple(rows)), render(rows))

    def test_draft_delivery(self) -> None:
        cases = fixture("draft-delivery")
        independent = Reconciler(version="1.0")
        snapshot = A2uiSnapshot()
        for a, z in [(50, 120), (120, 50)]:
            view = Declaration(
                "main",
                STANDARD_CATALOG,
                node(cases["independentLists"]),
                {"page": {"query": "", "a": [None] * a, "z": [None] * z}},
            )
            for message in independent.render(view):
                snapshot.apply(message)
        for case in cases["rowIds"]:
            d = Declaration(
                "main",
                STANDARD_CATALOG,
                Node("root", "Text", {"text": "Hello"}),
                {"rows": [{"id": case["value"]}]},
            )
            r = Reconciler(version="1.0")
            if case["valid"]:
                r.render(d)
            else:
                with self.assertRaisesRegex(DeclarationError, "integer row ID"):
                    r.render(d)
        sources = {c.get("name"): c for c in fixture("data-model")}

        def reject(r: Reconciler, declaration: Declaration, reason: str) -> None:
            with self.assertRaises(DeclarationError) as caught:
                r.render(declaration)
            self.assertEqual(str(caught.exception), reason)

        def patches(messages: list[dict[str, Any]]) -> list[list[Any]]:
            return [
                [p["path"], p["value"]]
                for m in messages
                if (p := m.get("updateDataModel"))
            ]

        sources.update(cases["views"])
        sample = cases["inputNamedId"]
        input_runtime = Reconciler(version="1.0")
        form = Declaration(
            "main",
            STANDARD_CATALOG,
            Node("root", "Text", {"text": "Hello"}),
            sample["before"],
        )
        input_runtime.render(form)
        input_runtime.sync_data("main", sample["client"])
        self.assertEqual(patches(input_runtime.render(form)), sample["patches"])
        for c in cases["transitions"]:
            with self.subTest(case=c):
                r = Reconciler(version="1.0")
                source = sources[c["source"]]
                previous = Declaration(
                    "main",
                    BASIC_CATALOG.id,
                    node(source["root"]),
                    c["before"],
                    locals=c.get("locals", {}),
                )
                r.render(previous)
                for i in range(c["loading"]):
                    loading = replace(
                        previous,
                        root=node(c["viaRoot"])
                        if "viaRoot" in c
                        else Node("root", "Text", {"text": f"Loading {i}"}),
                        data=c.get("via", c["before"]),
                        locals=c.get("viaLocals", previous.locals),
                    )
                    if "unsafeVia" in c:
                        reject(r, replace(loading, data=c["unsafeVia"]), c["error"])
                        self.assertEqual(r.render(previous), [])
                    previous = loading
                    middle = patches(r.render(previous))
                    if "loadingPatches" in c:
                        self.assertEqual(middle, c["loadingPatches"])
                for step in c.get("steps", ()):
                    previous = replace(
                        previous,
                        root=node(step["root"]),
                        data=step.get("data", previous.data),
                    )
                    self.assertEqual(patches(r.render(previous)), step["patches"])
                for data in c.get("syncs", ()):
                    r.sync_data("main", data)
                    previous = replace(previous, data=data)
                confirm = replace(
                    previous, root=node(source.get("afterRoot", source["root"]))
                )
                if "unsafe" in c:
                    unsafe_root = (
                        node(c["unsafeRoot"]) if "unsafeRoot" in c else confirm.root
                    )
                    reject(
                        r,
                        replace(confirm, root=unsafe_root, data=c["unsafe"]),
                        c["error"],
                    )
                    self.assertEqual(r.render(previous), [])
                self.assertEqual(
                    patches(r.render(replace(confirm, data=c["retry"]))), c["patches"]
                )

        for c in cases["rows"]:
            with self.subTest(case=c):
                r = Reconciler(version="1.0")
                edits = Declaration(
                    "main",
                    BASIC_CATALOG.id,
                    node(sources["edit a sibling column"]["root"]),
                    {"rows": c["before"]},
                )
                r.render(edits)
                updated = replace(edits, data={"rows": c["after"]})
                if c["patches"] is None:
                    reject(r, updated, c["error"])
                    self.assertEqual(r.render(edits), [])
                else:
                    self.assertEqual(patches(r.render(updated)), c["patches"])

    def test_all_small_anonymous_row_orders(self) -> None:
        # An independent oracle for the public message sequence. Enumerate
        # all orders of up to four writes and keep the first collision-free one.
        source = next(
            c for c in fixture("data-model") if c.get("name") == "edit a sibling column"
        )
        root = node(source["root"])
        states = list(product(range(2), repeat=2))
        for before, after in product(
            permutations(states, 2), product(states, repeat=2)
        ):
            with self.subTest(before=before, after=after):
                moves = [
                    (i, j)
                    for i, j in product(range(2), repeat=2)
                    if before[i][j] != after[i][j]
                ]
                expected = None
                for order in permutations(moves):
                    rows = [list(row) for row in before]
                    for i, j in order:
                        rows[i][j] = after[i][j]
                        if rows[0] == rows[1]:
                            break
                    else:
                        expected = [
                            (f"/rows/{i}/{'ab'[j]}", after[i][j]) for i, j in order
                        ]
                        break
                r = Reconciler(version="1.0")
                previous = Declaration(
                    "main",
                    BASIC_CATALOG.id,
                    root,
                    {"rows": [dict(zip("ab", row, strict=True)) for row in before]},
                )
                r.render(previous)
                updated = replace(
                    previous,
                    data={"rows": [dict(zip("ab", row, strict=True)) for row in after]},
                )
                if expected is None:
                    with self.assertRaises(DeclarationError):
                        r.render(updated)
                    self.assertEqual(r.render(previous), [])
                else:
                    self.assertEqual(
                        [
                            (p["path"], p["value"])
                            for m in r.render(updated)
                            if (p := m.get("updateDataModel"))
                        ],
                        expected,
                    )

    def test_data(self) -> None:
        for case in fixture("data-model"):
            ir = fixture("basic")["declaration"]
            declaration = Declaration(
                "main",
                case.get("catalogId", ir["catalogId"]),
                node(ir["root"]),
                case["before"],
            )
            reconciler = Reconciler(version="1.0")
            if "binding" in case:
                declaration.root = Node(
                    "root",
                    "TextField",
                    {"label": "Input", "value": {"path": case["binding"]}},
                )
            if "locals" in case:
                declaration.locals = case["locals"]
            if "root" in case:
                declaration.root = node(case["root"])
            initial = reconciler.render(declaration)
            if "initialMessages" in case:
                self.assertEqual(initial, case["initialMessages"])
            client = A2uiSnapshot()
            if "edit" in case:
                for message in initial:
                    client.apply(message)
                edit = case["edit"]
                for message in edit if isinstance(edit, list) else [edit]:
                    client.apply(message)
                rejected = replace(
                    declaration,
                    root=node(case["afterRoot"])
                    if "afterRoot" in case
                    else declaration.root,
                    data=case["rejected"],
                )
                if "beforeSync" in case:
                    synced = Reconciler(version="1.0")
                    declaration.data = case["beforeSync"]
                    synced.render(declaration)
                    synced.sync_data("main", case["before"])
                    with self.assertRaises(DeclarationError):
                        synced.render(rejected)
                with self.assertRaises(DeclarationError):
                    reconciler.render(rejected)
                declaration.data = case["before"]
                self.assertEqual(reconciler.render(declaration), [])
                if "viaRoot" in case:
                    intermediate = replace(declaration, root=node(case["viaRoot"]))
                    for message in reconciler.render(intermediate):
                        client.apply(message)
                    with self.assertRaises(DeclarationError):
                        reconciler.render(rejected)
                    self.assertEqual(reconciler.render(intermediate), [])
            if "afterRoot" in case:
                declaration.root = node(case["afterRoot"])
            declaration.data = case["after"]
            changes = reconciler.render(declaration)
            self.assertEqual(changes, case["messages"])
            if "edit" in case:
                if "afterRoot" in case:
                    with self.assertRaises(DeclarationError):
                        reconciler.render(rejected)
                    self.assertEqual(reconciler.render(declaration), [])
                    with self.assertRaises(DeclarationError):
                        reconciler.render(rejected)
                for message in changes:
                    client.apply(message)
                model = client.messages()[2]["updateDataModel"]["value"]
                key = case.get("expectedKey", "inputs")
                self.assertEqual(
                    model if key is None else model[key], case["expectedInputs"]
                )

                if "confirmed" in case:
                    declaration.data = case["confirmed"]
                    for message in reconciler.render(declaration):
                        client.apply(message)
                    value = client.messages()[2]["updateDataModel"]["value"]
                    self.assertEqual(value["profile"], case["confirmed"]["profile"])

    def test_non_json_data_never_becomes_a_replay_or_diff_baseline(self) -> None:
        r = Reconciler(version="1.0")
        d = Declaration("main", "urn:test", Node("root", "Panel"), {"price": 1})
        snapshot = A2uiSnapshot()
        for message in r.render(d):
            snapshot.apply(message)
        replay = snapshot.messages()
        for value in ({1: "tea"}, Decimal("1.25"), Decimal("1.0")):
            d.data["price"] = value
            with self.assertRaises(DeclarationError):
                r.render(d)
            for kind, update in (
                (
                    "createSurface",
                    {"surfaceId": "new", "catalogId": "urn:test", "dataModel": d.data},
                ),
                (
                    "updateDataModel",
                    {"surfaceId": "main", "path": "/price", "value": value},
                ),
            ):
                with self.assertRaises(ValueError):
                    snapshot.apply({"version": "1.0", kind: update})
                self.assertEqual(snapshot.messages(), replay)
        d.data["price"] = 1.25
        [message] = r.render(d)
        snapshot.apply(message)
        self.assertEqual(
            json.loads(json.dumps(snapshot.messages()))[-1]["updateDataModel"]["value"][
                "price"
            ],
            1.25,
        )

    def test_independent_model_rows(self) -> None:
        row = {"n": 1}
        snapshot = A2uiSnapshot()
        create = {
            "surfaceId": "s",
            "catalogId": "test",
            "dataModel": {"rows": [row, row]},
        }
        with self.assertRaises(ValueError):
            snapshot.apply(
                {
                    "version": "1.0",
                    "createSurface": {**create, "metadata": {"extensions": []}},
                }
            )
        snapshot.apply({"version": "1.0", "createSurface": create})
        snapshot.apply(
            {
                "version": "1.0",
                "updateDataModel": {"surfaceId": "s", "path": "/rows/0/n", "value": 2},
            }
        )
        self.assertEqual(
            snapshot.messages()[1]["updateDataModel"]["value"]["rows"],
            [{"n": 2}, {"n": 1}],
        )
