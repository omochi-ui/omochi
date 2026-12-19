from __future__ import annotations

from typing import Any

from .errors import DeclarationError

BASIC_V1 = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"


def component_id(key: str) -> str:
    if not key:
        raise DeclarationError("invalid component key")
    return key if key == "root" else "x" + key.encode().hex()


def expression(value: Any) -> Any:
    if isinstance(value, list):
        return [expression(item) for item in value]
    if not isinstance(value, dict):
        return value
    if value.keys() == {"path"} and isinstance(value["path"], str):
        return {"@path": value["path"]}
    if (
        isinstance(value.get("call"), str)
        and isinstance(value.get("args"), dict)
        and value.keys()
        <= {
            "call",
            "args",
            "returnType",
            "catalogId",
        }
    ):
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
    "accessibility.label",
    "accessibility.description",
    "accessibility.hidden",
    "checks.*.condition",
}


def _validate_calls(value: Any, catalog: str, in_template: bool) -> None:
    if isinstance(value, dict):
        if not in_template and value.get("@call") == "@index":
            raise DeclarationError("@index outside a template")
        if "@call" in value and value.get("catalogId", catalog) != catalog:
            raise DeclarationError("function catalog mismatch")
        for item in value.values():
            _validate_calls(item, catalog, in_template)
    if isinstance(value, list):
        for item in value:
            _validate_calls(item, catalog, in_template)


def properties(
    props: dict[str, Any],
    component: str,
    catalog: str,
    in_template: bool,
    sites: tuple[tuple[str, str, str], ...],
) -> dict[str, Any]:
    custom = {
        field: kind
        for name, field, kind in sites
        if name == component and catalog != BASIC_V1
    }

    def encode(path: str, value: Any, kind: str | None = None) -> Any:
        site = component + "." + path
        if (
            kind == "expression"
            or path in _COMMON
            or (catalog == BASIC_V1 and site in _DYNAMIC)
        ):
            encoded = expression(value)
            _validate_calls(encoded, catalog, in_template)
            return encoded
        if kind == "children":
            if isinstance(value, list):
                return [component_id(v) if isinstance(v, str) else v for v in value]
            if isinstance(value, dict) and isinstance(value.get("componentId"), str):
                return {**value, "componentId": component_id(value["componentId"])}
        if (
            kind == "child" or catalog == BASIC_V1 and site in _CHILDREN
        ) and isinstance(value, str):
            return component_id(value)
        if isinstance(value, list):
            return [encode(path + ".*", v) for v in value]
        if isinstance(value, dict):
            return {
                k: encode(
                    path + "." + ("*" if path == "action.event.context" else k), v
                )
                for k, v in value.items()
            }
        return value

    result = {}
    for name, value in props.items():
        if name in {"id", "component"} or name.startswith("@"):
            raise DeclarationError("reserved component property " + name)
        if name == "catalogId" and value != catalog:
            raise DeclarationError("component catalog mismatch")
        result[
            (
                "@" + name
                if name in {"metadata", "accessibility", "checks", "catalogId"}
                else name
            )
        ] = encode(name, value, custom.get(name))
    return result
