from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass
from typing import Any

from .errors import CapabilityError, DeclarationError
from .ir import Declaration, validate_declaration_surface_id
from .wire import (
    PROTOCOL_VERSION,
    STANDARD_CATALOG,
    SurfaceWire,
    WireVersion,
    flatten,
)

__all__ = ["PROTOCOL_VERSION", "STANDARD_CATALOG", "Reconciler"]


@dataclass(slots=True)
class SurfaceSnapshot:
    catalog_id: str
    components: dict[str, dict[str, Any]]
    data: dict[str, Any]
    locals: dict[str, dict[str, Any]]


def _json_equal(before: Any, after: Any) -> bool:
    # Python bool is an int subclass, but JSON booleans are not numbers.
    # Keep equivalent int/float values equal within the JSON number type.
    if isinstance(before, bool) or isinstance(after, bool):
        return type(before) is type(after) and before == after
    if isinstance(before, dict) and isinstance(after, dict):
        return before.keys() == after.keys() and all(
            _json_equal(before[key], after[key]) for key in before
        )
    if isinstance(before, (list, tuple)) and isinstance(after, (list, tuple)):
        return len(before) == len(after) and all(
            _json_equal(left, right) for left, right in zip(before, after)
        )
    return before == after


def _protects_draft(before: Any, after: Any, path: str, bindings: set[str]) -> bool:
    if (
        (
            path.startswith("/inputs/")
            or path in bindings
            or "" in bindings
            # A relative binding may start at any template row.
            or any(path[i + 1 :] in bindings for i, ch in enumerate(path) if ch == "/")
        )
        and _json_equal(before, after)
    ):
        return True
    if isinstance(before, dict) and isinstance(after, dict):
        return any(
            _protects_draft(
                before[k],
                after[k],
                path + "/" + k.replace("~", "~0").replace("/", "~1"),
                bindings,
            )
            for k in before.keys() & after.keys()
        )
    if isinstance(before, (list, tuple)) and isinstance(after, (list, tuple)):
        return any(
            _protects_draft(x, y, f"{path}/{i}", bindings)
            for i, (x, y) in enumerate(zip(before, after))
        )
    return False


def _data_diff(
    before: Any, after: Any, bindings: set[str], modern: bool, path: str = ""
) -> list[tuple[str, bool, Any]]:
    if _json_equal(before, after):
        return []
    if isinstance(before, dict) and isinstance(after, dict):
        if (
            modern
            and path
            # Replacing unchanged inputs would overwrite client-side edits.
            # Fall through to leaf patches and reject unrepresentable values.
            and (
                not _json_equal(before.get("", ...), after.get("", ...))
                or any(
                    value is None and (key not in before or before[key] is not None)
                    for key, value in after.items()
                )
            )
            and not _protects_draft(before, after, path, bindings)
        ):
            return [(path, True, deepcopy(after))]
        changes: list[tuple[str, bool, Any]] = []
        for key in sorted(before.keys() | after.keys()):
            escaped = key.replace("~", "~0").replace("/", "~1")
            child_path = f"{path}/{escaped}"
            if key not in after:
                changes.append((child_path, False, None))
            elif key not in before:
                changes.append((child_path, True, deepcopy(after[key])))
            else:
                changes.extend(
                    _data_diff(before[key], after[key], bindings, modern, child_path)
                )
        return changes
    if (
        modern
        and isinstance(before, (list, tuple))
        and isinstance(after, (list, tuple))
        and path not in bindings
        and _protects_draft(before, after, path, bindings)
    ):
        raise DeclarationError("array replacement would reset an input")
    return [(path or "/", True, deepcopy(after))]


class Reconciler:
    def __init__(
        self, capabilities: set[str] | None = None, *, version: WireVersion = "v0.9"
    ):
        if version not in ("v0.9", "1.0"):
            raise ValueError("unsupported A2UI version")
        self._version = version
        self.capabilities = capabilities or set()
        self._surfaces: dict[str, SurfaceSnapshot] = {}

    def render(
        self, declaration: Declaration, sites: tuple[tuple[str, str, str], ...] = ()
    ) -> list[dict[str, Any]]:
        missing = declaration.required_capabilities - self.capabilities
        if missing:
            raise CapabilityError(
                f"renderer lacks required capabilities: {', '.join(sorted(missing))}"
            )

        surface_id = declaration.surface_id
        validate_declaration_surface_id(surface_id)
        wire = SurfaceWire(surface_id, self._version)
        components = flatten(
            self._version, declaration.root, declaration.catalog_id, sites
        )
        previous = self._surfaces.get(surface_id)
        messages: list[dict[str, Any]] = []

        if previous is not None and previous.catalog_id != declaration.catalog_id:
            messages.append(wire.delete())
            previous = None

        if previous is None:
            initial_data = deepcopy(declaration.data)
            initial_data["$local"] = {
                key: deepcopy(value["initial"])
                for key, value in declaration.locals.items()
            }
            messages.extend(
                [
                    wire.create(declaration.catalog_id),
                    wire.components(list(components.values())),
                    wire.data("/", True, initial_data),
                ]
            )
        else:
            if self._version == "1.0" and not _json_equal(
                previous.data.get("", ...), declaration.data.get("", ...)
            ):
                raise DeclarationError("cannot patch the empty root key")
            changed = [
                value
                for key, value in components.items()
                if not _json_equal(previous.components.get(key), value)
            ]
            if changed:
                messages.append(wire.components(changed))
            bindings: set[str] = set()
            for component in previous.components.values():
                bound = component.get("value")
                if isinstance(bound, dict) and isinstance(bound.get("@path"), str):
                    ref = bound["@path"]
                    bindings.add(ref)
            for path, has_value, value in _data_diff(
                previous.data, declaration.data, bindings, self._version == "1.0"
            ):
                messages.append(wire.data(path, has_value, value))
            for key in sorted(previous.locals.keys() | declaration.locals.keys()):
                before = previous.locals.get(key)
                after = declaration.locals.get(key)
                path = f"/$local/{key.replace('~', '~0').replace('/', '~1')}"
                if after is not None and (
                    before is None
                    or ("resetKey" in before) != ("resetKey" in after)
                    or not _json_equal(before.get("resetKey"), after.get("resetKey"))
                ):
                    messages.append(wire.data(path, True, deepcopy(after["initial"])))
                elif after is None:
                    messages.append(wire.data(path, False, None))

        self._surfaces[surface_id] = SurfaceSnapshot(
            catalog_id=declaration.catalog_id,
            components=components,
            data=deepcopy(declaration.data),
            locals=deepcopy(declaration.locals),
        )
        return messages

    def has_component(self, surface_id: str, source: str) -> bool | None:
        surface = self._surfaces.get(surface_id)
        return source in surface.components if surface is not None else None

    def close(self, surface_id: str) -> list[dict[str, Any]]:
        if self._surfaces.pop(surface_id, None) is None:
            return []
        return [SurfaceWire(surface_id, self._version).delete()]

    def sync_data(self, surface_id: str, data: dict[str, Any]) -> None:
        surface = self._surfaces.get(surface_id)
        if surface is not None:
            surface.data = deepcopy(data)
