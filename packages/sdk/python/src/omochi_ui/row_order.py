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


def _apply(row: Any, keys: list[str], at: int, change: _Change) -> Any:
    """Copy the changed branch only. A numeric key must wait for its parent."""
    if at == len(keys):
        return change[2]
    key = keys[at]
    if row is None and _is_array_index(key):
        return ...
    if isinstance(row, (list, tuple)):
        updated = list(row)
        value = _apply(row[int(key)], keys, at + 1, change)
        if value is ...:
            return ...
        updated[int(key)] = value
        return updated
    fields = dict(row or {})
    if at + 1 == len(keys) and not change[1]:
        fields.pop(key, None)
    else:
        next_value = _apply(fields.get(key), keys, at + 1, change)
        if next_value is ...:
            return ...
        fields[key] = next_value
    return fields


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
    last_nested: dict[tuple[str, ...], int] = {}
    ops: list[tuple[int, list[str], int | None]] = []
    for i, (pointer, _, _) in enumerate(changes):
        parts = pointer[len(path) + 1 :].split("/")
        index = int(parts[0])
        keys = [key.replace("~1", "/").replace("~0", "~") for key in parts[1:]]
        # Keep the order already checked for each nested array.
        value = rows[index]
        dependency = None
        for at, key in enumerate(keys):
            if isinstance(value, (list, tuple)):
                prefix = tuple(parts[: at + 1])
                dependency = last_nested.get(prefix)
                last_nested[prefix] = i
                break
            if not isinstance(value, dict):
                break
            value = value.get(key)
        ops.append((index, keys, dependency))

    done: set[int] = set()
    order: list[_Change] = []

    def advance(i: int) -> bool:
        index, keys, dependency = ops[i]
        if dependency is not None and dependency not in done:
            return False
        updated = _apply(rows[index], keys, 0, changes[i])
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
        order.append(changes[i])
        return True

    # Disjoint leaves make the state depend only on the completed subset.
    failed: set[int] = set()

    def search(mask: int) -> bool:
        if len(order) == len(changes):
            return True
        if mask in failed:
            return False
        for i, (index, _, _) in enumerate(ops):
            old = rows[index]
            if i in done or not advance(i):
                continue
            if search(mask | (1 << i)):
                return True
            order.pop()
            done.remove(i)
            remove(index)
            put(index, old)
        failed.add(mask)
        return False

    if len(changes) <= 10:
        search(0)
    else:
        # Bound retry work on long lists. One reverse pass handles a shift.
        pending = list(range(len(changes)))
        for _ in range(32):
            blocked = [i for i in pending if not advance(i)]
            if not blocked or len(blocked) == len(pending):
                break
            pending = blocked[::-1]
    if len(order) != len(changes):
        raise DeclarationError("ambiguous intermediate array rows")
    return order
