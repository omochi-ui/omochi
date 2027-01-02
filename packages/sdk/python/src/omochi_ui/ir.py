from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

from .errors import DeclarationError


def validate_declaration_surface_id(surface_id: str) -> None:
    if not isinstance(surface_id, str) or not surface_id:
        raise DeclarationError("Surface ID must be a nonempty string")


@dataclass(slots=True)
class Slot:
    path: str
    kind: str
    nodes: list[Node] = field(default_factory=list)
    data_path: str | None = None

    def validate(self) -> None:
        if self.kind == "list":
            return
        if self.kind not in ("single", "template"):
            raise DeclarationError(f"unknown slot kind {self.kind}")
        if len(self.nodes) != 1:
            raise DeclarationError(
                f"{self.kind} slot {self.path} requires exactly one child"
            )
        if self.kind == "template" and not (
            isinstance(self.data_path, str) and self.data_path
        ):
            raise DeclarationError(f"template slot {self.path} requires data_path")

    def to_dict(self) -> dict[str, Any]:
        value: dict[str, Any] = {
            "path": self.path,
            "kind": self.kind,
            "nodes": [node.to_dict() for node in self.nodes],
        }
        if self.data_path is not None:
            value["dataPath"] = self.data_path
        return value


@dataclass(slots=True)
class Node:
    key: str
    component: str
    props: dict[str, Any] = field(default_factory=dict)
    slots: list[Slot] = field(default_factory=list)
    # Expression sites introduced by the SDK builder, even in a custom catalog.
    _sites: tuple[tuple[str, str, str], ...] = field(default=(), repr=False)

    def wire_sites(
        self, sites: tuple[tuple[str, str, str], ...]
    ) -> tuple[tuple[str, str, str], ...]:
        if not self._sites or (self.component, "action", "literal") in sites:
            return sites
        return self._sites + sites

    def to_dict(self) -> dict[str, Any]:
        value: dict[str, Any] = {
            "key": self.key,
            "component": self.component,
            "props": self.props,
        }
        if self.slots:
            value["slots"] = [slot.to_dict() for slot in self.slots]
        return value


@dataclass(slots=True)
class Declaration:
    surface_id: str
    catalog_id: str
    root: Node
    data: dict[str, Any]
    locals: dict[str, dict[str, Any]] = field(default_factory=dict)
    required_capabilities: set[str] = field(default_factory=set)

    def to_dict(self) -> dict[str, Any]:
        return {
            "irVersion": "2",
            "surfaceId": self.surface_id,
            "catalogId": self.catalog_id,
            "root": self.root.to_dict(),
            "data": self.data,
            "locals": self.locals,
            "requiredCapabilities": sorted(self.required_capabilities),
        }
