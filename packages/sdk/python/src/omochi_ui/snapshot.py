from __future__ import annotations

import re
from collections.abc import Callable, Iterator
from graphlib import TopologicalSorter
from typing import Any

from ._xid import IDENTIFIER
from .v1 import (
    _STRING_CALLS,
    _VALIDATION_CALLS,
    BASIC_V1,
    _argument_role,
    _boolean_argument,
    _extension,
    _finite_number,
    _invalid_merge,
    _is_array_index,
    _merge_path,
    _MountTest,
    _non_condition_call,
    _operand_args,
    _Path,
    _valid_calendar_date,
    _valid_clock_time,
    _valid_date_time,
    _valid_pattern,
    _wire_expression,
    valid_metadata,
)


def _clone(value: Any, depth: int = 0, *, finite: bool = False) -> Any:
    if (
        finite
        and isinstance(value, (int, float))
        and not isinstance(value, bool)
        and not _finite_number(value)
    ):
        raise ValueError("non-finite replay number")
    if isinstance(value, (list, tuple, dict)) and depth >= 127:
        raise ValueError("replay depth exceeded")
    if isinstance(value, (list, tuple)):
        return [_clone(v, depth + 1, finite=finite) for v in value]
    if isinstance(value, dict):
        if finite and any(not isinstance(k, str) for k in value):
            raise ValueError("replay object keys must be strings")
        return {k: _clone(v, depth + 1, finite=finite) for k, v in value.items()}
    if finite and value is not None and not isinstance(value, (str, int, float)):
        raise ValueError("unsupported replay value")
    return value


def _basic_expression(value: Any, expected: str) -> bool:
    if not _wire_expression(value):
        return False
    name = value.get("@call")
    if name == "openUrl":
        return False
    if expected == "string" or (expected == "boolean" and name != "omochiMergeObjects"):
        return True
    if name == "@index":
        return expected in ("number", "number_or_string")
    if expected in ("length", "number_or_string") and name in _STRING_CALLS:
        return True
    if name == "omochiNull":
        return False
    if (
        name in _STRING_CALLS
        or name in _VALIDATION_CALLS
        or name in ("and", "or", "not")
    ):
        return False
    if name == "omochiMergeObjects":
        return expected == "boolean" and not _non_condition_call(value)
    return True


def _string(v: Any) -> bool:
    return isinstance(v, str) or _basic_expression(v, "string")


def _number(v: Any, name: str = "", key: str = "value") -> bool:
    expected = (
        "number_or_string"
        if _argument_role(name, key) == "number_or_string"
        else "number"
    )
    return _finite_number(v) or _basic_expression(v, expected)


def _boolean(v: Any) -> bool:
    return isinstance(v, bool) or _basic_expression(v, "boolean")


# Match the Basic Catalog's full URI format (ajv-formats), using ASCII syntax.
_URI_LITERAL = re.compile(
    r"(?:[a-z][a-z0-9+\-.]*:)(?:/?/(?:(?:[a-z0-9\-._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:(?:[0-9a-f]{1,4}:){6}|"
    r"::(?:[0-9a-f]{1,4}:){5}|(?:[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){4}|"
    r"(?:(?:[0-9a-f]{1,4}:){0,1}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){3}|"
    r"(?:(?:[0-9a-f]{1,4}:){0,2}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){2}|"
    r"(?:(?:[0-9a-f]{1,4}:){0,3}[0-9a-f]{1,4})?::[0-9a-f]{1,4}:|"
    r"(?:(?:[0-9a-f]{1,4}:){0,4}[0-9a-f]{1,4})?::)(?:[0-9a-f]{1,4}:[0-9a-f]{1,4}|(?:(?:25[0-5]|2[0-4][0-9]|"
    r"[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?))|"
    r"(?:(?:[0-9a-f]{1,4}:){0,5}[0-9a-f]{1,4})?::[0-9a-f]{1,4}|(?:(?:[0-9a-f]{1,4}:){0,6}[0-9a-f]{1,4})?::)|"
    r"[Vv][0-9a-f]+\.[a-z0-9\-._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|"
    r"2[0-4][0-9]|[01]?[0-9][0-9]?)|(?:[a-z0-9\-._~!$&'()*+,;=]|"
    r"%[0-9a-f]{2})*)(?::[0-9]*)?(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|/(?:(?:[a-z0-9\-._~!$&'()*+,;=:@]|"
    r"%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[a-z0-9\-._~!$&'()*+,;=:@]|"
    r"%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)(?:\?(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|"
    r"%[0-9a-f]{2})*)?(?:#(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?",
    re.ASCII | re.IGNORECASE,
)


def _valid_basic_arguments(name: str, args: dict[str, Any]) -> bool:
    value = args.get("value")
    keys = args.keys()
    match name:
        case "@index":
            return "offset" not in args or _number(args["offset"], name, "offset")
        case "required":
            return keys == {"value"}
        case "regex":
            return (
                keys == {"value", "pattern"}
                and _string(value)
                and _valid_pattern(args["pattern"])
            )
        case "length":
            return (
                {"value"} < keys <= {"value", "min", "max"}
                and (
                    isinstance(value, (str, list, tuple))
                    or _basic_expression(value, "length")
                )
                and all(
                    k not in args
                    or (_finite_number(args[k]) and args[k] >= 0 and args[k] % 1 == 0)
                    for k in ("min", "max")
                )
            )
        case "numeric":
            return (
                {"value"} < keys <= {"value", "min", "max"}
                and _number(value, name)
                and all(
                    k not in args or _finite_number(args[k]) for k in ("min", "max")
                )
            )
        case "email" | "formatString":
            return keys == {"value"} and _string(value)
        case "formatNumber" | "formatCurrency":
            return (
                keys <= {"value", "currency", "decimals", "grouping"}
                and _number(value, name)
                and (
                    _string(args.get("currency"))
                    if name == "formatCurrency"
                    else "currency" not in args
                )
                and (
                    "decimals" not in args
                    or _number(args["decimals"], name, "decimals")
                )
                and ("grouping" not in args or _boolean(args["grouping"]))
            )
        case "formatDate":
            return (
                keys == {"value", "format"}
                and value is not None
                and _string(args["format"])
            )
        case "pluralize":
            return (
                keys <= {"value", "zero", "one", "two", "few", "many", "other"}
                and _number(value, name)
                and _string(args.get("other"))
                and all(
                    k not in args or _string(args[k])
                    for k in ("zero", "one", "two", "few", "many")
                )
            )
        case "openUrl":
            url = args.get("url")
            if isinstance(url, str):
                return keys == {"url"} and bool(_URI_LITERAL.fullmatch(url))
            return (
                keys == {"url"}
                and _basic_expression(url, "string")
                and (
                    not isinstance(url.get("@call"), str)
                    or url["@call"] in _STRING_CALLS
                    or _extension(url["@call"])
                )
            )
        case "omochiMergeObjects":
            return keys == {"objects"} and not _invalid_merge(args)
        case "and" | "or":
            values = args.get("values")
            return (
                keys == {"values"}
                and isinstance(values, (list, tuple))
                and len(values) >= 2
                and all(_boolean(v) for v in values)
            )
        case "not":
            return keys == {"value"} and _boolean(value)
        case _:
            return True


_BASIC_ICONS = frozenset(
    [
        "accountCircle",
        "add",
        "arrowBack",
        "arrowForward",
        "attachFile",
        "calendarToday",
        "call",
        "camera",
        "check",
        "close",
        "delete",
        "download",
        "edit",
        "event",
        "error",
        "fastForward",
        "favorite",
        "favoriteOff",
        "folder",
        "help",
        "home",
        "info",
        "locationOn",
        "lock",
        "lockOpen",
        "mail",
        "menu",
        "moreVert",
        "moreHoriz",
        "notificationsOff",
        "notifications",
        "pause",
        "payment",
        "person",
        "phone",
        "photo",
        "play",
        "print",
        "refresh",
        "rewind",
        "search",
        "send",
        "settings",
        "share",
        "shoppingCart",
        "skipNext",
        "skipPrevious",
        "star",
        "starHalf",
        "starOff",
        "stop",
        "upload",
        "visibility",
        "visibilityOff",
        "volumeDown",
        "volumeMute",
        "volumeOff",
        "volumeUp",
        "warning",
    ]
)


def _child_id(value: Any) -> bool:
    return isinstance(value, str) and IDENTIFIER.fullmatch(value) is not None


def _valid_clock_bound(value: Any) -> bool:
    if not isinstance(value, str):
        return _basic_expression(value, "string")
    return (
        _valid_calendar_date(value)
        or _valid_clock_time(value)
        or _valid_date_time(value, "Tt ")
    )


def _valid_children(value: Any) -> bool:
    if isinstance(value, (list, tuple)):
        return all(_child_id(child) for child in value)
    return (
        isinstance(value, dict)
        and value.keys() == {"componentId", "path"}
        and _child_id(value["componentId"])
        and isinstance(value["path"], str)
    )


def _valid_basic_properties(kind: str, node: dict[str, Any]) -> bool:
    def optional(key: str, *choices: str) -> bool:
        return key not in node or node[key] in choices

    if "weight" in node and not _finite_number(node["weight"]):
        return False
    if any(
        k in node and not _string(node[k])
        for k in ("text", "label", "placeholder", "url", "posterUrl", "description")
    ):
        return False
    value = node.get("value")
    match kind:
        case "Text":
            return optional("variant", "caption", "body")
        case "Image":
            return optional(
                "fit", "contain", "cover", "fill", "none", "scaleDown"
            ) and optional(
                "variant",
                "icon",
                "avatar",
                "smallFeature",
                "mediumFeature",
                "largeFeature",
                "header",
            )
        case "Row" | "Column" | "List":
            return (
                _valid_children(node.get("children"))
                and optional("align", "start", "center", "end", "stretch")
                and (
                    optional("direction", "horizontal", "vertical")
                    if kind == "List"
                    else optional(
                        "justify",
                        "start",
                        "center",
                        "end",
                        "stretch",
                        "spaceAround",
                        "spaceBetween",
                        "spaceEvenly",
                    )
                )
            )
        case "Card":
            return _child_id(node.get("child"))
        case "Button":
            return _child_id(node.get("child")) and optional(
                "variant", "default", "primary", "borderless"
            )
        case "Modal":
            return _child_id(node.get("trigger")) and _child_id(node.get("content"))
        case "Divider":
            return optional("axis", "horizontal", "vertical")
        case "TextField":
            return _string(value) and optional(
                "variant", "longText", "number", "shortText", "obscured"
            )
        case "DateTimeInput":
            return (
                _string(value)
                and all(
                    isinstance(node.get(k, False), bool)
                    for k in ("enableDate", "enableTime")
                )
                and all(
                    k not in node or _valid_clock_bound(node[k]) for k in ("min", "max")
                )
            )
        case "CheckBox":
            return _boolean(value)
        case "Slider":
            steps = node.get("steps", 1)
            return (
                _number(value)
                and _finite_number(node.get("max"))
                and _finite_number(node.get("min", 0))
                and _finite_number(steps)
                and 1 <= steps <= 2**53 - 1
                and steps % 1 == 0
            )
        case "Tabs":
            return (
                isinstance(node.get("tabs"), (list, tuple))
                and bool(node["tabs"])
                and all(
                    isinstance(tab, dict)
                    and len(tab) == 2
                    and _string(tab.get("title"))
                    and _child_id(tab.get("child"))
                    for tab in node["tabs"]
                )
            )
        case "ChoicePicker":
            return (
                (
                    _basic_expression(value, "array")
                    or (
                        isinstance(value, (list, tuple))
                        and all(isinstance(x, str) for x in value)
                    )
                )
                and optional("variant", "multipleSelection", "mutuallyExclusive")
                and optional("displayStyle", "checkbox", "chips")
                and isinstance(node.get("filterable", False), bool)
                and isinstance(node.get("options"), (list, tuple))
                and all(
                    isinstance(option, dict)
                    and len(option) == 2
                    and _string(option.get("label"))
                    and isinstance(option.get("value"), str)
                    for option in node["options"]
                )
            )
        case "Icon":
            icon = node.get("name")
            return (isinstance(icon, str) and icon in _BASIC_ICONS) or (
                isinstance(icon, dict)
                and (
                    (len(icon) == 1 and _string(icon.get("svgPath")))
                    or ("@path" in icon and _wire_expression(icon))
                )
            )
        case _:
            return True


def _basic_expressions(node: dict[str, Any]) -> Iterator[tuple[Any, bool]]:
    action = node.get("action")
    if isinstance(action, dict):
        yield action.get("functionCall"), True
        event = action.get("event")
        if isinstance(event, dict):
            yield event.get("userMessage"), False
            context = event.get("context")
            if isinstance(context, dict):
                yield from ((entry, False) for entry in context.values())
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
        yield node.get(key), False


def _expression_children(value: dict[str, Any]) -> dict[str, Any]:
    # Argument names, like context keys, are literal.
    return (
        value["args"]
        if "@call" in value and isinstance(value.get("args"), dict)
        else value
    )


def _calls(value: Any, catalog: str, *, action: bool = False) -> None:
    if isinstance(value, dict):
        if "@path" in value or "@call" in value:
            if not _wire_expression(value):
                raise ValueError("invalid expression")
            if "@path" in value:
                _check_binding_path(value["@path"])
        elif any(k.startswith("@") and not k.startswith("@@") for k in value):
            raise ValueError("invalid expression")
        if "@call" in value and value.get("catalogId", catalog) != catalog:
            raise ValueError("wrong function catalog")
        if catalog == BASIC_V1 and not action and value.get("@call") == "openUrl":
            raise ValueError("void call outside Action.functionCall")
        if (
            catalog == BASIC_V1
            and "@call" in value
            and not _valid_basic_arguments(value["@call"], value.get("args", {}))
        ):
            raise ValueError("invalid Basic function argument")
        for v in _expression_children(value).values():
            _calls(v, catalog)
    elif isinstance(value, (list, tuple)):
        for v in value:
            _calls(v, catalog)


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


def _pointer_parts(path: str, *, relative: bool = False) -> list[str]:
    if path.startswith("/"):
        path = path[1:]
    elif not relative:
        raise ValueError(f"data model path must start with '/': {path!r}")
    return [part.replace("~1", "/").replace("~0", "~") for part in path.split("/")]


def _bounded_parts(parts: list[str]) -> list[str]:
    if len(parts) > 127 or any(len(part.encode()) > 1024 for part in parts):
        raise ValueError("path limit exceeded")
    return parts


def _is_container(value: Any) -> bool:
    return isinstance(value, (dict, list))


def _set_index(target: list[Any], index: int, value: Any) -> None:
    # A write past the end leaves JSON nulls, matching a sparse array on the wire.
    while len(target) <= index:
        target.append(None)
    target[index] = value


def _update_at_pointer(
    root: Any,
    path: str,
    present: bool,
    value: Any,
    modern: bool = False,
    *,
    owned: bool = False,
    copy_path: bool = False,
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

    parts = _bounded_parts(_pointer_parts(path))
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

    if root is _MISSING:
        result: Any = None
    elif copy_path:
        result = root.copy() if isinstance(root, (dict, list)) else root
    else:
        result = root if owned else _clone(root)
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
        if copy_path:
            child = child.copy()
            if isinstance(current, list):
                current[position] = child
            else:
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


def _valid_action(action: Any) -> bool:
    if not isinstance(action, dict) or len(action) != 1:
        return False
    if "functionCall" in action:
        call = action["functionCall"]
        return _wire_expression(call) and "@call" in call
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
                or _wire_expression(entry)
                or all(not key.startswith("@") or key.startswith("@@") for key in entry)
            )
            for entry in event.get("context", {}).values()
        )
        and (_string(event.get("userMessage", "")))
    )


_BASIC_COMMON = {
    "id",
    "component",
    "@catalogId",
    "@metadata",
    "@accessibility",
    "weight",
}
# Required and optional component properties of the pinned Basic catalog.
_BASIC_FIELDS = {
    "Text": (["text"], ["variant"]),
    "Image": (["url"], ["description", "fit", "variant"]),
    "Icon": (["name"], []),
    "Video": (["url"], ["posterUrl"]),
    "AudioPlayer": (["url"], ["description"]),
    "Row": (["children"], ["align", "justify"]),
    "Column": (["children"], ["align", "justify"]),
    "List": (["children"], ["align", "direction"]),
    "Card": (["child"], []),
    "Tabs": (["tabs"], []),
    "Modal": (["trigger", "content"], []),
    "Divider": ([], ["axis"]),
    "Button": (["child", "action"], ["variant", "@checks"]),
    "TextField": (["label", "value"], ["placeholder", "variant", "@checks"]),
    "CheckBox": (["label", "value"], ["@checks"]),
    "ChoicePicker": (
        ["options", "value"],
        ["label", "variant", "displayStyle", "filterable", "@checks"],
    ),
    "Slider": (["value", "max"], ["label", "min", "steps", "@checks"]),
    "DateTimeInput": (
        ["value"],
        ["label", "enableDate", "enableTime", "min", "max", "@checks"],
    ),
}


def _common(node: dict[str, Any], catalog: str) -> None:
    access = node.get("@accessibility", {})
    checks = node.get("@checks", [])
    if (
        not isinstance(node.get("id"), str)
        or not IDENTIFIER.fullmatch(node["id"])
        or not isinstance(node.get("component"), str)
        or not IDENTIFIER.fullmatch(node["component"])
        or node["component"] == "Surface"
        or node.get("@catalogId", catalog) != catalog
        or not valid_metadata(node.get("@metadata", {}))
        or not isinstance(access, dict)
        or not access.keys() <= {"label", "description", "hidden", "live"}
        or access.get("live", "off") not in ("assertive", "polite", "off")
        or any(
            not (_boolean if k == "hidden" else _string)(access[k])
            if catalog == BASIC_V1
            else not isinstance(access[k], bool if k == "hidden" else str)
            and not _wire_expression(access[k])
            for k in access
            if k != "live"
        )
        or not isinstance(checks, list)
        or any(
            not isinstance(c, dict)
            or not _wire_expression(c.get("condition"))
            or _non_condition_call(
                c["condition"],
                basic=catalog == BASIC_V1,
                at_root=node.get("id") == "root",
            )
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
        if kind not in _BASIC_FIELDS:
            raise ValueError("invalid Basic component")
        required, optional = _BASIC_FIELDS[kind]
        if (
            not node.keys() <= _BASIC_COMMON.union(required, optional)
            or any(node.get(key) is None for key in required)
            or not _valid_basic_properties(kind, node)
            or kind == "Button"
            and not _valid_action(action)
        ):
            raise ValueError("invalid Basic component")
        for value, action_call in _basic_expressions(node):
            _calls(value, catalog, action=action_call)


def _valid_binding_segment(part: str) -> bool:
    return (
        part not in ("__proto__", "constructor", "prototype")
        and len(part.encode()) <= 1024
    )


def _check_binding_path(path: str) -> list[str]:
    if len(path.encode()) > 8192:
        raise ValueError("invalid data binding path")
    parts = [part for part in _pointer_parts(path, relative=True) if part]
    if len(parts) > 127 or not all(map(_valid_binding_segment, parts)):
        raise ValueError("invalid data binding path")
    return parts


def _validate_scoped_calls(
    node: dict[str, Any],
    hinted_checks: list[dict[str, Any]] | None,
    *,
    at_root: bool = False,
    collections: set[_Path] | None = None,
    together: _MountTest | None = None,
) -> None:
    template = node.get("children")
    if isinstance(template, dict):
        _check_binding_path(template["path"])
    value = node.get("value")
    if node["component"] in (
        "TextField",
        "CheckBox",
        "ChoicePicker",
        "Slider",
        "DateTimeInput",
    ) and isinstance(value, dict):
        path = value.get("@path")
        if isinstance(path, str) and _merge_path(path, at_root) == ("/",):
            raise ValueError("input cannot replace the model root")
    # Revisit merges and boolean consumers once the enclosing template paths are known.
    action = node.get("action", {})
    event = action.get("event", {})
    context = event.get("context", {})
    if "functionCall" in action and _invalid_merge(
        {"objects": [{"functionCall": action["functionCall"]}]},
        at_root=at_root,
        collections=collections or (),
        together=together,
    ):
        raise ValueError("invalid action function arguments")

    def operand(value: Any, *, validation: bool = True) -> None:
        if not isinstance(value, dict):
            return
        if value is context:
            # A missing message binding is optional, but a call must succeed.
            values = list(value.values())
            message = event.get("userMessage")
            if isinstance(message, dict) and isinstance(message.get("@call"), str):
                values.append(message)
            args = {"objects": [{"values": values}]}
        elif isinstance(value.get("@call"), str):
            args = _operand_args(value)
        else:
            return
        if _invalid_merge(
            args,
            validation=validation,
            at_root=at_root,
            collections=collections or (),
            together=together,
        ):
            raise ValueError(
                "invalid check condition" if validation else "invalid merge input"
            )

    def visit(value: Any, within_call: bool) -> None:
        if isinstance(value, dict):
            path = value.get("@path") if value is not context else None
            if isinstance(path, str):
                _check_binding_path(path)
            name = value.get("@call") if value is not context else None
            if at_root and name == "@index":
                raise ValueError("@index outside a template")
            if isinstance(name, str) and not within_call:
                if _invalid_merge(
                    {"objects": [{"expression": value}]},
                    at_root=at_root,
                    collections=collections or (),
                    together=together,
                ):
                    raise ValueError("invalid function arguments")
                within_call = True
            if _boolean_argument(name):
                operand(value)
            if name == "omochiMergeObjects":
                operand(value, validation=False)
            for item in value.values():
                visit(item, within_call)
        elif isinstance(value, (list, tuple)):
            for item in value:
                visit(item, within_call)

    operand(context, validation=False)
    for condition in hinted_checks or ():
        operand(condition)
    if node["component"] == "CheckBox":
        operand(node.get("value"))
    operand(node.get("@accessibility", {}).get("hidden"))
    for check in node.get("@checks", ()):
        operand(check["condition"])
    for name, value in node.items():
        if name != "@metadata":
            visit(value, name == "action")


def _ordinary_children(node: dict[str, Any]) -> list[str]:
    result = [node[key] for key in ("child", "trigger", "content") if key in node]
    result.extend(tab["child"] for tab in node.get("tabs", ()))
    children = node.get("children")
    if isinstance(children, list):
        result.extend(children)
    return result


def _read_template_model(value: Any, parts: list[str]) -> Any:
    for segment in parts:
        if isinstance(value, dict):
            value = value.get(segment)
        elif (
            isinstance(value, list) and len(segment) <= 10 and _is_array_index(segment)
        ):
            index = int(segment)
            value = value[index] if index < len(value) else None
        else:
            return None
    return value


def _relative_binding_depth(node: dict[str, Any]) -> int:
    depth = 0

    def visit(value: Any) -> None:
        nonlocal depth
        if isinstance(value, dict):
            path = value.get("@path")
            if isinstance(path, str) and path != "." and not path.startswith("/"):
                depth = max(depth, len(_check_binding_path(path)))
            for item in _expression_children(value).values():
                visit(item)
        elif isinstance(value, (list, tuple)):
            for item in value:
                visit(item)

    visit(node.get("@accessibility"))
    visit(node.get("@checks"))
    for value, _ in _basic_expressions(node):
        visit(value)
    return depth


def _validate_template_paths(nodes: dict[str, dict[str, Any]], data: Any) -> None:
    pending: list[tuple[str, list[str]]] = []
    count = 0

    def add(key: str, base: list[str]) -> None:
        nonlocal count
        count += 1
        if count > 10_000:
            raise ValueError("Basic template expansion limit exceeded")
        pending.append((key, base))

    add("root", [])
    depths: dict[str, int] = {}
    while pending:
        key, base = pending.pop()
        node = nodes.get(key)
        if node is None:
            continue
        if base:
            if key not in depths:
                depths[key] = _relative_binding_depth(node)
            if len(base) + depths[key] > 127:
                raise ValueError("invalid resolved binding path")
        children = node.get("children")
        for child in _ordinary_children(node):
            add(child, base)
        if not isinstance(children, dict):
            continue
        path = children["path"]
        resolved = [] if path == "." else _check_binding_path(path)
        if not path.startswith("/"):
            resolved = base + resolved
        if len(resolved) > 127:
            raise ValueError("invalid resolved template path")
        rows = _read_template_model(data, resolved)
        keys = (
            map(str, range(len(rows)))
            if isinstance(rows, list)
            else rows
            if isinstance(rows, dict)
            else ()
        )
        for segment in keys:
            if not segment:
                continue
            if len(resolved) >= 127 or not _valid_binding_segment(segment):
                raise ValueError("invalid resolved template path")
            add(children["componentId"], [*resolved, segment])


def _validate_template_data_updates(
    nodes: dict[str, dict[str, Any]], data: Any, updates: list[dict[str, Any]]
) -> Any:
    has_template = any(
        isinstance(node.get("children"), dict) for node in nodes.values()
    )
    for update in updates:
        path, value = update["path"], update["value"]
        if isinstance(value, (str, bool, int, float)) and isinstance(
            _read_template_model(data, _pointer_parts(path)), (str, bool, int, float)
        ):
            continue
        data = _update_at_pointer(data, path, value is not None, value, True)
        if has_template:
            _validate_template_paths(nodes, data)
    return data


def _template_updates_commute(data: Any, left: str, right: str) -> bool:
    if "/" in (left, right):
        return False
    left_parts = [part for part in _pointer_parts(left) if part]
    right_parts = [part for part in _pointer_parts(right) if part]
    for at, (a, b) in enumerate(zip(left_parts, right_parts)):
        if a != b:
            return isinstance(_read_template_model(data, left_parts[:at]), dict)
    return False


def _order_template_components(
    nodes: dict[str, dict[str, Any]], data: Any, updates: list[dict[str, Any]]
) -> list[dict[str, Any]]:
    def edges(node: dict[str, Any]) -> tuple[Any, ...]:
        children = node.get("children")
        return (
            *_ordinary_children(node),
            children if isinstance(children, dict) else None,
        )

    def same_traversal(before: dict[str, Any], after: dict[str, Any]) -> bool:
        return edges(before) == edges(after) and _relative_binding_depth(
            before
        ) == _relative_binding_depth(after)

    candidate = nodes.copy()
    try:
        # New definitions only grow the traversal. Validate the staged prefix
        # before a changed definition can remove reached paths.
        pending = False
        for node in updates:
            key = node["id"]
            previous = candidate.get(key)
            changed = previous is not None and not same_traversal(previous, node)
            if changed and pending:
                _validate_template_paths(candidate, data)
            candidate[key] = node
            if changed:
                _validate_template_paths(candidate, data)
                pending = False
            else:
                pending |= previous is None
        if pending:
            _validate_template_paths(candidate, data)
        return updates
    except ValueError as cause:
        candidate = nodes.copy()
        # A legal next definition can still leave no safe continuation.
        # Prefer parents first, but revisit a choice if the remaining
        # independent definitions cannot be applied within the limit.
        remaining: list[dict[str, Any]] = []
        deferred: list[dict[str, Any]] = []
        for node in updates:
            previous = nodes.get(node["id"])
            # A leaf with no decrease in required depth can only tighten
            # validation. Its strictest prefix is the final model.
            defer = (previous is not None and same_traversal(previous, node)) or (
                edges(node) == (None,)
                and (
                    previous is None
                    or (
                        edges(previous) == (None,)
                        and _relative_binding_depth(previous)
                        <= _relative_binding_depth(node)
                    )
                )
            )
            (deferred if defer else remaining).append(node)
        remaining.reverse()
        accepted: list[tuple[dict[str, Any], dict[str, Any] | None, int]] = []

        def restore(node: dict[str, Any], previous: dict[str, Any] | None) -> None:
            if previous is None:
                del candidate[node["id"]]
            else:
                candidate[node["id"]] = previous

        position = 0
        # Remaining order is stable. Bound the size of each memoized subset.
        failed: set[tuple[str, ...]] = set()
        probes = len(remaining) + 10_000
        while remaining:
            subset = (
                tuple(item["id"] for item in remaining)
                if len(remaining) <= 64 and position in (0, len(remaining))
                else None
            )
            if position == len(remaining) or subset in failed:
                if subset is not None:
                    failed.add(subset)
                if not accepted:
                    raise cause from None
                node, previous, position = accepted.pop()
                restore(node, previous)
                remaining.insert(position, node)
                position += 1
                continue
            if not probes:
                raise ValueError("component ordering search limit exceeded") from None
            probes -= 1
            node = remaining[position]
            key = node["id"]
            previous = candidate.get(key)
            candidate[key] = node
            try:
                _validate_template_paths(candidate, data)
            except ValueError:
                restore(node, previous)
                position += 1
                continue
            accepted.append((remaining.pop(position), previous, position))
            position = 0
        candidate.update((node["id"], node) for node in deferred)
        _validate_template_paths(candidate, data)
        return [node for node, _, _ in accepted] + deferred


def _validate_basic_tree(
    nodes: dict[str, dict[str, Any]],
    hinted_checks: dict[str, list[dict[str, Any]]] | None = None,
) -> None:
    # Include template edges and unmounted definitions in cycle detection.
    graph: TopologicalSorter[str] = TopologicalSorter()
    ordinary: dict[str, list[str]] = {}
    for key, node in nodes.items():
        children = node.get("children", ())
        direct = _ordinary_children(node)
        if isinstance(children, dict):
            graph.add(key, children["componentId"])
        ordinary[key] = direct
        graph.add(key, *direct)
    # Parents precede shared children. A template contributes an absolute
    # collection path even when an inner template reads a different list.
    roots = {"root"}
    owners: dict[str, set[tuple[str, ...]]] = {"root": set()}
    parents: dict[str, list[tuple[str, tuple[str, ...] | None]]] = {}

    def together(
        relevant: set[tuple[str, ...]],
        matches: Callable[[set[tuple[str, ...]]], bool],
    ) -> bool:
        pending: list[tuple[str, frozenset[tuple[str, ...]]]] = [(key, frozenset())]
        seen = set()
        evaluated = set()
        while pending:
            child, paths = pending.pop()
            if (child, paths) in seen:
                continue
            seen.add((child, paths))
            if paths and paths not in evaluated:
                if matches(set(paths)):
                    return True
                evaluated.add(paths)
            for parent, path in parents.get(child, ()):
                pending.append((parent, paths | {path} if path in relevant else paths))
        return False

    for key in reversed(list(graph.static_order())):
        if key not in nodes:
            continue
        node = nodes[key]
        hints = hinted_checks.get(key) if hinted_checks else None
        if key not in owners:
            _validate_scoped_calls(node, hints)
            continue
        at_root = key in roots
        collections = owners.pop(key)
        if at_root:
            _validate_scoped_calls(node, hints, at_root=True)
        if not at_root or collections:
            _validate_scoped_calls(
                node, hints, collections=collections, together=together
            )
        for child in ordinary[key]:
            if at_root:
                roots.add(child)
            owners.setdefault(child, set()).update(collections)
            parents.setdefault(child, []).append((key, None))
        children = node.get("children")
        if isinstance(children, dict):
            paths = owners.setdefault(children["componentId"], set())
            paths.update(collections)
            path = children["path"]
            collection = (
                _merge_path(path, True) if at_root or path.startswith("/") else None
            )
            if collection is not None:
                paths.add(collection)
            edges = parents.setdefault(children["componentId"], [])
            # A relative collection is absolute only on an ordinary root mount.
            if collection is not None and not path.startswith("/"):
                edges.append(("root", collection))
                if collections:
                    edges.append((key, None))
            else:
                edges.append((key, collection))


def _components(
    nodes: Any, modern: bool, surface: _SurfaceSnapshot
) -> dict[str, dict[str, Any]]:
    if not isinstance(nodes, list) or (modern and not nodes):
        raise ValueError("invalid components")
    components: dict[str, dict[str, Any]] = {}
    for node in nodes:
        key = node.get("id") if isinstance(node, dict) else None
        if not isinstance(key, str) or (modern and key in components):
            raise ValueError("invalid component")
        if modern:
            _common(node, surface.create["createSurface"]["catalogId"])
        # Account for the service frame, message, body and components array.
        replacement = _clone(node, 4 if modern else 0, finite=modern)
        previous = components.get(key, surface.components.get(key))
        if "component" not in replacement and previous and "component" in previous:
            replacement["component"] = previous["component"]
        components[key] = replacement
    if modern and surface.create["createSurface"]["catalogId"] == BASIC_V1:
        candidate = surface.components | components
        _validate_basic_tree(candidate)
        _validate_template_paths(candidate, surface.data)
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
            surface = _SurfaceSnapshot(
                _clone(message, 1 if modern else 0, finite=modern)
            )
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
                    if create["catalogId"] == BASIC_V1:
                        _validate_template_paths(surface.components, surface.data)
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
            if modern:
                candidate = _clone(candidate, 3, finite=True)
                if surface.create["createSurface"]["catalogId"] == BASIC_V1:
                    _validate_template_paths(surface.components, candidate)
            surface.data = candidate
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
