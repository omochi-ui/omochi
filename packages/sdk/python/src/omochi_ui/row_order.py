"""Plan anonymous row updates without transient collisions."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from .errors import DeclarationError
from .v1 import _is_array_index

if TYPE_CHECKING:
    from .reconcile import _InputProtection

AMBIGUOUS_ROWS = "ambiguous intermediate array rows"

_Change = tuple[str, bool, Any]


def _key(value: Any) -> Any:
    # JSON object order does not matter. A boolean is not a JSON number.
    if isinstance(value, dict):
        return frozenset((k, _key(v)) for k, v in value.items())
    if isinstance(value, (list, tuple)):
        return tuple(_key(v) for v in value)
    if isinstance(value, bool):
        return (bool, value)
    # Browser models parse every JSON number as a double.
    if isinstance(value, int) and abs(value) > 2**53 - 1:
        try:
            return float(value)
        except OverflowError:
            return value
    return value


def row_id(row: Any, mapped: bool = False) -> Any:
    if mapped:
        return ...
    identity = row.get("id") if isinstance(row, dict) else None
    return (
        identity
        if isinstance(identity, (str, int, float)) and not isinstance(identity, bool)
        else ...
    )


def ambiguous_rows(
    parent: str, before: Any, after: Any, collections: set[str]
) -> set[str]:
    if (
        not isinstance(before, (list, tuple))
        or not isinstance(after, (list, tuple))
        or len(after) < 2
    ):
        return set()
    groups: dict[Any, list[int]] = {}
    for i, row in enumerate(after):
        if isinstance(row, dict):
            groups.setdefault(_key(row), []).append(i)
    result = set()
    for key, indices in groups.items():
        if len(indices) < 2:
            continue
        paths = {f"{parent}/{i}" for i in indices}
        if row_id(after[indices[0]]) is not ... and not paths.intersection(collections):
            continue
        if any(i >= len(before) or _key(before[i]) != key for i in indices):
            result.update(paths)
    return result


def _conflicts(protection: _InputProtection, path: str, other: str, value: Any) -> bool:
    """Equal siblings need a draft at risk and at least one side without a record ID."""
    maps = protection.collections
    return (path in protection.parents or other in protection.parents) and (
        row_id(value, path in maps) is ... or other in maps
    )


def _apply(
    row: Any,
    keys: list[str],
    at: int,
    change: _Change,
    path: str,
    protection: _InputProtection,
) -> Any:
    """Copy the changed branch only. A numeric key must wait for its parent."""
    if at == len(keys):
        return change[2]
    key = keys[at]
    if row is None and _is_array_index(key):
        return ...
    child = path + "/" + key.replace("~", "~0").replace("/", "~1")
    if isinstance(row, (list, tuple)):
        updated = list(row)
        index = int(key)
        value = _apply(row[index], keys, at + 1, change, child, protection)
        if value is ...:
            return ...
        # An outer conflict can require a different order inside the row.
        # Recheck the changed child against its siblings at each array level.
        if isinstance(value, dict):
            identity = _key(value)
            if identity != _key(row[index]) and any(
                i != index
                and _conflicts(protection, child, f"{path}/{i}", value)
                and identity == _key(sibling)
                for i, sibling in enumerate(row)
            ):
                return ...
        updated[index] = value
        return updated
    fields = dict(row or {})
    if at + 1 == len(keys) and not change[1]:
        fields.pop(key, None)
    else:
        next_value = _apply(fields.get(key), keys, at + 1, change, child, protection)
        if next_value is ...:
            return ...
        fields[key] = next_value
    return fields


def _collision_groups(
    rows: list[Any],
    after: list[Any] | tuple[Any, ...],
    ops: list[tuple[int, list[str]]],
    fixed: set[int],
    *,
    include_stationary: bool = False,
) -> list[list[int]]:
    # Split only containers with writes below them. Intern each segment
    # under its parent so escaped keys and nested paths remain distinct.
    children: dict[tuple[int, str], int] = {}
    branches: set[int] = set()

    def child(parent: int, key: str) -> int:
        return children.setdefault((parent, key), len(children) + 1)

    for index, keys in ops:
        if index in fixed:
            continue
        column = 0
        for key in keys:
            branches.add(column)
            column = child(column, key)

    labels: dict[tuple[int, Any], int] = {}
    links: list[list[int]] = [[]]  # Label zero denotes absence, not null.

    def collect(column: int, value: Any, cells: dict[int, int]) -> None:
        if column in branches:
            if isinstance(value, dict):
                for key, item in value.items():
                    collect(child(column, key), item, cells)
                value = {}
            elif isinstance(value, (list, tuple)):
                for i, item in enumerate(value):
                    collect(child(column, str(i)), item, cells)
                value = []
        label = labels.setdefault((column, _key(value)), len(links))
        if label == len(links):
            links.append([])
        cells[column] = label

    # Disjoint writes leave each path at either its old or new value.
    # Connecting those values gives a signature invariant at every step.
    signatures: dict[int, list[int]] = {}
    candidates = range(len(rows)) if include_stationary else (index for index, _ in ops)
    for index in candidates:
        if index in fixed or index in signatures:
            continue
        before_cells: dict[int, int] = {}
        after_cells: dict[int, int] = {}
        collect(0, rows[index], before_cells)
        collect(0, after[index], after_cells)
        signatures[index] = list(before_cells.values())
        for column in before_cells.keys() | after_cells.keys():
            old = before_cells.get(column, 0)
            new = after_cells.get(column, 0)
            if old != new:
                links[old].append(new)
                links[new].append(old)

    classes = [-1] * len(links)
    for first in range(len(links)):
        if classes[first] != -1:
            continue
        pending = [first]
        while pending:
            current = pending.pop()
            if classes[current] == -1:
                classes[current] = first
                pending.extend(links[current])

    keys = {
        row: frozenset(classes[v] for v in values if classes[v])
        for row, values in signatures.items()
    }
    counts: dict[frozenset[int], int] = {}
    for key in keys.values():
        counts[key] = counts.get(key, 0) + 1
    groups: dict[frozenset[int], list[int]] = {}
    for i, (index, _) in enumerate(ops):
        if index not in fixed:
            key = keys[index]
            if not include_stationary or counts[key] > 1:
                groups.setdefault(key, []).append(i)
    return list(groups.values())


def possible_collision_rows(
    before: list[Any],
    after: list[Any],
    ops: list[tuple[int, list[str]]],
    candidates: set[int],
) -> set[int]:
    ops = [op for op in ops if op[0] in candidates]
    fixed = set(range(len(before))) - candidates
    return {
        ops[index][0]
        for group in _collision_groups(
            before, after, ops, fixed, include_stationary=True
        )
        for index in group
    }


def _pending_state(done: bytearray) -> bytes:
    # Suffix length identifies its start. Never retain the completed prefix.
    return bytes(done).lstrip(b"\x01")


def _model_at(value: Any, relative: str) -> Any:
    for encoded in relative.split("/")[1:]:
        key = encoded.replace("~1", "/").replace("~0", "~")
        if (
            isinstance(value, (list, tuple))
            and _is_array_index(key)
            and int(key) < len(value)
        ):
            value = value[int(key)]
        elif isinstance(value, dict):
            value = value.get(key, ...)
        else:
            return ...
    return value


def order_rows(
    before: list[Any] | tuple[Any, ...],
    after: list[Any] | tuple[Any, ...],
    path: str,
    protection: _InputProtection,
    changes: list[_Change],
) -> list[_Change]:
    if not changes or len(before) < 2:
        return changes
    paths = [f"{path}/{i}" for i in range(len(before))]
    mapped = {i for i, key in enumerate(paths) if key in protection.collections}
    # A record can also collide with a map sibling carrying the same id key.
    map_ids = {row_id(items[i]) for i in mapped for items in (before, after)}

    def stable(row: Any) -> bool:
        identity = row_id(row)
        return identity is not ... and identity not in map_ids

    def _identity(row: Any) -> Any:
        return _key(row) if isinstance(row, dict) and not stable(row) else None

    occupied: dict[Any, set[int]] = {}
    rows = list(before)

    def put(index: int, row: Any) -> None:
        rows[index] = row
        key = _identity(row)
        if key is not None:
            occupied.setdefault(key, set()).add(index)

    def remove(index: int) -> None:
        key = _identity(rows[index])
        if key is not None:
            occupied[key].remove(index)
            if not occupied[key]:
                del occupied[key]

    # A stable identified row cannot collide at this level. Preserve its
    # already-validated inner order without charging it to the search budget.
    fixed = {i for i, row in enumerate(rows) if stable(row)}
    initial_ids = set()
    for write, present, value in changes:
        if not (present and write.endswith("/id") and row_id({"id": value}) is not ...):
            continue
        row = write[:-3]
        parent = row.rpartition("/")[0]
        if (
            parent in protection.collections
            and isinstance(_model_at(before, parent[len(path) :]), dict)
            and _model_at(before, row[len(path) :]) is None
        ):
            initial_ids.add(write)
    ops: list[tuple[int, list[str]]] = []
    for pointer, _, _ in changes:
        parts = pointer[len(path) + 1 :].split("/")
        index = int(parts[0])
        keys = [key.replace("~1", "/").replace("~0", "~") for key in parts[1:]]
        if not keys or keys == ["id"]:
            fixed.discard(index)
        ops.append((index, keys))

    required = protection.prerequisites

    def collides(index: int, target: Any, row: Any) -> bool:
        group = occupied.get(target)
        if not group or index in group:
            return False
        return any(_conflicts(protection, paths[index], paths[i], row) for i in group)

    # Reordering cannot solve a collision in the final state. Duplicates
    # among untouched rows are harmless because they receive no new writes.
    # A release prefix need not reach the final model with its old map roles.
    changed = {index for index, _ in ops} if required is None else set()
    for index, row in enumerate(rows):
        if index not in changed:
            put(index, row)
    for index in changed:
        if collides(index, _identity(after[index]), after[index]):
            raise DeclarationError(AMBIGUOUS_ROWS)
        put(index, after[index])
    for index in changed:
        remove(index)
        put(index, before[index])

    def candidate(i: int) -> Any:
        index, keys = ops[i]
        write = changes[i][0]
        base = f"{path}/{index}"
        parent = write.rpartition("/")[0]
        while len(parent) > len(base):
            identity = parent + "/id"
            if (
                identity != write
                and identity in initial_ids
                and _model_at(rows[index], identity[len(base) :]) is ...
            ):
                return ...
            parent = parent.rpartition("/")[0]
        return _apply(rows[index], keys, 0, changes[i], base, protection)

    def replace(index: int, row: Any) -> None:
        remove(index)
        put(index, row)

    # Always try declaration order first. A blocked write can become viable
    # either when its own row changes or when its destination is released.
    # Remember the earliest such write, never enqueue a second copy.
    result = list(enumerate(changes))
    search_budget = 100_000  # extra probes for backtracking, independent of group width
    remaining = search_budget
    for active in _collision_groups(rows, after, ops, fixed):
        # Prefer releases. Other writes may unblock them but can also
        # require the new roles, so stop once every release is possible.
        targets = len(active)
        if required is not None:
            active.sort(key=lambda i: changes[i][0] not in required)
            targets = sum(changes[i][0] in required for i in active)
            if not targets:
                continue
        pending = targets
        # Disjoint writes commute. Memoize the completed set, not its order.
        done = bytearray(len(active))
        failed: set[bytes] = set()
        space = search_budget

        order: list[int] = []
        waiting: dict[Any, int] = {}
        cursor = 0
        retry = searching = False
        while pending:
            if cursor < len(active):
                pos = cursor
                cursor += 1
                if done[pos]:
                    continue
                if searching:
                    remaining -= 1
                    if remaining < 0:
                        raise DeclarationError("row ordering work limit exceeded")
                i = active[pos]
                index = ops[i][0]
                updated = candidate(i)
                target = _identity(updated)
                if updated is ... or collides(index, target, updated):
                    waiting[index] = min(pos, waiting.get(index, pos))
                    if target is not None:
                        waiting[target] = min(pos, waiting.get(target, pos))
                    continue
                done[pos] = 1
                if failed and _pending_state(done) in failed:
                    done[pos] = 0
                    retry = True
                    continue
                old = _identity(rows[index])
                replace(index, updated)
                order.append(pos)
                pending -= pos < targets
                cursor = min(
                    cursor, waiting.pop(index, cursor), waiting.pop(old, cursor)
                )
                if retry:
                    cursor = 0
                    retry = False
                continue

            # No possible next write. Only a change to a blocked row or a
            # holder can break this deadlock. Skip an unrelated suffix. If
            # alternatives were exhausted, resume at the preceding choice.
            # Bound the cache in flags. A full cache only costs more probes.
            memo = _pending_state(done)
            if len(memo) <= space and memo not in failed:
                failed.add(memo)
                space -= len(memo)
            restore = set()
            while order:
                pos = order.pop()
                pending += pos < targets
                done[pos] = 0
                index = ops[active[pos]][0]
                restore.add(index)
                if retry or index in waiting or _identity(rows[index]) in waiting:
                    break
            else:
                raise DeclarationError(AMBIGUOUS_ROWS)
            cursor = pos + 1
            retry = searching = True
            waiting.clear()
            # Recreate only affected rows, without retaining a full copy for
            # every single-column write to a wide row.
            for index in restore:
                replace(index, before[index])
            for prior in order:
                i = active[prior]
                if ops[i][0] in restore:
                    replace(ops[i][0], candidate(i))
        if required is not None:
            for pos in order:
                key = changes[active[pos]][0]
                while key and key not in required:
                    required.add(key)
                    key = key.rpartition("/")[0]
            continue
        # Merge available group heads by original index. Stable sorting
        # keeps each dependent write behind its last prerequisite.
        rank = 0
        for slot, pos in zip(active, order, strict=True):
            op = active[pos]
            rank = max(rank, op)
            result[slot] = (rank, changes[op])
    return [change for _, change in sorted(result, key=lambda entry: entry[0])]
