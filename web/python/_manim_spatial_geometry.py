"""Bounded Manim-shaped constructors over Noon retained indexed meshes.

Surface uses Rust-owned cell families, checkerboard roles, strokes, and distinct
point-lit/Cairo materials. Cube and Prism use six-face Rust semantic families;
their default Cairo appearance is retained per face. Other wrappers expose
bounded mesh profiles and reject unsupported decorations and orientations.
"""
from __future__ import annotations

import math
from array import array
from operator import index as _index

import noon as _base
import _manim_compat as _compat
from _noon_spatial import Mesh3D as _Mesh3D, _WorldMobject
from _manim_compat import _as_color, _manim_stroke_width, _opacity
from _noon_errors import engine_call
from _manim_semantic_handles import (
    _as_sketch_stroke, _attach_shared_family, _attach_shared_handle,
    _group_target_context, _initialize_shared_wrapper,
    _path_authoring_context,
)

_DEFAULT_CHECKERBOARD = (_base.BLUE_D, _base.BLUE_E)
_DEFAULT_SURFACE_STROKE = _base.color_from_hex(0xBBBBBB)


def _color(value, name="fill_color"):
    color = _as_color(name, value)
    if color.alpha != 1.0:
        raise NotImplementedError("transparent mesh materials are outside the opaque indexed-mesh profile")
    return color


def _require_opaque(fill_opacity):
    if float(fill_opacity) != 1.0:
        raise NotImplementedError("indexed mesh constructors currently require opaque fills")


def _require_unshaded(shade_in_3d):
    if shade_in_3d is not False:
        raise NotImplementedError("Manim Cairo 3D shading is not emulated by this mesh profile")


def _require_no_checkerboard(checkerboard_colors):
    if checkerboard_colors is not False:
        raise NotImplementedError("Cairo per-cell checkerboard materials are unsupported")


def _grid_resolution(value, name):
    try:
        if isinstance(value, int):
            value = (_sample_count(value, name),) * 2
        else:
            value = tuple(_sample_count(part, name) for part in value)
    except TypeError as error:
        raise TypeError(f"{name} resolution requires one integer or two integer counts") from error
    if len(value) != 2:
        raise ValueError(f"{name} resolution requires two counts")
    return value


def _sample_count(value, name):
    if isinstance(value, bool):
        raise TypeError(f"{name} resolution requires integer counts")
    count = _index(value)
    if not 1 <= count <= 0xffffffff:
        raise ValueError(f"{name} resolution counts must fit the positive WASM integer range")
    return count


def _reject(options, supported):
    unknown = sorted(set(options) - set(supported))
    if unknown:
        raise TypeError(f"unsupported 3D geometry option: {unknown[0]}")


def _take_mesh(self, mesh):
    from _manim_semantic_handles import _attach_shared_handle
    _attach_shared_handle(self, mesh._semantic_handle)
    context = getattr(mesh, "_canonical_live_target_context", None)
    if context is not None:
        self._canonical_live_target_context = context


def _attach_mesh_family(self, candidate, context):
    from _noon_spatial import _create_mesh_family

    handle = (engine_call(_create_mesh_family, candidate) if context is None
              else engine_call(context.createMeshFamily, candidate))
    _initialize_shared_wrapper(self)
    _attach_shared_family(self, handle, context, _compat.VMobject)
    if context is not None:
        self._canonical_live_target_context = context


def _attach_sketch_solid(self, constructor, values, fill, stroke_width, sketch):
    from _noon_spatial import _bulk, _mesh_options

    if _mesh_options is None:
        raise RuntimeError("sketch solid construction requires the shared Rust authoring host")
    pen = sketch._color
    context = _path_authoring_context()
    candidate = engine_call(
        getattr(_mesh_options, constructor), *values,
        _bulk((fill.red, fill.green, fill.blue, fill.alpha)),
        _bulk((pen.red, pen.green, pen.blue, pen.alpha)),
        _manim_stroke_width(stroke_width), sketch._roughness, sketch._seed,
    )
    _attach_mesh_family(self, candidate, context)


def _initialize_prism_family(
    self, dimensions, fill_color, fill_opacity, stroke_width, shade_in_3d, stroke
):
    from _noon_spatial import _bulk, _mesh_options, _prism_face_family_options

    sketch = _as_sketch_stroke(stroke)
    if fill_opacity is None:
        fill_opacity = 0.75 if sketch is None else 1
    if stroke_width is None:
        stroke_width = 0 if sketch is None else _compat.MANIM_DEFAULT_STROKE_WIDTH
    if shade_in_3d is None:
        shade_in_3d = sketch is None
    if not isinstance(shade_in_3d, bool):
        raise TypeError("shade_in_3d requires a boolean")
    fill_opacity = _opacity("fill_opacity", fill_opacity)
    fill = _as_color("fill_color", fill_color)
    context = _path_authoring_context()
    if sketch is None:
        if float(stroke_width) != 0.0:
            raise NotImplementedError("mesh edge strokes are not supported")
        candidate = _prism_face_family_options(dimensions, shade_in_3d)
        try:
            engine_call(
                candidate.setFill, fill.red, fill.green, fill.blue, fill.alpha, fill_opacity,
            )
        except BaseException:
            candidate.free()
            raise
    else:
        if shade_in_3d:
            raise NotImplementedError("sketch prism edges require shade_in_3d=False")
        if _mesh_options is None:
            raise RuntimeError("sketch prism construction requires the shared Rust authoring host")
        pen = sketch._color
        candidate = engine_call(
            _mesh_options.sketchPrism, _bulk(dimensions),
            _bulk((fill.red, fill.green, fill.blue, fill.alpha)), fill_opacity,
            _bulk((pen.red, pen.green, pen.blue, pen.alpha)), _manim_stroke_width(stroke_width),
            sketch._roughness, sketch._seed,
        )
    _attach_mesh_family(self, candidate, context)


class Cube(_WorldMobject, _compat.Group):
    """Six retained faces, with optional explicit SketchStroke edges.

    The sketch profile defaults to opaque, unlit faces. Set fill_opacity=0
    for a bare wireframe.
    """
    set_opacity = _compat.VGroup.set_opacity
    set_fill = _compat.VGroup.set_fill
    set_stroke = _compat.VGroup.set_stroke

    def __init__(self, side_length=2, fill_opacity=None, fill_color=_base.BLUE,
                 stroke_width=None, shade_in_3d=None, *, stroke=None, **kwargs):
        """Build a cube with the given side length and optional face fill or sketch stroke."""
        _reject(kwargs, ())
        side_length = float(side_length)
        _initialize_prism_family(
            self, (side_length, side_length, side_length), fill_color,
            fill_opacity, stroke_width, shade_in_3d, stroke,
        )


class Prism(_WorldMobject, _compat.Group):
    """Six retained faces, with optional explicit SketchStroke edges like Cube."""
    set_opacity = _compat.VGroup.set_opacity
    set_fill = _compat.VGroup.set_fill
    set_stroke = _compat.VGroup.set_stroke


    def __init__(self, dimensions=(3, 2, 1), fill_opacity=None, fill_color=_base.BLUE,
                 stroke_width=None, shade_in_3d=None, *, stroke=None, **kwargs):
        """Build a rectangular prism with three world-space dimensions and optional face styling."""
        _reject(kwargs, ())
        dimensions = tuple(float(value) for value in dimensions)
        _initialize_prism_family(
            self, dimensions, fill_color, fill_opacity, stroke_width, shade_in_3d, stroke,
        )


class Line3D(_Mesh3D):
    """Capped opaque tube between two points, with an optional sketch outline."""

    def __new__(cls, *args, stroke=None, **kwargs):
        """Allocate the sketch-stroke variant when an explicit stroke is supplied."""
        if cls is Line3D and stroke is not None:
            return object.__new__(_SketchLine3D)
        return object.__new__(cls)

    def __init__(self, start=(-1, 0, 0), end=(1, 0, 0), thickness=0.02,
                 color=None, resolution=None, checkerboard_colors=None,
                 stroke_width=None, shade_in_3d=None, *, stroke=None, **kwargs):
        """Create a line between world points, with thickness and resolution for its tubular
        geometry.
        """
        from _noon_spatial import _bulk, _vector

        _reject(kwargs, ())
        sketch = _as_sketch_stroke(stroke)
        if checkerboard_colors is None:
            checkerboard_colors = _DEFAULT_CHECKERBOARD if sketch is None else False
        if shade_in_3d is None:
            shade_in_3d = sketch is None
        if stroke_width is None:
            stroke_width = 0.5 if sketch is None else _compat.MANIM_DEFAULT_STROKE_WIDTH
        if resolution is None:
            resolution = 24 if sketch is None else 96
        _require_no_checkerboard(checkerboard_colors)
        _require_unshaded(shade_in_3d)

        if sketch is not None:
            if not isinstance(self, _compat.Group):
                raise TypeError("Line3D subclasses using SketchStroke must also inherit Group")
            _attach_sketch_solid(
                self, "sketchLine3D", (_bulk(_vector(start)), _bulk(_vector(end)),
                                       _base._ir._finite_number("thickness", thickness),
                                       _sample_count(resolution, "Line3D")),
                _color(_base.BLUE_D if color is None else color), stroke_width, sketch,
            )
            return
        if float(stroke_width) != 0.0:
            raise NotImplementedError("mesh edge strokes are unsupported")
        segments = _sample_count(resolution, "Line3D")
        mesh = _Mesh3D.line3d(start, end, thickness=thickness,
                              segments=segments,
                              color=_color(_base.BLUE_D if color is None else color))
        _take_mesh(self, mesh)


class _SketchLine3D(Line3D, _compat.Group):
    """The mesh and retained outline share one semantic family."""


class Arrow3D(_Mesh3D):
    """An opaque cylindrical shaft and conical tip, measured in scene units."""

    def __init__(self, start=(-1, 0, 0), end=(1, 0, 0), thickness=0.02, height=0.3,
                 base_radius=0.08, color=_base.WHITE, resolution=24, *, point_lit=False):
        """Create a world-space arrow between two points. height and base_radius size the tip."""
        from _noon_spatial import _bulk, _vector

        mesh = _Mesh3D._solid(
            "arrow3D", (_bulk(_vector(start)), _bulk(_vector(end)), float(thickness),
                        float(height), float(base_radius), _sample_count(resolution, "Arrow3D")),
            {"color": _color(color), "point_lit": point_lit},
        )
        _take_mesh(self, mesh)


class SurfaceMesh(_Mesh3D):
    """A snapshot of U/V lines on the surface, with independent density and stroke."""

    def __init__(self, surface, resolution=(21, 11), stroke_color=_base.GREY_A,
                 stroke_width=1, normal_nudge=0.01):
        """Build a wire overlay on a sampled surface, offset by normal_nudge to avoid
        overlapping the fill.
        """
        from _noon_spatial import _bulk
        if not isinstance(surface, _Mesh3D):
            raise TypeError("SurfaceMesh requires a sampled surface")
        u, v = _grid_resolution(resolution, "SurfaceMesh")
        color = _as_color("stroke_color", stroke_color)
        args = (u, v, _bulk((color.red, color.green, color.blue, color.alpha)),
                _manim_stroke_width(stroke_width), float(normal_nudge))
        family = getattr(surface, "_semantic_family_handle", None)
        if family is None:
            handle = surface._semantic_handle
            context = _path_authoring_context(surface)
            method = "meshSurfaceGridOptions"
        else:
            handle = family
            context = _group_target_context(surface)
            method = "familySurfaceGridOptions"
        candidate = (engine_call(handle.surfaceGridOptions, *args) if context is None
                     else engine_call(getattr(context, method), handle, *args))
        self._attach_mesh_candidate(candidate, context)


class Surface(_Mesh3D, _compat.Group):
    """Sampled surface; callback values feed Rust-owned UV topology.

    Cairo-compatible shading retains its sampled control points as mesh
    appearance metadata. ``point_lit`` remains Noon-native lighting.
    """
    set_opacity = _compat.VGroup.set_opacity


    def __init__(self, func, u_range=(0, 1), v_range=(0, 1), resolution=32,
                 fill_color=_base.BLUE_D, fill_opacity=1,
                 checkerboard_colors=_DEFAULT_CHECKERBOARD,
                 stroke_color=_DEFAULT_SURFACE_STROKE, stroke_width=0.5,
                 stroke_opacity=1, normal=None, shade_in_3d=True,
                 point_lit=False, _analytic_factory=None, _axial_pose=None,
                 _force_surface_family=False, _cairo_circle_caps=(), **kwargs):
        """Sample func over the given u and v ranges. Configure the sampling resolution,
        optional normals, fill, and grid stroke.
        """
        from _noon_spatial import _bulk, _vector, _surface_plan, _mesh_family_options
        _reject(kwargs, ())
        if not isinstance(shade_in_3d, bool):
            raise TypeError("shade_in_3d requires a boolean")
        if not isinstance(point_lit, bool):
            raise TypeError("point_lit requires a boolean")
        if shade_in_3d and point_lit:
            raise ValueError("shade_in_3d and point_lit select distinct Surface materials")
        if shade_in_3d and normal is not None:
            raise NotImplementedError(
                "Cairo Surface shading derives its appearance from sampled geometry; "
                "custom normal callbacks require shade_in_3d=False"
            )
        u_range = _surface_range("u_range", u_range)
        v_range = _surface_range("v_range", v_range)
        resolution = _grid_resolution(resolution, "Surface")
        opacity = _opacity("fill opacity", fill_opacity)
        stroke_opacity = _opacity("stroke opacity", stroke_opacity)
        stroke_width = _manim_stroke_width(stroke_width)
        fill = _as_color("fill_color", fill_color)
        stroke = _as_color("stroke_color", stroke_color)
        if checkerboard_colors is not False:
            try:
                checkerboard_colors = tuple(checkerboard_colors)
            except TypeError as error:
                raise TypeError("checkerboard_colors requires two colors or False") from error
            if len(checkerboard_colors) != 2:
                raise ValueError("checkerboard_colors requires exactly two colors")
            checkerboard_colors = tuple(_color(value, "checkerboard color")
                                        for value in checkerboard_colors)
        if (checkerboard_colors is False and stroke_width == 0.0 and not shade_in_3d
                and opacity == 1.0 and fill.alpha == 1.0 and not _force_surface_family):
            if _analytic_factory is not None and normal is None:
                # Analytic solids share Surface's fully validated opt-out
                # profile, but keep their typed Rust geometry factory.
                mesh = _analytic_factory(
                    color=fill, point_lit=point_lit, resolution=resolution,
                    u_range=u_range, v_range=v_range,
                )
            else:
                mesh = None
            if mesh is None:
                mesh = _Mesh3D.parametric(
                    func, u_range=u_range, v_range=v_range, resolution=resolution,
                    normal=normal, color=fill, point_lit=point_lit,
                )
            _take_mesh(self, mesh)
            return
        if _surface_plan is None or _mesh_family_options is None:
            raise RuntimeError("Surface construction requires the shared Rust authoring host")
        context = _path_authoring_context()
        plan = engine_call(_surface_plan, *u_range, *v_range, *resolution)
        candidate = None
        try:
            parameters = engine_call(
                plan.cairoParameters if shade_in_3d else plan.parameters
            )
            if hasattr(parameters, "to_py"):
                parameters = parameters.to_py()
            points = array("d")
            normals = array("d")
            for index in range(0, len(parameters), 2):
                u, v = float(parameters[index]), float(parameters[index + 1])
                points.extend(_vector(func(u, v)))
                if normal is not None:
                    normals.extend(_vector(normal(u, v)))
            candidate = (engine_call(plan.finishCairoCells, _bulk(points))
                         if shade_in_3d else
                         engine_call(plan.finishCells, _bulk(points), _bulk(normals)))
        finally:
            plan.free()
        try:
            if checkerboard_colors is False:
                engine_call(candidate.setFill, fill.red, fill.green, fill.blue,
                            fill.alpha, opacity)
            else:
                engine_call(candidate.setCheckerboard,
                            *(_bulk(tuple(component for component in
                                           (color.red, color.green, color.blue, color.alpha)))
                              for color in checkerboard_colors), opacity)
            engine_call(candidate.setStroke, stroke.red, stroke.green, stroke.blue,
                        stroke.alpha, stroke_width, stroke_opacity)
            engine_call(candidate.setPointLit, point_lit)
            engine_call(candidate.setCairoSurface, shade_in_3d)
            if _axial_pose is not None:
                direction, offset = _axial_pose
                engine_call(candidate.setAxialPose, _bulk(_vector(direction)), float(offset))
            for radius, local_z, color, shaded in _cairo_circle_caps:
                engine_call(candidate.addCircleCap, float(radius), float(local_z),
                            color.red, color.green, color.blue, color.alpha,
                            bool(shaded))
        except BaseException:
            candidate.free()
            raise
        _attach_mesh_family(self, candidate, context)

    def set_fill_by_value(self, axes, colorscale=None, axis=2):
        """Color each UV face by its perimeter midpoint in the supplied axes."""
        from _manim_plotting import ThreeDAxes, _owned
        from _noon_spatial import _bulk

        if colorscale is None:
            return self
        if not isinstance(axes, ThreeDAxes):
            raise TypeError("axes must be a ThreeDAxes")
        if isinstance(axis, bool) or not 0 <= _index(axis) <= 2:
            raise ValueError("axis must be 0, 1, or 2")
        values = tuple(colorscale)
        pivots = ()
        if values and isinstance(values[0], (tuple, list)) and len(values[0]) == 2:
            if not all(isinstance(item, (tuple, list)) and len(item) == 2 for item in values):
                raise ValueError("each color stop requires a color and pivot")
            values, pivots = zip(*values)
        colors = [_as_color("surface color", value) for value in values]
        rgba = _bulk(v for c in colors for v in (c.red, c.green, c.blue, c.alpha))
        pivots = _bulk(pivots)
        family = getattr(self, "_semantic_family_handle", None)
        target = self._semantic_handle if family is None else family
        context = _path_authoring_context(self) if family is None else _group_target_context(self)
        with _owned(axes._coordinate_frame()) as frame:
            if context is None:
                engine_call(target.setFillByValue, frame, _index(axis), rgba, pivots)
            else:
                method = context.setMeshSurfaceFillByValue if family is None else context.setSurfaceFillByValue
                engine_call(method, target, frame, _index(axis), rgba, pivots)
        return self

    def set_fill_by_checkerboard(self, *colors, opacity=1):
        """Alternate the supplied colors across surface cells. Uses the default pair if no
        colors are supplied.
        """
        from _noon_spatial import _bulk
        if not colors:
            colors = _DEFAULT_CHECKERBOARD
        elif len(colors) == 1:
            colors = colors[0]
        try:
            colors = tuple(colors)
        except TypeError as error:
            raise TypeError("checkerboard fill requires two colors") from error
        if len(colors) != 2:
            raise ValueError("checkerboard fill requires exactly two colors")
        parsed = tuple(_color(value, "checkerboard color") for value in colors)
        first = _bulk((parsed[0].red, parsed[0].green, parsed[0].blue, parsed[0].alpha))
        second = _bulk((parsed[1].red, parsed[1].green, parsed[1].blue, parsed[1].alpha))
        opacity = _opacity("fill opacity", opacity)
        family = getattr(self, "_semantic_family_handle", None)
        if family is None:
            raise NotImplementedError("single-mesh Surface does not support family checkerboard edits")
        context = _group_target_context(self)
        if context is None:
            engine_call(family.setFillByCheckerboard, first, second, opacity)
        else:
            engine_call(context.setSurfaceCheckerboard, family, first, second, opacity)
        return self

    def shift(self, vector):
        """Translate the surface by an xyz vector in world units."""
        return _WorldMobject.shift(self, vector)

    def rotate(self, angle, axis=(0, 0, 1), about_point=None):
        """Rotate the world surface by angle in radians about axis and the optional pivot."""
        return _WorldMobject.rotate(self, angle, axis=axis, about_point=about_point)

    def scale(self, factor, about_point=None):
        """Scale the surface around an optional pivot. A planar pivot is treated as having z = 0."""
        if about_point is not None:
            try:
                about_point = tuple(about_point)
            except TypeError:
                pass
            if isinstance(about_point, tuple) and len(about_point) == 2:
                about_point = (*about_point, 0.0)
        return _WorldMobject.scale(self, factor, about_point=about_point)

    def set_style(self, fill_color=None, fill_opacity=None, stroke_color=None,
                  stroke_width=None, stroke_opacity=None, family=True, **kwargs):
        """Update surface fill and stroke. Unrecognized style options raise TypeError."""
        if kwargs:
            raise TypeError(f"unsupported Surface style option: {sorted(kwargs)[0]}")
        if not isinstance(family, bool):
            raise TypeError("family requires a boolean")
        if not family:
            raise NotImplementedError("Surface style updates apply to its cell family")
        from _manim_semantic_handles import _set_style
        return _set_style(
            self, fill_color=fill_color, fill_opacity=fill_opacity,
            stroke_color=stroke_color, stroke_width=stroke_width,
            stroke_opacity=stroke_opacity, family=family,
        )

    def copy(self):
        """Return a copy of this surface and its retained family when present."""
        if getattr(self, "_semantic_family_handle", None) is not None:
            return _compat.Group.copy(self)
        return _base.Mobject.copy(self)

    def set_fill(self, color=None, opacity=None):
        """Update the surface color or fill opacity."""
        return self.set_style(fill_color=color, fill_opacity=opacity)

    def set_stroke(self, color=None, width=None, opacity=None):
        """Update the surface grid stroke color, width, or opacity."""
        return self.set_style(stroke_color=color, stroke_width=width,
                              stroke_opacity=opacity)


class Cylinder(Surface):
    """Oriented Cylinder whose side and optional Circle ends publish together."""

    def __init__(self, radius=1, height=2, direction=(0, 0, 1),
                 v_range=(0, 2 * math.pi), show_ends=True, resolution=None,
                 fill_color=_base.BLUE_D, fill_opacity=1,
                 checkerboard_colors=None, stroke_width=None,
                 shade_in_3d=None, *, stroke=None, **kwargs):
        """Create a cylinder with a radius, height, orientation, and optional end caps."""
        from _noon_spatial import _bulk, _vector

        _reject(kwargs, ())
        if not isinstance(show_ends, bool):
            raise TypeError("show_ends requires a boolean")
        v_range = _angular_sweep("Cylinder v_range", v_range)
        radius = _base._ir._finite_number("radius", radius)
        height = _base._ir._finite_number("height", height)
        if radius <= 0.0 or height <= 0.0:
            raise ValueError("Cylinder radius and height must be positive")
        sketch = _as_sketch_stroke(stroke)
        if checkerboard_colors is None:
            checkerboard_colors = _DEFAULT_CHECKERBOARD if sketch is None else False
        if shade_in_3d is None:
            shade_in_3d = sketch is None
        if stroke_width is None:
            stroke_width = 0.5 if sketch is None else _compat.MANIM_DEFAULT_STROKE_WIDTH
        opacity = _opacity("fill_opacity", fill_opacity)
        fill = _color(fill_color)
        direction = _vector(direction)
        if show_ends and opacity != 1.0:
            raise NotImplementedError("Cylinder caps currently require opaque fills")
        if resolution is None:
            resolution = (24, 24) if sketch is None else (1, 96)
        resolution = _grid_resolution(resolution, "Cylinder")
        if sketch is not None:
            if not show_ends or not math.isclose(v_range[1] - v_range[0], 2 * math.pi):
                raise NotImplementedError("sketch silhouettes require a full capped cylinder")
            _require_opaque(opacity)
            _require_unshaded(shade_in_3d)
            _require_no_checkerboard(checkerboard_colors)
            _attach_sketch_solid(
                self, "sketchCylinder", (radius, height, _bulk(direction), resolution[1]),
                fill, stroke_width, sketch,
            )
            return
        caps = ((radius, -height / 2.0, fill, shade_in_3d),
                (radius, height / 2.0, fill, shade_in_3d)) if show_ends else ()

        def point(u, v):
            return (radius * math.cos(v), radius * math.sin(v), u)

        super().__init__(
            point, u_range=(-height / 2.0, height / 2.0), v_range=v_range,
            resolution=resolution, fill_color=fill_color, fill_opacity=opacity,
            checkerboard_colors=checkerboard_colors, stroke_width=stroke_width,
            shade_in_3d=shade_in_3d, _axial_pose=(direction, 0.0),
            _force_surface_family=True, _cairo_circle_caps=caps,
        )


class Cone(Surface):
    """Manim's radial-angle cone, with an optional sketch silhouette when capped."""

    def __init__(self, base_radius=1, height=1, direction=(0, 0, 1),
                 show_base=False, v_range=(0, 2 * math.pi), u_min=0,
                 checkerboard_colors=False, resolution=None,
                 fill_color=_base.BLUE_D, fill_opacity=1,
                 stroke_color=_DEFAULT_SURFACE_STROKE, stroke_width=None,
                 stroke_opacity=1, shade_in_3d=None, point_lit=False, *, stroke=None, **kwargs):
        """Create a cone from a base radius, height, and direction. Set show_base to render
        the bottom cap.
        """
        from _noon_spatial import _bulk, _vector

        _reject(kwargs, ())
        if not isinstance(show_base, bool):
            raise TypeError("show_base requires a boolean")
        sketch = _as_sketch_stroke(stroke)
        if shade_in_3d is None:
            shade_in_3d = sketch is None
        if stroke_width is None:
            stroke_width = 0.5 if sketch is None else _compat.MANIM_DEFAULT_STROKE_WIDTH
        if not isinstance(shade_in_3d, bool):
            raise TypeError("shade_in_3d requires a boolean")
        base_radius = _base._ir._finite_number("base_radius", base_radius)
        height = _base._ir._finite_number("height", height)
        if base_radius <= 0.0 or height <= 0.0:
            raise ValueError("Cone base_radius and height must be positive")
        u_min = _base._ir._finite_number("u_min", u_min)
        u_max = math.hypot(base_radius, height)
        if not math.isfinite(u_max) or u_min < 0.0 or u_min >= u_max:
            raise ValueError("Cone u_min must be finite and within [0, sqrt(base_radius² + height²))")
        v_range = _angular_sweep("Cone v_range", v_range)
        if resolution is None:
            resolution = 32 if sketch is None else (1, 96)
        resolution = _grid_resolution(resolution, "Cone")
        direction = _vector(direction)

        if sketch is not None:
            if not show_base or u_min != 0 or not math.isclose(v_range[1] - v_range[0], 2 * math.pi):
                raise NotImplementedError("sketch silhouettes require a full capped cone")
            _require_opaque(fill_opacity)
            _require_unshaded(shade_in_3d)
            _require_no_checkerboard(checkerboard_colors)
            if point_lit is not False:
                raise NotImplementedError("sketch cone materials are unlit")
            if stroke_color is not _DEFAULT_SURFACE_STROKE or stroke_opacity != 1:
                raise TypeError("use SketchStroke to set the opaque cone stroke color")
            _attach_sketch_solid(
                self, "sketchCone", (base_radius, height, _bulk(direction), resolution[1]),
                _color(fill_color), stroke_width, sketch,
            )
            return

        if show_base and u_min != 0.0:
            raise NotImplementedError("Cone show_base with a truncated radial range is unsupported")
        if show_base and _opacity("fill_opacity", fill_opacity) != 1.0:
            raise NotImplementedError("Cone base currently requires opaque fills")
        fill = _color(fill_color)

        theta = math.pi - math.atan(base_radius / height)

        def point(u, v):
            return (u * math.sin(theta) * math.cos(v),
                    u * math.sin(theta) * math.sin(v),
                    u * math.cos(theta))

        def analytic_factory(*, color, point_lit, resolution, u_range, v_range):
            # The shared closed-form mesh matches u_min=0 only. Non-square UV
            # opt-out profiles use the same Rust-sampled Surface plan instead.
            if u_min != 0.0 or resolution[0] != resolution[1]:
                return None
            return _Mesh3D.cone(
                base_radius, height, resolution[0], show_base=show_base,
                v_range=v_range, direction=direction, axial_offset=-height,
                color=color, point_lit=point_lit,
            )

        super().__init__(
            point, u_range=(u_min, u_max), v_range=v_range,
            resolution=resolution, fill_color=fill_color, fill_opacity=fill_opacity,
            checkerboard_colors=checkerboard_colors, stroke_color=stroke_color,
            stroke_width=stroke_width, stroke_opacity=stroke_opacity,
            shade_in_3d=shade_in_3d, point_lit=point_lit,
            _analytic_factory=analytic_factory,
            _axial_pose=(direction, 0.0),
            _force_surface_family=(show_base or u_min != 0.0 or resolution[0] != resolution[1]),
            _cairo_circle_caps=((base_radius, -height, fill, False),) if show_base else (),
        )


class Sphere(Surface):
    """Surface-sampled sphere with the pinned Manim azimuth/polar mapping."""

    def __init__(self, center=(0, 0, 0), radius=1, resolution=None,
                 u_range=(0, 2 * math.pi), v_range=(0, math.pi), *, stroke=None, **kwargs):
        """Create a sphere or spherical patch with angular ranges in radians and an optional
        sketch stroke.
        """
        from _noon_spatial import _vector

        radius = _base._ir._finite_number("radius", radius)
        if radius <= 0.0:
            raise ValueError("Sphere radius must be positive")
        center = _vector(center)
        if not all(math.isfinite(component) for component in center):
            raise ValueError("Sphere center must be finite")
        u_range = _surface_range("Sphere u_range", u_range)
        v_range = _surface_range("Sphere v_range", v_range)
        if u_range[0] < 0 or u_range[1] > 2 * math.pi or u_range[0] >= u_range[1]:
            raise ValueError("Sphere u_range must be increasing within [0, 2π]")
        if v_range[0] < 0 or v_range[1] > math.pi or v_range[0] >= v_range[1]:
            raise ValueError("Sphere v_range must be increasing within [0, π]")

        self.radius = radius
        sketch = _as_sketch_stroke(stroke)
        if sketch is not None:
            if u_range != (0.0, 2 * math.pi) or v_range != (0.0, math.pi):
                raise NotImplementedError("sketch silhouettes require a full sphere")
            self._initialize_sketch(radius, resolution, sketch, **kwargs)
            self.shift(center)
            return

        def point(u, v):
            sin_v, cos_v = math.sin(v), math.cos(v)
            sin_u, cos_u = math.sin(u), math.cos(u)
            return (radius * cos_u * sin_v,
                    radius * sin_u * sin_v,
                    -radius * cos_v)

        def analytic_factory(*, color, point_lit, resolution, u_range, v_range):
            return _Mesh3D.sphere(
                radius, resolution=resolution, u_range=u_range, v_range=v_range,
                color=color, point_lit=point_lit,
            )

        super().__init__(point, u_range=u_range, v_range=v_range,
                         resolution=(24, 12) if resolution is None else resolution,
                         _analytic_factory=analytic_factory,
                         **kwargs)
        # Translate the parameterized origin as Manim does; this also works for
        # partial patches whose bounding-box center is not the sphere center.
        self.shift(center)

    def _initialize_sketch(self, radius, resolution, sketch, *, fill_color=_base.BLUE_D,
                           stroke_width=_compat.MANIM_DEFAULT_STROKE_WIDTH,
                           fill_opacity=1, shade_in_3d=False, checkerboard_colors=False,
                           point_lit=False):
        _require_opaque(fill_opacity)
        _require_unshaded(shade_in_3d)
        _require_no_checkerboard(checkerboard_colors)
        if point_lit is not False:
            raise NotImplementedError("sketch sphere materials are unlit")
        fill = _color(fill_color)
        cells = _grid_resolution((64, 32) if resolution is None else resolution, "Sphere")
        _attach_sketch_solid(self, "sketchSphere", (radius, *cells), fill, stroke_width, sketch)


class Dot3D(Sphere):
    """Uniform-color sphere family with Manim's small-dot defaults."""

    def __init__(self, point=(0, 0, 0), radius=0.08, color=_base.WHITE,
                 resolution=(8, 8), stroke_width=0.5, shade_in_3d=True, **kwargs):
        # Dot3D's set_color after Sphere construction makes every cell uniform.
        """Place a small sphere at a world point as a 3D marker."""
        kwargs.pop("checkerboard_colors", None)
        super().__init__(center=point, radius=radius, resolution=resolution,
                         fill_color=color, checkerboard_colors=False,
                         stroke_width=stroke_width, shade_in_3d=shade_in_3d,
                         **kwargs)


class Torus(Surface):
    """Surface-sampled torus with optional sketch styling on its full contours."""

    def __init__(self, major_radius=3, minor_radius=1,
                 u_range=(0, 2 * math.pi), v_range=(0, 2 * math.pi),
                 resolution=None, *, stroke=None, **kwargs):
        """Create a torus or toroidal patch with the given major and minor radii and angular
        ranges in radians.
        """
        major_radius = _base._ir._finite_number("major_radius", major_radius)
        minor_radius = _base._ir._finite_number("minor_radius", minor_radius)
        if major_radius <= 0.0 or minor_radius <= 0.0 or minor_radius >= major_radius:
            raise ValueError("Torus radii must satisfy major_radius > minor_radius > 0")
        u_range = _surface_range("Torus u_range", u_range)
        v_range = _surface_range("Torus v_range", v_range)
        if u_range[0] >= u_range[1] or v_range[0] >= v_range[1]:
            raise ValueError("Torus ranges must be increasing")

        self.R = major_radius
        self.r = minor_radius
        full = u_range == v_range == (0.0, 2 * math.pi)
        sketch = _as_sketch_stroke(stroke)
        if sketch is not None:
            if not full:
                raise NotImplementedError("sketch silhouettes require a full torus")
            self._initialize_sketch(resolution, sketch, **kwargs)
            return

        def point(u, v):
            radial = major_radius - minor_radius * math.cos(v)
            return (radial * math.cos(u),
                    radial * math.sin(u),
                    -minor_radius * math.sin(v))

        # The typed native torus factory covers the complete periodic surface;
        # partial ranges still use the checked Surface callback sampler.
        analytic_factory = None
        if full:
            def analytic_factory(*, color, point_lit, resolution, u_range, v_range):
                return _Mesh3D.torus(
                    major_radius, minor_radius, resolution=resolution,
                    color=color, point_lit=point_lit,
                )

        super().__init__(point, u_range=u_range, v_range=v_range,
                         resolution=(24, 24) if resolution is None else resolution,
                         _analytic_factory=analytic_factory, **kwargs)

    def _initialize_sketch(self, resolution, sketch, *, fill_color=_base.BLUE_D,
                           stroke_width=_compat.MANIM_DEFAULT_STROKE_WIDTH,
                           fill_opacity=1, shade_in_3d=False, checkerboard_colors=False,
                           point_lit=False):
        _require_opaque(fill_opacity)
        _require_unshaded(shade_in_3d)
        _require_no_checkerboard(checkerboard_colors)
        if point_lit is not False:
            raise NotImplementedError("sketch torus materials are unlit")
        cells = _grid_resolution((128, 48) if resolution is None else resolution, "Torus")
        _attach_sketch_solid(self, "sketchTorus", (self.R, self.r, *cells),
                             _color(fill_color), stroke_width, sketch)


def _surface_range(name, value):
    try:
        values = tuple(_base._ir._finite_number(name, item) for item in value)
    except TypeError as error:
        raise TypeError(f"{name} requires two numeric endpoints") from error
    if len(values) != 2:
        raise ValueError(f"{name} requires two endpoints")
    return values


def _angular_sweep(name, value):
    values = _surface_range(name, value)
    if values[0] < 0 or values[0] >= values[1] or values[1] > 2 * math.pi:
        raise ValueError(f"{name} must be increasing within [0, 2π]")
    return values


__all__ = ["Arrow3D", "Cone", "Cube", "Cylinder", "Dot3D", "Line3D", "Prism", "Sphere", "Surface", "SurfaceMesh", "Torus"]
