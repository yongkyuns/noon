"""Inert Python value coercion, path input and explicit inspection/export shapes.

No Scene, timeline, detached semantic state, or execution lives here. Snapshots
cannot be passed back into authoring constructors. Remaining export cleanup is #61.
"""

from __future__ import annotations

import copy
import math
from dataclasses import dataclass
from typing import Any



def _finite_number(name: str, value: Any) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise TypeError(f"{name} must be a number")
    result = float(value)
    if not math.isfinite(result):
        raise ValueError(f"{name} must be finite")
    return result




def _vec2(name: str, value: tuple[float, ...]) -> dict[str, float]:
    if not isinstance(value, (tuple, list)) or len(value) not in (2, 3):
        raise ValueError(f"{name} must contain two values or three with zero depth")
    if len(value) == 3 and _finite_number(f"{name}.z", value[2]) != 0.0:
        raise ValueError(f"{name} must have zero depth for a planar path")
    return {
        "x": _finite_number(f"{name}.x", value[0]),
        "y": _finite_number(f"{name}.y", value[1]),
    }


def _positive_number(name: str, value: Any) -> float:
    result = _finite_number(name, value)
    if result <= 0.0:
        raise ValueError(f"{name} must be positive")
    return result


def _unit_interval(name: str, value: Any) -> float:
    result = _finite_number(name, value)
    if not 0.0 <= result <= 1.0:
        raise ValueError(f"{name} must be between 0 and 1")
    return result


def _stroke_join(value: Any) -> str:
    if not isinstance(value, str):
        raise TypeError("stroke_join must be a string")
    if value not in {"round", "miter", "bevel"}:
        raise ValueError("stroke_join must be round, miter, or bevel")
    return value


def _stroke_cap(value: Any) -> str:
    if not isinstance(value, str):
        from enum import Enum

        if isinstance(value, Enum):
            value = value.name.lower()
    if not isinstance(value, str):
        raise TypeError("stroke_cap must be a string")
    if value not in {"auto", "round", "butt", "square"}:
        raise ValueError("stroke_cap must be auto, round, butt, or square")
    return value


def _authoring_key(name: str, value: str | None, fallback: str) -> str:
    if value is None:
        return fallback
    if not isinstance(value, str):
        raise TypeError(f"{name} must be a string")
    if not value.strip():
        raise ValueError(f"{name} must not be empty")
    return value








@dataclass(frozen=True, slots=True)
class Color:
    """An immutable color with finite RGBA channels and alpha defaulting to one."""
    red: float
    green: float
    blue: float
    alpha: float = 1.0

    def __post_init__(self) -> None:
        for component in ("red", "green", "blue", "alpha"):
            object.__setattr__(
                self,
                component,
                _finite_number(component, getattr(self, component)),
            )

    def to_ir(self) -> dict[str, float]:
        """Return a mapping of the red, green, blue, and alpha channels."""
        return {
            "red": self.red,
            "green": self.green,
            "blue": self.blue,
            "alpha": self.alpha,
        }


@dataclass(frozen=True, slots=True)
class Mobject:
    """Inert shared-handle inspection snapshot; never an authoring or Transform target."""

    geometry: dict[str, Any]
    transform: dict[str, Any]
    style: dict[str, Any]

    def to_ir(self) -> dict[str, Any]:
        return {
            "geometry": copy.deepcopy(self.geometry),
            "transform": copy.deepcopy(self.transform),
            "style": copy.deepcopy(self.style),
        }


@dataclass(frozen=True, slots=True)
class Object:
    """Stable reference to an object owned by one Scene."""

    id: int
    _owner: object


class VectorPath:
    """Renderer-independent vector path command builder."""

    def __init__(self) -> None:
        """Start an empty vector path command sequence."""
        self._commands: list[Any] = []

    def move_to(self, to: tuple[float, float]) -> VectorPath:
        """Start a subpath at a two-component point and return the builder."""
        self._commands.append({"move_to": {"to": _vec2("to", to)}})
        return self

    def line_to(self, to: tuple[float, float]) -> VectorPath:
        """Append a straight segment to the given planar point."""
        self._commands.append({"line_to": {"to": _vec2("to", to)}})
        return self

    def quadratic_to(
        self, control: tuple[float, float], to: tuple[float, float]
    ) -> VectorPath:
        """Append a quadratic Bézier segment with one control and an endpoint."""
        self._commands.append(
            {
                "quadratic_to": {
                    "control": _vec2("control", control),
                    "to": _vec2("to", to),
                }
            }
        )
        return self

    def cubic_to(
        self,
        control1: tuple[float, float],
        control2: tuple[float, float],
        to: tuple[float, float],
    ) -> VectorPath:
        """Append a cubic Bézier segment with two controls and an endpoint."""
        self._commands.append(
            {
                "cubic_to": {
                    "control1": _vec2("control1", control1),
                    "control2": _vec2("control2", control2),
                    "to": _vec2("to", to),
                }
            }
        )
        return self

    def close(self) -> VectorPath:
        """Append a command to close the current subpath."""
        self._commands.append("close")
        return self

    def to_ir(self) -> dict[str, Any]:
        """Return the authored commands in an intermediate-representation mapping."""
        return {"commands": list(self._commands)}


def _stroke_width_mode(value: object) -> str:
    if value not in {"scale_with_object", "screen_space"}:
        raise ValueError("stroke_width_mode must be scale_with_object or screen_space")
    return str(value)
