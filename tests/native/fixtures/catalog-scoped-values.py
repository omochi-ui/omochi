import json

from catalog import SCOPEDVALUES, ScopedValuesUI
from omochi_ui.reconcile import Reconciler

ui = ScopedValuesUI("main", SCOPEDVALUES, lambda *args: "unused")
binding = {"path": "/name"}
summary = {"call": "required", "args": {"value": binding}, "returnType": "boolean"}
named = {"call": "foo", "args": {}, "returnType": "string"}
lookup = {"call": "lookup", "args": {"q": "x"}, "returnType": "string"}
ui.component("Leaf", key="a", text="A")
ui.component(
    "Panel",
    key="b",
    direct="a",
    bundled="a",
    pointer="a",
    plain="a",
    binding=binding,
    summary=summary,
    maybe=None,
    options={
        "choice": {"mode": "a", "items": [binding]},
        "narrowed": binding,
        "dynamicFirst": named,
        "callFirst": named,
        "constrained": lookup,
        "dynamicConstraint": lookup,
        "expression": {"call": "getName", "args": {}, "returnType": "string"},
        "dictionary": {"chosen": binding},
        "either": {"path": "/a"},
        "pick.*~": [{"path": "/nested"}],
        "byName": {"chosen": summary},
    },
    checks={"@path": "/ordinary", "path": "/literal"},
)
messages = Reconciler(version="1.0").render(ui.build(), SCOPEDVALUES.wire_sites)
print(json.dumps(messages[1]["updateComponents"]))
