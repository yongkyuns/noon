"""Thin Manim geometry adapters backed by shared Rust semantics.

Geometry and layout operations delegate to Rust. Python owns constructor signatures
and argument conversion.
"""

from __future__ import annotations

import math
import operator
import warnings
from typing import Any

from _noon_errors import engine_call

import noon as _base
import _manim_compat as _compat
import _manim_geometry as _geometry
import _manim_semantic_handles as _shared

def _apply_candidate_color(candidate: object, color: object) -> None:
    if color is not None:
        parsed = _shared._compat._as_color("color", color)
        _shared._apply_constructor_color(candidate, parsed)


def _coordinate_mask(dim: int) -> tuple[float, float, float]:
    if isinstance(dim, bool) or not isinstance(dim, int):
        raise TypeError("dim must be an integer")
    if dim == 0:
        return (1.0, 0.0, 0.0)
    if dim == 1:
        return (0.0, 1.0, 0.0)
    if dim == 2:
        # The planar placement adapter has no z component; keep the shared
        # move-to path while making a z-only alignment an identity operation.
        return (0.0, 0.0, 0.0)
    raise NotImplementedError("Noon's shared 2D coordinate placement supports only x/y")


def _set_coord(
    self: _base.Mobject,
    value: float,
    dim: int,
    direction: object = _base.ORIGIN,
) -> _base.Mobject:
    """Set a directional coordinate through shared critical-point placement."""

    coordinate = _shared._ir._finite_number("value", value)
    mask = _coordinate_mask(dim)
    if dim == 2:
        return self.set_z(coordinate)
    point = _base.Vec2(coordinate if dim == 0 else 0.0, coordinate if dim == 1 else 0.0)
    return self.move_to(
        point,
        aligned_edge=direction,
        coor_mask=mask,
    )


def _set_x(
    self: _base.Mobject,
    x: float,
    direction: object = _base.ORIGIN,
) -> _base.Mobject:
    """Set a directional x coordinate through shared ``set_coord`` semantics."""

    return _set_coord(self, x, 0, direction)


def _set_y(
    self: _base.Mobject,
    y: float,
    direction: object = _base.ORIGIN,
) -> _base.Mobject:
    """Set a directional y coordinate through shared ``set_coord`` semantics."""

    return _set_coord(self, y, 1, direction)


def _match_coord(
    self: _base.Mobject,
    mobject: _base.Mobject,
    dim: int,
    direction: object = _base.ORIGIN,
) -> _base.Mobject:
    """Match a directional coordinate through shared critical-point placement."""

    return self.move_to(
        mobject,
        aligned_edge=direction,
        coor_mask=_coordinate_mask(dim),
    )


def _put_start_and_end_on(
    self: _base.Mobject,
    start: object,
    end: object,
) -> _base.Mobject:
    """Place a planar path's endpoints using shared Rust affine operations."""

    target_start = _base._as_vec2(start)
    target_end = _base._as_vec2(end)
    current_start, current_end = self.get_start_and_end()
    current_start = _base._as_vec2(current_start)
    current_end = _base._as_vec2(current_end)
    current_vector = current_end - current_start

    if current_vector.x == 0.0 and current_vector.y == 0.0:
        warnings.warn(
            "put_start_and_end_on has been called on a closed loop or zero-length mobject. "
            f"{type(self).__name__} will be shifted to start point instead.",
            stacklevel=3,
        )
        self.shift(target_start - current_start)
        return self

    target_vector = target_end - target_start
    angle = math.atan2(
        current_vector.x * target_vector.y - current_vector.y * target_vector.x,
        current_vector.x * target_vector.x + current_vector.y * target_vector.y,
    )
    self.scale(target_vector.length() / current_vector.length(), about_point=current_start)
    self.rotate(angle, about_point=current_start)
    self.shift(target_start - current_start)
    return self


def _dot_init(
    self: _geometry.Dot,
    point: object = _base.ORIGIN,
    radius: float = _geometry.DEFAULT_DOT_RADIUS,
    stroke_width: float | None = None,
    fill_opacity: float = 1.0,
    color: _base.Color = _base.WHITE,
    **kwargs: Any,
) -> None:
    if _shared._create_geometry_handle is None:
        raise RuntimeError("Geometry construction requires the shared Rust authoring host")

    point_value = _base._as_vec2(point)
    radius_value = _shared._ir._positive_number("radius", radius)
    options = dict(kwargs)
    options["stroke_width"] = stroke_width
    options["fill_opacity"] = fill_opacity
    candidate = engine_call(_shared._geometry_options.dot,
        point_value.x, point_value.y, radius_value
    )
    # Manim's explicit fill/stroke colors take precedence over the common color.
    _apply_candidate_color(candidate, color)
    _shared._apply_shared_constructor_options(candidate, options)
    _shared._attach_geometry_options(self, candidate, "Dot")
    self.radius = radius_value


def _ellipse_init(
    self: _geometry.Ellipse,
    width: float = 2.0,
    height: float = 1.0,
    **kwargs: Any,
) -> None:
    if _shared._create_geometry_handle is None:
        raise RuntimeError("Geometry construction requires the shared Rust authoring host")

    width_value = _shared._ir._positive_number("width", width)
    height_value = _shared._ir._positive_number("height", height)
    options = dict(kwargs)
    color = options.pop("color", None)
    scale = options.pop("scale", None)
    candidate = engine_call(_shared._geometry_options.ellipse, width_value, height_value)
    _shared._apply_shared_constructor_options(candidate, options, color=color)
    if scale is not None:
        scale_value = _shared._ir._vec2("scale", scale)
        engine_call(candidate.scaleBy, scale_value["x"], scale_value["y"])
    _shared._attach_geometry_options(self, candidate, "Ellipse")


class Elbow(_compat.VMobject):
    """Manim-compatible Elbow backed by shared Rust geometry."""

    def __init__(self, width: float = 0.2, angle: float = 0.0, **kwargs: Any) -> None:
        """Create a right-angle mark with the given arm width and orientation in radians."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("Elbow requires the shared browser geometry bridge")

        width_value = _shared._ir._finite_number("width", width)
        angle_value = _shared._ir._finite_number("angle", angle)
        options = dict(kwargs)
        color = options.pop("color", None)
        candidate = engine_call(_shared._geometry_options.elbow, width_value, angle_value)
        _shared._apply_shared_constructor_options(candidate, options, color=color)
        _shared._attach_geometry_options(self, candidate, "Elbow")


class RoundedRectangle(_compat.Rectangle):
    """Scalar-radius Manim RoundedRectangle backed by shared Rust geometry."""

    def __init__(self, corner_radius: float = 0.5, **kwargs: Any) -> None:
        """Create a rectangle whose corners use a radius or per-corner radii."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("RoundedRectangle requires the shared browser geometry bridge")
        if isinstance(corner_radius, (list, tuple)):
            raise NotImplementedError(
                "per-corner RoundedRectangle radii are not exposed by the browser bridge yet"
            )

        options = dict(kwargs)
        width = _shared._ir._positive_number("width", options.pop("width", 4.0))
        height = _shared._ir._positive_number("height", options.pop("height", 2.0))
        radius = _shared._ir._finite_number("corner_radius", corner_radius)
        color = options.pop("color", None)
        candidate = engine_call(_shared._geometry_options.roundedRectangle, width, height, radius)
        _shared._apply_shared_constructor_options(candidate, options, color=color)
        _shared._attach_geometry_options(self, candidate, "RoundedRectangle")
        self.width_value = width
        self.height_value = height
        self.corner_radius = radius


def _shape_matcher_buff(buff: object) -> tuple[float, float]:
    if isinstance(buff, (int, float)) and not isinstance(buff, bool):
        value = _shared._ir._finite_number("buff", buff)
        return value, value
    value = _base._as_vec2(buff)
    return (
        _shared._ir._finite_number("buff.x", value.x),
        _shared._ir._finite_number("buff.y", value.y),
    )


def _shape_matcher_bounds(target: object):
    if not isinstance(target, _base.Mobject):
        raise TypeError("shape matcher target must be a Mobject")
    if isinstance(target, (_compat.Group, _compat.VGroup)):
        if not _shared._is_shared_family(target):
            raise NotImplementedError("shape matcher Group/VGroup targets require shared semantic family bounds")
        handle = target._semantic_family_handle
        context = _shared._group_layout_context(target)
        read = handle.shapeMatcherBounds if context is None else context.familyShapeMatcherBounds
    else:
        handle = _shared._handle_for(target)
        if handle is None:
            raise NotImplementedError("shape matcher target requires current shared semantic geometry")
        context = _shared._path_authoring_context(target)
        read = handle.shapeMatcherBounds if context is None else context.mobjectShapeMatcherBounds
    value = engine_call(read) if context is None else engine_call(read, handle)
    return value, context


class SurroundingRectangle(RoundedRectangle):
    """Manim SurroundingRectangle backed entirely by shared layout/matcher bounds."""

    def __init__(
        self,
        mobject: _base.Mobject,
        color: _base.Color = _geometry.PURE_YELLOW,
        buff: object = _base.SMALL_BUFF,
        corner_radius: float = 0.0,
        **kwargs: Any,
    ) -> None:
        """Fit a rectangle to the target's bounds with the specified padding and optional
        corner radius.
        """
        buff_x, buff_y = _shape_matcher_buff(buff)
        radius = _shared._ir._finite_number("corner_radius", corner_radius)
        bounds, context = _shape_matcher_bounds(mobject)
        candidate = engine_call(_shared._geometry_options.surroundingRectangle, bounds, buff_x, buff_y, radius)
        options = dict(kwargs)
        _shared._apply_shared_constructor_options(candidate, options, color=color)
        _shared._attach_geometry_options(self, candidate, "SurroundingRectangle", context=context)
        self.buff = buff
        self.corner_radius = radius


class BackgroundRectangle(SurroundingRectangle):
    """Manim BackgroundRectangle using the same shared family-bounds matcher path."""

    def __init__(
        self,
        mobject: _base.Mobject,
        color: _base.Color = _base.BLACK,
        stroke_width: float = 0.0,
        stroke_opacity: float = 0.0,
        fill_opacity: float = 0.75,
        buff: object = 0.0,
        **kwargs: Any,
    ) -> None:
        """Fit a filled backdrop to the target bounds. The default is a black fill at 75
        percent opacity and no visible stroke.
        """
        options = dict(kwargs)
        corner_radius = _shared._ir._finite_number(
            "corner_radius", options.pop("corner_radius", 0.0)
        )
        buff_x, buff_y = _shape_matcher_buff(buff)
        fill_value = _shared._compat._opacity("fill_opacity", fill_opacity)
        bounds, context = _shape_matcher_bounds(mobject)
        candidate = engine_call(
            _shared._geometry_options.backgroundRectangle, bounds, buff_x, buff_y, corner_radius, fill_value
        )
        options["stroke_width"] = stroke_width
        options["stroke_opacity"] = stroke_opacity
        options["fill_opacity"] = fill_value
        _shared._apply_shared_constructor_options(candidate, options, color=color)
        _shared._attach_geometry_options(self, candidate, "BackgroundRectangle", context=context)
        self.buff = buff
        self.corner_radius = corner_radius


class Cross(_compat.VGroup):
    """ManimCE v0.21 Cross as a true two-Line shared semantic family."""

    def __init__(
        self,
        mobject: _base.Mobject | None = None,
        stroke_color: _base.Color = _base.RED,
        stroke_width: float = 6.0,
        scale_factor: float = 1.0,
        **kwargs: Any,
    ) -> None:
        """Create a crossed-out mark with an optional target whose bounds determine its size."""
        if _shared._create_geometry_handle is None or _shared._geometry_options is None:
            raise RuntimeError("Cross requires the shared browser geometry bridge")
        scale_value = _shared._ir._finite_number("scale_factor", scale_factor)
        stroke_value = _shared._ir._finite_number("stroke_width", stroke_width)
        bounds, context = (None, None) if mobject is None else _shape_matcher_bounds(mobject)
        leaf_options = dict(kwargs)
        z_index = _shared._ir._finite_number("z_index", leaf_options.pop("z_index", 0.0))

        members = []
        for candidate in engine_call(_shared._geometry_options.crossLines, bounds, scale_value):
            options = dict(leaf_options)
            options["stroke_width"] = stroke_value
            _shared._apply_shared_constructor_options(candidate, options, color=stroke_color)
            line = object.__new__(_compat.Line)
            _shared._attach_geometry_options(line, candidate, "Cross", context=context)
            members.append(line)

        _compat.VGroup.__init__(self, *members, z_index=z_index)
        self.stroke_color = stroke_color
        self.stroke_width = stroke_value
        self.scale_factor = scale_value


class Underline(_compat.Line):
    """Manim Underline backed by the shared Rust line-matcher semantics."""

    def __init__(
        self,
        mobject: _base.Mobject,
        buff: float = _base.SMALL_BUFF,
        **kwargs: Any,
    ) -> None:
        """Place a line beneath the target bounds, separated by buff scene units."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("Underline requires the shared browser shape-matcher bridge")
        if not isinstance(mobject, _base.Mobject):
            raise TypeError("Underline target must be a Mobject")
        target_handle = _shared._handle_for(mobject)
        if target_handle is None:
            raise NotImplementedError(
                "Underline currently requires a target with shared semantic geometry"
            )

        buff_value = _shared._ir._finite_number("buff", buff)
        options = dict(kwargs)
        color = options.pop("color", None)
        context = _shared._path_authoring_context(mobject)
        candidate = (
            engine_call(target_handle.beginUnderline, buff_value)
            if context is None
            else engine_call(context.beginUnderline, target_handle, buff_value)
        )
        _shared._apply_shared_constructor_options(candidate, options, color=color)
        _shared._attach_geometry_options(self, candidate, "Underline", context=context)
        self.buff = buff_value


def _sector_component_count(value: object) -> int:
    if isinstance(value, bool):
        raise TypeError("num_components must be an integer")
    try:
        result = operator.index(value)
    except TypeError as error:
        raise TypeError("num_components must be an integer") from error
    if result < 2:
        raise ValueError("num_components must be at least 2")
    if result > 0xFFFFFFFF:
        raise ValueError("num_components is too large")
    return int(result)


def _sector_options(
    kwargs: dict[str, Any],
) -> tuple[dict[str, Any], int, _base.Vec2]:
    options = dict(kwargs)
    component_count = _sector_component_count(options.pop("num_components", 9))
    center = _base._as_vec2(options.pop("arc_center", _base.ORIGIN))
    return options, component_count, center


def _apply_sector_style(
    candidate: object,
    kwargs: dict[str, Any],
    *,
    fill_opacity: float,
    stroke_width: float | None,
    color: object,
) -> None:
    options = dict(kwargs)
    options["fill_opacity"] = fill_opacity
    options["stroke_width"] = stroke_width
    _shared._apply_shared_constructor_options(candidate, options, color=color)


class AnnularSector(_compat.VMobject):
    """Manim-compatible annular sector backed by the shared Rust constructor."""

    def __init__(
        self,
        inner_radius: float = 1.0,
        outer_radius: float = 2.0,
        angle: float = _base.TAU / 4.0,
        start_angle: float = 0.0,
        fill_opacity: float = 1.0,
        stroke_width: float | None = None,
        color: _base.Color = _base.WHITE,
        **kwargs: Any,
    ) -> None:
        """Create a ring slice between two radii. angle and start_angle are in radians."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("AnnularSector requires the shared browser geometry bridge")

        options, component_count, center = _sector_options(kwargs)
        inner = _shared._ir._finite_number("inner_radius", inner_radius)
        outer = _shared._ir._finite_number("outer_radius", outer_radius)
        angle_value = _shared._ir._finite_number("angle", angle)
        start_value = _shared._ir._finite_number("start_angle", start_angle)
        candidate = engine_call(_shared._geometry_options.annularSector,
                inner,
                outer,
                angle_value,
                start_value,
                component_count,
                center.x,
                center.y,
        )
        _apply_sector_style(
            candidate,
            options,
            fill_opacity=fill_opacity,
            stroke_width=stroke_width,
            color=color,
        )
        _shared._attach_geometry_options(self, candidate, "AnnularSector")
        self.inner_radius = inner
        self.outer_radius = outer
        self.angle = angle_value
        self.start_angle = start_value
        self.num_components = component_count
        self.arc_center = center


class Sector(AnnularSector):
    """Manim-compatible circle sector backed by the shared Rust constructor."""

    def __init__(self, radius: float = 1.0, **kwargs: Any) -> None:
        """Create a solid circular slice with a radius in scene units."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("Sector requires the shared browser geometry bridge")

        options = dict(kwargs)
        fill_opacity = options.pop("fill_opacity", 1.0)
        stroke_width = options.pop("stroke_width", None)
        color = options.pop("color", _base.WHITE)
        start_angle = options.pop("start_angle", 0.0)
        angle = options.pop("angle", _base.TAU / 4.0)
        options, component_count, center = _sector_options(options)
        radius_value = _shared._ir._finite_number("radius", radius)
        angle_value = _shared._ir._finite_number("angle", angle)
        start_value = _shared._ir._finite_number("start_angle", start_angle)
        candidate = engine_call(_shared._geometry_options.sector,
                radius_value,
                angle_value,
                start_value,
                component_count,
                center.x,
                center.y,
        )
        _apply_sector_style(
            candidate,
            options,
            fill_opacity=fill_opacity,
            stroke_width=stroke_width,
            color=color,
        )
        _shared._attach_geometry_options(self, candidate, "Sector")
        self.inner_radius = 0.0
        self.outer_radius = radius_value
        self.angle = angle_value
        self.start_angle = start_value
        self.num_components = component_count
        self.arc_center = center


class Annulus(_compat.VMobject):
    """Manim-compatible annulus backed by the shared Rust constructor."""

    def __init__(
        self,
        inner_radius: float = 1.0,
        outer_radius: float = 2.0,
        fill_opacity: float = 1.0,
        stroke_width: float | None = None,
        color: _base.Color = _base.WHITE,
        mark_paths_closed: bool = False,
        **kwargs: Any,
    ) -> None:
        """Create a filled ring with an inner and outer radius in scene units."""
        if _shared._create_geometry_handle is None:
            raise RuntimeError("Annulus requires the shared browser geometry bridge")

        options, component_count, center = _sector_options(kwargs)
        inner = _shared._ir._finite_number("inner_radius", inner_radius)
        outer = _shared._ir._finite_number("outer_radius", outer_radius)
        candidate = engine_call(_shared._geometry_options.annulus,
                inner,
                outer,
                component_count,
                center.x,
                center.y,
        )
        _apply_sector_style(
            candidate,
            options,
            fill_opacity=fill_opacity,
            stroke_width=stroke_width,
            color=color,
        )
        _shared._attach_geometry_options(self, candidate, "Annulus")
        self.inner_radius = inner
        self.outer_radius = outer
        self.mark_paths_closed = bool(mark_paths_closed)
        self.num_components = component_count
        self.arc_center = center


def _boolean_init(self, operation: str, mobjects: tuple, options: dict) -> None:
    if _shared._geometry_options is None:
        raise RuntimeError("Boolean geometry requires the shared Rust authoring host")
    handles = []
    for value in mobjects:
        if not isinstance(value, _compat.VMobject):
            raise TypeError(f"{operation} operands must be VMobjects")
        handle = _shared._handle_for(value)
        if handle is None:
            raise TypeError(f"{operation} operands must have retained vector geometry")
        handles.append(handle)
    operands = engine_call(_shared._geometry_options.booleanOperands)
    try:
        for handle in handles:
            engine_call(operands.push, handle)
        context = _shared._path_authoring_context(*mobjects)
        candidate = (
            engine_call(_shared._geometry_options.booleanGeometry, operation, operands)
            if context is None
            else engine_call(context.beginBooleanGeometry, operation, operands)
        )
    finally:
        operands.free()
    color = options.pop("color", None)
    try:
        _shared._apply_shared_constructor_options(candidate, options, color=color)
    except Exception:
        release = getattr(candidate, "free", None)
        if release is not None:
            release()
        raise
    _shared._attach_geometry_options(self, candidate, operation, context=context)


class Union(_compat.VMobject):
    """Union of filled regions, prepared once by shared Rust geometry."""
    def __init__(self, *vmobjects: _compat.VMobject, **kwargs: Any) -> None:
        """Construct the region covered by any of the supplied planar vector shapes."""
        _boolean_init(self, "Union", vmobjects, kwargs)


class Intersection(_compat.VMobject):
    """Intersection of two or more filled regions."""
    def __init__(self, *vmobjects: _compat.VMobject, **kwargs: Any) -> None:
        """Construct the region covered by all the supplied planar vector shapes."""
        _boolean_init(self, "Intersection", vmobjects, kwargs)


class Difference(_compat.VMobject):
    """Subtract the second filled region from the first."""
    def __init__(self, subject: _compat.VMobject, clip: _compat.VMobject, **kwargs: Any) -> None:
        """Subtract the clip shape's filled region from the subject."""
        _boolean_init(self, "Difference", (subject, clip), kwargs)


class Exclusion(_compat.VMobject):
    """Filled points belonging to exactly one of the two operands."""
    def __init__(self, subject: _compat.VMobject, clip: _compat.VMobject, **kwargs: Any) -> None:
        """Keep regions covered by exactly one of the subject and clip shapes."""
        _boolean_init(self, "Exclusion", (subject, clip), kwargs)
