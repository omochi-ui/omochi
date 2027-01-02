"""Check actual native-generated Python bindings with both supported checkers.

Build the native CLI first, then run with mypy and pyright installed:
    python scripts/test-catalog-types.py
"""

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SDK = ROOT / "packages/sdk/python/src"
CLI = ROOT / "crates/target/debug/omochi-ui"
ENV = {**os.environ, "MYPYPATH": str(SDK), "PYTHONPATH": str(SDK)}
BADGE = {
    "allOf": [
        {
            "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/ComponentCommon"
        }
    ],
    "properties": {
        "label": {"type": "string"},
        "id": {"type": "string"},
        "metadata": {"type": "string"},
        "catalogId": {"type": "string"},
        "target": {
            "oneOf": [
                {
                    "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/ComponentId"
                },
                {"enum": [None]},
            ]
        },
        "title": {
            "anyOf": [
                {"enum": [None]},
                {
                    "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/DynamicString"
                },
            ]
        },
        "tone": {"enum": ["info", "warning"]},
        "rule": {
            "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/CheckRule"
        },
        "caption": {
            "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/AccessibilityAttributes"
        },
        "byName": {
            "type": "object",
            "properties": {"fixed": {"type": "string"}},
            "additionalProperties": {
                "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/ComponentId"
            },
        },
        "byChild": {
            "allOf": [
                {
                    "type": "object",
                    "additionalProperties": {
                        "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/Child"
                    },
                },
                {
                    "type": "object",
                    "properties": {"selected": {"type": "string"}},
                    "additionalProperties": {"type": "string"},
                },
            ]
        },
        "self": {"type": "string"},
        "data-label": {"type": "string"},
        "details": {"type": "object", "properties": {"key": {"type": "string"}}},
    },
    "required": ["label"],
}
SETUP = """from catalog import {constant}, {catalog_name}UI
ui = {catalog_name}UI("main", {constant}, lambda *args: "unused")
assert ui.catalog is {constant}
assert {constant}.id == "urn:test:typing"
assert {constant}.name == "{catalog_name}"
assert {constant}.ui_type is {catalog_name}UI
"""
POSITIVE = """from catalog import BadgeProps
props: BadgeProps = {"label": "hello","accessibility":{"hidden":True}, "tone": "info", "self": "self", "data-label": "literal", "details": {"key": "Enter"}}
ui.component("Badge", key="badge", **props)
ui.component(component="Badge", key="keyword", label="hello", self="self")
nodes = ui.build().root.slots[0].nodes
assert [(node.component, node.key, node.props) for node in nodes] == [
    ("Badge", "badge", props),
    ("Badge", "keyword", {"label": "hello", "self": "self"}),
]
"""
NEGATIVE = """from catalog import BadgeProps
ui.component("Badge", key="missing")  # error: required label
ui.component("Badge", key="wrong", label=1)  # error: label type
ui.component("Badge", key="enum", label="hello", tone="bad")  # error: enum
ui.component("Badge", key="extra", label="hello", typo=True)  # error: unknown prop
ui.component("Badge", key="self", label="hello", self=1)  # error: literal self prop
wrong_access: BadgeProps = {"label":"hello","accessibility":{"label":False}}  # error: accessibility label
invalid: BadgeProps = {"label": "hello", "data-label": 1}  # error: literal-key type
ui.component("Missing", key="unknown")  # error: unknown component
ui.component("Text", key="builtin", text="hello")  # error: outside catalog
"""


def check(checker: str, directory: Path) -> None:
    base = [sys.executable, "-m", checker]
    if checker == "mypy":
        base += ["--follow-imports=silent"]
    # Include the generated declaration explicitly: import-only checking can
    # hide broken overloads/overrides when imported-module checking is silent.
    subprocess.run(
        [*base, "catalog.py", "positive.py"],
        cwd=directory,
        env=ENV,
        check=True,
    )
    args = [*base, "catalog.py", "negative.py"]
    if checker == "pyright":
        args += ["--outputjson"]
    result = subprocess.run(
        args, check=False, cwd=directory, env=ENV, text=True, capture_output=True
    )
    source = (directory / "negative.py").read_text().splitlines()
    expected = {i for i, line in enumerate(source, 1) if "# error:" in line}
    if checker == "mypy":
        errors = re.findall(r"^(.+?):(\d+): error:", result.stdout, re.MULTILINE)
        actual = {(Path(file).name, int(line)) for file, line in errors}
    else:
        errors = json.loads(result.stdout)["generalDiagnostics"]
        actual = {
            (Path(item["file"]).name, item["range"]["start"]["line"] + 1)
            for item in errors
            if item["severity"] == "error"
        }
    expected_errors = {("negative.py", line) for line in expected}
    if result.returncode != 1 or actual != expected_errors:
        raise AssertionError(
            f"{checker}: expected {sorted(expected_errors)}, got {sorted(actual)}\n"
            f"{result.stdout}\n{result.stderr}"
        )
    print(
        f"{checker}: {directory.name}: all {len(expected)} invalid uses rejected",
        flush=True,
    )


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="omochi-catalog-typing-") as temporary:
        scoped = Path(temporary) / "scoped-values"
        scoped.mkdir()
        subprocess.run(
            [
                str(CLI),
                "generate",
                "catalog",
                "--catalog",
                str(ROOT / "spec/fixtures/catalog-scoped-values/catalog.json"),
                "--python",
                str(scoped / "catalog.py"),
            ],
            check=True,
        )
        (scoped / "positive.py").write_text(
            (ROOT / "tests/native/fixtures/catalog-scoped-values.py").read_text()
        )
        (scoped / "negative.py").write_text(
            "from catalog import PanelProps\n"
            'invalid: PanelProps = {"binding": None}  # error: missing required fields\n'
        )
        for checker in ("mypy", "pyright"):
            check(checker, scoped)

        rejected = Path(temporary) / "reserved-key"
        rejected.mkdir()
        outputs = [
            rejected / f"catalog.{extension}" for extension in ("ts", "py", "rs")
        ]
        for output in outputs:
            output.write_text("existing")
        result = subprocess.run(
            [
                str(CLI),
                "generate",
                "catalog",
                "--catalog",
                str(ROOT / "spec/fixtures/catalog-builder-key.json"),
                "--python",
                str(outputs[1]),
                "--rust",
                str(outputs[2]),
            ],
            check=False,
            cwd=ROOT,
            text=True,
            capture_output=True,
        )
        assert result.returncode != 0, (
            "Python accepted a builder-reserved component property"
        )
        assert 'component "Shortcut", property "key"' in result.stderr, result.stderr
        assert "reserved for the Python builder's node key" in result.stderr, (
            result.stderr
        )
        assert [output.read_text() for output in outputs] == ["existing"] * 3
        for name, components, title, name_override in [
            ("empty", {}, "TestCatalog", None),
            ("single", {"Badge": BADGE}, "TestCatalog", None),
            (
                "multiple",
                {
                    "Badge": BADGE,
                    "RequiredOnly": {
                        "required": ["metadata", "catalogId", "accessibility", "checks"]
                    },
                    "Target": {
                        "allOf": [
                            {
                                "properties": {"id": {}, "component": {}},
                                "additionalProperties": {
                                    "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/ComponentId"
                                },
                            },
                            {
                                "properties": {"target": {"type": "string"}},
                                "required": ["another"],
                            },
                        ]
                    },
                    "Product": {
                        "properties": {
                            "@metadata": {"type": "object"},
                            "@catalogId": {"type": "string"},
                            "plain": {
                                "$ref": "https://example.com/products.json#/$defs/Child"
                            },
                            "caption": {
                                "$ref": "common_types.json#/$defs/DataBinding",
                                "properties": {"@path": {"enum": ["/title", "/name"]}},
                            },
                            "rank": {
                                "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/DynamicNumber"
                            },
                            "groups": {
                                "type": "array",
                                "items": {
                                    "oneOf": [
                                        {
                                            "type": "array",
                                            "items": {
                                                "$ref": "common_types.json#/$defs/Child"
                                            },
                                        },
                                        {
                                            "type": "object",
                                            "properties": {
                                                "componentId": {
                                                    "$ref": "common_types.json#/$defs/Child"
                                                },
                                                "path": {"type": "string"},
                                                "extra": {
                                                    "$ref": "common_types.json#/$defs/Child"
                                                },
                                                "caption": {
                                                    "$ref": "common_types.json#/$defs/DataBinding"
                                                },
                                            },
                                            "required": ["componentId", "path"],
                                        },
                                    ]
                                },
                            },
                            "targets": {
                                "type": "array",
                                "items": {
                                    "oneOf": [
                                        {"type": "boolean"},
                                        {"$ref": "common_types.json#/$defs/Child"},
                                    ]
                                },
                            },
                            "@accessibility": {
                                "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/AccessibilityAttributes"
                            },
                            "interaction": {
                                "allOf": [
                                    {
                                        "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/Action"
                                    },
                                    {"type": "object", "additionalProperties": {}},
                                ]
                            },
                            "binding": {
                                "oneOf": [
                                    {"enum": ["on", "off"]},
                                    {
                                        "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/DataBinding"
                                    },
                                ]
                            },
                        },
                        "required": ["@accessibility", "@metadata", "@catalogId"],
                    },
                    "Mixed": {
                        "allOf": [
                            {
                                "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/ComponentCommon"
                            },
                            {"properties": {"accessibility": {"type": "object"}}},
                        ]
                    },
                    "Empty": {
                        "allOf": [
                            {
                                "$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/Checkable"
                            }
                        ],
                        "properties": {
                            "checks": {"type": "string"},
                            "accessibility": {"type": "string"},
                        },
                    },
                },
                "TestCatalog",
                None,
            ),
            ("ui-title", {"Badge": BADGE}, "UI", None),
            ("ui-name-override", {"Badge": BADGE}, "TestCatalog", "UI"),
        ]:
            directory = Path(temporary) / name
            directory.mkdir()
            (directory / "common_types.json").write_text(
                json.dumps(
                    {
                        "$id": "https://a2ui.org/specification/v1_0/common_types.json",
                        "$defs": {
                            "Child": {"type": "string"},
                            "DataBinding": {"type": "object"},
                        },
                    }
                )
            )
            # Exercise Pyright's own targeted suppression independently of mypy's.
            (directory / "pyrightconfig.json").write_text(
                json.dumps(
                    {
                        "enableTypeIgnoreComments": False,
                        "extraPaths": [str(SDK)],
                    }
                )
            )
            (directory / "input.json").write_text(
                json.dumps(
                    {
                        "$id": "https://example.com/products.json",
                        "$defs": {"Child": {"type": "string"}},
                        "protocolVersion": "1.0",
                        "catalogId": "urn:test:typing",
                        "title": title,
                        "components": components,
                    }
                )
            )
            subprocess.run(
                [
                    str(CLI),
                    "generate",
                    "catalog",
                    "--catalog",
                    str(directory / "input.json"),
                    "--python",
                    str(directory / "catalog.py"),
                    *(["--name", name_override] if name_override else []),
                ],
                cwd=ROOT,
                check=True,
            )
            catalog_name = name_override or title
            positive = SETUP.format(
                constant=catalog_name.upper(), catalog_name=catalog_name
            )
            negative = positive
            if components:
                positive += POSITIVE
                basic = """from omochi_ui import BASIC_CATALOG, UI as BasicUI
basic = BasicUI("main", BASIC_CATALOG, lambda *args: "unused")
basic.text("hello", key="label")
"""
                positive += (
                    basic
                    + 'basic.component("Button", key="btn", child="label", action={"event": {"name": "ok"}})\n'
                )
                negative += (
                    basic
                    + 'basic.component("Button", key="btn", child="label")  # error: missing action\n'
                )

                negative += NEGATIVE
            else:
                positive += "assert ui.build().root.slots[0].nodes == []\n"
                negative += (
                    'ui.component("Badge", key="unknown")  # error: empty catalog\n'
                )
                negative += 'ui.component("Text", key="builtin", text="hello")  # error: empty catalog\n'
            if name == "multiple":
                positive += 'other = TestCatalogUI("other", TESTCATALOG, lambda *args: "unused")\n'
                positive += 'other.component("Empty", key="empty")\n'
                positive += """from omochi_ui.reconcile import Reconciler
other.component("Empty", key="a", accessibility="private", checks="private")
from catalog import EmptyProps
common_props: EmptyProps = {"@checks": [{"condition": {"path": "/ok"}}]}
other.component("Empty", key="x61", **common_props)
other.component("Badge", key="b", label="L", rule={"condition": {"path": "/valid"}},
    metadata="display", catalogId="private", target="x61", title={"path": "/title"},
    byChild={"selected": "x61", "other": "x61"}, caption={"label": {"path": "/title"}}, byName={"selected": "x61", "fixed": "x61", "~3": "a"})
other.component("RequiredOnly",key="c", metadata="display", catalogId="private", accessibility={},checks=[])
other.component("Target",key="d", target="x61",another="x61")
from catalog import ProductProps, MixedProps
product: ProductProps = {"@accessibility":{"label":"Hi"}, "binding":{"path":"/input"},
    "plain":"a", "caption":{"path":"/title"}, "groups":[["a"], {"componentId":"a","path":"a","extra":"a","caption":{"path":"/title"}}],
    "@metadata":{"extensions":{"sample":True}}, "@catalogId":TESTCATALOG.id, "targets":[False, "a"],
    "interaction":{"event":{"name":"go","context":{"@call":"@index","input":{"path":"/state"}}, "userMessage":{"path":"/name"}}}}
other.component("Product",key="e", **product)
mixed: MixedProps = {"accessibility":{"label":{"path":"literal"}}, "@accessibility":{"label":{"path":"/label"}}}
other.component("Mixed",key="f", **mixed)
declaration = other.build()
assert declaration.root.slots[0].nodes[0].props == {}
messages = Reconciler(version="1.0").render(declaration, TESTCATALOG.wire_sites)
empty = messages[1]["updateComponents"]["components"][1]
assert empty["checks"] == empty["accessibility"] == "private"
checked = messages[1]["updateComponents"]["components"][2]
assert "checks" not in checked and checked["@checks"] == [{"condition": {"@path": "/ok"}}]
badge = messages[1]["updateComponents"]["components"][3]
assert badge["byChild"] == {"selected": "x783631", "other": "x783631"}
assert badge["target"] == "x783631" and badge["title"] == {"@path": "/title"}
required, target, encoded, both = messages[1]["updateComponents"]["components"][4:8]
assert required["accessibility"] == {} and required["checks"] == []
assert required["metadata"] == "display" and required["catalogId"] == "private"
assert target["target"] == target["another"] == "x783631"
assert encoded["@accessibility"]["label"] == "Hi"
assert encoded["@metadata"] == {"extensions":{"sample":True}}
assert encoded["@catalogId"] == TESTCATALOG.id
assert encoded["targets"] == [False, "x61"]
assert encoded["plain"] == "a" and encoded["caption"] == {"@path":"/title"}
assert encoded["groups"] == [["x61"], {"componentId":"x61","path":"a","extra":"x61","caption":{"@path":"/title"}}]
from omochi_ui.ir import Declaration, Node, Slot
from omochi_ui.errors import DeclarationError
row = Node("row", "Product", {"rank":{"call":"@index","args":{}}})
root = Node("root", "Product", {"groups":[[], {"componentId":"row","path":"/b"}]},
            [Slot("/groups/0","template",[row],"/a")])
table = Declaration("main", TESTCATALOG.id, root, {})
renderer = Reconciler(version="1.0")
renderer.render(table, TESTCATALOG.wire_sites)
root.props["groups"][1] = ["row"]
try:
    renderer.render(table, TESTCATALOG.wire_sites)
except DeclarationError as error:
    assert "@index outside a template" in str(error)
else:
    raise AssertionError("static reference admitted a template index")
assert encoded["binding"] == {"@path":"/input"}
assert encoded["interaction"]["event"]["context"] == {"@call":"@index","input":{"@path":"/state"}}
assert encoded["interaction"]["event"]["userMessage"] == {"@path":"/name"}
assert both["accessibility"]["label"] == {"path":"literal"}
assert both["@accessibility"]["label"] == {"@path":"/label"}
assert badge["metadata"] == "display" and badge["catalogId"] == "private"
assert badge["rule"]["condition"] == {"@path": "/valid"}
assert badge["caption"]["label"] == {"@path": "/title"}
assert badge["byName"] == {"selected": "x783631", "fixed": "x61", "~3": "x61"}
"""
                negative += 'ui.component("Empty", key="extra", label="hello")  # error: wrong overload props\n'
            (directory / "positive.py").write_text(positive)
            (directory / "negative.py").write_text(negative)
            for checker in ("mypy", "pyright"):
                check(checker, directory)
            subprocess.run(
                [sys.executable, "-B", "positive.py"],
                cwd=directory,
                env=ENV,
                check=True,
            )


if __name__ == "__main__":
    main()
