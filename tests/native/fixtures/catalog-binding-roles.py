import json

from catalog import BINDINGROLES, BindingRolesUI
from omochi_ui.catalog import V1CheckRule
from omochi_ui.reconcile import Reconciler

ui = BindingRolesUI("main", BINDINGROLES, lambda *args: "unused")
label = {"path": "/literal"}
caption = {"path": "/title"}
rule: V1CheckRule = {"condition": {"path": "/valid"}, "message": "Check"}
ui.component(
    "Panel",
    key="a",
    caption=caption,
    label=label,
    name={
        "call": "getIcon",
        "args": {"icon": {"path": "/icon"}},
        "returnType": "string",
    },
    targets=False,
    selection={"path": "/name"},
    source={"path": "/name"},
    choice={"path": "/name"},
    lookup={"call": "now", "args": {}},
    summary={"call": "getName", "args": {}, "returnType": "string"},
)
ui.component(
    "Panel",
    key="b",
    caption={"path": "/name"},
    label=label,
    name={"path": "/icon"},
    rule=rule,
    targets=["a"],
    selection=["abc"],
    choice={"label": "Tea"},
)
target = {"componentId": "a", "path": "/rows"}
ui.component(
    "Panel",
    key="c",
    details={"label": "Tea", "path": "/url", "title": "One"},
    layout={"filtered": target, "single": target, "nested": target, "shared": target},
    caption=caption,
    label=label,
    name={"svgPath": {"path": "/svg"}, "args": {"path": "/title"}},
    targets=target,
)
messages = Reconciler(version="1.0").render(ui.build(), BINDINGROLES.wire_sites)
merge_rule: V1CheckRule = {
    "condition": {
        "call": "omochiMergeObjects",
        "args": {"objects": [{"valid": True}]},
        "returnType": "object",
    }
}
unhinted: V1CheckRule = {"condition": {"call": "validate", "args": {}}}
second = BindingRolesUI("other", BINDINGROLES, lambda *args: "unused")
second.component(
    "Panel",
    key="first",
    caption=caption,
    label=label,
    targets=False,
    rule=unhinted,
    name={"call": "getText", "args": {"icon": "Tea"}, "returnType": "string"},
)
Reconciler(version="1.0").render(second.build(), BINDINGROLES.wire_sites)
print(json.dumps(messages[1]["updateComponents"]))
