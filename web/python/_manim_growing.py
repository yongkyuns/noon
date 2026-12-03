"""Inert Manim appearance-lifecycle descriptors.

Canonical Scene.play dispatches these leaves to the shared Rust affine lifecycle
operation. This module owns only Manim argument shape and validation; it does
not create snapshots, tracks, interpolation, or scheduling state.
"""

from __future__ import annotations

import math
from typing import Any

import noon as _base
import _manim_compat as _compat


def _point(value: object) -> _base.Vec2:
    if isinstance(value, (_base.Mobject, _compat.Group)):
        value = value.get_center()
    return _base._as_vec2(value)


class GrowArrow:
    """Introduce one retained Arrow from its Rust-queried start point."""

    def __init__(self, arrow: object, **kwargs: Any) -> None:
        """Reveal a shared Arrow by growing it from its tail. A separate point_color is
        unsupported.
        """
        from _manim_arrow import Arrow

        if not isinstance(arrow, Arrow):
            raise TypeError("GrowArrow requires a shared Arrow")
        if "point_color" in kwargs:
            raise NotImplementedError("GrowArrow point_color is not in the shared Arrow profile")
        self.mobject = arrow
        self.target = arrow
        self.anim_args = dict(kwargs)


class GrowFromPoint:
    """Introduce one leaf mobject from an exact scene point."""

    def __init__(self, mobject: object, point: object, point_color: object | None = None, **kwargs: Any) -> None:
        """Grow a single drawable from the specified scene point to its authored size."""
        if not isinstance(mobject, _base.Mobject) or isinstance(mobject, (_compat.Group, _compat.VGroup)):
            raise NotImplementedError("GrowFromPoint currently supports one leaf 2D Mobject; retained groups remain partial")
        self.mobject = mobject
        self.target = mobject
        self.point = _point(point)
        self.point_color = None if point_color is None else _compat._as_color("point_color", point_color)
        self.anim_args = dict(kwargs)


class GrowFromCenter(GrowFromPoint):
    """Introduce one leaf mobject from its shared Rust center query."""

    def __init__(self, mobject: object, point_color: object | None = None, **kwargs: Any) -> None:
        """Grow a single drawable from the center of its own bounds."""
        if not isinstance(mobject, _base.Mobject) or isinstance(mobject, (_compat.Group, _compat.VGroup)):
            raise NotImplementedError("GrowFromCenter currently supports one leaf 2D Mobject; retained groups remain partial")
        super().__init__(mobject, mobject.get_center(), point_color=point_color, **kwargs)


class GrowFromEdge(GrowFromPoint):
    """Introduce one leaf mobject from its shared Rust critical-point query."""

    def __init__(self, mobject: object, edge: object, point_color: object | None = None, **kwargs: Any) -> None:
        """Grow a single drawable from the bounds point selected by edge."""
        if not isinstance(mobject, _base.Mobject) or isinstance(mobject, (_compat.Group, _compat.VGroup)):
            raise NotImplementedError("GrowFromEdge currently supports one leaf 2D Mobject; retained groups remain partial")
        direction = _base._as_vec2(edge)
        super().__init__(mobject, mobject.get_critical_point(direction), point_color=point_color, **kwargs)
        self.edge = direction


class SpinInFromNothing(GrowFromCenter):
    """Grow one centered leaf with a shared Rust rotation channel."""

    def __init__(self, mobject: object, angle: float = math.pi / 2.0, point_color: object | None = None, **kwargs: Any) -> None:
        """Grow a drawable from its center while rotating by an angle in radians."""
        value = float(angle)
        if not math.isfinite(value):
            raise ValueError("SpinInFromNothing angle must be finite")
        self.angle = value
        super().__init__(mobject, point_color=point_color, **kwargs)
