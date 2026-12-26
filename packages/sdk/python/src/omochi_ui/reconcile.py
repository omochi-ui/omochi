from __future__ import annotations

from copy import deepcopy
from dataclasses import dataclass, field
from itertools import chain
from typing import Any

from .errors import CapabilityError, DeclarationError
from .ir import Declaration, validate_declaration_surface_id
from .snapshot import _is_array_index
from .v1 import IndexScope
from .wire import (
    PROTOCOL_VERSION,
    STANDARD_CATALOG,
    SurfaceWire,
    WireVersion,
    flatten,
)

__all__ = ["PROTOCOL_VERSION", "STANDARD_CATALOG", "Reconciler"]


@dataclass(slots=True)
class _InputHistory:
    # Potential writes that a confirmation screen can still submit.
    submitted_drafts: set[str] = field(default_factory=set)
    gap_samples: dict[str, set[str]] = field(default_factory=dict)
    selections: set[str] = field(default_factory=set)


@dataclass(slots=True)
class _InputProtection:
    parents: set[str] = field(default_factory=set)
    inputs: _InputHistory = field(default_factory=_InputHistory)


@dataclass(slots=True)
class SurfaceSnapshot:
    catalog_id: str
    components: dict[str, dict[str, Any]]
    scopes: dict[str, IndexScope]
    inputs: _InputHistory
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


def _lookup(data: dict[str, Any], path: str) -> Any:
    value: Any = data
    for segment in path.split("/")[1:]:
        key = segment.replace("~1", "/").replace("~0", "~")
        if isinstance(value, dict) and key in value:
            value = value[key]
        elif (
            isinstance(value, (list, tuple))
            and key.isascii()
            and key.isdigit()
            and (key == "0" or not key.startswith("0"))
            and len(key) <= 16
            and int(key) < len(value)
        ):
            value = value[int(key)]
        else:
            return ...
    return value


def _resolve(base: str, path: str) -> str:
    if path in ("", "."):
        return base
    prefix = "" if path.startswith("/") else base
    return prefix + "".join("/" + part for part in path.split("/") if part)


def _indexed_below(path: str, parent: str) -> bool:
    return _is_array_index(path[len(parent) + 1 :].partition("/")[0])


def _bindings(
    components: dict[str, dict[str, Any]],
    scopes: dict[str, IndexScope],
    data: dict[str, Any],
    inherited: set[str],
    gap_rows: dict[str, set[str]] | None = None,
    samples: dict[str, set[str]] | None = None,
) -> tuple[set[str], set[str], set[str]]:
    paths: set[str] = set()
    submitted: set[str] = set()
    # A picker or a write below a collection can populate it. Visit
    # its templates whether we found the template or the input first.
    selections: set[str] = set()
    templates: dict[str, list[str]] = {}
    new_rows: dict[str, set[str]] = {}
    # The encoder records ordinary and template edges, including custom slots.
    pending = [("root", "")]
    visited: set[tuple[str, str]] = set()

    def visit_row(target: str, collection: str, row: str) -> None:
        # A picker can create arbitrary rows. A direct write, however, gives
        # the exact base for the row's relative bindings and submitted fields.
        paths.add(row)
        selections.add(row)
        pending.append((target, "/$local" if row == collection else row))

    def mark_row(collection: str, row: str) -> None:
        selections.add(row)
        extra = new_rows.setdefault(collection, set())
        if row in extra:
            return
        extra.add(row)
        for target in templates.get(collection, []):
            visit_row(target, collection, row)

    # A confirmation list may outlive the editor that introduced the row.
    for row in inherited:
        if _lookup(data, row) is ...:
            new_rows.setdefault(row.rpartition("/")[0], set()).add(row)

    while pending:
        key, base = pending.pop()
        if (key, base) in visited or key not in components:
            continue
        visited.add((key, base))
        component = components[key]
        if key not in scopes:
            continue
        scope = scopes[key]
        if scope.binding is not None:
            binding = _resolve(base, scope.binding)
            paths.add(binding)
            if samples and base in samples and not scope.binding.startswith("/"):
                samples[base].add(binding[len(base) :])
            if component["component"] == "ChoicePicker":
                mark_row(binding, binding)
            for parent in _ancestors(binding):
                rows = _lookup(data, parent)
                if rows is ... or rows is None:
                    mark_row(parent, parent)
                elif isinstance(rows, dict) or (
                    isinstance(rows, (list, tuple)) and _indexed_below(binding, parent)
                ):
                    row = parent + "/" + binding[len(parent) + 1 :].partition("/")[0]
                    if _lookup(data, row) is ...:
                        mark_row(parent, row)
        submitted.update(_resolve(base, field) for field in scope.submitted)
        pending.extend((child, base) for child in scope.children)
        for target, path in scope.templates:
            prefix = _resolve(base, path)
            # A local template can have client-created rows. Keep absolute
            # bindings reachable without guessing the current row count.
            if prefix == "/$local" or prefix.startswith("/$local/"):
                pending.append((target, "/$local"))
                continue
            if prefix in inherited:
                new_rows.setdefault(prefix, set()).add(prefix)
            templates.setdefault(prefix, []).append(target)
            for row in new_rows.get(prefix, set()):
                visit_row(target, prefix, row)
            if gap_rows:
                pending.extend((target, row) for row in gap_rows.get(prefix, set()))
            rows = _lookup(data, prefix)
            if isinstance(rows, (list, tuple)):
                pending.extend((target, f"{prefix}/{i}") for i in range(len(rows)))
            elif isinstance(rows, dict):
                for name in rows:
                    if not name:
                        continue
                    segment = name.replace("~", "~0").replace("/", "~1")
                    pending.append((target, f"{prefix}/{segment}"))
    return paths, submitted, selections


def _ancestors(path: str) -> set[str]:
    return {path[:i] for i, c in enumerate(path) if c == "/" and i}


def _submits_path(submitted: set[str], path: str) -> bool:
    return (
        "" in submitted
        or path in submitted
        or not submitted.isdisjoint(_ancestors(path))
    )


def _array_row(path: str) -> tuple[str, int] | None:
    collection, _, key = path.rpartition("/")
    if len(key) > 5 or not _is_array_index(key) or int(key) > 10000:
        return None
    return collection, int(key)


def _referenced_gap_rows(
    old: set[str],
    previous: SurfaceSnapshot,
    after: dict[str, Any],
    fields: set[str],
    submitted: set[str],
    samples: dict[str, set[str]],
) -> dict[str, set[str]]:
    # Sparse writes mount editable null rows. Only revisit rows that a
    # live field or action can read.
    gaps: dict[str, range] = {}
    for path in old | previous.inputs.gap_samples.keys():
        row = _array_row(path)
        if row is None:
            continue
        collection, index = row
        # The creating write lies just outside the gap. A saved sample lies inside.
        end = index + 1 if path in previous.inputs.gap_samples else index
        rows = _lookup(previous.data, collection)
        if isinstance(rows, (list, tuple)) and end > len(rows):
            gaps[collection] = range(
                len(rows), max(end, gaps.get(collection, range(0)).stop)
            )
    referenced: dict[str, set[str]] = {}
    if not gaps:
        return referenced
    # A submission of the entire list has no index. Check newly declared
    # rows and use the last gap row to represent any still-absent suffix.
    for collection, gap in gaps.items():
        if not _submits_path(submitted, collection):
            continue
        sample = f"{collection}/{gap.stop - 1}"
        paths = {sample}
        following = _lookup(after, collection)
        if isinstance(following, (list, tuple)):
            if len(following) < gap.stop:
                samples[sample] = previous.inputs.gap_samples.get(sample, set()).copy()
            paths.update(
                f"{collection}/{i}"
                for i in range(gap.start, min(len(following), gap.stop))
            )
        referenced[collection] = paths
    for input_path in chain(fields, submitted):
        for path in _ancestors(input_path) | {input_path}:
            row = _array_row(path)
            if row is None:
                continue
            collection, index = row
            gap = gaps.get(collection)
            if gap and index in gap:
                referenced.setdefault(collection, set()).add(path)
    # Only relative template bindings repeat. An absolute editor may
    # target the sample itself without applying to any other row.
    for sample, suffixes in previous.inputs.gap_samples.items():
        collection, _, key = sample.rpartition("/")
        for path in referenced.get(collection, set()):
            if int(path.rpartition("/")[2]) <= int(key):
                old.update(path + suffix for suffix in suffixes)
    return referenced


def _protect_inputs(
    previous: SurfaceSnapshot,
    components: dict[str, dict[str, Any]],
    scopes: dict[str, IndexScope],
    data: dict[str, Any],
) -> _InputProtection:
    inputs = _InputHistory()
    submitted_drafts = inputs.submitted_drafts
    selections = inputs.selections
    gap_samples = inputs.gap_samples
    old, _, prior = _bindings(
        previous.components, previous.scopes, previous.data, previous.inputs.selections
    )
    # A confirmation action can retain a selection without its picker or list.
    prior.update(previous.inputs.selections)
    inherited = {
        p for p in prior if _json_equal(_lookup(previous.data, p), _lookup(data, p))
    }
    fields, submitted, current = _bindings(components, scopes, data, inherited)
    selections.update(current)
    gaps = _referenced_gap_rows(old, previous, data, fields, submitted, gap_samples)
    if gaps:
        # Resolve the actual editor paths so submissions of a parent object
        # or a selected child use the same rules as declared rows.
        expanded, _, _ = _bindings(
            previous.components,
            previous.scopes,
            previous.data,
            previous.inputs.selections,
            gaps,
            gap_samples,
        )
        old.update(expanded)
    old.update(previous.inputs.submitted_drafts)
    # A row created by a closed editor may still be mounted in the list.
    candidates = old | (inherited & fields)
    # Builder inputs can also be consumed directly by action contexts.
    builder_inputs = previous.data.get("inputs")
    if isinstance(builder_inputs, dict):
        candidates.update(
            "/inputs/" + k.replace("~", "~0").replace("/", "~1") for k in builder_inputs
        )
    # Reading one selected item still depends on the entire edited selection.
    submitted_parents = {parent for field in submitted for parent in _ancestors(field)}
    parents: set[str] = set()
    for path in candidates:
        # Absent in both declarations is also unchanged: a client may already
        # have created the leaf locally.
        if _json_equal(_lookup(previous.data, path), _lookup(data, path)):
            ancestors = _ancestors(path)
            # A confirmation screen may remove an editor but still submit its
            # value or a containing object. Read-only fields never create drafts.
            if path in old and path not in fields:
                if path not in submitted_parents and not _submits_path(submitted, path):
                    continue
                submitted_drafts.add(path)
                if path in inherited:
                    selections.add(path)
            for parent in ancestors:
                # An indexed draft creates a missing or null parent as an array.
                if (
                    _indexed_below(path, parent)
                    and _lookup(previous.data, parent) in (..., None)
                    and isinstance(_lookup(data, parent), dict)
                ):
                    raise DeclarationError("draft parent may already be an array")
                parents.add(parent)
    return _InputProtection(parents, inputs)


def _row_id(value: Any) -> Any:
    return value.get("id", ...) if isinstance(value, dict) else ...


def _data_diff(
    before: Any, after: Any, protected: set[str], modern: bool, path: str = ""
) -> list[tuple[str, bool, Any]]:
    if _json_equal(before, after):
        return []
    # Keep array positions stable when patching siblings of a live input.
    if (
        path in protected
        and isinstance(before, (list, tuple))
        and isinstance(after, (list, tuple))
        and len(before) == len(after)
    ):
        patches = []
        for index, (left, right) in enumerate(zip(before, after)):
            if index > 10000:
                if not _json_equal(left, right):
                    raise DeclarationError("array index limit exceeded")
                continue
            row_path = f"{path}/{index}"
            # Patching just the ID would attach an unsent edit to another row.
            if row_path in protected and not _json_equal(_row_id(left), _row_id(right)):
                raise DeclarationError("edited row identity changed")
            patches.extend(_data_diff(left, right, protected, modern, row_path))
        return patches
    creating = (before is ... or before is None) and path in protected
    if creating:
        before = {}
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
            and path not in protected
        ):
            return [(path, True, deepcopy(after))]
        changes: list[tuple[str, bool, Any]] = []
        keys = sorted(before.keys() | after.keys())
        if creating:
            # A numeric first write would create an array on a client with no draft.
            first = next((key for key in keys if not _is_array_index(key)), None)
            if first is None:
                raise DeclarationError("cannot create a protected object")
            keys.remove(first)
            keys.insert(0, first)
        for key in keys:
            escaped = key.replace("~", "~0").replace("/", "~1")
            child_path = f"{path}/{escaped}"
            if key not in after:
                changes.append((child_path, False, None))
            else:
                changes.extend(
                    _data_diff(
                        before.get(key, ...), after[key], protected, modern, child_path
                    )
                )
        return changes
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
        components, scopes = flatten(
            self._version, declaration.root, declaration.catalog_id, sites
        )
        previous = self._surfaces.get(surface_id)
        messages: list[dict[str, Any]] = []
        protection = _InputProtection()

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
            if self._version == "1.0":
                protection = _protect_inputs(
                    previous, components, scopes, declaration.data
                )
            protected = protection.parents
            for path, has_value, value in _data_diff(
                previous.data, declaration.data, protected, self._version == "1.0"
            ):
                if path in protected:
                    raise DeclarationError("replacement would reset an input")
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
            scopes=scopes,
            inputs=protection.inputs,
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
