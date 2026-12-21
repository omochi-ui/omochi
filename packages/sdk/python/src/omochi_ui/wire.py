from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass
from typing import Any

from .ir import Node

PROTOCOL_VERSION = "v0.9"
STANDARD_CATALOG = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json"


@dataclass(frozen=True, slots=True)
class SurfaceWire:
    surface_id: str

    def create(self, catalog_id: str) -> dict[str, Any]:
        return {
            "version": PROTOCOL_VERSION,
            "createSurface": {
                "surfaceId": self.surface_id,
                "catalogId": catalog_id,
                "sendDataModel": True,
            },
        }

    def components(self, components: list[dict[str, Any]]) -> dict[str, Any]:
        return {
            "version": PROTOCOL_VERSION,
            "updateComponents": {
                "surfaceId": self.surface_id,
                "components": components,
            },
        }

    def data(self, path: str, present: bool, value: Any) -> dict[str, Any]:
        update: dict[str, Any] = {"surfaceId": self.surface_id, "path": path}
        if present:
            update["value"] = value
        return {"version": PROTOCOL_VERSION, "updateDataModel": update}

    def delete(self) -> dict[str, Any]:
        return {
            "version": PROTOCOL_VERSION,
            "deleteSurface": {"surfaceId": self.surface_id},
        }


def _component_id(surface_id: str, key: str) -> str:
    # Component ids are scoped to a surface. A2UI requires the root id to be
    # exactly "root", so keys are already the canonical wire ids.
    return key


def flatten(surface_id: str, root: Node) -> dict[str, dict[str, Any]]:
    result: dict[str, dict[str, Any]] = {}

    def set_pointer(target: dict[str, Any], pointer: str, value: Any) -> None:
        parts = [
            part.replace("~1", "/").replace("~0", "~")
            for part in pointer.split("/")[1:]
        ]
        if not parts:
            raise ValueError("slot path must be a non-root JSON Pointer")
        current: Any = target
        for index, part in enumerate(parts[:-1]):
            next_value: Any = [] if parts[index + 1].isdigit() else {}
            if isinstance(current, list):
                position = int(part)
                while len(current) <= position:
                    current.append(None)
                if current[position] is None:
                    current[position] = next_value
                current = current[position]
            else:
                current = current.setdefault(part, next_value)
        last = parts[-1]
        if isinstance(current, list):
            position = int(last)
            while len(current) <= position:
                current.append(None)
            current[position] = value
        else:
            current[last] = value

    def visit(node: Node) -> str:
        node_id = _component_id(surface_id, node.key)
        value: dict[str, Any] = {
            "id": node_id,
            "component": node.component,
            **deepcopy(node.props),
        }
        for slot in node.slots:
            ids = [visit(child) for child in slot.nodes]
            if slot.kind == "single":
                if len(ids) != 1:
                    raise ValueError(
                        f"single slot {slot.path} must contain exactly one node"
                    )
                slot_value: Any = ids[0]
            elif slot.kind == "template":
                if len(ids) != 1 or slot.data_path is None:
                    raise ValueError(
                        f"template slot {slot.path} requires one node and data_path"
                    )
                slot_value = {"componentId": ids[0], "path": slot.data_path}
            else:
                slot_value = ids
            set_pointer(value, slot.path, slot_value)
        result[node_id] = value
        return node_id

    visit(root)
    return result
