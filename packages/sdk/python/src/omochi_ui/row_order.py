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
    changes: list[_Change],
    ops: list[tuple[int, list[str]]],
    fixed: set[int],
) -> list[list[int]]:
    # In each column, connect every old value to its replacement. A row
    # stays in the same connected component after any subset of writes.
    # Within a nested column, contents can change in stages. Keep its
    # container type, including a missing object created from null.
    nested = {keys[0] for i, keys in ops if i not in fixed and len(keys) > 1}

    def label_value(key: str, value: Any) -> Any:
        if key in nested:
            if value is None or isinstance(value, dict):
                return frozenset()
            if isinstance(value, (list, tuple)):
                return ()
        return _key(value)

    columns: dict[str, dict[Any, list[Any]]] = {}
    ignored: set[str] = set()
    for (index, keys), (_, present, value) in zip(ops, changes, strict=True):
        if index in fixed:
            continue
        if not keys:
            return [[i for i, (row, _) in enumerate(ops) if row not in fixed]]
        key, row = keys[0], rows[index]
        if (
            not isinstance(row, dict)
            or key not in row
            or (len(keys) == 1 and not present)
        ):
            ignored.add(key)
            continue
        if len(keys) > 1:
            continue
        old, new = label_value(key, row[key]), label_value(key, value)
        links = columns.setdefault(key, {})
        links.setdefault(old, []).append(new)
        links.setdefault(new, []).append(old)

    # Use small labels, so a large value never gets copied into every row.
    classes: dict[tuple[str, Any], int] = {}
    for key, links in columns.items():
        for first in links:
            label = len(classes)
            pending = [first]
            while pending:
                current = pending.pop()
                if (key, current) not in classes:
                    classes[key, current] = label
                    pending.extend(links[current])

    groups: dict[Any, list[int]] = {}
    previous = -1
    group: list[int] = []
    for i, (index, _) in enumerate(ops):
        if index in fixed:
            continue
        if previous != index:
            row = rows[index]
            stable = set()
            if isinstance(row, dict):
                for key, item in row.items():
                    if key not in ignored:
                        stable.add(
                            classes.setdefault(
                                (key, label_value(key, item)), len(classes)
                            )
                        )
            group = groups.setdefault(frozenset(stable), [])
            previous = index
        group.append(i)
    return list(groups.values())


def order_rows(
    before: list[Any] | tuple[Any, ...],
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

    def advance(i: int) -> bool:
        index, keys = ops[i]
        updated = _apply(rows[index], keys, 0, changes[i], f"{path}/{index}", protected)
        if updated is ...:
            return False
        group = occupied.get(_identity(updated))
        if (
            group
            and index not in group
            and (index in protected_rows or not protected_rows.isdisjoint(group))
        ):
            return False
        remove(index)
        put(index, updated)
        done.add(i)
        order.append(i)
        return True

    # Disjoint leaves make the state depend only on the completed subset.
    failed: set[int] = set()

    def search(mask: int) -> bool:
        if len(order) == len(active):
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

    result = list(enumerate(changes))
    for active in _collision_groups(rows, changes, ops, fixed):
        order.clear()
        failed.clear()
        if len(active) <= 10:
            search(0)
        else:
            # Bound retry work on long lists. One reverse pass handles a shift.
            pending = active
            for _ in range(32):
                blocked = [i for i in pending if not advance(i)]
                if not blocked or len(blocked) == len(pending):
                    break
                pending = blocked[::-1]
        if len(order) != len(active):
            raise DeclarationError("ambiguous intermediate array rows")
        # Merge available group heads by original index. Stable sorting
        # keeps each dependent write behind its last prerequisite.
        rank = 0
        for slot, op in zip(active, order, strict=True):
            rank = max(rank, op)
            result[slot] = (rank, changes[op])
    return [change for _, change in sorted(result, key=lambda entry: entry[0])]
