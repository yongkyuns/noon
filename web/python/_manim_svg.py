"""Partial ManimCE-compatible static SVG authoring over shared Rust resources.

Python owns file/string loading, Manim argument coercion and wrapper identity. Shared
Rust owns SVG parsing, inherited fallback normalization, retained path resources,
styles, family identity and all later semantic mutations.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import noon as _base
import _manim_compat as _compat
from _noon_errors import engine_call
from _manim_semantic_handles import (
    _attach_shared_handle,
    _family_wrapper_key,
    _path_authoring_context,
)

try:
    from _noon_host import noonAuthoringGeometryOptions as _svg_transport_options
    from _noon_host import noonCreateAuthoringSvgHandle as _create_svg_handle
except ImportError:  # Native CPython tests do not have the browser bridge.
    _svg_transport_options = None
    _create_svg_handle = None


_MANIM_DEFAULT_SVG_STYLE = {
    "color": None,
    "opacity": None,
    "fill_color": None,
    "fill_opacity": None,
    "stroke_width": 0,
    "stroke_color": None,
    "stroke_opacity": None,
}
_SVG_DEFAULT_KEYS = tuple(_MANIM_DEFAULT_SVG_STYLE)


def _read_svg_file(file_name: object) -> tuple[Path, str]:
    if file_name is None:
        raise ValueError("Must specify file for SVGMobject")
    try:
        path = Path(file_name)
    except TypeError as error:
        raise TypeError("SVGMobject file_name must be path-like") from error
    candidates = [path]
    if path.suffix == "":
        candidates.append(path.with_suffix(".svg"))
    for candidate in candidates:
        if candidate.is_file():
            return candidate, candidate.read_text(encoding="utf-8")
    raise FileNotFoundError(f"SVG file not found: {path}")


def _validate_parser_options(path_string_config: object) -> None:
    if path_string_config not in (None, {}):
        raise NotImplementedError(
            "SVGMobject path_string_config is not yet supported by retained SVG import"
        )


def _normalize_svg_default(svg_default: object | None) -> tuple[dict[str, object], bool]:
    if svg_default is None:
        return dict(_MANIM_DEFAULT_SVG_STYLE), False
    try:
        values = dict(svg_default)
    except (TypeError, ValueError) as error:
        raise TypeError("SVGMobject svg_default must be a dictionary") from error
    # Manim v0.21 indexes all seven names directly while generating parser style.
    # Preserve that observable missing-key failure while ignoring extra keys.
    for key in _SVG_DEFAULT_KEYS:
        if key not in values:
            raise KeyError(key)
    return values, True


def _effective_default(values: dict[str, object], specific: str, generic: str) -> object:
    value = values[specific]
    return values[generic] if value is None else value


def _rgb24(name: str, value: object) -> int | None:
    if value is None:
        return None
    color = _compat._as_color(name, value)
    channels = []
    for component_name, component in (
        ("red", color.red),
        ("green", color.green),
        ("blue", color.blue),
    ):
        channel = _base._ir._unit_interval(f"{name}.{component_name}", component)
        # ManimColor.to_hex() truncates each float channel after scaling by 255.
        channels.append(int(channel * 255.0))
    return (channels[0] << 16) | (channels[1] << 8) | channels[2]


def _optional_number(name: str, value: object) -> float | None:
    if value is None:
        return None
    return _base._ir._finite_number(name, value)


def _svg_default_transport(
    width: float | None,
    values: dict[str, object],
) -> object:
    if _svg_transport_options is None:
        raise RuntimeError("custom SVGMobject svg_default requires the shared Rust authoring host")
    fill_color = _effective_default(values, "fill_color", "color")
    fill_opacity = _effective_default(values, "fill_opacity", "opacity")
    stroke_color = _effective_default(values, "stroke_color", "color")
    stroke_opacity = _effective_default(values, "stroke_opacity", "opacity")
    return engine_call(
        _svg_transport_options.svgDefaultTransport,
        width,
        _rgb24("svg_default.fill_color", fill_color),
        _optional_number("svg_default.fill_opacity", fill_opacity),
        _rgb24("svg_default.stroke_color", stroke_color),
        _optional_number("svg_default.stroke_opacity", stroke_opacity),
        _optional_number("svg_default.stroke_width", values["stroke_width"]),
    )


def _wrap_imported_family(owner: "SVGMobject", family: object) -> None:
    owner._semantic_family_handle = family
    wrappers: dict[str, _compat.VMobject] = {}
    count = int(family.memberCount)
    for index in range(count):
        leaf = object.__new__(_compat.VMobject)
        _attach_shared_handle(leaf, engine_call(family.memberMobject, index))
        wrappers[_family_wrapper_key(leaf)] = leaf
    owner._semantic_member_wrappers = wrappers


class SVGMobject(_compat.VGroup):
    """Static SVG imported as one retained semantic family.

    Direct filesystem paths, :meth:`from_string`, inherited ``svg_default`` paint
    and ordinary constructor paint overrides are supported in this partial slice.
    The supported parser accepts path geometry with inherited SVG paint defaults.
    """

    def __init__(
        self,
        file_name: object | None = None,
        *,
        should_center: bool = True,
        height: float | None = 2,
        width: float | None = None,
        color: object | None = None,
        opacity: float | None = None,
        fill_color: object | None = None,
        fill_opacity: float | None = None,
        stroke: object | None = None,
        stroke_color: object | None = None,
        stroke_opacity: float | None = None,
        stroke_width: float | None = None,
        svg_default: dict | None = None,
        path_string_config: dict | None = None,
        use_svg_cache: bool = True,
        _svg_string: str | None = None,
        **kwargs: Any,
    ) -> None:
        """Import supported SVG geometry, optionally center it, and fit the requested dimensions."""
        if _create_svg_handle is None:
            raise RuntimeError("SVGMobject construction requires the shared Rust authoring host")
        if kwargs:
            raise NotImplementedError(
                "unsupported SVGMobject constructor option(s): " + ", ".join(sorted(kwargs))
            )
        from _manim_semantic_handles import _as_sketch_stroke
        stroke = _as_sketch_stroke(stroke)
        _validate_parser_options(path_string_config)
        normalized_svg_default, has_custom_svg_default = _normalize_svg_default(svg_default)
        if not use_svg_cache:
            # Cache choice is not a visual semantic. Noon currently relies on the
            # shared immutable resource arena rather than Manim's wrapper cache.
            pass

        if _svg_string is None:
            self.file_name, source = _read_svg_file(file_name)
        else:
            if file_name is not None:
                raise TypeError("SVGMobject accepts either file_name or SVG source, not both")
            self.file_name = None
            source = str(_svg_string)
            if not source.strip():
                raise ValueError("SVG source must be non-empty")

        self.should_center = bool(should_center)
        self.svg_height = None if height is None else float(height)
        self.svg_width = None if width is None else float(width)
        self.color = color
        self.opacity = opacity
        self.fill_color = fill_color
        self.fill_opacity = fill_opacity
        self.stroke_color = stroke_color
        self.stroke_opacity = stroke_opacity
        self.stroke_width = 0 if stroke_width is None else float(stroke_width)
        self.svg_default = normalized_svg_default
        self.path_string_config = {} if path_string_config is None else path_string_config
        self.id_to_vgroup_dict = {}

        width_or_defaults = self.svg_width
        if has_custom_svg_default:
            width_or_defaults = _svg_default_transport(self.svg_width, self.svg_default)
        context = _path_authoring_context()
        family = engine_call(
            _create_svg_handle if context is None else context.createSvgFromString,
            source,
            self.should_center,
            self.svg_height,
            width_or_defaults,
        )
        _wrap_imported_family(self, family)
        if context is not None:
            self._canonical_live_target_context = context
            for leaf in self._semantic_member_wrappers.values():
                leaf._canonical_live_target_context = context

        # Manim v0.21 applies these explicit paint overrides after parsing. Its
        # top-level `color`/`opacity` fields are retained metadata here as there,
        # while fill/stroke-specific arguments mutate the imported family.
        if fill_color is not None or fill_opacity is not None:
            self.set_fill(fill_color, fill_opacity)
        if stroke is not None:
            if stroke_color is not None:
                from _noon_paints import SketchStroke
                stroke = SketchStroke(stroke_color, roughness=stroke._roughness, seed=stroke._seed)
            self.set_stroke(stroke, stroke_width, stroke_opacity)
        elif stroke_color is not None or stroke_opacity is not None or stroke_width is not None:
            self.set_stroke(stroke_color, stroke_width, stroke_opacity)

    @classmethod
    def from_string(cls, source: str, **kwargs: Any) -> "SVGMobject":
        """Import SVG text without introducing a frontend geometry model."""
        return cls(_svg_string=source, **kwargs)
