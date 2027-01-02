from __future__ import annotations

from dataclasses import dataclass, field
from graphlib import CycleError, TopologicalSorter
from typing import Any

from ._xid import IDENTIFIER
from .errors import DeclarationError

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


def expression(value: Any) -> Any:
    if isinstance(value, list):
        return [expression(item) for item in value]
    if not isinstance(value, dict):
        return value
    if value.keys() == {"path"} and isinstance(value["path"], str):
        return {"@path": value["path"]}
    if _is_call(value):
        result: dict[str, Any] = {"@call": value["call"]}
        result["args"] = {k: expression(v) for k, v in value["args"].items()}
        if "catalogId" in value:
            result["catalogId"] = value["catalogId"]
        return result
    return {
        ("@" + k if k.startswith("@") else k): expression(v) for k, v in value.items()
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


@dataclass
class IndexScope:
    uses_index: bool = False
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
        for item in value.values():
            _validate_calls(item, catalog, scope)
    if isinstance(value, list):
        for item in value:
            _validate_calls(item, catalog, scope)


def properties(
    props: dict[str, Any],
    component: str,
    catalog: str,
    scope: IndexScope,
    sites: tuple[tuple[str, str, str], ...],
) -> dict[str, Any]:
    custom = {
        field: kind
        for name, field, kind in sites
        if name == component and catalog != BASIC_V1
    }

    def child(value: Any, *, template: bool = False) -> Any:
        if not isinstance(value, str):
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
        if (
            call
            and custom.get(path + ".~5") == "check-condition"
            and "returnType" in value
            and value["returnType"] not in ("boolean", "validationResult", "any")
        ):
            raise DeclarationError("invalid function return type")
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
            check_bindings(path, value)
            result = {k: expression(v) for k, v in value.items()}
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
            check_bindings(path, value)
            encoded = expression(value)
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
