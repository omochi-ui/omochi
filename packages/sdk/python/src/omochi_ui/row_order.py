"""Plan anonymous row updates without transient collisions."""

from typing import Any

from .errors import DeclarationError
from .snapshot import _is_array_index

_Change = tuple[str, bool, Any]


def _key(value: Any) -> Any:
    # JSON object order does not matter. A boolean is not a JSON number.
    if isinstance(value, dict):
        return frozenset((k, _key(v)) for k, v in value.items())
    if isinstance(value, (list, tuple)):
        return tuple(_key(v) for v in value)
    if isinstance(value, bool):
        return (bool, value)
    return value


def row_id(row: Any) -> Any:
    identity = row.get("id") if isinstance(row, dict) else None
    return (
        identity
        if isinstance(identity, (str, int, float)) and not isinstance(identity, bool)
        else ...
    )


def _identity(row: Any) -> Any:
    return _key(row) if isinstance(row, dict) and row_id(row) is ... else None


def _apply(
    row: Any, keys: list[str], at: int, change: _Change, path: str, protected: set[str]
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
        value = _apply(row[index], keys, at + 1, change, child, protected)
        if value is ...:
            return ...
        # An outer conflict can require a different order inside the row.
        # Recheck the changed child against its siblings at each array level.
        identity = _identity(value)
        if (
            identity is not None
            and identity != _identity(row[index])
            and any(
                i != index
                and (child in protected or f"{path}/{i}" in protected)
                and identity == _identity(sibling)
                for i, sibling in enumerate(row)
            )
        ):
            return ...
        updated[index] = value
        return updated
    fields = dict(row or {})
    if at + 1 == len(keys) and not change[1]:
        fields.pop(key, None)
    else:
        next_value = _apply(fields.get(key), keys, at + 1, change, child, protected)
        if next_value is ...:
            return ...
        fields[key] = next_value
    return fields


def _collision_groups(
    rows: list[Any],
    after: list[Any] | tuple[Any, ...],
    ops: list[tuple[int, list[str]]],
    fixed: set[int],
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
    for index, _ in ops:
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

    groups: dict[frozenset[int], list[int]] = {}
    # Omit the component containing absence for both present and missing keys.
    by_row = {
        row: groups.setdefault(frozenset(classes[v] for v in values if classes[v]), [])
        for row, values in signatures.items()
    }
    for i, (index, _) in enumerate(ops):
        if index not in fixed:
            by_row[index].append(i)
    return list(groups.values())


def order_rows(
    before: list[Any] | tuple[Any, ...],
    after: list[Any] | tuple[Any, ...],
    path: str,
    protected: set[str],
    changes: list[_Change],
) -> list[_Change]:
    if not changes or len(before) < 2:
        return changes
    protected_rows = {i for i in range(len(before)) if f"{path}/{i}" in protected}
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

    for index, row in enumerate(rows):
        put(index, row)
    # A stable identified row cannot collide at this level. Preserve its
    # already-validated inner order without charging it to the search budget.
    fixed = {i for i, row in enumerate(rows) if row_id(row) is not ...}
    ops: list[tuple[int, list[str]]] = []
    for pointer, _, _ in changes:
        parts = pointer[len(path) + 1 :].split("/")
        index = int(parts[0])
        keys = [key.replace("~1", "/").replace("~0", "~") for key in parts[1:]]
        if not keys or keys == ["id"]:
            fixed.discard(index)
        ops.append((index, keys))
    active: list[int] = []
    done: set[int] = set()
    order: list[int] = []

    def advance(i: int, waiting: dict[Any, list[int]] | None = None) -> bool:
        index, keys = ops[i]
        updated = _apply(rows[index], keys, 0, changes[i], f"{path}/{index}", protected)
        if updated is ...:
            if waiting is not None:
                waiting.setdefault(index, []).append(i)
            return False
        target = _identity(updated)
        group = occupied.get(target)
        if (
            group
            and index not in group
            and (index in protected_rows or not protected_rows.isdisjoint(group))
        ):
            if waiting is not None:
                waiting.setdefault(target, []).append(i)
            return False
        remove(index)
        put(index, updated)
        done.add(i)
        order.append(i)
        return True

    # Disjoint leaves make the state depend only on the completed subset.
    failed: set[int] = set()

    def search(mask: int) -> bool:
        if mask.bit_count() == len(active):
            return True
        if mask in failed:
            return False
        for bit, i in enumerate(active):
            index = ops[i][0]
            old = rows[index]
            if i in done or not advance(i):
                continue
            if search(mask | (1 << bit)):
                return True
            order.pop()
            done.remove(i)
            remove(index)
            put(index, old)
        failed.add(mask)
        return False

    def schedule(group: list[int]) -> dict[Any, list[int]]:
        # A write can unblock operations on its own row, or those waiting
        # for the identity it released. Bound total work, not chain length.
        pending = [i for i in group if i not in done]
        waiting: dict[Any, list[int]] = {}
        for at, i in enumerate(pending):
            if at >= 32 * len(group):
                break
            index = ops[i][0]
            old = _identity(rows[index])
            if advance(i, waiting):
                pending.extend(waiting.pop(index, ()))
                if old is not None:
                    pending.extend(waiting.pop(old, ()))
        return waiting

    result = list(enumerate(changes))
    for group in _collision_groups(rows, after, ops, fixed):
        active = group
        order.clear()
        failed.clear()
        if len(active) <= 10:
            search(0)
        else:
            waiting = schedule(group)
            if len(order) != len(group):
                # Retry only the blocked rows and the rows occupying their
                # targets. Replay the rest after the bounded search.
                conflict = {ops[i][0] for i in group if i not in done}
                active = [
                    i
                    for i in group
                    if ops[i][0] in conflict or _identity(rows[ops[i][0]]) in waiting
                ]
                if len(active) <= 10:
                    for index in {ops[i][0] for i in order}:
                        remove(index)
                        put(index, before[index])
                    done.difference_update(order)
                    order.clear()
                    if not search(0):
                        # A non-conflicting row can release an identity needed
                        # by the search. Try those writes first as well.
                        schedule([i for i in group if i not in active])
                        failed.clear()
                        search(0)
                    if all(i in done for i in active):
                        schedule(group)
                active = group
        if len(order) != len(active):
            raise DeclarationError("ambiguous intermediate array rows")
        # Merge available group heads by original index. Stable sorting
        # keeps each dependent write behind its last prerequisite.
        rank = 0
        for slot, op in zip(active, order, strict=True):
            rank = max(rank, op)
            result[slot] = (rank, changes[op])
    return [change for _, change in sorted(result, key=lambda entry: entry[0])]
