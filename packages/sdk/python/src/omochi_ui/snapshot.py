from __future__ import annotations

import copy
import re
from typing import Any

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


def _update_at_pointer(root: Any, path: str, present: bool, value: Any) -> Any:
    if path in ("", "/"):
        return copy.deepcopy(value) if present else _MISSING

    remaining_gaps = 100_000

    def set_index(target: list[Any], index: int, entry: Any) -> None:
        nonlocal remaining_gaps
        gaps = max(index - len(target), 0)
        if gaps > remaining_gaps or index >= 0xFFFF_FFFF:
            raise ValueError("data model array growth exceeds allocation limit")
        remaining_gaps -= gaps
        if index >= len(target):
            target.extend([None] * gaps)
            target.append(entry)
        else:
            target[index] = entry

    parts = _pointer_parts(path)
    result: Any = copy.deepcopy(root) if root is not _MISSING else None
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
            position = int(part)
            child = current[position] if position < len(current) else None
            if not _is_container(child):
                child = [] if _is_array_index(next_part) else {}
                set_index(current, position, child)
        else:
            child = current.get(part)
            if not _is_container(child):
                child = [] if _is_array_index(next_part) else {}
                current[part] = child
        current = child

    last = parts[-1]
    if isinstance(current, list):
        if not _is_array_index(last):
            raise ValueError(
                f"array data model path segment must be an index: {last!r}"
            )
        position = int(last)
        if present:
            set_index(current, position, copy.deepcopy(value))
        elif position < len(current):
            del current[position]
    elif present:
        current[last] = copy.deepcopy(value)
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


class A2uiSnapshot:
    """Materializes one shared A2UI stream so a renderer can join without replaying history.

    Mirrors the TypeScript implementation in ``packages/sdk/typescript/src/node/snapshot.ts``.
    Only messages the Runtime itself produced are applied, so the four v0.9 message kinds
    are matched structurally rather than validated against the wire schema.
    """

    def __init__(self) -> None:
        self._surfaces: dict[str, _SurfaceSnapshot] = {}

    def apply(self, message: dict[str, Any]) -> None:
        validate_message_surface_id(message)
        if "createSurface" in message:
            surface_id = message["createSurface"]["surfaceId"]
            if surface_id in self._surfaces:
                raise ValueError(f"surface already exists: {surface_id!r}")
            self._surfaces[surface_id] = _SurfaceSnapshot(copy.deepcopy(message))
        elif "updateComponents" in message:
            update = message["updateComponents"]
            surface = self._surface(update["surfaceId"])
            # Prepare the whole batch before changing the replay retained for new clients.
            components = {}
            for component in update["components"]:
                component_id = component.get("id")
                if not isinstance(component_id, str):
                    # Malformed wire messages consistently raise ValueError.
                    raise ValueError("component must contain a string id")  # noqa: TRY004
                replacement = copy.deepcopy(component)
                if "component" not in replacement:
                    previous = components.get(
                        component_id, surface.components.get(component_id)
                    )
                    if previous is not None and isinstance(
                        previous.get("component"), str
                    ):
                        replacement["component"] = previous["component"]
                components[component_id] = replacement
            surface.components.update(components)
        elif "updateDataModel" in message:
            update = message["updateDataModel"]
            surface = self._surface(update["surfaceId"])
            surface.data = _update_at_pointer(
                surface.data,
                update.get("path", "/"),
                "value" in update,
                update.get("value"),
            )
            surface.has_data = True
        elif "deleteSurface" in message:
            self._surfaces.pop(message["deleteSurface"]["surfaceId"], None)
        else:
            raise ValueError("expected an A2UI v0.9 server message")

    def messages(self) -> list[dict[str, Any]]:
        messages: list[dict[str, Any]] = []
        for surface_id, surface in self._surfaces.items():
            messages.append(copy.deepcopy(surface.create))
            if surface.components:
                messages.append(
                    {
                        "version": "v0.9",
                        "updateComponents": {
                            "surfaceId": surface_id,
                            "components": [
                                copy.deepcopy(component)
                                for component in surface.components.values()
                            ],
                        },
                    }
                )
            if surface.has_data:
                update: dict[str, Any] = {"surfaceId": surface_id, "path": "/"}
                if surface.data is not _MISSING:
                    update["value"] = copy.deepcopy(surface.data)
                messages.append({"version": "v0.9", "updateDataModel": update})
        return messages

    def surface_ids(self) -> list[str]:
        return list(self._surfaces)

    def _surface(self, surface_id: str) -> _SurfaceSnapshot:
        surface = self._surfaces.get(surface_id)
        if surface is None:
            raise ValueError(f"unknown surface: {surface_id!r}")
        return surface
