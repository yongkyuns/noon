"""Bind geometry handles directly into the shared Rust Scene.

Static geometry lowers to one ExecutionSession in the authoring worker. Python
keeps derived identity metadata; geometry values are projected only for explicit
diagnostic exports. Binding never materializes a Python-owned scene.
"""

from __future__ import annotations

import copy
import inspect
import json
import math
import sys
from dataclasses import dataclass
from typing import Any

import _manim_typst as _typst
import _manim_animation_options as _options
import _manim_animate as _animate
import _manim_compat as _compat
import _manim_composition as _composition
import _manim_draw_border_then_fill as _draw_border_then_fill
import _manim_family_creation as _family_creation
import _manim_indication as _indication
import _manim_lifecycle as _lifecycle
import _manim_rate_functions as _rate_functions
import _manim_reactive as _reactive
import _manim_semantic_handles as _semantic_handles
from _manim_source_execution import (
    PORTABLE_SCENE_METHODS,
    PORTABLE_SPATIAL_METHODS,
    PORTABLE_VECTOR_METHODS,
    cooperative_source_yield_active,
    current_source_invocation,
)
from _noon_errors import engine_await, engine_call, is_effect_preparation_required, raise_engine_error
from _noon_host import array_value, encode_callback, decode_callback
import _noon_ir as _ir
import noon as _base

try:
    from _noon_host import noonCreateCanonicalAuthoringSceneContext as _create_context
except ImportError:  # pragma: no cover - native import smoke only
    _create_context = None

_ASYNC_CONTINUATION_MODE = "_noon_async_continuation_mode"
_ASYNC_CONTINUATION_PENDING = "_noon_async_continuation_pending"
_SYNCHRONOUS_CONTINUATION_MODE = "_noon_synchronous_continuation_mode"
_PORTABLE_CONSTRUCT_MODE = "_noon_portable_construct_mode"
_PORTABLE_BARRIER_CALL = "_noon_portable_barrier_call"
_PORTABLE_HELPERS = "_noon_portable_helpers"
_DEFAULT_SYNCHRONOUS_CONTINUATION_CANDIDATE = (
    "_noon_default_synchronous_continuation_candidate"
)


def _json(value: object) -> str:
    # Encode tokens for the existing host-callback bridge.
    return encode_callback(value)


def _context(scene: _base.Scene):
    context = getattr(scene, "_canonical_authoring_context", None)
    if context is not None:
        return context
    if _create_context is None:
        raise RuntimeError(
            "shared semantic authoring requires the Noon browser Rust/WASM context"
        )
    context = _create_context()
    scene._canonical_authoring_context = context
    return context


@dataclass(frozen=True)
class _TypedBindingReservation:
    object: _ir.Object
    key: str
    reuse_existing_identity: bool = False


def _reserve_typed_binding(
    mobject: _base.Mobject,
    scene: _base.Scene,
    handle: object,
    key: str | None,
    *,
    object_id: int | None = None,
) -> _TypedBindingReservation:
    if mobject._scene is not None:
        if mobject._scene is scene:
            raise ValueError("Mobject is already bound to this Scene")
        raise ValueError("Mobject already belongs to another Scene")

    # A completed canonical FadeOut removes shared root membership but retains
    # the semantic handle and this wrapper's derived ObjectId. Re-adding that
    # exact handle reuses its original wrapper identity on re-entry.
    prior = getattr(mobject, "_object", None)
    if prior is not None and prior.id in scene._binding_handles:
        prior_key = scene._object_keys.get(prior.id)
        prior_handle = scene._binding_handles[prior.id]
        if prior_key is not None and prior_handle is handle:
            if key is not None and _ir._authoring_key("key", key, prior_key) != prior_key:
                raise ValueError("a re-added canonical Mobject keeps its existing key")
            return _TypedBindingReservation(
                prior, prior_key, reuse_existing_identity=True
            )

    object_id = scene._next_object_id if object_id is None else object_id
    authoring_key = _ir._authoring_key("key", key, f"@object:{object_id}")
    if object_id in scene._object_keys:
        raise ValueError(f"canonical wrapper object identity is already bound: {object_id}")
    if authoring_key in scene._object_key_ids:
        raise ValueError(f"duplicate object key: {authoring_key}")

    return _TypedBindingReservation(
        _ir.Object(object_id, scene._owner), authoring_key
    )


def _commit_typed_binding(
    mobject: _base.Mobject,
    scene: _base.Scene,
    reservation: _TypedBindingReservation,
    handle: object,
) -> _ir.Object:
    """Commit derived wrapper bookkeeping after the shared Rust bind succeeded."""
    obj = reservation.object
    if reservation.reuse_existing_identity:
        mobject._bind(scene, obj)
        return obj
    scene._object_keys[obj.id] = reservation.key
    scene._object_key_ids[reservation.key] = obj.id
    scene._next_object_id = obj.id + 1
    _record_mobject_binding(mobject, scene, obj, handle)
    return obj


def _bind_mobject(self: _base.Mobject, scene: _base.Scene, *, key=None):
    handle = getattr(self, "_semantic_handle", None)
    if handle is None:
        raise NotImplementedError("shared Scene binding requires a typed semantic Mobject")
    reservation = _reserve_typed_binding(self, scene, handle, key)
    context = _context(scene)
    engine_call(context.bindMobject, str(reservation.object.id), handle, operation="Scene.add")
    return _commit_typed_binding(self, scene, reservation, handle)


def _set_viewer_draggable(
    scene: _base.Scene, mobject: _base.Mobject, enabled: bool
) -> _base.Scene:
    if not isinstance(mobject, _base.Mobject):
        raise TypeError("Scene.set_viewer_draggable expects a Mobject")
    if mobject._scene is not scene:
        raise ValueError("viewer drag target must belong to this Scene")
    handle = getattr(mobject, "_semantic_handle", None)
    if handle is None or not bool(getattr(mobject, "_semantic_handle_fresh", False)):
        raise RuntimeError("viewer drag target requires a current semantic handle")
    engine_call(
        _context(scene).setViewerDraggable, handle, bool(enabled),
        operation="Scene.set_viewer_draggable",
    )
    return scene


def _set_translation_drag_targets(
    scene: _base.Scene, *mobjects: _base.Mobject
) -> _base.Scene:
    """Declare source-owned drag eligibility through the canonical Rust context."""
    handles = []
    seen = set()
    for mobject in mobjects:
        if not isinstance(mobject, _base.Mobject):
            raise TypeError("Scene.set_drag_targets expects Mobjects")
        if mobject._scene is not scene:
            raise ValueError("translation drag target must belong to this Scene")
        handle = getattr(mobject, "_semantic_handle", None)
        if handle is None or not bool(getattr(mobject, "_semantic_handle_fresh", False)):
            raise RuntimeError("translation drag target requires a current semantic handle")
        if id(handle) in seen:
            raise ValueError("translation drag targets must be unique")
        seen.add(id(handle))
        handles.append(handle)
    context = _context(scene)
    batch = engine_call(
        context.beginMembershipBatch,
        "add",
        operation="Scene.set_drag_targets",
    )
    for handle in handles:
        engine_call(
            batch.appendMobject,
            "",
            handle,
            operation="Scene.set_drag_targets",
        )
    engine_call(
        context.setTranslationDragTargets,
        batch,
        operation="Scene.set_drag_targets",
    )
    return scene


def _semantic_wrapper_key(value: object) -> str:
    if not isinstance(value, (_base.Mobject, _compat.Group)):
        raise TypeError("Scene membership accepts Mobjects and Groups")
    handle = getattr(value, "_semantic_family_handle", None)
    if handle is None:
        handle = getattr(value, "_semantic_handle", None)
    if handle is None:
        raise NotImplementedError(
            "standard Scene membership requires an ordinary typed Mobject or Group"
        )
    return f"{int(handle.semanticSlot)}:{int(handle.semanticGeneration)}"


def _membership_registry(scene: _base.Scene) -> dict[str, object]:
    registry = getattr(scene, "_canonical_membership_wrappers", None)
    if registry is None:
        registry = scene._canonical_membership_wrappers = {}
    return registry


def _register_membership_wrappers(
    scene: _base.Scene, value: object, *, registry: dict[str, object] | None = None
) -> None:
    if registry is None:
        registry = _membership_registry(scene)
    registry[_semantic_wrapper_key(value)] = value
    if _semantic_handles._is_shared_family(value):
        # Keep the family's mutation owner even when it has no leaf wrappers.
        value._canonical_live_target_context = _context(scene)
        for member in value.submobjects:
            _register_membership_wrappers(scene, member, registry=registry)


def _membership_wrapper_leaves(candidate: object):
    """Visit affected Python identities; Rust alone decides scene membership."""
    if _semantic_handles._is_shared_family(candidate):
        for child in candidate.submobjects:
            yield from _membership_wrapper_leaves(child)
    elif isinstance(candidate, _base.Mobject):
        yield candidate


def _membership_leaf_bindings(
    scene: _base.Scene,
    batch: object,
    value: object,
    *,
    next_object_id: int,
    key_binding: tuple[str, str] | None,
    binding_reservations: dict[str, _TypedBindingReservation],
) -> tuple[int, list[tuple[_base.Mobject, _TypedBindingReservation, object]]]:
    # This walk reserves Python wrapper IDs only. The family handle below remains
    # the sole membership/order input; Rust resolves authoritative family leaves.
    leaves = list(_membership_wrapper_leaves(value))
    # An empty family still has a semantic root. It needs no Python leaf IDs;
    # appendFamily below lets Rust decide its admission and later growth.
    reservations = []
    for member in leaves:
        handle = getattr(member, "_semantic_handle", None)
        if handle is None:
            raise NotImplementedError(
                "standard Scene membership does not support retained-only Mobjects"
            )
        semantic_key = _semantic_wrapper_key(member)
        if member._scene is not None and member._scene is not scene:
            raise ValueError("Mobject already belongs to another Scene")
        if semantic_key in binding_reservations:
            continue
        # The designated leaf may first occur inside a Group. Resolve its key
        # on that first binding, before deduplicating later wrapper occurrences.
        key = (
            key_binding[1]
            if key_binding is not None and semantic_key == key_binding[0]
            else None
        )
        if member._scene is scene:
            existing_key = scene._object_keys[member._object.id]
            if key is not None and _ir._authoring_key("key", key, existing_key) != existing_key:
                raise ValueError("a re-added canonical Mobject keeps its existing key")
            reservation = _TypedBindingReservation(
                member._object,
                scene._object_keys[member._object.id],
                reuse_existing_identity=True,
            )
        else:
            reservation = _reserve_typed_binding(
                member,
                scene,
                handle,
                key,
                object_id=next_object_id,
            )
            if not reservation.reuse_existing_identity:
                next_object_id += 1
            reservations.append((member, reservation, handle))
        binding_reservations[semantic_key] = reservation
        engine_call(batch.reserveMobjectBinding, str(reservation.object.id), handle, operation="Scene.membership")
    return next_object_id, reservations


def _append_membership_value(
    scene: _base.Scene,
    batch: object,
    value: object,
    *,
    next_object_id: int,
    binding_reservations: dict[str, _TypedBindingReservation],
    reserve_bindings: bool,
    key_binding: tuple[str, str] | None = None,
) -> tuple[int, list[tuple[_base.Mobject, _TypedBindingReservation, object]]]:
    reservations = []
    if reserve_bindings:
        next_object_id, reservations = _membership_leaf_bindings(
            scene,
            batch,
            value,
            next_object_id=next_object_id,
            key_binding=key_binding,
            binding_reservations=binding_reservations,
        )
    if _semantic_handles._is_shared_family(value):
        family = getattr(value, "_semantic_family_handle", None)
        engine_call(batch.appendFamily, family, operation="Scene.membership")
    elif isinstance(value, _base.Mobject):
        handle = getattr(value, "_semantic_handle", None)
        if handle is None:
            raise NotImplementedError(
                "standard Scene membership does not support retained-only Mobjects"
            )
        object_id = ""
        if reserve_bindings:
            # A preceding Group may already have reserved this unbound leaf.
            # Reuse that identity without committing any Python wrapper early.
            object_id = str(binding_reservations[_semantic_wrapper_key(value)].object.id)
        engine_call(batch.appendMobject, object_id, handle, operation="Scene.membership")
    else:
        raise TypeError("Scene membership accepts Mobjects and Groups")
    return next_object_id, reservations


def _sync_membership_wrapper_attachments(
    scene: _base.Scene, kind: str, values: tuple[object, ...]
) -> None:
    if kind in {"add", "add_foreground", "remove_foreground"}:
        return
    context = _context(scene)
    # Clear affects every root; other operations only reconsider their old targets.
    candidates = (
        _membership_registry(scene).values()
        if kind == "clear"
        else (
            leaf
            for value in (values[:1] if kind == "replace" else values)
            for leaf in _membership_wrapper_leaves(value)
        )
    )
    seen = set()
    for wrapper in candidates:
        if _semantic_handles._is_shared_family(wrapper) or wrapper._scene is not scene:
            continue
        semantic_key = _semantic_wrapper_key(wrapper)
        if semantic_key in seen:
            continue
        seen.add(semantic_key)
        if kind == "clear" or not bool(engine_call(context.containsMobject, wrapper._semantic_handle, operation="Scene.membership")):
            # A removed wrapper keeps its stable semantic identity. Preserve the
            # session that owns that identity so a later copy/animate target and
            # its edits publish through the same semantic/runtime revision.
            wrapper._canonical_live_target_context = context
            wrapper._scene = None


def _associate_published_wrappers(
    scene: _base.Scene, entries: tuple[object, ...], *, operation: str
) -> None:
    """Associate Python wrappers with membership already published by Rust."""
    if not entries:
        return
    context = _context(scene)
    wrappers: dict[str, object] = {}
    for entry in entries:
        _register_membership_wrappers(scene, entry, registry=wrappers)
    batch = engine_call(context.beginMembershipBatch, "add", operation=operation)
    next_object_id = scene._next_object_id
    reservations = []
    detached = []
    binding_reservations: dict[str, _TypedBindingReservation] = {}
    for wrapper in wrappers.values():
        if _semantic_handles._is_shared_family(wrapper):
            continue
        if wrapper._scene is not None and wrapper._scene is not scene:
            raise ValueError("completion wrapper belongs to another Scene")
        present = bool(engine_call(
            context.containsMobject, wrapper._semantic_handle, operation=operation
        ))
        if present:
            next_object_id, appended = _membership_leaf_bindings(
                scene, batch, wrapper, next_object_id=next_object_id,
                key_binding=None, binding_reservations=binding_reservations,
            )
            reservations.extend(appended)
        elif wrapper._scene is scene:
            detached.append(wrapper)
    # This validates the entire binding batch against published Rust membership.
    # It does not add/remove objects, relower, or repeat matching cleanup.
    engine_call(context.associatePublishedMobjects, batch, operation=operation)
    for wrapper, reservation, handle in reservations:
        _commit_typed_binding(wrapper, scene, reservation, handle)
    _membership_registry(scene).update(wrappers)
    for wrapper in detached:
        wrapper._canonical_live_target_context = context
        wrapper._scene = None


def _canonical_connect(scene, start, end, start_anchor, end_anchor, kind, reference_endpoints, color):
    if any(not isinstance(obj, _base.Mobject) or _semantic_handles._is_shared_family(obj)
           for obj in (start, end)):
        raise TypeError("connect requires two planar shape objects")
    if not isinstance(kind, str):
        raise TypeError("kind must be a string")
    if not isinstance(reference_endpoints, bool):
        raise TypeError("reference_endpoints must be a bool")
    ax, ay = start_anchor
    bx, by = end_anchor
    context = _context(scene)
    options = (reference_endpoints,) if reference_endpoints or color is not None else ()
    if color is not None:
        options += (color.red, color.green, color.blue, color.alpha)
    handle = engine_call(context.connect, start._semantic_handle, end._semantic_handle,
                         float(ax), float(ay), float(bx), float(by), kind, *options,
                         operation="Scene.connect")
    group = object.__new__(_compat.VGroup)
    if not reference_endpoints:
        group._semantic_member_wrappers = {_semantic_wrapper_key(obj): obj for obj in (start, end)}
    leaf_type = _compat.Line if kind == "line" else None
    return _semantic_handles._attach_shared_family(group, handle, context, leaf_type=leaf_type)


def _canonical_video(scene, source, start_time, source_start, source_end, height):
    context = _context(scene)
    timing = (
        float(start_time), float(source_start),
        None if source_end is None else float(source_end), float(height),
    )
    if hasattr(context, "createVideo"):
        from os import fspath

        handle = engine_call(context.createVideo, fspath(source), *timing, operation="Scene.video")
    else:
        from _noon_video import VideoSource

        if not isinstance(source, VideoSource):
            raise TypeError("choose an MP4 with Video file and await VideoSource.from_upload()")
        from _noon_host import noonPlaceUploadedVideo

        handle = engine_call(noonPlaceUploadedVideo, context, source._handle, *timing, operation="Scene.video")
    video = object.__new__(_base.Mobject)
    _semantic_handles._attach_shared_handle(video, handle)
    _associate_published_wrappers(scene, (video,), operation="Scene.video")
    return video


def _canonical_scene_mobjects(scene: _base.Scene) -> list[object]:
    from _manim_updaters import active_callback_membership_context

    callback = active_callback_membership_context(scene)
    if callback is not None:
        keys = callback.membership_root_keys()
        if keys is not None:
            wrappers = dict(_membership_registry(scene))
            wrappers.update(callback._membership_wrappers)
            return [wrappers[key] for key in keys if key in wrappers]
    registry = _membership_registry(scene)
    return [
        registry[str(key)]
        for key in engine_call(_context(scene).rootMembershipKeys, operation="Scene.mobjects")
        if str(key) in registry
    ]


def _canonical_scene_foreground_mobjects(scene: _base.Scene) -> list[object]:
    """Project the shared Rust declaration back to already-known Python wrappers."""
    registry = _membership_registry(scene)
    return [
        registry[str(key)]
        for key in engine_call(
            _context(scene).rootForegroundKeys, operation="Scene.foreground_mobjects"
        )
        if str(key) in registry
    ]


def _canonical_edit_membership(
    scene: _base.Scene,
    kind: str,
    values: tuple[object, ...] = (),
    *,
    key: str | None = None,
    spatial_domain: str | None = None,
):
    from _manim_updaters import active_callback_membership_context

    callback = active_callback_membership_context(scene)
    if callback is not None:
        if spatial_domain is not None:
            raise NotImplementedError("spatial membership requires an ordinary continuation boundary")
        _stage_callback_membership(scene, callback, kind, values, key=key)
        return
    if key is not None and (
        kind != "add"
        or len(values) != 1
        or not isinstance(values[0], _base.Mobject)
    ):
        raise ValueError("an explicit key requires one ordinary Mobject add")
    key_binding = None if key is None else (_semantic_wrapper_key(values[0]), key)
    context = _context(scene)
    batch = engine_call(context.beginMembershipBatch, kind, operation="Scene." + kind)
    if spatial_domain is not None:
        engine_call(batch.setSpatialDomain, spatial_domain, operation="Scene.spatial_membership")
    next_object_id = scene._next_object_id
    reservations = []
    binding_reservations: dict[str, _TypedBindingReservation] = {}
    request_keys = set()
    for value in values:
        request_key = _semantic_wrapper_key(value)
        if request_key in request_keys:
            raise ValueError("membership request contains a duplicate Mobject or Group")
        request_keys.add(request_key)
        next_object_id, appended = _append_membership_value(
            scene,
            batch,
            value,
            next_object_id=next_object_id,
            binding_reservations=binding_reservations,
            reserve_bindings=kind in {"add", "add_foreground", "replace"},
            key_binding=key_binding,
        )
        reservations.extend(appended)
    # Existing-key checks cannot see other speculative reservations. Detect
    # explicit/default key collisions within this batch before Rust publication.
    if len({item.key for item in binding_reservations.values()}) != len(binding_reservations):
        raise ValueError("duplicate object key in membership batch")
    pending = engine_call(context.editMembership, batch, operation="Scene." + kind)

    def commit():
        for member, reservation, handle in reservations:
            _commit_typed_binding(member, scene, reservation, handle)
        for value in values:
            _register_membership_wrappers(scene, value)
        _sync_membership_wrapper_attachments(scene, kind, values)

    return _complete_prepared_publication(scene, context, pending, commit, None)


def _complete_prepared_publication(scene, context, pending, commit, result):
    if pending is None:
        commit()
        return result
    if not (_async_continuation_active(scene) or _synchronous_continuation_active(scene)):
        pending.free()
        raise RuntimeError("shader-bearing membership requires a portable or async source barrier")
    from _noon_host import noonPrepareSemanticEffects

    async def publish():
        await engine_await(noonPrepareSemanticEffects(context, pending), operation="membership")

    if _async_continuation_active(scene):
        return _SemanticContinuationAwaitable(scene, commit, operation=publish, result=result)
    from _noon_host import wait_sync as run_sync
    engine_call(run_sync, noonPrepareSemanticEffects(context, pending), operation="membership")
    commit()
    return result


def _stage_callback_membership(
    scene: _base.Scene,
    callback: object,
    kind: str,
    values: tuple[object, ...],
    *,
    key: str | None,
) -> None:
    """Stage one callback-local membership operation through the Rust collector.

    Existing typed handles retain their original provenance. One newly created
    provisional geometry Mobject may be admitted through its phase-bound local token; its
    normal semantic handle and Python binding appear only after the shared
    callback publication succeeds. Groups, keys, foreground, and reorders stay
    outside this initial provisional slice.
    """
    if kind not in {"add", "remove", "clear"}:
        raise NotImplementedError(
            "canonical callbacks currently stage Scene.add, Scene.remove, and Scene.clear"
        )
    if key is not None:
        raise NotImplementedError(
            "canonical callback membership does not support provisional keyed construction"
        )
    provisional = [
        (value, getattr(value, "_callback_provisional_handle", None),
         getattr(value, "_callback_provisional_context", None))
        for value in values
    ]
    if any(handle is not None for _, handle, _ in provisional):
        if kind != "add":
            raise NotImplementedError(
                "canonical callback provisional Mobjects currently support Scene.add only"
            )

        # Validate the complete mixed argument list before a Rust admission is
        # staged. The one batch below then gives Rust every original and local
        # target at once, so a caught bad argument cannot retain an earlier
        # member from this source-level Scene.add call.
        seen: set[str] = set()
        entries: list[tuple[_base.Mobject, object | None, object | None]] = []
        provisional_bindings: list[tuple[_base.Mobject, object, object, str]] = []
        for member, provisional_handle, owner in provisional:
            if not isinstance(member, _base.Mobject):
                raise NotImplementedError(
                    "canonical callback membership currently accepts Mobjects only"
                )
            if provisional_handle is not None:
                if owner is not callback:
                    raise RuntimeError("callback provisional Mobject belongs to another callback phase")
                identity = callback.provisional_membership_key(provisional_handle)
                reservation = callback.reserve_provisional_binding(
                    scene, member, provisional_handle
                )
                provisional_bindings.append((member, provisional_handle, reservation, identity))
                entries.append((member, None, provisional_handle))
            else:
                if member._object is None or member._object.id not in scene._binding_handles:
                    raise NotImplementedError(
                        "callback membership Mobject requires a bound typed semantic handle"
                    )
                if member._scene is not None and member._scene is not scene:
                    raise ValueError("callback membership Mobject belongs to another Scene")
                handle = getattr(member, "_semantic_handle", None)
                if handle is None:
                    raise RuntimeError("callback membership Mobject requires a typed semantic handle")
                identity = _semantic_wrapper_key(member)
                entries.append((member, handle, None))
            if identity in seen:
                raise ValueError("membership request contains a duplicate Mobject")
            seen.add(identity)

        batch = engine_call(
            _context(scene).beginMembershipBatch,
            "add",
            operation="callback.membership",
        )
        try:
            for _, handle, provisional_handle in entries:
                if provisional_handle is None:
                    engine_call(batch.appendMobject, "", handle, operation="callback.membership")
                else:
                    engine_call(
                        batch.appendCallbackProvisional,
                        provisional_handle,
                        operation="callback.provisional_membership",
                    )
        except Exception:
            batch.free()
            raise

        def finalize() -> None:
            resolved = [
                (member, callback.resolve_provisional(provisional_handle), reservation, local_key)
                for member, provisional_handle, reservation, local_key in provisional_bindings
            ]
            bindings = engine_call(_context(scene).beginMembershipBatch, "add")
            for _, handle, reservation, _ in resolved:
                engine_call(bindings.reserveMobjectBinding, str(reservation.object.id), handle)
            callback.associate_published(bindings)
            registry = _membership_registry(scene)
            for member, handle, provisional_handle in entries:
                if provisional_handle is None:
                    member._bind(scene, member._object)
                    registry[_semantic_wrapper_key(member)] = member
            for member, handle, reservation, local_key in resolved:
                _semantic_handles._attach_shared_handle(member, handle)
                _commit_typed_binding(member, scene, reservation, handle)
                member._canonical_live_target_context = _context(scene)
                registry[_semantic_wrapper_key(member)] = member
                del member._callback_provisional_handle
                del member._callback_provisional_context
                callback._membership_wrappers.pop(local_key, None)

        callback.stage_membership(batch, finalize)
        for member, _, _, local_key in provisional_bindings:
            callback._membership_wrappers[local_key] = member
        for member, handle, _ in entries:
            if handle is not None:
                callback._membership_wrappers[_semantic_wrapper_key(member)] = member
        return
    members: list[tuple[_base.Mobject, object]] = []
    for value in values:
        if not isinstance(value, _base.Mobject):
            raise NotImplementedError(
                "canonical callback membership currently accepts existing Mobjects only"
            )
        if value._object is None or value._object.id not in scene._binding_handles:
            raise NotImplementedError(
                "canonical callback membership cannot bind provisional Mobjects"
            )
        if value._scene is not None and value._scene is not scene:
            raise ValueError("callback membership Mobject belongs to another Scene")
        handle = getattr(value, "_semantic_handle", None)
        if handle is None:
            raise RuntimeError("callback membership Mobject requires a typed semantic handle")
        members.append((value, handle))
    if kind == "clear" and members:
        raise ValueError("Scene.clear does not accept membership arguments")
    batch = engine_call(
        _context(scene).beginMembershipBatch,
        kind,
        operation="callback.membership",
    )
    try:
        for _, handle in members:
            engine_call(batch.appendMobject, "", handle, operation="callback.membership")
    except Exception:
        batch.free()
        raise

    def finalize() -> None:
        registry = _membership_registry(scene)
        if kind == "add":
            for member, _ in members:
                member._bind(scene, member._object)
                registry[_semantic_wrapper_key(member)] = member
        elif kind == "remove":
            for member, _ in members:
                if member._scene is scene:
                    member._canonical_live_target_context = _context(scene)
                    member._scene = None
        else:
            for member in registry.values():
                if isinstance(member, _base.Mobject) and member._scene is scene:
                    member._canonical_live_target_context = _context(scene)
                    member._scene = None

    callback.stage_membership(batch, finalize)
    if kind == "add":
        for member, _ in members:
            callback._membership_wrappers[_semantic_wrapper_key(member)] = member


def _bind_camera_frame(scene: _base.Scene, mobject: _base.Mobject) -> _ir.Object:
    """Bind one context-created semantic camera without constructing Python geometry state."""
    if getattr(mobject, "_scene", None) is not None:
        raise ValueError("camera frame is already bound")
    object_id = scene._next_object_id
    authoring_key = _ir._authoring_key("key", None, f"@object:{object_id}")
    if object_id in scene._object_keys or authoring_key in scene._object_key_ids:
        raise ValueError("camera frame wrapper identity is already bound")
    reservation = _TypedBindingReservation(
        _ir.Object(object_id, scene._owner), authoring_key
    )
    handle = engine_call(_context(scene).createCameraFrame, str(object_id), operation="Scene.camera")
    _semantic_handles._attach_shared_handle(mobject, handle)
    return _commit_typed_binding(mobject, scene, reservation, handle)


def _bind_zoomed_view(
    scene: _base.Scene,
    camera_frame: _base.Mobject,
    display: _base.Mobject,
    *,
    display_height: float,
    display_width: float,
    display_center: _base.Vec2 | None,
    display_corner: _base.Vec2,
    display_corner_buff: float,
    camera_frame_start: _base.Vec2,
    zoom_factor: float,
    camera_frame_stroke_width: float,
    image_frame_stroke_width: float,
    capture_own_display: bool,
):
    """Bind one Rust-authored inset pair without mirroring its geometry in Python."""
    if camera_frame is display:
        raise ValueError("zoomed camera frame and display must be distinct wrappers")
    if camera_frame._scene is not None or display._scene is not None:
        raise ValueError("zoomed-view wrappers are already bound")
    context = _context(scene)
    frame_id = scene._next_object_id
    display_id = frame_id + 1
    frame_reservation = _reserve_typed_binding(
        camera_frame, scene, object(), None, object_id=frame_id
    )
    display_reservation = _reserve_typed_binding(
        display, scene, object(), None, object_id=display_id
    )
    center_x = None if display_center is None else float(display_center.x)
    center_y = None if display_center is None else float(display_center.y)
    view = engine_call(
        context.createZoomedView,
        str(frame_id),
        str(display_id),
        float(display_height),
        float(display_width),
        center_x,
        center_y,
        float(display_corner.x),
        float(display_corner.y),
        float(display_corner_buff),
        float(camera_frame_start.x),
        float(camera_frame_start.y),
        float(zoom_factor),
        float(camera_frame_stroke_width),
        float(image_frame_stroke_width),
        bool(capture_own_display),
        operation="ZoomedScene.setup",
    )
    frame_handle = engine_call(view.cameraFrame, operation="ZoomedScene.camera_frame")
    display_handle = engine_call(view.display, operation="ZoomedScene.display")
    _semantic_handles._attach_shared_handle(camera_frame, frame_handle)
    _semantic_handles._attach_shared_handle(display, display_handle)
    _commit_typed_binding(camera_frame, scene, frame_reservation, frame_handle)
    _commit_typed_binding(display, scene, display_reservation, display_handle)
    return view


def _zoomed_view_factor(scene: _base.Scene, view: object) -> float:
    return float(engine_call(_context(scene).zoomFactor, view, operation="ZoomedScene.get_zoom_factor"))


def _activate_zoomed_view(scene: _base.Scene, view: object, *wrappers: _base.Mobject) -> None:
    """Publish the relation and foreground membership through one Rust transaction."""
    engine_call(_context(scene).activateZooming, view, operation="ZoomedScene.activate_zooming")
    for wrapper in wrappers:
        _register_membership_wrappers(scene, wrapper)


def _record_mobject_binding(
    mobject: _base.Mobject,
    scene: _base.Scene,
    obj: _ir.Object,
    handle: object,
) -> None:
    scene._binding_handles[obj.id] = handle
    mobject._bind(scene, obj)


def _canonical_tracker_builder(builder: object) -> bool:
    return (
        isinstance(builder, _reactive._ValueAnimationBuilder)
        and (
            builder.tracker._canonical_context_handle() is not None
            or builder.tracker._detached_canonical_handle() is not None
        )
    )


def _associate_tracker(scene: _base.Scene, tracker: _reactive.ValueTracker) -> None:
    if tracker._canonical_context_handle() is not None:
        return
    handle = tracker._detached_canonical_handle()
    if handle is None:
        return
    tracker._associate_canonical(scene, _context(scene))


def _canonical_scene_time(scene: _base.Scene) -> float:
    """Observe the shared Rust cursor, including an empty scene at time zero."""
    return float(_context(scene).authoredDuration())


def _canonical_set_motion_blur(
    scene: _base.Scene, enabled: bool, strength: float
) -> _base.Scene:
    if not isinstance(enabled, bool):
        raise TypeError("motion blur must be a boolean")
    if isinstance(strength, bool) or not isinstance(strength, (int, float)):
        raise TypeError("motion blur strength must be a number")
    if not 0.0 <= strength <= 1.0:
        raise ValueError("motion blur strength must be between 0 and 1")
    engine_call(_context(scene).setMotionBlur, float(strength) if enabled else 0.0,
                operation="Scene.set_motion_blur")
    return scene


def _canonical_next_section(scene: _base.Scene, name: str, section_type: object,
                            at: float | None = None) -> _base.Scene:
    if not isinstance(name, str):
        raise TypeError("section name must be a string")
    value = getattr(section_type, "value", section_type)
    if value not in {"normal", "skip"}:
        raise ValueError("section type must be SectionType.NORMAL or SectionType.SKIP")
    arguments = (name, value == "skip") if at is None else (name, value == "skip", float(at))
    engine_call(_context(scene).nextSection, *arguments, operation="Scene.next_section")
    return scene


def _canonical_sections(scene: _base.Scene) -> list[dict[str, object]]:
    from _noon_host import decode_callback
    return decode_callback(engine_call(_context(scene).sectionsJson, operation="Scene.sections"))


def _begin_async_continuation_construct(scene: _base.Scene) -> None:
    if getattr(scene, _ASYNC_CONTINUATION_MODE, False):
        raise RuntimeError("canonical async construct is already active")
    setattr(scene, _ASYNC_CONTINUATION_MODE, True)
    setattr(scene, _ASYNC_CONTINUATION_PENDING, set())


def _finish_async_continuation_construct(scene: _base.Scene) -> None:
    pending = getattr(scene, _ASYNC_CONTINUATION_PENDING, set())
    try:
        if pending:
            raise RuntimeError(
                "async construct must await every supported continuation or shader attachment"
            )
    finally:
        setattr(scene, _ASYNC_CONTINUATION_MODE, False)
        setattr(scene, _ASYNC_CONTINUATION_PENDING, set())


def _async_continuation_active(scene: _base.Scene) -> bool:
    return bool(getattr(scene, _ASYNC_CONTINUATION_MODE, False))


def _default_synchronous_continuation_candidate(scene: _base.Scene) -> bool:
    """Whether this ordinary host stack may enter a supported JSPI barrier."""
    invocation = current_source_invocation()
    return bool(
        getattr(scene, _DEFAULT_SYNCHRONOUS_CONTINUATION_CANDIDATE, False)
        or (invocation is not None
            and not _async_continuation_active(scene))
    )


def _start_default_synchronous_continuation(scene: _base.Scene) -> None:
    """Enter the existing synchronous continuation only before Rust mutation."""
    if (
        not _default_synchronous_continuation_candidate(scene)
    ):
        return
    if _synchronous_continuation_active(scene):
        return
    if _async_continuation_active(scene):
        raise RuntimeError("canonical async and synchronous constructs cannot overlap")
    from _noon_host import can_wait_sync as can_run_sync

    if not can_run_sync():
        raise RuntimeError(
            "ordinary synchronous canonical play/wait requires Pyodide JS Promise "
            "Integration in this browser; use async construct or a JSPI-capable browser"
        )
    setattr(scene, _SYNCHRONOUS_CONTINUATION_MODE, True)
    invocation = current_source_invocation()
    if invocation is not None:
        invocation.cleanup.callback(_finish_synchronous_continuation_construct, scene)
        if _reactive._current_authoring_scene() is not scene:
            token = _reactive._enter_authoring_scene(scene)
            invocation.cleanup.callback(_reactive._leave_authoring_scene, token)


def _finish_synchronous_continuation_construct(scene: _base.Scene) -> None:
    setattr(scene, _SYNCHRONOUS_CONTINUATION_MODE, False)


def _synchronous_continuation_active(scene: _base.Scene) -> bool:
    return bool(getattr(scene, _SYNCHRONOUS_CONTINUATION_MODE, False))


def _semantic_continuation_active(scene: _base.Scene) -> bool:
    return _async_continuation_active(scene) or _synchronous_continuation_active(scene)


def _portable_scene_methods(scene: _base.Scene, used_names=()) -> dict[str, object] | None:
    """Return the canonical methods portable source may call on ``scene``.

    Zoom activation stays a ZoomedScene feature.  A scene that defines the
    name must expose the canonical ZoomedScene implementation; otherwise the
    existing static identity admission keeps the original synchronous path.
    """
    methods = {
        "play": _base.Scene.play,
        "wait": _base.Scene.wait,
        "add": _base.Scene.add,
        "remove": _base.Scene.remove,
        "clear": _base.Scene.clear,
        "add_foreground_mobject": _base.Scene.add_foreground_mobject,
        "add_foreground_mobjects": _base.Scene.add_foreground_mobjects,
        "on_click": _base.Scene.on_click,
        "set_drag_targets": _base.Scene.set_drag_targets,
        "set_viewer_draggable": _base.Scene.set_viewer_draggable,
        "next_section": _base.Scene.next_section,
    }
    for name in PORTABLE_SCENE_METHODS.intersection(used_names):
        methods[name] = getattr(_base.Scene, name)
    spatial_names = PORTABLE_SPATIAL_METHODS.intersection(used_names)
    if spatial_names:
        from _noon_spatial import SpatialScene, ThreeDScene

        if isinstance(scene, SpatialScene):
            canonical = ThreeDScene if isinstance(scene, ThreeDScene) else SpatialScene
            methods.update({name: getattr(canonical, name, None) for name in spatial_names})
            if spatial_names & {"move_camera", "set_camera_orientation"}:
                methods["_camera_endpoint"] = getattr(canonical, "_camera_endpoint", None)
        elif any(inspect.getattr_static(scene, name, None) is not None for name in spatial_names):
            return None
    vector_names = PORTABLE_VECTOR_METHODS.intersection(used_names)
    if vector_names:
        from _manim_vector_space import LinearTransformationScene, VectorScene

        if isinstance(scene, VectorScene):
            canonical = LinearTransformationScene if isinstance(scene, LinearTransformationScene) else VectorScene
            methods.update({name: getattr(canonical, name, None) for name in vector_names})
        elif any(inspect.getattr_static(scene, name, None) is not None for name in vector_names):
            return None
    # Keep this conservative and descriptor-safe, like the base-method
    # admission below.  The source compiler admits direct scene calls from its
    # fixed allow-list, including calls nested in expressions.
    if inspect.getattr_static(scene, "activate_zooming", None) is None:
        # Base Scene has no activation method. Do not let a missing attribute
        # be synthesized by user-defined dynamic lookup, which could conceal a
        # synchronous barrier from the portable compiler.
        if inspect.getattr_static(type(scene), "__getattr__", None) is not None:
            return None
        return methods
    from _manim_zoomed_scene import ZoomedScene

    if not isinstance(scene, ZoomedScene):
        return None
    methods["activate_zooming"] = ZoomedScene.activate_zooming
    methods["get_zoomed_display_pop_out_animation"] = (
        ZoomedScene.get_zoomed_display_pop_out_animation
    )
    return methods


async def execute_construct(
    scene: _base.Scene, *, portable_constructs=None
) -> None:
    """Run one Scene construct lifecycle with its canonical continuation mode."""
    canonical = (
        _create_context is not None
        or getattr(scene, "_canonical_authoring_context", None) is not None
    )
    token = _reactive._enter_authoring_scene(scene if canonical else None)
    try:
        scene.setup()
        try:
            portable_construct = None
            if canonical and portable_constructs:
                from _manim_source_execution import (
                    bind_portable_construct, bind_portable_helpers, has_portable_scene_methods,
                )

                # Inspect the instance after setup(), without executing getters.
                # Overrides and dynamic lookup retain the original call path.
                construct = scene.construct
                candidate = bind_portable_construct(construct, portable_constructs)
                if candidate is not None:
                    helpers = bind_portable_helpers(construct, portable_constructs)
                    if helpers is not None:
                        used_names = set(candidate.__code__.co_names)
                        for helper in helpers.values():
                            used_names.update(helper.__code__.co_names)
                        methods = _portable_scene_methods(scene, used_names)
                        if methods is not None and has_portable_scene_methods(scene, **methods):
                            portable_construct = candidate
            if portable_construct is not None:
                _begin_async_continuation_construct(scene)
                setattr(scene, _PORTABLE_CONSTRUCT_MODE, True)
                setattr(scene, _PORTABLE_HELPERS, helpers)
                try:
                    await portable_construct()
                finally:
                    delattr(scene, _PORTABLE_HELPERS)
                    setattr(scene, _PORTABLE_CONSTRUCT_MODE, False)
                    setattr(scene, _PORTABLE_BARRIER_CALL, False)
                    _finish_async_continuation_construct(scene)
            elif inspect.iscoroutinefunction(scene.construct):
                _begin_async_continuation_construct(scene)
                try:
                    await scene.construct()
                finally:
                    _finish_async_continuation_construct(scene)
            else:
                # Do not probe JSPI for a static or legacy-only ordinary construct.
                # The first supported canonical segment preflights it before Rust
                # creates or activates that segment, so unsupported browsers fail
                # without selecting endpoint-only execution for the same operation.
                setattr(scene, _DEFAULT_SYNCHRONOUS_CONTINUATION_CANDIDATE, True)
                try:
                    scene.construct()
                finally:
                    setattr(scene, _DEFAULT_SYNCHRONOUS_CONTINUATION_CANDIDATE, False)
                    _finish_synchronous_continuation_construct(scene)
        finally:
            scene.tear_down()
    finally:
        _reactive._leave_authoring_scene(token)


def _require_portable_barrier_admission(scene: _base.Scene) -> None:
    if (getattr(scene, _PORTABLE_CONSTRUCT_MODE, False)
            and not getattr(scene, _PORTABLE_BARRIER_CALL, False)):
        raise RuntimeError(
            "indirect synchronous Scene.play/wait cannot suspend in a portable construct; "
            "use explicit async construct and await the helper's barriers"
        )


async def await_source_barrier(method, /, *args, **kwargs):
    """Yield at one compiled host call, using the existing canonical awaitable."""
    scene = method.__self__ if inspect.ismethod(method) else None
    if (not isinstance(scene, _base.Scene)
            or not getattr(scene, _PORTABLE_CONSTRUCT_MODE, False)):
        raise RuntimeError("portable barrier must be a canonical operation on the current Scene")
    function = getattr(method, "__func__", None)
    helpers = getattr(scene, _PORTABLE_HELPERS, None)
    if helpers:
        helper = helpers.get(function)
        if helper is not None:
            return await helper(*args, **kwargs)
    if function not in (_base.Scene.play, _base.Scene.wait):
        from _manim_vector_space import LinearTransformationScene, VectorScene
        from _noon_spatial import ThreeDScene

        camera = isinstance(scene, ThreeDScene) and function is ThreeDScene.move_camera
        vector = isinstance(scene, VectorScene) and function in (
            VectorScene.add_vector, LinearTransformationScene.add_vector,
            LinearTransformationScene.apply_matrix,
        )
        if not (camera or vector):
            raise RuntimeError("portable barrier must be a canonical operation on the current Scene")
    setattr(scene, _PORTABLE_BARRIER_CALL, True)
    try:
        pending = method(*args, **kwargs)
    finally:
        # Callbacks and helpers must not inherit admission to a different call.
        setattr(scene, _PORTABLE_BARRIER_CALL, False)
    if inspect.isawaitable(pending):
        return await pending
    return pending


async def await_module_source_barrier(method, /, *args, **kwargs):
    """Adapt a module-level call without replay or changes to arbitrary callables."""
    if not inspect.ismethod(method):
        return method(*args, **kwargs)
    if getattr(method, "__func__", None) not in (_base.Scene.play, _base.Scene.wait):
        pending = method(*args, **kwargs)
        return await pending if isinstance(pending, _SemanticContinuationAwaitable) else pending
    scene = method.__self__
    invocation = current_source_invocation()
    from _manim_source_execution import has_portable_scene_methods

    if (invocation is None
            or not isinstance(scene, _base.Scene)
            or getattr(method, "__func__", None) not in (_base.Scene.play, _base.Scene.wait)
            or not has_portable_scene_methods(
                scene, play=_base.Scene.play, wait=_base.Scene.wait,
                add=_base.Scene.add, remove=_base.Scene.remove, clear=_base.Scene.clear,
            )
            or (_create_context is None
                and getattr(scene, "_canonical_authoring_context", None) is None)):
        return method(*args, **kwargs)
    if not _async_continuation_active(scene):
        if _synchronous_continuation_active(scene):
            # Never switch a source stack that already entered synchronous execution.
            return method(*args, **kwargs)
        _begin_async_continuation_construct(scene)
        setattr(scene, _PORTABLE_CONSTRUCT_MODE, True)
        invocation.cleanup.callback(_finish_async_continuation_construct, scene)
        invocation.cleanup.callback(setattr, scene, _PORTABLE_CONSTRUCT_MODE, False)
        invocation.cleanup.callback(setattr, scene, _PORTABLE_BARRIER_CALL, False)
    invocation.select_authoring_scene(scene)
    return await await_source_barrier(method, *args, **kwargs)


class _SemanticContinuationAwaitable:
    """One consumed Python await over the worker-owned semantic endpoint lease."""

    def __init__(self, scene: _base.Scene, on_complete=None, *, operation=None, result=None) -> None:
        self._scene = scene
        self._on_complete = on_complete
        self._operation = operation
        self._result = result
        self._consumed = False
        getattr(scene, _ASYNC_CONTINUATION_PENDING).add(self)

    def __await__(self):
        if self._consumed:
            raise RuntimeError("a source operation can be awaited only once")
        self._consumed = True
        return self._wait().__await__()

    async def _wait(self) -> _base.Scene:
        try:
            if self._operation is None:
                await _await_semantic_continuation(self._scene)
            else:
                await self._operation()
            if self._on_complete is not None:
                self._on_complete()
            return self._scene if self._result is None else self._result
        finally:
            getattr(self._scene, _ASYNC_CONTINUATION_PENDING).discard(self)


def _continuation_awaitable(
    scene: _base.Scene, on_complete=None
) -> _SemanticContinuationAwaitable:
    if not _async_continuation_active(scene):
        raise RuntimeError("semantic continuation awaitable requires async construct")
    return _SemanticContinuationAwaitable(scene, on_complete)


def _require_semantic_continuation_active(scene: _base.Scene) -> None:
    if not _semantic_continuation_active(scene):
        return
    from _noon_host import noonRequireSemanticContinuationActive

    noonRequireSemanticContinuationActive(_context(scene))


def _prepare_semantic_continuation_callbacks(
    scene: _base.Scene, context: object
) -> None:
    """Publish Python callable identity before Rust lowers the live session.

    Rust owns callback occurrence selection, phase timing, and the token that
    accepts this one batch. Python supplies only its existing callable table so
    a suspended source stack can service a Rust-issued phase without opening a
    second interpreter turn.
    """

    import _manim_updaters

    session_id = _manim_updaters.prepare_canonical_callbacks(scene, context)
    if session_id is None:
        session_id = _manim_updaters.canonical_callback_session_id(scene)
    if session_id is None:
        return
    from _noon_host import noonSetSemanticContinuationCallbackSession

    noonSetSemanticContinuationCallbackSession(context, int(session_id))


def _continuation_event(event_json: object) -> dict[str, object]:
    try:
        event = decode_callback(event_json)
    except (TypeError, ValueError) as error:
        raise RuntimeError("semantic continuation returned invalid event JSON") from error
    if not isinstance(event, dict) or not isinstance(event.get("kind"), str):
        raise RuntimeError("semantic continuation event is missing its kind")
    return event


class _ContinuationCallbackPlayer:
    """Token-scoped forwarding to the endpoint's existing leased player."""

    def __init__(self, context: object, token_json: str) -> None:
        self._context = context
        self._token_json = token_json

    def stageCallbackMembership(self, token_json: str, batch: object) -> None:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback membership token is stale")
        from _noon_host import noonStageSemanticContinuationMembership
        engine_call(
            noonStageSemanticContinuationMembership,
            self._context,
            token_json,
            batch,
            operation="callback.membership",
        )

    def callbackMembershipRootKeys(self, token_json: str):
        if token_json != self._token_json:
            raise RuntimeError("continuation callback membership token is stale")
        from _noon_host import noonContinuationMembershipRootKeys
        return engine_call(
            noonContinuationMembershipRootKeys,
            self._context,
            token_json,
            operation="callback.membership_read",
        )

    def stageCallbackProvisionalGeometry(self, token_json: str, options: object) -> object:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback provisional geometry token is stale")
        from _noon_host import noonStageSemanticContinuationProvisionalGeometry
        return engine_call(
            noonStageSemanticContinuationProvisionalGeometry,
            self._context,
            token_json,
            options,
            operation="callback.provisional_geometry",
        )

    def stageCallbackProvisionalShift(
        self, token_json: str, object: object, x: float, y: float
    ) -> None:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback provisional geometry token is stale")
        from _noon_host import noonStageSemanticContinuationProvisionalShift
        engine_call(
            noonStageSemanticContinuationProvisionalShift,
            self._context,
            token_json,
            object,
            float(x),
            float(y),
            operation="callback.provisional_geometry",
        )

    def stageCallbackProvisionalFill(
        self, token_json: str, object: object, red: float, green: float,
        blue: float, alpha: float, opacity: float | None,
    ) -> None:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback provisional geometry token is stale")
        from _noon_host import noonStageSemanticContinuationProvisionalFill
        engine_call(
            noonStageSemanticContinuationProvisionalFill,
            self._context,
            token_json,
            object,
            float(red),
            float(green),
            float(blue),
            float(alpha),
            opacity,
            operation="callback.provisional_geometry",
        )

    def callbackProvisionalCenter(self, token_json: str, object: object) -> object:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback provisional geometry token is stale")
        from _noon_host import noonSemanticContinuationProvisionalCenter
        return engine_call(
            noonSemanticContinuationProvisionalCenter,
            self._context,
            token_json,
            object,
            operation="callback.provisional_geometry",
        )

    def resolveCallbackProvisionalMobject(self, token_json: str, object: object) -> object:
        if token_json != self._token_json:
            raise RuntimeError("continuation callback provisional geometry token is stale")
        from _noon_host import noonResolveSemanticContinuationProvisionalMobject
        return engine_call(
            noonResolveSemanticContinuationProvisionalMobject,
            self._context,
            token_json,
            object,
            operation="callback.provisional_geometry",
        )

    def associatePublishedCallbackMobjects(self, context: object, batch: object) -> None:
        if context is not self._context:
            raise RuntimeError("continuation callback bindings belong to another context")
        from _noon_host import noonAssociateSemanticContinuationCallbackMobjects
        engine_call(
            noonAssociateSemanticContinuationCallbackMobjects,
            context,
            self._token_json,
            batch,
            operation="callback.membership_binding",
        )


def _service_semantic_continuation_event(
    scene: _base.Scene, event_json: object, *, prepared_callback=None
) -> object | None:
    """Service one Rust-issued callback phase on the suspended source stack.

    The returned JavaScript promise resolves to the next Rust event. ``None``
    means the segment completed and the user construct may continue. This keeps
    no Python cursor, callback schedule, or phase identity.
    """

    event = _continuation_event(event_json)
    kind = event["kind"]
    if kind == "complete":
        return None
    if kind == "callback_committed":
        import _manim_updaters
        from _noon_host import noonAcknowledgeSemanticContinuationCallback

        phase = event["phase"]
        failure = None
        try:
            _manim_updaters.complete_canonical_callback_phase(
                _manim_updaters.canonical_callback_session_id(scene), phase
            )
        except Exception as error:
            failure = str(error)
        return noonAcknowledgeSemanticContinuationCallback(
            _context(scene), _json(phase["token"]), failure
        )
    if kind != "callback":
        raise RuntimeError(f"unsupported semantic continuation event: {kind}")
    phase = event.get("phase")
    if not isinstance(phase, dict) or not isinstance(phase.get("token"), dict):
        raise RuntimeError("semantic continuation callback event is missing its phase token")

    import _manim_updaters
    from _noon_host import (
        noonCompleteSemanticContinuationCallback,
        noonFailSemanticContinuationCallback,
    )

    session_id = _manim_updaters.canonical_callback_session_id(scene)
    if session_id is None:
        raise RuntimeError("semantic continuation callback event has no callable session")
    context = _context(scene)
    token_json = _json(phase["token"])
    try:
        batch_json = _manim_updaters.run_canonical_callback_phase(
            session_id,
            phase,
            prepared_context=prepared_callback,
            callback_player=_ContinuationCallbackPlayer(context, token_json),
        )
    except Exception as error:
        # Failing the exact pending phase latches terminal Rust state. Its
        # returned promise rejects this suspended construct; no retry occurs.
        return noonFailSemanticContinuationCallback(context, token_json, str(error))
    return noonCompleteSemanticContinuationCallback(context, token_json, batch_json)


async def _await_semantic_continuation(scene: _base.Scene, event_json=None) -> None:
    from _noon_host import noonAwaitSemanticContinuation

    if event_json is None:
        event_json = await engine_await(noonAwaitSemanticContinuation(_context(scene)), operation="Scene.continuation")
    while True:
        prepared = None
        event = _continuation_event(event_json)
        completed_phase = None
        if event["kind"] == "callback":
            import _manim_updaters
            from _noon_host import noonFailSemanticContinuationCallback

            try:
                prepared = await _manim_updaters.prepare_canonical_callback_phase(
                    _manim_updaters.canonical_callback_session_id(scene), event["phase"]
                )
            except Exception as error:
                event_json = await engine_await(noonFailSemanticContinuationCallback(
                    _context(scene), _json(event["phase"]["token"]), str(error)
                ), operation="Scene.continuation")
                continue
            completed_phase = event["phase"]
        next_event = _service_semantic_continuation_event(
            scene, event_json, prepared_callback=prepared
        )
        if next_event is None:
            return
        try:
            event_json = await engine_await(next_event, operation="Scene.continuation")
        except Exception:
            if completed_phase is not None:
                _manim_updaters.discard_canonical_callback_phase(
                    _manim_updaters.canonical_callback_session_id(scene), completed_phase
                )
            raise


def _synchronous_continuation_wait(scene: _base.Scene, event_json=None) -> _base.Scene:
    """Suspend the current JSPI-enabled Python stack on the worker lease."""
    if not _synchronous_continuation_active(scene):
        raise RuntimeError("synchronous semantic continuation is not active")
    from _noon_host import noonAwaitSemanticContinuation
    from _noon_host import wait_sync as run_sync

    if event_json is None:
        event_json = engine_call(run_sync, noonAwaitSemanticContinuation(_context(scene)), operation="Scene.continuation")
    while True:
        event = _continuation_event(event_json)
        next_event = _service_semantic_continuation_event(scene, event_json)
        if next_event is None:
            break
        try:
            event_json = engine_call(run_sync, next_event, operation="Scene.continuation")
        except Exception:
            if event["kind"] == "callback":
                import _manim_updaters
                _manim_updaters.discard_canonical_callback_phase(
                    _manim_updaters.canonical_callback_session_id(scene), event["phase"]
                )
            raise
    return scene


def _canonical_wait(
    scene: _base.Scene, duration: float = 1.0
) -> _base.Scene | _SemanticContinuationAwaitable:
    _require_portable_barrier_admission(scene)
    if (
        _default_synchronous_continuation_candidate(scene)
        and (
            _create_context is not None
            or getattr(scene, "_canonical_authoring_context", None) is not None
        )
    ):
        execution_context(scene)
        _start_default_synchronous_continuation(scene)
    if _semantic_continuation_active(scene):
        try:
            _require_semantic_continuation_active(scene)
            context = _context(scene)
            _prepare_semantic_continuation_callbacks(scene, context)
            context.beginOrdinaryWait(float(duration))
        except Exception as error:
            raise_engine_error(error, operation="Scene.wait")
        if _async_continuation_active(scene):
            return _continuation_awaitable(scene)
        return _synchronous_continuation_wait(scene)
    context = _context(scene)
    try:
        context.ordinaryWait(float(duration))
    except Exception as error:
        raise_engine_error(error, operation="Scene.wait")
    return scene


def _declare_wait(scene: _base.Scene, duration: float = 1.0) -> _base.Scene:
    """Declare a pre-execution interval on the shared Rust authoring cursor."""
    _context(scene).authoredWait(float(duration))
    return scene


def _declare_value(
    scene: _base.Scene, tracker: _reactive.ValueTracker, target: float, *,
    run_time: float = 1.0, rate_func: object = "smooth",
) -> _base.Scene:
    """Declare one scalar interval through Scene's shared Rust authoring cursor."""
    if not isinstance(tracker, _reactive.ValueTracker):
        raise TypeError("declare_value requires a Scene ValueTracker")
    context = _context(scene)
    binding = tracker._canonical_context_handle()
    if binding is None or binding[0] is not context:
        raise ValueError("declare_value requires a ValueTracker associated with this Scene")
    target = _ir._finite_number("target", target)
    run_time = _ir._finite_number("run_time", run_time)
    engine_call(
        context.declareValue, binding[1], target, run_time,
        _live_rate_function_id(rate_func), operation="Scene.declare_value",
    )
    return scene


def _canonical_affine_animation(
    scene: _base.Scene, animation: object
) -> tuple[_base.Mobject, _base.Mobject, object] | None:
    """Classify one supported ordinary leaf-affine animation without lowering it.

    The returned detached target is already an opaque same-store handle.  Python
    does not create a track, timeline entry, or target snapshot for this path.
    """
    # Do not accept subclasses here. Several compatibility operations inherit the
    # builder solely to reuse option handling and materialize a target lazily;
    # reading that property before their own dispatcher runs can be invalid.
    if type(animation) is _animate._AlignedAnimationBuilder:
        source, target = animation.source, animation.target
    elif type(animation) is _base.Transform:
        source, target = animation.source, animation.target
    else:
        return None
    if not isinstance(source, _base.Mobject) or source._scene not in (None, scene):
        return None
    if getattr(source, "_semantic_handle", None) is None:
        return None
    if not isinstance(target, _base.Mobject):
        raise NotImplementedError("canonical ordinary animation target must be a Mobject")
    if target._scene is not None:
        raise NotImplementedError("canonical ordinary animation target must be detached")
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError(
            "canonical ordinary animation requires typed semantic Mobject handles"
        )
    # A detached target may have been authored before live execution began, as in
    # Manim's ordinary `circle = Circle(); Transform(square, circle)` pattern.
    # Rust validates its generational identity, shared-store provenance, detached
    # status, payload, and current publication revision before activation.
    return source, target, animation


def _canonical_affine_options(
    animation: object,
    kwargs: dict[str, object],
    *,
    builder_args: dict[str, object] | None = None,
    allow_family_lag: bool = False,
    allow_reverse_rate: bool = False,
) -> object | None:
    """Resolve the existing Python play ergonomics before typed Rust preflight."""
    duration = kwargs.get("duration")
    run_time = kwargs.get("run_time")
    easing = kwargs.get("easing")
    rate_func = kwargs.get("rate_func")
    lag_ratio = kwargs.get("lag_ratio")
    if duration is not None and run_time is not None:
        raise ValueError("use either duration or run_time, not both")
    if easing is not None and rate_func is not None:
        raise ValueError("use either rate_func or the low-level easing alias, not both")
    if kwargs.keys() - {"duration", "run_time", "start_time", "easing", "rate_func", "lag_ratio"}:
        return None
    if kwargs.get("start_time") is not None:
        return None
    try:
        resolved = _options.resolve(
            builder_args=(
                _options.builder_args(animation) if builder_args is None else builder_args
            ),
            default_lag_ratio=0.0,
            play_run_time=(run_time if run_time is not None else duration),
            play_easing=easing,
            play_rate_func=rate_func,
            play_lag_ratio=lag_ratio,
            **({"create": True} if allow_reverse_rate else {}),
        )
    except NotImplementedError:
        return None
    if (
        (resolved.lag_ratio != 0.0 and not allow_family_lag)
        or resolved.path_arc != 0.0
        or (resolved.reverse_rate_function and not allow_reverse_rate)
    ):
        return None
    return resolved


def _canonical_transform_options(
    animation: object,
    kwargs: dict[str, object],
    *,
    allow_family_lag: bool = False,
) -> object | None:
    """Resolve Transform path/timing options through the Transform-only Rust policy."""
    duration = kwargs.get("duration")
    run_time = kwargs.get("run_time")
    easing = kwargs.get("easing")
    rate_func = kwargs.get("rate_func")
    lag_ratio = kwargs.get("lag_ratio")
    path_arc = kwargs.get("path_arc")
    if duration is not None and run_time is not None:
        raise ValueError("use either duration or run_time, not both")
    if easing is not None and rate_func is not None:
        raise ValueError("use either rate_func or the low-level easing alias, not both")
    if kwargs.keys() - {
        "duration", "run_time", "start_time", "easing", "rate_func", "lag_ratio", "path_arc"
    }:
        return None
    if kwargs.get("start_time") is not None:
        return None
    try:
        resolved = _options.resolve_transform(
            builder_args=_options.builder_args(animation),
            default_lag_ratio=0.0,
            play_run_time=(run_time if run_time is not None else duration),
            play_easing=easing,
            play_rate_func=rate_func,
            play_lag_ratio=lag_ratio,
            play_path_arc=path_arc,
        )
    except NotImplementedError:
        return None
    if resolved.lag_ratio != 0.0 and not allow_family_lag:
        return None
    return resolved


def _canonical_affine_lifecycle_animation(
    scene: _base.Scene, animation: object
) -> tuple[_base.Mobject, object] | None:
    """Classify one inert Grow/Spin/Shrink leaf for shared Rust lifecycle playback."""
    growing = sys.modules.get("_manim_growing")
    if growing is not None and isinstance(animation, growing.GrowFromPoint):
        target = animation.mobject
        if target._scene is not None or getattr(target, "_semantic_handle", None) is None:
            return None
        return target, animation
    if getattr(animation, "_canonical_affine_lifecycle", None) == "shrink":
        target = animation.mobject
        if target._scene not in (None, scene) or getattr(target, "_semantic_handle", None) is None:
            return None
        return target, animation
    return None


def _canonical_fade_animation(
    scene: _base.Scene, animation: object
) -> tuple[_base.Mobject, str] | None:
    """Classify one exact basic FadeIn/FadeOut without legacy lifecycle setup."""
    if type(animation) is _base.FadeIn:
        direction = "in"
    elif type(animation) is _base.FadeOut:
        direction = "out"
    else:
        return None
    target = getattr(animation, "target", None)
    if not isinstance(target, _base.Mobject):
        raise NotImplementedError("canonical ordinary Fade target must be a Mobject")
    if getattr(target, "_semantic_handle", None) is None:
        # Group/retained targets still belong to the existing #959 migration
        # consumer. The leaf classifier must not claim their lifecycle; the
        # shared play boundary rejects fallback once canonical execution starts.
        return None
    if direction == "in":
        if target._scene is not None and target._scene is not scene:
            raise ValueError("FadeIn target already belongs to another Scene")
        if target._scene is scene:
            raise NotImplementedError(
                "canonical FadeIn requires a detached Mobject at activation"
            )
    elif target._scene is not scene:
        raise NotImplementedError(
            "canonical FadeOut target must be bound to this Scene"
        )
    return target, direction


def _canonical_family_fade_animation(
    scene: _base.Scene, animation: object
) -> tuple[_compat.Group, list[_base.Mobject], str] | None:
    """Classify one shared geometry/Text family fade without expanding animations."""
    if type(animation) is _base.FadeIn:
        direction = "in"
    elif type(animation) is _base.FadeOut:
        direction = "out"
    else:
        return None
    family = getattr(animation, "target", None)
    if not isinstance(family, (_compat.Group, _compat.VGroup)):
        return None
    leaves = _compat._leaf_mobjects(family)
    if not leaves:
        raise ValueError("canonical family Fade requires at least one leaf")
    if any(getattr(member, "_semantic_handle", None) is None for member in leaves):
        raise NotImplementedError("canonical family Fade requires shared semantic leaves")
    if getattr(family, "_semantic_family_handle", None) is None:
        raise NotImplementedError("canonical family Fade requires a shared family handle")
    endpoint = _canonical_fade_endpoint(animation)
    if endpoint != (1.0, "shift", 0.0, 0.0):
        raise NotImplementedError(
            "canonical family Fade does not support shift, scale, or target_position"
        )
    if direction == "in":
        if any(member._scene is not None for member in leaves):
            raise ValueError("family FadeIn requires a detached family")
    elif any(member._scene is not scene for member in leaves):
        raise ValueError("family FadeOut requires a family in this Scene")
    return family, leaves, direction


def _canonical_arrow_grow_animation(scene: _base.Scene, animation: object):
    """Classify GrowArrow while leaving leaf order/admission to Rust."""
    growing = sys.modules.get("_manim_growing")
    arrow_module = sys.modules.get("_manim_arrow")
    if growing is None or arrow_module is None or not isinstance(
        animation, growing.GrowArrow
    ):
        return None
    target = animation.mobject
    if not isinstance(target, arrow_module.Arrow):
        raise NotImplementedError("shared GrowArrow supports retained Arrow targets only")
    family_handle = getattr(target, "_semantic_family_handle", None)
    arrow_handle = getattr(target, "_semantic_arrow_handle", None)
    if family_handle is None or arrow_handle is None:
        raise NotImplementedError("GrowArrow requires a shared semantic Arrow")
    leaves = _compat._leaf_mobjects(target)
    if not leaves or any(
        not isinstance(member, _base.Mobject)
        or getattr(member, "_semantic_handle", None) is None
        or member._scene is not None
        for member in leaves
    ):
        raise NotImplementedError("GrowArrow requires detached shared Arrow leaves")
    return target, arrow_handle, leaves


def _canonical_create_animation(
    scene: _base.Scene, animation: object
) -> _base.Mobject | None:
    """Classify one shared single-leaf Create in this Scene."""
    if type(animation) is not _base.Create:
        return None
    target = getattr(animation, "target", None)
    if not isinstance(target, _base.Mobject):
        raise NotImplementedError("canonical ordinary Create target must be a Mobject")
    if getattr(target, "_semantic_handle", None) is None:
        return None
    if target._scene not in (None, scene):
        raise ValueError("Create target already belongs to another Scene")
    return target


def _canonical_uncreate_animation(
    scene: _base.Scene, animation: object
) -> _base.Mobject | None:
    """Classify one exact detached or direct-bound single-leaf Uncreate."""
    if type(animation) is not _base.Uncreate:
        return None
    target = getattr(animation, "target", None)
    if not isinstance(target, _base.Mobject):
        raise NotImplementedError("canonical ordinary Uncreate target must be a Mobject")
    if getattr(target, "_semantic_handle", None) is None:
        return None
    if target._scene is not None and target._scene is not scene:
        raise ValueError("Uncreate target already belongs to another Scene")
    return target


def _canonical_create_options(animation: object, kwargs: dict[str, object]) -> object | None:
    args = dict(getattr(animation, "anim_args", {}))
    if "introducer" in args and args.pop("introducer") is not True:
        return None
    if "remover" in args and args.pop("remover") is not False:
        return None
    return _canonical_affine_options(animation, kwargs, builder_args=args, allow_reverse_rate=True)


def _canonical_uncreate_options(animation: object, kwargs: dict[str, object]) -> object | None:
    return _canonical_affine_options(animation, kwargs)


def _canonical_fade_endpoint(animation: object) -> tuple[float, str, float, float] | None:
    """Return the inert endpoint values that Rust resolves at activation."""
    shift = getattr(animation, "_fade_shift_vector", None)
    scale_factor = float(getattr(animation, "_fade_scale_factor", float("nan")))
    if shift is None or not math.isfinite(scale_factor):
        return None
    if bool(getattr(animation, "_fade_point_target", False)):
        point = getattr(animation, "_fade_point", None)
        if point is None:
            return None
        return scale_factor, "point", float(point.x), float(point.y)
    return scale_factor, "shift", float(shift.x), float(shift.y)


def _canonical_fade_options(
    animation: object,
    kwargs: dict[str, object],
    *,
    allow_family_lag: bool = False,
) -> object | None:
    """Resolve timing while Rust retains all fade endpoint meaning."""
    if _canonical_fade_endpoint(animation) is None:
        return None
    args = dict(getattr(animation, "anim_args", {}))
    lifecycle = "introducer" if type(animation) is _base.FadeIn else "remover"
    for name in ("introducer", "remover"):
        if name not in args:
            continue
        if name != lifecycle or args.pop(name) is not True:
            return None
    return _canonical_affine_options(
        animation,
        kwargs,
        builder_args=args,
        allow_family_lag=allow_family_lag,
    )


def _reconcile_fade_membership(
    scene: _base.Scene, target: _base.Mobject, direction: str
) -> None:
    """Reflect completed shared membership in Python's derived wrapper attachment."""
    if direction != "out":
        return
    context = _context(scene)
    if bool(engine_call(context.containsDirectMobject, getattr(target, "_semantic_handle"), operation="Scene.membership")):
        raise RuntimeError("completed FadeOut still belongs to the canonical Scene")
    if target._scene is not scene:
        raise RuntimeError("FadeOut wrapper binding changed before completion")
    # Preserve ObjectId/key/opaque handle for a same-handle `Scene.add` re-entry.
    # The context's membership query is authoritative; this is only wrapper state.
    target._scene = None


def _canonical_play_options(kwargs: dict[str, object]) -> float | None:
    duration = kwargs.pop("duration", None)
    run_time = kwargs.pop("run_time", None)
    start_time = kwargs.pop("start_time", None)
    easing = kwargs.pop("easing", None)
    rate_func = kwargs.pop("rate_func", None)
    lag_ratio = kwargs.pop("lag_ratio", None)
    if duration is not None and run_time is not None:
        raise ValueError("use either duration or run_time, not both")
    if easing is not None and rate_func is not None:
        raise ValueError("use either rate_func or the low-level easing alias, not both")
    if start_time is not None:
        raise NotImplementedError(
            "canonical ordinary Scene.play uses the shared session cursor"
        )
    if kwargs:
        unsupported = ", ".join(sorted(kwargs))
        raise NotImplementedError(f"unsupported Manim Scene.play option(s): {unsupported}")
    if lag_ratio is not None and float(lag_ratio) != 0.0:
        raise NotImplementedError("Scene.play lag_ratio overrides are not supported")
    value = run_time if run_time is not None else duration
    return None if value is None else float(value)


def _canonical_composition_rate_id(kwargs: dict[str, object]) -> str | None:
    easing = kwargs.get("easing")
    rate_func = kwargs.get("rate_func")
    if easing is None and rate_func is None:
        return None
    if easing is not None and rate_func is not None:
        raise ValueError("use either easing or rate_func, not both")
    return str(easing) if easing is not None else (
        _rate_functions.easing_from_rate_func(rate_func) if rate_func is not None else "linear"
    )


def _canonical_composition_child_options(animation: object, kwargs: dict[str, object]):
    resolved = _canonical_affine_options(animation, kwargs)
    if resolved is None:
        raise NotImplementedError("unsupported shared animation options")
    return resolved


def _canonical_cyclic_replace_transform(
    scene: _base.Scene, animation: object, child_kwargs: dict[str, object]
) -> _animate.Transform | None:
    """Build CyclicReplace's target through shared Rust family semantics."""
    if not isinstance(animation, _animate.CyclicReplace):
        return None
    source = animation.group
    if not isinstance(source, (_compat.Group, _compat.VGroup)):
        raise TypeError("CyclicReplace requires Mobjects or one Group/VGroup")
    leaves = _compat._leaf_mobjects(source)
    if not leaves or any(member._scene is not scene for member in leaves):
        raise ValueError("CyclicReplace source members must belong to this Scene")
    if getattr(source, "_semantic_family_handle", None) is None:
        raise NotImplementedError("canonical CyclicReplace requires a shared family handle")

    # Fail option preflight before the shared target-copy transaction allocates
    # detached semantic identity. Rust owns direct-member validation, ordering,
    # coherent copy capture, and cyclic placement.
    if _canonical_transform_options(
        animation, child_kwargs, allow_family_lag=True
    ) is None:
        raise NotImplementedError("unsupported canonical CyclicReplace options")

    target = _semantic_handles._group_cyclic_replace_target(source)
    return _animate.Transform(source, target, **animation.anim_args)


def _canonical_family_transform_animation(
    scene: _base.Scene, animation: object
) -> tuple[_compat.Group, _compat.Group, object, list[_base.Mobject] | None] | None:
    method_target = isinstance(animation, _animate._AlignedGroupAnimationBuilder)
    if method_target:
        source, target = animation.source, animation.target
    elif type(animation) in (_animate.TransformMatchingShapes, _animate.TransformMatchingTex):
        source, target = animation.source, animation.target
    elif type(animation) is _base.Transform and isinstance(animation.source, (_compat.Group, _compat.VGroup)):
        source, target = animation.source, animation.target
    else:
        return None
    if not isinstance(source, (_compat.Group, _compat.VGroup)):
        return None
    # A compact Surface has a leaf mesh handle despite its Group interface.
    if (type(animation) is _base.Transform
            and getattr(source, "_semantic_family_handle", None) is None
            and getattr(source, "_semantic_handle", None) is not None):
        return None
    source_leaves = _compat._leaf_mobjects(source)
    if not source_leaves and not (method_target and source.family_members_with_points()):
        return None
    entering = source_leaves if method_target and all(
        member._scene is None for member in source_leaves
    ) else None
    if entering is None and any(member._scene is not scene for member in source_leaves):
        return None
    if not isinstance(target, (_compat.Group, _compat.VGroup)) or any(
        member._scene is not None for member in _compat._leaf_mobjects(target)
    ):
        raise NotImplementedError("canonical family Transform target must be detached")
    if getattr(source, "_semantic_family_handle", None) is None or getattr(
        target, "_semantic_family_handle", None
    ) is None:
        raise NotImplementedError("canonical family Transform requires shared family handles")
    return source, target, animation, entering


def _canonical_indicate_animation(
    scene: _base.Scene, animation: object
) -> tuple[object, bool] | None:
    if not isinstance(animation, _animate.Indicate):
        return None
    target = animation.mobject
    family = isinstance(target, (_compat.Group, _compat.VGroup))
    handle_name = "_semantic_family_handle" if family else "_semantic_handle"
    bound = (
        bool(_compat._leaf_mobjects(target))
        and all(member._scene is scene for member in _compat._leaf_mobjects(target))
        if family
        else getattr(target, "_scene", None) is scene
    )
    if not isinstance(target, (_base.Mobject, _compat.Group)) or not bound:
        raise ValueError("Indicate target must belong to this Scene")
    if getattr(target, handle_name, None) is None:
        raise NotImplementedError("canonical Indicate requires a shared semantic handle")
    return target, family


def _indicate_parameters(animation: object, play_kwargs: dict[str, object]):
    """Convert authoring arguments once for scripted and click-driven Indicate."""
    resolved = _options.resolve(
        builder_args=_options.builder_args(animation),
        default_lag_ratio=0.0,
        play_run_time=play_kwargs.get("run_time", play_kwargs.get("duration")),
        play_easing=play_kwargs.get("easing"),
        play_rate_func=play_kwargs.get("rate_func"),
        play_lag_ratio=play_kwargs.get("lag_ratio"),
    )
    if resolved.path_arc != 0.0 or resolved.reverse_rate_function:
        raise NotImplementedError("canonical Indicate does not support path options")
    if resolved.rate_func != "there_and_back":
        raise NotImplementedError("canonical restoring Indicate requires there_and_back easing")
    rgba = tuple(
        float(getattr(animation.color, name))
        for name in ("red", "green", "blue", "alpha")
    )
    return (
        float(animation.scale_factor), *rgba, float(resolved.run_time),
        str(resolved.rate_func), float(resolved.lag_ratio),
    )


def _canonical_glow_pulse_animation(scene: _base.Scene, animation: object):
    from _noon_effects import GlowPulse

    if not isinstance(animation, GlowPulse):
        return None
    target = animation.mobject
    if _semantic_handles._is_shared_family(target):
        raise NotImplementedError("GlowPulse supports leaf targets; group scopes are unavailable")
    if getattr(target, "_scene", None) is not scene:
        raise ValueError("GlowPulse target must belong to this Scene")
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError("GlowPulse requires a shared semantic handle")
    return target


def _glow_pulse_parameters(animation: object, play_kwargs: dict[str, object]):
    resolved = _options.resolve(
        builder_args=_options.builder_args(animation),
        default_lag_ratio=0.0,
        play_run_time=play_kwargs.get("run_time", play_kwargs.get("duration")),
        play_easing=play_kwargs.get("easing"),
        play_rate_func=play_kwargs.get("rate_func"),
        play_lag_ratio=play_kwargs.get("lag_ratio"),
        glow_pulse=True,
    )
    if resolved.path_arc != 0.0:
        raise NotImplementedError("GlowPulse does not support path options")
    return (
        float(animation.intensity), float(resolved.run_time),
        str(resolved.rate_func), float(resolved.lag_ratio),
        bool(resolved.reverse_rate_function),
    )


def _on_click(self: _base.Scene, target: object, animation: object) -> _base.Scene:
    """Declare a Rust action; Python callbacks do not participate in playback."""
    from _noon_effects import GlowPulse

    if not isinstance(target, _base.Mobject):
        raise TypeError("Scene.on_click requires a Mobject target")
    if _semantic_handles._is_shared_family(target):
        raise NotImplementedError("Scene.on_click requires a single leaf target")
    if getattr(target, "_scene", None) is not self:
        raise ValueError("Scene.on_click target must belong to this Scene")
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError("Scene.on_click requires a shared semantic handle")
    if animation is None:
        engine_call(
            _context(self).clearClickAction,
            target._semantic_handle,
            operation="Scene.on_click",
        )
        return self
    if isinstance(animation, GlowPulse):
        if _canonical_glow_pulse_animation(self, animation) is not target:
            raise ValueError("Scene.on_click requires GlowPulse on the same single target")
        method = _context(self).bindClickGlowPulse
        parameters = _glow_pulse_parameters(animation, {})
    elif isinstance(animation, _animate.Indicate):
        animated, family = _canonical_indicate_animation(self, animation)
        if family or animated is not target:
            raise ValueError("Scene.on_click requires Indicate on the same single target")
        method = _context(self).bindClickIndicate
        parameters = _indicate_parameters(animation, {})
    else:
        raise NotImplementedError("Scene.on_click supports Indicate(target), GlowPulse(target), or None")
    engine_call(
        method,
        target._semantic_handle,
        *parameters,
        operation="Scene.on_click",
    )
    return self


def _canonical_passing_flash_animation(
    scene: _base.Scene, animation: object
) -> _base.Mobject | None:
    """Classify one exact-Line PassingFlash without deriving its window tracks."""
    if not isinstance(animation, _indication.ShowPassingFlash):
        return None
    target = animation.mobject
    if not isinstance(target, _base.Mobject) or isinstance(target, (_compat.Group, _compat.VGroup)):
        raise NotImplementedError("canonical ShowPassingFlash requires one typed Line")
    if target._scene not in (None, scene):
        raise ValueError("ShowPassingFlash target belongs to another Scene")
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError("canonical ShowPassingFlash requires a typed Line")
    if not _semantic_handles._require_typed_manim_line(target):
        raise NotImplementedError("canonical ShowPassingFlash requires an exact Line")
    return target


def _canonical_passing_flash_options(
    animation: object, play_kwargs: dict[str, object] | None = None
):
    """Pass explicit Python timing while Rust owns the moving-window schedule."""
    args = dict(_options.builder_args(animation))
    lag_ratio = args.get("lag_ratio")
    if lag_ratio is not None and not math.isclose(
        float(lag_ratio), 0.0, abs_tol=1e-15
    ):
        raise NotImplementedError("canonical ShowPassingFlash does not support lag_ratio")
    if bool(args.get("reverse_rate_function", False)):
        raise NotImplementedError(
            "ShowPassingFlash reverse_rate_function=True remains partial"
        )
    if "path_arc" in args:
        raise TypeError("ShowPassingFlash does not accept path_arc")
    run_time = args.get("run_time")
    rate_func = args.get("rate_func")
    play_rate = _canonical_composition_rate_id(
        {} if play_kwargs is None else play_kwargs
    )
    return (
        None if run_time is None else float(run_time),
        play_rate
        if play_rate is not None
        else None if rate_func is None else _rate_functions.easing_from_rate_func(rate_func),
    )


def _canonical_draw_border_then_fill_animation(scene: _base.Scene, animation: object):
    """Classify leaf DrawBorderThenFill and forward ordinary-vector Write."""
    if isinstance(animation, _draw_border_then_fill.DrawBorderThenFill):
        target = animation.target
        leaves = [target]
        family = None
        phase_rate = "smooth"
    elif type(animation) is _family_creation.Write:
        if animation.reverse or animation.remover or animation.reverse_rate_function:
            return None
        target = animation.target
        leaves = _compat._leaf_mobjects(target)
        if not leaves or any(isinstance(member, _typst._RetainedTextMobject) for member in leaves):
            return None
        family = target if isinstance(target, (_compat.Group, _compat.VGroup)) else getattr(
            animation, "_ordinary_write_family", None
        )
        if family is None:
            family = _compat.Group(target)
            animation._ordinary_write_family = family
        phase_rate = "linear"
    else:
        return None
    if any(
        not isinstance(member, _compat.VMobject)
        or getattr(member, "_semantic_handle", None) is None
        or (member._scene is not None and member._scene is not scene)
        for member in leaves
    ):
        raise NotImplementedError(
            "canonical DrawBorderThenFill requires ordinary typed vector leaves"
        )
    return target, family, leaves, phase_rate


def _canonical_text_write_animation(scene: _base.Scene, animation: object):
    """Classify retained-text Write/Unwrite without deriving glyph state."""
    if not isinstance(animation, _family_creation.Write):
        return None
    target = animation.target
    if not isinstance(target, _typst._RetainedTextMobject) or isinstance(target, (_compat.Group, _compat.VGroup)):
        return None
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError("canonical Text Write requires a typed retained text target")
    if animation.introducer:
        if target._scene is not None and target._scene is not scene:
            raise ValueError("Text Write target belongs to another Scene")
    elif target._scene is not scene:
        raise ValueError("reverse Text Write requires a retained text target in this Scene")
    return target


def _canonical_text_family_write_animation(scene: _base.Scene, animation: object):
    """Classify retained-text family Write/Unwrite without traversing glyphs."""
    if not isinstance(animation, _family_creation.Write):
        return None
    family = animation.target
    if not isinstance(family, (_compat.Group, _compat.VGroup)):
        return None
    leaves = _compat._leaf_mobjects(family)
    if not leaves:
        raise ValueError("canonical Text family Write requires at least one leaf")
    if not all(isinstance(member, _typst._RetainedTextMobject) for member in leaves):
        if any(isinstance(member, _typst._RetainedTextMobject) for member in leaves):
            raise NotImplementedError(
                "canonical family Write requires retained text leaves"
            )
        return None
    if getattr(family, "_semantic_family_handle", None) is None:
        raise NotImplementedError("canonical Text family Write requires a shared family handle")
    if animation.introducer:
        if any(member._scene is not None for member in leaves):
            raise ValueError("Text family Write requires a detached family")
    elif any(member._scene is not scene for member in leaves):
        raise ValueError("Text family Unwrite requires a family in this Scene")
    return family, leaves


def _canonical_text_reveal_animation(scene: _base.Scene, animation: object):
    """Classify one retained glyph-text Create/Uncreate without deriving members."""
    if type(animation) not in (_base.Create, _base.Uncreate):
        return None
    target = getattr(animation, "target", None)
    if isinstance(target, (_compat.Group, _compat.VGroup)):
        return None
    if not isinstance(target, _typst._RetainedTextMobject):
        return None
    if getattr(target, "_semantic_handle", None) is None:
        raise NotImplementedError(
            "canonical Text Create/Uncreate requires a typed retained text target"
        )
    reverse = type(animation) is _base.Uncreate
    if not reverse and target._scene is not None:
        if target._scene is scene:
            raise ValueError("Text Create requires a detached target")
        raise ValueError("Text Create target belongs to another Scene")
    if reverse and target._scene not in (None, scene):
        raise ValueError("Text Uncreate target belongs to another Scene")
    return target, reverse


def _canonical_family_reveal_animation(scene: _base.Scene, animation: object):
    """Classify one typed family Create/Uncreate without scheduling its leaves."""
    if type(animation) not in (_base.Create, _base.Uncreate):
        return None
    family = getattr(animation, "target", None)
    if not _compat._is_shared_family(family):
        return None
    leaves = _compat._leaf_mobjects(family)
    if not leaves:
        raise ValueError("canonical family Create/Uncreate requires at least one leaf")
    if any(
        not isinstance(member, _base.Mobject)
        or getattr(member, "_semantic_handle", None) is None
        for member in leaves
    ):
        raise NotImplementedError(
            "canonical family Create/Uncreate requires typed ordinary leaves"
        )
    reverse = type(animation) is _base.Uncreate
    if not reverse and any(member._scene is not None for member in leaves):
        raise ValueError("family Create requires detached leaves")
    if reverse and any(member._scene not in (None, scene) for member in leaves):
        raise ValueError("family Uncreate target belongs to another Scene")
    return family, leaves, reverse


def _canonical_text_play_options(kwargs: dict[str, object]):
    """Marshal flat play overrides separately; Rust retains partial precedence."""
    return _canonical_play_options(dict(kwargs)), _canonical_composition_rate_id(kwargs)


def _canonical_text_write_options(animation: object):
    """Return only explicitly authored leaf options; Rust resolves omitted timing."""
    args = dict(_options.builder_args(animation))
    path_arc = float(args.get("path_arc", 0.0))
    if not math.isfinite(path_arc):
        raise ValueError("Text Write path_arc must be finite")
    if not math.isclose(path_arc, 0.0, abs_tol=1e-15):
        raise NotImplementedError("canonical Text Write does not support path_arc")
    run_time = args.get("run_time")
    lag_ratio = args.get("lag_ratio")
    rate_func = args.get("rate_func")
    return (
        None if run_time is None else float(run_time),
        None if rate_func is None else _rate_functions.easing_from_rate_func(rate_func),
        None if lag_ratio is None else float(lag_ratio),
    )


def _canonical_text_reveal_options(animation: object):
    """Pass authored reveal overrides while Rust owns Create/Uncreate defaults."""
    args = dict(_options.builder_args(animation))
    path_arc = float(args.get("path_arc", 0.0))
    if not math.isfinite(path_arc):
        raise ValueError("Text Create/Uncreate path_arc must be finite")
    if not math.isclose(path_arc, 0.0, abs_tol=1e-15):
        raise NotImplementedError("canonical Text Create/Uncreate does not support path_arc")
    reverse = type(animation) is _base.Uncreate
    introducer = args.get("introducer")
    if reverse:
        remover = None if bool(getattr(animation, "remover", True)) else False
        reverse_rate = (
            None
            if bool(getattr(animation, "reverse_rate_function", True))
            else False
        )
    else:
        remover = args.get("remover")
        reverse_rate = args.get("reverse_rate_function")
    run_time = args.get("run_time")
    lag_ratio = args.get("lag_ratio")
    rate_func = args.get("rate_func")
    return (
        None if run_time is None else float(run_time),
        None if rate_func is None else _rate_functions.easing_from_rate_func(rate_func),
        None if lag_ratio is None else float(lag_ratio),
        None if introducer is None else bool(introducer),
        None if remover is None else bool(remover),
        None if reverse_rate is None else bool(reverse_rate),
    )


def _canonical_subset_display_animation(scene: _base.Scene, animation: object):
    """Classify a prepared ordinary family without inspecting member snapshots."""
    if not isinstance(animation, _lifecycle.ShowIncreasingSubsets):
        return None
    family = animation.group
    leaves = list(family.submobjects)
    if (
        not isinstance(family, (_compat.Group, _compat.VGroup))
        or getattr(family, "_semantic_family_handle", None) is None
        or not leaves
        or any(
            not isinstance(member, _base.Mobject)
            or isinstance(member, (_compat.Group, _compat.VGroup))
            or getattr(member, "_semantic_handle", None) is None
            or (member._scene is not None and member._scene is not scene)
            for member in leaves
        )
    ):
        raise NotImplementedError(
            "canonical subset display requires one ordinary typed direct-member family"
        )
    return family, leaves, animation.mode


def _apply_matrix_target(target: object, animation: object) -> None:
    """Transport ApplyMatrix call shape; Rust owns matrix/path semantics."""
    rows, columns, values = _animate._matrix_arguments(animation.matrix)
    about = _base._as_vec2(animation.about_point)
    is_family = isinstance(target, (_compat.Group, _compat.VGroup))
    handle = getattr(
        target,
        "_semantic_family_handle" if is_family else "_semantic_handle",
        None,
    )
    if handle is None:
        raise NotImplementedError(
            "ApplyMatrix requires a typed semantic Mobject or family"
        )
    context = (
        _semantic_handles._group_target_context(target)
        if is_family
        else _semantic_handles._path_authoring_context(target)
    )
    if context is None:
        engine_call(
            handle.applyMatrix,
            values,
            len(rows),
            columns,
            float(about.x),
            float(about.y),
            operation="ApplyMatrix",
        )
    else:
        engine_call(
            context.applyMatrixFamily if is_family else context.applyMatrix,
            handle,
            values,
            len(rows),
            columns,
            float(about.x),
            float(about.y),
            operation="ApplyMatrix",
        )


def _validate_apply_matrix_target(scene: _base.Scene, source: object) -> None:
    """Check wrapper ownership without assuming Groups carry Mobject fields."""
    if isinstance(source, (_compat.Group, _compat.VGroup)):
        if getattr(source, "_semantic_family_handle", None) is None:
            raise NotImplementedError(
                "ApplyMatrix family target requires a typed semantic family"
            )
        if any(
            getattr(member, "_scene", None) not in (None, scene)
            for member in _compat._leaf_mobjects(source)
        ):
            raise ValueError("ApplyMatrix target belongs to another Scene")
        source_context = _semantic_handles._group_target_context(source)
        if source_context is not None and source_context is not _context(scene):
            raise ValueError("ApplyMatrix target belongs to another Scene")
    elif getattr(source, "_scene", None) not in (None, scene):
        raise ValueError("ApplyMatrix target belongs to another Scene")


def _build_canonical_composition_candidate_steps(
    self: _base.Scene,
    kind: str,
    animations: tuple[object, ...],
    group: object | None,
    kwargs: dict[str, object],
):
    """Build one inert recursive composition tree owned by the WASM context."""
    import _manim_rotate as _rotate

    root_play_kwargs = dict(kwargs)
    if group is None:
        # Flat Transform leaves resolve `path_arc` through their Transform-only
        # Rust option policy; it is not a composition-root timing option.
        root_play_kwargs.pop("path_arc", None)
    play_run_time = _canonical_play_options(root_play_kwargs)
    composition_run_time = None if group is None else group.run_time
    composition_lag_ratio = 0.0 if group is None else float(group.lag_ratio)
    context = _context(self)
    candidate = context.beginOrdinaryCompositionBuilder(
        kind, composition_run_time, composition_lag_ratio, play_run_time,
    )
    candidate.setCompositionRateFunction(
        _rate_functions.easing_from_rate_func(group.rate_func) if group is not None else "linear"
    )
    # For flat Scene.play arguments, shared child option resolution already
    # applies the play rate. Only an explicit group gets a root rate override.
    play_rate = _canonical_composition_rate_id(kwargs) if group is not None else None
    if play_rate is not None:
        candidate.setPlayRateFunction(play_rate)
    reservations: list[tuple[_base.Mobject, object]] = []
    family_registrations: list[_compat.Group] = []
    removals: list[_base.Mobject] = []
    tracker_associations: list[_reactive.ValueTracker] = []
    completed_families: list[object] = []
    next_object_id = self._next_object_id
    reserved_targets: dict[str, object] = {}

    def reserve(target: _base.Mobject):
        nonlocal next_object_id
        key = _semantic_wrapper_key(target)
        if key in reserved_targets:
            return reserved_targets[key]
        reservation = _reserve_typed_binding(
            target, self, getattr(target, "_semantic_handle"), None, object_id=next_object_id,
        )
        reservations.append((target, reservation))
        reserved_targets[key] = reservation
        if not reservation.reuse_existing_identity:
            next_object_id += 1
        return reservation

    def append_leaf(builder: object, animation: object, child_kwargs: dict[str, object]):
        nonlocal next_object_id
        if isinstance(animation, _composition.AnimationGroup):
            nested_kind = "sequence" if isinstance(animation, _composition.Succession) else "parallel"
            nested = yield from build(nested_kind, tuple(animation.animations), animation, {})
            builder.appendComposition(nested)
            return
        if isinstance(animation, _composition.UpdateFromFunc):
            from _manim_updaters import reserve_composition_callback

            target = animation.mobject
            if target._scene is not self:
                raise ValueError("UpdateFromFunc target must belong to this Scene")
            # UpdateFromFunc invokes its callback with no alpha argument, so
            # Manim's easing callable has no effect on this leaf's interval.
            # Strip it before the shared resolver; the enclosing Rust group
            # time map still owns any group-level easing.
            timing_animation = copy.copy(animation)
            timing_animation.anim_args = dict(animation.anim_args)
            timing_animation.anim_args.pop("rate_func", None)
            timing_kwargs = dict(child_kwargs)
            timing_kwargs.pop("rate_func", None)
            child = _canonical_composition_child_options(timing_animation, timing_kwargs)
            if child.lag_ratio != 0 or child.path_arc != 0 or child.reverse_rate_function:
                raise NotImplementedError(
                    "UpdateFromFunc supports duration and rate function options"
                )
            callback_id = reserve_composition_callback(
                self, target, animation.update_function
            )
            from _manim_updaters import native_layout_replace_target
            layout_target = native_layout_replace_target(target, animation.update_function)
            if layout_target is None:
                builder.appendCallbackInterval(
                    target._semantic_handle, str(callback_id), float(child.run_time),
                )
            else:
                builder.appendLayoutReplaceInterval(
                    target._semantic_handle, layout_target._semantic_handle,
                    str(callback_id), float(child.run_time),
                )
            return
        from _noon_spatial import WorldTransformTo, CameraProfileTo, _bulk
        if isinstance(animation, (WorldTransformTo, CameraProfileTo)):
            target = animation.mobject
            if target._scene is not self:
                raise ValueError("WorldTransformTo target must belong to this Scene")
            child = _canonical_composition_child_options(animation, child_kwargs)
            if child.lag_ratio != 0 or child.path_arc != 0 or child.reverse_rate_function:
                raise NotImplementedError("world endpoints support duration and rate function options")
            append = (builder.appendCameraProfile if isinstance(animation, CameraProfileTo)
                      else builder.appendWorldTransform)
            append(target._semantic_handle, _bulk(animation.endpoint),
                   float(child.run_time), str(child.rate_func))
            return
        if type(animation) is _animate.MoveAlongPath:
            target, path = animation.mobject, animation.path
            if target._scene is not self or path._scene is not self:
                raise ValueError("MoveAlongPath target and path must belong to this Scene")
            child = _canonical_composition_child_options(animation, child_kwargs)
            if child.lag_ratio != 0 or child.path_arc != 0 or child.reverse_rate_function:
                raise NotImplementedError("MoveAlongPath currently supports duration and rate function options")
            builder.appendMoveAlongPath(
                target._semantic_handle,
                path._semantic_handle,
                float(child.run_time),
                str(child.rate_func),
            )
            return
        cyclic_replace = _canonical_cyclic_replace_transform(self, animation, child_kwargs)
        if cyclic_replace is not None:
            yield from append_leaf(builder, cyclic_replace, child_kwargs)
            return
        if type(animation) is _animate.ApplyMatrix:
            # Validate generic animation options before target preparation. Nonzero
            # path_arc remains outside this first pointwise-matrix slice.
            _canonical_composition_child_options(animation, child_kwargs)
            source = animation.source
            _validate_apply_matrix_target(self, source)
            target = source._copy_for_animate_target()
            _apply_matrix_target(target, animation)
            transform = _base.Transform(source, target, **animation.anim_args)
            yield from append_leaf(builder, transform, child_kwargs)
            return
        if type(animation) is _animate.ScaleInPlace:
            # Resolve options before creating a target. Copy/scale and effective
            # play-begin state belong to the shared semantic operations.
            _canonical_composition_child_options(animation, child_kwargs)
            source = animation.source
            if isinstance(source, (_compat.Group, _compat.VGroup)):
                if not _compat._leaf_mobjects(source) or any(
                    member._scene is not self for member in _compat._leaf_mobjects(source)
                ):
                    raise NotImplementedError("ScaleInPlace family must belong to this Scene")
            elif source._scene not in (None, self):
                raise ValueError("ScaleInPlace target belongs to another Scene")
            target = source._copy_for_animate_target()
            target.scale(animation.scale_factor)
            transform = _base.Transform(source, target, **animation.anim_args)
            yield from append_leaf(builder, transform, child_kwargs)
            return
        if _canonical_tracker_builder(animation):
            tracker = animation.tracker
            if animation.target_value is None:
                raise ValueError("ValueTracker.animate must call set_value or increment_value")
            canonical = tracker._canonical_context_handle()
            if canonical is not None:
                tracker_context, handle = canonical
                if tracker._scene is not self or tracker_context is not context:
                    raise ValueError("ValueTracker belongs to another Scene")
            else:
                if tracker._scene is not None:
                    raise ValueError("ValueTracker belongs to another Scene")
                handle = tracker._detached_canonical_handle()
                tracker_associations.append(tracker)
            child = _canonical_composition_child_options(animation, child_kwargs)
            builder.appendValueTracker(
                handle, float(animation.target_value), float(child.run_time), str(child.rate_func),
            )
            return
        if isinstance(animation, _composition.Wait):
            if child_kwargs:
                raise NotImplementedError("Wait inside a composition does not accept play timing overrides")
            builder.appendWait(float(animation.run_time))
            return
        if isinstance(animation, _rotate.FocusOn):
            if animation.focus_mobject is not None and (group is not None or len(animations) != 1):
                raise NotImplementedError("FocusOn of a Mobject requires an isolated fixed-center play")
            if animation.focus_mobject is not None and not _rotate._points_close(
                animation.focus_mobject.get_center(), animation.focus_point
            ):
                raise NotImplementedError("FocusOn requires a fixed focus Mobject center")
            child = _canonical_composition_child_options(animation, child_kwargs)
            x, y = animation.focus_point
            color = animation.color
            builder.appendFocusOn(
                float(x), float(y), float(animation.opacity),
                float(color.red), float(color.green), float(color.blue),
                float(child.run_time), str(child.rate_func),
            )
            return
        passing_flash = _canonical_passing_flash_animation(self, animation)
        if passing_flash is not None:
            child_run_time, rate_function = _canonical_passing_flash_options(
                animation, child_kwargs
            )
            reservation = reserve(passing_flash) if passing_flash._scene is None else None
            entering_id = (
                ""
                if reservation is None or reservation.reuse_existing_identity
                else str(reservation.object.id)
            )
            builder.appendPassingFlash(
                entering_id,
                passing_flash._semantic_handle,
                float(animation.time_width),
                child_run_time,
                rate_function,
            )
            removals.append(passing_flash)
            return
        family_reveal = _canonical_family_reveal_animation(self, animation)
        if family_reveal is not None:
            family, leaves, reverse = family_reveal
            (
                child_run_time,
                rate_function,
                child_lag_ratio,
                introducer,
                remover,
                reverse_rate_function,
            ) = _canonical_text_reveal_options(animation)
            builder.appendFamilyReveal(
                family._semantic_family_handle,
                reverse,
                introducer,
                remover,
                reverse_rate_function,
                child_run_time,
                rate_function,
                child_lag_ratio,
                *_canonical_text_play_options(child_kwargs),
            )
            detached = [member for member in leaves if member._scene is None]
            if detached:
                family_registrations.append(family)
                for member in detached:
                    reservation = reserve(member)
                    if not reservation.reuse_existing_identity:
                        builder.appendFamilyRevealEntering(
                            str(reservation.object.id), member._semantic_handle
                        )
            removes = reverse if remover is None else remover
            if removes:
                removals.extend(leaves)
            return
        text_reveal = _canonical_text_reveal_animation(self, animation)
        if text_reveal is not None:
            target, reverse = text_reveal
            (
                child_run_time,
                rate_function,
                child_lag_ratio,
                introducer,
                remover,
                reverse_rate_function,
            ) = _canonical_text_reveal_options(animation)
            reservation = reserve(target) if target._scene is None else None
            builder.appendTextReveal(
                ""
                if reservation is None or reservation.reuse_existing_identity
                else str(reservation.object.id),
                target._semantic_handle,
                reverse,
                introducer,
                remover,
                reverse_rate_function,
                child_run_time,
                rate_function,
                child_lag_ratio,
                *_canonical_text_play_options(child_kwargs),
            )
            removes = reverse if remover is None else remover
            if removes:
                removals.append(target)
            return
        family_fade = _canonical_family_fade_animation(self, animation)
        if family_fade is not None:
            family, leaves, direction = family_fade
            child = _canonical_fade_options(
                animation, child_kwargs, allow_family_lag=True
            )
            if child is None:
                raise NotImplementedError("unsupported canonical family Fade options")
            builder.appendFamilyFade(
                family._semantic_family_handle,
                direction,
                float(child.run_time),
                str(child.rate_func),
                float(child.lag_ratio),
            )
            if direction == "in":
                family_registrations.append(family)
                for member in leaves:
                    reservation = reserve(member)
                    if not reservation.reuse_existing_identity:
                        builder.appendFamilyFadeEntering(
                            str(reservation.object.id), member._semantic_handle
                        )
            else:
                removals.extend(leaves)
            return
        arrow_grow = _canonical_arrow_grow_animation(self, animation)
        if arrow_grow is not None:
            family, arrow_handle, leaves = arrow_grow
            child = _canonical_affine_options(
                animation,
                child_kwargs,
                builder_args=dict(getattr(animation, "anim_args", {})),
                allow_family_lag=True,
            )
            if child is None:
                raise NotImplementedError("unsupported shared GrowArrow options")
            builder.appendFamilyArrowGrow(
                arrow_handle,
                float(child.run_time),
                str(child.rate_func),
                float(child.lag_ratio),
            )
            family_registrations.append(family)
            for member in leaves:
                reservation = reserve(member)
                if not reservation.reuse_existing_identity:
                    builder.appendFamilyArrowGrowEntering(
                        str(reservation.object.id), member._semantic_handle
                    )
            return
        family_write = _canonical_text_family_write_animation(self, animation)
        if family_write is not None:
            family, leaves = family_write
            child_run_time, rate_function, child_lag_ratio = (
                _canonical_text_write_options(animation)
            )
            builder.appendFamilyTextWrite(
                family._semantic_family_handle,
                bool(animation.reverse),
                bool(animation.introducer),
                bool(animation.remover),
                bool(animation.reverse_rate_function),
                child_run_time,
                rate_function,
                child_lag_ratio,
                *_canonical_text_play_options(child_kwargs),
            )
            if animation.introducer:
                family_registrations.append(family)
                for member in leaves:
                    reservation = reserve(member)
                    if not reservation.reuse_existing_identity:
                        builder.appendFamilyTextWriteEntering(
                            str(reservation.object.id), member._semantic_handle
                        )
            if animation.remover:
                removals.extend(leaves)
            return
        text_write = _canonical_text_write_animation(self, animation)
        if text_write is not None:
            child_run_time, rate_function, child_lag_ratio = (
                _canonical_text_write_options(animation)
            )
            reservation = reserve(text_write) if animation.introducer and text_write._scene is None else None
            if animation.remover:
                removals.append(text_write)
            builder.appendTextWrite(
                "" if reservation is None else str(reservation.object.id),
                text_write._semantic_handle,
                bool(animation.reverse),
                bool(animation.introducer),
                bool(animation.remover),
                bool(animation.reverse_rate_function),
                child_run_time,
                rate_function,
                child_lag_ratio,
                *_canonical_text_play_options(child_kwargs),
            )
            return
        subset = _canonical_subset_display_animation(self, animation)
        if subset is not None:
            family, leaves, mode = subset
            resolved = _options.resolve(
                builder_args=_options.builder_args(animation),
                default_lag_ratio=0.0,
                play_run_time=child_kwargs.get("run_time", child_kwargs.get("duration")),
                play_easing=child_kwargs.get("easing"),
                play_rate_func=child_kwargs.get("rate_func"),
                play_lag_ratio=child_kwargs.get("lag_ratio"),
            )
            if (
                resolved.lag_ratio != 0.0
                or resolved.path_arc != 0.0
                or resolved.reverse_rate_function
            ):
                raise NotImplementedError(
                    "canonical subset display does not support lag, path, or reverse options"
                )
            builder.appendFamilySubsetDisplay(
                family._semantic_family_handle,
                mode,
                float(resolved.run_time),
                str(resolved.rate_func),
            )
            for member in leaves:
                if member._scene is None:
                    reservation = reserve(member)
                    builder.appendFamilySubsetDisplayEntering(
                        str(reservation.object.id), member._semantic_handle
                    )
            return
        border_fill = _canonical_draw_border_then_fill_animation(self, animation)
        if border_fill is not None:
            target, family, leaves, phase_rate = border_fill
            args = dict(getattr(animation, "anim_args", {}))
            args["rate_func"] = _rate_functions.linear
            child = _canonical_affine_options(
                animation, child_kwargs, builder_args=args, allow_family_lag=family is not None
            )
            if child is None or child.rate_func != "linear":
                raise NotImplementedError(
                    "canonical DrawBorderThenFill requires linear outer timing"
                )
            color = getattr(animation, "stroke_color", None)
            rgba = (None, None, None, None) if color is None else tuple(
                float(getattr(color, name)) for name in ("red", "green", "blue", "alpha")
            )
            width = _compat._manim_stroke_width(animation.stroke_width)
            introducer = bool(getattr(animation, "introducer", True))
            detached = [member for member in leaves if member._scene is None]
            if family is None:
                member = leaves[0]
                reservation = reserve(member) if detached else None
                object_id = "" if reservation is None else str(reservation.object.id)
                builder.appendDrawBorderThenFillMobject(
                    object_id, member._semantic_handle, width, *rgba, phase_rate,
                    introducer, float(child.run_time), "linear",
                )
            else:
                builder.appendDrawBorderThenFillFamily(
                    family._semantic_family_handle, width, *rgba, phase_rate,
                    introducer, float(child.run_time), "linear", float(child.lag_ratio),
                )
                for member in detached:
                    reservation = reserve(member)
                    builder.appendDrawBorderThenFillFamilyEntering(
                        str(reservation.object.id), member._semantic_handle
                    )
            return
        from _noon_effects import Dissolve
        if isinstance(animation, Dissolve):
            target = animation.mobject
            family = _semantic_handles._is_shared_family(target)
            leaves = _compat._leaf_mobjects(target) if family else [target]
            if not leaves or any(getattr(member, "_semantic_handle", None) is None for member in leaves):
                raise NotImplementedError("Dissolve requires shared semantic handles")
            if any(member._scene not in (None, self) for member in leaves):
                raise ValueError("Dissolve target belongs to another Scene")
            child = _options.resolve_transform(
                builder_args=_options.builder_args(animation), default_lag_ratio=0.0,
                play_run_time=child_kwargs.get("run_time", child_kwargs.get("duration")),
                play_easing=child_kwargs.get("easing"), play_rate_func=child_kwargs.get("rate_func"),
                play_lag_ratio=child_kwargs.get("lag_ratio"), play_path_arc=child_kwargs.get("path_arc"),
            )
            if child.path_arc != 0.0 or child.lag_ratio != 0.0:
                raise NotImplementedError("Dissolve supports a single scope clock without path arcs or member lag")
            parameters = (animation.direction, animation.seed, animation.softness,
                animation.introducer, animation.remover, float(child.run_time), str(child.rate_func),
                float(child.lag_ratio), bool(child.reverse_rate_function))
            detached = [member for member in leaves if member._scene is None]
            if family:
                builder.appendDissolveFamily(target._semantic_family_handle, *parameters)
                if detached:
                    family_registrations.append(target)
                for member in detached:
                    reservation = reserve(member)
                    if not reservation.reuse_existing_identity:
                        builder.appendDissolveFamilyEntering(str(reservation.object.id), member._semantic_handle)
            else:
                reservation = reserve(target) if detached else None
                builder.appendDissolveMobject("" if reservation is None else str(reservation.object.id), target._semantic_handle, *parameters)
            removes = animation.remover if animation.remover is not None else animation.direction == "out"
            if removes:
                removals.extend(leaves)
            return
        pulse = _canonical_glow_pulse_animation(self, animation)
        if pulse is not None:
            builder.appendGlowPulseMobject(
                pulse._semantic_handle, *_glow_pulse_parameters(animation, child_kwargs),
            )
            return
        indicate = _canonical_indicate_animation(self, animation)
        if indicate is not None:
            target, family = indicate
            method = builder.appendIndicateFamily if family else builder.appendIndicateMobject
            handle = getattr(
                target,
                "_semantic_family_handle" if family else "_semantic_handle",
            )
            method(handle, *_indicate_parameters(animation, child_kwargs))
            return
        family_transform = _canonical_family_transform_animation(self, animation)
        if family_transform is not None:
            source, target, leaf, entering = family_transform
            matching = type(leaf) in (_animate.TransformMatchingShapes, _animate.TransformMatchingTex)
            source_matching = type(leaf) is _animate.TransformMatchingTex
            # Manim constructor options belong to the Transform/Fade children;
            # Scene.play options belong to their enclosing AnimationGroup.
            child = _canonical_transform_options(
                leaf, {} if matching else child_kwargs, allow_family_lag=True
            )
            if child is None:
                raise NotImplementedError("unsupported canonical family Transform options")
            # The shared Rust Transform policy resolves supported rate IDs and
            # validates their trajectories; forward that result without a second
            # Python easing profile.
            destination = builder
            if matching:
                if any(child_kwargs.get(name) not in (None, 0.0)
                       for name in ("lag_ratio", "path_arc")):
                    raise NotImplementedError(
                        "TransformMatchingShapes does not yet support play-level lag or path options"
                    )
                outer_kwargs = dict(child_kwargs)
                outer_kwargs.pop("path_arc", None)
                outer_duration = _canonical_play_options(outer_kwargs)
                destination = context.beginOrdinaryCompositionBuilder(
                    "parallel", outer_duration, 0.0, None,
                )
                destination.setCompositionRateFunction(
                    _canonical_composition_rate_id(child_kwargs) or "linear"
                )
            append_family_transform = (
                (destination.appendMatchingSourceFamilyTransformTo if source_matching else destination.appendMatchingFamilyTransformTo)
                if matching else (
                    destination.appendFamilyMethodTargetTo
                    if isinstance(leaf, _animate._AlignedGroupAnimationBuilder)
                    else destination.appendFamilyTransformTo
                )
            )
            parameters = (
                source._semantic_family_handle,
                target._semantic_family_handle,
                float(child.run_time),
                str(child.rate_func),
                float(child.lag_ratio),
                float(child.path_arc),
            )
            if source_matching:
                keys = array_value([term for pair in leaf.key_map.items() for term in pair])
                parameters += (keys,)
            append_family_transform(*parameters)
            if entering is not None:
                family_registrations.append(source)
                for member in entering:
                    if _semantic_wrapper_key(member) in reserved_targets:
                        continue
                    reservation = reserve(member)
                    if not reservation.reuse_existing_identity:
                        destination.appendFamilyMethodTargetEntering(
                            str(reservation.object.id), member._semantic_handle
                        )
            if matching:
                builder.appendComposition(destination)
                completed_families.extend((source, target))
            return
        if isinstance(animation, _composition.Add):
            if child_kwargs:
                raise NotImplementedError("Add inside a composition does not accept play timing overrides")
            if not isinstance(animation.mobject, _base.Mobject) or isinstance(animation.mobject, (_compat.Group, _compat.VGroup)):
                raise NotImplementedError("canonical Add requires one detached typed leaf")
            member = animation.mobject
            if getattr(member, "_semantic_handle", None) is None or member._scene is not None:
                raise NotImplementedError("canonical Add requires one detached typed leaf")
            reservation = reserve(member)
            builder.appendAdd(str(reservation.object.id), getattr(member, "_semantic_handle"), float(animation.run_time), "linear")
            return
        lifecycle = _canonical_affine_lifecycle_animation(self, animation)
        if lifecycle is not None:
            target, lifecycle_animation = lifecycle
            child = _canonical_composition_child_options(lifecycle_animation, child_kwargs)
            if child.lag_ratio != 0.0 or child.path_arc != 0.0 or child.reverse_rate_function:
                raise NotImplementedError("canonical lifecycle leaves do not support lag or path options")
            if getattr(lifecycle_animation, "_canonical_affine_lifecycle", None) == "shrink":
                direction, endpoint, x, y, rotation_offset, color = "remove-to", "effective-center", 0.0, 0.0, 0.0, None
            else:
                direction, endpoint = "introduce-from", "point"
                point = lifecycle_animation.point
                x, y = float(point.x), float(point.y)
                rotation_offset = -float(lifecycle_animation.angle) if type(lifecycle_animation).__name__ == "SpinInFromNothing" else 0.0
                color = getattr(lifecycle_animation, "point_color", None)
            rgba = (None, None, None, None) if color is None else tuple(float(getattr(color, name)) for name in ("red", "green", "blue", "alpha"))
            reservation = reserve(target) if target._scene is None else None
            if direction == "remove-to":
                removals.append(target)
            object_id = str(reservation.object.id) if reservation is not None else ""
            builder.appendAffineLifecycle(object_id, getattr(target, "_semantic_handle"), direction, endpoint, x, y, rotation_offset, *rgba, float(child.run_time), str(child.rate_func))
            return
        fade = _canonical_fade_animation(self, animation)
        if fade is not None:
            target, direction = fade
            child = _canonical_fade_options(animation, child_kwargs)
            if child is None:
                raise NotImplementedError("unsupported canonical fade options")
            endpoint = _canonical_fade_endpoint(animation)
            assert endpoint is not None
            scale_factor, translation, x, y = endpoint
            if direction == "in":
                reservation = reserve(target)
                object_id = (
                    ""
                    if reservation.reuse_existing_identity
                    else str(reservation.object.id)
                )
            else:
                object_id = ""
                removals.append(target)
            builder.appendFade(
                object_id,
                getattr(target, "_semantic_handle"),
                direction,
                scale_factor,
                translation,
                x,
                y,
                float(child.run_time),
                str(child.rate_func),
            )
            return
        uncreated = _canonical_uncreate_animation(self, animation)
        if uncreated is not None:
            child = _canonical_uncreate_options(animation, child_kwargs)
            if child is None:
                raise NotImplementedError("unsupported shared Uncreate options")
            reservation = reserve(uncreated) if uncreated._scene is None else None
            entering_id = "" if reservation is None or reservation.reuse_existing_identity else str(reservation.object.id)
            remover = bool(getattr(animation, "remover", True))
            builder.appendUncreate(
                entering_id, uncreated._semantic_handle,
                float(child.run_time), str(child.rate_func),
                remover, bool(getattr(animation, "reverse_rate_function", True)),
            )
            if remover:
                removals.append(uncreated)
            return
        created = _canonical_create_animation(self, animation)
        if created is not None:
            child = _canonical_create_options(animation, child_kwargs)
            if child is None:
                raise NotImplementedError("unsupported canonical Create options")
            reservation = reserve(created) if created._scene is None else None
            entering_id = "" if reservation is None or reservation.reuse_existing_identity else str(reservation.object.id)
            builder.appendCreate(entering_id, getattr(created, "_semantic_handle"), float(child.run_time), str(child.rate_func), bool(child.reverse_rate_function))
            return
        affine = _canonical_affine_animation(self, animation)
        if affine is not None:
            source, target, leaf = affine
            child = _canonical_transform_options(leaf, child_kwargs)
            if child is None:
                raise NotImplementedError("unsupported canonical Transform options")
            source_handle = getattr(source, "_semantic_handle")
            target_handle = getattr(target, "_semantic_handle")
            # Rust classifies current retained content, including images and
            # generic wrappers after content replacement. Such content keeps
            # the same affine channels as native authoring; only vector method
            # targets request point correspondence. Do not infer this from the
            # Python wrapper class or relax explicit compiler admission.
            point_correspondence = (
                type(leaf) is _animate._AlignedAnimationBuilder
                and not math.isclose(
                    float(source_handle.rotation),
                    float(target_handle.rotation),
                    abs_tol=1e-12,
                )
                and not bool(_semantic_handles._point_query_observation(
                    source, "RequiresContentBoundary"
                ))
            )
            if type(leaf) is _animate._AlignedAnimationBuilder:
                entering_id = str(reserve(source).object.id) if source._scene is None else None
                builder.appendMethodTransformTo(
                    entering_id, source_handle, target_handle, point_correspondence,
                    float(child.run_time), str(child.rate_func), float(child.path_arc),
                    bool(child.reverse_rate_function),
                )
                return
            if source._scene is None:
                reservation = reserve(source)
                method = builder.appendEnteringPointTransformTo if point_correspondence else builder.appendEnteringTransformTo
                method(
                    str(reservation.object.id), source_handle, target_handle,
                    float(child.run_time), str(child.rate_func), float(child.path_arc),
                    bool(child.reverse_rate_function),
                )
            else:
                method = builder.appendPointTransformTo if point_correspondence else builder.appendTransformTo
                method(
                    source_handle, target_handle, float(child.run_time),
                    str(child.rate_func), float(child.path_arc),
                    bool(child.reverse_rate_function),
                )
            return
        if type(animation) in (_rotate.Rotate, _rotate.Rotating):
            target = animation.mobject
            if not isinstance(target, _base.Mobject) or getattr(target, "_semantic_handle", None) is None:
                raise NotImplementedError("canonical Rotate requires a typed Mobject")
            child = _canonical_composition_child_options(animation, child_kwargs)
            angle = float(animation.angle) * _rotate._axis_sign(animation.axis)
            if animation.about_point is not None:
                point = _base._as_vec2(animation.about_point)
                pivot_kind, pivot_x, pivot_y = "point", point.x, point.y
            elif animation.about_edge is not None:
                edge = _base._as_vec2(animation.about_edge)
                pivot_kind, pivot_x, pivot_y = "edge", edge.x, edge.y
            else:
                pivot_kind, pivot_x, pivot_y = "center", 0.0, 0.0
            entering_id = str(reserve(target).object.id) if target._scene is None else None
            builder.appendManimRotate(
                entering_id, target._semantic_handle, angle,
                pivot_kind, float(pivot_x), float(pivot_y),
                float(child.run_time), str(child.rate_func),
            )
            return
        raise NotImplementedError(f"canonical composition does not support {type(animation).__name__}")

    def build(root_kind: str, root_animations: tuple[object, ...], root_group: object | None, root_kwargs: dict[str, object]):
        # Recursion uses a fresh inert builder while one reservation accumulator is shared.
        nested = context.beginOrdinaryCompositionBuilder(
            root_kind,
            None if root_group is None else root_group.run_time,
            0.0 if root_group is None else float(root_group.lag_ratio),
            None if root_group is not None else _canonical_play_options(dict(root_kwargs)),
        )
        nested.setCompositionRateFunction(
            _rate_functions.easing_from_rate_func(root_group.rate_func) if root_group is not None else "linear"
        )
        play_rate = _canonical_composition_rate_id(root_kwargs)
        if play_rate is not None:
            nested.setPlayRateFunction(play_rate)
        for child_animation in root_animations:
            yield from append_leaf(nested, child_animation, {} if root_group is not None else root_kwargs)
            yield None
        return nested

    for animation in animations:
        yield from append_leaf(candidate, animation, {} if group is not None else kwargs)
        yield None
    try:
        supported = bool(context.ordinaryCanPlayComposition(candidate))
    except Exception as error:
        raise_engine_error(error, operation="Scene.play")
    if supported:
        yield None
    return (
        candidate,
        reservations,
        family_registrations,
        removals,
        tracker_associations,
        tuple(completed_families),
    ) if supported else False


def _build_canonical_composition_candidate(
    self: _base.Scene,
    kind: str,
    animations: tuple[object, ...],
    group: object | None,
    kwargs: dict[str, object],
):
    steps = _build_canonical_composition_candidate_steps(self, kind, animations, group, kwargs)
    try:
        while True:
            next(steps)
    except StopIteration as result:
        return result.value
    except RuntimeError as error:
        # PEP 479 wraps a StopIteration raised by a synchronous leaf inside the
        # generator. Preserve the public synchronous builder's original error.
        if (error.args == ("generator raised StopIteration",)
                and isinstance(error.__cause__, StopIteration)):
            raise error.__cause__
        raise
    finally:
        steps.close()


async def _build_canonical_composition_candidate_cooperatively(
    self: _base.Scene,
    kind: str,
    animations: tuple[object, ...],
    group: object | None,
    kwargs: dict[str, object],
):
    from _manim_source_execution import await_source_checkpoint

    steps = _build_canonical_composition_candidate_steps(self, kind, animations, group, kwargs)
    try:
        while True:
            try:
                next(steps)
            except StopIteration as result:
                return result.value
            await await_source_checkpoint()
    finally:
        steps.close()


def _play_canonical_composition(
    self: _base.Scene,
    candidate: object,
    reservations: list[tuple[_base.Mobject, object]],
    family_registrations: list[_compat.Group],
    removals: list[_base.Mobject],
    tracker_associations: list[_reactive.ValueTracker],
    completed_families: tuple[object, ...] = (),
) -> _base.Scene | _SemanticContinuationAwaitable:
    _start_default_synchronous_continuation(self)
    context = _context(self)
    pending = None
    try:
        if _semantic_continuation_active(self):
            _require_semantic_continuation_active(self)
            _prepare_semantic_continuation_callbacks(self, context)
            try:
                context.beginOrdinaryComposition(candidate)
            except Exception as error:
                if not is_effect_preparation_required(error):
                    raise
                pending = context.prepareOrdinaryComposition(candidate)
        else:
            context.ordinaryPlayComposition(candidate)
    except Exception as error:
        raise_engine_error(error, operation="Scene.play")
    def activated() -> None:
        for tracker in tracker_associations:
            tracker._commit_canonical_association(self, context)
        for source, reservation in reservations:
            handle = getattr(source, "_semantic_handle")
            _commit_typed_binding(source, self, reservation, handle)
            register = getattr(self, "_register_top_level", None)
            if register is not None:
                register(source)
        register = getattr(self, "_register_top_level", None)
        if register is not None:
            for family in family_registrations:
                register(family)
    def completed() -> None:
        _associate_published_wrappers(self, completed_families, operation="Scene.completion")
        for target in removals:
            _reconcile_fade_membership(self, target, "out")

    if pending is not None:
        from _noon_host import noonPrepareSemanticEffects

        if _async_continuation_active(self):
            async def play_prepared():
                event_json = await engine_await(noonPrepareSemanticEffects(context, pending), operation="Scene.play")
                activated()
                await _await_semantic_continuation(self, event_json)

            return _SemanticContinuationAwaitable(self, completed, operation=play_prepared)
        from _noon_host import wait_sync as run_sync
        event_json = engine_call(run_sync, noonPrepareSemanticEffects(context, pending), operation="Scene.play")
        activated()
        _synchronous_continuation_wait(self, event_json)
        completed()
        return self

    activated()
    if _async_continuation_active(self):
        return _continuation_awaitable(self, completed)
    if _synchronous_continuation_active(self):
        _synchronous_continuation_wait(self)
        completed()
        return self
    completed()
    return self


def _play(self, *args, **kwargs):
    _require_portable_barrier_admission(self)
    group = args[0] if len(args) == 1 and isinstance(args[0], _composition.AnimationGroup) else None
    kind = "sequence" if isinstance(group, _composition.Succession) else "parallel"
    animations = tuple(group.animations) if group is not None else args
    if (
        getattr(self, _PORTABLE_BARRIER_CALL, False)
        and _async_continuation_active(self)
        and cooperative_source_yield_active()
    ):
        async def build_and_play():
            candidate = await _build_canonical_composition_candidate_cooperatively(
                self, kind, animations, group, kwargs,
            )
            if candidate is False:
                raise NotImplementedError(
                    "Scene.play request is unsupported by the shared Rust engine"
                )
            pending = _play_canonical_composition(self, *candidate)
            if isinstance(pending, _SemanticContinuationAwaitable):
                await pending

        return _SemanticContinuationAwaitable(self, operation=build_and_play)
    candidate = _build_canonical_composition_candidate(self, kind, animations, group, kwargs)
    if candidate is False:
        raise NotImplementedError("Scene.play request is unsupported by the shared Rust engine")
    return _play_canonical_composition(self, *candidate)


def _canonical_value_tracker(self: _base.Scene, value: float = 0.0) -> _reactive.ValueTracker:
    context = _context(self)
    return _reactive.ValueTracker._from_canonical(
        self, context, engine_call(context.createValueTracker, float(value), operation="Scene.value_tracker")
    )


def _canonical_vector_signal(scene: _base.Scene, method: str) -> _reactive.NativeVectorSignal:
    context = _context(scene)
    try:
        handle = getattr(context, method)()
    except Exception as error:
        raise_engine_error(error)
    return _reactive.NativeVectorSignal._from_canonical(scene, context, handle)


def _canonical_tracker_signal(
    scene: _base.Scene, method: str, *args: object
) -> _reactive.ValueTracker:
    context = _context(scene)
    try:
        handle = getattr(context, method)(*args)
    except Exception as error:
        raise_engine_error(error)
    return _reactive.ValueTracker._from_canonical(scene, context, handle)


def _canonical_pointer_position_signal(self: _base.Scene) -> _reactive.NativeVectorSignal:
    return _canonical_vector_signal(self, "pointerPositionSignal")


def _canonical_viewport_size_signal(self: _base.Scene) -> _reactive.NativeVectorSignal:
    return _canonical_vector_signal(self, "viewportSizeSignal")


def _canonical_wheel_delta_signal(self: _base.Scene) -> _reactive.NativeVectorSignal:
    return _canonical_vector_signal(self, "wheelDeltaSignal")


def _canonical_key_state_signal(
    self: _base.Scene, code: str, initial: bool = False
) -> _reactive.NativeBoolSignal:
    code = _reactive._nonempty_string("code", code)
    if not isinstance(initial, bool):
        raise TypeError("initial must be a bool")
    context = _context(self)
    try:
        handle = context.keyStateSignal(code, initial)
    except Exception as error:
        raise_engine_error(error)
    return _reactive.NativeBoolSignal._from_canonical(self, context, handle)


def _canonical_control_signal(
    self: _base.Scene, name: str, value: float = 0.0
) -> _reactive.ValueTracker:
    name = _reactive._nonempty_string("name", name)
    value = _reactive._finite_scalar("value", value)
    return _canonical_tracker_signal(self, "controlSignal", name, value)


def _canonical_pointer_down_events(
    self: _base.Scene, button: int = 0
) -> _reactive.ValueTracker:
    button = _reactive._button(button)
    return _canonical_tracker_signal(self, "pointerDownEvents", button)


def _canonical_wheel_events(self: _base.Scene) -> _reactive.ValueTracker:
    return _canonical_tracker_signal(self, "wheelEvents")


def _canonical_control_commit_events(
    self: _base.Scene, name: str
) -> _reactive.ValueTracker:
    name = _reactive._nonempty_string("name", name)
    return _canonical_tracker_signal(self, "controlCommitEvents", name)


def _is_canonical_scene(scene: _base.Scene) -> bool:
    return getattr(scene, "_canonical_authoring_context", None) is not None


def _canonical_bound_mobject(
    scene: _base.Scene, mobject: object, operation: str
) -> object:
    if not isinstance(mobject, _base.Mobject) or mobject._scene is not scene:
        raise ValueError(f"{operation} target must belong to this Scene")
    handle = getattr(mobject, "_semantic_handle", None)
    if handle is None:
        raise ValueError(f"{operation} requires a typed semantic Mobject")
    return handle


def _canonical_signal_handle(
    scene: _base.Scene, signal: object, expected: type, operation: str
) -> tuple[object, object]:
    if not isinstance(signal, expected):
        raise TypeError(f"{operation} expects a {expected.__name__}")
    if isinstance(signal, _reactive.ValueTracker):
        _associate_tracker(scene, signal)
    canonical = signal._canonical_context_handle()
    if canonical is None:
        if _is_canonical_scene(scene):
            raise ValueError(f"{operation} cannot mix legacy and canonical signals")
        raise TypeError(f"{operation} expects a canonical {expected.__name__}")
    context, handle = canonical
    if context is not getattr(scene, "_canonical_authoring_context", None):
        raise ValueError(f"{expected.__name__} belongs to another canonical Scene context")
    return context, handle


def _canonical_bind_signal(
    self: _base.Scene,
    mobject: object,
    signal: object,
    expected: type,
    operation: str,
    method: str,
) -> _base.Scene:
    handle = _canonical_bound_mobject(self, mobject, operation)
    context, signal_handle = _canonical_signal_handle(self, signal, expected, operation)
    try:
        getattr(context, method)(handle, signal_handle)
    except Exception as error:
        raise_engine_error(error)
    return self


def _unsupported_native_source(operation: str) -> None:
    raise NotImplementedError(
        f"{operation} is not supported by canonical native input authoring"
    )


def _canonical_pointer_button_signal(
    self: _base.Scene, button: int = 0, initial: bool = False
) -> _reactive.NativeBoolSignal:
    _unsupported_native_source("pointer_button_signal")


def _canonical_gesture_delta_signal(
    self: _base.Scene, name: str
) -> _reactive.NativeVectorSignal:
    _unsupported_native_source("gesture_delta_signal")


def _canonical_pointer_up_events(self: _base.Scene, button: int = 0) -> _reactive.ValueTracker:
    _unsupported_native_source("pointer_up_events")


def _canonical_key_press_events(self: _base.Scene, code: str) -> _reactive.ValueTracker:
    _unsupported_native_source("key_press_events")


def _canonical_key_release_events(self: _base.Scene, code: str) -> _reactive.ValueTracker:
    _unsupported_native_source("key_release_events")


def _canonical_gesture_events(self: _base.Scene, name: str) -> _reactive.ValueTracker:
    _unsupported_native_source("gesture_events")


def _canonical_bind_rotation_dispatch(
    self: _base.Scene, mobject: object, tracker: object
) -> _base.Scene:
    if isinstance(tracker, _reactive.ValueTracker) and (
        tracker._canonical_context_handle() is not None
        or tracker._detached_canonical_handle() is not None
    ):
        return _canonical_bind_signal(
            self, mobject, tracker, _reactive.ValueTracker, "bind_rotation", "bindRotation"
        )
    _unsupported_native_source("bind_rotation")


def _canonical_bind_opacity_dispatch(
    self: _base.Scene, mobject: object, tracker: object
) -> _base.Scene:
    if isinstance(tracker, _reactive.ValueTracker) and (
        tracker._canonical_context_handle() is not None
        or tracker._detached_canonical_handle() is not None
    ):
        return _canonical_bind_signal(
            self, mobject, tracker, _reactive.ValueTracker, "bind_opacity", "bindOpacity"
        )
    _unsupported_native_source("bind_opacity")


def _canonical_bind_presence_dispatch(
    self: _base.Scene, mobject: object, signal: object
) -> _base.Scene:
    if isinstance(signal, _reactive.NativeBoolSignal) and signal._canonical_context_handle() is not None:
        return _canonical_bind_signal(
            self, mobject, signal, _reactive.NativeBoolSignal, "bind_presence", "bindPresence"
        )
    _unsupported_native_source("bind_presence")


def _canonical_bind_appearance_dispatch(
    self: _base.Scene, mobject: object, tracker: object
) -> _base.Scene:
    _unsupported_native_source("bind_appearance")


def _canonical_bind_reveal_dispatch(
    self: _base.Scene, mobject: object, tracker: object
) -> _base.Scene:
    _unsupported_native_source("bind_reveal")


def _canonical_bind_morph_dispatch(
    self: _base.Scene, mobject: object, tracker: object
) -> _base.Scene:
    _unsupported_native_source("bind_morph")


def _canonical_bind_position(
    self: _base.Scene,
    mobject: object,
    tracker: object,
    direction: object = None,
    offset: object = None,
) -> _base.Scene:
    if isinstance(tracker, _reactive.NativeVectorSignal):
        if tracker._canonical_context_handle() is not None:
            if direction is not None or offset is not None:
                raise ValueError("direction/offset are not valid for a native vector signal")
            return _canonical_bind_signal(
                self,
                mobject,
                tracker,
                _reactive.NativeVectorSignal,
                "bind_position",
                "bindNativeTranslation",
            )
        _unsupported_native_source("bind_position")
    if not isinstance(tracker, _reactive.ValueTracker):
        _unsupported_native_source("bind_position")
    if not isinstance(mobject, _base.Mobject) or mobject._scene is not self:
        raise ValueError("bind_position target must belong to this Scene")
    handle = getattr(mobject, "_semantic_handle", None)
    if handle is None:
        raise ValueError("canonical ValueTracker binding requires a typed semantic Mobject")
    direction_ir = _reactive._vec2_ir(_base.RIGHT if direction is None else direction)
    offset_ir = _reactive._vec2_ir(_base.ORIGIN if offset is None else offset)
    _associate_tracker(self, tracker)
    canonical = tracker._canonical_context_handle()
    if canonical is None:
        _unsupported_native_source("bind_position")
    context, tracker_handle = canonical
    if context is not _context(self):
        raise ValueError("ValueTracker belongs to another canonical Scene context")
    position = engine_call(context.trackerPosition,
        tracker_handle,
        float(direction_ir["x"]),
        float(direction_ir["y"]),
        float(offset_ir["x"]),
        float(offset_ir["y"]),
    )
    engine_call(context.bindTrackerPosition, handle, position, operation="Scene.bind_position")
    return self


def _canonical_bind_sampled(self, mobject, tracker, channel, samples, linear):
    from array import array
    from _noon_host import array_value

    if not isinstance(tracker, _reactive.ValueTracker):
        raise TypeError("bind_sampled requires a ValueTracker")
    context = _context(self)
    handle = _scene_object_handle(self, mobject, allow_detached=False)
    _associate_tracker(self, tracker)
    tracker_context, tracker_handle = tracker._canonical_context_handle()
    if tracker_context is not context:
        raise ValueError("ValueTracker belongs to another Scene")
    width = 3 if channel in ("position", "scale") else 2
    packed = array("f")
    for sample in samples:
        row = tuple(sample)
        if len(row) != width:
            raise ValueError(f"{channel} samples require {width} components")
        if channel == "stroke_width":
            row = (row[0], _compat._manim_stroke_width(row[1]))
        packed.extend(row)
    engine_call(context.bindSampled, handle, tracker_handle, channel, bool(linear),
                array_value(memoryview(packed)), operation="Scene.bind_sampled")
    return self


def _rig_2d_batch(context, joints, tracks, operation):
    from array import array
    from _noon_host import array_value

    batch = engine_call(context.beginRig2d, operation=operation)
    for name, parent, (x, y), rest_angle in joints:
        engine_call(batch.joint, name, float(x), float(y), float(rest_angle), parent,
                    operation=operation)
    for name, keys in tracks.items():
        packed = array("f")
        for phase, angle in keys:
            packed.extend((phase, angle))
        engine_call(batch.track, name, array_value(memoryview(packed)), operation=operation)
    return batch


class _RetargetedRig2d:
    def __init__(self, handle, scene):
        self._handle = handle
        self._scene = scene

    def pose(self, phase):
        """Sample a pose at a clip phase. Values outside each track clamp."""
        handle = engine_call(self._handle.pose, float(phase), operation="RetargetedRig2d.pose")
        return _RigPose2d(handle, self._scene)

    def tracks_for_pointing(self, wrist, targets, *, fingertip=0.0, bend_left=True):
        """Prepare rotation tracks from (phase, (x, y)) cues for a two-segment arm.

        The wrist's local +X axis points along the forearm. Set fingertip to the
        distance from the wrist to the tip of the pointing hand. With bend_left,
        the elbow is left of the shoulder-to-target ray. Between cues, the
        angles interpolate and both arm lengths stay fixed.
        """
        from _noon_host import array_value

        cues = [(float(phase), float(x), float(y)) for phase, (x, y) in targets]
        rows = engine_call(self._handle.tracksForPointing, wrist, array_value(cues),
                           float(fingertip), bool(bend_left), operation="RetargetedRig2d.tracks_for_pointing")
        return {name: [tuple(key) for key in keys] for name, keys in rows}

    def look_and_point(self, wrist, gaze, targets, *, look, rest, fingertip=0.0, bend_left=True):
        """Prepare gaze and arm tracks for an ordinary bind_rig_2d call.

        look gives (start, arm starts reaching). Each target row is
        (phase, (x, y)), from first contact through release. Repeat a point
        to hold it. Both branches reach their rest poses at rest. The gaze
        joint is separate from the arm, with local +X pointing at the target.
        """
        return self.look_and_point_sequence(gaze, {
            "wrist": wrist, "targets": targets, "look": look, "rest": rest, "bend_left": bend_left,
        }, fingertip=fingertip)

    def look_and_point_sequence(self, gaze, *cues, fingertip=0.0):
        """Prepare ordered gestures with one gaze joint and any number of wrists.

        Each cue is a dict with wrist, targets, look and rest. A cue may also
        set bend_left and override fingertip. One gesture reaches rest before
        the next begins. The returned dictionary can be bound as one rig.
        """
        from _noon_host import array_value

        def cue_row(wrist, targets, *, look, rest, fingertip=fingertip, bend_left=True):
            start, ready = look
            points = [(float(phase), float(x), float(y)) for phase, (x, y) in targets]
            return wrist, points, (float(start), float(ready), float(rest)), float(fingertip), bool(bend_left)

        rows = engine_call(self._handle.lookAndPointSequence, gaze, array_value([cue_row(**cue) for cue in cues]),
                           operation="RetargetedRig2d.look_and_point_sequence")
        return {name: [tuple(key) for key in keys] for name, keys in rows}

    def artwork_track(self, joint, *, poses, cues):
        """Prepare named joint-local drawings with corresponding contours.

        VMobject and VGroup drawings use the first pose's styles and member order.
        The result's target_at(phase) gives a detached Transform target.
        Point-array drawings can be sampled with points_at(phase).
        Cues are (phase, pose name) in increasing order, in the rig's phase units.
        """
        from _noon_host import array_value

        keys = [(float(phase), name) for phase, name in cues]
        vector_poses = [isinstance(value, _compat.VMobject) for value in poses.values()]
        if any(vector_poses):
            if not all(vector_poses):
                raise TypeError("2D artwork poses must all be vector drawings or all be point arrays")
            names = list(poses)
            drawings = tuple(poses.values())
            context = _context(self._scene)
            batch = _semantic_handles._family_membership_batch(context, "add", drawings)
            track = engine_call(self._handle.artworkObjectTrack, joint, array_value(names), batch,
                                array_value(keys), operation="RetargetedRig2d.artwork_track")
            return _RigArtworkTarget2d(track, context, drawings[0])

        draws = [(name, [tuple(map(float, xy)) for xy in points]) for name, points in poses.items()]
        handle = engine_call(self._handle.artworkTrack, joint, array_value(draws), array_value(keys),
                             operation="RetargetedRig2d.artwork_track")
        return _RigArtwork2d(handle)


class _RigArtwork2d:
    def __init__(self, handle):
        self._handle = handle

    def points_at(self, phase):
        """Sample the drawing in scene coordinates at an arbitrary clip phase."""
        points = iter(engine_call(self._handle.pointsAt, float(phase), operation="RigArtwork2d.points_at"))
        return list(zip(points, points))


class _RigArtworkTarget2d:
    def __init__(self, handle, context, source):
        self._handle = handle
        self._context = context
        self._source = source

    def target_at(self, phase):
        """Sample a styled, detached Transform target in scene coordinates."""
        operation = "RigArtworkTarget2d.target_at"
        source = self._source
        context = self._context

        def sample(controller, references):
            return engine_call(controller.rigArtworkTarget, self._handle, float(phase),
                               references, operation=operation)

        if (_semantic_handles._is_shared_family(source)
                or getattr(source, "_semantic_member_wrappers", None)):
            return _semantic_handles._group_copy_operation(
                source, cyclic_replace=False, context_override=context,
                prepare_copy=lambda controller, _, references: sample(controller, references),
            )

        def prepare_copy(controller, handle):
            references = _semantic_handles._family_membership_batch(controller, "add", ())
            return engine_call(sample(controller, references).mobjectFor, handle, operation=operation)

        return _semantic_handles._clone_mobject(
            source, context_override=context, prepare_copy=prepare_copy,
        )


class _RigPose2d:
    def __init__(self, handle, scene):
        self._handle = handle
        self._scene = scene

    def target_for(self, mobject, *, chain=None):
        """Return a detached Transform target from resting vector artwork.

        A vector object or VGroup can share one chain. The copy preserves
        contours, styles, and ordered membership. Landmarks are in scene space.
        An unbranched rig uses its full chain by default. For a branched rig,
        pass a parent-to-child sequence of joint names.
        """
        from _noon_host import array_value

        context = _context(self._scene)
        names = None if chain is None else array_value(list(chain))
        operation = "RigPose2d.target_for"
        if _semantic_handles._is_shared_family(mobject):
            def prepare_family(controller, source, references):
                return engine_call(controller.rigPoseFamilyTarget, self._handle,
                                   source._semantic_family_handle, references, names,
                                   operation=operation)

            return _semantic_handles._group_copy_operation(
                mobject, cyclic_replace=False, context_override=context, prepare_copy=prepare_family,
            )

        _scene_object_handle(self._scene, mobject)

        def prepare_copy(controller, source):
            return engine_call(controller.rigPoseTarget, self._handle, source, names,
                               operation=operation)

        return _semantic_handles._clone_mobject(
            mobject, context_override=context, prepare_copy=prepare_copy,
        )

    def joint(self, name):
        """Return the joint's scene-space (x, y, heading in radians)."""
        return tuple(engine_call(self._handle.joint, name, operation="RigPose2d.joint"))

    def deform_points(self, chain, points):
        """Warp (x, y) Bézier points along a parent-to-child chain, in scene space."""
        from array import array
        from _noon_host import array_value

        packed = array("d")
        for x, y in points:
            packed.extend((x, y))
        result = engine_call(self._handle.deformPoints, array_value(list(chain)),
                             array_value(memoryview(packed)), operation="RigPose2d.deform_points")
        result = iter(result)
        return list(zip(result, result))


def _canonical_retarget_rig_2d(scene, joints, tracks, mapping):
    operation = "Scene.retarget_rig_2d"
    batch = _rig_2d_batch(_context(scene), joints, tracks, operation)
    for source, destination in (mapping or {}).items():
        target, gain = (destination, 1.0) if isinstance(destination, str) else destination
        engine_call(batch.mapTrack, source, target, float(gain), operation=operation)
    return _RetargetedRig2d(engine_call(batch.prepare, operation=operation), scene)


def _canonical_bind_rig_2d(self, tracker, joints, tracks, attachments):
    if not isinstance(tracker, _reactive.ValueTracker):
        raise TypeError("bind_rig_2d requires a ValueTracker")
    context = _context(self)
    operation = "Scene.bind_rig_2d"
    batch = _rig_2d_batch(context, joints, tracks, operation)
    for name, target, (x, y) in attachments:
        handle = _scene_object_handle(self, target, allow_detached=False)
        engine_call(batch.attach, name, handle, float(x), float(y), operation=operation)
    _associate_tracker(self, tracker)
    tracker_context, tracker_handle = tracker._canonical_context_handle()
    if tracker_context is not context:
        raise ValueError("ValueTracker belongs to another Scene")
    engine_call(context.bindRig2d, tracker_handle, batch, operation=operation)
    return self


def execution_context(scene):
    """Prepare callbacks on this Scene's one shared Rust execution context."""
    context = _context(scene)
    # Python keeps callable identity only. This bootstrap writes the authored
    # occurrence intervals into the one shared Rust semantic store before the
    # execution session is lowered; it does not construct slots or a scheduler.
    import _manim_updaters

    _manim_updaters.prepare_canonical_callbacks(scene, context)
    return context


def _scene_object_handle(scene, mobject, *, allow_detached=True):
    if not isinstance(mobject, _base.Mobject):
        raise ValueError("expected a typed Scene Mobject")
    if mobject._scene is not scene and not (allow_detached and mobject._scene is None):
        raise ValueError("Mobject must belong to this Scene")
    handle = getattr(mobject, "_semantic_handle", None)
    if handle is None:
        raise ValueError("Scene operation requires a typed semantic Mobject handle")
    return handle


def _edit_scene_transform(scene, mobject, method, operation, *values):
    context = _context(scene)
    handle = _scene_object_handle(scene, mobject)
    engine_call(getattr(context, method), handle, *map(float, values), operation=operation)
    return scene


def _replace_scene_content(scene, target, source):
    engine_call(
        _context(scene).replaceContent,
        _scene_object_handle(scene, target),
        _scene_object_handle(scene, source),
        operation="Scene.replace_content",
    )
    return scene


def _effective_scene_translation(scene, mobject):
    context = _context(scene)
    owned = getattr(mobject, "_canonical_live_target_context", None) is context
    translation = engine_call(
        context.queryEffectiveTranslation,
        _scene_object_handle(scene, mobject, allow_detached=owned),
        operation="Scene.effective_translation",
    )
    return _base.Vec2(float(translation[0]), float(translation[1]))


class LiveExecution:
    """Drive explicit animation segments on the owning Scene."""

    def __init__(self, scene: _base.Scene, duration: float | None = None) -> None:
        context = execution_context(scene)
        self._scene = scene
        if duration is None:
            handoff = context.liveHandoffDuration()
            duration = (
                1.0 if handoff is None or float(handoff) <= 0.0 else float(handoff)
            )
        context.beginLiveExecution(float(duration))
        self._context = context

    def play(self, animation: "LiveAnimation") -> float:
        """Activate an animation declaration on this Scene."""
        if not isinstance(animation, LiveAnimation) or animation._scene is not self._scene:
            raise ValueError("live animation must belong to this Scene")
        return float(self._context.livePlayAnimation(animation._handle))

    def wait(self, duration: float) -> float:
        """Start a session-owned continuation wait after the active segment completes."""
        return float(engine_call(self._context.liveWait, float(duration), operation="LiveExecution.wait"))

    def advance_to(self, time: float) -> bool:
        """Drive the current segment; affine endpoints require ``complete()``."""
        return bool(engine_call(self._context.liveAdvanceSegmentTo, float(time), operation="LiveExecution.advance_to"))

    def evaluate(self, time: float) -> None:
        """Evaluate canonical deterministic tracks at one session-owned time."""
        engine_call(self._context.liveEvaluate, float(time), operation="LiveExecution.evaluate")

    def prepare(self) -> float:
        """Complete the pending admitted segment headlessly (opt-in build).

        Rust chooses its actual boundary and reconciles completion. This does
        not run another source statement, select a displayed frame, or enable
        prepared playback in the normal playground. A host must retain/deliver
        history separately and stop source execution on failure.
        """
        prepare = getattr(self._context, "livePrepareSegment", None)
        if not callable(prepare):
            raise NotImplementedError("headless preparation requires the prepared-prefix engine feature")
        return float(engine_call(prepare, operation="LiveExecution.prepare"))

    def complete(self) -> None:
        """Publish the active endpoint before sequential authoring continues."""
        engine_call(self._context.liveCompleteSegment, operation="LiveExecution.complete")


class LiveAnimation:
    """Opaque Python identity for a predeclared shared semantic animation."""

    def __init__(self, scene: _base.Scene, handle: object) -> None:
        self._scene = scene
        self._handle = handle


def _live_rate_function_id(rate_func: object) -> str:
    """Resolve only the established deterministic Python rate-function vocabulary."""
    if isinstance(rate_func, str):
        return rate_func
    import _manim_rate_functions as _rate_functions

    return _rate_functions.easing_from_rate_func(rate_func)


def _declare_live_transform_to(
    self: _base.Scene,
    source: _base.Mobject,
    target: _base.Mobject,
    *,
    run_time: float = 1.0,
    rate_func: object = "smooth",
) -> LiveAnimation:
    """Publish a replayable affine TransformTo on this Scene.

    ``target`` is an ordinary detached Mobject handle in the same Rust store,
    usually built with ``source.copy()`` and transformed before this call. This
    wrapper declares no scheduler and does not create animation meaning during
    ``LiveExecution.play``.
    """
    context = _context(self)
    if not isinstance(source, _base.Mobject) or source._scene is not self:
        raise ValueError("live animation source must belong to this Scene")
    if not isinstance(target, _base.Mobject) or target._scene is not None:
        raise ValueError("live animation target must be a detached Mobject")
    source_handle = getattr(source, "_semantic_handle", None)
    target_handle = getattr(target, "_semantic_handle", None)
    if source_handle is None or target_handle is None:
        raise ValueError("live animation requires typed semantic Mobject handles")
    return LiveAnimation(
        self,
        engine_call(
            context.declareLiveTransformTo,
            source_handle,
            target_handle,
            float(run_time),
            _live_rate_function_id(rate_func),
            operation="Scene.declare_live_transform_to",
        ),
    )


def _live_execution(
    self: _base.Scene, duration: float | None = None
) -> LiveExecution:
    """Create an explicit typed live session for the currently supported subset."""
    return LiveExecution(self, duration)
