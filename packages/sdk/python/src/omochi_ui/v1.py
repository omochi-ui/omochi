from __future__ import annotations

import re
from collections.abc import Container
from copy import deepcopy
from datetime import datetime
from typing import Any

from .errors import DeclarationError, ProtocolError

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


def _validate_calls(value: Any, catalog: str) -> None:
    if isinstance(value, dict):
        if "@call" in value and value.get("catalogId", catalog) != catalog:
            raise DeclarationError("function catalog mismatch")
        for item in value.values():
            _validate_calls(item, catalog)
    if isinstance(value, list):
        for item in value:
            _validate_calls(item, catalog)


def properties(props: dict[str, Any], component: str, catalog: str) -> dict[str, Any]:
    def encode(path: str, value: Any) -> Any:
        site = component + "." + path
        if path in _COMMON or (catalog == BASIC_V1 and site in _DYNAMIC):
            encoded = expression(value)
            _validate_calls(encoded, catalog)
            return encoded
        if catalog == BASIC_V1 and site in _CHILDREN and isinstance(value, str):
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
        if name == "@checks" and "checks" not in props:
            name = "checks"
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
        ] = encode(name, value)
    return result


def valid_metadata(value: Any) -> bool:
    return (
        isinstance(value, dict)
        and value.keys() <= {"extensions"}
        and isinstance(value.get("extensions", {}), dict)
        and all(key.isidentifier() for key in value.get("extensions", {}))
    )


def _timestamp(value: Any) -> bool:
    if not isinstance(value, str) or not re.fullmatch(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}[Tt][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:[zZ]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])",
        value,
    ):
        return False
    try:
        datetime.fromisoformat(value.upper())
    except ValueError:
        return False
    return True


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


def basic(component: str, props: dict[str, Any]) -> None:
    # Web Core rejects null expressions. A missing input resolves to null.
    if component == "Button":
        action = props.get("action")
        event = action.get("event") if isinstance(action, dict) else None
        context = event.get("context") if isinstance(event, dict) else None
        if isinstance(context, dict) and context.get("input") is None:
            context.pop("input", None)

    def extension(key: str, value: Any) -> None:
        extensions = props.setdefault("@metadata", {}).setdefault("extensions", {})
        if key in extensions:
            raise DeclarationError(f"duplicate extension {key}")
        extensions[key] = value

    if component == "Text" and props.get("variant") in ("h1", "h2", "h3", "h4", "h5"):
        extension("omochiHeading", props.pop("variant"))
    if component == "List" and "listStyle" in props:
        extension("omochiListStyle", props.pop("listStyle"))
    if component == "TextField":
        if props.get("value") is None:
            raise DeclarationError("TextField requires value")
        if "validationRegexp" in props:
            checks = props.setdefault("@checks", [])
            if (
                not isinstance(checks, list)
                or not isinstance(props["validationRegexp"], str)
                or len(props["validationRegexp"]) > 256
                or re.search(
                    r"\(\?<|\\(?:[1-9]|[kpP])|\([^)]*[*+][^)]*\)[*+{]",
                    props["validationRegexp"],
                )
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
    props.pop("isValid", None)
    props.pop("validationErrors", None)

    access = props.get("@accessibility", {})
    if not isinstance(access, dict) or any(
        (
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
