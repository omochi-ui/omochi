from __future__ import annotations

import math
import re
from collections import Counter
from collections.abc import Callable, Collection, Container, Iterator
from copy import deepcopy
from dataclasses import dataclass, field
from datetime import date
from graphlib import CycleError, TopologicalSorter
from typing import Any, Literal, get_args

from ._xid import IDENTIFIER
from .catalog import _CheckReturn
from .errors import DeclarationError, ProtocolError
from .expression import encode_input

BASIC_V1 = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"


def component_id(key: str) -> str:
    if not key:
        raise DeclarationError("invalid component key")
    return key if key == "root" else "x" + key.encode().hex()


# ECMAScript whitespace, matching the renderer's expression parser.
_TEMPLATE_SPACE = "\t\n\v\f\r \xa0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000\ufeff"


def _format_paths(value: Any) -> list[str]:
    # Computed templates and unsupported call syntax can read any draft.
    if not isinstance(value, str):
        return ["/"]
    paths = []
    for part in value.replace(r"\${", "").split("${")[1:]:
        token, end, _ = part.partition("}")
        if not end:
            return ["/"]
        path = token.strip(_TEMPLATE_SPACE)
        if path.endswith(")"):
            name, _, args = path[:-1].partition("(")
            name = name.rstrip(_TEMPLATE_SPACE)
            if name == "formatString" or _extension(name):
                return ["/"]
            arguments = args.split(",")
            for arg in arguments:
                key, _, binding = arg.partition(":")
                if not IDENTIFIER.fullmatch(key.strip(_TEMPLATE_SPACE)):
                    return ["/"]
                paths.append(binding.strip(_TEMPLATE_SPACE))
            continue
        paths.append(path)
    for path in paths:
        # Prefix a valid start so the pinned identifier table checks every
        # non-separator as XID_Continue, including combining marks.
        if not path or not IDENTIFIER.fullmatch("_" + re.sub(r"[./-]", "", path)):
            return ["/"]
    return paths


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


def expression(
    value: Any, scope: IndexScope | None = None, on_press: bool = False
) -> Any:
    if isinstance(value, list):
        return [expression(item, scope, on_press) for item in value]
    if not isinstance(value, dict):
        return value
    if value.keys() == {"path"} and isinstance(value["path"], str):
        if on_press and scope is not None:
            scope.submitted.append(value["path"])
        return {"@path": value["path"]}
    if _is_call(value):
        if scope is not None and value["call"] == "omochiMergeObjects":
            scope.needs_merge = True
        result: dict[str, Any] = {"@call": value["call"]}
        if on_press and scope is not None and value["call"] == "formatString":
            scope.submitted.extend(_format_paths(value["args"].get("value")))
        result["args"] = {
            k: expression(v, scope, on_press) for k, v in value["args"].items()
        }
        if "catalogId" in value:
            result["catalogId"] = value["catalogId"]
        if (
            scope is not None
            and scope.project_hints is not None
            and value["call"] == "omochiMergeObjects"
            and isinstance(value["args"].get("objects"), list)
        ):
            # Include guaranteed keys at their own merge, retaining all argument reads.
            for source in value["args"]["objects"]:
                if (
                    isinstance(source, dict)
                    and _is_call(source)
                    and scope.project_hints(source["call"])
                    and source.get("returnType") == "validationResult"
                ):
                    result["args"]["objects"].append({"valid": True})
        return result
    return {
        ("@" + k if k.startswith("@") else k): expression(v, scope, on_press)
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
    binding: str | None = None
    submitted: list[str] = field(default_factory=list)
    rejects_root_check: bool = False
    hinted_checks: list[dict[str, Any]] = field(default_factory=list)
    project_hints: Callable[[str], bool] | None = None
    providers: int = 0
    needs_merge: bool = False
    children: list[str] = field(default_factory=list)
    templates: list[tuple[str, str]] = field(default_factory=list)


def validate_index_scopes(scopes: dict[str, IndexScope]) -> None:
    graph: TopologicalSorter[str] = TopologicalSorter()
    for key, scope in scopes.items():
        graph.add(key, *scope.children, *(child for child, _ in scope.templates))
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
        if scope.rejects_root_check:
            raise DeclarationError("invalid root check condition")
        pending.extend(scope.children)


def _finite_number(v: Any) -> bool:
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return False
    try:
        return math.isfinite(v)
    except OverflowError:
        # A Python int can exceed the finite range of a wire number.
        return False


def _wire_expression(value: Any) -> bool:
    if not isinstance(value, dict):
        return False
    if "@path" in value:
        return isinstance(value["@path"], str) and len(value) == 1
    name = value.get("@call")
    if name == "@index":
        args = value.get("args", {})
        if not isinstance(args, dict) or args.keys() - {"offset"}:
            return False
        if "offset" in args:
            offset = args["offset"]
            if not (
                _finite_number(offset)
                or (
                    _wire_expression(offset)
                    and offset.get("@call") != "omochiMergeObjects"
                )
            ):
                return False
    return (
        isinstance(name, str)
        and (
            IDENTIFIER.fullmatch(name) is not None
            or (name == "@index" and "catalogId" not in value)
        )
        and isinstance(value.get("args", {}), dict)
        and all(
            isinstance(k, str) and IDENTIFIER.fullmatch(k)
            for k in value.get("args", {})
        )
        and isinstance(value.get("catalogId", ""), str)
        and value.keys() <= {"@call", "catalogId", "args"}
    )


def _validate_calls(value: Any, catalog: str, scope: IndexScope) -> None:
    if isinstance(value, dict):
        if "@call" in value:
            if value.get("catalogId", catalog) != catalog:
                raise DeclarationError("function catalog mismatch")
            if value["@call"] == "@index" and "catalogId" not in value:
                if not _wire_expression(value):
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
        for item in value.values():
            _validate_calls(item, catalog, scope)
    if isinstance(value, list):
        for item in value:
            _validate_calls(item, catalog, scope)


_Role = Literal[
    "value",
    "action",
    "condition",
    "boolean",
    "source",
    "object",
    "valid",
    "length",
    "number",
    "number_or_string",
    "array",
    "url",
]


def _extension(name: str) -> bool:
    return name not in (
        *_VALIDATION_CALLS,
        *NON_CONDITION_CALLS,
        "and",
        "or",
        "not",
        "omochiMergeObjects",
    )


def _validate_hints(
    value: Any, catalog: str, scope: IndexScope, role: _Role = "value"
) -> None:
    """Distinguish arbitrary object sources from validation result sources."""
    if role in ("object", "source") and not isinstance(value, dict):
        raise DeclarationError("invalid merge operand")
    if isinstance(value, list):
        for item in value:
            _validate_hints(item, catalog, scope)
    if not isinstance(value, dict):
        return
    if not _is_call(value):
        for key, item in value.items():
            _validate_hints(
                item,
                catalog,
                scope,
                "valid" if role == "source" and key == "valid" else "value",
            )
        return

    name, args, hint = value["call"], value["args"], value.get("returnType")
    if role != "action" and (
        hint == "void" or (catalog == BASIC_V1 and name == "openUrl")
    ):
        raise DeclarationError("void call outside Action.functionCall")
    if (
        role == "condition"
        and "returnType" in value
        and hint not in get_args(_CheckReturn)
        and not (name == "omochiMergeObjects" and hint == "object")
    ):
        raise DeclarationError("invalid function return type")
    if name == "omochiMergeObjects":
        if args.keys() != {"objects"} or not isinstance(args["objects"], list):
            raise DeclarationError("invalid merge objects arguments")
        source_role: _Role = (
            "source"
            if role in ("condition", "source")
            or (catalog == BASIC_V1 and role == "boolean")
            else "object"
        )
        for source in args["objects"]:
            _validate_hints(source, catalog, scope, source_role)
        return

    for key, item in args.items():
        expected = (
            _argument_role(name, key)
            if catalog == BASIC_V1 or name == "@index"
            else "value"
        )
        if expected == "boolean" and key == "values" and isinstance(item, list):
            for operand in item:
                _validate_hints(operand, catalog, scope, "boolean")
        else:
            _validate_hints(item, catalog, scope, expected)
    if name == "@index":
        hint = "number"
    elif catalog == BASIC_V1 and not _extension(name):
        return
    if (
        (
            role == "url"
            and ("returnType" in value or name == "@index")
            and hint not in ("string", "any")
        )
        or (role == "number" and hint == "string")
        or role in ("number", "number_or_string")
        and hint in ("boolean", "object", "validationResult", "array")
        or role == "array"
        and hint in ("string", "number", "boolean", "object", "validationResult")
        or (
            role in ("condition", "source", "object", "valid")
            and hint in ("string", "number", "array")
        )
        or (role in ("source", "object") and hint == "boolean")
        or (role == "valid" and hint in ("object", "validationResult"))
        or (
            role == "length"
            and hint in ("number", "boolean", "object", "validationResult")
        )
    ):
        raise DeclarationError("invalid function return type")
    if (
        role == "source" or (catalog == BASIC_V1 and role == "object")
    ) and hint == "validationResult":
        scope.providers += 1


def _argument_role(name: str, key: str) -> _Role:
    if name == "openUrl" and key == "url":
        return "url"
    if key == _boolean_argument(name):
        return "boolean"
    if name == "length" and key == "value":
        return "length"
    if name in ("formatNumber", "formatCurrency") and key == "decimals":
        return "number"
    if (name == "@index" and key == "offset") or (
        name in ("numeric", "pluralize", "formatNumber", "formatCurrency")
        and key == "value"
    ):
        return "number_or_string"
    return "value"


def _validate_check_call(value: Any, catalog: str) -> None:
    if not isinstance(value, dict):
        return
    if _non_condition_call(value, basic=catalog == BASIC_V1):
        raise DeclarationError("invalid check condition return type")


# These Basic functions can never be the outermost condition of a check.
_STRING_CALLS = (
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
)
NON_CONDITION_CALLS = (
    *_STRING_CALLS,
    "@index",
    "openUrl",
    "omochiNull",
)
_VALIDATION_CALLS = ("required", "regex", "length", "numeric", "email")


def _can_be_boolean(value: Any, basic: bool) -> bool:
    if isinstance(value, bool):
        return True
    if not isinstance(value, dict):
        return False
    call = value.get("@call")
    return "@path" in value or (
        isinstance(call, str)
        and call not in ("@index", "omochiMergeObjects")
        and (
            not basic
            or (call not in NON_CONDITION_CALLS and call not in _VALIDATION_CALLS)
        )
    )


def _merge_path(path: str, at_root: bool) -> tuple[str, ...]:
    # Separate relative paths until we know the template scope.
    parts = tuple(p.replace("~1", "/").replace("~0", "~") for p in path.split("/") if p)
    if at_root and path == ".":
        return ("/",)
    if at_root or path.startswith("/"):
        return ("/", *parts)
    return (".",) if path == "." else (".", *parts)


_Path = tuple[str, ...]
_MountTest = Callable[[set[_Path], Callable[[set[_Path]], bool]], bool]


def _mounts_together(some_mount: _MountTest | None, groups: list[set[_Path]]) -> bool:
    return some_mount is not None and some_mount(
        set().union(*groups), lambda paths: all(paths & group for group in groups)
    )


def _operand_args(value: dict[str, Any]) -> Any:
    # A non-merge consumer can impose constraints across its arguments.
    if value.get("@call") == "omochiMergeObjects":
        return value.get("args")
    return {"objects": [{"valid": True, "expression": value}]}


def _non_condition_call(
    condition: dict[str, Any],
    *,
    basic: bool = True,
    at_root: bool = False,
    collections: Collection[tuple[str, ...]] = (),
    together: _MountTest | None = None,
) -> bool:
    name = condition.get("@call")
    if name == "@index" or (basic and name in NON_CONDITION_CALLS):
        return True
    if basic and name != "omochiMergeObjects":
        return False
    return _invalid_merge(
        _operand_args(condition),
        validation=True,
        basic=basic,
        at_root=at_root,
        collections=collections,
        together=together,
    )


def _boolean_argument(name: Any) -> str | None:
    if name == "not":
        return "value"
    if name in ("and", "or"):
        return "values"
    if name in ("formatNumber", "formatCurrency"):
        return "grouping"
    return None


def _boolean_operands(name: Any, args: Any) -> Collection[Any]:
    key = _boolean_argument(name)
    if key is None or not isinstance(args, dict):
        return ()
    value = args.get(key)
    return value if key == "values" and isinstance(value, list) else (value,)


_ARRAY_INDEX = re.compile(r"0|[1-9][0-9]*")


def _is_array_index(value: str) -> bool:
    return bool(_ARRAY_INDEX.fullmatch(value))


# Only strict consumers narrow a binding. DynamicString and DynamicBoolean
# also accept coercible values, unlike a validation result's valid field.
_OBJECT, _ARRAY, _STRING, _NUMBER, _BOOLEAN = 1, 2, 4, 8, 16
# Resolved numeric text fields may supply strings, unlike wire literals.
_ARGUMENT_TYPES = {
    "number": _NUMBER,
    "number_or_string": _NUMBER | _STRING,
    "length": _STRING | _ARRAY,
    "url": _STRING,
}


@dataclass
class _MergeBindings:
    reads: set[_Path] = field(default_factory=set)
    types: dict[_Path, int] = field(default_factory=dict)
    forbidden: set[_Path] = field(default_factory=set)
    excluded_by: dict[_Path, set[_Path]] = field(default_factory=dict)
    required: list[set[_Path]] = field(default_factory=list)
    exclusive: list[set[_Path]] = field(default_factory=list)

    def require(self, path: _Path, allowed: int) -> bool:
        current = self.types.get(path, _OBJECT if path == ("/",) else allowed)
        self.types[path] = current & allowed
        return bool(self.types[path])

    def incompatible(self, together: _MountTest | None) -> bool:
        if together is not None and self.excluded_by:
            groups = self.required + self.exclusive
            uses: dict[_Path, list[int]] = {}
            for index, group in enumerate(groups):
                for path in group:
                    uses.setdefault(path, []).append(index)
            seen: set[int] = set()
            for first in range(len(self.required)):
                required: list[set[_Path]] = []
                exclusive: list[set[_Path]] = []
                paths: set[_Path] = set()
                indices = [first]
                while indices:
                    index = indices.pop()
                    if index in seen:
                        continue
                    seen.add(index)
                    group = groups[index]
                    (required if index < len(self.required) else exclusive).append(
                        group
                    )
                    for path in group.difference(paths):
                        paths.add(path)
                        indices.extend(uses[path])
                exclusions: dict[_Path, set[_Path]] = {}
                for provider in paths:
                    for mount in self.excluded_by.get(provider, ()):
                        exclusions.setdefault(mount, set()).add(provider)

                def fails_with(
                    mounts: set[_Path],
                    exclusions: dict[_Path, set[_Path]] = exclusions,
                    required: list[set[_Path]] = required,
                    exclusive: list[set[_Path]] = exclusive,
                ) -> bool:
                    return _MergeBindings(
                        forbidden=self.forbidden.union(
                            *(exclusions[m] for m in mounts)
                        ),
                        required=[set(group) for group in required],
                        exclusive=[set(group) for group in exclusive],
                    ).incompatible(None)

                if exclusions and together(set(exclusions), fails_with):
                    return True

        # When a check has one choice left, exclude its peers in every merge.
        uses: dict[_Path, list[int]] = {}
        groups = self.required + self.exclusive
        pending: list[_Path] = []
        for i, group in enumerate(groups):
            group.difference_update(self.forbidden)
            for path in group:
                uses.setdefault(path, []).append(i)
            if i < len(self.required) and len(group) == 1:
                pending.extend(group)
        while pending:
            path = pending.pop()
            for i in uses.pop(path, []):
                for peer in groups[i] - {path}:
                    for j in uses.pop(peer, []):
                        groups[j].remove(peer)
                        if j < len(self.required) and len(groups[j]) == 1:
                            pending.extend(groups[j])
        if not _prune_incompatible_providers(
            groups, len(self.required), self.excluded_by
        ):
            return True
        for candidates in self.required:
            if not candidates or (
                candidates <= self.excluded_by.keys()
                and _mounts_together(
                    together, [self.excluded_by[p] for p in candidates]
                )
            ):
                return True
        return False


def _prune_incompatible_providers(
    groups: list[set[_Path]], required: int, excluded_by: Container[_Path]
) -> bool:
    """Require at least one provider in each required pair, at most one in every merge."""
    if not any(len(group) >= 2 for group in groups[:required]):
        return True
    edges: list[list[int]] = []
    ids: dict[_Path, int] = {}

    def variable() -> int:
        edges.extend(([], []))
        return len(edges) - 2

    def imply(a: int, b: int) -> None:
        edges[a].append(b)
        edges[b ^ 1].append(a ^ 1)

    for i, group in enumerate(groups):
        if len(group) < 2:
            continue
        for path in group:
            if path not in ids:
                ids[path] = variable()
        paths = [ids[path] for path in group]
        if i < required and len(paths) == 2:
            imply(paths[0] ^ 1, paths[1])
        # Use a prefix flag instead of a quadratic list of exclusions.
        prior = paths[0]
        for j, current in enumerate(paths[1:], 1):
            imply(prior, current ^ 1)
            if j + 1 < len(paths):
                prefix = variable()
                imply(prior, prefix)
                imply(current, prefix)
                prior = prefix
    # Iterative Kosaraju. Toggling the low bit negates a node, so we can
    # traverse the transpose using the contrapositives already in edges.
    order: list[int] = []
    seen: set[int] = set()
    for start in range(len(edges)):
        stack = [start]
        while stack:
            node = stack.pop()
            if node < 0:
                order.append(~node)
            elif node not in seen:
                seen.add(node)
                stack.append(~node)
                stack.extend(edges[node])
    components: dict[int, int] = {}
    for start in reversed(order):
        stack = [start]
        while stack:
            node = stack.pop()
            if node in components:
                continue
            if components.get(node ^ 1) == start:
                return False
            components[node] = start
            stack.extend(n ^ 1 for n in edges[node ^ 1])
    # A binary solution extends to larger groups iff we can force one
    # provider per group without deriving opposite literals. Solve unrelated
    # groups separately so a conflict cannot replay independent choices.
    partitions: dict[int, list[list[int]]] = {}
    owner: dict[int, int] = {}
    for group in groups[:required]:
        if len(group) < 3:
            continue
        paths = [ids[path] for path in group]
        root = paths[0]
        stack = [root]
        while stack:
            node = stack.pop()
            if node not in owner:
                owner[node] = root
                stack.extend(edges[node])
                stack.append(node ^ 1)
        partitions.setdefault(owner[root], []).append(paths)
    for choices in partitions.values():
        if not _can_supply(edges, choices):
            return False
    if excluded_by:
        viable: dict[int, bool] = {}
        for group in groups[:required]:
            if len(group) < 2:
                continue
            for path in list(group):
                start = ids[path]
                if start not in viable:
                    viable[start] = _can_supply(
                        edges, partitions.get(owner.get(start, -1), []), start
                    )
                if not viable[start]:
                    group.remove(path)
                elif path not in excluded_by:
                    break
    return True


@dataclass
class _Decision:
    index: int
    checkpoint: int
    paths: Iterator[int]
    conflicts: set[int] = field(default_factory=set)


def _can_supply(
    edges: list[list[int]], choices: list[list[int]], start: int | None = None
) -> bool:
    # Every implication has a single cause. Track the decision that forced
    # each literal, so a failed group skips all unrelated choices.
    selected: dict[int, int] = {}
    trail: list[int] = []

    def force(provider: int, level: int) -> int | None:
        stack = [provider]
        while stack:
            node = stack.pop()
            if node ^ 1 in selected:
                return selected[node ^ 1]
            if node not in selected:
                selected[node] = level
                trail.append(node)
                stack.extend(edges[node])
        return None

    if start is not None and force(start, 0) is not None:
        return False

    decisions: list[_Decision] = []
    index = 0
    while True:
        while index < len(choices) and any(p in selected for p in choices[index]):
            index += 1
        if index == len(choices):
            return True
        decisions.append(_Decision(index, len(trail), iter(choices[index])))
        while True:
            current = decisions[-1]
            for path in current.paths:
                while len(trail) > current.checkpoint:
                    del selected[trail.pop()]
                cause = force(path, len(decisions))
                if cause is None:
                    index = current.index + 1
                    break
                if 0 < cause < len(decisions):
                    current.conflicts.add(cause)
            else:
                if not current.conflicts:
                    return False
                latest = max(current.conflicts)
                current.conflicts.remove(latest)
                del decisions[latest:]
                decisions[-1].conflicts.update(current.conflicts)
                continue
            break


def _invalid_merge(
    args: Any,
    *,
    validation: bool = False,
    basic: bool = True,
    at_root: bool = False,
    collections: Collection[tuple[str, ...]] = (),
    together: _MountTest | None = None,
    shared: _MergeBindings | None = None,
) -> bool:
    # Each merge owns its keys, but shares constraints with sibling merges.
    if not isinstance(args, dict) or not isinstance(args.get("objects"), list):
        return True
    # Flatten shallow merges. Paths and extension calls may supply valid at runtime.
    pending: list[Any] = list(args["objects"])
    operands = args["objects"]
    keys: set[str] = set()
    # Repeated paths must be empty, and a boolean cannot also be an operand.
    paths: Counter[tuple[str, ...]] = Counter()
    valid = None
    extension = False
    while pending:
        item = pending.pop()
        if not isinstance(item, dict):
            return True
        call = item.get("@call")
        if call == "omochiMergeObjects":
            args = item.get("args")
            if not isinstance(args, dict) or not isinstance(args.get("objects"), list):
                return True
            pending.extend(args["objects"])
        elif basic and call in _VALIDATION_CALLS:
            if "valid" in keys:
                return True
            keys.add("valid")
        elif isinstance(call, str):
            if (
                call == "@index"
                or basic
                and (call in NON_CONDITION_CALLS or call in ("and", "or", "not"))
            ):
                return True
            extension = True
        elif isinstance(item.get("@path"), str):
            paths[_merge_path(item["@path"], at_root)] += 1
        else:
            for wire, value in item.items():
                key = wire[1:] if wire.startswith("@@") else wire
                if key in keys or (
                    validation and key == "valid" and not _can_be_boolean(value, basic)
                ):
                    return True
                if (
                    validation
                    and key == "valid"
                    and isinstance(value, dict)
                    and isinstance(path := value.get("@path"), str)
                ):
                    valid = _merge_path(path, at_root)
                keys.add(key)
    # Every operand is resolved recursively, including call arguments.
    bindings = shared or _MergeBindings()
    reads = bindings.reads
    if any(not bindings.require(path, _OBJECT) for path in paths):
        return True
    if valid is not None and not bindings.require(valid, _BOOLEAN):
        return True
    nested: list[tuple[Any, bool]] = []
    checks: set[int] = set()
    if shared is None:
        pending.append(operands)
    while pending:
        item = pending.pop()
        if isinstance(item, dict):
            args = item.get("args")
            name = item.get("@call")
            if (
                isinstance(name, str)
                and (basic or name == "@index")
                and isinstance(args, dict)
            ):
                for key, arg in args.items():
                    if (
                        isinstance(arg, dict)
                        and isinstance(path := arg.get("@path"), str)
                        and (allowed := _ARGUMENT_TYPES.get(_argument_role(name, key)))
                        and not bindings.require(_merge_path(path, at_root), allowed)
                    ):
                        return True
            if basic:
                checks.update(map(id, _boolean_operands(item.get("@call"), args)))
            if name == "omochiMergeObjects":
                nested.append((args, id(item) in checks))
            if isinstance(path := item.get("@path"), str):
                reads.add(_merge_path(path, at_root))
            else:
                pending.extend(item.values())
        elif isinstance(item, (list, tuple)):
            pending.extend(item)
    for child, check in nested:
        if _invalid_merge(
            child,
            validation=check,
            basic=basic,
            at_root=at_root,
            collections=collections,
            together=together,
            shared=bindings,
        ):
            return True
    # Descendant reads require keys in each ancestor operand. An operand
    # contributes a key only once, even when multiple paths require it.
    forced: dict[str, tuple[str, ...]] = {}
    conditional: dict[str, dict[tuple[str, ...], tuple[str, ...]]] = {}
    lengths = {len(path) for path in paths}
    for source in (*reads, *collections):
        # Mounting a template requires a nonempty collection.
        collection = source in collections
        if collection and (
            paths[source] > 1 or not bindings.require(source, _OBJECT | _ARRAY)
        ):
            return True
        for i in range(1, len(source)):
            parent = source[:i]
            if shared is None and parent in bindings.types:
                allowed = _OBJECT | _ARRAY if _is_array_index(source[i]) else _OBJECT
                if not bindings.require(parent, allowed):
                    return True
            if i not in lengths:
                continue
            if parent not in paths:
                continue
            key = source[i]
            if (
                paths[parent] > 1
                or (
                    validation
                    and key == "valid"
                    and (len(source) > i + 1 or not bindings.require(source, _BOOLEAN))
                )
                or key in keys
                or forced.get(key, parent) != parent
            ):
                return True
            if source in reads:
                forced[key] = parent
                continue
            # Independent mounts of a shared child need not have both keys.
            providers = conditional.setdefault(key, {})
            if any(
                other != parent and _mounts_together(together, [{source}, {prior}])
                for prior, other in providers.items()
            ):
                return True
            providers[source] = parent
    provider = forced.get("valid")
    for operand, count in paths.items():
        if (
            count > 1
            or "valid" in keys
            or (provider is not None and provider != operand)
        ):
            bindings.forbidden.add(operand)
        for mount, owner in conditional.get("valid", {}).items():
            if owner != operand:
                bindings.excluded_by.setdefault(operand, set()).add(mount)
    if provider is not None or (validation and not extension and "valid" not in keys):
        bindings.required.append(set(paths))
    elif len(paths) > 1:
        bindings.exclusive.append(set(paths))
    return shared is None and bindings.incompatible(together)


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

    def child(value: Any, *, template: str | None = None) -> Any:
        if capabilities_only or not isinstance(value, str):
            return value
        key = component_id(value)
        if template is None:
            scope.children.append(key)
        else:
            scope.templates.append((key, template))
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
            check = IndexScope()
            _validate_hints(value, catalog, check, "condition")
            if check.providers:
                check.project_hints = (
                    _extension
                    if catalog == BASIC_V1
                    else lambda name: name != "omochiMergeObjects"
                )
            condition = expression(value, check)
            _validate_check_call(condition, catalog)
            if _non_condition_call(condition, at_root=True, basic=catalog == BASIC_V1):
                scope.rejects_root_check = True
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
            if not capabilities_only:
                for item in value.values():
                    _validate_hints(item, catalog, scope)
                check_bindings(path, value)
            result = {
                k: expression(v, scope, not capabilities_only) for k, v in value.items()
            }
            if capabilities_only:
                return result
            for field_value in result.values():
                _validate_calls(field_value, catalog, scope)
            return result
        site = component + "." + path
        common = path in _COMMON and path.partition(".")[0] not in custom
        if (
            kind == "expression"
            or kind in _STRICT_EXPRESSION_SITES
            or common
            or (catalog == BASIC_V1 and site in _DYNAMIC)
        ):
            if capabilities_only:
                return expression(value, scope)
            # Direct declarations can bypass UI.build().
            value = encode_input(value)
            check_bindings(path, value)

            # Only generated Action sites pair these names with a context.
            def in_action(suffix: str) -> bool:
                if catalog == BASIC_V1:
                    return site == "Button.action" + suffix
                return (
                    path.endswith(suffix)
                    and custom.get(path.removesuffix(suffix) + ".event.context")
                    == "fields"
                )

            action = in_action(".functionCall")
            check = (
                custom.get(path + ".~5") == "check-condition"
                or path == "@checks.*.condition"
                or (path == "checks.*.condition" and "checks" not in custom)
            )
            role: _Role = "value"
            if action:
                role = "action"
            elif check:
                role = "condition"
            elif site == "CheckBox.value" or path in (
                "@accessibility.hidden",
                "accessibility.hidden",
            ):
                role = "boolean"
            elif catalog == BASIC_V1 and site == "Slider.value":
                role = "number"
            elif catalog == BASIC_V1 and site == "ChoicePicker.value":
                role = "array"
            before = scope.providers
            _validate_hints(value, catalog, scope, role)
            projected = None
            if before != scope.providers:
                predicate = (
                    _extension
                    if catalog == BASIC_V1
                    else lambda name: name != "omochiMergeObjects"
                )
                projected = expression(value, IndexScope(project_hints=predicate))
                if catalog == BASIC_V1:
                    if role not in ("condition", "boolean"):
                        projected = {
                            "@call": "omochiMergeObjects",
                            "args": {
                                "objects": [{"valid": True, "expression": projected}]
                            },
                        }
                    scope.hinted_checks.append(projected)
            on_press = (
                catalog == BASIC_V1
                or common
                or action
                or in_action(".event.userMessage")
            )
            encoded = expression(value, scope, on_press)
            if path == "value" and isinstance(encoded, dict) and "@path" in encoded:
                scope.binding = encoded["@path"]
            if check:
                condition = projected if projected is not None else encoded
                _validate_check_call(condition, catalog)
                if isinstance(condition, dict) and _non_condition_call(
                    condition, at_root=True, basic=catalog == BASIC_V1
                ):
                    scope.rejects_root_check = True
            _validate_calls(encoded, catalog, scope)
            return encoded
        child_list = kind == "children" or (
            catalog == BASIC_V1
            and site in {"Row.children", "Column.children", "List.children"}
        )
        if child_list and isinstance(value, list):
            return [child(v) for v in value]
        if (
            kind == "child" or catalog == BASIC_V1 and site in _CHILDREN
        ) and isinstance(value, str):
            return child(value)
        if isinstance(value, list):
            return [encode(path + ".*", v) for v in value]
        if isinstance(value, dict):
            return {
                k: child(
                    v,
                    template=value["path"]
                    if isinstance(value.get("path"), str)
                    else "",
                )
                if child_list and k == "componentId"
                else encode(field_path(path, k), v)
                for k, v in value.items()
            }
        return value

    # Infer requirements at expression sites before wire validation.
    if capabilities_only:
        for name, value in props.items():
            encode(segment(name), value)
        return props

    providers = scope.providers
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
    action = props.get("action")
    if (
        providers != scope.providers
        and catalog == BASIC_V1
        and component == "Button"
        and isinstance(action, dict)
        and isinstance(action.get("event"), dict)
    ):
        event = encode_input(action["event"])
        projection = IndexScope(project_hints=_extension)
        context = event.get("context", {})
        values = (
            [expression(item, projection) for item in context.values()]
            if isinstance(context, dict)
            else []
        )
        message = event.get("userMessage")
        if isinstance(message, dict) and _is_call(message):
            values.append(expression(message, projection))
        scope.hinted_checks.append(
            {
                "@call": "omochiMergeObjects",
                "args": {"objects": [{"valid": True, "values": values}]},
            }
        )
    return result


def valid_metadata(value: Any) -> bool:
    return (
        isinstance(value, dict)
        and value.keys() <= {"extensions"}
        and isinstance(value.get("extensions", {}), dict)
        and all(IDENTIFIER.fullmatch(key) for key in value.get("extensions", {}))
    )


def _valid_calendar_date(value: str) -> bool:
    if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value):
        return False
    try:
        date.fromisoformat(value)
    except ValueError:
        return False
    return True


def _valid_clock_time(value: str) -> bool:
    return (
        re.fullmatch(
            r"(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?(?:[Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])",
            value,
        )
        is not None
    )


def _valid_date_time(value: str, separators: str) -> bool:
    return (
        len(value) > 10
        and value[10] in separators
        and _valid_calendar_date(value[:10])
        and _valid_clock_time(value[11:])
    )


def _timestamp(value: Any) -> bool:
    return isinstance(value, str) and _valid_date_time(value, "Tt")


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
        not _timestamp(payload.get("timestamp"))
        or payload["surfaceId"] not in views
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
    # Web Core rejects null expressions. A missing input resolves to null.
    if component == "Button":
        action = props.get("action")
        event = action.get("event") if isinstance(action, dict) else None
        context = event.get("context") if isinstance(event, dict) else None
        if isinstance(context, dict) and context.get("input") is None:
            context.pop("input", None)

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
