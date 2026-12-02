"""ManimCE v0.21 geometry/source-compatibility breadth over Noon primitives.

Geometry wrappers delegate to shared Rust semantic handles. Text is provided by
the shared text-resource wrappers; this module never substitutes vector geometry
for unsupported glyph rendering.
"""

from __future__ import annotations

from _noon_errors import engine_call

from typing import Any

import noon as _base
import _manim_compat as _compat
from _manim_polygon import RegularPolygon

DEFAULT_DOT_RADIUS = 0.08
PURE_YELLOW = _base.color_from_hex("#FFFF00")


class CubicBezier(_compat.Path):
    """One planar cubic curve over the shared Rust path constructor."""

    def __init__(self, start_anchor: Point3DLike, start_handle: Point3DLike,
                 end_handle: Point3DLike, end_anchor: Point3DLike, **kwargs: Any) -> None:
        """Construct a cubic vector curve from two anchors and two control points."""
        points = [_base._as_vec2(value) for value in
                  (start_anchor, start_handle, end_handle, end_anchor)]
        coordinates = [(point.x, point.y) for point in points]
        path = _base.VectorPath().move_to(coordinates[0]).cubic_to(*coordinates[1:])
        super().__init__(path, **kwargs)


class Dot(_compat.Circle):
    """Manim-compatible small filled circle."""

    def __init__(
        self,
        point: object = _base.ORIGIN,
        radius: float = DEFAULT_DOT_RADIUS,
        stroke_width: float | None = None,
        fill_opacity: float = 1.0,
        color: _base.Color = _base.WHITE,
        **kwargs: Any,
    ) -> None:
        """Place a filled circular marker at point, with radius in scene units."""
        from _manim_shared_geometry import _dot_init
        _dot_init(self, point, radius, stroke_width, fill_opacity, color, **kwargs)


class AnnotationDot(Dot):
    """Manim annotation defaults over shared Dot geometry and paint."""

    def __init__(
        self,
        radius: float = DEFAULT_DOT_RADIUS * 1.3,
        stroke_width: float = 5,
        stroke_color: _base.Color = _base.WHITE,
        fill_color: _base.Color = _base.BLUE,
        **kwargs: Any,
    ) -> None:
        """Create a larger dot with a contrasting outline for annotating a point."""
        super().__init__(radius=radius, stroke_width=stroke_width,
                         stroke_color=stroke_color, fill_color=fill_color, **kwargs)


class Ellipse(_compat.Circle):
    """Manim-compatible ellipse backed by the shared Rust constructor."""

    def __init__(self, width: float = 2.0, height: float = 1.0, **kwargs: Any) -> None:
        """Create an origin-centered ellipse with width and height in scene units."""
        from _manim_shared_geometry import _ellipse_init
        _ellipse_init(self, width, height, **kwargs)


class Triangle(RegularPolygon):
    """Manim-compatible equilateral ``Triangle`` with RegularPolygon defaults."""

    def __init__(self, **kwargs: Any) -> None:
        """Create an equilateral triangle using the regular polygon options."""
        super().__init__(n=3, **kwargs)


class TangentLine(_compat.Line):
    """Line tangent to a retained VMobject using shared Rust path sampling."""

    def __init__(
        self,
        vmob: _compat.VMobject,
        alpha: float,
        length: float = 1.0,
        d_alpha: float = 1.0e-6,
        **kwargs: Any,
    ) -> None:
        """Approximate the tangent to a vector path at alpha using a nearby sample interval
        d_alpha.
        """
        import _manim_semantic_handles as shared

        if not isinstance(vmob, _compat.VMobject):
            raise TypeError("TangentLine requires a VMobject source")
        source = shared._handle_for(vmob)
        if source is None:
            raise NotImplementedError(
                "TangentLine requires a current shared Rust path handle"
            )

        alpha_value = _base._ir._finite_number("alpha", alpha)
        length_value = _base._ir._finite_number("length", length)
        d_alpha_value = _base._ir._finite_number("d_alpha", d_alpha)
        context = shared._path_authoring_context(vmob)
        args = (alpha_value, length_value, d_alpha_value)
        if context is None:
            options = engine_call(source.tangentLineOptions, *args, operation="TangentLine")
        else:
            options = engine_call(context.prepareTangentLine, source, *args, operation="TangentLine")
        values = dict(kwargs)
        color = values.pop("color", None)
        try:
            shared._apply_shared_constructor_options(options, values, color=color)
        except BaseException:
            options.free()
            raise
        shared._attach_geometry_options(self, options, "TangentLine", context=context)
        self.length = length_value
        self.d_alpha = d_alpha_value


def _line_get_start(self: _compat.Line) -> _base.Vec2:
    import _manim_semantic_handles as shared

    observed = shared._manim_line_endpoints_observation(self)
    if observed is not None:
        return _base.Vec2(float(observed.startX), float(observed.startY))
    raise RuntimeError("Mobject observation requires the shared Rust authoring host")


def _line_get_end(self: _compat.Line) -> _base.Vec2:
    import _manim_semantic_handles as shared

    observed = shared._manim_line_endpoints_observation(self)
    if observed is not None:
        return _base.Vec2(float(observed.endX), float(observed.endY))
    raise RuntimeError("Mobject observation requires the shared Rust authoring host")


def _mobject_get_color(self: _base.Mobject) -> _base.Color:
    import _manim_semantic_handles as shared

    observed = shared._manim_color_observation(self)
    if observed is not None:
        return _base.Color(
            float(observed.red),
            float(observed.green),
            float(observed.blue),
            float(observed.alpha),
        )
    raise RuntimeError("Mobject observation requires the shared Rust authoring host")


def _group_get_color(self: _compat.Group) -> _base.Color:
    handle = getattr(self, "_semantic_family_handle", None)
    if handle is None:
        raise RuntimeError("Group observation requires the shared Rust authoring host")
    observed = engine_call(handle.manimColor)
    return _base.Color(float(observed.red), float(observed.green), float(observed.blue), float(observed.alpha))


def _public_bound_method_name(source: object, method: object) -> str:
    """Recover the public attribute name for a bound compatibility method.

    Compatibility helpers are often installed onto public methods after definition,
    so ``method.__name__`` can expose an internal helper name such as
    ``_vmobject_set_color``. ApplyMethod needs the public name to invoke the same
    operation on its detached target copy.
    """

    implementation = getattr(method, "__func__", None)
    if implementation is not None:
        for owner in type(source).__mro__:
            for candidate, attribute in owner.__dict__.items():
                if not candidate.startswith("_") and attribute is implementation:
                    return candidate

    name = getattr(method, "__name__", None)
    if not isinstance(name, str):
        raise TypeError("ApplyMethod requires a bound Mobject/Group method")
    return name


class ApplyMethod:
    """Manim ApplyMethod adapter over Noon's existing target-state animation builder."""

    def __new__(cls, method: object, *args: Any, **kwargs: Any):
        """Build an animation from a supported bound mobject or group method and its arguments."""
        source = getattr(method, "__self__", None)
        if not isinstance(source, (_base.Mobject, _compat.Group)):
            raise TypeError("ApplyMethod requires a bound Mobject/Group method")
        name = _public_bound_method_name(source, method)

        # Resolve the defining module lazily to avoid an import cycle.
        import _manim_animate as _animate

        builder = (
            _animate._AlignedGroupAnimationBuilder(source)
            if isinstance(source, (_compat.Group, _compat.VGroup))
            else _animate._AlignedAnimationBuilder(source)
        )
        target_method = getattr(builder.target, name)
        result = target_method(*args)
        if result is not None and result is not builder.target:
            raise TypeError("ApplyMethod target method must mutate and return self or None")
        builder.anim_args = dict(kwargs)
        builder.cannot_pass_args = True
        return builder


def match_points(self: _base.Mobject, mobject: object) -> _base.Mobject:
    if not isinstance(self, _compat.VMobject) or not isinstance(mobject, _compat.VMobject):
        raise TypeError("match_points requires vector Mobjects")
    # The canonical callback path stages the Rust-derived effective transform in
    # its ordered overlay. A callback-local target is an opaque endpoint operand
    # and therefore never allocates semantic identity in the authoring store.
    try:
        from _manim_updaters import canonical_line_match, canonical_callback_phase_active

        if (isinstance(self, _compat.Line) and isinstance(mobject, _compat.Line)
                and canonical_line_match(self, mobject)):
            return self
        if canonical_callback_phase_active():
            raise NotImplementedError("callback point matching requires the shared Line transform operation")
    except ImportError:
        pass

    source_handle = getattr(self, "_semantic_handle", None)
    target_handle = getattr(mobject, "_semantic_handle", None)
    if (
        source_handle is None
        or target_handle is None
        or not bool(getattr(self, "_semantic_handle_fresh", False))
        or not bool(getattr(mobject, "_semantic_handle_fresh", False))
        or not hasattr(source_handle, "matchPoints")
    ):
        raise NotImplementedError(
            "match_points requires opaque shared semantic vector handles"
        )
    from _manim_semantic_handles import _path_authoring_context
    context = _path_authoring_context(self, mobject)
    if context is None:
        engine_call(source_handle.matchPoints, target_handle, operation="VMobject.match_points")
    else:
        engine_call(context.matchPoints, source_handle, target_handle, operation="VMobject.match_points")
    return self
