from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass
from typing import Any, Literal

from . import v1
from .errors import DeclarationError
from .ir import Node
from .snapshot import _clone, _common, _validate_basic_tree

WireVersion = Literal["v0.9", "1.0"]
PROTOCOL_VERSION = "v0.9"
STANDARD_CATALOG = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json"


@dataclass(frozen=True, slots=True)
class SurfaceWire:
    surface_id: str
    version: WireVersion

    def create(self, catalog_id: str) -> dict[str, Any]:
        return {
            "version": self.version,
            "createSurface": {
                "surfaceId": self.surface_id,
                "catalogId": v1.BASIC_V1
                if self.version == "1.0" and catalog_id == STANDARD_CATALOG
                else catalog_id,
                **({"sendDataModel": True} if self.version == "v0.9" else {}),
            },
        }

    def components(self, components: list[dict[str, Any]]) -> dict[str, Any]:
        return {
            "version": self.version,
            "updateComponents": {
                "surfaceId": self.surface_id,
                "components": components,
            },
        }

    def data(self, path: str, present: bool, value: Any) -> dict[str, Any]:
        update: dict[str, Any] = {"surfaceId": self.surface_id, "path": path}
        if self.version == "1.0":
            parts = path[1:].split("/")
            if (
                (present and value is None)
                or (path == "/" and not isinstance(value, dict))
                or len(path.encode()) > 8192
                or len(parts) > 124
                or (
                    path != "/"
                    and any(
                        not part
                        or len(part.replace("~1", "/").replace("~0", "~").encode())
                        > 1024
                        or part in {"__proto__", "constructor", "prototype"}
                        for part in parts
                    )
                )
            ):
                raise DeclarationError("unrepresentable data patch")
            try:
                value = _clone(
                    value, 3 + (0 if path == "/" else len(parts)), finite=True
                )
            except ValueError as error:
                raise DeclarationError(
                    f"unrepresentable data patch: {error}"
                ) from error
        if present or self.version == "1.0":
            update["value"] = value
        return {"version": self.version, "updateDataModel": update}

    def delete(self) -> dict[str, Any]:
        return {
            "version": self.version,
            "deleteSurface": {"surfaceId": self.surface_id},
        }


def flatten(
    version: WireVersion,
    root: Node,
    catalog_id: str,
    sites: tuple[tuple[str, str, str], ...] = (),
) -> tuple[dict[str, dict[str, Any]], dict[str, v1.IndexScope]]:
    modern = version == "1.0"
    if modern and root.key != "root":
        raise DeclarationError("expected root component")
    result: dict[str, dict[str, Any]] = {}

    # Retain each detached container once so sibling slots can reuse it.
    detached: dict[int, Any] = {}

    def set_pointer(target: dict[str, Any], pointer: str, value: Any) -> None:
        parts = [
            part.replace("~1", "/").replace("~0", "~")
            for part in pointer.split("/")[1:]
        ]
        if modern and parts and parts[0] in {"id", "component", "@catalogId"}:
            raise DeclarationError("reserved slot")
        if not pointer.startswith("/"):
            raise DeclarationError("slot path must be a non-root JSON Pointer")

        def is_index(key: str) -> bool:
            return key == "0" or (
                key.isascii() and key.isdecimal() and not key.startswith("0")
            )

        current: Any = target
        for index, part in enumerate(parts):
            last = index == len(parts) - 1
            key: Any = part
            if isinstance(current, list):
                if not is_index(part) or len(part) > 5:
                    raise DeclarationError("invalid array slot index")
                key = int(part)
                while len(current) <= key:
                    current.append(None)
            elif isinstance(current, dict):
                current.setdefault(key, None)
            else:
                raise DeclarationError("invalid slot parent")
            if last:
                current[key] = value
            elif current[key] is None:
                current[key] = [] if is_index(parts[index + 1]) else {}
                detached[id(current[key])] = current[key]
            elif (
                isinstance(current[key], (list, dict))
                and id(current[key]) not in detached
            ):
                current[key] = current[key].copy()
                detached[id(current[key])] = current[key]
            current = current[key]

    scopes: dict[str, v1.IndexScope] = {}

    def visit(node: Node) -> str:
        scope = v1.IndexScope()
        node_id = v1.component_id(node.key) if modern else node.key
        props = deepcopy(node.props)
        # Slots replace properties. Ignore overwritten expressions and references
        # before collecting graph edges, including nested slot destinations.
        if modern:
            for slot in node.slots:
                set_pointer(props, slot.path, None)
        value: dict[str, Any] = {
            "id": node_id,
            "component": node.component,
            **(
                v1.properties(
                    props,
                    node.component,
                    v1.BASIC_V1 if catalog_id == STANDARD_CATALOG else catalog_id,
                    scope,
                    node.wire_sites(sites),
                )
                if modern
                else props
            ),
        }
        if modern and catalog_id in (STANDARD_CATALOG, v1.BASIC_V1):
            v1.basic(node.component, value)
        if modern:
            v1.validate_checks(value)
        for slot in node.slots:
            slot.validate()
            ids = [visit(child) for child in slot.nodes]
            if modern:
                template = slot.kind == "template" or (
                    slot.path == "/children/componentId"
                    and node.component in ("List", "Column", "Row")
                    and catalog_id in (STANDARD_CATALOG, v1.BASIC_V1)
                )
                if template:
                    data_path = (
                        slot.data_path
                        if slot.kind == "template"
                        else value["children"].get("path")
                    )
                    if not isinstance(data_path, str):
                        raise DeclarationError("missing template path")
                    scope.templates.extend((child, data_path) for child in ids)
                else:
                    scope.children.extend(ids)
            if slot.kind == "single":
                slot_value: Any = ids[0]
            elif slot.kind == "template":
                slot_value = {"componentId": ids[0], "path": slot.data_path}
            else:
                slot_value = ids
            set_pointer(value, slot.path, slot_value)
        if modern and node_id in result:
            raise DeclarationError(f"duplicate component key {node.key}")
        if modern:
            try:
                value = _clone(value, 4, finite=True)
                _common(
                    value, v1.BASIC_V1 if catalog_id == STANDARD_CATALOG else catalog_id
                )
            except ValueError as error:
                raise DeclarationError(str(error)) from error
            scopes[node_id] = scope
        result[node_id] = value
        return node_id

    visit(root)
    if modern:
        v1.validate_index_scopes(scopes)
        if catalog_id in (STANDARD_CATALOG, v1.BASIC_V1):
            try:
                _validate_basic_tree(
                    result,
                    {
                        key: scope.hinted_checks
                        for key, scope in scopes.items()
                        if scope.hinted_checks
                    },
                )
                for scope in scopes.values():
                    scope.hinted_checks.clear()
            except ValueError as error:
                raise DeclarationError(str(error)) from error
    return result, scopes
