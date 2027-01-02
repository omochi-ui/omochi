from __future__ import annotations

from collections import Counter
from collections.abc import Callable, Iterator
from copy import deepcopy
from dataclasses import dataclass, field, replace
from typing import Any, NamedTuple

from .errors import CapabilityError, DeclarationError
from .expression import MERGE_OBJECTS_CAPABILITY
from .ir import Declaration, validate_declaration_surface_id
from .row_order import (
    AMBIGUOUS_ROWS,
    ambiguous_rows,
    order_rows,
    possible_collision_rows,
    row_id,
)
from .row_order import (
    _key as row_key,
)
from .snapshot import (
    _clone,
    _ordinary_children,
    _order_template_components,
    _pointer_parts,
    _template_updates_commute,
    _update_at_pointer,
    _validate_template_data_updates,
)
from .v1 import BASIC_V1, IndexScope, _is_array_index
from .wire import (
    PROTOCOL_VERSION,
    STANDARD_CATALOG,
    SurfaceWire,
    WireVersion,
    flatten,
)

__all__ = ["PROTOCOL_VERSION", "STANDARD_CATALOG", "Reconciler"]


_HISTORY_LIMIT = 100_000


class _Owner(NamedTuple):
    template: str
    base: str
    row: str
    relative: bool
    relative_field: bool = False


_Chain = tuple[_Owner, ...]
_MapBinding = tuple[str, str, str]


def _source(owner: _Owner) -> _MapBinding:
    return owner.template, owner.base, owner.row.rpartition("/")[0]


# Map depths stay valid when an endpoint is projected to another sparse row.
def _map_depths(path: str, collections: set[str]) -> tuple[int, ...]:
    return tuple(sorted(p.count("/") for p in _prefixes(path) & collections))


class _Depths(NamedTuple):
    target: tuple[int, ...] = ()
    owners: tuple[tuple[int, ...], ...] = ()


class _Occurrence(NamedTuple):
    chain: _Chain
    maps: _Depths = _Depths()

    def sites(self, binding: str) -> Iterator[tuple[str, tuple[int, ...]]]:
        yield binding, self.maps.target
        for owner, depths in zip(self.chain, self.maps.owners, strict=True):
            yield owner.row, depths

    def mapped_paths(self, binding: str) -> Iterator[str]:
        for path, depths in self.sites(binding):
            for key in _prefixes(path):
                if key.count("/") in depths:
                    yield key

    def replaced(
        self,
        binding: str,
        changed: set[str],
        before: Any,
        after: Any,
        collections: set[str],
    ) -> bool:
        for i, (path, depths) in enumerate(self.sites(binding)):
            for key in _prefixes(path):
                depth = key.count("/")
                if (i == 0 and key == path) or depth in depths:
                    continue
                if (
                    _named_row_fill(
                        before, after, key, key.rpartition("/")[0] in collections
                    )
                    and row_id(_lookup(after, key)) is not ...
                ):
                    if depth - 1 not in depths:
                        return True
                elif key in changed:
                    return True
        return False


class _Template(NamedTuple):
    target: str
    owners: _Chain
    template: str
    base: str
    relative: bool

    def occurrence(self, row: str) -> tuple[str, str, _Chain]:
        return (
            self.target,
            row,
            self.owners + (_Owner(self.template, self.base, row, self.relative),),
        )


@dataclass(slots=True)
class _InputHistory:
    # Possible writes, never user values. A sparse write to index n
    # mounts rows [length, n) with the same relative template fields.
    overflow: bool = False
    paths: set[str] = field(default_factory=set)
    rows: set[str] = field(default_factory=set)
    # Distinct screens can mount different owners at different endpoints.
    ranges: dict[str, dict[str, set[int]]] = field(default_factory=dict)
    # Absolute bindings can outlive the template rows that supplied them.
    owners: dict[str, set[_Occurrence]] = field(default_factory=dict)
    # Direct keys, including "id", name independent inputs or template rows.
    collections: set[str] = field(default_factory=set)
    # Map siblings can affect an edited row even with no editors of their own.
    map_bindings: set[tuple[_MapBinding, ...]] = field(default_factory=set)

    def register(
        self,
        data: dict[str, Any],
        binding: str,
        occurrence: _Occurrence,
    ) -> None:
        self.owners.setdefault(binding, set()).add(occurrence)
        chain = occurrence.chain
        # Relative descendants mount in every enclosing gap, up to
        # the first absolutely bound collection.
        if chain and chain[-1].relative_field:
            for owner in reversed(chain):
                if position := _array_row(owner.row):
                    collection, index = position
                    rows = _lookup(data, collection)
                    start = (
                        len(rows)
                        if isinstance(rows, (list, tuple))
                        else 0
                        if rows in (..., None)
                        else index
                    )
                    if index > start:
                        suffix = binding[len(owner.row) :]
                        fields = self.ranges.setdefault(collection, {})
                        fields.setdefault(suffix, set()).add(index)
                if not owner.relative:
                    break

    def index_maps(self) -> None:
        self.collections = {"/inputs", "/$local"}
        for binding, occurrences in self.owners.items():
            for occurrence in occurrences:
                self.collections.update(occurrence.mapped_paths(binding))

    def changed_maps(self, before: dict[str, Any], after: dict[str, Any]) -> set[str]:
        # An id key can identify a record for another occurrence.
        return {
            path
            for path in self.collections
            if not _json_equal(
                row_id(_lookup(before, path)), row_id(_lookup(after, path))
            )
        }

    def same_identity(self, path: str, before: Any, after: Any) -> bool:
        mapped = path in self.collections
        return _json_equal(row_id(before, mapped), row_id(after, mapped))

    def removed_row(
        self, path: str, before: dict[str, Any], after: dict[str, Any]
    ) -> bool:
        for key in _ancestors(path):
            old, new = _lookup(before, key), _lookup(after, key)
            if (
                old not in (..., None)
                and new not in (..., None)
                and isinstance(old, (list, tuple)) != isinstance(new, (list, tuple))
            ):
                return True
            if not _vacated(old, new):
                continue
            parent = key.rpartition("/")[0]
            if parent in self.collections or isinstance(_lookup(before, parent), list):
                return True
        return False

    def same_record(
        self,
        path: str,
        before: dict[str, Any],
        after: dict[str, Any],
        map_depths: tuple[int, ...] | None = None,
    ) -> bool:
        if _vacated(_lookup(before, path), _lookup(after, path)) or self.removed_row(
            path, before, after
        ):
            return False
        return all(
            (
                key in self.collections
                if map_depths is None
                else key.count("/") in map_depths
            )
            or _json_equal(row_id(_lookup(before, key)), row_id(_lookup(after, key)))
            or _named_row_fill(
                before,
                after,
                key,
                key.rpartition("/")[0] in self.collections
                if map_depths is None
                else key.count("/") - 1 in map_depths,
            )
            for key in _prefixes(path)
        )

    def retain_templates(
        self,
        before: dict[str, Any],
        after: dict[str, Any],
        *,
        before_patch: bool = False,
    ) -> set[str]:
        # Parent replacement can preserve rows. A row absent on both sides
        # may exist only in the client's projection.
        removed: set[str] = set()

        def mapped_paths() -> set[str]:
            return {
                "/inputs",
                "/$local",
                *(chain[-1][2] for chain in self.map_bindings),
            }

        collections = mapped_paths()

        def live(base: str) -> bool:
            prior, current = _lookup(before, base), _lookup(after, base)
            if (
                prior is not ...
                and _replaced_row_value(prior, current)
                and not _named_row_fill(
                    before, after, base, base.rpartition("/")[0] in collections
                )
            ):
                removed.update(_prefixes(base))
                return False
            for path in sorted(_prefixes(base), key=len):
                old, new = _lookup(before, path), _lookup(after, path)
                if old is not ... and isinstance(old, (list, tuple)) != isinstance(
                    new, (list, tuple)
                ):
                    removed.update(_prefixes(path))
                    return False
                if (
                    path not in collections
                    and not _json_equal(row_id(old), row_id(new))
                    and not _named_row_fill(
                        before, after, path, path.rpartition("/")[0] in collections
                    )
                ):
                    removed.update(_prefixes(path + "/id"))
                    return False
            return True

        self.map_bindings = {
            chain
            for chain in self.map_bindings
            if all(not base or live(base) for _, base, _ in chain)
        }
        # Check collisions after dropping registrations whose parents were
        # replaced. Their old maps no longer make an identified row anonymous.
        if not before_patch:
            collections = mapped_paths()
        parents = collections | {
            parent
            for chain in self.map_bindings
            for _, base, _ in chain
            for parent in _ancestors(base)
        }
        ambiguous = {
            row
            for parent in parents
            for row in ambiguous_rows(
                parent, _lookup(before, parent), _lookup(after, parent), collections
            )
        }

        def unambiguous(base: str) -> bool:
            for path in sorted(_prefixes(base), key=len):
                if path in ambiguous:
                    removed.update(_prefixes(path))
                    return False
            return True

        self.map_bindings = {
            chain
            for chain in self.map_bindings
            if all(not base or unambiguous(base) for _, base, _ in chain)
        }
        return removed

    def prune_owners(
        self, expired: Callable[[str, _Occurrence], bool] | None = None
    ) -> None:
        # Each occurrence has its own chain, including standalone editors.
        for path, chains in list(self.owners.items()):
            if expired is not None:
                chains.difference_update({c for c in chains if expired(path, c)})
            if not chains:
                self.paths.discard(path)
            if path not in self.paths:
                del self.owners[path]
        # Only template occurrences at this endpoint mount the intervening
        # rows. A standalone binding to the same field cannot keep them alive.
        for collection, fields in list(self.ranges.items()):
            for suffix, ends in list(fields.items()):
                for index in ends.copy():
                    row = f"{collection}/{index}"
                    if not any(
                        owner.row == row
                        for chain, _ in self.owners.get(row + suffix, ())
                        for owner in chain
                    ):
                        ends.remove(index)
                if not ends:
                    del fields[suffix]
            if not fields:
                del self.ranges[collection]


@dataclass(slots=True)
class _InputProtection:
    parents: set[str] = field(default_factory=set)
    inputs: _InputHistory = field(default_factory=_InputHistory)
    collections: set[str] = field(default_factory=set)
    removed: set[str] = field(default_factory=set)

    retiring: set[str] = field(default_factory=set)
    prerequisites: set[str] | None = None
    registered: set[tuple[_MapBinding, ...]] = field(default_factory=set)
    live_maps: set[str] = field(default_factory=set)


@dataclass(slots=True)
class SurfaceSnapshot:
    catalog_id: str
    components: dict[str, dict[str, Any]]
    scopes: dict[str, IndexScope]
    inputs: _InputHistory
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
    if isinstance(before, (list, tuple)) and isinstance(after, (list, tuple)):
        return len(before) == len(after) and all(
            _json_equal(left, right) for left, right in zip(before, after)
        )
    return before == after


def _decode_key(segment: str) -> str:
    return segment.replace("~1", "/").replace("~0", "~")


def _replaced_row_value(old: Any, new: Any) -> bool:
    if isinstance(old, (dict, list, tuple)) and isinstance(new, (dict, list, tuple)):
        return isinstance(old, dict) != isinstance(new, dict)
    return not _json_equal(old, new)


def _vacated(prior: Any, current: Any) -> bool:
    # A pre-existing gap can own a local edit. A newly vacant slot cannot.
    return prior is not ... and (
        current is ... or (current is None and prior is not None)
    )


def _named_row_fill(
    before: dict[str, Any], after: dict[str, Any], row: str, named: bool
) -> bool:
    if not named or not row or _lookup(before, row) is not None:
        return False
    parent = row.rpartition("/")[0]
    return (
        isinstance(_lookup(before, parent), dict)
        and isinstance(_lookup(after, parent), dict)
        and isinstance(_lookup(after, row), dict)
    )


def _filled_array_row(before: dict[str, Any], after: dict[str, Any], row: str) -> bool:
    return (
        _lookup(before, row) is None
        and _lookup(after, row) not in (..., None)
        and isinstance(_lookup(before, row.rpartition("/")[0]), (list, tuple))
    )


def _inside_row(binding: str, row: str) -> bool:
    return binding == row or binding.startswith(row + "/")


def _lookup(data: Any, path: str) -> Any:
    value: Any = data
    for segment in path.split("/")[1:]:
        key = _decode_key(segment)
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
    return prefix + "".join(
        "/" + part.replace("~", "~0").replace("/", "~1")
        for part in _pointer_parts(path, relative=True)
        if part
    )


def _indexed_below(path: str, parent: str) -> bool:
    return _is_array_index(path[len(parent) + 1 :].partition("/")[0])


def _local_value(locals_: dict[str, dict[str, Any]], path: str) -> Any:
    name, _, tail = path.removeprefix("/$local/").partition("/")
    key = _decode_key(name)
    if key not in locals_:
        return ...
    value = locals_[key]["initial"]
    return _lookup(value, "/" + tail) if tail else value


def _bindings(
    components: dict[str, dict[str, Any]],
    scopes: dict[str, IndexScope],
    data: dict[str, Any],
    inherited: set[str],
    locals_: dict[str, dict[str, Any]],
    register: Callable[[str, str, str, _Chain], None],
    history: _InputHistory | None = None,
) -> tuple[set[str], set[str], set[str]]:
    paths: set[str] = set()
    submitted: set[str] = set()
    # A picker or a write below a collection can populate it. Visit
    # its templates whether we found the template or the input first.
    created: set[str] = set()
    templates: dict[str, list[_Template]] = {}
    new_rows: dict[str, set[str]] = {}
    # The encoder records ordinary and template edges, including custom slots.
    pending: list[tuple[str, str, _Chain]] = [("root", "", ())]
    visited: set[tuple[str, str, _Chain]] = set()

    def visit_row(edge: _Template, row: str) -> None:
        paths.add(row)
        created.add(row)
        pending.append(edge.occurrence(row))

    def mark_row(collection: str, row: str) -> None:
        created.add(row)
        extra = new_rows.setdefault(collection, set())
        if row in extra:
            return
        extra.add(row)
        for edge in templates.get(collection, []):
            visit_row(edge, row)

    # A confirmation list may outlive the editor that introduced the row.
    for row in inherited:
        if _lookup(data, row) is ...:
            new_rows.setdefault(row.rpartition("/")[0], set()).add(row)

    occurrences = 0
    while pending:
        key, base, owners = pending.pop()
        if (key, base, owners) in visited or key not in components:
            continue
        visited.add((key, base, owners))
        component = components[key]
        if key not in scopes:
            continue
        scope = scopes[key]
        # Nested absolute collections can otherwise expand into a Cartesian product.
        if scope.binding is not None or scope.templates:
            occurrences += 1
            if occurrences > _HISTORY_LIMIT:
                raise DeclarationError("draft history limit exceeded")
        if scope.binding is not None:
            binding = _resolve(base, scope.binding)
            paths.add(binding)
            if history is not None:
                chain = owners
                if owners and not scope.binding.startswith("/"):
                    chain = (*owners[:-1], owners[-1]._replace(relative_field=True))
                history.register(data, binding, _Occurrence(chain))
            if component["component"] == "ChoicePicker":
                # A picker can populate an empty collection. Visit one representative.
                mark_row(binding, binding + "/0")
            for parent in _ancestors(binding):
                rows = _lookup(data, parent)
                if (
                    rows is ...
                    or rows is None
                    or isinstance(rows, dict)
                    or (
                        isinstance(rows, (list, tuple))
                        and _indexed_below(binding, parent)
                    )
                ):
                    row = parent + "/" + binding[len(parent) + 1 :].partition("/")[0]
                    if _lookup(data, row) is ...:
                        mark_row(parent, row)
        submitted.update(_resolve(base, field) for field in scope.submitted)
        pending.extend((child, base, owners) for child in scope.children)
        for target, path in scope.templates:
            prefix = _resolve(base, path)
            register(key, base, prefix, owners)
            edge = _Template(target, owners, key, base, not path.startswith("/"))
            # Both local and server collections can gain rows from an editor.
            templates.setdefault(prefix, []).append(edge)
            for row in new_rows.get(prefix, set()):
                visit_row(edge, row)
            if not prefix and "$local" not in data:
                pending.append(edge.occurrence("/$local"))
            local = prefix == "/$local" or prefix.startswith("/$local/")
            rows = (
                locals_
                if prefix == "/$local"
                else _local_value(locals_, prefix)
                if local
                else _lookup(data, prefix)
            )
            if isinstance(rows, (list, tuple)):
                for i in range(len(rows)):
                    row = f"{prefix}/{i}"
                    pending.append(edge.occurrence(row))
            elif isinstance(rows, dict):
                for name in rows:
                    if not name:
                        continue
                    segment = name.replace("~", "~0").replace("/", "~1")
                    row = f"{prefix}/{segment}"
                    pending.append(edge.occurrence(row))
            elif local:
                pending.append(edge.occurrence(prefix + "/0"))
    return paths, submitted, created


def _ancestors(path: str) -> set[str]:
    return {path[:i] for i, c in enumerate(path) if c == "/" and i}


def _prefixes(path: str) -> set[str]:
    return _ancestors(path) | {"", path}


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


def _nested_gaps(
    source: str,
    suffix: str,
    start: int,
    ranges: dict[str, dict[str, set[int]]],
    requested: Callable[[str, int, int, str], set[int]],
) -> Iterator[tuple[str, str]]:
    # Match each sparse index against its original endpoint, but descend
    # only through selected prefixes, never a product of sparse indices.
    outer, _, end = source.rpartition("/")
    field = source + suffix
    anchor = source
    rows = None
    for row in sorted(_ancestors(field), key=len) + [field]:
        if len(row) <= len(source) or not (inner := _array_row(row)):
            continue
        collection, index = inner
        rest = field[len(row) :]
        if index not in ranges.get(collection, {}).get(rest, ()):
            continue
        if rows is None:
            rows = [
                f"{outer}/{i}" for i in requested(outer, start, int(end) + 1, suffix)
            ]
        # An outer gap has no server children. Inner gaps start at zero.
        literal = collection[len(anchor) :]
        nested = []
        for base in rows:
            parent = base + literal
            for i in requested(parent, 0, index + 1, rest):
                actual = f"{parent}/{i}"
                nested.append(actual)
                if i < index:
                    yield actual, actual + rest
        if not nested:
            return
        rows = nested
        anchor = row


def _sparse_positions(
    row: str, before: dict[str, Any], after: dict[str, Any]
) -> tuple[str, int, int, int] | None:
    if position := _array_row(row):
        parent, end = position
        prior = _lookup(before, parent)
        current = _lookup(after, parent)
        if isinstance(current, (list, tuple)) and (
            prior in (..., None) or isinstance(prior, (list, tuple))
        ):
            start = len(prior) if isinstance(prior, (list, tuple)) else 0
            if end >= start:
                return parent, start, end, len(current)
    return None


def _owner_matcher(
    inputs: _InputHistory,
    before: dict[str, Any],
    after: dict[str, Any],
    *,
    synchronized: bool = False,
) -> tuple[
    Callable[[_Chain, _Depths, str, set[_Chain] | None], bool], Callable[[str], bool]
]:
    # Each render or sync has its own projection. Endpoints in the same
    # collection share a sorted prefix of surviving sparse positions.
    cache: dict[tuple[str, tuple[int, ...], bool], tuple[int, list[int]]] = {}
    collisions: dict[str, set[str]] = {}

    def unambiguous(row: str) -> bool:
        for path in _prefixes(row):
            if position := _array_row(path):
                parent, _ = position
                if parent not in collisions:
                    collisions[parent] = ambiguous_rows(
                        parent,
                        _lookup(before, parent),
                        _lookup(after, parent),
                        inputs.collections,
                    )
                if path in collisions[parent]:
                    return False
        return True

    # A changed scalar replaces an owner, but not a field of the same row.
    # Pre-existing gaps can still contain local edits.
    def same_owner(row: str, maps: tuple[int, ...], inside: bool) -> bool:
        old = _lookup(before, row)
        return (
            (old in (..., None) or not _replaced_row_value(old, _lookup(after, row)))
            and inputs.same_record(row, before, after, maps)
            and (inside or not _filled_array_row(before, after, row))
            and (not synchronized or unambiguous(row))
        )

    def surviving(row: str, maps: tuple[int, ...], inside: bool) -> Iterator[str]:
        if positions := _sparse_positions(row, before, after):
            parent, start, end, length = positions
            # One missing row represents the unobserved remainder.
            stop = max(start, min(end, length))
            key = (parent, maps, inside)
            cursor, rows = cache.get(key, (start, []))
            if cursor <= stop:
                for index in range(cursor, stop + 1):
                    if same_owner(f"{parent}/{index}", maps, inside):
                        rows.append(index)
                cache[key] = (stop + 1, rows)
            for index in rows:
                if index > stop:
                    break
                yield row if index == length else f"{parent}/{index}"
            return
        if same_owner(row, maps, inside):
            yield row

    projected = 0

    def same_owners(
        chain: _Chain, depths: _Depths, binding: str, confirmed: set[_Chain] | None
    ) -> bool:
        nonlocal projected
        if confirmed is None and all(
            same_owner(o.row, depths.owners[i], _inside_row(binding, o.row))
            for i, o in enumerate(chain)
        ):
            return True
        prefixes: list[_Chain] = [()]
        for i, owner in enumerate(chain):
            maps = depths.owners[i]
            suffix = owner.row[len(owner.base) :] if owner.relative else owner.row
            rows = []
            for prefix in prefixes:
                base = prefix[-1].row if prefix else ""
                target = base + suffix if owner.relative else suffix
                for row in surviving(target, maps, _inside_row(binding, owner.row)):
                    if confirmed is None and i + 1 == len(chain):
                        return True
                    if confirmed is not None:
                        projected += 1
                        if projected > _HISTORY_LIMIT:
                            inputs.overflow = True
                            return False
                    rows.append((*prefix, owner._replace(base=base, row=row)))
                if confirmed is None and not owner.relative:
                    break
            if not rows:
                return False
            prefixes = rows
        if confirmed is not None:
            confirmed.update(prefixes)
        return True

    return same_owners, unambiguous


def _retained_rows(
    inputs: _InputHistory, before: dict[str, Any], after: dict[str, Any]
) -> set[str]:
    _, unambiguous = _owner_matcher(inputs, before, after, synchronized=True)
    return {
        path
        for path in inputs.rows
        if _json_equal(_lookup(before, path), _lookup(after, path))
        and inputs.same_record(path, before, after)
        and unambiguous(path)
    }


def _protect_inputs(
    previous: SurfaceSnapshot,
    components: dict[str, dict[str, Any]],
    scopes: dict[str, IndexScope],
    data: dict[str, Any],
    resets: set[str],
    locals_: dict[str, dict[str, Any]],
) -> _InputProtection:
    if previous.inputs.overflow:
        raise DeclarationError("draft history limit exceeded")
    inputs = _InputHistory(
        ranges=deepcopy(previous.inputs.ranges),
    )
    # Rebuild this index from surviving occurrences and the two screens.
    # An editor can still own a draft after its template is hidden.
    inputs.collections.update(("/inputs", "/$local"))

    def rebinds(binding: _MapBinding, *, registration: bool = False) -> bool:
        template, base, collection = binding
        scope = scopes.get(template)
        # A static replacement ends the registration, but not earlier edits.
        if not scope or not scope.templates:
            return registration and template in components
        return all(_resolve(base, path) != collection for _, path in scope.templates)

    visible = inputs.collections.copy()

    def collection_of(chain: tuple[_MapBinding, ...]) -> str:
        return chain[-1][2]

    def register(sources: tuple[_MapBinding, ...]) -> None:
        visible.add(collection_of(sources))
        if any(rebinds(binding, registration=True) for binding in sources):
            return
        inputs.map_bindings.add(sources)

    for sources in previous.inputs.map_bindings:
        register(sources)
    paths, _, rows = _bindings(
        previous.components,
        previous.scopes,
        previous.data,
        previous.inputs.rows,
        previous.locals,
        lambda template, base, path, owners: register(
            (*map(_source, owners), (template, base, path))
        ),
        inputs,
    )
    # Keep live registrations separate from maps belonging to prior edits.
    registered = inputs.map_bindings.copy()
    retiring = set(map(collection_of, registered))
    removed = inputs.retain_templates(previous.data, data)
    protection = _InputProtection(
        inputs=inputs,
        removed=removed,
        registered=registered,
        collections=set(map(collection_of, inputs.map_bindings)),
    )
    # Local updates follow server data and only affect the next screen.
    if resets:
        inputs.map_bindings = {
            chain
            for chain in inputs.map_bindings
            if all(
                not _submits_path(resets, base)
                or _local_value(locals_, base) is not ...
                for _, base, _ in chain
            )
        }
        inputs.retain_templates(
            {
                "$local": {
                    key: local["initial"] for key, local in previous.locals.items()
                }
            },
            {"$local": {key: local["initial"] for key, local in locals_.items()}},
        )
    # Capture only this screen's roles, after visiting all sibling templates.
    for binding, occurrences in inputs.owners.items():
        inputs.owners[binding] = {
            _Occurrence(
                chain,
                _Depths(
                    _map_depths(binding, visible),
                    tuple(_map_depths(o.row, visible) for o in chain),
                ),
            )
            for chain, _ in occurrences
        }
    for binding, chains in previous.inputs.owners.items():
        inputs.owners.setdefault(binding, set()).update(chains)
    inputs.paths = previous.inputs.paths | paths
    inputs.rows = previous.inputs.rows | rows
    if resets:
        _retire_writes(inputs, resets)
    inputs.index_maps()
    inherited = _retained_rows(inputs, previous.data, data)
    active, submitted, _ = _bindings(
        components,
        scopes,
        data,
        inherited,
        locals_,
        lambda _id, _base, path, _owners: protection.live_maps.add(path),
    )

    protection.collections.update(inputs.collections, protection.live_maps)
    protection.retiring = retiring - protection.collections
    reads = active | submitted
    read_parents = {parent for field in reads for parent in _ancestors(field)}
    indices: dict[str, set[int]] = {}
    for path in reads | read_parents:
        if position := _array_row(path):
            indices.setdefault(position[0], set()).add(position[1])

    # Visit only addressed gaps or newly declared rows. One missing row
    # represents the remainder of a submitted sparse range at each level.
    def requested(collection: str, start: int, end: int, _rest: str = "") -> set[int]:
        result = {i for i in indices.get(collection, ()) if start <= i < end}
        if _submits_path(reads, collection):
            after = _lookup(data, collection)
            stop = len(after) if isinstance(after, (list, tuple)) else 0
            result.update(range(start, min(stop, end)))
            if max(start, stop) < end:
                result.add(max(start, stop))
        return result

    parents: set[str] = set()
    protected = {
        path
        for path in inputs.paths
        if path in read_parents or _submits_path(reads, path)
    }

    def include(row: str, field: str) -> bool:
        if (field in read_parents or _submits_path(reads, field)) and _lookup(
            data, field
        ) is ...:
            protected.add(field)
            parents.add(row)
            return True
        return False

    gap_sources: list[tuple[str, str]] = []
    for collection, fields in inputs.ranges.items():
        prior = _lookup(previous.data, collection)
        start = len(prior) if isinstance(prior, (list, tuple)) else 0
        for suffix, ends in fields.items():
            end = max(ends)
            first = end
            for i in requested(collection, start, end):
                row = f"{collection}/{i}"
                if include(row, row + suffix):
                    first = min(first, i)
            # The first protected gap intersects every relevant range.
            # Check each endpoint's owners once, not once per gap.
            for endpoint in ends:
                source = f"{collection}/{endpoint}"
                needed = first < endpoint
                for row, nested_field in _nested_gaps(
                    source, suffix, start, inputs.ranges, requested
                ):
                    if include(row, nested_field):
                        needed = True
                if needed:
                    gap_sources.append((source + suffix, source))

    # Builder inputs can also be consumed directly by action contexts.
    builder_inputs = previous.data.get("inputs")
    builder_paths = (
        {"/inputs/" + k.replace("~", "~0").replace("/", "~1") for k in builder_inputs}
        if isinstance(builder_inputs, dict)
        else set()
    )
    protected.update(builder_paths)
    prior_owned = set(inputs.owners)

    changed = inputs.changed_maps(previous.data, data)
    row_maps = protection.collections | protection.retiring

    def rebound(owner: _Owner) -> bool:
        return rebinds(_source(owner))

    same_owners, _ = _owner_matcher(inputs, previous.data, data)

    def filled_external(path: str, occurrence: _Occurrence) -> bool:
        return any(
            not _inside_row(path, owner.row)
            and _filled_array_row(previous.data, data, owner.row)
            for owner in occurrence.chain
        )

    inputs.prune_owners(filled_external)
    protected.difference_update(prior_owned - inputs.paths - builder_paths)

    def protect_owners(
        path: str, source: str | None = None, *, hidden: bool = False
    ) -> bool:
        retained = False
        for occurrence in inputs.owners.get(path, ()):
            if (
                not hidden
                and (source is not None or path in protected)
                and occurrence.replaced(path, changed, previous.data, data, row_maps)
            ):
                raise DeclarationError("edited row identity changed")
            chain = occurrence.chain
            outer = chain
            if source is not None:
                endpoint = next(
                    (i for i, owner in enumerate(chain) if owner.row == source), None
                )
                if endpoint is None:
                    continue
                outer = chain[:endpoint]
            if any(map(rebound, chain)):
                if hidden:
                    continue
                raise DeclarationError("replacement would rebind an input")
            if hidden and not same_owners(outer, occurrence.maps, path, None):
                continue
            retained = True
            # The addressed gap replaces the endpoint row. Keep outer owners.
            for owner in outer:
                parents.add(owner.row)
                parents.update(_ancestors(owner.row))
        return retained

    for endpoint_path, source in gap_sources:
        protect_owners(endpoint_path, source)

    def protect(path: str) -> None:
        if not _json_equal(
            _lookup(previous.data, path), _lookup(data, path)
        ) or inputs.removed_row(path, previous.data, data):
            return
        parents.add("")
        protect_owners(path)
        for parent in _ancestors(path):
            if (
                _indexed_below(path, parent)
                and _lookup(previous.data, parent) in (..., None)
                and isinstance(_lookup(data, parent), dict)
            ):
                raise DeclarationError("draft parent may already be an array")
            parents.add(parent)

    for path in protected:
        protect(path)

    def covered_by_range(path: str) -> bool:
        # A range represents only its own relative template fields.
        for row in _ancestors(path) | {path}:
            if row not in inputs.rows or (position := _array_row(row)) is None:
                continue
            collection, index = position
            if collection not in inputs.ranges:
                continue
            if path not in inputs.owners or (
                index in inputs.ranges[collection].get(path[len(row) :], ())
                and all(
                    any(o.row == row for o in chain)
                    for chain, _ in inputs.owners.get(path, ())
                )
            ):
                return True
        return False

    # A local edit can fill a sparse slot. Reading a sibling never
    # confirms that edit, even when the server supplies a null slot.
    for collection, fields in inputs.ranges.items():
        if (
            _submits_path(reads, collection)
            or covered_by_range(collection)
            or not inputs.same_record(collection, previous.data, data)
        ):
            continue
        prior = _lookup(previous.data, collection)
        start = len(prior) if isinstance(prior, (list, tuple)) else 0
        after = _lookup(data, collection)

        def unconfirmed(parent: str, lo: int, hi: int, rest: str) -> set[int]:
            rows = _lookup(data, parent)
            if not isinstance(rows, (list, tuple)):
                return set()
            return {
                i
                for i in range(lo, min(hi, len(rows)))
                if rows[i] is not None
                or not _submits_path(reads, f"{parent}/{i}{rest}")
            }

        for suffix, ends in fields.items():
            # Align collection ancestors by depth so relative map keys keep
            # their meaning when any sparse index changes width or position.
            first_by_maps: dict[tuple[int, ...], int] = {}
            for end in ends:
                source = f"{collection}/{end}"
                field = source + suffix
                maps = _map_depths(field, inputs.collections)
                first = first_by_maps.get(maps, start)
                if isinstance(after, (list, tuple)):
                    while first < min(len(after), end + 1) and (
                        _lookup(after[first], suffix) is not ...
                        or _submits_path(reads, f"{collection}/{first}{suffix}")
                        or not inputs.same_record(
                            f"{collection}/{first}{suffix}", previous.data, data, maps
                        )
                    ):
                        first += 1
                first_by_maps[maps] = first
                if first > end and not any(
                    _lookup(data, candidate) is ...
                    and inputs.same_record(candidate, previous.data, data, maps)
                    for _, candidate in _nested_gaps(
                        source, suffix, start, inputs.ranges, unconfirmed
                    )
                ):
                    continue
                if protect_owners(source + suffix, source, hidden=True):
                    parents.add(collection)
                    parents.update(_ancestors(collection))

    # An endpoint represents every gap up to it. Check the target separately
    # and let same_owners find any surviving position, even if the endpoint changed.
    inputs.prune_owners(
        lambda path, site: (
            not inputs.same_record(path, previous.data, data, site.maps.target)
            or any(map(rebound, site.chain))
            or not same_owners(site.chain, site.maps, path, None)
        )
    )
    # Unconfirmed sparse positions are covered by the range calculation.
    # On a confirmed row, hiding the field does not release its ancestors.
    for path in inputs.paths - protected:
        if not inputs.same_record(path, previous.data, data):
            continue
        if covered_by_range(path):
            continue
        protect(path)
    protection.parents = parents
    return protection


def _retire_writes(inputs: _InputHistory, writes: set[str]) -> None:
    for paths in (inputs.paths, inputs.rows, inputs.ranges):
        for path in list(paths):
            if _submits_path(writes, path):
                if isinstance(paths, dict):
                    del paths[path]
                else:
                    paths.remove(path)
    inputs.prune_owners(
        lambda _, site: any(_submits_path(writes, o.row) for o in site.chain)
    )


def _owner_replay_indices(
    registered: set[tuple[_MapBinding, ...]],
    changes: list[tuple[str, bool, Any]],
    before: dict[str, Any],
    after: dict[str, Any],
) -> list[int]:
    if not changes:
        return []
    owners = {
        path
        for chain in registered
        for _, base, _ in chain
        if base
        for path in _prefixes(base)
    }
    maps = {chain[-1][2] for chain in registered}
    collisions = set()
    arrays = set()
    for path in owners:
        for model in (before, after):
            rows = _lookup(model, path)
            if not isinstance(rows, (list, tuple)):
                continue
            arrays.add(path)
            groups: dict[Any, list[str]] = {}
            for index, row in enumerate(rows):
                if isinstance(row, dict):
                    groups.setdefault(row_id(row), []).append(f"{path}/{index}")
            for identity, siblings in groups.items():
                if len(siblings) > 1 and (
                    identity is ... or not maps.isdisjoint(siblings)
                ):
                    collisions.update(siblings)
    touched: dict[str, list[tuple[int, list[str]]]] = {}
    for path, _, _ in changes:
        for parent in _ancestors(path):
            if parent not in arrays or parent == path:
                continue
            index, _, tail = path[len(parent) + 1 :].partition("/")
            if _is_array_index(index):
                keys = [_decode_key(key) for key in tail.split("/")] if tail else []
                touched.setdefault(parent, []).append((int(index), keys))
    for parent, ops in touched.items():
        left, right = _lookup(before, parent), _lookup(after, parent)
        if (
            not isinstance(left, (list, tuple))
            or not isinstance(right, (list, tuple))
            or len(left) != len(right)
        ):
            continue
        candidates = {i for i in range(len(left)) if f"{parent}/{i}" in collisions}
        if len(candidates) < 2:
            continue
        possible = possible_collision_rows(left, right, ops, candidates)
        for i in candidates - possible:
            collisions.discard(f"{parent}/{i}")
    return [
        i
        for i, (path, _, _) in enumerate(changes)
        if path in owners
        or path.endswith("/id")
        and (path[:-3] in owners or path[:-3].rsplit("/", 1)[0] in arrays)
        or any(
            parent in collisions
            or parent in owners
            and _replaced_row_value(_lookup(before, parent), _lookup(after, parent))
            for parent in _ancestors(path) | {path}
        )
    ]


def _replay_template_owners(
    history: _InputHistory,
    initial: dict[str, Any],
    changes: list[tuple[str, bool, Any]],
    checkpoints: list[int],
) -> None:
    applied = _clone(initial)
    selected = set(checkpoints)
    owner_paths = {
        path
        for chain in history.map_bindings
        for _, base, _ in chain
        for path in _prefixes(base)
    }
    identities: dict[str, Counter[Any]] = {}
    for index, (path, present, value) in enumerate(changes[: checkpoints[-1] + 1]):
        if not history.map_bindings:
            return
        if index not in selected:
            identities.clear()
            applied = _update_at_pointer(
                applied, path, present, value, True, owned=True
            )
            continue

        # Existing scalar writes cannot replace an owner or change its ID.
        # Index affected sibling identities once and update only changed rows.
        ancestors = _ancestors(path)
        simple = (
            present
            and not isinstance(value, (dict, list, tuple))
            and not path.endswith("/id")
            and path not in owner_paths
            and all(
                isinstance(_lookup(applied, key), (dict, list)) for key in ancestors
            )
        )
        if simple:
            stable = True
            for parent in ancestors:
                siblings = _lookup(applied, parent)
                if not isinstance(siblings, list):
                    continue
                position, _, tail = path[len(parent) + 1 :].partition("/")
                if not tail or not _is_array_index(position):
                    stable = False
                    break
                row = siblings[int(position)]
                if not isinstance(row, dict):
                    continue
                counts = identities.get(parent)
                if counts is None:
                    counts = identities[parent] = Counter(
                        row_key(item) for item in siblings if isinstance(item, dict)
                    )
                before = row_key(row)
                after = row_key(
                    _update_at_pointer(
                        row, "/" + tail, present, value, True, copy_path=True
                    )
                )
                if before != after:
                    if counts[after]:
                        stable = False
                        break
                    counts[before] -= 1
                    if not counts[before]:
                        del counts[before]
                    counts[after] += 1
            if stable:
                applied = _update_at_pointer(
                    applied, path, present, value, True, owned=True
                )
                continue

        # Keep the old values for a real collision or a structural change.
        # Untouched branches are shared until this comparison completes.
        candidate = _update_at_pointer(
            applied, path, present, value, True, copy_path=True
        )
        history.retain_templates(applied, candidate, before_patch=True)
        identities.clear()
        applied = candidate


def _finish_inputs(
    inputs: _InputHistory,
    changes: list[tuple[str, bool, Any]],
    before: dict[str, Any],
    after: dict[str, Any],
) -> None:
    # Prune actual overwrites, not temporarily hidden fields.
    writes = {path for path, _, _ in changes}
    # A changed record ID retires hidden inputs on the whole record.
    for path, _, value in changes:
        if path.endswith("/id"):
            parent = path[:-3]
            if not inputs.same_identity(
                parent, _lookup(before, parent), {"id": value}
            ) and not _named_row_fill(
                before, after, parent, parent.rpartition("/")[0] in inputs.collections
            ):
                writes.add(parent)
    count = size = 0
    _retire_writes(inputs, writes)
    inputs.index_maps()
    for sources in inputs.map_bindings:
        count += 3 * len(sources)
        size += sum(len(part.encode()) for binding in sources for part in binding)
    for paths in (
        inputs.paths,
        inputs.rows,
        inputs.ranges,
        inputs.collections,
    ):
        count += len(paths)
        size += sum(len(path.encode()) for path in paths)
    for chains in inputs.owners.values():
        for chain, maps in chains:
            count += len(maps.target) + sum(map(len, maps.owners))
            for owner in chain:
                count += 3
                size += sum(
                    len(part.encode())
                    for part in (owner.template, owner.base, owner.row)
                )
    for fields in inputs.ranges.values():
        for suffix, ends in fields.items():
            count += len(ends)
            size += len(suffix.encode()) * len(ends)
    if count > _HISTORY_LIMIT or size > 4 * 1024 * 1024:
        raise DeclarationError("draft history limit exceeded")


def _requires_replacement(before: dict[str, Any], after: dict[str, Any]) -> bool:
    # Null deletes a field. Empty keys cannot be addressed by a pointer.
    return not _json_equal(before.get("", ...), after.get("", ...)) or any(
        value is None and before.get(key, ...) is not None
        for key, value in after.items()
    )


def _release_stage(before: Any, after: Any, removed: set[str], path: str = "") -> Any:
    # Project just the branches removing parent rows, even when another
    # pending write is a sibling in the same protected array.
    if path not in removed:
        return before
    if (
        isinstance(before, (list, tuple))
        and isinstance(after, (list, tuple))
        and len(before) == len(after)
    ):
        return [
            _release_stage(row, after[i], removed, f"{path}/{i}")
            for i, row in enumerate(before)
        ]
    if (
        not isinstance(before, dict)
        or not isinstance(after, dict)
        or _requires_replacement(before, after)
    ):
        return after
    stage = before.copy()
    selected = False
    # A newly supplied ID can release a registration just like a deletion.
    for key in before.keys() | after.keys():
        child = path + "/" + key.replace("~", "~0").replace("/", "~1")
        if child not in removed:
            continue
        selected = True
        if key not in after:
            del stage[key]
        else:
            stage[key] = _release_stage(before.get(key), after[key], removed, child)
    # A collision can retire the entire row, without a particular ID leaf.
    return stage if selected else after


def _plan_changes(
    before: Any, after: Any, protection: _InputProtection, modern: bool
) -> list[tuple[str, bool, Any]]:
    if not protection.retiring:
        return _data_diff(before, after, protection, modern)
    active = _InputProtection(
        protection.parents,
        protection.inputs,
        protection.collections | protection.retiring,
    )
    # Publish releases before changes interpreted under the new map roles.
    released = _release_stage(before, after, protection.removed)
    try:
        return _data_diff(before, released, active, modern) + _data_diff(
            released, after, protection, modern
        )
    except DeclarationError:
        pass
    try:
        return _data_diff(before, after, active, modern)
    except DeclarationError as error:
        if str(error) != AMBIGUOUS_ROWS:
            raise
    # Find a safe prefix ending at the last release. Verify both
    # halves again under the collection roles in effect for each.
    expanded = protection.removed.copy()
    _data_diff(before, after, replace(active, prerequisites=expanded), modern)
    stage = _release_stage(before, after, expanded)
    prefix = _data_diff(before, stage, active, modern)
    return prefix + _data_diff(stage, after, protection, modern)


def _data_diff(
    before: Any,
    after: Any,
    protection: _InputProtection,
    modern: bool,
    path: str = "",
    *,
    named_row: bool = False,
) -> list[tuple[str, bool, Any]]:
    if _json_equal(before, after):
        return []
    # A record ID change invalidates all its drafts, including map rows.
    protected = protection.parents
    if (
        path in protected
        and not protection.inputs.same_identity(path, before, after)
        and not (named_row and before is None and isinstance(after, dict))
    ):
        raise DeclarationError("edited row identity changed")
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
            patches.extend(_data_diff(left, right, protection, modern, row_path))
        return order_rows(before, after, path, protection, patches)
    fills_named_id = (
        named_row
        and before is None
        and isinstance(after, dict)
        and row_id(after) is not ...
    )
    creating = (before is ... or before is None) and (
        path in protected or fills_named_id
    )
    if creating:
        before = {}
    if isinstance(before, dict) and isinstance(after, dict):
        if (
            modern
            and path
            and _requires_replacement(before, after)
            and path not in protected
        ):
            return [(path, True, deepcopy(after))]
        changes: list[tuple[str, bool, Any]] = []
        keys = sorted(before.keys() | after.keys())
        if creating:
            # Give a named vacancy its ID in the first patch so later fields
            # cannot turn the fill into an ordinary record ID change.
            first = (
                "id"
                if fills_named_id
                else next((key for key in keys if not _is_array_index(key)), None)
            )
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
                        before.get(key, ...),
                        after[key],
                        protection,
                        modern,
                        child_path,
                        named_row=modern and path in protection.collections,
                    )
                )
        return changes
    return [(path or "/", True, deepcopy(after))]


def _has_unsafe_row_id(
    data: dict[str, Any],
    locals_: dict[str, dict[str, Any]],
    components: dict[str, dict[str, Any]],
    scopes: dict[str, IndexScope],
    live_maps: Callable[[], set[str]],
    inherited: set[str] | None = None,
) -> bool:
    def child(path: str, key: str) -> str:
        return path + "/" + key.replace("~", "~0").replace("/", "~1")

    pending: list[tuple[str, Any]] = [("", data)]
    pending.extend(
        (child("/$local", key), value["initial"]) for key, value in locals_.items()
    )
    unsafe: set[str] = set()
    while pending:
        path, value = pending.pop()
        if isinstance(value, (list, tuple)):
            pending.extend((f"{path}/{i}", row) for i, row in enumerate(value))
        elif isinstance(value, dict):
            identity = row_id(value)
            if (
                path not in ("/inputs", "/$local")
                and isinstance(identity, (int, float))
                and abs(identity) > 2**53 - 1
                and (isinstance(identity, int) or identity.is_integer())
            ):
                unsafe.add(path)
            pending.extend((child(path, key), item) for key, item in value.items())
    if unsafe:
        unsafe.difference_update(live_maps())
    if unsafe:
        _bindings(
            components,
            scopes,
            data,
            inherited or set(),
            locals_,
            lambda _id, _base, path, _owners: unsafe.discard(path),
        )
    return bool(unsafe)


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
    inputs: _InputHistory,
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
        # Keep writes to input and row roots in their replayed order.
        # Independent paths may commute even while another field is dirty.
        protected = set()
        for history in (previous.inputs if previous else None, inputs):
            if not history:
                continue
            if history.overflow:
                protected.add("")
            for binding, occurrences in history.owners.items():
                protected.add(binding)
                for occurrence in occurrences:
                    for owner in occurrence.chain:
                        protected.add(owner.row)

        overlaps = _path_overlap(iter(protected))

        def independent(path: str) -> bool:
            return path != "/" and not overlaps(path)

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
                        not independent(patch["path"])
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
        self._version: WireVersion = version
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
        protection = _InputProtection()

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
                previous.data.get("", ...), data.get("", ...)
            ):
                raise DeclarationError("cannot patch the empty root key")
            changed = [
                value
                for key, value in components.items()
                if not _json_equal(previous.components.get(key), value)
            ]
            if changed:
                messages.append(wire.components(changed))
            local_updates = []
            resets: set[str] = set()
            for key in sorted(previous.locals.keys() | declaration.locals.keys()):
                before = previous.locals.get(key)
                after = locals_.get(key)
                path = f"/$local/{key.replace('~', '~0').replace('/', '~1')}"
                if after is not None and (
                    before is None
                    or ("resetKey" in before) != ("resetKey" in after)
                    or not _json_equal(before.get("resetKey"), after.get("resetKey"))
                ):
                    local_updates.append(
                        wire.data(path, True, deepcopy(after["initial"]))
                    )
                elif after is None:
                    local_updates.append(wire.data(path, False, None))
                else:
                    # The client still has the previous initializer.
                    locals_[key] = previous.locals[key]
                    continue
                resets.add(path)
            if self._version == "1.0":
                protection = _protect_inputs(
                    previous, components, scopes, data, resets, locals_
                )
            protected = protection.parents
            changes = _plan_changes(
                previous.data, data, protection, self._version == "1.0"
            )
            for path, has_value, value in changes:
                if path in protected:
                    raise DeclarationError("replacement would reset an input")
                messages.append(wire.data(path, has_value, value))
            if self._version == "1.0":
                checkpoints = (
                    _owner_replay_indices(
                        protection.registered, changes, previous.data, data
                    )
                    if protection.inputs.map_bindings
                    else []
                )
                if checkpoints:
                    replay = _InputHistory(map_bindings=protection.registered)
                    _replay_template_owners(replay, previous.data, changes, checkpoints)
                    protection.inputs.map_bindings.intersection_update(
                        replay.map_bindings
                    )
                _finish_inputs(protection.inputs, changes, previous.data, data)
            messages.extend(local_updates)

        if self._version == "1.0" and _has_unsafe_row_id(
            data,
            locals_,
            components,
            scopes,
            lambda: (
                protection.live_maps
                | {chain[-1][2] for chain in protection.inputs.map_bindings}
            ),
        ):
            raise DeclarationError(
                "use a string for an integer row ID outside the safe range"
            )

        delivered = {
            **(previous.delivered_components if previous else {}),
            **components,
        }
        if self._version == "1.0" and declaration.catalog_id in (
            STANDARD_CATALOG,
            BASIC_V1,
        ):
            _order_template_updates(messages, delivered, previous, protection.inputs)
        self._surfaces[surface_id] = SurfaceSnapshot(
            catalog_id=declaration.catalog_id,
            components=components,
            scopes=scopes,
            inputs=protection.inputs,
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
            if self._version == "1.0":
                try:
                    retained = _InputHistory(
                        rows=surface.inputs.rows,
                        collections=surface.inputs.collections,
                        map_bindings=surface.inputs.map_bindings,
                    )
                    retained.retain_templates(surface.data, data)
                    if _has_unsafe_row_id(
                        data,
                        surface.locals,
                        surface.components,
                        surface.scopes,
                        lambda: {chain[-1][2] for chain in retained.map_bindings},
                        _retained_rows(retained, surface.data, data),
                    ):
                        return
                except DeclarationError:
                    return
            if not _json_equal(surface.data, data):
                # A sync confirms only changed values. Other hidden inputs
                # may still be needed by a later confirmation screen.
                history = surface.inputs
                history.retain_templates(surface.data, data)

                history.rows = _retained_rows(history, surface.data, data)
                same_owners, unambiguous = _owner_matcher(
                    history, surface.data, data, synchronized=True
                )

                def unchanged(path: str, maps: tuple[int, ...] | None = None) -> bool:
                    return (
                        unambiguous(path)
                        and history.same_record(path, surface.data, data, maps)
                        and _json_equal(
                            _lookup(surface.data, path), _lookup(data, path)
                        )
                    )

                # An endpoint stands for the entire prefix of new positions.
                # Project each shared binding only once, at its furthest endpoint.
                selected: dict[
                    tuple[str, _Chain, bool, _Depths], tuple[int, _Chain]
                ] = {}
                for path, chains in history.owners.items():
                    for chain, maps in chains:
                        binding = (
                            path[len(chain[-1].row) :]
                            if chain and chain[-1].relative_field
                            else path
                        )
                        pattern, end = chain, -1
                        if chain and (
                            positions := _sparse_positions(
                                chain[-1].row, surface.data, data
                            )
                        ):
                            parent, _, end, _ = positions
                            pattern = (*chain[:-1], chain[-1]._replace(row=parent))
                        key = binding, pattern, end >= 0, maps
                        if key not in selected or selected[key][0] < end:
                            selected[key] = end, chain

                # Rebuild relative ranges at every surviving parent. Keep the
                # original collection layout immutable until projection finishes.
                history.paths = {
                    p for p in history.paths if p not in history.owners and unchanged(p)
                }
                history.owners.clear()
                history.ranges.clear()

                for (binding, _, _, maps), (_, chain) in selected.items():
                    if history.overflow:
                        break
                    projected: set[_Chain] = set()
                    target = (
                        chain[-1].row + binding
                        if chain and chain[-1].relative_field
                        else binding
                    )
                    same_owners(chain, maps, target, projected)
                    for current in projected:
                        target = (
                            current[-1].row + binding
                            if current and current[-1].relative_field
                            else binding
                        )
                        if unchanged(target, maps.target):
                            history.paths.add(target)
                            history.register(data, target, _Occurrence(current, maps))
                history.index_maps()
                # sync_data is infallible. Never publish a partial projection.
                if history.overflow:
                    surface.inputs = _InputHistory(overflow=True)
            surface.data = deepcopy(data)
