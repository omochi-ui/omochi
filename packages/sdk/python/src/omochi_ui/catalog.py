from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Generic, Literal, NotRequired, Required, TypedDict, TypeVar

from .expression import Expr
from .references import ReadBinding

DataBinding = TypedDict("DataBinding", {"path": str})
FunctionCall = TypedDict(
    "FunctionCall", {"call": str, "args": dict[str, Any], "returnType": str}
)
DynamicString = str | DataBinding | FunctionCall
DynamicNumber = float | DataBinding | FunctionCall
DynamicBoolean = bool | DataBinding | FunctionCall
DynamicStringList = list[str] | DataBinding | FunctionCall


class Accessibility(TypedDict, total=False):
    label: DynamicString
    description: DynamicString
    hidden: DynamicBoolean | ReadBinding[bool] | Expr[bool]
    live: Literal["off", "polite", "assertive"]


_CheckReturn = Literal["boolean", "validationResult", "any"]


class _CheckCall(TypedDict):
    call: str
    args: dict[str, Any]
    returnType: NotRequired[_CheckReturn]
    catalogId: NotRequired[str]


class _MergeCheckCall(TypedDict):
    call: Literal["omochiMergeObjects"]
    args: dict[str, Any]
    returnType: Literal["object"]
    catalogId: NotRequired[str]


class _ValidationStatus(TypedDict):
    valid: bool


class ValidationResult(_ValidationStatus, total=False):
    message: str
    code: str
    severity: Literal["error", "warning", "info"]


class CheckRule(TypedDict, total=False):
    condition: Required[
        DataBinding
        | ReadBinding[bool | _ValidationStatus]
        | Expr[bool | _ValidationStatus]
        | _CheckCall
        | _MergeCheckCall
    ]
    message: str


V1CheckRule = CheckRule


class CommonProps(TypedDict, total=False):
    metadata: dict[str, Any]
    accessibility: Accessibility
    weight: float


class TextProps(CommonProps, total=False):
    text: Required[DynamicString]
    variant: Literal["h1", "h2", "h3", "h4", "h5", "caption", "body"]


class ImageProps(CommonProps, total=False):
    url: Required[DynamicString]
    description: DynamicString
    fit: Literal["contain", "cover", "fill", "none", "scaleDown"]
    variant: Literal[
        "icon", "avatar", "smallFeature", "mediumFeature", "largeFeature", "header"
    ]


class IconProps(CommonProps, total=False):
    name: Required[str | dict[str, str]]


class VideoProps(CommonProps):
    url: DynamicString


class MediaProps(VideoProps, total=False):
    description: DynamicString


class LayoutProps(CommonProps, total=False):
    children: Required[list[str]]
    justify: Literal[
        "center",
        "end",
        "spaceAround",
        "spaceBetween",
        "spaceEvenly",
        "start",
        "stretch",
    ]
    align: Literal["start", "center", "end", "stretch"]


class ListProps(CommonProps, total=False):
    children: Required[list[str] | dict[str, str]]
    direction: Literal["vertical", "horizontal"]
    align: Literal["start", "center", "end", "stretch"]
    listStyle: Literal["ordered", "unordered", "none"]


class CardProps(CommonProps):
    child: str


class TabsProps(CommonProps):
    tabs: list[dict[str, Any]]


class ModalProps(CommonProps):
    trigger: str
    content: str


class DividerProps(CommonProps, total=False):
    axis: Literal["horizontal", "vertical"]


class CheckableOptions(CommonProps, total=False):
    checks: list[CheckRule]
    isValid: bool
    validationErrors: list[str]


class ButtonProps(CheckableOptions, total=False):
    child: Required[str]
    variant: Literal["default", "primary", "borderless"]
    action: Required[dict[str, Any]]


class TextFieldProps(CheckableOptions, total=False):
    label: Required[DynamicString]
    value: Required[DynamicString]
    variant: Literal["longText", "number", "shortText", "obscured"]
    validationRegexp: str


class CheckBoxProps(CheckableOptions, total=False):
    label: Required[DynamicString]
    value: Required[DynamicBoolean]


class ChoicePickerProps(CheckableOptions, total=False):
    label: DynamicString
    variant: Literal["multipleSelection", "mutuallyExclusive"]
    options: Required[list[dict[str, Any]]]
    value: Required[DynamicStringList]
    displayStyle: Literal["checkbox", "chips"]
    filterable: bool


class SliderProps(CheckableOptions, total=False):
    label: DynamicString
    min: float
    max: Required[float]
    value: Required[DynamicNumber]


class DateTimeInputProps(CheckableOptions, total=False):
    value: Required[DynamicString]
    enableDate: bool
    enableTime: bool
    min: DynamicString
    max: DynamicString
    label: DynamicString


class TextOptions(CommonProps, total=False):
    variant: Literal["h1", "h2", "h3", "h4", "h5", "caption", "body"]


class ImageOptions(CommonProps, total=False):
    description: DynamicString
    fit: Literal["contain", "cover", "fill", "none", "scaleDown"]
    variant: Literal[
        "icon", "avatar", "smallFeature", "mediumFeature", "largeFeature", "header"
    ]


class MediaOptions(CommonProps, total=False):
    description: DynamicString


class LayoutOptions(CommonProps, total=False):
    justify: Literal[
        "center",
        "end",
        "spaceAround",
        "spaceBetween",
        "spaceEvenly",
        "start",
        "stretch",
    ]
    align: Literal["start", "center", "end", "stretch"]


class ListOptions(CommonProps, total=False):
    direction: Literal["vertical", "horizontal"]
    align: Literal["start", "center", "end", "stretch"]
    listStyle: Literal["ordered", "unordered", "none"]


class ButtonOptions(CheckableOptions, total=False):
    variant: Literal["default", "primary", "borderless"]


class TextFieldOptions(CheckableOptions, total=False):
    variant: Literal["longText", "number", "shortText", "obscured"]
    validationRegexp: str


class ChoicePickerOptions(CheckableOptions, total=False):
    label: DynamicString
    variant: Literal["multipleSelection", "mutuallyExclusive"]
    displayStyle: Literal["checkbox", "chips"]
    filterable: bool


class SliderOptions(CheckableOptions, total=False):
    label: DynamicString


class DateTimeInputOptions(CheckableOptions, total=False):
    enableDate: bool
    enableTime: bool
    min: DynamicString
    max: DynamicString
    label: DynamicString


UIType = TypeVar("UIType")


@dataclass(frozen=True, slots=True)
class Catalog(Generic[UIType]):
    id: str
    name: str
    ui_type: type[UIType] | None = None
    wire_sites: tuple[tuple[str, str, str], ...] = ()


BASIC_CATALOG: Catalog[Any] = Catalog(
    id="https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
    name="BasicCatalog",
)
