from __future__ import annotations

import math
import re
from collections.abc import Container
from copy import deepcopy
from dataclasses import dataclass, field
from graphlib import CycleError, TopologicalSorter
from typing import Any, get_args

from ._xid import IDENTIFIER
from .catalog import _CheckReturn
from .errors import DeclarationError, ProtocolError
from .expression import encode_input

BASIC_V1 = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"


def component_id(key: str) -> str:
    if not key:
        raise DeclarationError("invalid component key")
    return key if key == "root" else "x" + key.encode().hex()


def _is_call(value: dict[str, Any]) -> bool:
    return (
        isinstance(value.get("call"), str)
        and isinstance(value.get("args"), dict)
        and value.keys()
        <= {
            "call",
            "args",
            "returnType",
            "catalogId",
        }
    )


_STRICT_EXPRESSION_SITES = {
    "binding",
    "nullable-binding",
    "binding-value",
    "call",
    "nullable-call",
    "call-value",
    "expression-object",
    "nullable-expression-object",
    "expression-value",
}


def _has_invalid_call(value: Any, catalog: str, *, action: bool = False) -> bool:
    if isinstance(value, list):
        return any(_has_invalid_call(item, catalog) for item in value)
    if not isinstance(value, dict):
        return False
    if _is_call(value):
        if not action and (
            value.get("returnType") == "void"
            or (catalog == BASIC_V1 and value["call"] == "openUrl")
        ):
            return True
        if value["call"] == "omochiMergeObjects":
            items = value["args"].get("objects")
            if not isinstance(items, list) or any(
                _invalid_check_hint(item, "object") for item in items
            ):
                return True
        value = value["args"]
    return any(_has_invalid_call(item, catalog) for item in value.values())


def expression(value: Any, scope: IndexScope | None = None) -> Any:
    if isinstance(value, list):
        return [expression(item, scope) for item in value]
    if not isinstance(value, dict):
        return value
    if value.keys() == {"path"} and isinstance(value["path"], str):
        return {"@path": value["path"]}
    if _is_call(value):
        if scope is not None and value["call"] == "omochiMergeObjects":
            scope.needs_merge = True
        result: dict[str, Any] = {"@call": value["call"]}
        result["args"] = {k: expression(v, scope) for k, v in value["args"].items()}
        if "catalogId" in value:
            result["catalogId"] = value["catalogId"]
        return result
    return {
        ("@" + k if k.startswith("@") else k): expression(v, scope)
        for k, v in value.items()
    }


_DYNAMIC = {
    "Text.text",
    "Image.url",
    "Image.description",
    "Icon.name",
    "Video.url",
    "Video.posterUrl",
    "AudioPlayer.url",
    "AudioPlayer.description",
    "Tabs.tabs.*.title",
    "Button.action.functionCall",
    "Button.action.event.userMessage",
    "Button.action.event.context.*",
    "TextField.label",
    "TextField.value",
    "TextField.placeholder",
    "CheckBox.label",
    "CheckBox.value",
    "ChoicePicker.label",
    "ChoicePicker.value",
    "ChoicePicker.options.*.label",
    "Slider.label",
    "Slider.value",
    "DateTimeInput.label",
    "DateTimeInput.value",
    "DateTimeInput.min",
    "DateTimeInput.max",
}
_CHILDREN = {
    "Row.children.*",
    "Column.children.*",
    "List.children.*",
    "Row.children.componentId",
    "Column.children.componentId",
    "List.children.componentId",
    "Card.child",
    "Tabs.tabs.*.child",
    "Modal.trigger",
    "Modal.content",
    "Button.child",
}
_COMMON = {
    "@accessibility.label",
    "@accessibility.description",
    "@accessibility.hidden",
    "@checks.*.condition",
    "accessibility.label",
    "accessibility.description",
    "accessibility.hidden",
    "checks.*.condition",
}


def _valid_pattern(pattern: Any) -> bool:
    if not isinstance(pattern, str) or len(pattern) > 256:
        return False
    # Ignore escaped literals and character classes when checking quantifiers.
    class_start = -1
    in_class = False
    escapes = r"\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|(.))|\[\^?|\]|&&|---?"
    for match in re.finditer(escapes, pattern, re.DOTALL):
        if match[0].startswith("["):
            if in_class:
                return False
            in_class = True
            class_start = match.end()
        elif match[0] == "]":
            if not in_class:
                return False
            in_class = False
        elif (
            in_class
            and (
                match[0] in ("&&", "---")
                or (match[0] == "--" and match.start() != class_start)
            )
            or re.match(r"\\u[dD][89a-fA-F]", match[0])
            or (
                match[1]
                and match[1] not in r"bBdDfnrsStvwW^$\.*+?()[]{}|/"
                and not (match[1] == "-" and in_class)
            )
        ):
            return False
    # Keep consecutive tildes literal even with set operations in character classes.
    pattern = pattern.replace("~", r"\x7e") if "~~" in pattern else pattern
    try:
        re.compile(pattern)
    except (re.error, OverflowError):
        return False
    atoms = r"\\.|\[(?:\\.|[^\]\\])*\]"
    if any(atom in ("[]", "[^]") for atom in re.findall(atoms, pattern)):
        return False
    syntax = re.sub(atoms, "x", pattern)
    # Propagate unbounded repeats through every enclosing group.
    groups = [False]
    closed = quantified = False
    tokens = r"\(\?[:=!]?|(?:[*+?]|\{([0-9]+)(,[0-9]*)?\})\??|."
    for match in re.finditer(tokens, syntax, re.DOTALL):
        token, minimum, bounds = match[0], match[1], match[2]
        repeat = token[0] in "*+?{"
        if token in ("(?", "}"):
            return False
        if token.startswith("("):
            groups.append(False)
        elif token == ")":
            if len(groups) == 1:
                return False
            closed = groups.pop()
            groups[-1] |= closed
        elif repeat:
            if quantified or token == "{":
                return False
            upper = minimum if bounds is None else bounds[1:]
            maximum = 1 if token[0] == "?" else int(upper) if upper else None
            if int(minimum or 0) > 65535 or (maximum or 0) > 65535:
                return False
            if closed and (maximum is None or maximum > 1):
                return False
            groups[-1] |= maximum is None
        if token != ")":
            closed = False
        quantified = repeat
    return len(groups) == 1 and _safe_repeats(pattern)


# Use ECMAScript whitespace for both standalone and bracketed escapes.
# Python's ASCII mode otherwise drops the non-ASCII part of \s.
_SPACE = r"\x09-\x0d \xa0\u1680\u2000-\u200a\u2028-\u2029\u202f\u205f\u3000\ufeff"
_NON_SPACE = (
    r"\x00-\x08\x0e-\x1f\x21-\x9f\xa1-\u167f\u1681-\u1fff\u200b-\u2027"
    r"\u202a-\u202e\u2030-\u205e\u2060-\u2fff\u3001-\ufefe\uff00-\U0010ffff"
)


def _web_atom(token: str) -> str:
    if token == ".":
        return r"[^\n\r\u2028\u2029]"
    if token in (r"\s", r"\S"):
        return "[" + (_SPACE if token == r"\s" else _NON_SPACE) + "]"
    return re.sub(
        r"\\.",
        lambda m: {r"\s": _SPACE, r"\S": _NON_SPACE}.get(m[0], m[0]),
        token,
    )


def _safe_repeats(pattern: str) -> bool:
    # Same bounded interval samples and group summaries as the other SDKs.
    points = set(range(129))
    points.update(
        (
            0xA0,
            0xA1,
            0x1680,
            0x1681,
            0x2000,
            0x200B,
            0x2028,
            0x202A,
            0x202F,
            0x2030,
            0x205F,
            0x2060,
            0x3000,
            0x3001,
            0xFEFF,
            0xFF00,
        )
    )
    for ch in re.sub(
        r"\\(?:u([\da-f]{4})|x([\da-f]{2}))",
        lambda m: chr(int(m[1] or m[2], 16)),
        pattern,
        flags=re.IGNORECASE,
    ):
        points.update((ord(ch), min(0x10FFFF, ord(ch) + 1)))
    tokens = re.findall(
        r"\\(?:u[\da-fA-F]{4}|x[\da-fA-F]{2}|.)|\[(?:\\.|[^\]\\])*\]|\(\?[:!=]|(?:[+*?]|\{\d+(?:,\d*)?\})\??|.",
        pattern,
        re.DOTALL,
    )
    i = 0
    safe = True

    def group() -> tuple[set[int], set[int], bool, bool, bool]:
        nonlocal i, safe
        first: set[int] = set()
        chars: set[int] = set()
        terms = 0
        nested_alternatives = unbounded = False
        empty = ambiguous = False
        while True:
            nullable = True
            branch: set[int] = set()
            previous: set[int] = set()
            while i < len(tokens) and tokens[i] not in (")", "|"):
                terms += 1
                token = tokens[i]
                i += 1
                if token.startswith("("):
                    starts, consumed, blank, alternatives, repeated = group()
                    i += 1
                    if token in ("(?=", "(?!"):
                        continue
                else:
                    if token in ("^", "$", r"\b", r"\B"):
                        continue
                    atom = re.compile(_web_atom(token), re.ASCII)
                    starts = consumed = {n for n in points if atom.fullmatch(chr(n))}
                    repeated = blank = alternatives = False
                q = ""
                if i < len(tokens) and tokens[i][0] in "+*?{":
                    q = tokens[i]
                    i += 1
                nested_alternatives = not q and alternatives
                unbounded = (
                    (not q and repeated) or q.startswith(("+", "*")) or ",}" in q
                )
                if unbounded and (alternatives or previous & consumed):
                    safe = False
                bounds = re.match(r"\{([0-9]+)(?:,([0-9]*))?\}", q)
                from_zero = empty_range = False
                if bounds is not None:
                    from_zero = int(bounds[1]) == 0
                    empty_range = from_zero and (
                        bounds[2] is None or (bounds[2] != "" and int(bounds[2]) == 0)
                    )
                optional = blank or q.startswith(("*", "?")) or from_zero
                if not optional:
                    previous.clear()
                if unbounded:
                    previous.update(consumed)
                if not empty_range:
                    if nullable:
                        branch.update(starts)
                    chars.update(consumed)
                nullable = nullable and optional
            ambiguous |= bool(first & branch)
            first.update(branch)
            empty |= nullable
            if i >= len(tokens) or tokens[i] != "|":
                break
            terms += 2
            i += 1
        return (
            first,
            chars,
            empty,
            ambiguous or (terms == 1 and nested_alternatives),
            terms == 1 and unbounded,
        )

    try:
        group()
    except re.error:
        return False
    return safe


@dataclass
class IndexScope:
    uses_index: bool = False
    needs_merge: bool = False
    children: list[str] = field(default_factory=list)
    templates: list[str] = field(default_factory=list)


def validate_index_scopes(scopes: dict[str, IndexScope]) -> None:
    graph: TopologicalSorter[str] = TopologicalSorter()
    for key, scope in scopes.items():
        graph.add(key, *scope.children, *scope.templates)
    try:
        graph.prepare()
    except CycleError as exc:
        raise DeclarationError("cyclic child reference") from exc
    # References without definitions have no dependencies of their own.
    for key in graph.get_ready():
        if key not in scopes:
            raise DeclarationError("undefined child reference " + key)
    # Only ordinary child paths from root lack a template index.
    pending = ["root"]
    visited: set[str] = set()
    while pending:
        key = pending.pop()
        if key in visited:
            continue
        visited.add(key)
        if key not in scopes:
            raise DeclarationError("undefined child reference " + key)
        scope = scopes[key]
        if scope.uses_index:
            raise DeclarationError("@index outside a template")
        pending.extend(scope.children)


_CONDITION_CALLS = (
    "and",
    "or",
    "not",
    "required",
    "regex",
    "length",
    "numeric",
    "email",
    "omochiMergeObjects",
)


def _boolean_operand(value: Any) -> bool:
    # Omochi's merge extension must supply a validation result.
    return not isinstance(value, dict) or value.get("@call") != "omochiMergeObjects"


def _validate_calls(value: Any, catalog: str, scope: IndexScope) -> None:
    if isinstance(value, dict):
        if "@call" in value:
            if value.get("catalogId", catalog) != catalog:
                raise DeclarationError("function catalog mismatch")
            if value["@call"] == "@index" and "catalogId" not in value:
                args = value["args"]
                offset = args.get("offset", 0)
                if args.keys() - {"offset"} or not (
                    type(offset) in (int, float)
                    or isinstance(offset, dict)
                    and ("@path" in offset or "@call" in offset)
                ):
                    raise DeclarationError("invalid @index arguments")
                scope.uses_index = True
            elif not IDENTIFIER.fullmatch(value["@call"]):
                raise DeclarationError("invalid function name")
            if any(
                not isinstance(k, str) or not IDENTIFIER.fullmatch(k)
                for k in value.get("args", {})
            ):
                raise DeclarationError("invalid argument name")
        if catalog == BASIC_V1 and value.get("@call") == "regex":
            args = value.get("args")
            if not isinstance(args, dict) or not _valid_pattern(args.get("pattern")):
                raise DeclarationError("invalid regex check")
        if catalog == BASIC_V1 and value.get("@call") in ("not", "and", "or"):
            args = value["args"]
            operands = (
                [args.get("value")] if value["@call"] == "not" else args.get("values")
            )
            if not isinstance(operands, list) or not all(
                _boolean_operand(item) for item in operands
            ):
                raise DeclarationError("invalid boolean operand")
        for item in value.values():
            _validate_calls(item, catalog, scope)
    if isinstance(value, list):
        for item in value:
            _validate_calls(item, catalog, scope)


# Check extension hints before expression() strips returnType. Only a
# shallow merge contributes keys to this particular validation result.
def _invalid_check_hint(value: Any, role: str = "condition") -> bool:
    if not isinstance(value, dict):
        return role in ("object", "source")
    if not _is_call(value):
        return role == "source" and _invalid_check_hint(value.get("valid"), "valid")
    if value["call"] == "omochiMergeObjects":
        if role == "object":
            return False
        items = value["args"].get("objects")
        return role == "valid" or (
            isinstance(items, list)
            and any(_invalid_check_hint(item, "source") for item in items)
        )
    hint = "number" if value["call"] == "@index" else value.get("returnType")
    if role == "object":
        return hint in ("string", "number", "array", "boolean")
    if value["call"] in _CONDITION_CALLS:
        return False
    return (
        hint in ("string", "number", "array")
        or (role == "source" and hint == "boolean")
        or (role == "valid" and hint in ("object", "validationResult"))
    )


# Only direct operands supply keys. A binding or extension is resolved at runtime.
def _may_supply_valid(value: Any) -> bool:
    if not isinstance(value, dict):
        return False
    if _is_call(value):
        if value["call"] != "omochiMergeObjects":
            return True
        items = value["args"].get("objects")
        return isinstance(items, list) and any(map(_may_supply_valid, items))
    return "valid" in value or (
        value.keys() == {"path"} and isinstance(value["path"], str)
    )


def _validate_check_call(value: Any, catalog: str) -> None:
    # Basic formatters and @index may supply arguments, but the condition
    # itself must return a boolean or validation result regardless of IR hints.
    if not isinstance(value, dict):
        return
    call = value.get("call")
    if (
        call == "@index"
        or (call == "omochiMergeObjects" and not _may_supply_valid(value))
        or (
            _is_call(value)
            and "returnType" in value
            and value["returnType"] not in get_args(_CheckReturn)
            and not (call == "omochiMergeObjects" and value["returnType"] == "object")
        )
        or (
            catalog == BASIC_V1
            and (
                call
                in (
                    "formatString",
                    "formatNumber",
                    "formatCurrency",
                    "formatDate",
                    "pluralize",
                )
                or _invalid_check_hint(value)
            )
        )
    ):
        raise DeclarationError("invalid check condition return type")


def properties(
    props: dict[str, Any],
    component: str,
    catalog: str,
    scope: IndexScope,
    sites: tuple[tuple[str, str, str], ...],
    *,
    capabilities_only: bool = False,
) -> dict[str, Any]:
    custom = {
        field: kind
        for name, field, kind in sites
        if name == component and catalog != BASIC_V1
    }

    def child(value: Any, *, template: bool = False) -> Any:
        if capabilities_only or not isinstance(value, str):
            return value
        key = component_id(value)
        (scope.templates if template else scope.children).append(key)
        return key

    def segment(key: str) -> str:
        return key.replace("~", "~0").replace(".", "~1").replace("*", "~2")

    def field_path(path: str, key: str) -> str:
        if catalog == BASIC_V1 and path == "action.event.context":
            return path + ".*"
        exact = path + "." + segment(key)
        extra = path + ".~3"
        return extra if extra in custom and exact not in custom else exact

    binding_sites = {
        path
        for path, kind in custom.items()
        if kind in _STRICT_EXPRESSION_SITES or kind == "check-condition"
    }

    def check_bindings(path: str, value: Any) -> None:
        kind = custom.get(path, "")
        binding = (
            isinstance(value, dict)
            and value.keys() == {"path"}
            and isinstance(value["path"], str)
        )
        call = isinstance(value, dict) and _is_call(value)
        if call and custom.get(path + ".~5") == "check-condition":
            _validate_check_call(value, catalog)
        if kind in _STRICT_EXPRESSION_SITES:
            if not isinstance(value, dict):
                if not kind.endswith("-value") and not (
                    value is None and kind.startswith("nullable-")
                ):
                    raise DeclarationError("invalid expression value")
            else:
                if "call" in kind if binding else "binding" in kind or not call:
                    raise DeclarationError("invalid binding or function call")
        if binding and (kind == "expression" or kind in _STRICT_EXPRESSION_SITES):
            return
        if any(site.startswith(path + ".") for site in binding_sites):
            if isinstance(value, list):
                for item in value:
                    check_bindings(path + ".*", item)
            elif isinstance(value, dict):
                record_path = path + ".~4"
                if not call and any(
                    site.startswith(record_path + ".") for site in binding_sites
                ):
                    path = record_path
                name = path + ".~6." + segment(value["call"]) if call else None
                selected = (
                    name
                    if name
                    and any(site.startswith(name + ".") for site in binding_sites)
                    else None
                )
                for key, item in value.items():
                    check_bindings(field_path(path, key), item)
                    if selected:
                        check_bindings(field_path(selected, key), item)

    def encode(path: str, value: Any) -> Any:
        kind = custom.get(path)
        if kind == "fields" and isinstance(value, dict):
            value = encode_input(value)
            if not capabilities_only and any(
                _has_invalid_call(item, catalog) for item in value.values()
            ):
                raise DeclarationError("invalid call in action context")
            if not capabilities_only:
                check_bindings(path, value)
            result = {k: expression(v, scope) for k, v in value.items()}
            if capabilities_only:
                return result
            for field_value in result.values():
                _validate_calls(field_value, catalog, scope)
            return result
        site = component + "." + path
        if (
            kind == "expression"
            or kind in _STRICT_EXPRESSION_SITES
            or (path in _COMMON and path.partition(".")[0] not in custom)
            or (catalog == BASIC_V1 and site in _DYNAMIC)
        ):
            if capabilities_only:
                return expression(value, scope)
            # Direct declarations can bypass UI.build().
            value = encode_input(value)
            if path == "@checks.*.condition" or (
                path == "checks.*.condition" and "checks" not in custom
            ):
                _validate_check_call(value, catalog)
            # Generated Action sites pair functionCall with an event context.
            action = (
                site == "Button.action.functionCall"
                if catalog == BASIC_V1
                else path.endswith(".functionCall")
                and custom.get(path.removesuffix(".functionCall") + ".event.context")
                == "fields"
            )
            if catalog == BASIC_V1 and isinstance(value, dict) and _is_call(value):
                hint = value.get("returnType")
                if (
                    site == "Slider.value"
                    and hint in ("boolean", "object", "validationResult", "array")
                ) or (
                    site == "ChoicePicker.value"
                    and hint
                    in ("boolean", "object", "validationResult", "number", "string")
                ):
                    raise DeclarationError("invalid function return type")
            if _has_invalid_call(value, catalog, action=action):
                raise DeclarationError("invalid expression call")
            check_bindings(path, value)
            encoded = expression(value, scope)
            if (
                catalog == BASIC_V1
                and (site == "CheckBox.value" or path.endswith(".hidden"))
                and not _boolean_operand(encoded)
            ):
                raise DeclarationError("invalid boolean property")
            _validate_calls(encoded, catalog, scope)
            return encoded
        if kind == "children" and isinstance(value, list):
            return [child(v) for v in value]
        if (
            kind == "child" or catalog == BASIC_V1 and site in _CHILDREN
        ) and isinstance(value, str):
            return child(
                value, template=catalog == BASIC_V1 and path == "children.componentId"
            )
        if isinstance(value, list):
            return [encode(path + ".*", v) for v in value]
        if isinstance(value, dict):
            return {
                k: child(v, template=True)
                if kind == "children" and k == "componentId"
                else encode(field_path(path, k), v)
                for k, v in value.items()
            }
        return value

    # Builders also support legacy components. Only inspect expression sites here.
    if capabilities_only:
        for name, value in props.items():
            encode(segment(name), value)
        return props

    result = {}
    for name, value in props.items():
        if name == "@catalogId" and value != catalog:
            raise DeclarationError("component catalog mismatch")
        if name in {"@accessibility", "@checks", "@metadata", "@catalogId"} and (
            name[1:] in custom or name[1:] not in props
        ):
            result[name] = encode(name, value)
            continue
        if name in {"id", "component"} or name.startswith("@"):
            raise DeclarationError("reserved component property " + name)
        if name in custom:
            result[name] = encode(segment(name), value)
            continue
        if name == "catalogId" and value != catalog:
            raise DeclarationError("component catalog mismatch")
        result[
            (
                "@" + name
                if name in {"metadata", "accessibility", "checks", "catalogId"}
                else name
            )
        ] = encode(segment(name), value)
    return result


def valid_metadata(value: Any) -> bool:
    return (
        isinstance(value, dict)
        and value.keys() <= {"extensions"}
        and isinstance(value.get("extensions", {}), dict)
        and all(key.isidentifier() for key in value.get("extensions", {}))
    )


def validate_client(
    message: dict[str, Any], views: Container[str], catalog: str
) -> None:
    invalid = "invalid A2UI 1.0 client message"
    payload = message.get("action", message.get("error"))
    if (
        len(message) != 2
        or not isinstance(payload, dict)
        or not isinstance(payload.get("surfaceId"), str)
    ):
        raise ProtocolError(invalid)
    if "error" in message:
        if (
            not isinstance(payload.get("code"), str)
            or not isinstance(payload.get("message"), str)
            or "functionCallId" in payload
        ):
            raise ProtocolError(invalid)
        if payload["code"] in {
            "VALIDATION_FAILED",
            "UNALLOWED_PARENT",
            "UNALLOWED_CHILD",
        } and (not isinstance(payload.get("path"), str) or len(payload) != 4):
            raise ProtocolError(invalid)
        return
    if (
        payload["surfaceId"] not in views
        or not isinstance(payload.get("context"), dict)
        or not all(
            isinstance(payload.get(key), str)
            for key in ("name", "timestamp", "sourceComponentId")
        )
        or payload.keys()
        - {
            "name",
            "timestamp",
            "sourceComponentId",
            "surfaceId",
            "context",
            "userMessage",
            "catalogId",
            "metadata",
        }
        or not valid_metadata(payload.get("metadata", {}))
        or payload.get("catalogId", catalog) != catalog
        or not isinstance(payload.get("userMessage", ""), str)
    ):
        raise ProtocolError(invalid)


def dynamic(v: Any) -> bool:
    return isinstance(v, dict) and any(
        isinstance(v.get(k), str) for k in ("@path", "@call")
    )


def validate_input_literal(component: str, value: Any) -> None:
    if (
        (component in ("TextField", "DateTimeInput") and not isinstance(value, str))
        or (component == "CheckBox" and not isinstance(value, bool))
        or (
            component == "Slider"
            and (
                not isinstance(value, (int, float))
                or isinstance(value, bool)
                or (isinstance(value, float) and not math.isfinite(value))
            )
        )
        or (
            component == "ChoicePicker"
            and not (
                isinstance(value, list) and all(isinstance(item, str) for item in value)
            )
        )
    ):
        raise DeclarationError(f"invalid {component} value")


def basic(component: str, props: dict[str, Any]) -> None:
    def extension(key: str, value: Any) -> None:
        metadata = props.setdefault("@metadata", {})
        if not isinstance(metadata, dict):
            raise DeclarationError("invalid metadata")
        extensions = metadata.setdefault("extensions", {})
        if not isinstance(extensions, dict):
            raise DeclarationError("invalid metadata extensions")
        if key in extensions:
            raise DeclarationError(f"duplicate extension {key}")
        extensions[key] = value

    if component == "Text" and props.get("variant") in ("h1", "h2", "h3", "h4", "h5"):
        extension("omochiHeading", props.pop("variant"))
    if component == "List" and "listStyle" in props:
        extension("omochiListStyle", props.pop("listStyle"))
    if component == "Slider":
        for name in ("value", "min", "max", "steps"):
            number = props.get(name)
            if isinstance(number, int) and not isinstance(number, bool):
                props[name] = int(number)
            elif isinstance(number, float):
                if not math.isfinite(number):
                    raise DeclarationError(f"invalid Slider {name}")
                props[name] = float(number)
    if "value" in props and not dynamic(props["value"]):
        validate_input_literal(component, props["value"])
    if component == "TextField":
        if props.get("value") is None:
            raise DeclarationError("TextField requires value")
        if "validationRegexp" in props:
            checks = props.setdefault("@checks", [])
            if (
                not isinstance(props["value"], dict)
                or not isinstance(props["value"].get("@path"), str)
                or not isinstance(checks, list)
                or not _valid_pattern(props["validationRegexp"])
            ):
                raise DeclarationError("invalid TextField check")
            checks.append(
                {
                    "condition": {
                        "@call": "regex",
                        "args": {
                            "value": deepcopy(props["value"]),
                            "pattern": props.pop("validationRegexp"),
                        },
                    }
                }
            )
    if "isValid" in props or "validationErrors" in props:
        errors = props.pop("validationErrors", [])
        checks = props.setdefault("@checks", [])
        valid = props.pop("isValid", not errors)
        if (
            not isinstance(valid, bool)
            or not isinstance(errors, list)
            or not all(isinstance(error, str) for error in errors)
            or (valid and errors)
            or not isinstance(checks, list)
        ):
            raise DeclarationError(
                "invalid isValid/validationErrors, use checks instead"
            )
        condition = {"@call": "not", "args": {"value": not valid}}
        if errors:
            checks.extend(
                {"condition": condition, "message": error} for error in errors
            )
        else:
            checks.append({"condition": condition})

    if "@checks" in props and component not in {
        "Button",
        "TextField",
        "CheckBox",
        "ChoicePicker",
        "Slider",
        "DateTimeInput",
    }:
        raise DeclarationError("component does not support checks")
    access = props.get("@accessibility", {})
    if not isinstance(access, dict) or any(
        k not in ("label", "description", "hidden", "live")
        or (
            v not in ("off", "polite", "assertive")
            if k == "live"
            else not dynamic(v) and not isinstance(v, bool if k == "hidden" else str)
        )
        for k, v in access.items()
    ):
        raise DeclarationError("invalid accessibility")
    for key in ("enableDate", "enableTime", "filterable"):
        if key in props and not isinstance(props[key], bool):
            raise DeclarationError("invalid boolean")


def validate_checks(props: dict[str, Any]) -> None:
    checks = props.get("@checks", [])
    if not isinstance(checks, list) or any(
        not isinstance(c, dict)
        or not dynamic(c.get("condition"))
        or not isinstance(c.get("message", ""), str)
        or c.keys() - {"condition", "message"}
        for c in checks
    ):
        raise DeclarationError("invalid check")
