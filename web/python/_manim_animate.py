"""Manim animation requests and chained `.animate` call-shape adaptation.

Python carries inert options and target handles. Shared Rust semantics owns
validation, activation, scheduling, lifecycle, and deterministic playback.
"""

from __future__ import annotations

import math
from typing import Any, Callable

import noon as _base
import _manim_compat as _compat
import _manim_rate_functions as _rate_functions


_PURE_YELLOW = _base.color_from_hex("#FFFF00")


def _store_animation_args(animation: object, kwargs: dict[str, Any]) -> None:
    """Attach Manim Animation kwargs for the shared option resolver.

    These inert requests carry Python call-shape metadata only. Validation and
    execution remain in the shared Rust option/animation operations.
    """

    animation.anim_args = dict(kwargs)


def _fade_authoring_options(
    target: object, kwargs: dict[str, Any]
) -> tuple[dict[str, Any], _base.Vec2, float, bool, _base.Vec2 | None]:
    """Separate `_Fade` endpoint options from generic Animation options.

    Manim resolves a Mobject ``target_position`` to a point during `_Fade.__init__`,
    while an explicitly supplied ``shift`` takes precedence over it. Keep that
    absolute point for Rust to resolve against activation-effective target layout;
    leave generic timing/rate options for the shared Rust option resolver.
    """

    if not isinstance(target, (_base.Mobject, _compat.Group)):
        raise TypeError("FadeIn/FadeOut target must be a Mobject or Group")

    animation_kwargs = dict(kwargs)
    shift = animation_kwargs.pop("shift", None)
    target_position = animation_kwargs.pop("target_position", None)
    scale_factor = float(animation_kwargs.pop("scale", 1.0))
    if not math.isfinite(scale_factor):
        raise ValueError("fade scale must be finite")

    point_target = False
    point = None
    if shift is not None:
        shift_vector = _base._as_vec2(shift)
    elif target_position is not None:
        if isinstance(target_position, (_base.Mobject, _compat.Group)):
            point = _base._as_vec2(target_position.get_center())
        else:
            point = _base._as_vec2(target_position)
        # Rust resolves the point against the activation-effective target layout.
        shift_vector = _base.Vec2()
        point_target = True
    else:
        shift_vector = _base.Vec2()

    return animation_kwargs, shift_vector, scale_factor, point_target, point


def _store_fade_options(
    animation: object,
    *,
    shift_vector: _base.Vec2,
    scale_factor: float,
    point_target: bool,
    point: _base.Vec2 | None,
) -> None:
    animation._fade_shift_vector = shift_vector
    animation._fade_scale_factor = scale_factor
    animation._fade_point_target = point_target
    animation._fade_point = point


class Transform:
    """Animate a source mobject toward another mobject's state while keeping the source identity."""
    def __init__(
        self,
        source: object,
        target: object,
        key: str | None = None,
        **kwargs: Any,
    ) -> None:
        """Choose the source and target states and optional timing for Scene.play."""
        self.source = source
        self.target = target
        self.key = key
        _store_animation_args(self, kwargs)


class MoveAlongPath:
    """Inert ManimCE path-motion request for the shared Rust timeline."""

    def __init__(self, mobject: object, path: object, **kwargs: Any) -> None:
        """Move a mobject or group along a vector path. The path is a mobject."""
        if not isinstance(mobject, (_base.Mobject, _compat.Group)):
            raise TypeError("MoveAlongPath target must be a Mobject or Group")
        if not isinstance(path, _base.Mobject):
            raise TypeError("MoveAlongPath path must be a retained Mobject")
        self.mobject = mobject
        self.path = path
        _store_animation_args(self, kwargs)


def _matrix_arguments(matrix: object):
    """Preserve rectangular row boundaries when marshalling a Rust matrix request."""
    try:
        raw_rows = list(matrix)
    except TypeError:
        raw_rows = [matrix]
    rows: list[list[object]] = []
    for raw_row in raw_rows:
        try:
            row = list(raw_row)
        except TypeError:
            row = [raw_row]
        rows.append(row)
    columns = len(rows[0]) if rows else 0
    if any(len(row) != columns for row in rows):
        raise ValueError("matrix rows must have equal lengths")
    values = [float(value) for row in rows for value in row]
    return rows, columns, values


class ApplyMatrix:
    """Inert ManimCE ``ApplyMatrix`` request for shared Rust pointwise target preparation."""

    def __init__(
        self,
        matrix: object,
        mobject: object,
        about_point: object = _base.ORIGIN,
        run_time: float = 3.0,
        **kwargs: Any,
    ) -> None:
        """Animate a matrix transform about the given scene point. The default duration is
        three seconds.
        """
        if not isinstance(mobject, (_base.Mobject, _compat.Group)):
            raise TypeError("ApplyMatrix target must be a Mobject or Group")
        self.matrix = matrix
        self.mobject = mobject
        self.source = mobject
        self.about_point = about_point
        animation_kwargs = dict(kwargs)
        animation_kwargs["run_time"] = float(run_time)
        _store_animation_args(self, animation_kwargs)


class CyclicReplace(Transform):
    """Inert ManimCE ``CyclicReplace`` request over shared family Transform."""

    def __init__(
        self,
        *mobjects: object,
        path_arc: float = math.pi / 2.0,
        **kwargs: Any,
    ) -> None:
        """Cycle objects through one another's positions along arcs. Pass an existing group
        or individual objects in order.
        """
        if len(mobjects) == 1 and isinstance(mobjects[0], (_compat.Group, _compat.VGroup)):
            group = mobjects[0]
        else:
            group = _compat.Group(*mobjects)
        self.group = group
        animation_kwargs = dict(kwargs)
        animation_kwargs["path_arc"] = float(path_arc)
        # Preserve Transform subclass/call-shape compatibility. The canonical
        # Scene adapter constructs the detached cyclic target at play begin.
        super().__init__(group, group, **animation_kwargs)


class Swap(CyclicReplace):
    """ManimCE alias for a two-entry ``CyclicReplace``."""


class Indicate:
    """Inert ManimCE ``Indicate`` request for shared Rust semantic playback."""

    def __init__(
        self,
        mobject: object,
        scale_factor: float = 1.2,
        color: _base.Color = _PURE_YELLOW,
        rate_func: object = _rate_functions.there_and_back,
        **kwargs: Any,
    ) -> None:
        """Pulse scale and color on the target. The default easing restores its original
        state at the end.
        """
        if not isinstance(mobject, (_base.Mobject, _compat.Group)):
            raise TypeError("Indicate target must be a Mobject or Group")
        factor = float(scale_factor)
        if not math.isfinite(factor):
            raise ValueError("Indicate scale_factor must be finite")

        self.mobject = mobject
        self.scale_factor = factor
        self.color = color
        animation_kwargs = dict(kwargs)
        animation_kwargs["rate_func"] = rate_func
        _store_animation_args(self, animation_kwargs)


class ReplacementTransform:
    """Transform a source into a target and replace the source with that target in the scene."""
    def __init__(
        self,
        source: object,
        target: object,
        key: str | None = None,
        **kwargs: Any,
    ) -> None:
        """Record the source and target of a scene-membership replacement and its animation
        options.
        """
        self.source = source
        self.target = target
        self.key = key
        _store_animation_args(self, kwargs)


class TransformFromCopy:
    """Animate from a copy while leaving the original source in place."""
    def __init__(
        self,
        source: object,
        target: object,
        key: str | None = None,
        **kwargs: Any,
    ) -> None:
        """Record the source to copy, the target state, and optional timing."""
        self.source = source
        self.target = target
        self.key = key
        _store_animation_args(self, kwargs)


class TransformMatchingShapes:
    """Inert ManimCE matching request; Rust owns activation-time correspondence."""

    def __init__(
        self,
        mobject: object,
        target_mobject: object,
        transform_mismatches: bool = False,
        fade_transform_mismatches: bool = False,
        key_map: dict[object, object] | None = None,
        **kwargs: Any,
    ) -> None:
        """Pair matching shapes in the source and target families. Explicit mismatch
        transforms and custom key mappings are unsupported.
        """
        if transform_mismatches:
            raise NotImplementedError(
                "TransformMatchingShapes transform_mismatches is not yet supported"
            )
        if fade_transform_mismatches:
            raise NotImplementedError(
                "TransformMatchingShapes fade_transform_mismatches is not yet supported"
            )
        if key_map is not None and not isinstance(key_map, dict):
            raise TypeError("TransformMatchingShapes key_map must be a dict or None")
        if key_map and type(self) is not TransformMatchingTex:
            raise NotImplementedError(
                "TransformMatchingShapes key_map is not supported"
            )
        if key_map and any(not isinstance(key, str) or not isinstance(value, str)
                           for key, value in key_map.items()):
            raise TypeError("TransformMatchingTex key_map must map strings to strings")
        self.mobject = mobject
        self.target_mobject = target_mobject
        self.source = mobject
        self.target = target_mobject
        self.transform_mismatches = False
        self.fade_transform_mismatches = False
        self.key_map = {} if key_map is None else dict(key_map)
        _store_animation_args(self, kwargs)


class TransformMatchingTex(TransformMatchingShapes):
    """Match retained TeX part families by compiler-authored source keys."""


class Create:
    """Reveal a supported drawable, introducing it to the scene when needed."""
    def __init__(self, target: object, key: str | None = None, **kwargs: Any) -> None:
        """Choose the drawable to reveal and the optional scene key and timing."""
        self.target = target
        self.key = key
        _store_animation_args(self, kwargs)


class Uncreate(Create):
    """Hide a supported drawable by reversing its reveal."""
    def __init__(
        self,
        target: object,
        key: str | None = None,
        reverse_rate_function: bool = True,
        remover: bool = True,
        **kwargs: Any,
    ) -> None:
        """Configure the reverse reveal. The default removes the target when the animation
        finishes.
        """
        super().__init__(target, key, **kwargs)
        self.reverse_rate_function = bool(reverse_rate_function)
        self.remover = bool(remover)


class FadeIn:
    """Transition to a drawable's intended opacity, optionally moving or scaling it as it
    appears.
    """
    def __init__(self, target: object, key: str | None = None, **kwargs: Any) -> None:
        """Choose a target and optional starting shift, scale, or target position for the fade."""
        animation_kwargs, shift_vector, scale_factor, point_target, point = (
            _fade_authoring_options(target, kwargs)
        )
        self.target = target
        self.key = key
        _store_animation_args(self, animation_kwargs)
        _store_fade_options(
            self,
            shift_vector=shift_vector,
            scale_factor=scale_factor,
            point_target=point_target,
            point=point,
        )


class FadeOut:
    """Fade a drawable away and remove it when the animation completes by default."""
    def __init__(self, target: object, key: str | None = None, **kwargs: Any) -> None:
        """Choose a target and optional ending shift, scale, or target position for the fade."""
        animation_kwargs, shift_vector, scale_factor, point_target, point = (
            _fade_authoring_options(target, kwargs)
        )
        self.target = target
        self.key = key
        _store_animation_args(self, animation_kwargs)
        _store_fade_options(
            self,
            shift_vector=shift_vector,
            scale_factor=scale_factor,
            point_target=point_target,
            point=point,
        )


class ScaleInPlace:
    """Defer shared target construction until play begins, like Manim ApplyMethod."""

    def __init__(self, mobject: object, scale_factor: float, **kwargs: Any) -> None:
        """Animate positive scaling on a mobject or group around its center."""
        if not isinstance(mobject, (_base.Mobject, _compat.Group)):
            raise TypeError("ScaleInPlace target must be a Mobject or Group")
        factor = float(scale_factor)
        if not math.isfinite(factor):
            raise ValueError("scale factor must be finite")
        self.source = mobject
        self.mobject = mobject
        self.scale_factor = factor
        self.anim_args = dict(kwargs)


class ShrinkToCenter:
    """Inert request for the shared Rust scale-to-center removal lifecycle."""

    _canonical_affine_lifecycle = "shrink"

    def __init__(self, mobject: object, **kwargs: Any) -> None:
        """Animate a single mobject shrinking into its own center. Groups are unsupported."""
        if isinstance(mobject, (_compat.Group, _compat.VGroup)):
            raise NotImplementedError("ShrinkToCenter currently supports one leaf Mobject")
        if not isinstance(mobject, _base.Mobject):
            raise TypeError("ShrinkToCenter target must be a Mobject")
        self.mobject = mobject
        self.anim_args = dict(kwargs)



class _AnimateBuilderMixin:
    """Mirror Manim's callable/chained ``_AnimationBuilder`` contract."""

    source: object
    target: object
    mobject: object
    anim_args: dict[str, Any]
    cannot_pass_args: bool
    is_chaining: bool

    def _initialize_builder(self, source: object) -> None:
        self.source = source
        self.mobject = source
        self.target = source._copy_for_animate_target()
        self.anim_args = {}
        self.cannot_pass_args = False
        self.is_chaining = False

    def __call__(self, **kwargs: Any):
        if self.cannot_pass_args:
            raise ValueError(
                "Animation arguments must be passed before accessing methods and can only be passed once"
            )
        self.anim_args = dict(kwargs)
        self.cannot_pass_args = True
        return self

    def __getattr__(self, name: str) -> Callable[..., Any]:
        if name.startswith("_"):
            raise AttributeError(name)
        target_attribute = getattr(self.target, name)
        if not callable(target_attribute):
            raise AttributeError(f"{name} is not an animatable method")

        # Manim prevents animation arguments from being supplied after the first
        # method is accessed, even before the returned method proxy is invoked.
        self.is_chaining = True
        self.cannot_pass_args = True

        def invoke(*args: Any, **kwargs: Any):
            result = target_attribute(*args, **kwargs)
            if result is not None and result is not self.target:
                raise TypeError(
                    f"animate.{name} must be a mutating method returning self or None"
                )
            return self

        return invoke


class _AlignedAnimationBuilder(_AnimateBuilderMixin):
    def __init__(self, source: _base.Mobject) -> None:
        # Manim allows ``self.play(Circle().animate...)``.
        # Binding happens when Scene.play compiles the animation.
        self._initialize_builder(source)


class _AlignedGroupAnimationBuilder(_AnimateBuilderMixin):
    def __init__(self, source: _compat.Group) -> None:
        self._initialize_builder(source)
