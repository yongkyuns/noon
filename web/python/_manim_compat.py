"""ManimCE-compatible public authoring foundation for the browser Python frontend.

Python owns public class shape and argument coercion. Shared Rust operations own
semantic geometry, mutation, layout and execution.
"""

from __future__ import annotations

import copy
import math
from collections.abc import Hashable, Iterable, Mapping
from typing import TYPE_CHECKING, Any, Callable, Iterator, Self

import noon as _base
from _manim_iterables import resize_array as _resize_array

if TYPE_CHECKING:
    from manim.typing import Point3DLike

from noon import Mobject, Scene
_ir = _base._ir


_Direction3 = _base._Direction3

OUT = _Direction3(0.0, 0.0, 1.0)
IN = _Direction3(0.0, 0.0, -1.0)


# Pinned ManimCE v0.21.0 Cairo presentation contract. Cairo converts
# VMobject stroke widths to scene units with this multiplier and AUTO
# leaves its native miter-join / butt-cap defaults in effect.
MANIM_CAIRO_LINE_WIDTH_MULTIPLE = 0.01
MANIM_DEFAULT_STROKE_WIDTH = 4.0


def _manim_stroke_width(value: object) -> float:
    width = _base._ir._finite_number("stroke width", value)
    if width < 0.0:
        raise ValueError("stroke width must be non-negative")
    return width * MANIM_CAIRO_LINE_WIDTH_MULTIPLE


def _opacity(name: str, value: object) -> float:
    return _base._ir._unit_interval(name, value)


def _as_color(name: str, value: object) -> _base.Color:
    if isinstance(value, _base.Color):
        return value
    if isinstance(value, (str, int)) and not isinstance(value, bool):
        try:
            return _base.color_from_hex(value)
        except (TypeError, ValueError) as error:
            raise ValueError(f"invalid {name}") from error
    raise TypeError(f"{name} must be a Color or #RRGGBB value")


def _manim_rgba_rows(color: _base.Color | None, opacity: float):
    # SemanticStyle is the source of truth and currently represents solid paint.
    # Manim's array facade uses black when a color is omitted and keeps opacity.
    rgb = (0.0, 0.0, 0.0) if color is None else (
        float(color.red), float(color.green), float(color.blue)
    )
    rows = [[*rgb, float(opacity)]]
    try:
        import numpy as np
    except ImportError:
        return rows
    return np.asarray(rows, dtype=np.float64)


def _manim_colors_from_rgbas(rgbas):
    rows = rgbas.tolist() if hasattr(rgbas, "tolist") else rgbas
    colors = []
    for row in rows:
        rgba = [float(component) for component in row]
        colors.append(
            None if not any(rgba) else _base.Color(*rgba[:3])
        )
    return colors


def _manim_opacities_from_rgbas(rgbas):
    rows = rgbas.tolist() if hasattr(rgbas, "tolist") else rgbas
    opacities = [float(row[3]) for row in rows]
    try:
        import numpy as np
    except ImportError:
        return opacities
    return np.asarray(opacities, dtype=np.float64)


def _manim_point3(point):
    dimensions = len(point)
    if dimensions not in (2, 3):
        raise ValueError("point must have two or three coordinates")
    values = tuple(float(point[index]) for index in range(dimensions))
    if dimensions == 2:
        values += (0.0,)
    try:
        import numpy as np
    except ImportError:
        return list(values)
    return np.asarray(values, dtype=np.float64)


def _manim_point3_result(point):
    """Keep arithmetic on XYZ query values when the optional array host is absent."""
    result = _manim_point3(point)
    return _Direction3(*result) if isinstance(result, list) else result


class VMobject(Mobject):
    """Manim-compatible vector-mobject authoring type over Noon semantic geometry."""

    def _assert_valid_submobjects(self, submobjects):
        return self._assert_valid_submobjects_internal(submobjects, VMobject)

    n_points_per_cubic_curve = 4
    tolerance_for_point_equality = 1e-6

    @property
    def cap_style(self):
        """The shared stroke end-cap style."""
        from _manim_semantic_handles import _get_cap_style
        return _get_cap_style(self)

    @cap_style.setter
    def cap_style(self, value):
        """Set the stroke end-cap style through the shared paint API."""
        from _manim_semantic_handles import _set_cap_style
        _set_cap_style(self, value)

    @property
    def shade_in_3d(self):
        """Whether 3D vector shading is enabled (the supported profile is planar)."""
        return False

    @shade_in_3d.setter
    def shade_in_3d(self, value):
        """Accept False for compatibility. Enabling 3D shading on this planar vector raises
        NotImplementedError.
        """
        if value is not False:
            raise NotImplementedError("3D-shaded vector rendering is not supported")

    @property
    def n_points_per_curve(self) -> int:
        """The current cubic stride, matching Manim's mutable instance value."""
        return self.n_points_per_cubic_curve

    def get_group_class(self):
        """Return VGroup as the container for vector mobjects."""
        return VGroup

    @staticmethod
    def get_mobject_type_class():
        """Return VMobject as the base type for vector mobjects."""
        return VMobject

    def get_points_defining_boundary(self):
        """Return the points used for vector bounds queries."""
        from _manim_path_queries import boundary_points
        return boundary_points(self)

    def get_point_mobject(self, center=None):
        """Create a VectorizedPoint matching this object's style, at its bounds center by
        default.
        """
        point = VectorizedPoint(self.get_center() if center is None else center)
        point.match_style(self)
        return point

    def __init__(self, *, color=_base.WHITE, shade_in_3d=False, **kwargs):
        """Initialize editable vector geometry and its paint options. Enabling shade_in_3d is
        unsupported.
        """
        if shade_in_3d is not False:
            raise NotImplementedError("3D-shaded vector rendering is not supported")
        # These Python-facing VMobject query settings are part of Manim's
        # constructor contract. Keep them on the wrapper because the shared
        # Rust path remains the authority for geometry and query results.
        tolerance = kwargs.pop(
            "tolerance_for_point_equality", self.tolerance_for_point_equality
        )
        stride = kwargs.pop(
            "n_points_per_cubic_curve", self.n_points_per_cubic_curve
        )
        self.tolerance_for_point_equality = tolerance
        self.n_points_per_cubic_curve = stride
        try:
            import numpy as np
        except ImportError:
            import operator

            sample_count = operator.index(stride)
            if sample_count < 0:
                raise ValueError(
                    f"Number of samples, {sample_count}, must be non-negative."
                )
            if sample_count == 0:
                self._bezier_t_values = []
            elif sample_count == 1:
                self._bezier_t_values = [0.0]
            else:
                self._bezier_t_values = [
                    index / (sample_count - 1) for index in range(sample_count)
                ]
        else:
            self._bezier_t_values = np.linspace(0, 1, stride)
        from _manim_semantic_handles import _empty_path_init
        _empty_path_init(self, color=color, kind="VMobject", **kwargs)

    def init_colors(self, propagate_colors=True):
        """Reapply the root's supported paint profile through shared Rust.

        Noon stores paint on the semantic object, so this re-applies the
        current root profile through the normal typed setters. The non-propagating
        form remains root-local. Nonzero sheen and background images are rejected
        before any writes.
        """
        def current(name, getter):
            try:
                return getattr(self, name)
            except AttributeError:
                return getter()

        background_stroke_color = current(
            "background_stroke_color",
            lambda: self.get_stroke_color(background=True),
        )
        background_stroke_width = current(
            "background_stroke_width",
            lambda: self.get_stroke_width(background=True),
        )
        background_stroke_opacity = current(
            "background_stroke_opacity",
            lambda: self.get_stroke_opacity(background=True),
        )
        sheen_factor = current("sheen_factor", self.get_sheen_factor)
        background_image = current("background_image", self.get_background_image)
        if background_stroke_color is None:
            background_stroke_color = self.get_stroke_color(background=True)
        if background_stroke_width is None:
            background_stroke_width = self.get_stroke_width(background=True)
        if background_stroke_opacity is None:
            background_stroke_opacity = self.get_stroke_opacity(background=True)
        if sheen_factor != 0:
            raise NotImplementedError(
                "VMobject.init_colors requires shared gradient paint"
            )
        if background_image is not None:
            raise NotImplementedError(
                "VMobject.init_colors requires shared image paint"
            )

        fill_color = current("fill_color", self.get_fill_color)
        fill_opacity = current("fill_opacity", self.get_fill_opacity)
        stroke_color = current("stroke_color", self.get_stroke_color)
        stroke_width = current("stroke_width", self.get_stroke_width)
        stroke_opacity = current("stroke_opacity", self.get_stroke_opacity)
        sheen_direction = current("sheen_direction", self.get_sheen_direction)

        self.set_fill(
            color=fill_color,
            opacity=fill_opacity,
            family=propagate_colors,
        )
        self.set_stroke(
            color=stroke_color,
            width=stroke_width,
            opacity=stroke_opacity,
            family=propagate_colors,
        )
        self.set_background_stroke(
            color=background_stroke_color,
            width=background_stroke_width,
            opacity=background_stroke_opacity,
            family=propagate_colors,
        )
        self.set_sheen(
            factor=sheen_factor,
            direction=sheen_direction,
            family=propagate_colors,
        )
        return self

    def consider_points_equals(self, p0, p1):
        """Compare point coordinates against this object's equality tolerance."""
        from _manim_path_queries import consider_points_equals
        return consider_points_equals(self, p0, p1)

    def consider_points_equals_2d(self, p0, p1):
        """Compare point positions in the xy plane using this object's tolerance."""
        from _manim_path_queries import consider_points_equals_2d
        return consider_points_equals_2d(self, p0, p1)

    def set_points_as_corners(self, points):
        """Replace the path with straight segments through the supplied coordinates."""
        from _manim_path_editing import set_points_as_corners
        return set_points_as_corners(self, points)

    def set_points(self, points):
        """Replace the packed vector path point data and return self."""
        from _manim_path_editing import set_points
        return set_points(self, points)

    def append_points(self, new_points):
        """Append packed path points, converted to the object's configured dimension."""
        from _manim_path_editing import append_points
        return append_points(self, new_points)

    def resize_points(self, new_length, resize_func=_resize_array):
        """Change the length of the path point array, using resize_func to prepare the result."""
        from _manim_path_editing import resize_points
        return resize_points(self, new_length, resize_func=resize_func)

    def clear_points(self):
        """Remove this object's own path points."""
        from _manim_path_editing import clear_points
        return clear_points(self)

    def set_points_smoothly(self, points):
        """Replace the path with smooth curves through the supplied anchors."""
        from _manim_path_editing import set_points_smoothly
        return set_points_smoothly(self, points)

    def make_smooth(self):
        """Adjust the path handles to smooth the joins at the anchors."""
        return self.change_anchor_mode("smooth")

    def make_jagged(self):
        """Adjust the path handles to form straight segments between the anchors."""
        return self.change_anchor_mode("jagged")

    def change_anchor_mode(self, mode):
        """Rebuild the path handles in smooth or jagged mode."""
        from _manim_path_editing import change_anchor_mode
        return change_anchor_mode(self, mode)

    def start_new_path(self, point):
        """Begin a new subpath at point without joining it to the previous subpath."""
        from _manim_path_editing import start_new_path
        return start_new_path(self, point)

    def add_line_to(self, point):
        """Append a straight segment from the current path end to point."""
        from _manim_path_editing import add_line_to
        return add_line_to(self, point)

    def add_quadratic_bezier_curve_to(self, handle, anchor):
        """Append a quadratic segment using one control point and the ending anchor."""
        from _manim_path_editing import add_quadratic_bezier_curve_to
        return add_quadratic_bezier_curve_to(self, handle, anchor)

    def add_cubic_bezier_curve_to(self, handle1, handle2, anchor):
        """Append a cubic segment using two control points and the ending anchor."""
        from _manim_path_editing import add_cubic_bezier_curve_to
        return add_cubic_bezier_curve_to(self, handle1, handle2, anchor)

    def add_smooth_curve_to(self, *points):
        """Append a smooth continuation using an endpoint and optionally a second control point."""
        from _manim_path_editing import add_smooth_curve_to
        return add_smooth_curve_to(self, *points)

    def scale_handle_to_anchor_distances(self, factor):
        """Scale the displacement of each control handle from its anchor."""
        from _manim_path_editing import scale_handle_to_anchor_distances
        return scale_handle_to_anchor_distances(self, factor)

    def add_cubic_bezier_curve(self, anchor1, handle1, handle2, anchor2):
        """Append an explicit cubic with two anchors and two control points."""
        from _manim_path_editing import edit_points
        return edit_points(
            self,
            "addCubicBezierCurve",
            (anchor1, handle1, handle2, anchor2),
        )

    def add_cubic_bezier_curves(self, curves):
        """Append a sequence of cubic Bézier control-point groups."""
        from _manim_path_editing import add_cubic_bezier_curves
        return add_cubic_bezier_curves(self, curves)

    def add_subpath(self, points):
        """Append a separate subpath from packed vector points."""
        from _manim_path_editing import add_subpath
        return add_subpath(self, points)

    def set_anchors_and_handles(self, anchors1, handles1, handles2, anchors2):
        """Replace the path by pairing the starting anchors, controls, and ending anchors by
        index.
        """
        from _manim_path_editing import set_anchors_and_handles
        return set_anchors_and_handles(self, anchors1, handles1, handles2, anchors2)

    def append_vectorized_mobject(self, vectorized_mobject):
        """Append another vector mobject's path data to this object."""
        from _manim_path_editing import append_vectorized_mobject
        return append_vectorized_mobject(self, vectorized_mobject)

    def add_points_as_corners(self, points):
        """Extend the current path with straight segments through the supplied points."""
        from _manim_path_editing import add_points_as_corners
        return add_points_as_corners(self, points)

    def insert_n_curves(self, n):
        """Subdivide the path to add n cubic segments while preserving its shape."""
        from _manim_path_editing import insert_n_curves
        return insert_n_curves(self, n)

    def insert_n_curves_to_point_list(self, n, points):
        """Return subdivided caller-owned values without editing this object's path."""
        import numpy as np
        from _manim_user_vectors import bezier_remap
        if len(points) == 1:
            return np.repeat(points, self.n_points_per_cubic_curve * n, 0)
        curves = self.get_cubic_bezier_tuples_from_points(points)
        return bezier_remap(curves, len(curves) + n).reshape(-1, 3)

    def get_subcurve(self, a, b):
        """Return a detached copy restricted to the normalized path interval from a to b."""
        from _manim_semantic_handles import _clone_mobject
        from _noon_errors import engine_call

        a, b = float(a), float(b)

        def prepare_copy(context, handle):
            return (engine_call(context.subcurve, handle, a, b) if context is not None
                    else engine_call(handle.subcurve, a, b))

        return _clone_mobject(self, prepare_copy=prepare_copy)

    def get_subpaths(self):
        """Return the point arrays for the separate subpaths in this vector object."""
        from _manim_path_queries import subpaths
        return subpaths(self)

    def get_subpath_split_indices_from_points(self, points, n_dims=3):
        """Find subpath boundaries in packed points by comparing adjacent segment endpoints."""
        from _manim_path_queries import subpath_split_indices
        return subpath_split_indices(self, points, n_dims)

    def get_subpaths_from_points(self, points):
        """Split a packed point array into separate disconnected subpath arrays."""
        from _manim_path_queries import subpaths_from_points
        return subpaths_from_points(self, points)

    def gen_subpaths_from_points_2d(self, points):
        """Yield subpaths split using continuity in the xy plane."""
        from _manim_path_queries import gen_subpaths_from_points_2d
        return gen_subpaths_from_points_2d(self, points)

    def gen_cubic_bezier_tuples_from_points(self, points):
        """Yield successive cubic Bézier point groups from the packed array."""
        from _manim_path_queries import gen_cubic_bezier_tuples_from_points
        return gen_cubic_bezier_tuples_from_points(self, points)

    def get_cubic_bezier_tuples_from_points(self, points):
        """Collect cubic Bézier point groups from the packed array."""
        from _manim_path_queries import cubic_bezier_tuples_from_points
        return cubic_bezier_tuples_from_points(self, points)

    def get_cubic_bezier_tuples(self):
        """Return the cubic Bézier point groups in this object's path."""
        from _manim_path_queries import cubic_bezier_tuples
        return cubic_bezier_tuples(self)

    def is_closed(self):
        """Test whether the first and last points meet within tolerance. An empty path raises
        IndexError.
        """
        from _manim_path_queries import is_closed
        return is_closed(self)

    def get_num_curves(self):
        """Return the number of complete curve segments in this path."""
        from _manim_path_queries import curve_count
        return curve_count(self)

    def get_nth_curve_points(self, n):
        """Return the packed control points of curve n, indexed from zero."""
        from _manim_path_queries import curve_points
        return curve_points(self, n)

    def get_nth_curve_length_pieces(self, n, sample_points=None):
        """Return sampled distances between successive points along curve n."""
        from _manim_path_queries import curve_length_pieces
        return curve_length_pieces(self, n, sample_points)

    def get_nth_curve_length(self, n, sample_points=None):
        """Estimate curve n's length by summing sampled segment distances."""
        from _manim_path_queries import curve_length
        return curve_length(self, n, sample_points)

    def get_nth_curve_function(self, n):
        """Return a callable that evaluates curve n at a Bézier parameter."""
        from _manim_path_queries import curve_function
        return curve_function(self, n)

    def get_nth_curve_function_with_length(self, n, sample_points=None):
        """Return the evaluator for curve n and its sampled length."""
        from _manim_path_queries import curve_function_with_length
        return curve_function_with_length(self, n, sample_points)

    def get_curve_functions(self):
        """Yield curve evaluators in path order."""
        from _manim_path_queries import curve_functions
        yield from curve_functions(self)

    def get_curve_functions_with_lengths(self, **kwargs):
        """Yield each curve evaluator together with its sampled length."""
        from _manim_path_queries import curve_functions_with_lengths
        yield from curve_functions_with_lengths(self, **kwargs)

    def get_direction(self):
        """Return the planar winding direction as CW or CCW."""
        from _manim_path_queries import path_direction
        return path_direction(self)

    def force_direction(self, target_direction):
        """Reverse the path if needed to match CW or CCW. Other direction values raise
        ValueError.
        """
        if target_direction not in ("CW", "CCW"):
            raise ValueError('Invalid input for force_direction. Use "CW" or "CCW"')
        if self.get_direction() != target_direction:
            self.reverse_direction()
        return self

    def get_start_anchors(self):
        """Return the starting anchors of all full curve segments."""
        from _manim_path_queries import path_points
        return path_points(self, "startAnchors")

    def get_end_anchors(self):
        """Return the ending anchors of all full curve segments."""
        from _manim_path_queries import path_points
        return path_points(self, "endAnchors")

    def get_anchors(self):
        """Return the path anchors used by the vector compatibility API."""
        from _manim_path_queries import path_points
        return path_points(self, "anchors")

    def get_anchors_and_handles(self):
        """Return the starting anchors, first controls, second controls, and ending anchors
        separately.
        """
        from _manim_path_queries import anchors_and_handles
        return anchors_and_handles(self)

    def reverse_direction(self):
        """Reverse the order and orientation of the path points."""
        from _manim_path_editing import edit_points
        return edit_points(self, "reverseDirection", ())

    def align_points(self, vmobject):
        """Align this vector path's point structure with another vector object for interpolation."""
        from _manim_path_editing import align_points
        return align_points(self, vmobject)

    def align_rgbas(self, vmobject):
        """Validate that both objects use compatible single-row paint layers for interpolation."""
        from _manim_path_editing import align_rgbas
        return align_rgbas(self, vmobject)

    def pointwise_become_partial(self, vmobject, a, b):
        """Replace this object's points with the interval from a to b along vmobject's path."""
        from _manim_path_editing import pointwise_become_partial
        return pointwise_become_partial(self, vmobject, a, b)

    def close_path(self):
        """Connect the open subpath back to its starting point."""
        from _manim_path_editing import close_path
        return close_path(self)

    def set_color_by_gradient(self, *colors):
        """Apply a color ramp across this vector mobject's point-bearing family members."""
        from _manim_semantic_handles import _set_color_by_gradient
        return _set_color_by_gradient(self, *colors)

    set_submobject_colors_by_gradient = set_color_by_gradient

    def get_fill_color(self):
        """Return the first color in the current fill."""
        return self.get_fill_colors()[0]

    def get_fill_rgbas(self):
        """Return fill color and opacity as RGBA rows."""
        from _manim_semantic_handles import _paint_color
        return _manim_rgba_rows(_paint_color(self, "fill"), self.get_fill_opacity())

    def get_fill_colors(self):
        """Return a color object for each fill row."""
        return _manim_colors_from_rgbas(self.get_fill_rgbas())

    def get_fill_opacities(self):
        """Return the alpha components of the current fill rows."""
        return _manim_opacities_from_rgbas(self.get_fill_rgbas())

    def get_stroke_color(self, background=False):
        """Return the first stroke color. Pass background=True for the background stroke."""
        return self.get_stroke_colors(background)[0]

    def get_stroke_rgbas(self, background=False):
        """Return RGBA rows for the primary or background stroke."""
        if background:
            from _manim_semantic_handles import (
                _get_background_stroke_color,
                _get_background_stroke_opacity,
            )
            return _manim_rgba_rows(
                _get_background_stroke_color(self),
                _get_background_stroke_opacity(self),
            )
        from _manim_semantic_handles import _paint_color
        return _manim_rgba_rows(_paint_color(self, "stroke"), self.get_stroke_opacity())

    def get_stroke_colors(self, background=False):
        """Return colors from the primary or background stroke rows."""
        return _manim_colors_from_rgbas(self.get_stroke_rgbas(background))

    def get_stroke_opacities(self, background=False):
        """Return the alpha components of the primary or background stroke rows."""
        return _manim_opacities_from_rgbas(self.get_stroke_rgbas(background))

    def get_stroke_width(self, background=False):
        """Return the primary stroke width, or the background width when requested."""
        if background:
            from _manim_semantic_handles import _get_background_stroke_width
            return _get_background_stroke_width(self)
        from _manim_semantic_handles import _get_stroke_width
        return _get_stroke_width(self)

    def get_sheen_factor(self):
        """Return zero. The vector compatibility layer has no sheen factor."""
        return 0.0

    def generate_rgbas_array(self, color, opacity):
        """Pair colors and opacities as numeric RGBA rows, cycling shorter inputs to equalize
        their lengths.
        """
        from _manim_iterables import make_even, tuplify

        def parse_color(value):
            if value is None:
                return _base.Color(0.0, 0.0, 0.0)
            if isinstance(value, _base.Color):
                return value
            if isinstance(value, str):
                text = value.strip()
                digits = None
                if text.startswith("#"):
                    digits = text[1:]
                elif text.lower().startswith("0x"):
                    digits = text[2:]
                if (
                    digits is not None
                    and len(digits) in (3, 4, 6, 8)
                    and all(character in "0123456789abcdefABCDEF" for character in digits)
                ):
                    if len(digits) in (3, 4):
                        digits = "".join(character * 2 for character in digits)
                    return _base.color_from_hex(int(digits[:6], 16))
                try:
                    return _as_color("color", value)
                except ValueError:
                    named_color = getattr(_base, value.upper(), None)
                    if isinstance(named_color, _base.Color):
                        return named_color
                    raise
            get_hex = getattr(value, "get_hex", None)
            if not callable(get_hex):
                get_hex = getattr(value, "to_hex", None)
            if callable(get_hex):
                return parse_color(get_hex())
            if hasattr(value, "tolist"):
                value = value.tolist()
            if isinstance(value, (list, tuple)):
                if len(value) not in (3, 4):
                    raise ValueError(
                        "ManimColor only accepts lists/tuples/arrays of length 3 or 4"
                    )
                scale = (
                    1.0
                    if all(isinstance(component, float) for component in value)
                    else 1.0 / 255.0
                )
                return _base.Color(
                    *(float(component) * scale for component in value[:3])
                )
            return _as_color("color", value)

        colors = [parse_color(value) for value in tuplify(color)]
        opacities = [0.0 if value is None else value for value in tuplify(opacity)]
        paired_colors, paired_opacities = make_even(colors, opacities)
        rows = [
            [float(value.red), float(value.green), float(value.blue), float(alpha)]
            for value, alpha in zip(paired_colors, paired_opacities, strict=True)
        ]
        try:
            import numpy as np
        except ImportError:
            np = None
            rgbas = rows
        else:
            rgbas = np.asarray(rows, dtype=np.float64)

        sheen_factor = self.get_sheen_factor()
        if sheen_factor != 0 and len(rgbas) == 1:
            light_rgbas = rgbas.copy()
            if np is not None:
                light_rgbas[:, :3] += sheen_factor
                np.clip(light_rgbas, 0.0, 1.0, out=light_rgbas)
                rgbas = np.append(rgbas, light_rgbas, axis=0)
            else:
                for row in light_rgbas:
                    for index in range(3):
                        row[index] = min(1.0, max(0.0, row[index] + sheen_factor))
                    row[3] = min(1.0, max(0.0, row[3]))
                rgbas = rgbas + light_rgbas
        return rgbas

    def update_rgbas_array(self, array_name, color=None, opacity=None):
        """Update supported solid fill/stroke paint through the Rust owner.

        Per-point gradients and arbitrary Python-owned RGBA arrays have no
        shared semantic representation, so they fail explicitly.
        """
        if not isinstance(array_name, str):
            raise TypeError("array_name must be a string")
        if array_name not in (
            "fill_rgbas",
            "stroke_rgbas",
            "background_stroke_rgbas",
        ):
            raise NotImplementedError(
                f"unsupported RGBA array {array_name!r}; use shared fill or stroke paint"
            )
        if array_name in getattr(self, "__dict__", {}):
            raise NotImplementedError(
                "Python-owned RGBA arrays are not shared semantic paint"
            )
        if getattr(self, "sheen_factor", self.get_sheen_factor()) != 0:
            raise NotImplementedError(
                "RGBA array updates with sheen require shared gradient paint"
            )

        from _manim_semantic_handles import _style_value

        parsed_color = None
        if color is not None:
            rgba_rows = self.generate_rgbas_array(color, 1.0)
            if hasattr(rgba_rows, "tolist"):
                rgba_rows = rgba_rows.tolist()
            if len(rgba_rows) != 1:
                raise NotImplementedError(
                    "multi-color RGBA updates require shared gradient paint"
                )
            parsed_color = _base.Color(*rgba_rows[0][:3])
        parsed_opacity = _style_value(opacity, "opacity")

        if array_name == "fill_rgbas":
            return self.set_fill(
                color=parsed_color,
                opacity=parsed_opacity,
                family=False,
            )
        return self.set_stroke(
            color=parsed_color,
            opacity=parsed_opacity,
            background=array_name == "background_stroke_rgbas",
            family=False,
        )

    def get_sheen_direction(self):
        """Return the stored sheen direction vector used by the compatibility API."""
        from _manim_semantic_handles import _get_sheen_direction
        return _get_sheen_direction(self)

    def get_gradient_start_and_end_points(self):
        """Return planar gradient endpoints derived from bounds and sheen direction. A
        nonzero z direction is unsupported.
        """
        from _manim_semantic_handles import _get_gradient_start_and_end_points
        return _get_gradient_start_and_end_points(self)

    def get_background_image(self):
        """Return None. For supported textures use shared image paint."""
        return None

    def color_using_background_image(self, background_image):
        """Pass None to reset the color to white. Image-based coloring through this method is
        unsupported.
        """
        from _manim_semantic_handles import _color_using_background_image
        return _color_using_background_image(self, background_image)

    def match_background_image(self, vmobject):
        """Apply the compatibility background reset from vmobject. An actual background image
        is unsupported.
        """
        from _manim_semantic_handles import _match_background_image
        return _match_background_image(self, vmobject)

    def get_style(self, simple=False):
        """Return fill and stroke options. Pass simple=True for representative colors and
        opacities.
        """
        style = {
            "stroke_opacity": self.get_stroke_opacity(),
            "stroke_width": self.get_stroke_width(),
        }
        if simple:
            style["fill_color"] = self.get_fill_color()
            style["fill_opacity"] = self.get_fill_opacity()
            style["stroke_color"] = self.get_stroke_color()
            return style
        style.update({
            "fill_color": self.get_fill_colors(),
            "fill_opacity": self.get_fill_opacities(),
            "stroke_color": self.get_stroke_colors(),
            "background_stroke_color": self.get_stroke_colors(background=True),
            "background_stroke_width": self.get_stroke_width(background=True),
            "background_stroke_opacity": self.get_stroke_opacity(background=True),
            "sheen_factor": self.get_sheen_factor(),
            "sheen_direction": self.get_sheen_direction(),
            "background_image": self.get_background_image(),
        })
        return style

    def set_style(
        self,
        fill_color=None,
        fill_opacity=None,
        stroke_color=None,
        stroke_width=None,
        stroke_opacity=None,
        background_stroke_color=None,
        background_stroke_width=None,
        background_stroke_opacity=None,
        sheen_factor=None,
        sheen_direction=None,
        background_image=None,
        family=True,
    ):
        """Update fill, primary stroke, and background stroke through one style call. Omitted
        options preserve existing values.
        """
        from _manim_semantic_handles import _set_style
        return _set_style(self, fill_color, fill_opacity, stroke_color,
                          stroke_width, stroke_opacity, background_stroke_color,
                          background_stroke_width, background_stroke_opacity,
                          sheen_factor, sheen_direction, background_image, family)

    def interpolate_color(self, mobject1, mobject2, alpha):
        """Set the supported paint properties by interpolating between two mobject styles at
        alpha.
        """
        from _manim_semantic_handles import _interpolate_manim_style
        return _interpolate_manim_style(self, mobject1, mobject2, alpha)

    def set_background_stroke(self, **kwargs):
        """Set the separate background stroke using the options accepted by set_stroke."""
        kwargs["background"] = True
        return self.set_stroke(**kwargs)

    def set_cap_style(self, cap_style):
        """Set the shape of the ends of open stroke segments."""
        from _manim_semantic_handles import _set_cap_style
        return _set_cap_style(self, cap_style)

    def set_shade_in_3d(self, value=True, z_index_as_group=False):
        """Accept False for the planar vector profile. Enabling shading or grouped z-index
        raises NotImplementedError.
        """
        if value is not False or z_index_as_group:
            raise NotImplementedError(
                "3D shading and z-index grouping require spatial renderer support"
            )
        return self

    def set_sheen_direction(self, direction, family=True):
        """Set the stored sheen direction, including on family members by default."""
        from _manim_semantic_handles import _set_sheen_direction
        return _set_sheen_direction(self, direction, family)

    def rotate_sheen_direction(self, angle, axis=_base.OUT, family=True):
        """Rotate the stored direction by angle in radians around axis."""
        from _manim_semantic_handles import _rotate_sheen_direction
        return _rotate_sheen_direction(self, angle, axis, family)

    def set_sheen(self, factor, direction=None, family=True):
        """Set the optional sheen direction. Only a factor of zero is supported."""
        from _manim_semantic_handles import _set_sheen
        return _set_sheen(self, factor, direction, family)

    def match_style(self, vmobject, family=True):
        """Copy supported paint properties from vmobject, including corresponding family
        styles by default.
        """
        from _manim_semantic_handles import _match_style
        return _match_style(self, vmobject, family)

    def copy(self) -> VMobject:
        """Return an independently editable copy of this vector mobject."""
        from _manim_semantic_handles import _copy_mobject
        return _copy_mobject(self)

    def set_color(self, color: object, family: bool = True) -> VMobject:
        """Update vector fill and stroke color. By default apply the change to the family."""
        from _manim_updaters import _canonical_vmobject_set_color
        return _canonical_vmobject_set_color(self, color, family=family)

    def set_fill(self, color: object = None, opacity: float | None = None, family: bool = True) -> VMobject:
        """Update vector fill color or opacity. With family=True, include supported descendants."""
        from _manim_updaters import _canonical_vmobject_set_fill
        return _canonical_vmobject_set_fill(self, color=color, opacity=opacity, family=family)

    def set_stroke(
        self,
        color: object = None,
        width: float | None = None,
        opacity: float | None = None,
        background: bool = False,
        family: bool = True,
    ) -> VMobject:
        """Update stroke color, width, or opacity. Set background=True to edit the background
        stroke.
        """
        if background:
            from _manim_semantic_handles import _set_background_stroke
            return _set_background_stroke(self, color, width, opacity, family)
        from _manim_updaters import _canonical_vmobject_set_stroke
        return _canonical_vmobject_set_stroke(self, color=color, width=width, opacity=opacity, family=family)

    def set_opacity(self, opacity: float, family: bool = True) -> VMobject:
        """Set fill and stroke opacity together. By default include family members."""
        from _manim_updaters import _canonical_vmobject_set_opacity
        return _canonical_vmobject_set_opacity(self, opacity, family=family)

    def get_fill_opacity(self) -> float:
        """Return the fill opacity, with 0 transparent and 1 opaque."""
        from _manim_semantic_handles import _get_fill_opacity
        return _get_fill_opacity(self)

    def get_stroke_opacity(self, background=False) -> float:
        """Return the primary or background stroke opacity."""
        if background:
            return float(self.get_stroke_opacities(background=True)[0])
        from _manim_semantic_handles import _get_stroke_opacity
        return _get_stroke_opacity(self)


    def point_from_proportion(self, alpha: float) -> _base.Vec2:
        """Evaluate the vector path at a normalized distance along it."""
        from _manim_path_queries import point_from_proportion
        return point_from_proportion(self, alpha)

    def proportion_from_point(self, point: object) -> float:
        """Query the normalized path position of a point on this vector's geometry."""
        from _manim_path_queries import _reject_staged_custom_stride_query
        _reject_staged_custom_stride_query(self)
        self.throw_error_if_no_points()
        from _manim_path_queries import proportion_from_point
        return proportion_from_point(self, point)

    def get_last_point(self) -> _base.Vec2:
        """Return the last point in the path data."""
        from _manim_path_queries import last_point
        return last_point(self)

    def has_new_path_started(self) -> bool:
        """Return whether the stored points end with a new subpath anchor."""
        from _manim_path_queries import has_new_path_started
        return has_new_path_started(self)

    def get_arc_length(self, sample_points_per_curve: int | None = None) -> float:
        """Estimate total path length. Supply sample_points_per_curve to change the sampling
        density.
        """
        from _manim_path_queries import arc_length
        return arc_length(self, sample_points_per_curve)


class VectorizedPoint(VMobject):
    """Invisible one-point VMobject with Manim's artificial layout extent."""

    def __init__(
        self,
        location=_base.ORIGIN,
        color=_base.BLACK,
        fill_opacity=0,
        stroke_width=0,
        artificial_width=0.01,
        artificial_height=0.01,
        **kwargs,
    ) -> None:
        """Create a point placeholder at location, with transparent fill and separate layout
        width and height by default.
        """
        self.artificial_width = artificial_width
        self.artificial_height = artificial_height
        super().__init__(
            color=color,
            fill_opacity=fill_opacity,
            stroke_width=stroke_width,
            **kwargs,
        )
        self.set_points([location])

    @VMobject.width.getter
    def width(self) -> float:
        """The artificial width used for layout."""
        return self.artificial_width

    @VMobject.height.getter
    def height(self) -> float:
        """The artificial height used for layout."""
        return self.artificial_height

    def get_location(self):
        """Return the stored point's location."""
        return self.get_start()

    def set_location(self, new_loc):
        """Move the single stored point to new_loc."""
        self.set_points([new_loc])
        return self


class Circle(VMobject):
    """A planar circle with a radius in scene units."""
    def __init__(
        self,
        radius: float = 1.0,
        *,
        color: _base.Color | None = None,
        **kwargs: Any,
    ) -> None:
        """Create a circle centered at the origin with the requested radius and optional color."""
        from _manim_semantic_handles import _circle_init
        _circle_init(self, radius, color=color, **kwargs)

    def surround(
        self,
        mobject: _base.Mobject,
        dim_to_match: int = 0,
        stretch: bool = False,
        buffer_factor: float = 1.2,
    ) -> Circle:
        """Center the circle on a target, then size it to surround the target with a
        multiplicative buffer.
        """
        from _manim_semantic_handles import _circle_surround
        return _circle_surround(self, mobject, dim_to_match, stretch, buffer_factor)


class Rectangle(VMobject):
    """A planar, axis-aligned rectangle defined by width and height."""
    def __init__(
        self,
        width: float = 4.0,
        height: float = 2.0,
        *,
        color: _base.Color | None = None,
        **kwargs: Any,
    ) -> None:
        """Create a rectangle centered at the origin, sized in scene units."""
        from _manim_semantic_handles import _rectangle_init
        _rectangle_init(self, width, height, color=color, **kwargs)


class ScreenRectangle(Rectangle):
    """Manim screen call shape over shared rectangle geometry and bounds."""

    def __init__(
        self, aspect_ratio: float = 16.0 / 9.0, height: float = 4, **kwargs: Any
    ) -> None:
        """Create a rectangle with the given height and width-to-height ratio."""
        super().__init__(width=aspect_ratio * height, height=height, **kwargs)

    @property
    def aspect_ratio(self) -> float:
        """The current bounding width divided by height."""
        return self.width / self.height

    @aspect_ratio.setter
    def aspect_ratio(self, value: float) -> None:
        """Stretch the width to set the ratio at the current height."""
        self.stretch_to_fit_width(value * self.height)


class Square(Rectangle):
    """A rectangle with equal initial width and height."""
    def __init__(
        self,
        side_length: float = 2.0,
        *,
        color: _base.Color | None = None,
        **kwargs: Any,
    ) -> None:
        """Create a square with side_length in scene units."""
        from _manim_semantic_handles import _square_init
        _square_init(self, side_length, color=color, **kwargs)


class Line(VMobject):
    """A straight vector segment between two scene points."""
    def __init__(
        self,
        start: object = None,
        end: object = None,
        *,
        color: _base.Color | None = None,
        **kwargs: Any,
    ) -> None:
        """Create a line between the supplied endpoints with optional color and path options."""
        from _manim_semantic_handles import _line_init
        _line_init(self, start, end, color=color, **kwargs)

    def get_start(self) -> _base.Vec2:
        """Return the line's current start point in scene coordinates."""
        from _manim_geometry import _line_get_start
        return _line_get_start(self)

    def get_end(self) -> _base.Vec2:
        """Return the line's current endpoint in scene coordinates."""
        from _manim_geometry import _line_get_end
        return _line_get_end(self)


class Path(VMobject):
    """A vector mobject built from a VectorPath command sequence."""
    def __init__(
        self,
        path: _base.VectorPath,
        *,
        color: _base.Color | None = None,
        **kwargs: Any,
    ) -> None:
        """Construct a styled mobject from the supplied path commands."""
        from _manim_semantic_handles import _path_init
        _path_init(self, path, color=color, **kwargs)


def _leaf_mobjects(value: object) -> list[Mobject]:
    if _is_shared_family(value):
        leaves: list[Mobject] = []
        for member in value.submobjects:
            leaves.extend(_leaf_mobjects(member))
        return leaves
    if isinstance(value, Mobject):
        return [value]
    raise TypeError("expected a Mobject or Group")


def _is_shared_family(value: object) -> bool:
    from _manim_semantic_handles import _is_shared_family as is_shared_family
    return is_shared_family(value)


def _rotation_angle_2d(angle: float, axis: object = OUT) -> float:
    try:
        if len(axis) != 3:  # type: ignore[arg-type]
            raise TypeError
        x = float(axis[0])  # type: ignore[index]
        y = float(axis[1])  # type: ignore[index]
        z = float(axis[2])  # type: ignore[index]
    except (TypeError, ValueError, IndexError) as error:
        raise TypeError("rotation axis must be a three-component vector") from error
    if not all(math.isfinite(value) for value in (x, y, z)):
        raise ValueError("rotation axis must be finite")
    if not math.isclose(x, 0.0, abs_tol=1e-12) or not math.isclose(y, 0.0, abs_tol=1e-12):
        raise NotImplementedError("2D authoring supports rotation about the z axis only")
    if math.isclose(z, 0.0, abs_tol=1e-12):
        raise ValueError("rotation axis must be non-zero")
    value = float(angle)
    if not math.isfinite(value):
        raise ValueError("rotation angle must be finite")
    return -value if z < 0.0 else value


def _set_group_metadata(group, name, value):
    # Non-vector Group inherits Manim's deprecated arbitrary-attribute setters.
    # These attributes have no paint or runtime meaning.
    import warnings
    warnings.warn(
        "This method is not guaranteed to stay around. Please prefer "
        "setting the attribute normally or with Mobject.set().",
        DeprecationWarning,
        stacklevel=3,
    )
    setattr(group, name, value)
    return group


class _FamilyMethods:
    """Python identities and ergonomics over a shared Rust semantic family."""

    def set_color_by_gradient(self, *colors):
        from _manim_semantic_handles import _set_color_by_gradient
        return _set_color_by_gradient(self, *colors)

    set_submobject_colors_by_gradient = set_color_by_gradient

    def set_style(
        self,
        fill_color=None,
        fill_opacity=None,
        stroke_color=None,
        stroke_width=None,
        stroke_opacity=None,
        background_stroke_color=None,
        background_stroke_width=None,
        background_stroke_opacity=None,
        sheen_factor=None,
        sheen_direction=None,
        background_image=None,
        family=True,
    ):
        from _manim_semantic_handles import _set_style
        return _set_style(self, fill_color, fill_opacity, stroke_color,
                          stroke_width, stroke_opacity, background_stroke_color,
                          background_stroke_width, background_stroke_opacity,
                          sheen_factor, sheen_direction, background_image, family)

    def match_style(self, vmobject, family=True):
        from _manim_semantic_handles import _match_style
        return _match_style(self, vmobject, family)

    def __init__(self, *mobjects: object, z_index: float = 0, color=_base.WHITE) -> None:
        from _manim_semantic_handles import _group_init
        _group_init(self, *mobjects, z_index=z_index, color=color)

    @property
    def submobjects(self) -> list[object]:
        """Ordered shared membership snapshot; edit membership with add/remove."""
        from _manim_semantic_handles import _group_members
        return _group_members(self)

    @submobjects.setter
    def submobjects(self, members):
        from _manim_semantic_handles import _replace_submobjects
        _replace_submobjects(self, members)

    @property
    def id(self) -> int:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.id.fget(self)
        raise AttributeError("Group has no single runtime object id in Noon")

    @property
    def geometry(self) -> dict[str, Any]:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.geometry.fget(self)
        raise AttributeError("Group has no single runtime geometry in Noon")

    @property
    def transform(self) -> dict[str, Any]:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.transform.fget(self)
        raise AttributeError("Group has no single runtime transform in Noon")

    @property
    def style(self) -> dict[str, Any]:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.style.fget(self)
        raise AttributeError("Group has no single runtime style in Noon")

    def __iter__(self) -> Iterator[object]:
        from _manim_semantic_handles import _group_iter
        return _group_iter(self)

    def __len__(self) -> int:
        from _manim_semantic_handles import _group_length
        return _group_length(self)

    def split(self):
        from _manim_semantic_handles import _group_split
        return _group_split(self)

    def __getitem__(self, index: int | slice) -> object:
        if isinstance(index, slice):
            from _manim_semantic_handles import _group_slice
            return _group_slice(self, index)
        from _manim_semantic_handles import _group_indexed_member
        return _group_indexed_member(self, index)

    def insert(self, index: int, mobject: Mobject) -> Self:
        from _manim_semantic_handles import _group_insert
        return _group_insert(self, index, mobject)

    def add(self, *mobjects: object) -> Group:
        from _manim_semantic_handles import _group_add
        return _group_add(self, *mobjects)

    def add_to_back(self, *mobjects: object) -> Group:
        from _manim_semantic_handles import _group_add_to_back
        return _group_add_to_back(self, *mobjects)

    def add_n_more_submobjects(self, n: int) -> Self | None:
        from _manim_semantic_handles import _group_add_n_more_submobjects
        return _group_add_n_more_submobjects(self, n)

    def invert(self, recursive: bool = False) -> Self:
        from _manim_semantic_handles import _group_invert
        return _group_invert(self, recursive)

    def sort(
        self,
        point_to_num_func: Callable[[Point3DLike], float] = lambda point: point[0],
        submob_func: Callable[[Mobject], Any] | None = None,
    ) -> Self:
        from _manim_semantic_handles import _group_sort
        return _group_sort(self, point_to_num_func, submob_func)

    def shuffle(self, recursive: bool = False) -> Self:
        from _manim_semantic_handles import _group_shuffle
        return _group_shuffle(self, recursive)

    def remove(self, *mobjects: object) -> Group:
        from _manim_semantic_handles import _group_remove
        return _group_remove(self, *mobjects)

    def copy(self) -> Group:
        from _manim_semantic_handles import _group_copy
        return _group_copy(self)

    def get_center(self) -> Any:
        return _base._semantic_operations()._get_center(self)

    def shift(self, direction: object) -> Group:
        return _base._semantic_operations()._group_shift(self, direction)

    def move_to(
        self,
        point_or_mobject: object,
        aligned_edge: object = _base.ORIGIN,
        coor_mask: object = (1.0, 1.0, 1.0),
    ) -> Group:
        return _base._semantic_operations()._group_move_to(self, point_or_mobject, aligned_edge, coor_mask)

    def center(self) -> Group:
        return self.move_to(_base.ORIGIN)

    def set_x(self, x: float, direction: object = _base.ORIGIN) -> Group:
        return self.set_coord(x, 0, direction)

    def set_y(self, y: float, direction: object = _base.ORIGIN) -> Group:
        return self.set_coord(y, 1, direction)

    def scale(self, factor: float | tuple[float, float], *, about_point=None, about_edge=None) -> Group:
        from _manim_semantic_handles import _group_scale
        return _group_scale(self, factor, about_point=about_point, about_edge=about_edge)

    def flip(self, axis=_base.UP, *, about_point=None, about_edge=None):
        return _base._semantic_operations()._flip(self, axis, about_point=about_point, about_edge=about_edge)

    def rotate_about_origin(self, angle, axis=OUT, **kwargs):
        return self.rotate(angle, axis=axis, about_point=_base.ORIGIN, **kwargs)

    def rotate(
        self,
        angle: float,
        axis: object = OUT,
        *,
        about_point: object | None = None,
        about_edge: object | None = None,
        **kwargs: Any,
    ) -> Group:
        from _manim_semantic_handles import _group_rotate
        return _group_rotate(self, angle, axis, about_point=about_point, about_edge=about_edge, **kwargs)

    def set_color(self, color: object, family: bool = True) -> Group:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.set_color(self, color)
        from _manim_semantic_handles import _group_set_color
        return _group_set_color(self, color, family=family)

    def set_fill(self, value: Any) -> Group:
        return _set_group_metadata(self, "fill", value)

    def set_stroke(self, value: Any, width=None, opacity=None, family=True) -> Group:
        from _noon_paints import SketchStroke

        if isinstance(value, SketchStroke):
            from _manim_semantic_handles import _set_sketch_stroke
            return _set_sketch_stroke(self, value, width, opacity, family)
        if width is not None or opacity is not None or not family:
            raise TypeError("Group.set_stroke style options require a SketchStroke")
        return _set_group_metadata(self, "stroke", value)

    def set_opacity(self, value: Any) -> Group:
        return _set_group_metadata(self, "opacity", value)

    def fade(self, darkness: float = 0.5, family: bool = True) -> Group:
        return _base.Mobject.fade(self, darkness, family)

    def next_to(
        self,
        mobject_or_point: object,
        direction: object = _base.RIGHT,
        buff: float = _base.DEFAULT_MOBJECT_TO_MOBJECT_BUFFER,
        aligned_edge: object = _base.ORIGIN,
        submobject_to_align: object | None = None,
        index_of_submobject_to_align: int | None = None,
        coor_mask: object = (1.0, 1.0, 1.0),
    ) -> _base.Mobject | Group:
        return _base._semantic_operations()._next_to(self, mobject_or_point, direction, buff, aligned_edge, submobject_to_align, index_of_submobject_to_align, coor_mask)

    def align_to(self, mobject_or_point: object, direction: object = _base.ORIGIN) -> Group:
        if not _is_shared_family(self):
            return _base.Mobject.align_to(self, mobject_or_point, direction)
        return _base._semantic_operations()._group_align_to(self, mobject_or_point, direction)

    def to_edge(
        self,
        edge: object = None,
        buff: float = _base.DEFAULT_MOBJECT_TO_EDGE_BUFFER,
    ) -> Group:
        return self._align_on_frame(_base._as_vec2(_base.LEFT if edge is None else edge), float(buff))

    def to_corner(
        self,
        corner: object = None,
        buff: float = _base.DEFAULT_MOBJECT_TO_EDGE_BUFFER,
    ) -> Group:
        return self._align_on_frame(_base._as_vec2(_base.DL if corner is None else corner), float(buff))

    def _align_on_frame(self, direction: _base.Vec2, buff: float) -> Group:
        return _base._semantic_operations()._group_align_on_frame(self, direction, buff)


    def arrange(
        self,
        direction: object = _base.RIGHT,
        buff: float = _base.DEFAULT_MOBJECT_TO_MOBJECT_BUFFER,
        center: bool = True,
        **kwargs: Any,
    ) -> Group:
        return _base._semantic_operations()._group_arrange(self, direction, buff, center, **kwargs)

    def arrange_submobjects(self, *args: Any, **kwargs: Any) -> Self:
        return self.arrange(*args, **kwargs)

    def arrange_in_grid(
        self, rows: int | None = None, cols: int | None = None,
        buff: float | tuple[float, float] = _base.MED_SMALL_BUFF,
        cell_alignment: object = _base.ORIGIN, row_alignments: str | None = None,
        col_alignments: str | None = None, row_heights=None, col_widths=None,
        flow_order: str = "rd",
    ) -> Group:
        from _manim_semantic_handles import _group_arrange_in_grid
        return _group_arrange_in_grid(self, rows, cols, buff, cell_alignment,
            row_alignments, col_alignments, row_heights, col_widths, flow_order)

    @property
    def animate(self):
        from _manim_animate import _AlignedGroupAnimationBuilder
        return _AlignedGroupAnimationBuilder(self)

    def _copy_for_animate_target(self) -> Group:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject._copy_for_animate_target(self)
        return _base._semantic_operations()._group_copy(self)

    def __deepcopy__(self, memo):
        return deepcopy_semantic_wrapper(self, memo)

    def get_color(self) -> _base.Color:
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.get_color(self)
        from _manim_geometry import _group_get_color
        return _group_get_color(self)


def _with_family_methods(cls):
    """Share wrapper ergonomics while preserving the public Manim class bases."""
    for name, value in vars(_FamilyMethods).items():
        if name not in vars(cls) and (
            callable(value) or isinstance(value, (property, staticmethod, classmethod))
        ):
            setattr(cls, name, value)
    return cls


@_with_family_methods
class Group(Mobject):
    """Manim base-Mobject family with shared Rust membership."""

    def set_points(self, value):
        """Replace the group's own points through a deprecated compatibility method."""
        import warnings
        warnings.warn(
            "This method is not guaranteed to stay around. Please prefer "
            "setting the attribute normally or with Mobject.set().",
            DeprecationWarning,
            stacklevel=2,
        )
        from _manim_path_editing import set_points
        return set_points(self, value)


@_with_family_methods
class VGroup(VMobject):
    # Vector paint overrides the generic family wrapper methods installed below.
    """An ordered family of vector mobjects that can be arranged, styled, or animated together."""
    match_style = VMobject.match_style
    set_style = VMobject.set_style

    def __init__(self, *mobjects, z_index=0, color=_base.WHITE, shade_in_3d=False,
                 stroke=None, stroke_width=None):
        """Create an ordered vector family from its initial members and optional group style."""
        from _manim_semantic_handles import _as_sketch_stroke

        stroke = _as_sketch_stroke(stroke)
        if stroke is None and stroke_width is not None:
            raise TypeError("VGroup stroke_width requires a SketchStroke")
        if shade_in_3d is not False:
            raise NotImplementedError("3D-shaded vector rendering is not supported")
        _FamilyMethods.__init__(self, *mobjects, z_index=z_index, color=color)
        if stroke is not None:
            self.set_stroke(stroke, stroke_width)

    def get_point_mobject(self, center=None):
        """Return a point placeholder with the group's style, centered on its bounds by default."""
        if center is None:
            center = self.get_center()
        point = VectorizedPoint(center)
        point.match_style(self, family=False)
        return point

    def get_fill_opacity(self):
        """Return the group's current fill opacity."""
        from _manim_semantic_handles import _get_fill_opacity
        return _get_fill_opacity(self)

    def set_fill(
        self,
        color: object = None,
        opacity: float | None = None,
        family: bool = True,
    ) -> VGroup:
        """Update vector fill, including supported family members by default."""
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.set_fill(self, color, opacity)
        from _manim_semantic_handles import _group_set_fill
        return _group_set_fill(self, color, opacity, family)

    def set_stroke(self, color: object = None, width: float | None = None,
                   opacity: float | None = None, background: bool = False,
                   family: bool = True) -> VGroup:
        """Update the group's primary or background stroke, with optional family propagation."""
        if background:
            from _manim_semantic_handles import _set_background_stroke
            return _set_background_stroke(self, color, width, opacity, family)
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.set_stroke(self, color, width, opacity)
        from _manim_semantic_handles import _group_set_stroke
        return _group_set_stroke(self, color, width, opacity, family)

    def set_opacity(self, opacity: float, family: bool = True) -> VGroup:
        """Set group opacity and, by default, propagate it through the supported family."""
        if not _is_shared_family(self) and getattr(self, "_semantic_handle", None) is not None:
            return _base.Mobject.set_opacity(self, opacity)
        from _manim_semantic_handles import _group_set_opacity
        return _group_set_opacity(self, opacity, family)

    def make_smooth(self):
        """Switch the group's vector paths to smooth anchor mode."""
        return self.change_anchor_mode("smooth")

    def make_jagged(self):
        """Switch the group's vector paths to jagged anchor mode."""
        return self.change_anchor_mode("jagged")

    def change_anchor_mode(self, mode):
        """Rebuild handles for the group's vector paths in the selected anchor mode."""
        from _manim_path_editing import change_anchor_mode
        return change_anchor_mode(self, mode)


class CurvesAsSubmobjects(VGroup):
    """Expose each shared-Rust cubic path segment as a styled VMobject child."""

    def __init__(self, vmobject: VMobject, **kwargs: Any) -> None:
        """Make a group with one independently editable, style-matched vector mobject per
        source curve.
        """
        super().__init__(**kwargs)
        for curve in vmobject.get_cubic_bezier_tuples():
            part = VMobject()
            part.set_points(curve)
            part.match_style(vmobject)
            self.add(part)

    def point_from_proportion(self, alpha: float) -> _base.Vec2:
        """Query this piecewise family by cumulative shared-Rust arc length."""
        if alpha < 0 or alpha > 1:
            raise ValueError(f"Alpha {alpha} not between 0 and 1.")

        if len(self.submobjects) == 0:
            raise Exception(
                "Cannot call CurvesAsSubmobjects. point_from_proportion for a "
                "CurvesAsSubmobject with no submobjects"
            )
        parts = [part for part in self.submobjects if part.get_num_points() > 0]
        if not parts:
            raise Exception(
                "Cannot call CurvesAsSubmobjects. point_from_proportion for a "
                "CurvesAsSubmobject whose submobjects have no points"
            )
        if alpha == 1:
            return parts[-1].point_from_proportion(1)

        lengths = [part.get_arc_length() for part in parts]
        target_length = alpha * sum(lengths)
        current_length = 0.0
        for part, length in zip(parts, lengths):
            if current_length + length >= target_length:
                residue = (target_length - current_length) / length
                return part.point_from_proportion(residue)
            current_length += length


class VDict(VGroup, VMobject):
    """A shared-family vector group with Manim's key-to-mobject access."""

    def __init__(
        self,
        mapping_or_iterable: Mapping[Hashable, VMobject]
        | Iterable[tuple[Hashable, VMobject]] = {},
        show_keys: bool = False,
        **kwargs: Any,
    ) -> None:
        """Build a vector family keyed by a mapping or iterable of pairs. Rendering keys with
        show_keys is unsupported.
        """
        if show_keys:
            raise NotImplementedError(
                "VDict show_keys requires adding text submobjects to geometry objects"
            )
        super().__init__(**kwargs)
        self.show_keys = show_keys
        self.submob_dict: dict[Hashable, VMobject] = {}
        self.add(mapping_or_iterable)

    def __repr__(self) -> str:
        return f"{self.__class__.__name__}({self.submob_dict!r})"

    def add(
        self,
        mapping_or_iterable: Mapping[Hashable, VMobject]
        | Iterable[tuple[Hashable, VMobject]],
    ) -> Self:
        """Add or replace entries from a mapping or sequence of key-value pairs."""
        for key, value in dict(mapping_or_iterable).items():
            self.add_key_value_pair(key, value)
        return self

    def remove(self, key: Hashable) -> Self:
        """Remove the keyed vector member. An absent key raises KeyError."""
        if key not in self.submob_dict:
            raise KeyError(f"The given key '{key!s}' is not present in the VDict")
        super().remove(self.submob_dict[key])
        del self.submob_dict[key]
        return self

    def __getitem__(self, key: Hashable) -> VMobject:
        return self.submob_dict[key]

    def __setitem__(self, key: Hashable, value: VMobject) -> None:
        if key in self.submob_dict:
            self.remove(key)
        self.add([(key, value)])

    def __delitem__(self, key: Hashable) -> None:
        # Manim deliberately removes only the key here; its family member remains.
        del self.submob_dict[key]

    def __contains__(self, key: object) -> bool:
        return key in self.submob_dict

    def get_all_submobjects(self):
        """Return a live view of the dictionary's vector values."""
        return self.submob_dict.values()

    def add_key_value_pair(self, key: Hashable, value: VMobject) -> Self:
        """Add or replace one vector member under key."""
        if not isinstance(value, (VMobject, VGroup)):
            raise TypeError(
                f"VDict values must be VMobjects, got {type(value).__name__}"
            )
        if self.show_keys:
            raise NotImplementedError(
                "VDict show_keys requires adding text submobjects to geometry objects"
            )
        self.submob_dict[key] = value
        super().add(value)
        return self


def _mobject_generate_target(self: Mobject, use_deepcopy: bool = False) -> Mobject:
    """Capture a detached target through the shared Rust target editor."""
    del use_deepcopy
    previous = getattr(self, "target", None)
    # A target must not recursively clone the previously generated target chain.
    # Preserve the wrapper's previous target if shared capture is rejected.
    self.target = None
    try:
        target = self._copy_for_animate_target()
    except BaseException:
        self.target = previous
        raise
    self.target = target
    return target


def _mobject_save_state(self: Mobject) -> Mobject:
    if hasattr(self, "saved_state"):
        self.saved_state = None
    self.saved_state = self.copy()
    return self


def _mobject_restore(self: Mobject) -> Mobject:
    if not hasattr(self, "saved_state") or self.saved_state is None:
        raise Exception("Trying to restore without having saved")
    return self.become(self.saved_state)


class MoveToTarget:
    """Manim target-editor request over the ordinary shared Transform path."""

    def __new__(cls, mobject: object, **kwargs: Any):
        """Create a transform to the editable target from generate_target. A mobject without
        a target raises ValueError.
        """
        if not isinstance(mobject, Mobject):
            raise TypeError("MoveToTarget target must be a Mobject")
        if not hasattr(mobject, "target"):
            raise ValueError("MoveToTarget called on mobject without attribute 'target'")
        target = mobject.target
        if not isinstance(target, Mobject):
            raise TypeError("MoveToTarget target state must be a Mobject")
        return _base.Transform(mobject, target, **kwargs)


class Restore:
    """Animate to the saved shared-semantic snapshot with ordinary Transform."""

    def __new__(cls, mobject: object, **kwargs: Any):
        """Create a transform to a previously saved mobject state. Call save_state before
        constructing it.
        """
        if not isinstance(mobject, Mobject):
            raise TypeError("Restore target must be a Mobject")
        target = getattr(mobject, "saved_state", None)
        if not isinstance(target, Mobject):
            raise Exception("Trying to restore without having saved")
        return _base.Transform(mobject, target, **kwargs)


_FAMILY_COPY_METADATA = object()


def deepcopy_semantic_wrapper(self, memo):
    """Participate in a metadata preparation pass without copying engine handles."""
    allocate = memo.get(_FAMILY_COPY_METADATA)
    if allocate is not None:
        return allocate(self)
    clone = self.copy()
    memo[id(self)] = clone
    return clone


def prepare_family_wrapper_copy(source: Group, excluded_fields):
    """Prepare wrapper metadata, including saved-state references, before commit.

    No constructors or semantic operations run here. Rust copies all referenced
    nodes in one transaction after the fallible host metadata pass has completed.
    """
    pairs = []
    family_members = []
    memo = {}

    def allocate(value):
        existing = memo.get(id(value))
        if existing is not None:
            return existing
        clone = object.__new__(type(value))
        memo[id(value)] = clone
        pairs.append((value, clone))
        # Only wrapper identities/metadata are traversed. Rust supplies the
        # children and copies their canonical graph once, including aliases.
        if _is_shared_family(value) or getattr(value, "_semantic_member_wrappers", None):
            family_members.append((clone, [allocate(member) for member in value.submobjects]))
        return clone

    memo[_FAMILY_COPY_METADATA] = allocate
    root = allocate(source)
    # Deepcopy can discover saved states or wrappers nested in arbitrary metadata
    # containers. Their hooks enqueue metadata work instead of touching Rust.
    index = 0
    while index < len(pairs):
        original, clone = pairs[index]
        index += 1
        excluded = excluded_fields(original)
        copy_wrapper_attributes(original, clone, memo, excluded | {"submobjects"})
    return root, pairs, family_members


def copy_wrapper_attributes(source, target, memo=None, excluded=()):
    """Copy host-language attributes using an optional family identity memo."""
    for name, value in source.__dict__.items():
        if name not in excluded:
            setattr(target, name, copy.deepcopy(value, memo))
