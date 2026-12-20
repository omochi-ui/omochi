from __future__ import annotations

import re
from typing import Any

from .v1 import BASIC_V1, valid_metadata


def _clone(value: Any, depth: int = 0) -> Any:
    if isinstance(value, (list, tuple, dict)) and depth >= 127:
        raise ValueError("replay depth exceeded")
    if isinstance(value, (list, tuple)):
        return [_clone(v, depth + 1) for v in value]
    if isinstance(value, dict):
        return {k: _clone(v, depth + 1) for k, v in value.items()}
    return value


_BASIC_ARGUMENTS = {
    "required": ["value"],
    "regex": ["value", "pattern"],
    "length": ["value"],
    "numeric": ["value"],
    "email": ["value"],
    "formatString": ["value"],
    "formatNumber": ["value"],
    "formatCurrency": ["currency", "value"],
    "formatDate": ["format", "value"],
    "pluralize": ["value", "other"],
    "openUrl": ["url"],
    "and": ["values"],
    "or": ["values"],
    "not": ["value"],
}


def _calls(value: Any, catalog: str) -> None:
    if isinstance(value, dict):
        if value.get("@call") == "@index" and not _expression(value):
            raise ValueError("invalid @index arguments")
        if "@call" in value and value.get("catalogId", catalog) != catalog:
            raise ValueError("wrong function catalog")
        name = value.get("@call")
        if catalog == BASIC_V1 and isinstance(name, str) and name in _BASIC_ARGUMENTS:
            args = value.get("args")
            if not isinstance(args, dict) or any(
                k not in args for k in _BASIC_ARGUMENTS[name]
            ):
                raise ValueError("missing Basic function argument")
        # Argument names, like context keys, are not expression markers.
        if "@call" in value and isinstance(value.get("args"), dict):
            value = value["args"]
        for v in value.values():
            _calls(v, catalog)
    elif isinstance(value, (list, tuple)):
        for v in value:
            _calls(v, catalog)


_ARRAY_INDEX = re.compile(r"0|[1-9][0-9]*")

# `None` is a valid JSON value, so absence needs a distinct sentinel.
_MISSING = object()


def validate_message_surface_id(message: dict[str, Any]) -> None:
    for key in (
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ):
        if key in message:
            body = message[key]
            surface_id = body.get("surfaceId") if isinstance(body, dict) else None
            if not isinstance(surface_id, str) or not surface_id:
                raise ValueError("Surface ID must be a nonempty string")


def _pointer_parts(path: str) -> list[str]:
    if not path.startswith("/"):
        raise ValueError(f"data model path must start with '/': {path!r}")
    return [part.replace("~1", "/").replace("~0", "~") for part in path[1:].split("/")]


def _is_array_index(value: str) -> bool:
    return bool(_ARRAY_INDEX.fullmatch(value))


def _is_container(value: Any) -> bool:
    return isinstance(value, (dict, list))


def _set_index(target: list[Any], index: int, value: Any) -> None:
    # A write past the end leaves JSON nulls, matching a sparse array on the wire.
    while len(target) <= index:
        target.append(None)
    target[index] = value


def _update_at_pointer(
    root: Any, path: str, present: bool, value: Any, modern: bool = False
) -> Any:
    if not isinstance(path, str) or len(path.encode()) > 8192:
        raise ValueError("invalid path")
    if modern:
        path = re.sub("/+", "/", path).rstrip("/")
        if not path and not isinstance(value, dict):
            raise ValueError("1.0 requires an object root")
        if root is _MISSING:
            root = {}
        present = value is not None
    if path in ("", "/"):
        return _clone(value) if present else _MISSING

    parts = _pointer_parts(path)
    if len(parts) > 127 or any(len(part.encode()) > 1024 for part in parts):
        raise ValueError("path limit exceeded")
    budget = 100000

    def index_of(key: str) -> int:
        nonlocal budget
        if len(key) > 6 or not _is_array_index(key):
            raise ValueError("invalid array index")
        position = int(key)
        budget -= max(0, position - len(current))
        if budget < 0 or (modern and position > 10000):
            raise ValueError("array index limit exceeded")
        return position

    result: Any = _clone(root) if root is not _MISSING else None
    if not _is_container(result):
        result = [] if _is_array_index(parts[0]) else {}
    current: Any = result

    for index, part in enumerate(parts[:-1]):
        next_part = parts[index + 1]
        if isinstance(current, list):
            if not _is_array_index(part):
                raise ValueError(
                    f"array data model path segment must be an index: {part!r}"
                )
            position = index_of(part)
            child = current[position] if position < len(current) else None
            if not _is_container(child):
                if modern and not present:
                    return result
                if modern and child is not None:
                    raise ValueError("cannot traverse scalar")
                child = [] if _is_array_index(next_part) else {}
                _set_index(current, position, child)
        else:
            child = current.get(part)
            if not _is_container(child):
                if modern and not present:
                    return result
                if modern and child is not None:
                    raise ValueError("cannot traverse scalar")
                child = [] if _is_array_index(next_part) else {}
                current[part] = child
        current = child

    last = parts[-1]
    if isinstance(current, list):
        if not _is_array_index(last):
            raise ValueError(
                f"array data model path segment must be an index: {last!r}"
            )
        if modern and not present:
            raise ValueError("replace the array to delete an item")
        position = index_of(last)
        if present:
            _set_index(current, position, _clone(value))
        elif position < len(current):
            del current[position]
    elif present:
        current[last] = _clone(value)
    else:
        current.pop(last, None)
    return result


class _SurfaceSnapshot:
    __slots__ = ("components", "create", "data", "has_data")

    def __init__(self, create: dict[str, Any]):
        self.create = create
        self.components: dict[str, dict[str, Any]] = {}
        self.data: Any = _MISSING
        # A surface whose data model was deleted at the root still needs one replay
        # message, so presence is tracked separately from the value itself.
        self.has_data = False


_FIELDS = {
    "createSurface": {
        "surfaceId",
        "catalogId",
        "sendDataModel",
        "metadata",
        "components",
        "dataModel",
    },
    "updateComponents": {"surfaceId", "components"},
    "updateDataModel": {"surfaceId", "path", "value"},
    "deleteSurface": {"surfaceId"},
}


def _expression(value: Any) -> bool:
    if not isinstance(value, dict):
        return False
    if "@path" in value:
        return isinstance(value["@path"], str) and len(value) == 1
    name = value.get("@call")
    if name == "@index":
        args = value.get("args", {})
        if not isinstance(args, dict) or args.keys() - {"offset"}:
            return False
        if "offset" in args:
            offset = args["offset"]
            if type(offset) not in (int, float) and not _expression(offset):
                return False
    return (
        isinstance(name, str)
        and bool(name)
        and (
            not name.startswith("@") or (name == "@index" and "catalogId" not in value)
        )
        and isinstance(value.get("args", {}), dict)
        and isinstance(value.get("catalogId", ""), str)
        and value.keys() <= {"@call", "catalogId", "args"}
    )


def _valid_action(action: Any) -> bool:
    if not isinstance(action, dict) or len(action) != 1:
        return False
    if "functionCall" in action:
        call = action["functionCall"]
        return _expression(call) and "@call" in call
    event = action.get("event")
    return (
        isinstance(event, dict)
        and isinstance(event.get("name"), str)
        and event.keys() <= {"name", "context", "userMessage"}
        and isinstance(event.get("context", {}), dict)
        and all(
            entry is not None
            and (
                not isinstance(entry, dict)
                or _expression(entry)
                or all(not key.startswith("@") or key.startswith("@@") for key in entry)
            )
            for entry in event.get("context", {}).values()
        )
        and (
            isinstance(event.get("userMessage", ""), str)
            or _expression(event["userMessage"])
        )
    )


_BASIC_REQUIRED = {
    "Text": ["text"],
    "Image": ["url"],
    "Icon": ["name"],
    "Video": ["url"],
    "AudioPlayer": ["url"],
    "Row": ["children"],
    "Column": ["children"],
    "List": ["children"],
    "Card": ["child"],
    "Tabs": ["tabs"],
    "Modal": ["trigger", "content"],
    "Divider": [],
    "Button": ["child", "action"],
    "TextField": ["label", "value"],
    "CheckBox": ["label", "value"],
    "ChoicePicker": ["options", "value"],
    "Slider": ["value", "max"],
    "DateTimeInput": ["value"],
}


def _common(node: dict[str, Any], catalog: str) -> None:
    access = node.get("@accessibility", {})
    checks = node.get("@checks", [])
    if (
        not isinstance(node.get("id"), str)
        or not node["id"].isidentifier()
        or not isinstance(node.get("component"), str)
        or not node["component"].isidentifier()
        or node["component"] == "Surface"
        or node.get("@catalogId", catalog) != catalog
        or not valid_metadata(node.get("@metadata", {}))
        or not isinstance(access, dict)
        or not access.keys() <= {"label", "description", "hidden", "live"}
        or access.get("live", "off") not in ("assertive", "polite", "off")
        or any(
            not isinstance(access[k], bool if k == "hidden" else str)
            and not _expression(access[k])
            for k in access
            if k != "live"
        )
        or not isinstance(checks, list)
        or any(
            not isinstance(c, dict)
            or not _expression(c.get("condition"))
            or not isinstance(c.get("message", ""), str)
            or not c.keys() <= {"condition", "message"}
            for c in checks
        )
    ):
        raise ValueError("invalid component")
    _calls(access, catalog)
    _calls(checks, catalog)
    if catalog == BASIC_V1:
        kind = node["component"]
        action = node.get("action")
        if (
            node.keys() & {"checks", "catalogId", "accessibility", "metadata"}
            or any(node.get(field) is None for field in _BASIC_REQUIRED.get(kind, []))
            or "@checks" in node
            and kind
            not in [
                "Button",
                "TextField",
                "CheckBox",
                "ChoicePicker",
                "Slider",
                "DateTimeInput",
            ]
            or kind == "Button"
            and not _valid_action(action)
        ):
            raise ValueError("invalid Basic component")
        if isinstance(action, dict):
            _calls(action.get("functionCall"), catalog)
            event = action.get("event")
            if isinstance(event, dict):
                _calls(event.get("userMessage"), catalog)
                context = event.get("context")
                if isinstance(context, dict):
                    for entry in context.values():
                        _calls(entry, catalog)
        for key in (
            "text",
            "url",
            "description",
            "name",
            "posterUrl",
            "tabs",
            "label",
            "value",
            "placeholder",
            "options",
            "min",
            "max",
        ):
            _calls(node.get(key), catalog)


def _components(
    nodes: Any, modern: bool, surface: _SurfaceSnapshot
) -> dict[str, dict[str, Any]]:
    if not isinstance(nodes, list) or (modern and not nodes):
        raise ValueError("invalid components")
    components = {}
    for node in nodes:
        key = node.get("id") if isinstance(node, dict) else None
        if not isinstance(key, str) or (modern and key in components):
            raise ValueError("invalid component")
        if modern:
            _common(node, surface.create["createSurface"]["catalogId"])
        # Account for the service frame, message, body and components array.
        replacement = _clone(node, 4 if modern else 0)
        previous = components.get(key, surface.components.get(key))
        if "component" not in replacement and previous and "component" in previous:
            replacement["component"] = previous["component"]
        components[key] = replacement
    return components


class A2uiSnapshot:
    """Materialize versioned surfaces in creation order for replay."""

    def __init__(self) -> None:
        self._surfaces: dict[str, _SurfaceSnapshot] = {}

    def has_component(self, surface_id: str, source: str) -> bool:
        return source in self._surface(surface_id).components

    def catalog(self, surface_id: str) -> str:
        return self._surface(surface_id).create["createSurface"]["catalogId"]

    def version(self, surface_id: str) -> str | None:
        surface = self._surfaces.get(surface_id)
        return surface.create["version"] if surface else None

    def apply(self, message: dict[str, Any]) -> None:
        validate_message_surface_id(message)
        version = message.get("version")
        kinds = message.keys() & _FIELDS.keys()
        if version not in ("v0.9", "1.0") or len(kinds) != 1:
            raise ValueError("invalid A2UI message")
        kind = kinds.pop()
        update = message[kind]
        modern = version == "1.0"
        if (
            not isinstance(update, dict)
            or not isinstance(update.get("surfaceId"), str)
            or (modern and (len(message) != 2 or update.keys() - _FIELDS[kind]))
        ):
            raise ValueError("invalid surface message")
        surface_id = update["surfaceId"]
        if self.version(surface_id) not in (None, version):
            raise ValueError("A2UI version mismatch")
        if kind == "createSurface":
            if surface_id in self._surfaces:
                raise ValueError(f"surface already exists: {surface_id!r}")
            surface = _SurfaceSnapshot(_clone(message, 1 if modern else 0))
            if modern:
                create = surface.create[kind]
                if (
                    not isinstance(create.get("catalogId"), str)
                    or not isinstance(create.get("sendDataModel", False), bool)
                    or not valid_metadata(create.get("metadata", {}))
                    or not isinstance(create.get("dataModel", {}), dict)
                ):
                    raise ValueError("invalid createSurface")
                if "components" in create:
                    surface.components = _components(
                        create.pop("components"), True, surface
                    )
                if "dataModel" in create:
                    surface.data = create.pop("dataModel")
                    surface.has_data = True
            self._surfaces[surface_id] = surface
        elif kind == "updateComponents":
            self._surface(surface_id).components.update(
                _components(update.get("components"), modern, self._surface(surface_id))
            )
        elif kind == "updateDataModel":
            if modern and "value" not in update:
                raise ValueError("missing update value")
            surface = self._surface(surface_id)
            candidate = _update_at_pointer(
                surface.data,
                update.get("path", "/"),
                "value" in update,
                update.get("value"),
                modern,
            )
            surface.data = _clone(candidate, 3) if modern else candidate
            surface.has_data = True
        else:
            self._surfaces.pop(surface_id, None)

    def messages(self) -> list[dict[str, Any]]:
        messages: list[dict[str, Any]] = []
        for surface_id, surface in self._surfaces.items():
            messages.append(_clone(surface.create))
            if surface.components:
                messages.append(
                    {
                        "version": surface.create["version"],
                        "updateComponents": {
                            "surfaceId": surface_id,
                            "components": [
                                _clone(component)
                                for component in surface.components.values()
                            ],
                        },
                    }
                )
            if surface.has_data:
                update: dict[str, Any] = {"surfaceId": surface_id, "path": "/"}
                if surface.data is not _MISSING:
                    update["value"] = _clone(surface.data)
                messages.append(
                    {"version": surface.create["version"], "updateDataModel": update}
                )
        return messages

    def surface_ids(self) -> list[str]:
        return list(self._surfaces)

    def _surface(self, surface_id: str) -> _SurfaceSnapshot:
        surface = self._surfaces.get(surface_id)
        if surface is None:
            raise ValueError(f"unknown surface: {surface_id!r}")
        return surface
