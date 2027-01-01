import json
from copy import deepcopy

from catalog import CALLCONSTRAINTS, CallConstraintsUI
from omochi_ui.errors import DeclarationError
from omochi_ui.reconcile import Reconciler

ui = CallConstraintsUI("main", CALLCONSTRAINTS, lambda *args: "unused")
bound_icon = {"call": "getIcon", "args": {"icon": {"path": "/icon"}}}
ui.component(
    "Panel",
    key="a",
    strict=bound_icon,
    nullable={"call": "getIcon", "args": {"icon": None}},
    wrapped={"call": "getText", "args": {"icon": "Tea"}},
    pruned={"call": "getIcon", "args": {"icon": "Tea"}},
    factored=bound_icon,
)
declaration = ui.build()
messages = Reconciler(version="1.0").render(declaration, CALLCONSTRAINTS.wire_sites)
for field in ("strict", "wrapped", "factored"):
    invalid = deepcopy(declaration)
    invalid.root.slots[0].nodes[0].props[field] = {
        "call": "getIcon",
        "args": {"icon": None},
    }
    try:
        Reconciler(version="1.0").render(invalid, CALLCONSTRAINTS.wire_sites)
    except DeclarationError:
        pass
    else:
        raise AssertionError(f"{field} accepted a null argument")
print(json.dumps(messages[1]["updateComponents"]))
