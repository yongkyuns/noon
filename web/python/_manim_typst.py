"""ManimCE Text/Typst wrappers over Noon's shared semantic text resources.

Text, Typst, and MathTypst are normal semantic Mobjects in browser authoring. They
never synthesize fake geometry; shaping, font bytes, glyph/vector resources, and GPU
atlas state remain Rust-owned. Explicit export is derived from that same semantic
store rather than from a Python-owned text document.
"""

from __future__ import annotations

from dataclasses import dataclass
from collections.abc import Mapping
from numbers import Integral
from _noon_errors import engine_call

import math
from typing import Any

import noon as _base
import _manim_compat as _compat

try:
    from _noon_host import noonCreateAuthoringTextHandle as _create_authoring_text_handle
except ImportError:  # Import remains possible for source-only CPython tests.
    _create_authoring_text_handle = None

try:
    from _noon_host import noonTextColorBatch as _new_text_color_batch
except ImportError:
    _new_text_color_batch = None

try:
    from _noon_host import noonCreateAuthoringMarkupTextHandle as _create_authoring_markup_text_handle
except ImportError:  # Import remains possible for source-only CPython tests.
    _create_authoring_markup_text_handle = None

try:
    from _noon_host import noonCreateAuthoringTypstHandle as _create_authoring_typst_handle
except ImportError:  # Import remains possible for source-only CPython tests.
    _create_authoring_typst_handle = None

try:
    from _noon_host import noonNativeFontFace as _create_native_font_face
except ImportError:  # Import remains possible for source-only CPython tests.
    _create_native_font_face = None

try:
    from _noon_host import noonBundledNativeFontFace as _create_bundled_native_font_face
except ImportError:  # Import remains possible for source-only CPython tests.
    _create_bundled_native_font_face = None

try:
    from _noon_host import byte_buffer as _to_js
except ImportError:  # Import remains possible for source-only CPython tests.
    _to_js = None


_DEFAULT_NATIVE_FONT = "DejaVu Sans Mono"


class NativeFontFace:
    """Immutable font bytes shared with Rust for native text shaping.

    The constructor accepts the family's native metadata name, exact font bytes,
    and the face index within a collection. This wrapper is reusable: each Text
    constructor passes an owned ``cloneFace()`` wrapper to Rust.
    """

    __slots__ = ("_family", "_face_index", "_handle", "_metrics_profile")

    def __init__(self, family: str, data: bytes | bytearray | memoryview, face_index: int = 0):
        """Prepare font bytes under a nonempty family name. Set face_index to select a face
        from a font collection.
        """
        if not isinstance(family, str) or family.strip() == "":
            raise ValueError("font family must be a non-empty string")
        if isinstance(face_index, bool) or not isinstance(face_index, Integral):
            raise TypeError("face_index must be a non-negative integer")
        face_index = int(face_index)
        if not 0 <= face_index <= 0xFFFF_FFFF:
            raise ValueError("face_index must be between 0 and 4294967295")
        if not isinstance(data, (bytes, bytearray, memoryview)):
            raise TypeError("font data must be bytes-like")
        raw = bytes(data)
        if not raw:
            raise ValueError("font data must not be empty")
        if _create_native_font_face is None or _to_js is None:
            raise RuntimeError("NativeFontFace requires the shared Rust authoring host")
        handle = engine_call(
            _create_native_font_face,
            family,
            _to_js(memoryview(raw)),
            face_index,
        )
        self._initialize_handle(handle, family, face_index)

    def _initialize_handle(
        self, handle: object, family: str, face_index: int,
        metrics_profile: str = "cairo-freetype",
    ) -> None:
        object.__setattr__(self, "_family", family)
        object.__setattr__(self, "_face_index", face_index)
        object.__setattr__(self, "_handle", handle)
        object.__setattr__(self, "_metrics_profile", metrics_profile)

    @classmethod
    def bundled(cls, family: str) -> NativeFontFace:
        """Use a font embedded with Noon, without transferring font bytes."""
        if not isinstance(family, str):
            raise TypeError("font family must be a non-empty string")
        if family.strip() == "":
            raise ValueError("font family must be a non-empty string")
        if _create_bundled_native_font_face is None:
            raise RuntimeError("bundled NativeFontFace requires Noon's shared Rust authoring host")
        handle = engine_call(_create_bundled_native_font_face, family)
        resolved_family = handle.family
        face_index = handle.faceIndex
        result = object.__new__(cls)
        result._initialize_handle(handle, str(resolved_family), int(face_index))
        return result

    def __setattr__(self, name: str, value: object) -> None:
        raise AttributeError("NativeFontFace is immutable")

    @property
    def family(self) -> str:
        """The registered family name for the prepared font."""
        return self._family

    @property
    def face_index(self) -> int:
        """The zero-based face index within the supplied font data."""
        return self._face_index

    @property
    def metrics_profile(self) -> str:
        """The metrics profile discovered for this font face."""
        return self._metrics_profile

    def with_metrics_profile(self, profile: str) -> NativeFontFace:
        """Return an immutable font input with an explicit Rust layout recipe.

        ``cairo-freetype`` is the portable default. ``cairo-coretext`` selects
        fractional Pango placement and Cairo/CoreText paths for static monochrome
        TrueType faces; Rust rejects unsupported faces before scene admission.
        """
        if not isinstance(profile, str):
            raise TypeError("metrics profile must be a string")
        if profile not in ("cairo-freetype", "cairo-coretext"):
            raise ValueError("unknown native font metrics profile")
        handle = engine_call(self._handle.withMetricsProfile, profile)
        result = object.__new__(type(self))
        result._initialize_handle(handle, self.family, self.face_index, profile)
        return result

    def _clone_for_text(self):
        return engine_call(self._handle.cloneFace)

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        memo[id(self)] = self
        return self

    def __repr__(self) -> str:
        return f"NativeFontFace(family={self.family!r}, face_index={self.face_index})"


def _native_font_input(font: str | NativeFontFace) -> tuple[str, NativeFontFace | None]:
    if isinstance(font, NativeFontFace):
        return font.family, font
    return font, None


@dataclass(frozen=True, slots=True)
class TextSourcePart:
    """Immutable observation of one Rust-owned semantic text source part.

    ``source_start`` and ``source_end`` are UTF-8 byte offsets into the authored
    source. Cluster/vector ranges are observations of the current retained resource;
    ``semantic_key`` is the stable source-part identity.
    """

    source_start: int
    source_end: int
    first_cluster: int
    cluster_count: int
    first_vector: int
    vector_count: int
    semantic_key: str | None


def _copy_text_parts(raw_parts: object) -> tuple[TextSourcePart, ...]:
    """Copy Rust-owned source-part observations before releasing WASM wrappers."""

    if isinstance(raw_parts, list):
        return tuple(TextSourcePart(*part) for part in raw_parts)
    try:
        parts: list[TextSourcePart] = []
        for index in range(int(raw_parts.length)):
            raw = engine_call(raw_parts.item, index)
            try:
                parts.append(
                    TextSourcePart(
                        source_start=int(raw.sourceStart),
                        source_end=int(raw.sourceEnd),
                        first_cluster=int(raw.firstCluster),
                        cluster_count=int(raw.clusterCount),
                        first_vector=int(raw.firstVector),
                        vector_count=int(raw.vectorCount),
                        semantic_key=(None if raw.semanticKey is None else str(raw.semanticKey)),
                    )
                )
            finally:
                raw.free()
        return tuple(parts)
    finally:
        raw_parts.free()


def _validated_font_size(value: float) -> float:
    font_size = float(value)
    if not math.isfinite(font_size) or font_size <= 0.0:
        raise ValueError("font_size must be finite and positive")
    return font_size


def _validated_opacity(value: float) -> float:
    opacity = float(value)
    if not math.isfinite(opacity) or not 0.0 <= opacity <= 1.0:
        raise ValueError("opacity must be finite and between 0 and 1")
    return opacity


def _text_authoring_context():
    from _manim_semantic_handles import _path_authoring_context

    return _path_authoring_context()


def _new_typst_handle(source: str, math_mode: bool, font_size: float):
    if not isinstance(source, str) or source == "":
        raise ValueError("Typst source must be a non-empty string")
    font_size = _validated_font_size(font_size)
    if _create_authoring_typst_handle is None:
        raise RuntimeError("Typst requires Noon's shared Rust authoring runtime")
    return engine_call(_create_authoring_typst_handle, source, bool(math_mode), font_size)


def _validated_native_text_options(
    source: str,
    font_family: str,
    font_size: float,
    line_spacing: float,
) -> tuple[str, str, float, float]:
    if not isinstance(source, str):
        raise TypeError("Text source must be a string")
    if not isinstance(font_family, str) or font_family.strip() == "":
        raise ValueError("font must be a non-empty string")
    font_size = _validated_font_size(font_size)
    line_spacing = float(line_spacing)
    if not math.isfinite(line_spacing) or (line_spacing != -1.0 and line_spacing <= -1.0):
        raise ValueError("line_spacing must be -1 or a finite value greater than -1")
    return source, font_family, font_size, line_spacing


def _new_native_text_handle(
    source: str,
    font_family: str,
    font_size: float,
    line_spacing: float,
    *,
    markup: bool = False,
    colors=(),
    base_color=_base.WHITE,
    font_face: NativeFontFace | None = None,
):
    source, font_family, font_size, line_spacing = _validated_native_text_options(
        source, font_family, font_size, line_spacing
    )
    constructor = (
        _create_authoring_markup_text_handle if markup else _create_authoring_text_handle
    )
    label = "MarkupText" if markup else "Text"
    if constructor is None:
        raise RuntimeError(f"{label} requires Noon's shared Rust authoring runtime")
    return _invoke_native_text_constructor(
        constructor,
        (source, font_family, font_size, line_spacing),
        colors,
        base_color,
        font_face,
        has_color_slot=not markup,
    )


def _text_colors(value):
    """Coerce Python arguments; Rust resolves selectors and validates overlaps."""
    if value is None:
        return ()
    if not isinstance(value, Mapping):
        raise TypeError("t2c/text2color must be a mapping of strings to colors")
    colors = []
    for selector, color in value.items():
        if not isinstance(selector, str):
            raise TypeError("text color selectors must be strings")
        colors.append((selector, _compat._as_color("text range color", color)))
    return colors


def _invoke_native_text_constructor(
    constructor,
    arguments,
    colors,
    base_color,
    font_face: NativeFontFace | None = None,
    *,
    has_color_slot: bool = False,
):
    if not colors:
        if font_face is None:
            return engine_call(constructor, *arguments)
        # Clone immediately before the by-value constructor call. The native
        # wrapper is transferred to Rust and must not be freed here.
        face_clone = font_face._clone_for_text()
        if has_color_slot:
            return engine_call(constructor, *arguments, None, face_clone)
        return engine_call(constructor, *arguments, face_clone)
    if _new_text_color_batch is None:
        raise RuntimeError("Text range colors require Noon's shared Rust authoring runtime")
    batch = _new_text_color_batch()
    try:
        engine_call(batch.setBaseColor, base_color.red, base_color.green, base_color.blue, base_color.alpha)
        for selector, color in colors:
            engine_call(batch.push, selector, color.red, color.green, color.blue, color.alpha)
    except BaseException:
        batch.free()
        raise
    if font_face is None:
        # The by-value WASM argument transfers ownership. Rust drops it on
        # success or constructor failure; freeing it here would double-free.
        return engine_call(constructor, *arguments, batch)
    try:
        face_clone = font_face._clone_for_text()
    except BaseException:
        batch.free()
        raise
    # Both by-value WASM arguments transfer ownership. Rust drops them on
    # success or constructor failure; Python must not free either wrapper.
    return engine_call(constructor, *arguments, batch, face_clone)


def _as_color(value: object) -> _base.Color:
    if isinstance(value, _base.Color):
        return value
    raise TypeError("text color must be a Noon/Manim Color")


def _in_canonical_callback_phase(mobject: _base.Mobject) -> bool:
    """Inspect the existing property overlay without creating Text-local state."""

    # Lazy import avoids making Text initialization depend on updater
    # installation. Production installs the updater adapter after this module.
    import _manim_updaters

    return _manim_updaters._canonical_phase_context(mobject) is not None


def _text_sketch_arguments(options):
    from _manim_semantic_handles import _as_sketch_stroke

    stroke = _as_sketch_stroke(options.pop("stroke", None))
    return None if stroke is None else (stroke, options.pop("stroke_width", 3.5))


class _RetainedTextMobject(_base.Mobject):
    """Python wrapper for one shared semantic resource-backed text object."""

    def _bind_to_scene(self, scene: _base.Scene, *, key: str | None = None) -> object:
        if self._scene is scene and self._object is not None:
            return self._object
        return super()._bind_to_scene(scene, key=key)

    def _initialize_text(
        self,
        source: str,
        font_size: float,
        handle: object,
        color: _base.Color,
        opacity: float,
        *,
        presentation_applied: bool = False,
    ) -> None:
        opacity = _validated_opacity(opacity)

        # Do not call Mobject.__init__: that constructor requires legacy geometry.
        self._raw = None
        self._scene = None
        self._object = None
        self._source = source
        self._font_size = float(font_size)
        self._semantic_handle = handle
        self._semantic_handle_fresh = True
        if not presentation_applied:
            self.set_color(_as_color(color))
            self.set_opacity(opacity)

    @property
    def font_size(self) -> float:
        """The configured font size for the retained Typst text."""
        return self._font_size

    @property
    def source(self) -> str:
        """The Typst markup or math string used to create the mobject."""
        return self._source

    def source_parts_for(self, needle: str) -> tuple[TextSourcePart, ...]:
        """Return Rust-owned non-overlapping source matches in authored order."""

        if not isinstance(needle, str):
            raise TypeError("text source-part needle must be a string")
        handle = self._semantic_handle
        if not hasattr(handle, "textSourcePartsFor"):
            raise NotImplementedError(
                "text source-part queries require the shared Rust authoring handle"
            )
        return _copy_text_parts(engine_call(handle.textSourcePartsFor, needle))

    def text_parts(self) -> tuple[TextSourcePart, ...]:
        """Return the compiler-authored top-level partition in source order."""

        handle = self._semantic_handle
        if not hasattr(handle, "textParts"):
            raise NotImplementedError(
                "text indexing requires the shared Rust text-part handle"
            )
        return _copy_text_parts(engine_call(handle.textParts))

    @property
    def id(self) -> int:
        """The mounted text object's identity. Detached text raises AttributeError."""
        if self._object is None:
            raise AttributeError("detached text Mobject has no scene object id")
        return int(self._object.id)

    def _current_raw(self):
        raise TypeError("semantic text objects do not have legacy geometry snapshots")

    def _apply(self, raw):
        del raw
        raise TypeError("semantic text objects cannot be lowered through legacy geometry")

    def get_center(self) -> Any:
        """Return the center of the current text bounds."""
        return _base.Mobject.get_center(self)

    def shift(self, direction: object) -> _RetainedTextMobject:
        """Translate the text by a scene-space displacement."""
        _base.Mobject.shift(self, direction)
        return self

    def move_to(self, point: object, *args: Any, **kwargs: Any) -> _RetainedTextMobject:
        """Move the text to the given point. Edge alignment and other placement options are
        unsupported here.
        """
        if args or kwargs:
            raise NotImplementedError("text move_to currently supports point targets only")
        _base.Mobject.move_to(self, point)
        return self

    def center(self) -> _RetainedTextMobject:
        """Place the text bounds center at the scene origin."""
        return self.move_to(_base.ORIGIN)

    def set_x(self, x: float) -> _RetainedTextMobject:
        """Translate the text so its center has the given x coordinate."""
        _base.Mobject.set_x(self, x)
        return self

    def set_y(self, y: float) -> _RetainedTextMobject:
        """Translate the text so its center has the given y coordinate."""
        _base.Mobject.set_y(self, y)
        return self

    def scale(self, factor: float, **kwargs: Any) -> _RetainedTextMobject:
        """Resize the text proportionally with a finite, positive factor. Additional scale
        options are unsupported.
        """
        if kwargs:
            unsupported = ", ".join(sorted(kwargs))
            raise NotImplementedError(f"unsupported text scale option(s): {unsupported}")
        value = float(factor)
        if not math.isfinite(value) or value <= 0.0:
            raise ValueError("scale factor must be finite and positive")
        _base.Mobject.scale(self, value)
        return self

    def rotate(self, angle: float, *args: Any, **kwargs: Any) -> _RetainedTextMobject:
        """Rotate text by a finite angle in radians. Additional axis or pivot options are
        unsupported.
        """
        if args or kwargs:
            raise NotImplementedError("text rotate currently supports angle only")
        value = float(angle)
        if not math.isfinite(value):
            raise ValueError("rotation angle must be finite")
        _base.Mobject.rotate(self, value)
        return self

    def set_color(self, color: _base.Color, family: bool = True) -> _RetainedTextMobject:
        """Set the text's color. The compatibility family option is ignored."""
        del family
        value = _as_color(color)
        _base.Mobject.set_color(self, value)
        return self

    def set_opacity(self, opacity: float, family: bool = True) -> _RetainedTextMobject:
        """Set text opacity to a finite value from zero to one."""
        del family
        value = float(opacity)
        if not math.isfinite(value) or not 0.0 <= value <= 1.0:
            raise ValueError("opacity must be finite and between 0 and 1")
        if _in_canonical_callback_phase(self):
            _base.Mobject.set_opacity(self, value)
            return self
        # The shared semantic handler publishes through an active live session,
        # rejects a transferred lease, and mutates authored state only before handoff.
        _base.Mobject.set_object_opacity(self, value)
        return self


class _RetainedTypstMobject(_RetainedTextMobject):
    _math_mode = False

    def __init__(
        self,
        source: str,
        *,
        font_size: float = 48.0,
        color: _base.Color = _base.WHITE,
        **kwargs: Any,
    ) -> None:
        """Prepare retained text from Typst source with a font size, color, and optional opacity."""
        opacity = _validated_opacity(kwargs.pop("opacity", 1.0))
        sketch = _text_sketch_arguments(kwargs)
        if kwargs:
            unsupported = ", ".join(sorted(kwargs))
            raise NotImplementedError(f"unsupported Typst option(s): {unsupported}")
        if not isinstance(source, str) or source == "":
            raise ValueError("Typst source must be a non-empty string")
        font_size = _validated_font_size(font_size)
        color = _as_color(color)
        context = _text_authoring_context()
        if context is None:
            handle = _new_typst_handle(source, self._math_mode, font_size)
        else:
            handle = engine_call(
                context.createManimTypst,
                source,
                bool(self._math_mode),
                font_size,
                float(color.red),
                float(color.green),
                float(color.blue),
                float(color.alpha),
                opacity,
            )
            self._canonical_live_target_context = context
        self._initialize_text(
            source,
            font_size,
            handle,
            color,
            opacity,
            presentation_applied=context is not None,
        )

        if sketch is not None:
            self.set_stroke(*sketch)


class Typst(_RetainedTypstMobject):
    """Retained text typeset from Typst markup. The host needs the Typst text provider."""
    _math_mode = False


class MathTypst(_RetainedTypstMobject):
    """Retained math typeset from Typst math source. The host needs the Typst text provider."""
    _math_mode = True


class Text(_RetainedTextMobject):
    """Deterministic native plain text compiled and rendered entirely by Rust."""

    _markup = False

    def __init__(
        self,
        text: str,
        *,
        font: str | NativeFontFace = _DEFAULT_NATIVE_FONT,
        font_size: float = 48.0,
        line_spacing: float = -1.0,
        color: _base.Color = _base.WHITE,
        t2c=None,
        **kwargs: Any,
    ) -> None:
        """Create a shaped text mobject with a font family or prepared font face. Use t2c to
        color selected substrings.
        """
        colors = _text_colors(kwargs.pop("text2color", t2c))
        if self._markup and colors:
            raise NotImplementedError("MarkupText range colors must use foreground markup")
        opacity = _validated_opacity(kwargs.pop("opacity", 1.0))
        sketch = _text_sketch_arguments(kwargs)
        if kwargs:
            unsupported = ", ".join(sorted(kwargs))
            raise NotImplementedError(f"unsupported Text option(s): {unsupported}")
        font_family, font_face = _native_font_input(font)
        text, font_family, font_size, line_spacing = _validated_native_text_options(
            text, font_family, font_size, line_spacing
        )
        color = _as_color(color)
        context = _text_authoring_context()
        if context is None:
            handle = _new_native_text_handle(
                text,
                font_family,
                font_size,
                line_spacing,
                markup=self._markup,
                colors=colors,
                base_color=color,
                font_face=font_face,
            )
        else:
            constructor = (
                context.createManimMarkupText
                if self._markup
                else context.createManimText
            )
            handle = _invoke_native_text_constructor(
                constructor,
                (
                    text,
                    font_family,
                    font_size,
                    line_spacing,
                    float(color.red),
                    float(color.green),
                    float(color.blue),
                    float(color.alpha),
                    opacity,
                ),
                colors,
                color,
                font_face,
                has_color_slot=not self._markup,
            )
        self._font = font_family
        self._font_face = font_face
        self._line_spacing = float(line_spacing)
        if context is not None:
            self._canonical_live_target_context = context
        self._initialize_text(
            str(text),
            float(font_size),
            handle,
            color,
            opacity,
            presentation_applied=context is not None,
        )
        if sketch is not None:
            self.set_stroke(*sketch)
        from _manim_semantic_handles import _record_python_source_site
        _record_python_source_site(handle)

    @property
    def text(self) -> str:
        """The source string used for text shaping."""
        return self._source

    @property
    def font(self) -> str:
        """The configured font family or prepared font face."""
        return self._font

    @property
    def line_spacing(self) -> float:
        """The requested line spacing option. The default negative value uses normal spacing."""
        return self._line_spacing

    def get_center(self) -> Any:
        """Return the center of the rendered text bounds."""
        return _base.Mobject.get_center(self)

    @property
    def width(self) -> float:
        """The text bounds width in scene units. Unavailable during staged callbacks."""
        if _in_canonical_callback_phase(self):
            raise NotImplementedError(
                "canonical callback Text width requires a shared effective layout query"
            )
        return float(_base.Mobject.width.__get__(self, type(self)))

    @width.setter
    def width(self, value: float) -> None:
        """Scale text proportionally to a finite, positive width. Empty-width text cannot be
        resized this way.
        """
        target = float(value)
        current = self.width
        if not math.isfinite(target) or target <= 0.0:
            raise ValueError("Text width must be finite and positive")
        if current <= 0.0:
            raise ValueError("cannot set width of zero-width Text")
        self.scale(target / current)

    @property
    def height(self) -> float:
        """The text bounds height in scene units. Unavailable during staged callbacks."""
        if _in_canonical_callback_phase(self):
            raise NotImplementedError(
                "canonical callback Text height requires a shared effective layout query"
            )
        return float(_base.Mobject.height.__get__(self, type(self)))

    @height.setter
    def height(self, value: float) -> None:
        """Scale text proportionally to a finite, positive height. Empty-height text cannot
        be resized this way.
        """
        target = float(value)
        current = self.height
        if not math.isfinite(target) or target <= 0.0:
            raise ValueError("Text height must be finite and positive")
        if current <= 0.0:
            raise ValueError("cannot set height of zero-height Text")
        self.scale(target / current)

    def get_critical_point(self, direction: object) -> Any:
        """Return the text bounds point on the side selected by direction."""
        return _base.Mobject.get_critical_point(self, direction)


class MarkupText(Text):
    """Native text whose authored source is decoded as markup by Rust."""

    _markup = True
