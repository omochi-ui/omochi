from __future__ import annotations

from collections.abc import Callable, Iterator
from copy import deepcopy
from dataclasses import dataclass
from typing import Any

from .errors import CapabilityError, DeclarationError
from .expression import MERGE_OBJECTS_CAPABILITY
from .ir import Declaration, validate_declaration_surface_id
from .snapshot import (
    _clone,
    _ordinary_children,
    _order_template_components,
    _pointer_parts,
    _template_updates_commute,
    _validate_template_data_updates,
)
from .v1 import BASIC_V1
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
    delivered_components: dict[str, dict[str, Any]]


def _json_equal(before: Any, after: Any) -> bool:
    # Python bool is an int subclass, but JSON booleans are not numbers.
    # Keep equivalent int/float values equal within the JSON number type.
    if isinstance(before, bool) or isinstance(after, bool):
        return type(before) is type(after) and before == after
    if isinstance(before, dict) and isinstance(after, dict):
        return before.keys() == after.keys() and all(
            _json_equal(before[key], after[key]) for key in before
        )
    if isinstance(before, list) and isinstance(after, list):
        return len(before) == len(after) and all(
            _json_equal(left, right) for left, right in zip(before, after)
        )
    return before == after


def _data_diff(before: Any, after: Any, path: str = "") -> list[tuple[str, bool, Any]]:
    if _json_equal(before, after):
        return []
    if isinstance(before, dict) and isinstance(after, dict):
        changes: list[tuple[str, bool, Any]] = []
        for key in sorted(before.keys() | after.keys()):
            escaped = key.replace("~", "~0").replace("/", "~1")
            child_path = f"{path}/{escaped}"
            if key not in after:
                changes.append((child_path, False, None))
            elif key not in before:
                changes.append((child_path, True, deepcopy(after[key])))
            else:
                changes.extend(_data_diff(before[key], after[key], child_path))
        return changes
    return [(path or "/", True, deepcopy(after))]


def _template_paths(nodes: dict[str, dict[str, Any]]) -> Iterator[str]:
    # Row-relative reads are already covered by their enclosing collection.
    ordinary: set[str] = set()
    pending = ["root"]
    while pending:
        key = pending.pop()
        if key in nodes and key not in ordinary:
            ordinary.add(key)
            pending.extend(_ordinary_children(nodes[key]))
    for key, node in nodes.items():
        children = node.get("children")
        if isinstance(children, dict):
            path = children["path"]
            if key in ordinary or path.startswith("/"):
                yield path


def _path_overlap(paths: Iterator[str]) -> Callable[[str], bool]:
    def parts(path: str) -> tuple[str, ...]:
        return (
            ()
            if path == "."
            else tuple(filter(None, _pointer_parts("/" + path.lstrip("/"))))
        )

    targets = {parts(path) for path in paths}
    parents = {target[:i] for target in targets for i in range(len(target))}

    def overlaps(path: str) -> bool:
        key = parts(path)
        return key in parents or any(key[:i] in targets for i in range(len(key) + 1))

    return overlaps


def _order_template_updates(
    messages: list[dict[str, Any]],
    delivered: dict[str, dict[str, Any]],
    previous: SurfaceSnapshot | None,
    *,
    reorder_data: bool = True,
) -> None:
    previous_nodes = previous.delivered_components if previous else {}
    data = (
        {
            **previous.data,
            "$local": {key: local["initial"] for key, local in previous.locals.items()},
        }
        if previous
        else None
    )
    component_index = next(
        (
            index
            for index, message in enumerate(messages)
            if "updateComponents" in message
        ),
        len(messages),
    )
    update = messages[component_index] if component_index < len(messages) else None
    definitions = update["updateComponents"]["components"] if update else []
    start = min(
        (i for i, message in enumerate(messages) if "updateDataModel" in message),
        default=len(messages),
    )
    updates = messages[start:]
    has_templates = any(
        isinstance(node.get("children"), dict)
        for nodes in (delivered, previous_nodes)
        for node in nodes.values()
    )

    def component_message(candidate: Any) -> dict[str, Any]:
        assert update is not None
        return {
            **update,
            "updateComponents": {
                **update["updateComponents"],
                "components": _order_template_components(
                    previous_nodes, candidate, definitions
                ),
            },
        }

    try:
        ordered = component_message(data) if update else None
        if has_templates:
            _validate_template_data_updates(
                delivered, data, [message["updateDataModel"] for message in updates]
            )
        if ordered:
            messages[component_index] = ordered
    except ValueError as first:
        # Prefer the original sequence. On failure, hold an invalid write
        # until a commuting write or the component batch makes it applicable.
        # Replay instead of retaining a model per branch. Bound retries to
        # avoid factorial work on an unsatisfiable batch.
        affects_template = _path_overlap(
            path
            for graph in (previous_nodes, delivered)
            for path in _template_paths(graph)
        )
        initial_data, initial_update = data, update
        choices: list[int] = []
        for _ in range(32):
            data, update = initial_data, initial_update
            prefix, choices = choices, []
            retry = 0
            pending = updates.copy()
            ordered_messages: list[dict[str, Any]] = []
            nodes = previous_nodes
            while pending or update:
                depth = len(ordered_messages)
                for i in range(
                    prefix[depth] if depth < len(prefix) else 0, len(pending)
                ):
                    message = pending[i]
                    patch = message["updateDataModel"]
                    if i and (
                        not reorder_data
                        or not all(
                            _template_updates_commute(
                                data, earlier["updateDataModel"]["path"], patch["path"]
                            )
                            for earlier in pending[:i]
                        )
                    ):
                        continue
                    try:
                        candidate = _validate_template_data_updates(
                            nodes, data, [patch]
                        )
                    except ValueError:
                        continue
                    choices.append(i)
                    # A scalar replacement leaves the template model unchanged.
                    # Permuting it cannot unblock any remaining update.
                    if (
                        candidate is not data
                        and (i + 1 < len(pending) or update)
                        and affects_template(patch["path"])
                    ):
                        retry = len(choices)
                    data = candidate
                    ordered_messages.append(pending.pop(i))
                    break
                else:
                    if update:
                        try:
                            ordered_messages.append(component_message(data))
                        except ValueError:
                            break
                        choices.append(len(pending))
                        update = None
                        nodes = delivered
                        continue
                    break
            else:
                messages[min(component_index, start) :] = ordered_messages
                return
            # Replay the prefix up to the last choice with a remaining alternative.
            if not retry:
                break
            del choices[retry:]
            choices[-1] += 1
        raise DeclarationError(str(first)) from first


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
        surface_id = declaration.surface_id
        validate_declaration_surface_id(surface_id)
        locals_ = deepcopy(declaration.locals)
        # Validate before equality comparisons: Decimal("1") == 1 in Python.
        try:
            data = (
                _clone(declaration.data, 3, finite=True)
                if self._version == "1.0"
                else deepcopy(declaration.data)
            )
            if self._version == "1.0":
                for local in locals_.values():
                    local["initial"] = _clone(local["initial"], 5, finite=True)
        except ValueError as exc:
            raise DeclarationError(str(exc)) from exc
        wire = SurfaceWire(surface_id, self._version)
        components, scopes = flatten(
            self._version, declaration.root, declaration.catalog_id, sites
        )
        missing = declaration.required_capabilities - self.capabilities
        if MERGE_OBJECTS_CAPABILITY not in self.capabilities and any(
            scope.needs_merge for scope in scopes.values()
        ):
            missing.add(MERGE_OBJECTS_CAPABILITY)
        if missing:
            raise CapabilityError(
                f"renderer lacks required capabilities: {', '.join(sorted(missing))}"
            )

        previous = self._surfaces.get(surface_id)
        messages: list[dict[str, Any]] = []

        if previous is not None and previous.catalog_id != declaration.catalog_id:
            messages.append(wire.delete())
            previous = None

        if previous is None:
            initial_data = deepcopy(data)
            initial_data["$local"] = {
                key: deepcopy(value["initial"]) for key, value in locals_.items()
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
            for path, has_value, value in _data_diff(previous.data, data):
                messages.append(wire.data(path, has_value, value))
            for key in sorted(previous.locals.keys() | declaration.locals.keys()):
                before = previous.locals.get(key)
                after = locals_.get(key)
                path = f"/$local/{key.replace('~', '~0').replace('/', '~1')}"
                if after is not None and (
                    before is None
                    or ("resetKey" in before) != ("resetKey" in after)
                    or not _json_equal(before.get("resetKey"), after.get("resetKey"))
                ):
                    messages.append(wire.data(path, True, deepcopy(after["initial"])))
                elif after is None:
                    messages.append(wire.data(path, False, None))
                elif before is not None:
                    locals_[key] = before

        delivered = {
            **(previous.delivered_components if previous else {}),
            **components,
        }
        if self._version == "1.0" and declaration.catalog_id in (
            STANDARD_CATALOG,
            BASIC_V1,
        ):
            _order_template_updates(messages, delivered, previous)
        self._surfaces[surface_id] = SurfaceSnapshot(
            catalog_id=declaration.catalog_id,
            components=components,
            data=data,
            locals=locals_,
            delivered_components=delivered,
        )
        return messages

    def has_component(self, surface_id: str, source: str) -> bool | None:
        surface = self._surfaces.get(surface_id)
        return None if surface is None else source in surface.components

    def matches_action(
        self, surface_id: str, source: str, event_name: str
    ) -> bool | None:
        surface = self._surfaces.get(surface_id)
        if surface is None:
            return None
        node = surface.components.get(source)
        if node is None:
            return False
        if surface.catalog_id not in (STANDARD_CATALOG, BASIC_V1):
            return True
        return node["component"] == "Button" and bool(
            node["action"].get("event", {}).get("name") == event_name
        )

    def close(self, surface_id: str) -> list[dict[str, Any]]:
        if self._surfaces.pop(surface_id, None) is None:
            return []
        return [SurfaceWire(surface_id, self._version).delete()]

    def sync_data(self, surface_id: str, data: dict[str, Any]) -> None:
        surface = self._surfaces.get(surface_id)
        if surface is not None:
            surface.data = deepcopy(data)
