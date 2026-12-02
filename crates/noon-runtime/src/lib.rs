//! Deterministic renderer-free evaluation of compiled Noon scenes.

#![forbid(unsafe_code)]

mod audio;
pub use audio::{
    AudioGainEnvelope, AudioGainPoint, AudioLoopRegion, AudioMixError, AudioMixFormat,
    AudioPlaybackClip, AudioPlaybackError, PreparedAudioMix, MAX_AUDIO_MIX_BLOCK_FRAMES,
};
mod compaction;
mod derived_display_evaluation;
pub use compaction::{RuntimeCompactionError, RuntimeCompactionStats};
mod effect_attachment;
mod effective_content;
mod effective_write;
mod execution_slots;
mod frame;
mod graph_endpoints;
mod numeric_text;
#[cfg(test)]
mod seek_storage_tests;
pub use numeric_text::{NumericTextDriverRevisionEntry, PreparedNumericTextDriverRevision};
mod prepared_frame;
mod spatial_composition;

mod transient_animation;
pub use transient_animation::{
    PreparedInteractionAdvance, PreparedInteractionAdvanceMetadata, PreparedTransientAnimation,
    TransientGlowRetirement,
};
mod reactive;
mod renderer_publication;
mod replay;
mod signal_timeline;
mod spatial_index;
mod translation_drag;
#[cfg(feature = "prepared-prefix")]
pub use replay::{PrefixBatch, PrefixBatchStats, PrefixError, PrefixPublisher, PrefixReceiver};
pub use replay::{ReplayError, ReplayLimits, ReplayStats};
pub use signal_timeline::{
    PreparedSignalTimelineAppend, SignalTimelineAppendError, SignalTimelinePreview,
    SignalTimelineSchedule,
};

pub use derived_display_evaluation::*;
pub use effective_content::{
    EffectiveContentError, EffectiveContentLease, PreparedEffectiveContentReplacement,
    PreparedFrameContentCommitError,
};
use effective_write::apply_effective_property_to_row;
pub use effective_write::EffectivePropertyWrite;
pub use execution_slots::*;
use frame::{frame_row_mut, EffectiveBoundsBasis, FrameRowMut, FrameRowState};

#[cfg(test)]
mod linear_gradient_tests;
pub use frame::{EffectiveObjectProperties, FrameChanges, FrameObjectState, FrameState};
pub use prepared_frame::*;
pub use reactive::*;
pub use renderer_publication::*;
pub use spatial_index::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use noon_compile::{
    CompilePatchError, CompiledChannelKey, CompiledFamilyAnimationChannel, CompiledScene,
    CompiledSpatialState, CompiledTrack, ExecutionPatch, TransformGeometryPlan,
};
use noon_core::{
    continuous_time_map_interval, mapped_continuous_progress, mapped_continuous_progress_f64,
    mapped_continuous_raw_progress_f64, FamilyAnimationState, PublicationContext,
    RetainedFamilyAnimationPlan, TrackTiming,
};
use noon_core::{
    Color, GeometryRef, ObjectId, PathCommand, Property, StrokeWidthMode, Style, TrackDefinition,
    TrackValues, Transform2D, TransformTrackEndpoint, Vec2, VectorPath,
    MANIM_STRAIGHT_PATH_ARC_THRESHOLD,
};
use numeric_text::NumericTextRuntime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvaluationStats {
    pub groups_evaluated: usize,
    pub tracks_advanced: usize,
    pub binary_search_steps: usize,
    /// Active declared time-effect rows invalidated by a changed authored time.
    pub time_effect_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EvaluationError {
    InteractionRetirementRequired,
    InteractionRevisionExhausted,
    ReplaySealed,
    ForeignScalarTimeline {
        expected: RuntimeIdentity,
        actual: RuntimeIdentity,
    },
    ReplayTimeOutsideRange {
        time: f64,
        start: f64,
        end: f64,
    },
    InvalidTime(f64),
    NonMonotonicPreparedAdvance {
        current: f64,
        requested: f64,
    },
    FrameEpochExhausted(noon_core::FrameEpoch),
    RequiredCallbackPending,
    RequiredCallbackBarrier,
    Reactive(noon_core::ReactiveError),
    NumericText(noon_core::NumericTextResourceError),
}

impl std::fmt::Display for EvaluationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InteractionRetirementRequired => formatter
                .write_str("temporary input glow requires a seek through its semantic scene owner"),
            Self::InteractionRevisionExhausted => {
                formatter.write_str("transient preparation revision is exhausted")
            }
            Self::ReplaySealed => {
                formatter.write_str("sealed replay cannot stage live effective mutations")
            }
            Self::ForeignScalarTimeline { expected, actual } => {
                write!(
                    formatter,
                    "scalar timeline belongs to runtime {actual:?}, not {expected:?}"
                )
            }
            Self::ReplayTimeOutsideRange { time, start, end } => {
                write!(formatter, "replay time {time} is outside {start}..={end}")
            }
            Self::InvalidTime(time) => write!(formatter, "invalid scene time {time}"),
            Self::NonMonotonicPreparedAdvance { current, requested } => write!(
                formatter,
                "required callback preparation cannot move backward from {current} to {requested}"
            ),
            Self::FrameEpochExhausted(epoch) => {
                write!(formatter, "frame epoch exhausted after {epoch:?}")
            }
            Self::RequiredCallbackPending => {
                formatter.write_str("a required callback publication is pending")
            }
            Self::RequiredCallbackBarrier => formatter
                .write_str("semantic host callbacks require callback-aware session advancement"),
            Self::Reactive(error) => error.fmt(formatter),
            Self::NumericText(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for EvaluationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Reactive(error) => Some(error),
            Self::NumericText(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct TrackGroup {
    channel: CompiledChannelKey,
    cursor: usize,
    mapped: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimePatchStats {
    pub channels_relowered: usize,
    pub scheduler_events_removed: usize,
    pub scheduler_events_inserted: usize,
    pub objects_recomputed: usize,
    pub groups_evaluated: usize,
    pub object_slots_appended: usize,
    pub object_slots_reactivated: usize,
    pub object_slots_retired: usize,
    pub track_locators_removed: usize,
    pub full_group_rebuilds: usize,
    pub full_seeks: usize,
}

static NEXT_RUNTIME_IDENTITY: AtomicU64 = AtomicU64::new(1);

/// Process-local identity of one mutable runtime incarnation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuntimeIdentity(u64);

impl RuntimeIdentity {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    fn fresh() -> Self {
        let raw = NEXT_RUNTIME_IDENTITY
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .expect("runtime identity space exhausted");
        Self(raw)
    }
}

#[derive(Debug)]
pub struct SceneInstance {
    identity: RuntimeIdentity,
    compiled: CompiledScene,
    path_motion_plans: BTreeMap<noon_core::TrackId, Arc<noon_geometry::PathProportionPlan>>,
    replay_history: Option<replay::ReplayHistory>,
    frame: FrameState,
    painter_order: Vec<u32>,
    painter_ranks: Vec<Option<u32>>,
    groups: BTreeMap<CompiledChannelKey, TrackGroup>,
    timeline_scheduler: TimelineEventScheduler,
    last_stats: EvaluationStats,
    last_patch_stats: RuntimePatchStats,
    changes: FrameChanges,
    spatial_changes: FrameChanges,
    pending_spatial_anchor_groups: BTreeSet<u32>,
    pending_spatial_anchor_rows: BTreeSet<usize>,
    reactive: Option<ReactiveRuntime>,
    last_reactive_stats: ReactiveRuntimeStats,
    publication: PublicationContext,
    /// Validated neutral attachment lifetimes may advance this initial-projection
    /// watermark. Once an ordinary execution edit breaks equality, a later
    /// transient lifetime cannot restore immutable playback admission.
    immutable_playback_revision: noon_core::ExecutionRevision,
    effective_driver_rows: BTreeSet<usize>,
    time_effect_rows: BTreeSet<usize>,
    active_time_effect_rows: BTreeSet<usize>,
    effective_content_drivers: BTreeMap<usize, effective_content::EffectiveContentDriver>,
    effective_images: BTreeMap<
        noon_core::RasterImageResourceHandle,
        (std::sync::Arc<noon_core::RasterImageResource>, usize),
    >,
    effective_geometries: BTreeMap<
        noon_core::GeometryId,
        (
            noon_core::GeometryResourceHandle,
            noon_core::GeometryResource,
            usize,
        ),
    >,
    next_effective_content_sequence: u64,
    /// Session-owned pointer translation leases. Unlike ordinary whole-row
    /// effective writes these own only Position, so unrelated channels continue
    /// through the normal scheduler while a pointer is held.
    translation_drag_rows: BTreeMap<usize, Vec2>,
    transient_animations: transient_animation::TransientAnimations,
    active_family_animation_indices: BTreeSet<usize>,
    pending_family_endpoint_expirations: BTreeMap<usize, usize>,
    /// Monotonic diagnostic count of sparse graph dependency visits.
    graph_dependency_visits: u64,
    numeric_text: NumericTextRuntime,
}

impl Clone for SceneInstance {
    fn clone(&self) -> Self {
        let identity = RuntimeIdentity::fresh();
        let mut effective_content_drivers = self.effective_content_drivers.clone();
        for driver in effective_content_drivers.values_mut() {
            driver.lease.runtime = identity;
        }
        Self {
            identity,
            compiled: self.compiled.clone(),
            path_motion_plans: self.path_motion_plans.clone(),
            replay_history: self.replay_history.clone(),
            frame: self.frame.clone(),
            painter_order: self.painter_order.clone(),
            painter_ranks: self.painter_ranks.clone(),
            groups: self.groups.clone(),
            timeline_scheduler: self.timeline_scheduler.clone(),
            last_stats: self.last_stats,
            last_patch_stats: self.last_patch_stats,
            changes: self.changes.clone(),
            spatial_changes: self.spatial_changes.clone(),
            pending_spatial_anchor_groups: self.pending_spatial_anchor_groups.clone(),
            pending_spatial_anchor_rows: self.pending_spatial_anchor_rows.clone(),
            reactive: self.reactive.clone(),
            last_reactive_stats: self.last_reactive_stats,
            publication: self.publication,
            immutable_playback_revision: self.immutable_playback_revision,
            effective_driver_rows: self.effective_driver_rows.clone(),
            time_effect_rows: self.time_effect_rows.clone(),
            active_time_effect_rows: self.active_time_effect_rows.clone(),
            effective_content_drivers,
            effective_images: self.effective_images.clone(),
            effective_geometries: self.effective_geometries.clone(),
            next_effective_content_sequence: self.next_effective_content_sequence,
            translation_drag_rows: self.translation_drag_rows.clone(),
            transient_animations: self.transient_animations.clone(),
            active_family_animation_indices: self.active_family_animation_indices.clone(),
            pending_family_endpoint_expirations: self.pending_family_endpoint_expirations.clone(),
            graph_dependency_visits: self.graph_dependency_visits,
            numeric_text: self.numeric_text.clone(),
        }
    }
}

impl noon_core::TextResourceLookup for SceneInstance {
    fn get(&self, handle: noon_core::TextResourceHandle) -> Option<&noon_core::TextResource> {
        self.numeric_text
            .resources()
            .get(handle)
            .or_else(|| self.compiled.text_resources().get(handle))
    }
}

impl noon_core::RasterImageResourceLookup for SceneInstance {
    fn get(
        &self,
        handle: noon_core::RasterImageResourceHandle,
    ) -> Option<&noon_core::RasterImageResource> {
        self.effective_images
            .get(&handle)
            .map(|(resource, _)| resource.as_ref())
            .or_else(|| self.compiled.raster_image_resources().get(handle))
    }
}

impl noon_core::GeometryResourceLookup for SceneInstance {
    fn current_handle(
        &self,
        id: noon_core::GeometryId,
    ) -> Option<noon_core::GeometryResourceHandle> {
        self.effective_geometries
            .get(&id)
            .map(|(handle, _, _)| *handle)
            .or_else(|| self.compiled.geometry_resources().current_handle(id))
    }

    fn get(
        &self,
        handle: noon_core::GeometryResourceHandle,
    ) -> Option<&noon_core::GeometryResource> {
        self.effective_geometries
            .get(&handle.id)
            .filter(|(effective, _, _)| *effective == handle)
            .map(|(_, resource, _)| resource)
            .or_else(|| self.compiled.geometry_resources().get(handle))
    }
}

impl SceneInstance {
    pub fn preflight_reconcilable_track_additions(
        &self,
        tracks: &[TrackDefinition],
    ) -> Result<(), CompilePatchError> {
        self.compiled.preflight_reconcilable_track_additions(tracks)
    }

    /// A staged, allocator-owned new attachment may be the source of a track
    /// in this one atomic semantic/runtime commit. The final transaction still
    /// proves that the attachment precedes the track before publication.
    pub fn preflight_reconcilable_track_additions_with_staged_effects(
        &self,
        tracks: &[TrackDefinition],
        staged_effects: &std::collections::BTreeMap<
            noon_core::ObjectId,
            noon_compile::CompiledEffectStack,
        >,
    ) -> Result<(), CompilePatchError> {
        self.compiled
            .preflight_reconcilable_track_additions_with_staged_effects(tracks, staged_effects)
    }

    pub fn new(compiled: CompiledScene) -> Self {
        let frame = base_frame(&compiled, 0.0);
        let path_motion_plans = prepare_path_motion_plans(&compiled);
        let numeric_text = NumericTextRuntime::new(&compiled);
        let groups = build_groups(&compiled);
        let timeline_scheduler = TimelineEventScheduler::from_compiled(&compiled);
        let mut instance = Self {
            identity: RuntimeIdentity::fresh(),
            painter_order: compiled.painter_order().to_vec(),
            painter_ranks: (0..compiled.objects().len())
                .map(|index| compiled.painter_rank(index as u32))
                .collect(),
            compiled,
            path_motion_plans,
            replay_history: None,
            frame,
            groups,
            timeline_scheduler,
            last_stats: EvaluationStats::default(),
            last_patch_stats: RuntimePatchStats::default(),
            changes: FrameChanges::all(),
            spatial_changes: FrameChanges::all(),
            pending_spatial_anchor_groups: BTreeSet::new(),
            pending_spatial_anchor_rows: BTreeSet::new(),
            reactive: None,
            last_reactive_stats: ReactiveRuntimeStats::default(),
            publication: PublicationContext::default(),
            immutable_playback_revision: noon_core::ExecutionRevision::default(),
            effective_driver_rows: BTreeSet::new(),
            time_effect_rows: BTreeSet::new(),
            active_time_effect_rows: BTreeSet::new(),
            effective_content_drivers: BTreeMap::new(),
            effective_images: BTreeMap::new(),
            effective_geometries: BTreeMap::new(),
            next_effective_content_sequence: 1,
            translation_drag_rows: BTreeMap::new(),
            transient_animations: Default::default(),
            active_family_animation_indices: BTreeSet::new(),
            pending_family_endpoint_expirations: BTreeMap::new(),
            graph_dependency_visits: 0,
            numeric_text,
        };
        instance.seek_unchecked(0.0);
        instance
    }

    pub const fn runtime_identity(&self) -> RuntimeIdentity {
        self.identity
    }

    pub fn frame(&self) -> &FrameState {
        &self.frame
    }

    pub fn viewer_group(&self, object: ObjectId) -> Option<noon_core::SemanticNodeId> {
        self.compiled.viewer_group(object)
    }

    pub fn viewer_group_members(
        &self,
        group: noon_core::SemanticNodeId,
    ) -> Option<&std::collections::BTreeSet<ObjectId>> {
        self.compiled.viewer_group_members(group)
    }

    /// Current effective visual bounds for one live retained object.
    pub fn effective_object_bounds(&self, id: ObjectId) -> Option<noon_core::Rect> {
        let index = self.frame_index_for_object(id)?;
        self.retained_object_bounds_at_index(index, self.frame.render_transform(index), true)
    }

    /// Project the current retained content at a candidate affine transform.
    /// This is a read-only bounds query, not time evaluation or a state edit.
    pub fn retained_object_layout_bounds_at(
        &self,
        id: ObjectId,
        transform: noon_core::Transform2D,
    ) -> Option<noon_core::Rect> {
        let index = self.frame_index_for_object(id)?;
        self.retained_object_bounds_at_index(index, transform, false)
    }

    fn retained_object_bounds_at_index(
        &self,
        index: usize,
        transform: noon_core::Transform2D,
        conservative: bool,
    ) -> Option<noon_core::Rect> {
        let object = self.frame.objects.get(index)?;
        crate::spatial_index::effective_object_conservative_bounds_with_resources(
            self.frame.render_geometry(index),
            object
                .text_bounds
                .or_else(|| object.content.image().map(|image| image.local_bounds())),
            transform,
            if conservative {
                object.style
            } else {
                Style {
                    stroke: None,
                    ..object.style
                }
            },
            self,
        )
    }

    fn refresh_path_motion_plan(&mut self, track_id: noon_core::TrackId) {
        if let Some(plan) = self
            .compiled
            .track(track_id)
            .and_then(prepare_path_motion_plan)
        {
            self.path_motion_plans.insert(track_id, plan);
        } else {
            self.path_motion_plans.remove(&track_id);
        }
    }

    /// Logical heap held by the prepared path-motion cache. Plans shared by
    /// tracks with the same activation snapshot are counted once.
    pub fn path_motion_plan_retained_bytes(&self) -> usize {
        let mut seen = BTreeSet::new();
        self.path_motion_plans
            .values()
            .filter(|plan| seen.insert(Arc::as_ptr(plan) as usize))
            .map(|plan| plan.retained_bytes())
            .sum()
    }

    pub fn planned_family_frame(&self) -> RetainedPlannedFamilyFrame<'_> {
        RetainedPlannedFamilyFrame {
            retained: &self.frame,
            family_animations: &self.frame.family_animations,
            family_plan_indices: &self.frame.family_animation_plan_indices,
        }
    }

    pub fn family_animation_plans(&self) -> &[RetainedFamilyAnimationPlan] {
        self.compiled.family_animation_plans()
    }

    pub fn active_family_animation_indices(&self) -> &BTreeSet<usize> {
        &self.active_family_animation_indices
    }

    pub fn effective_properties_at(
        &self,
        object_index: usize,
        cached_bounds: Option<noon_core::Rect>,
    ) -> Option<EffectiveObjectProperties> {
        self.object_slot_is_live(object_index).then(|| {
            let object = &self.frame.objects[object_index];
            // Index bounds include stroke expansion; callback getters need
            // geometry layout. Reuse the cache only when those bounds coincide.
            let cached_bounds = if object.style.stroke.is_none() || object.style.stroke_width == 0.0
            {
                cached_bounds.or_else(|| self.effective_object_bounds(object.id))
            } else {
                self.retained_object_layout_bounds_at(
                    object.id,
                    self.frame.render_transform(object_index),
                )
            };
            EffectiveObjectProperties::from_frame(&self.frame, object_index, cached_bounds)
        })
    }

    pub const fn last_stats(&self) -> EvaluationStats {
        self.last_stats
    }

    pub const fn last_patch_stats(&self) -> RuntimePatchStats {
        self.last_patch_stats
    }

    pub fn take_frame_changes(&mut self) -> FrameChanges {
        std::mem::take(&mut self.changes)
    }

    /// Borrow accumulated renderer invalidation without consuming it.
    ///
    /// This is intended for bounded publication diagnostics. Normal renderer
    /// preparation continues to consume changes through `take_renderer_publication`.
    pub const fn frame_changes(&self) -> &FrameChanges {
        &self.changes
    }

    /// Borrow a coherent publication for fallible resource preparation without
    /// consuming dirty changes or acknowledging any presentation/continuation.
    pub fn resource_publication(&self) -> RendererPublication<'_> {
        self.publication_with_changes(self.changes.clone())
    }

    fn publication_with_changes(&self, changes: FrameChanges) -> RendererPublication<'_> {
        self.publication_for_frame(&self.frame, changes)
    }

    fn publication_for_frame<'a>(
        &'a self,
        frame: &'a FrameState,
        changes: FrameChanges,
    ) -> RendererPublication<'a> {
        RendererPublication::new(
            self.publication,
            frame,
            changes,
            self,
            self.compiled.font_resources(),
            self,
            self,
            self.compiled.family_animation_plans(),
            &self.active_family_animation_indices,
            &self.painter_order,
            self,
        )
        .with_view_color_profiles(self)
    }

    /// Consume one renderer publication atomically with its accumulated changes.
    pub fn take_renderer_publication(&mut self) -> RendererPublication<'_> {
        let changes = self.take_frame_changes();
        self.publication_with_changes(changes)
    }

    /// Consume one renderer publication while queueing a presentation-only redraw
    /// for the immediately following publication.
    ///
    /// This supports identity-free transient occurrences whose exact endpoint must
    /// be presented once and then removed from the next presented surface. Stable
    /// frame rows, painter order, resources, and spatial state remain resident and
    /// are not marked dirty merely to erase the transient occurrence.
    pub fn take_renderer_publication_with_followup_presentation_redraw(
        &mut self,
    ) -> RendererPublication<'_> {
        let changes = self.take_frame_changes();
        self.changes = FrameChanges::presentation_redraw();
        self.publication_with_changes(changes)
    }

    /// Consume derived spatial invalidation for the execution-session index owner.
    pub fn take_spatial_changes(&mut self) -> FrameChanges {
        std::mem::take(&mut self.spatial_changes)
    }

    pub(crate) fn mark_changed(&mut self, object_index: usize) {
        self.refresh_time_effect_row(object_index);
        self.changes.insert(object_index);
        self.spatial_changes.insert(object_index);
        self.queue_spatial_anchor_changes(object_index);
        self.refresh_graph_dependencies_for_changed_row(object_index);
    }

    pub(crate) fn mark_added(&mut self, object_index: usize) {
        self.refresh_time_effect_row(object_index);
        self.changes.insert_added(object_index);
        self.spatial_changes.insert_added(object_index);
        self.refresh_graph_dependencies_for_changed_row(object_index);
    }

    pub(crate) fn mark_removed(&mut self, object_index: usize) {
        self.time_effect_rows.remove(&object_index);
        self.active_time_effect_rows.remove(&object_index);
        self.changes.insert_removed(object_index);
        self.spatial_changes.insert_removed(object_index);
    }

    pub(crate) fn mark_painter_order_changed(&mut self, range: std::ops::Range<usize>) {
        self.changes.insert_painter_order_range(range.clone());
        self.spatial_changes.insert_painter_order_range(range);
    }

    pub(crate) fn mark_all_changed(&mut self) {
        self.rebuild_time_effect_rows();
        self.changes.invalidate_all();
        self.spatial_changes.invalidate_all();
    }

    pub fn contains_object(&self, id: ObjectId) -> bool {
        self.compiled.object_index(id).is_some()
    }

    pub fn frame_index_for_object(&self, id: ObjectId) -> Option<usize> {
        self.compiled.object_index(id).map(|index| index as usize)
    }

    #[doc(hidden)]
    pub fn has_painter_prefix_sources(&self) -> bool {
        self.compiled.has_painter_prefix_sources()
    }

    pub fn painter_order(&self) -> &[u32] {
        &self.painter_order
    }

    pub fn painter_rank(&self, object_index: usize) -> Option<u32> {
        self.painter_ranks.get(object_index).copied().flatten()
    }

    /// Properties with authored timeline channels on this row in the selected execution revision.
    pub fn object_timeline_properties(&self, index: u32) -> impl Iterator<Item = Property> + '_ {
        self.compiled
            .channels_for_object_index(index)
            .map(|channel| channel.property)
    }

    pub fn object_has_effective_driver(&self, id: ObjectId) -> bool {
        self.frame_index_for_object(id).is_some_and(|index| {
            self.effective_driver_rows.contains(&index)
                || self.numeric_text.has_object_driver(index)
        })
    }

    #[doc(hidden)]
    pub fn has_numeric_text_drivers(&self) -> bool {
        !self.numeric_text.is_empty()
    }

    pub fn text_resources(&self) -> &impl noon_core::TextResourceLookup {
        self
    }

    /// Bounded effective numeric-resource diagnostics.
    pub fn effective_text_resource_stats(&self) -> noon_core::TextResourceStats {
        self.numeric_text.resources().stats()
    }

    pub fn effective_text_resource_slot_capacity(&self) -> usize {
        self.numeric_text.resources().slot_capacity()
    }

    pub fn raster_image_resources(&self) -> &impl noon_core::RasterImageResourceLookup {
        self
    }

    pub fn font_resources(&self) -> &impl noon_core::FontResourceLookup {
        self.compiled.font_resources()
    }

    pub fn geometry_resources(&self) -> &impl noon_core::GeometryResourceLookup {
        self
    }

    pub fn object_slot_is_live(&self, object_index: usize) -> bool {
        let Ok(object_index) = u32::try_from(object_index) else {
            return false;
        };
        self.compiled.object_slot_is_live(object_index)
    }

    pub fn evaluate(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if !time.is_finite() {
            return Err(EvaluationError::InvalidTime(time));
        }
        self.validate_replay_time(time)?;
        if time < self.frame.time {
            self.preflight_raw_interaction_seek(time)?;
        }
        self.select_replay_revision(time);
        if time >= self.frame.time {
            self.advance_unchecked(time);
        } else {
            self.seek_unchecked(time);
            self.publish_effective_change();
        }
        Ok(&self.frame)
    }

    pub fn seek(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if !time.is_finite() {
            return Err(EvaluationError::InvalidTime(time));
        }
        self.validate_replay_time(time)?;
        self.preflight_raw_interaction_seek(time)?;
        self.select_replay_revision(time);
        let previous_time = self.frame.time;
        let had_interaction = self.interactions_active() || !self.translation_drag_rows.is_empty();
        self.seek_unchecked(time);
        if self.frame.time != previous_time || had_interaction {
            self.publish_effective_change();
        }
        Ok(&self.frame)
    }

    pub fn advance_to(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if !time.is_finite() {
            return Err(EvaluationError::InvalidTime(time));
        }
        self.validate_replay_time(time)?;
        if time < self.frame.time {
            self.preflight_raw_interaction_seek(time)?;
        }
        self.select_replay_revision(time);
        let previous_time = self.frame.time;
        if time < previous_time {
            self.seek_unchecked(time);
            if self.frame.time != previous_time {
                self.publish_effective_change();
            }
        } else {
            self.advance_unchecked(time);
        }
        Ok(&self.frame)
    }

    /// Sparse view relations from the same selected plan revision as the frame.
    pub fn inset_2d_views(
        &self,
    ) -> impl Iterator<Item = (ObjectId, noon_compile::CompiledInset2DView)> + '_ {
        self.compiled.inset_2d_views()
    }

    pub fn apply_execution_patch(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<&FrameState, CompilePatchError> {
        if !self.compiled.patch_changes_execution(patch) {
            self.last_patch_stats = RuntimePatchStats::default();
            return Ok(&self.frame);
        }
        self.compiled
            .preflight_composed_mutations(std::slice::from_ref(patch))?;
        self.apply_patch_unpublished(patch)?;
        self.publish_execution_change();
        Ok(&self.frame)
    }

    fn apply_patch_unpublished(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<&FrameState, CompilePatchError> {
        self.require_replay_writable()?;
        let previous_anchor_groups = match patch {
            ExecutionPatch::SetContent { object, .. }
            | ExecutionPatch::SetTransform { object, .. }
            | ExecutionPatch::SetSemanticTransform { object, .. }
            | ExecutionPatch::SetSpatialState { object, .. }
            | ExecutionPatch::SetStyle { object, .. }
            | ExecutionPatch::RemoveObject(object) => self
                .compiled
                .object_index(*object)
                .filter(|index| {
                    self.frame
                        .objects
                        .get(*index as usize)
                        .and_then(|row| row.spatial.as_deref())
                        .is_none_or(|spatial| {
                            spatial.camera_projection.is_none() && !spatial.point_light
                        })
                })
                .map(|index| self.compiled.spatial_anchor_groups_for_row(index).to_vec()),
            ExecutionPatch::SetSpatialAnchorGroupBoundsMembers { anchor_family, .. } => self
                .compiled
                .spatial_anchor_group_for_anchor(*anchor_family)
                .map(|group| vec![group]),
            _ => None,
        };
        let affected_path_tracks = match patch {
            ExecutionPatch::AddTrack(track) | ExecutionPatch::ReplaceTrack(track) => {
                BTreeSet::from([track.id])
            }
            ExecutionPatch::RemoveTrack(track) | ExecutionPatch::ReconcileTrack { track, .. } => {
                BTreeSet::from([*track])
            }
            ExecutionPatch::RemoveObject(object) => self
                .compiled
                .object_channels(*object)
                .into_iter()
                .flat_map(|channel| self.compiled.channel_tracks(channel))
                .map(|track| track.id)
                .collect(),
            _ => BTreeSet::new(),
        };
        let inverse = self.prepare_replay_change(patch);
        self.apply_patch_without_history(patch)?;
        if matches!(patch, ExecutionPatch::RemoveObject(_)) {
            for track in affected_path_tracks {
                self.path_motion_plans.remove(&track);
            }
        }
        if let Some(groups) = previous_anchor_groups {
            self.pending_spatial_anchor_groups.extend(groups);
        }
        self.flush_spatial_anchor_changes();
        match patch {
            ExecutionPatch::AddTrack(track) | ExecutionPatch::ReplaceTrack(track)
                if matches!(track.property, Property::Morph | Property::Transform) =>
            {
                if let Some(index) = self.compiled.object_index(track.object) {
                    self.retire_effective_content_driver(index as usize);
                }
            }
            ExecutionPatch::AddFamilyAnimation(animation) => {
                if let Some(index) = self.compiled.object_index(animation.target) {
                    self.retire_effective_content_driver(index as usize);
                }
            }
            ExecutionPatch::SetGraphDependencies { owner, .. } => {
                let mut affected = BTreeSet::new();
                for &dependency_index in self.compiled.graph_dependencies_for_owner(*owner) {
                    let Some(dependency) = self.compiled.graph_edge_dependency(dependency_index)
                    else {
                        continue;
                    };
                    affected.extend([
                        dependency.start_vertex_index() as usize,
                        dependency.end_vertex_index() as usize,
                        dependency.line_index() as usize,
                    ]);
                    if let noon_compile::CompiledGraphEdgeKind::Arrow {
                        end_tip_index,
                        start_tip_index,
                        ..
                    } = dependency.kind()
                    {
                        affected.insert(end_tip_index as usize);
                        affected.extend(start_tip_index.map(|index| index as usize));
                    }
                }
                for index in affected {
                    self.retire_effective_content_driver(index);
                }
            }
            _ => {}
        }
        self.retain_replay_change(inverse);
        Ok(&self.frame)
    }

    fn apply_patch_without_history(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<&FrameState, CompilePatchError> {
        self.last_patch_stats = RuntimePatchStats::default();
        if let ExecutionPatch::SetViewerGroup { object, .. } = patch {
            self.compiled.apply_execution_patch(patch)?;
            let index = self
                .compiled
                .object_index(*object)
                .expect("validated viewer group row");
            self.changes.insert(index as usize);
            return Ok(&self.frame);
        }
        if matches!(
            patch,
            ExecutionPatch::SetClickIndicate { .. } | ExecutionPatch::SetViewerDraggable { .. }
        ) {
            // Authored action metadata participates in ordinary execution history,
            // but changing a binding does not change any rendered frame property.
            self.compiled.apply_execution_patch(patch)?;
            return Ok(&self.frame);
        }
        if matches!(
            patch,
            ExecutionPatch::SetContent { .. }
                | ExecutionPatch::SetTransform { .. }
                | ExecutionPatch::SetSemanticTransform { .. }
                | ExecutionPatch::SetSpatialState { .. }
                | ExecutionPatch::SetDrawEnabled { .. }
                | ExecutionPatch::SetStyle { .. }
                | ExecutionPatch::SetEffects { .. }
        ) {
            self.apply_value_patch(patch)?;
            return Ok(&self.frame);
        }
        if let ExecutionPatch::SetEffectStack {
            object, effects, ..
        } = patch
        {
            self.apply_effect_stack_patch(patch, *object, effects.clone())?;
            return Ok(&self.frame);
        }
        if let ExecutionPatch::SetViewColorProfile { object, .. } = patch {
            self.compiled.apply_execution_patch(patch)?;
            if let Some(index) = self.compiled.object_index(*object) {
                self.mark_changed(index as usize);
            }
            self.last_patch_stats = RuntimePatchStats::default();
            return Ok(&self.frame);
        }
        if let ExecutionPatch::SetInset2DView { object, .. } = patch {
            self.compiled.apply_execution_patch(patch)?;
            // A relation-only publication must wake presentation, even when the
            // rectangle's geometry and pose did not change.
            if let Some(index) = self.compiled.object_index(*object) {
                self.mark_changed(index as usize);
            }
            return Ok(&self.frame);
        }
        if matches!(patch, ExecutionPatch::SetGraphDependencies { .. }) {
            self.apply_graph_dependency_patch(patch)?;
            return Ok(&self.frame);
        }
        if let ExecutionPatch::SetSpatialAnchorGroupBoundsMembers { anchor_family, .. } = patch {
            self.compiled.apply_execution_patch(patch)?;
            if let Some(group) = self
                .compiled
                .spatial_anchor_group_for_anchor(*anchor_family)
            {
                self.pending_spatial_anchor_groups.insert(group);
            }
            self.last_patch_stats = RuntimePatchStats::default();
            return Ok(&self.frame);
        }
        if matches!(
            patch,
            ExecutionPatch::AddTrack(_)
                | ExecutionPatch::AddFamilyAnimation(_)
                | ExecutionPatch::ReplaceTrack(_)
                | ExecutionPatch::RemoveTrack(_)
                | ExecutionPatch::ReconcileTrack { .. }
        ) {
            self.apply_timeline_patch(patch)?;
            return Ok(&self.frame);
        }

        if matches!(
            patch,
            ExecutionPatch::CreateObject(_)
                | ExecutionPatch::RemoveObject(_)
                | ExecutionPatch::ReorderObject { .. }
                | ExecutionPatch::SetZIndex { .. }
        ) {
            self.apply_structural_patch(patch)?;
            return Ok(&self.frame);
        }

        unreachable!("all ExecutionPatch variants are handled above")
    }

    fn apply_structural_patch(&mut self, patch: &ExecutionPatch) -> Result<(), CompilePatchError> {
        let previous_order_len = self.painter_order.len();
        let previous_order_position = match patch {
            ExecutionPatch::RemoveObject(object)
            | ExecutionPatch::ReorderObject { object, .. }
            | ExecutionPatch::SetZIndex { object, .. } => self
                .compiled
                .object_index(*object)
                .and_then(|index| self.painter_rank(index as usize))
                .map(|rank| rank as usize),
            ExecutionPatch::CreateObject(_) => None,
            _ => unreachable!("structural patch helper accepts only create/remove/reorder"),
        };
        let removed = match patch {
            ExecutionPatch::RemoveObject(object) => {
                let object_index = self
                    .compiled
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                let mut channels = self.compiled.object_channels(*object);
                let has_motions = self.compiled.objects()[object_index as usize]
                    .spatial
                    .as_deref()
                    .and_then(|spatial| spatial.camera_motions.as_deref())
                    .is_some_and(|motions| !motions.is_empty());
                if has_motions {
                    channels.push(CompiledChannelKey::new(
                        object_index,
                        Property::CameraProfile,
                    ));
                }
                channels.sort_unstable();
                channels.dedup();
                Some((object_index, channels))
            }
            ExecutionPatch::CreateObject(_) => None,
            ExecutionPatch::ReorderObject { .. } | ExecutionPatch::SetZIndex { .. } => None,
            _ => unreachable!("structural patch helper accepts only create/remove"),
        };

        let compiled_stats = self
            .compiled
            .commit_preflighted_execution_patch_with_stats(patch)?;
        let mut patch_stats = RuntimePatchStats {
            object_slots_appended: compiled_stats.object_slots_appended,
            object_slots_reactivated: compiled_stats.object_slots_reactivated,
            object_slots_retired: compiled_stats.object_slots_retired,
            track_locators_removed: compiled_stats.track_locators_removed,
            ..RuntimePatchStats::default()
        };

        match patch {
            ExecutionPatch::CreateObject(object) => {
                let object_index = self
                    .compiled
                    .object_index(object.id)
                    .expect("compiled create must expose its appended slot")
                    as usize;
                if compiled_stats.object_slots_reactivated == 1 {
                    let time = self.frame.time;
                    reset_object_frame(&self.compiled, &mut self.frame, object_index, time);
                    self.clear_family_animation_runtime_state(object_index);
                } else {
                    debug_assert_eq!(object_index, self.frame.objects.len());
                    append_object_frame(&self.compiled, &mut self.frame, object_index);
                }
                self.mark_added(object_index);
                self.queue_spatial_anchor_changes(object_index);
                self.painter_ranks.resize(self.frame.objects.len(), None);
                self.painter_ranks[object_index] = Some(self.painter_order.len() as u32);
                self.painter_order.push(object_index as u32);
                self.reposition_painter_row(object_index);
                self.rebind_reactive_object(object.id, object_index);
                self.reapply_reactive_for_object(object_index);
                self.reapply_numeric_text_for_object(object_index);
            }
            ExecutionPatch::RemoveObject(_) => {
                let (object_index, old_channels) = removed.expect("remove context captured above");
                for channel in old_channels {
                    let scheduler_stats = self.timeline_scheduler.relower_channel(channel, &[]);
                    patch_stats.channels_relowered += scheduler_stats.groups_relowered;
                    patch_stats.scheduler_events_removed += scheduler_stats.events_removed;
                    patch_stats.scheduler_events_inserted += scheduler_stats.events_inserted;
                    self.groups.remove(&channel);
                }
                let object_index = object_index as usize;
                self.frame.presences[object_index] = false;
                self.frame.render_geometries[object_index] = None;
                self.frame.render_transforms[object_index] = None;
                self.clear_family_animation_runtime_state(object_index);
                self.effective_driver_rows.remove(&object_index);
                self.effective_content_drivers.remove(&object_index);
                self.translation_drag_rows.remove(&object_index);
                let position = self.painter_ranks[object_index]
                    .take()
                    .expect("removed row was live") as usize;
                self.painter_order.remove(position);
                for rank in position..self.painter_order.len() {
                    self.painter_ranks[self.painter_order[rank] as usize] = Some(rank as u32);
                }
                self.mark_removed(object_index);
            }
            ExecutionPatch::ReorderObject { object, .. } => {
                let index = self
                    .compiled
                    .object_index(*object)
                    .expect("live reordered row") as usize;
                self.reposition_painter_row(index);
            }
            ExecutionPatch::SetZIndex { object, .. } => {
                let index = self
                    .compiled
                    .object_index(*object)
                    .expect("live priority row") as usize;
                self.frame.objects[index].z_index = initial_z_index(&self.compiled, index);
                self.reapply_properties(index, &[Property::ZIndex]);
            }
            _ => unreachable!("structural patch helper accepts only create/remove"),
        }

        let next_position = match patch {
            ExecutionPatch::CreateObject(object) => self
                .compiled
                .object_index(object.id)
                .and_then(|index| self.painter_rank(index as usize))
                .map(|rank| rank as usize),
            ExecutionPatch::ReorderObject { object, .. }
            | ExecutionPatch::SetZIndex { object, .. } => self
                .compiled
                .object_index(*object)
                .and_then(|index| self.painter_rank(index as usize))
                .map(|rank| rank as usize),
            ExecutionPatch::RemoveObject(_) => None,
            _ => unreachable!("structural patch helper accepts only create/remove/reorder"),
        };
        if previous_order_position != next_position
            || previous_order_len != self.painter_order.len()
        {
            let first = previous_order_position
                .into_iter()
                .chain(next_position)
                .min()
                .unwrap_or(previous_order_len.min(self.painter_order.len()));
            let end = if previous_order_len == self.painter_order.len() {
                previous_order_position
                    .into_iter()
                    .chain(next_position)
                    .max()
                    .map_or(first, |position| position + 1)
            } else {
                previous_order_len.max(self.painter_order.len())
            };
            self.mark_painter_order_changed(first..end);
        }

        self.last_stats = EvaluationStats::default();
        self.last_patch_stats = patch_stats;
        Ok(())
    }

    fn apply_timeline_patch(&mut self, patch: &ExecutionPatch) -> Result<(), CompilePatchError> {
        if matches!(patch, ExecutionPatch::AddFamilyAnimation(_)) {
            let animation_index = self.compiled.family_animations().len();
            self.compiled.apply_execution_patch(patch)?;
            let animation = self.compiled.family_animations()[animation_index].clone();
            let (start_time, end_time) = family_animation_interval(&animation);
            let scheduler_stats = self.timeline_scheduler.append_family_animation(
                animation_index,
                start_time,
                end_time,
            );
            self.update_family_animation(animation_index, self.frame.time);
            self.last_stats = EvaluationStats::default();
            self.last_patch_stats = RuntimePatchStats {
                channels_relowered: scheduler_stats.groups_relowered,
                scheduler_events_removed: scheduler_stats.events_removed,
                scheduler_events_inserted: scheduler_stats.events_inserted,
                ..RuntimePatchStats::default()
            };
            return Ok(());
        }
        if let ExecutionPatch::ReconcileTrack { track, .. } = patch {
            let channel = self
                .compiled
                .channel_for_track(*track)
                .ok_or(CompilePatchError::UnknownTrack(*track))?;
            self.compiled.apply_execution_patch(patch)?;
            let mut evaluation = EvaluationStats::default();
            self.relower_timeline_object(
                channel.object_index as usize,
                &[Some(channel), None],
                &mut evaluation,
            );
            self.reapply_reactive_for_object(channel.object_index as usize);
            self.reapply_numeric_text_for_object(channel.object_index as usize);
            self.last_stats = evaluation;
            self.last_patch_stats = RuntimePatchStats {
                objects_recomputed: 1,
                groups_evaluated: evaluation.groups_evaluated,
                ..RuntimePatchStats::default()
            };
            if channel.property.is_effect() {
                self.changes.insert(channel.object_index as usize);
            } else {
                self.mark_changed(channel.object_index as usize);
            }
            return Ok(());
        }
        let old_channel = match patch {
            ExecutionPatch::ReplaceTrack(track) => self.compiled.channel_for_track(track.id),
            ExecutionPatch::RemoveTrack(id) => self.compiled.channel_for_track(*id),
            ExecutionPatch::AddTrack(_) => None,
            ExecutionPatch::AddFamilyAnimation(_) => unreachable!("handled above"),
            ExecutionPatch::ReconcileTrack { .. } => unreachable!("handled above"),
            _ => unreachable!("timeline patch helper accepts only track mutations"),
        };
        self.compiled.apply_execution_patch(patch)?;
        let changed_path_track = match patch {
            ExecutionPatch::AddTrack(track) | ExecutionPatch::ReplaceTrack(track) => Some(track.id),
            ExecutionPatch::RemoveTrack(track) | ExecutionPatch::ReconcileTrack { track, .. } => {
                Some(*track)
            }
            _ => None,
        };
        if let Some(track_id) = changed_path_track {
            self.refresh_path_motion_plan(track_id);
        }
        let new_channel = match patch {
            ExecutionPatch::AddTrack(track) | ExecutionPatch::ReplaceTrack(track) => {
                self.compiled.channel_for_track(track.id)
            }
            ExecutionPatch::RemoveTrack(_) => None,
            ExecutionPatch::AddFamilyAnimation(_) => unreachable!("handled above"),
            ExecutionPatch::ReconcileTrack { .. } => unreachable!("handled above"),
            _ => unreachable!("timeline patch helper accepts only track mutations"),
        };

        let mut affected_channels = [None, None];
        push_unique_channel(&mut affected_channels, old_channel);
        push_unique_channel(&mut affected_channels, new_channel);
        let mut patch_stats = RuntimePatchStats::default();
        for channel in affected_channels.into_iter().flatten() {
            let tracks = self.compiled.channel_tracks(channel);
            let scheduler_stats = self.timeline_scheduler.relower_channel(channel, tracks);
            patch_stats.channels_relowered += scheduler_stats.groups_relowered;
            patch_stats.scheduler_events_removed += scheduler_stats.events_removed;
            patch_stats.scheduler_events_inserted += scheduler_stats.events_inserted;
            if tracks.is_empty() {
                self.groups.remove(&channel);
            } else {
                let mapped = tracks.iter().any(|track| !track.time_map.is_identity());
                self.groups
                    .entry(channel)
                    .and_modify(|group| group.mapped = mapped)
                    .or_insert(TrackGroup {
                        channel,
                        cursor: 0,
                        mapped,
                    });
            }
            if channel.property == Property::CameraProfile {
                let motion_stats = self.relower_camera_motion_channel(channel);
                patch_stats.channels_relowered += motion_stats.groups_relowered;
                patch_stats.scheduler_events_removed += motion_stats.events_removed;
                patch_stats.scheduler_events_inserted += motion_stats.events_inserted;
            }
        }

        let mut affected_objects = [None, None];
        push_unique_object(
            &mut affected_objects,
            old_channel.map(|channel| channel.object_index as usize),
        );
        push_unique_object(
            &mut affected_objects,
            new_channel.map(|channel| channel.object_index as usize),
        );
        let mut evaluation = EvaluationStats::default();
        let paint_only = affected_channels
            .iter()
            .flatten()
            .all(|channel| channel.property == Property::Fill);
        for object_index in affected_objects.into_iter().flatten() {
            let before = paint_only.then(|| {
                (
                    FrameRowState::from_frame(&self.frame, object_index),
                    self.frame.objects[object_index].content.clone(),
                    self.frame.objects[object_index].text_bounds,
                )
            });
            self.relower_timeline_object(object_index, &affected_channels, &mut evaluation);
            self.reapply_reactive_for_object(object_index);
            self.reapply_numeric_text_for_object(object_index);
            if before.is_some_and(|(row, content, text_bounds)| {
                !row.spatially_differs_from_frame(&self.frame, object_index)
                    && content == self.frame.objects[object_index].content
                    && text_bounds == self.frame.objects[object_index].text_bounds
            }) {
                self.changes.insert(object_index);
            } else {
                self.mark_changed(object_index);
            }
            patch_stats.objects_recomputed += 1;
        }
        patch_stats.groups_evaluated = evaluation.groups_evaluated;
        self.last_stats = evaluation;
        self.last_patch_stats = patch_stats;
        Ok(())
    }

    fn apply_value_patch(&mut self, patch: &ExecutionPatch) -> Result<(), CompilePatchError> {
        let object = match patch {
            ExecutionPatch::SetContent { object, .. }
            | ExecutionPatch::SetTransform { object, .. }
            | ExecutionPatch::SetSemanticTransform { object, .. }
            | ExecutionPatch::SetSpatialState { object, .. }
            | ExecutionPatch::SetDrawEnabled { object, .. }
            | ExecutionPatch::SetStyle { object, .. }
            | ExecutionPatch::SetEffects { object, .. } => *object,
            _ => unreachable!("value patch helper only accepts object-local property patches"),
        };
        let index = self
            .compiled
            .object_index(object)
            .ok_or(CompilePatchError::UnknownObject(object))? as usize;
        let before = self.frame.objects[index].clone();
        let effective_attachment = if let ExecutionPatch::SetEffects { effects, .. } = patch {
            self.compiled.preflight_execution_transaction(
                &noon_compile::ExecutionMutationTransaction::from_mutations([patch.clone()]),
            )?;
            Some(self.prepare_effective_effect_values(index, effects))
        } else {
            None
        };
        let style_spatial_before = matches!(patch, ExecutionPatch::SetStyle { .. })
            .then(|| FrameRowState::from_frame(&self.frame, index));
        self.compiled
            .commit_preflighted_execution_patch_with_stats(patch)?;

        match patch {
            ExecutionPatch::SetContent { .. } => {
                // Compiler-owned Graph rows may specialize authored world-space
                // geometry into a stable nondegenerate local basis. Publish the
                // committed compiled value so prepared/runtime state cannot split.
                let compiled = &self.compiled.objects()[index];
                let row = &mut self.frame.objects[index];
                row.content = compiled.content.clone();
                row.text_bounds = compiled.text_bounds;
                if let Some((current, source)) =
                    row.spatial.as_deref_mut().zip(compiled.spatial.as_deref())
                {
                    current.draw_kind = source.draw_kind;
                }
                // Host callbacks run after ordinary timeline/reactive evaluation for the frame.
                // Clearing a transient render override makes authored content authoritative for
                // this phase without rebuilding unrelated runtime slots.
                self.frame.render_geometries[index] = None;
                self.frame.render_transforms[index] = None;
                self.reapply_effective_content_driver(index);
            }
            ExecutionPatch::SetTransform { transform, .. } => {
                self.frame.release_render_transform(index);
                self.frame.objects[index].transform = *transform;
                self.reapply_properties(
                    index,
                    &[
                        Property::Transform,
                        Property::Position,
                        Property::Rotation,
                        Property::Scale,
                    ],
                );
            }
            ExecutionPatch::SetSemanticTransform { .. }
            | ExecutionPatch::SetSpatialState { .. } => {
                let compiled = &self.compiled.objects()[index];
                self.frame.release_render_transform(index);
                self.frame.objects[index].transform = compiled.base_transform;
                if let Some(next) = compiled.spatial.as_deref() {
                    if let Some(current) = self.frame.objects[index].spatial.as_deref_mut() {
                        *current = next.clone();
                    } else {
                        self.frame.objects[index].spatial = Some(Box::new(next.clone()));
                    }
                } else {
                    self.frame.objects[index].spatial = None;
                }
                self.reapply_properties(
                    index,
                    &[
                        Property::Transform,
                        Property::Position,
                        Property::Rotation,
                        Property::Scale,
                        Property::WorldTransform,
                        Property::CameraProfile,
                    ],
                );
                let motion_stats = self.relower_camera_motion_channel(CompiledChannelKey::new(
                    index as u32,
                    Property::CameraProfile,
                ));
                self.last_patch_stats.channels_relowered += motion_stats.groups_relowered;
                self.last_patch_stats.scheduler_events_removed += motion_stats.events_removed;
                self.last_patch_stats.scheduler_events_inserted += motion_stats.events_inserted;
            }
            ExecutionPatch::SetEffects { .. } => {
                let effective = effective_attachment.expect("prepared effect value");
                self.frame.objects[index].effects = Some(effective);
            }
            ExecutionPatch::SetDrawEnabled { enabled, .. } => {
                self.frame.objects[index].draw_enabled = *enabled;
            }
            ExecutionPatch::SetStyle {
                style, fill_paint, ..
            } => {
                self.frame.objects[index].style = *style;
                self.frame.objects[index].fill_paint = fill_paint.clone();
                self.reapply_properties(
                    index,
                    &[
                        Property::Transform,
                        Property::Fill,
                        Property::Stroke,
                        Property::StrokeWidth,
                        Property::StrokeFlow,
                        Property::Opacity,
                    ],
                );
            }
            _ => unreachable!("value patch helper only accepts object-local property patches"),
        }
        self.refresh_time_effect_row(index);
        if matches!(
            patch,
            ExecutionPatch::SetEffects { .. } | ExecutionPatch::SetDrawEnabled { .. }
        ) {
            if self.frame.objects[index] != before {
                self.changes.insert(index);
            }
        } else {
            self.reapply_reactive_for_object(index);
            self.reapply_numeric_text_for_object(index);
            if self.frame.objects[index] != before {
                if style_spatial_before.is_some_and(|previous| {
                    !previous.spatially_differs_from_frame(&self.frame, index)
                        && before.content == self.frame.objects[index].content
                        && before.text_bounds == self.frame.objects[index].text_bounds
                }) {
                    self.changes.insert(index);
                } else {
                    self.mark_changed(index);
                }
            }
        }
        Ok(())
    }

    fn relower_camera_motion_channel(
        &mut self,
        channel: CompiledChannelKey,
    ) -> TimelineRelowerStats {
        let motions = self.compiled.objects()[channel.object_index as usize]
            .spatial
            .as_deref()
            .and_then(|spatial| spatial.camera_motions.as_deref())
            .unwrap_or(&[])
            .to_vec();
        let tracks = self.compiled.channel_tracks(channel).to_vec();
        let stats = self
            .timeline_scheduler
            .relower_camera_motion_channel(channel, &motions, &tracks);
        if !motions.is_empty() || !tracks.is_empty() {
            self.groups.entry(channel).or_insert(TrackGroup {
                channel,
                cursor: tracks.partition_point(|track| track.timing.start_time <= self.frame.time),
                mapped: tracks.iter().any(|track| !track.time_map.is_identity()),
            });
        } else {
            self.groups.remove(&channel);
        }
        stats
    }

    /// A primitive timeline channel owns one property, not its entire frame row.
    /// Preserve independent effective values, including values left by a stopped
    /// updater. Composite transform/morph tracks retain their coupled evaluation.
    fn relower_timeline_object(
        &mut self,
        object_index: usize,
        channels: &[Option<CompiledChannelKey>; 2],
        stats: &mut EvaluationStats,
    ) {
        let relevant = || {
            channels
                .iter()
                .flatten()
                .filter(|channel| channel.object_index as usize == object_index)
        };
        let coupled = [Property::Transform, Property::Morph]
            .into_iter()
            .any(|property| {
                !self
                    .compiled
                    .channel_tracks(CompiledChannelKey::new(object_index as u32, property))
                    .is_empty()
            });
        if coupled
            || relevant()
                .any(|channel| matches!(channel.property, Property::Transform | Property::Morph))
        {
            self.relower_object(object_index, self.frame.time, stats);
            return;
        }
        for channel in relevant() {
            let object = &self.compiled.objects()[object_index];
            match channel.property {
                Property::EffectColor
                | Property::EffectRadius
                | Property::EffectIntensity
                | Property::EffectThreshold
                | Property::EffectOffset
                | Property::EffectProgress
                | Property::EffectSoftness
                | Property::EffectSize
                | Property::EffectShader(_)
                | Property::EffectSeed => {
                    // Reset only the edited channel; independent glow/motion lanes
                    // retain their effective values when tracks are added/removed.
                    if let (Some(base), Some(stack), Some(attachment)) = (
                        &object.effects,
                        &mut self.frame.objects[object_index].effects,
                        channel.attachment(),
                    ) {
                        let (Some(base), Some(mut current)) =
                            (base.get(attachment), stack.get(attachment))
                        else {
                            continue;
                        };
                        let next = noon_core::EffectTrackValue::from_definition(
                            channel.property,
                            &base.definition,
                        )
                        .expect("glow channel")
                        .update(&base.definition)
                        .expect("validated base effect field")
                        .apply_to(current.definition.clone())
                        .expect("validated base glow");
                        if current.definition != next {
                            current.definition = next;
                            Arc::make_mut(stack).replace(current);
                        }
                    }
                }
                Property::Position => {
                    self.frame.objects[object_index].transform.translation = affine_base_at_time(
                        &self.compiled,
                        object_index,
                        object.base_transform,
                        self.frame.time,
                    )
                    .translation
                }
                Property::WorldTransform => {
                    self.frame.objects[object_index].spatial =
                        spatial_base_at_time(&self.compiled, object_index, self.frame.time);
                }
                Property::CameraProfile => {
                    self.frame.objects[object_index].spatial =
                        spatial_base_at_time(&self.compiled, object_index, self.frame.time);
                }
                Property::Rotation => {
                    self.frame.objects[object_index].transform.rotation = affine_base_at_time(
                        &self.compiled,
                        object_index,
                        object.base_transform,
                        self.frame.time,
                    )
                    .rotation
                }
                Property::Scale => {
                    self.frame.objects[object_index].transform.scale = affine_base_at_time(
                        &self.compiled,
                        object_index,
                        object.base_transform,
                        self.frame.time,
                    )
                    .scale
                }
                Property::Fill => {
                    self.frame.objects[object_index].style.fill = object.base_style.fill;
                    self.frame.objects[object_index].fill_paint = object.fill_paint.clone();
                }
                Property::Stroke => {
                    self.frame.objects[object_index].style.stroke = object.base_style.stroke
                }
                Property::StrokeWidth => {
                    self.frame.objects[object_index].style.stroke_width =
                        object.base_style.stroke_width
                }
                Property::Emission => {
                    self.frame.objects[object_index].style.emission = object.base_style.emission
                }
                Property::StrokeFlow => {
                    self.frame.objects[object_index].style.stroke_flow =
                        object.base_style.stroke_flow
                }
                Property::Opacity => {
                    self.frame.objects[object_index].style.opacity = object.base_style.opacity
                }
                Property::ZIndex => {
                    self.frame.objects[object_index].z_index =
                        initial_z_index(&self.compiled, object_index)
                }
                Property::Presence => {
                    self.frame.presences[object_index] =
                        initial_channel_bool(&self.compiled, object_index, Property::Presence, true)
                }
                Property::Appearance => {
                    self.frame.objects[object_index].appearance = initial_channel_scalar(
                        &self.compiled,
                        object_index,
                        Property::Appearance,
                        1.0,
                    )
                }
                Property::Reveal => {
                    self.frame.reveals[object_index] =
                        initial_channel_scalar(&self.compiled, object_index, Property::Reveal, 1.0)
                }
                Property::Transform | Property::Morph => {
                    unreachable!("coupled channels were handled above")
                }
            }
            self.last_stats = reapply_timeline_channels(
                &self.compiled,
                &mut self.frame,
                &mut self.groups,
                &self.path_motion_plans,
                [*channel],
            );
            if channel.property == Property::ZIndex {
                self.reposition_painter_row(object_index);
            }
            stats.groups_evaluated += self.last_stats.groups_evaluated;
            stats.tracks_advanced += self.last_stats.tracks_advanced;
            stats.binary_search_steps += self.last_stats.binary_search_steps;
        }
    }

    fn reapply_properties(&mut self, object_index: usize, properties: &[Property]) {
        let channels = properties.iter().flat_map(|&property| {
            evaluation_property_channels(&self.compiled, object_index as u32, property)
        });
        self.last_stats = reapply_timeline_channels(
            &self.compiled,
            &mut self.frame,
            &mut self.groups,
            &self.path_motion_plans,
            channels,
        );
        if properties.contains(&Property::ZIndex) {
            self.reposition_painter_row(object_index);
        }
    }

    fn relower_object(&mut self, object_index: usize, time: f64, stats: &mut EvaluationStats) {
        reset_object_frame(&self.compiled, &mut self.frame, object_index, time);
        for channel in evaluation_object_channels(&self.compiled, object_index as u32) {
            let Some(group) = self.groups.get_mut(&channel) else {
                continue;
            };
            let tracks = self.compiled.channel_tracks(channel);
            let object = &self.compiled.objects()[object_index];
            group.cursor = upper_bound_start(tracks, time, &mut stats.binary_search_steps);
            apply_group(
                &self.compiled,
                &mut self.frame,
                tracks,
                group,
                time,
                object.base_transform,
                object.base_style,
                &self.path_motion_plans,
            );
            stats.groups_evaluated += 1;
        }
        self.reposition_painter_row(object_index);
    }

    fn rebuild_painter_order(&mut self) {
        self.painter_order.clear();
        self.painter_order
            .extend_from_slice(self.compiled.painter_order());
        self.painter_order.sort_by(|&a, &b| {
            self.frame.objects[a as usize]
                .content
                .composed_source()
                .is_some()
                .cmp(
                    &self.frame.objects[b as usize]
                        .content
                        .composed_source()
                        .is_some(),
                )
                .then_with(|| {
                    self.frame.objects[a as usize]
                        .z_index
                        .partial_cmp(&self.frame.objects[b as usize].z_index)
                        .expect("finite priorities")
                })
                .then_with(|| {
                    self.compiled
                        .family_rank(a)
                        .cmp(&self.compiled.family_rank(b))
                })
        });
        self.painter_ranks.resize(self.frame.objects.len(), None);
        self.painter_ranks.fill(None);
        for (rank, &index) in self.painter_order.iter().enumerate() {
            self.painter_ranks[index as usize] = Some(rank as u32);
        }
    }

    fn reposition_painter_row(&mut self, index: usize) {
        let range = noon_compile::order_index::reposition_order_row(
            &mut self.painter_order,
            &mut self.painter_ranks,
            index as u32,
            |a, b| {
                self.frame.objects[a as usize]
                    .content
                    .composed_source()
                    .is_some()
                    .cmp(
                        &self.frame.objects[b as usize]
                            .content
                            .composed_source()
                            .is_some(),
                    )
                    .then_with(|| {
                        self.frame.objects[a as usize]
                            .z_index
                            .partial_cmp(&self.frame.objects[b as usize].z_index)
                            .expect("finite priorities")
                    })
                    .then_with(|| {
                        self.compiled
                            .family_rank(a)
                            .cmp(&self.compiled.family_rank(b))
                    })
            },
        );
        if !range.is_empty() {
            self.mark_painter_order_changed(range);
        }
    }

    fn seek_unchecked(&mut self, time: f64) {
        self.clear_transient_animations();
        reset_base_frame(&self.compiled, &mut self.frame, time);
        self.effective_driver_rows.clear();
        self.translation_drag_rows.clear();
        self.active_family_animation_indices.clear();
        self.pending_family_endpoint_expirations.clear();
        let mut stats = EvaluationStats::default();

        for group in self.groups.values_mut() {
            let tracks = self.compiled.channel_tracks(group.channel);
            let object = &self.compiled.objects()[group.channel.object_index as usize];
            group.cursor = upper_bound_start(tracks, time, &mut stats.binary_search_steps);
            apply_group(
                &self.compiled,
                &mut self.frame,
                tracks,
                group,
                time,
                object.base_transform,
                object.base_style,
                &self.path_motion_plans,
            );
            stats.groups_evaluated += 1;
        }
        self.rebuild_painter_order();
        self.timeline_scheduler.seek(time);
        for animation_index in 0..self.compiled.family_animations().len() {
            self.update_family_animation(animation_index, time);
        }

        self.reapply_reactive();
        self.reapply_numeric_text();
        for (&index, driver) in &self.effective_content_drivers {
            if self.object_slot_is_live(index) {
                self.frame.objects[index].content = driver.content.clone();
                self.frame.objects[index].text_bounds = driver.text_bounds;
                self.frame.render_geometries[index] = None;
                self.frame.render_transforms[index] = None;
            }
        }
        self.refresh_all_graph_dependencies();
        self.refresh_all_spatial_anchors();
        self.mark_all_changed();
        self.last_stats = stats;
    }

    fn advance_unchecked(&mut self, time: f64) {
        if !self.effective_driver_rows.is_empty() {
            let prepared = self
                .prepare_advance_to(time)
                .expect("unchecked forward evaluation receives a valid monotonic time");
            let effective = self
                .prepare_effective_property_batch(&[])
                .expect("empty effective batch is valid");
            self.commit_prepared_frame(prepared, effective)
                .expect("immediate evaluation cannot stale its own prepared frame");
            return;
        }

        let previous_time = self.frame.time;
        self.frame.time = time;
        let requested_count = self.timeline_scheduler.advance(time);
        let mut stats = EvaluationStats::default();

        for request_index in 0..requested_count {
            let channel = self.timeline_scheduler.requested()[request_index];
            let tracks = self.compiled.channel_tracks(channel);
            let object = &self.compiled.objects()[channel.object_index as usize];
            let Some(group) = self.groups.get_mut(&channel) else {
                continue;
            };
            while group.cursor < tracks.len() && tracks[group.cursor].timing.start_time <= time {
                group.cursor += 1;
                stats.tracks_advanced += 1;
            }
            if apply_group(
                &self.compiled,
                &mut self.frame,
                tracks,
                group,
                time,
                object.base_transform,
                object.base_style,
                &self.path_motion_plans,
            ) {
                if channel.property == Property::ZIndex {
                    self.reposition_painter_row(channel.object_index as usize);
                }
                if channel.property == Property::Fill {
                    self.changes.insert(channel.object_index as usize);
                } else {
                    self.mark_changed(channel.object_index as usize);
                }
            }
            stats.groups_evaluated += 1;
        }
        self.update_requested_family_animations(time);

        self.flush_spatial_anchor_changes();

        if self.frame.time != previous_time {
            stats.time_effect_rows = self.invalidate_time_effects();
            self.invalidate_video_frame(previous_time);
        }
        self.last_stats = stats;
        if self.frame.time != previous_time {
            self.publish_effective_change();
        }
    }

    fn update_requested_family_animations(&mut self, time: f64) -> bool {
        // End events leave one exact endpoint publication active for lifecycle
        // reconciliation. Revisit only those crossed endpoint channels on the next
        // tick so they expire without scanning historical family animations.
        let mut requested = std::mem::take(&mut self.pending_family_endpoint_expirations)
            .into_values()
            .collect::<BTreeSet<_>>();
        requested.extend(
            self.timeline_scheduler
                .requested_family_animations()
                .iter()
                .copied(),
        );
        let mut changed = false;
        for animation_index in requested {
            changed = self.update_family_animation(animation_index, time) || changed;
        }
        changed
    }

    fn clear_family_animation_runtime_state(&mut self, object_index: usize) {
        self.frame.family_animations[object_index] = None;
        self.frame.family_animation_plan_indices[object_index] = None;
        self.active_family_animation_indices.remove(&object_index);
        self.pending_family_endpoint_expirations
            .remove(&object_index);
    }

    fn update_family_animation(&mut self, animation_index: usize, time: f64) -> bool {
        let animation = self.compiled.family_animations()[animation_index].clone();
        let object_index = animation.object_index as usize;
        if let Some(state) = family_state_at(&animation, time) {
            let (_, end_time) = family_animation_interval(&animation);
            if time == end_time {
                self.pending_family_endpoint_expirations
                    .insert(object_index, animation_index);
            } else {
                self.pending_family_endpoint_expirations
                    .remove(&object_index);
            }
            return self.set_family_animation(animation_index, state);
        }
        if self.pending_family_endpoint_expirations.get(&object_index) == Some(&animation_index) {
            self.pending_family_endpoint_expirations
                .remove(&object_index);
        }
        if self.frame.family_animation_plan_indices[object_index] != Some(animation.plan_index) {
            return false;
        }
        self.frame.family_animations[object_index] = None;
        self.frame.family_animation_plan_indices[object_index] = None;
        self.active_family_animation_indices.remove(&object_index);
        self.mark_changed(object_index);
        true
    }

    fn set_family_animation(
        &mut self,
        animation_index: usize,
        state: FamilyAnimationState,
    ) -> bool {
        let animation = &self.compiled.family_animations()[animation_index];
        let object_index = animation.object_index as usize;
        if self.frame.family_animations[object_index] == Some(state)
            && self.frame.family_animation_plan_indices[object_index] == Some(animation.plan_index)
        {
            return false;
        }
        self.frame.family_animations[object_index] = Some(state);
        self.frame.family_animation_plan_indices[object_index] = Some(animation.plan_index);
        self.active_family_animation_indices.insert(object_index);
        self.mark_changed(object_index);
        true
    }
}

fn family_animation_timing(animation: &CompiledFamilyAnimationChannel) -> TrackTiming {
    TrackTiming::new(
        animation.spec.start_time,
        animation.spec.duration,
        noon_core::RateFunction::Linear,
    )
}

fn family_animation_interval(animation: &CompiledFamilyAnimationChannel) -> (f64, f64) {
    continuous_time_map_interval(family_animation_timing(animation), &animation.time_map)
        .expect("compiled family animation retains a validated continuous time map")
}

fn family_state_at(
    animation: &CompiledFamilyAnimationChannel,
    time: f64,
) -> Option<FamilyAnimationState> {
    let (start_time, end_time) = family_animation_interval(animation);
    // Keep the exact endpoint available for one coherent publication. Completion
    // reconciliation applies lifecycle removals after that publication; expiring
    // here would briefly expose the object's canonical state between an Unwrite
    // endpoint and its atomic removal.
    if time < start_time || time > end_time {
        return None;
    }
    let progress = mapped_continuous_progress(
        family_animation_timing(animation),
        &animation.time_map,
        time,
    )?;
    animation
        .spec
        .state_at(animation.spec.start_time + f64::from(progress) * animation.spec.duration)
        .ok()
}

fn base_frame(compiled: &CompiledScene, time: f64) -> FrameState {
    let mut frame = FrameState {
        time,
        objects: Vec::new(),
        presences: Vec::new(),
        reveals: Vec::new(),
        morphs: Vec::new(),
        render_geometries: Vec::new(),
        render_transforms: Vec::new(),
        family_animations: Vec::new(),
        family_animation_plan_indices: Vec::new(),
    };
    reset_base_frame(compiled, &mut frame, time);
    frame
}

/// Reset effective values without discarding explicitly reserved frame storage.
/// Construction and seek share this initializer; ordinary forward ticks do not
/// enter it. Indirect row payloads may still allocate, just as on the old reset.
fn reset_base_frame(compiled: &CompiledScene, frame: &mut FrameState, time: f64) {
    let count = compiled.objects().len();
    frame.time = time;
    frame.objects.clear();
    frame.objects.extend(
        compiled
            .objects()
            .iter()
            .enumerate()
            .map(|(index, object)| FrameObjectState {
                draw_enabled: object.draw_enabled,
                fill_paint: object.fill_paint.clone(),
                effects: object.effects.clone(),
                z_index: initial_z_index(compiled, index),
                id: object.id,
                content: object.content.clone(),
                text_bounds: object.text_bounds,
                transform: affine_base_at_time(compiled, index, object.base_transform, time),
                spatial: spatial_base_at_time(compiled, index, time),
                style: object.base_style,
                appearance: initial_channel_scalar(compiled, index, Property::Appearance, 1.0),
            }),
    );
    frame.presences.clear();
    frame.presences.extend(
        compiled
            .objects()
            .iter()
            .enumerate()
            .map(|(index, object)| {
                object.live && initial_channel_bool(compiled, index, Property::Presence, true)
            }),
    );
    frame.reveals.clear();
    frame.reveals.extend(
        (0..count).map(|index| initial_channel_scalar(compiled, index, Property::Reveal, 1.0)),
    );
    frame.morphs.clear();
    frame.morphs.extend(
        (0..count).map(|index| initial_channel_scalar(compiled, index, Property::Morph, 0.0)),
    );
    frame.render_geometries.clear();
    frame.render_geometries.resize(count, None);
    frame.render_transforms.clear();
    frame.render_transforms.resize(count, None);
    frame.family_animations.clear();
    frame.family_animations.resize(count, None);
    frame.family_animation_plan_indices.clear();
    frame.family_animation_plan_indices.resize(count, None);
}

const PROPERTY_ORDER: [Property; 17] = [
    Property::Presence,
    Property::ZIndex,
    Property::Transform,
    Property::WorldTransform,
    Property::CameraProfile,
    Property::Position,
    Property::Rotation,
    Property::Scale,
    Property::Fill,
    Property::Stroke,
    Property::StrokeWidth,
    Property::Emission,
    Property::StrokeFlow,
    Property::Opacity,
    Property::Appearance,
    Property::Reveal,
    Property::Morph,
];

fn evaluation_object_channels(
    compiled: &CompiledScene,
    object_index: u32,
) -> impl Iterator<Item = CompiledChannelKey> + '_ {
    PROPERTY_ORDER
        .into_iter()
        .map(move |property| CompiledChannelKey::new(object_index, property))
        .chain(
            compiled
                .channels_for_object_index(object_index)
                .filter(|c| c.property.is_effect()),
        )
}

/// Ordinary channels can have derived drivers without explicit tracks (camera
/// angular motion). Keep those addresses and add exact effect attachment lanes.
fn evaluation_property_channels(
    compiled: &CompiledScene,
    object_index: u32,
    property: Property,
) -> impl Iterator<Item = CompiledChannelKey> + '_ {
    let attachments = property
        .is_effect()
        .then(|| compiled.channels_for_object_property(object_index, property));
    std::iter::once(CompiledChannelKey::new(object_index, property))
        .chain(attachments.into_iter().flatten())
}

fn reapply_timeline_channels(
    compiled: &CompiledScene,
    frame: &mut FrameState,
    groups: &mut BTreeMap<CompiledChannelKey, TrackGroup>,
    path_motion_plans: &BTreeMap<noon_core::TrackId, Arc<noon_geometry::PathProportionPlan>>,
    channels: impl IntoIterator<Item = CompiledChannelKey>,
) -> EvaluationStats {
    let time = frame.time;
    let mut stats = EvaluationStats::default();
    for channel in channels {
        let tracks = compiled.channel_tracks(channel);
        let object = &compiled.objects()[channel.object_index as usize];
        let Some(group) = groups.get_mut(&channel) else {
            continue;
        };
        group.cursor = upper_bound_start(tracks, time, &mut stats.binary_search_steps);
        apply_group(
            compiled,
            frame,
            tracks,
            group,
            time,
            object.base_transform,
            object.base_style,
            path_motion_plans,
        );
        stats.groups_evaluated += 1;
    }
    stats
}

fn build_groups(compiled: &CompiledScene) -> BTreeMap<CompiledChannelKey, TrackGroup> {
    let mut groups = BTreeMap::new();
    for channel in compiled.channels() {
        let channel_tracks = compiled.channel_tracks(channel);
        let mapped = channel_tracks
            .iter()
            .any(|track| !track.time_map.is_identity());
        groups.insert(
            channel,
            TrackGroup {
                channel,
                cursor: 0,
                mapped,
            },
        );
    }
    for (index, object) in compiled.objects().iter().enumerate() {
        if object.spatial.as_deref().is_some_and(|spatial| {
            spatial
                .camera_motions
                .as_ref()
                .is_some_and(|motions| !motions.is_empty())
        }) {
            let channel = CompiledChannelKey::new(index as u32, Property::CameraProfile);
            groups.entry(channel).or_insert(TrackGroup {
                channel,
                cursor: 0,
                mapped: false,
            });
        }
    }
    groups
}

fn push_unique_channel(
    slots: &mut [Option<CompiledChannelKey>; 2],
    channel: Option<CompiledChannelKey>,
) {
    let Some(channel) = channel else {
        return;
    };
    if slots.iter().flatten().any(|existing| *existing == channel) {
        return;
    }
    if let Some(slot) = slots.iter_mut().find(|slot| slot.is_none()) {
        *slot = Some(channel);
    }
}

fn push_unique_object(slots: &mut [Option<usize>; 2], object: Option<usize>) {
    let Some(object) = object else {
        return;
    };
    if slots.iter().flatten().any(|existing| *existing == object) {
        return;
    }
    if let Some(slot) = slots.iter_mut().find(|slot| slot.is_none()) {
        *slot = Some(object);
    }
}

fn append_object_frame(compiled: &CompiledScene, frame: &mut FrameState, object_index: usize) {
    debug_assert_eq!(object_index, frame.objects.len());
    let object = &compiled.objects()[object_index];
    debug_assert!(object.live);
    frame.objects.push(FrameObjectState {
        fill_paint: object.fill_paint.clone(),
        draw_enabled: object.draw_enabled,
        effects: object.effects.clone(),
        z_index: initial_z_index(compiled, object_index),
        id: object.id,
        content: object.content.clone(),
        text_bounds: object.text_bounds,
        transform: affine_base_at_time(compiled, object_index, object.base_transform, frame.time),
        spatial: spatial_base_at_time(compiled, object_index, frame.time),
        style: object.base_style,
        appearance: initial_channel_scalar(compiled, object_index, Property::Appearance, 1.0),
    });
    frame.presences.push(initial_channel_bool(
        compiled,
        object_index,
        Property::Presence,
        true,
    ));
    frame.reveals.push(initial_channel_scalar(
        compiled,
        object_index,
        Property::Reveal,
        1.0,
    ));
    frame.morphs.push(initial_channel_scalar(
        compiled,
        object_index,
        Property::Morph,
        0.0,
    ));
    frame.render_geometries.push(None);
    frame.render_transforms.push(None);
    frame.family_animations.push(None);
    frame.family_animation_plan_indices.push(None);
}

fn reset_object_frame(
    compiled: &CompiledScene,
    frame: &mut FrameState,
    object_index: usize,
    time: f64,
) {
    let object = &compiled.objects()[object_index];
    frame.objects[object_index] = FrameObjectState {
        fill_paint: object.fill_paint.clone(),
        draw_enabled: object.draw_enabled,
        effects: object.effects.clone(),
        z_index: initial_z_index(compiled, object_index),
        id: object.id,
        content: object.content.clone(),
        text_bounds: object.text_bounds,
        transform: affine_base_at_time(compiled, object_index, object.base_transform, time),
        spatial: spatial_base_at_time(compiled, object_index, time),
        style: object.base_style,
        appearance: initial_channel_scalar(compiled, object_index, Property::Appearance, 1.0),
    };
    frame.presences[object_index] =
        initial_channel_bool(compiled, object_index, Property::Presence, true);
    frame.reveals[object_index] =
        initial_channel_scalar(compiled, object_index, Property::Reveal, 1.0);
    frame.morphs[object_index] =
        initial_channel_scalar(compiled, object_index, Property::Morph, 0.0);
    frame.render_geometries[object_index] = None;
    frame.render_transforms[object_index] = None;
}

fn initial_z_index(compiled: &CompiledScene, object_index: usize) -> f64 {
    let channel = CompiledChannelKey::new(object_index as u32, Property::ZIndex);
    match compiled
        .channel_tracks(channel)
        .first()
        .map(|track| &track.values)
    {
        Some(TrackValues::ZIndex { from, .. }) => *from,
        None => compiled.objects()[object_index].base_z_index,
        _ => unreachable!("priority channel must contain exact priority values"),
    }
}

fn initial_channel_bool(
    compiled: &CompiledScene,
    object_index: usize,
    property: Property,
    default: bool,
) -> bool {
    let channel = CompiledChannelKey::new(object_index as u32, property);
    let Some(track) = compiled.channel_tracks(channel).first() else {
        return default;
    };
    let TrackValues::Bool { from, .. } = &track.values else {
        unreachable!("compiled bool property must contain bool values");
    };
    *from
}

fn initial_channel_scalar(
    compiled: &CompiledScene,
    object_index: usize,
    property: Property,
    default: f32,
) -> f32 {
    let channel = CompiledChannelKey::new(object_index as u32, property);
    let Some(track) = compiled.channel_tracks(channel).first() else {
        return default;
    };
    let (TrackValues::Scalar { from, .. } | TrackValues::PreparedMorph { from, .. }) =
        &track.values
    else {
        unreachable!("compiled scalar property must contain scalar values");
    };
    from.clamp(0.0, 1.0)
}

fn affine_base_at_time(
    compiled: &CompiledScene,
    object_index: usize,
    mut transform: Transform2D,
    time: f64,
) -> Transform2D {
    for property in [Property::Position, Property::Rotation, Property::Scale] {
        let channel = CompiledChannelKey::new(object_index as u32, property);
        let tracks = compiled.channel_tracks(channel);
        let Some(track) = tracks.first() else {
            continue;
        };
        if tracks.last().is_some_and(|last| {
            last.reconciled && time >= last.timing.start_time + last.timing.duration
        }) {
            continue;
        }
        match (property, &track.values) {
            (
                Property::Position,
                TrackValues::Vec2 { from, .. } | TrackValues::ArcVec2 { from, .. },
            ) => transform.translation = *from,
            (Property::Position, TrackValues::PathVec2 { .. }) => {}
            (Property::Rotation, TrackValues::Scalar { from, .. }) => transform.rotation = *from,
            (Property::Scale, TrackValues::Vec2 { from, .. }) => transform.scale = *from,
            _ => unreachable!("validated affine track must carry matching values"),
        }
    }
    transform
}

fn spatial_base_at_time(
    compiled: &CompiledScene,
    object_index: usize,
    time: f64,
) -> Option<Box<CompiledSpatialState>> {
    let mut spatial = compiled
        .objects()
        .get(object_index)?
        .spatial
        .as_deref()
        .cloned()?;
    let channel = CompiledChannelKey::new(object_index as u32, Property::WorldTransform);
    let tracks = compiled.channel_tracks(channel);
    for track in tracks {
        let TrackValues::WorldTransform { from, to } = track.values else {
            unreachable!("compiled WorldTransform track has typed endpoints")
        };
        if track.reconciled && time >= track.timing.start_time + track.timing.duration {
            continue;
        }
        if let Some(progress) = world_track_progress(track, time) {
            let (Some(from), Some(to)) = (from.world(), to.world()) else {
                return None;
            };
            spatial.world = if progress <= 0.0 {
                from
            } else if progress >= 1.0 {
                to
            } else {
                from.interpolate(to, progress)?
            };
        }
    }
    let channel = CompiledChannelKey::new(object_index as u32, Property::CameraProfile);
    let first_profile_track = compiled.channel_tracks(channel).first();
    let first_motion = spatial
        .camera_motions
        .as_deref()
        .and_then(|motions| motions.first());
    let initial = match (first_profile_track, first_motion) {
        (Some(track), motion)
            if motion.is_none_or(|motion| track.timing.start_time <= motion.start()) =>
        {
            let TrackValues::CameraProfile {
                from, near, far, ..
            } = track.values
            else {
                unreachable!("compiled CameraProfile track has typed endpoints")
            };
            Some((track.timing.start_time, from, near, far))
        }
        (_, Some(motion)) => {
            let (near, far) = motion.clips();
            Some((motion.start(), motion.source(), near, far))
        }
        _ => None,
    };
    // Stops reconcile the authored baseline to their endpoint. Restore the
    // earliest captured source before the first occurrence, so an initial wait
    // cannot expose a future finite-move or ambient-stop position.
    if let Some((_, profile, near, far)) = initial.filter(|(start, ..)| time < *start) {
        let camera = profile.camera(near, far)?;
        spatial.world = noon_core::SemanticWorldTransform3D::new(
            camera.position,
            camera.orientation,
            noon_core::SemanticVec3::new(1.0, 1.0, 1.0),
        )?;
        spatial.camera_projection = Some(camera.projection);
        spatial.camera_profile = Some(profile);
    }
    let mut camera_owner_start = f64::NEG_INFINITY;
    let released_ambient_start = spatial
        .camera_motions
        .as_deref()
        .and_then(|motions| camera_base_release_start(motions, time));
    for track in compiled.channel_tracks(channel) {
        let TrackValues::CameraProfile {
            from,
            to,
            near,
            far,
        } = track.values
        else {
            unreachable!("compiled CameraProfile track has typed endpoints")
        };
        // A closed final ambient interval has reconciled its endpoint into the
        // authored baseline. Earlier finite tracks cannot reclaim that released
        // channel and overwrite a subsequent ordinary camera edit.
        if released_ambient_start.is_some_and(|start| track.timing.start_time <= start) {
            continue;
        }
        if track.reconciled && time >= track.timing.start_time + track.timing.duration {
            continue;
        }
        if let Some(progress) = world_track_progress(track, time) {
            let (profile, camera) = sample_camera_profile(from, to, near, far, progress)?;
            spatial.world = noon_core::SemanticWorldTransform3D::new(
                camera.position,
                camera.orientation,
                noon_core::SemanticVec3::new(1.0, 1.0, 1.0),
            )?;
            spatial.camera_projection = Some(camera.projection);
            spatial.camera_profile = Some(profile);
            camera_owner_start = track.timing.start_time;
        }
    }
    if let Some(motions) = spatial.camera_motions.as_deref() {
        if let Some(motion) = camera_motion_at_time(motions, time) {
            if motion.start() < camera_owner_start {
                return Some(Box::new(spatial));
            }
            let profile = motion.sample(time)?;
            let (near, far) = motion.clips();
            let camera = profile.camera(near, far)?;
            spatial.world = noon_core::SemanticWorldTransform3D::new(
                camera.position,
                camera.orientation,
                noon_core::SemanticVec3::new(1.0, 1.0, 1.0),
            )?;
            spatial.camera_projection = Some(camera.projection);
            spatial.camera_profile = Some(profile);
        }
    }
    Some(Box::new(spatial))
}

fn camera_motion_at_time(
    motions: &[noon_core::CameraAngularMotion],
    time: f64,
) -> Option<noon_core::CameraAngularMotion> {
    let index = motions
        .partition_point(|motion| motion.start() <= time)
        .checked_sub(1)?;
    let motion = motions[index];
    // A later occurrence makes this closed endpoint part of immutable authored
    // history. Hold it across the intervening wait instead of reading the final
    // camera baseline. After the last closed occurrence, ordinary base writes
    // remain authoritative (including explicit orientation edits after stop).
    (index + 1 < motions.len() || motion.end().is_none_or(|end| time < end)).then_some(motion)
}

fn camera_base_release_start(motions: &[noon_core::CameraAngularMotion], time: f64) -> Option<f64> {
    motions
        .last()
        .filter(|motion| motion.end().is_some_and(|end| time >= end))
        .map(|motion| motion.start())
}

fn upper_bound_start(tracks: &[CompiledTrack], time: f64, steps: &mut usize) -> usize {
    let mut low = 0;
    let mut high = tracks.len();
    while low < high {
        *steps += 1;
        let middle = low + (high - low) / 2;
        if tracks[middle].timing.start_time <= time {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

#[allow(clippy::too_many_arguments)]
fn apply_group(
    compiled: &CompiledScene,
    frame: &mut FrameState,
    tracks: &[CompiledTrack],
    group: &TrackGroup,
    time: f64,
    base_transform: Transform2D,
    base_style: Style,
    path_motion_plans: &BTreeMap<noon_core::TrackId, Arc<noon_geometry::PathProportionPlan>>,
) -> bool {
    let object_index = group.channel.object_index as usize;
    apply_group_to_row(
        compiled,
        frame_row_mut(frame, object_index),
        tracks,
        group,
        time,
        base_transform,
        base_style,
        path_motion_plans,
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_group_to_row(
    compiled: &CompiledScene,
    mut row: FrameRowMut<'_>,
    tracks: &[CompiledTrack],
    group: &TrackGroup,
    time: f64,
    base_transform: Transform2D,
    base_style: Style,
    path_motion_plans: &BTreeMap<noon_core::TrackId, Arc<noon_geometry::PathProportionPlan>>,
) -> bool {
    if group.channel.property.is_effect() {
        let Some(attachment) = group.channel.attachment() else {
            return false;
        };
        let Some(stack) = row.effects.as_mut() else {
            return false;
        };
        let Some(mut current) = stack.get(attachment) else {
            return false;
        };
        let base = compiled.objects()[group.channel.object_index as usize]
            .effects
            .as_ref()
            .and_then(|stack| stack.get(attachment));
        let changed = apply_effect_channel(base.as_ref(), &mut current, tracks, group, time);
        if changed {
            Arc::make_mut(stack).replace(current);
        }
        return changed;
    }
    if matches!(
        group.channel.property,
        Property::WorldTransform | Property::CameraProfile
    ) {
        let row_spatial = row.spatial.as_ref();
        let motions = row_spatial.and_then(|spatial| spatial.camera_motions.as_deref());
        let motion = motions.and_then(|motions| camera_motion_at_time(motions, time));
        if group.channel.property == Property::CameraProfile {
            let track_owner_start = tracks[..group.cursor]
                .iter()
                .rev()
                .find_map(|track| {
                    world_track_progress(track, time).map(|_| track.timing.start_time)
                })
                .unwrap_or(f64::NEG_INFINITY);
            let sample =
                if let Some(motion) = motion.filter(|motion| motion.start() >= track_owner_start) {
                    motion.sample(time).map(|profile| {
                        let (near, far) = motion.clips();
                        (profile, near, far)
                    })
                } else if motions
                    .and_then(|motions| camera_base_release_start(motions, time))
                    .is_some_and(|start| start >= track_owner_start)
                {
                    // Publish the reconciled baseline at release, even if this
                    // frame crosses the boundary without landing on the stop time.
                    compiled.objects()[group.channel.object_index as usize]
                        .spatial
                        .as_deref()
                        .and_then(|spatial| {
                            match (spatial.camera_profile, spatial.camera_projection) {
                                (
                                    Some(profile),
                                    Some(noon_core::SemanticProjection3D::Perspective {
                                        near,
                                        far,
                                        ..
                                    }),
                                ) => Some((profile, near, far)),
                                _ => None,
                            }
                        })
                } else {
                    None
                };
            if let Some((profile, near, far)) = sample {
                let Some(camera) = profile.camera(near, far) else {
                    return false;
                };
                return apply_evaluated_value(
                    &mut row,
                    Property::CameraProfile,
                    EvaluatedValue::CameraProfile { profile, camera },
                    false,
                );
            }
        }
    }
    if group.cursor == 0 {
        // Completion can replace authored geometry with the latest endpoint.
        // Coupled geometry tracks retain their source snapshot so an earlier
        // wait must recover it, just as affine channels recover their first `from`.
        if let Some(first) = tracks.first() {
            if group.channel.property == Property::StrokeFlow && first.reconciled {
                let TrackValues::StrokeFlow { from, .. } = first.values else {
                    unreachable!("stroke flow channel has checked endpoints")
                };
                return apply_evaluated_value(
                    &mut row,
                    Property::StrokeFlow,
                    EvaluatedValue::StrokeFlow(from),
                    false,
                );
            }
            if group.channel.property == Property::Emission && first.reconciled {
                let TrackValues::Emission { from, .. } = first.values else {
                    unreachable!("material channel has checked endpoints")
                };
                return apply_evaluated_value(
                    &mut row,
                    Property::Emission,
                    EvaluatedValue::Emission(from),
                    false,
                );
            }
            if group.channel.property == Property::Fill && first.reconciled {
                if let TrackValues::Paint { transition } = &first.values {
                    return apply_paint_track(&mut row, transition, 0.0);
                }
                if let TrackValues::Color { from, .. } = first.values {
                    return apply_evaluated_value(
                        &mut row,
                        Property::Fill,
                        EvaluatedValue::Color(from),
                        false,
                    );
                }
            }
            if group.channel.property == Property::Transform {
                return apply_transform_track(&mut row, first, 0.0);
            }
            if group.channel.property == Property::Morph
                && matches!(first.values, TrackValues::PreparedMorph { .. })
            {
                return apply_prestart_morph_track(&mut row, first);
            }
        }
        return false;
    }
    if group.channel.property == Property::ZIndex {
        let TrackValues::ZIndex { to, .. } = &tracks[group.cursor - 1].values else {
            unreachable!("priority channel must contain exact priority values");
        };
        let value = if group.cursor == tracks.len() && tracks[group.cursor - 1].reconciled {
            compiled.objects()[group.channel.object_index as usize].base_z_index
        } else {
            *to
        };
        let changed = *row.z_index != value;
        *row.z_index = value;
        return changed;
    }
    if group.channel.property == Property::Presence {
        let track = &tracks[group.cursor - 1];
        let TrackValues::Bool { to, .. } = &track.values else {
            unreachable!("compiled Presence track must contain bool values");
        };
        let changed = *row.presence != *to;
        *row.presence = *to;
        return changed;
    }

    if matches!(
        group.channel.property,
        Property::WorldTransform | Property::CameraProfile | Property::Emission
    ) {
        let latest = &tracks[group.cursor - 1];
        // A historical material endpoint owns gaps before later tracks, just as
        // ordinary affine/paint channels do. Only the final track releases base.
        if latest.reconciled
            && time >= latest.timing.start_time + latest.timing.duration
            && (group.channel.property != Property::Emission || group.cursor == tracks.len())
        {
            if group.channel.property == Property::Emission {
                return apply_evaluated_value(
                    &mut row,
                    Property::Emission,
                    EvaluatedValue::Emission(base_style.emission),
                    false,
                );
            }
            return false;
        }
        let selected = tracks[..group.cursor]
            .iter()
            .rev()
            .find_map(|track| world_track_progress(track, time).map(|progress| (track, progress)));
        let Some((track, progress)) = selected else {
            return false;
        };
        if group.channel.property == Property::Emission {
            let TrackValues::Emission { from, to } = &track.values else {
                unreachable!("validated material channel carries checked endpoints")
            };
            return apply_evaluated_value(
                &mut row,
                Property::Emission,
                EvaluatedValue::Emission(
                    from.interpolate(*to, progress)
                        .expect("finite authored progress"),
                ),
                false,
            );
        }
        if group.channel.property == Property::CameraProfile {
            let TrackValues::CameraProfile {
                from,
                to,
                near,
                far,
            } = &track.values
            else {
                unreachable!("validated CameraProfile track has profile endpoints");
            };
            let Some((profile, camera)) = sample_camera_profile(*from, *to, *near, *far, progress)
            else {
                return false;
            };
            return apply_evaluated_value(
                &mut row,
                Property::CameraProfile,
                EvaluatedValue::CameraProfile { profile, camera },
                false,
            );
        }
        let TrackValues::WorldTransform { from, to } = &track.values else {
            unreachable!("validated WorldTransform track has world endpoints");
        };
        let Some(from) = from.world() else {
            return false;
        };
        let Some(to) = to.world() else {
            return false;
        };
        let value = if progress <= 0.0 {
            from
        } else if progress >= 1.0 {
            to
        } else if let Some(value) = from.interpolate(to, progress) {
            value
        } else {
            return false;
        };
        return apply_evaluated_value(
            &mut row,
            Property::WorldTransform,
            EvaluatedValue::WorldTransform(value),
            false,
        );
    }

    let selected = if group.mapped {
        tracks[..group.cursor]
            .iter()
            .rev()
            .find_map(|track| mapped_track_progress(track, time).map(|progress| (track, progress)))
    } else {
        let track = &tracks[group.cursor - 1];
        Some((track, track_progress(track, time)))
    };
    let Some((track, progress)) = selected else {
        if group.channel.property == Property::StrokeFlow {
            if let Some(TrackValues::StrokeFlow { from, .. }) =
                tracks.first().map(|first| &first.values)
            {
                return apply_evaluated_value(
                    &mut row,
                    Property::StrokeFlow,
                    EvaluatedValue::StrokeFlow(*from),
                    false,
                );
            }
        }
        // A parent composition can start before its first mapped morph does.
        // Keep its source geometry just as we do before an unmapped track.
        if let Some(first) = tracks.first().filter(|track| {
            group.channel.property == Property::Morph
                && matches!(track.values, TrackValues::PreparedMorph { .. })
        }) {
            return apply_prestart_morph_track(&mut row, first);
        }
        return false;
    };
    let preserve_render_frame =
        matches!(
            group.channel.property,
            Property::Position | Property::Rotation | Property::Scale
        ) && prepared_morph_owns_render_frame(compiled, group.channel.object_index, time);
    // Authored base contains the latest completed endpoint, not the endpoint
    // of every historical track. Earlier tracks must keep their own target
    // through replay gaps until the next track on this channel starts.
    if tracks.last().is_some_and(|last| last.id == track.id)
        && track.reconciled
        && time >= track.timing.start_time + track.timing.duration
    {
        if group.channel.property == Property::Fill {
            let gradient = &compiled.objects()[group.channel.object_index as usize].fill_paint;
            let changed = row.style.fill != base_style.fill || *row.fill_paint != *gradient;
            row.style.fill = base_style.fill;
            *row.fill_paint = gradient.clone();
            return changed;
        }
        if group.channel.property == Property::Morph
            && matches!(track.values, TrackValues::PreparedMorph { .. })
        {
            let changed = *row.morph != 0.0
                || row.render_geometry.is_some()
                || row.render_transform.is_some();
            *row.morph = 0.0;
            *row.render_geometry = None;
            *row.render_transform = None;
            return changed;
        }
        let base = match group.channel.property {
            Property::Position => Some(EvaluatedValue::Vec2(base_transform.translation)),
            Property::Rotation => Some(EvaluatedValue::Scalar(base_transform.rotation)),
            Property::Scale => Some(EvaluatedValue::Vec2(base_transform.scale)),
            Property::Fill => Some(EvaluatedValue::Color(base_style.fill)),
            Property::Stroke => Some(EvaluatedValue::Color(base_style.stroke)),
            Property::StrokeWidth => Some(EvaluatedValue::Scalar(base_style.stroke_width)),
            Property::Emission => Some(EvaluatedValue::Emission(base_style.emission)),
            Property::StrokeFlow => Some(EvaluatedValue::StrokeFlow(base_style.stroke_flow)),
            Property::Opacity => Some(EvaluatedValue::Scalar(base_style.opacity)),
            Property::Appearance | Property::Reveal => Some(EvaluatedValue::Scalar(1.0)),
            Property::Morph => Some(EvaluatedValue::Scalar(0.0)),
            Property::WorldTransform => row
                .spatial
                .as_ref()
                .map(|spatial| EvaluatedValue::WorldTransform(spatial.world)),
            Property::CameraProfile => row.spatial.as_ref().and_then(|spatial| {
                let profile = spatial.camera_profile?;
                let noon_core::SemanticProjection3D::Perspective { near, far, .. } =
                    spatial.camera_projection?
                else {
                    return None;
                };
                Some(EvaluatedValue::CameraProfile {
                    profile,
                    camera: profile.camera(near, far)?,
                })
            }),
            Property::EffectColor
            | Property::EffectRadius
            | Property::EffectIntensity
            | Property::EffectThreshold
            | Property::EffectOffset
            | Property::EffectProgress
            | Property::EffectSoftness
            | Property::EffectSize
            | Property::EffectShader(_)
            | Property::EffectSeed
            | Property::Presence
            | Property::ZIndex
            | Property::Transform => None,
        };
        return base.is_some_and(|value| {
            apply_evaluated_value(
                &mut row,
                group.channel.property,
                value,
                preserve_render_frame,
            )
        });
    }

    if let TrackValues::Paint { transition } = &track.values {
        let progress =
            world_track_progress(track, time).expect("selected continuous paint track is active");
        // Admission excludes overshooting leaf rates. As with glow, remove only
        // endpoint roundoff from otherwise bounded polynomial rate functions.
        return apply_paint_track(&mut row, transition, progress.clamp(0.0, 1.0));
    }
    if group.channel.property == Property::Transform {
        return apply_transform_track(&mut row, track, progress);
    }
    if group.channel.property == Property::Morph
        && matches!(track.values, TrackValues::PreparedMorph { .. })
    {
        return apply_prepared_morph_track(&mut row, track, progress);
    }
    let value = interpolate(
        track,
        progress,
        path_motion_plans.get(&track.id).map(AsRef::as_ref),
    );
    apply_evaluated_value(
        &mut row,
        group.channel.property,
        value,
        preserve_render_frame,
    )
}

fn apply_evaluated_value(
    row: &mut FrameRowMut<'_>,
    property: Property,
    value: EvaluatedValue,
    preserve_render_frame: bool,
) -> bool {
    match (property, value) {
        (Property::Appearance, EvaluatedValue::Scalar(value)) => {
            let value = value.clamp(0.0, 1.0);
            let changed = *row.appearance != value;
            *row.appearance = value;
            changed
        }
        (Property::Reveal, EvaluatedValue::Scalar(value)) => {
            let value = value.clamp(0.0, 1.0);
            let changed = *row.reveal != value;
            *row.reveal = value;
            changed
        }
        (Property::Morph, EvaluatedValue::Scalar(value)) => {
            let value = value.clamp(0.0, 1.0);
            let changed = *row.morph != value;
            *row.morph = value;
            changed
        }
        (Property::Position, EvaluatedValue::Vec2(value)) => {
            let render_changed = !preserve_render_frame
                && release_render_transform(
                    row.render_geometry,
                    row.render_transform,
                    *row.transform,
                );
            let changed = row.transform.translation != value;
            row.transform.translation = value;
            changed || render_changed
        }
        (Property::Rotation, EvaluatedValue::Scalar(value)) => {
            let render_changed = !preserve_render_frame
                && release_render_transform(
                    row.render_geometry,
                    row.render_transform,
                    *row.transform,
                );
            let changed = row.transform.rotation != value;
            row.transform.rotation = value;
            changed || render_changed
        }
        (Property::Scale, EvaluatedValue::Vec2(value)) => {
            let render_changed = !preserve_render_frame
                && release_render_transform(
                    row.render_geometry,
                    row.render_transform,
                    *row.transform,
                );
            let changed = row.transform.scale != value;
            row.transform.scale = value;
            changed || render_changed
        }
        (Property::Fill, EvaluatedValue::Color(value)) => {
            let changed = row.style.fill != value || row.fill_paint.is_some();
            *row.fill_paint = None;
            row.style.fill = value;
            changed
        }
        (Property::Stroke, EvaluatedValue::Color(value)) => {
            let changed = row.style.stroke != value;
            row.style.stroke = value;
            changed
        }
        (Property::StrokeWidth, EvaluatedValue::Scalar(value)) => {
            let changed = row.style.stroke_width != value;
            row.style.stroke_width = value;
            changed
        }
        (Property::StrokeFlow, EvaluatedValue::StrokeFlow(value)) => {
            let changed = row.style.stroke_flow != value;
            row.style.stroke_flow = value;
            changed
        }
        (Property::Emission, EvaluatedValue::Emission(value)) => {
            let changed = row.style.emission != value;
            row.style.emission = value;
            changed
        }
        (Property::Opacity, EvaluatedValue::Scalar(value)) => {
            let changed = row.style.opacity != value;
            row.style.opacity = value;
            changed
        }
        (Property::WorldTransform, EvaluatedValue::WorldTransform(value)) => {
            let spatial = row
                .spatial
                .as_mut()
                .expect("validated WorldTransform track has spatial state");
            let changed = spatial.world != value;
            spatial.world = value;
            spatial.camera_profile = None;
            changed
        }
        (Property::CameraProfile, EvaluatedValue::CameraProfile { profile, camera }) => {
            let spatial = row
                .spatial
                .as_mut()
                .expect("validated CameraProfile track has camera state");
            let world = noon_core::SemanticWorldTransform3D::new(
                camera.position,
                camera.orientation,
                noon_core::SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .expect("profile camera sample was validated");
            let changed = spatial.camera_profile != Some(profile)
                || spatial.world != world
                || spatial.camera_projection != Some(camera.projection);
            spatial.camera_profile = Some(profile);
            spatial.world = world;
            spatial.camera_projection = Some(camera.projection);
            changed
        }
        _ => unreachable!("compiled track value type must match its property"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EvaluatedValue {
    StrokeFlow(Option<noon_core::StrokeFlow>),
    Emission(noon_core::Emission),
    Scalar(f32),
    Vec2(Vec2),
    Color(Option<Color>),
    WorldTransform(noon_core::SemanticWorldTransform3D),
    CameraProfile {
        profile: noon_core::ManimCamera3DProfile,
        camera: noon_core::SemanticCamera3D,
    },
}

fn apply_paint_track(
    row: &mut FrameRowMut<'_>,
    transition: &noon_core::PaintTransition,
    progress: f64,
) -> bool {
    let (paint, opacity) = transition
        .sample(progress)
        .expect("validated continuous fill sample");
    let (fill, field) = match paint {
        Some(noon_core::SemanticPaint::Solid(mut color)) => {
            color.alpha = (f64::from(color.alpha) * opacity) as f32;
            (Some(color), None)
        }
        Some(
            paint @ (noon_core::SemanticPaint::LinearGradient(_)
            | noon_core::SemanticPaint::RadialGradient(_)
            | noon_core::SemanticPaint::Noise(_)
            | noon_core::SemanticPaint::Hatch(_)
            | noon_core::SemanticPaint::Image(_)),
        ) => (
            Some(Color::rgba(1.0, 1.0, 1.0, opacity as f32)),
            Some(std::sync::Arc::new(paint)),
        ),
        None => (None, None),
    };
    let changed = row.style.fill != fill || *row.fill_paint != field;
    row.style.fill = fill;
    *row.fill_paint = field;
    changed
}

// A prepared morph owns its fixed rendering frame alongside ordinary semantic
// affine channels. Preserve that frame during their evaluation instead of rebuilding
// both paths only to reinstall the same compiled resource in the final Morph channel.
fn prepared_morph_owns_render_frame(
    compiled: &CompiledScene,
    object_index: u32,
    time: f64,
) -> bool {
    let tracks = compiled.channel_tracks(CompiledChannelKey::new(object_index, Property::Morph));
    let cursor = tracks.partition_point(|track| track.timing.start_time <= time);
    cursor.checked_sub(1).is_some_and(|index| {
        let track = &tracks[index];
        matches!(track.values, TrackValues::PreparedMorph { .. })
            && !(cursor == tracks.len()
                && track.reconciled
                && time >= track.timing.start_time + track.timing.duration)
            && mapped_track_progress(track, time).is_some()
    })
}

fn apply_prepared_morph_track(
    row: &mut FrameRowMut<'_>,
    track: &CompiledTrack,
    progress: f32,
) -> bool {
    let plan = track
        .transform_geometry_plan
        .as_ref()
        .expect("prepared Morph track must carry compiled endpoint geometry");
    apply_prepared_morph_values(row, &track.values, plan, progress)
        .expect("prepared Morph track must contain matching scalar endpoints and path plan")
}

fn apply_prestart_morph_track(row: &mut FrameRowMut<'_>, track: &CompiledTrack) -> bool {
    let TrackValues::PreparedMorph { from, .. } = track.values else {
        unreachable!("prepared Morph track has scalar endpoints");
    };
    let Some(TransformGeometryPlan::Paired {
        geometry,
        prestart_geometry,
        ..
    }) = track.transform_geometry_plan.as_ref()
    else {
        unreachable!("prepared Morph track has endpoint geometry");
    };
    let morph = from.clamp(0.0, 1.0);
    let changed = *row.morph != morph || row.render_transform.is_some();
    *row.morph = morph;
    *row.render_transform = None;
    changed
        | set_optional_geometry_if_changed(
            row.render_geometry,
            Some(prestart_geometry.as_ref().unwrap_or(geometry)),
            true,
        )
}

fn apply_prepared_morph_values(
    row: &mut FrameRowMut<'_>,
    values: &TrackValues,
    plan: &TransformGeometryPlan,
    progress: f32,
) -> Option<bool> {
    let TrackValues::PreparedMorph { from, to, .. } = values else {
        return None;
    };
    let TransformGeometryPlan::Paired {
        geometry,
        render_frame,
        ..
    } = plan
    else {
        return None;
    };
    let morph = lerp(*from, *to, progress).clamp(0.0, 1.0);
    let render_transform = render_frame.map(|frame| frame.sample(morph));
    let mut changed = *row.morph != morph || *row.render_transform != render_transform;
    *row.morph = morph;
    *row.render_transform = render_transform;
    changed |= set_optional_geometry_if_changed(row.render_geometry, Some(geometry), true);
    Some(changed)
}

fn apply_effect_channel(
    base: Option<&noon_compile::CompiledEffect>,
    effect: &mut noon_compile::CompiledEffect,
    tracks: &[CompiledTrack],
    group: &TrackGroup,
    time: f64,
) -> bool {
    let selected = if group.cursor == 0 {
        tracks.first().map(|track| (track, 0.0))
    } else {
        tracks[..group.cursor]
            .iter()
            .rev()
            .find_map(|track| glow_track_progress(track, time).map(|alpha| (track, alpha)))
    };
    let (track, alpha, restore_base) = match selected {
        Some((track, alpha)) => (track, alpha, false),
        None => {
            // A returning parent can move every mapped driver back before its
            // child start. Rebuild this parameter from base, as a fresh seek
            // would, while retaining independently driven glow parameters.
            let Some(track) = tracks.first() else {
                return false;
            };
            (track, 0.0, true)
        }
    };
    let TrackValues::Effect {
        attachment,
        from,
        to,
        ..
    } = track.values
    else {
        unreachable!("validated glow channel");
    };
    if effect.attachment != attachment {
        return false; // an old generation can never control a replacement
    }
    let current = &*effect;
    let patch = if restore_base
        || (tracks.last().is_some_and(|last| last.id == track.id)
            && track.reconciled
            && time >= track.timing.start_time + track.timing.duration)
    {
        let Some(base) = base.filter(|base| base.attachment == attachment) else {
            return false;
        };
        noon_core::EffectTrackValue::from_definition(track.property, &base.definition)
            .expect("validated effect channel")
            .update(&base.definition)
            .expect("validated base effect field")
    } else {
        from.sample(to, alpha, &current.definition)
            .expect("validated glow endpoints and normalized timing")
    };
    let next = patch
        .apply_to(current.definition.clone())
        .expect("validated single-channel glow update");
    if current.definition == next {
        return false;
    }
    effect.definition = next;
    true
}

fn apply_transform_track(row: &mut FrameRowMut<'_>, track: &CompiledTrack, progress: f32) -> bool {
    let TrackValues::Object { from, to } = &track.values else {
        unreachable!("compiled Transform track must contain object snapshots");
    };
    let plan = track
        .transform_geometry_plan
        .as_ref()
        .expect("compiled Transform track must carry a geometry plan");
    let next_transform = if matches!(plan, TransformGeometryPlan::PointwiseRotation) {
        interpolate_pointwise_rotation_transform(from.transform, to.transform, progress)
    } else {
        interpolate_transform(from.transform, to.transform, progress)
    };
    let next_style = interpolate_style(from.style, to.style, progress);
    let fixed_endpoint = matches!(
        plan,
        TransformGeometryPlan::Paired {
            render_frame: Some(_),
            ..
        }
    ) && (progress <= 0.0 || progress >= 1.0);
    let next_morph = if !fixed_endpoint && matches!(plan, TransformGeometryPlan::Paired { .. }) {
        progress
    } else {
        0.0
    };
    let owned_render_geometry = match plan {
        TransformGeometryPlan::Paired {
            geometry: prepared,
            render_frame: None,
            ..
        } if from.style.stroke_width_mode == StrokeWidthMode::ScreenSpace
            && to.style.stroke_width_mode == StrokeWidthMode::ScreenSpace =>
        {
            screen_space_path_pair_relative_to_current(prepared, from, to, next_transform)
                .map(Arc::new)
        }
        _ => None,
    };
    let mut next_render_geometry = if let Some(geometry) = owned_render_geometry.as_ref() {
        Some(geometry)
    } else {
        match plan {
            TransformGeometryPlan::Paired { geometry, .. } => Some(geometry),
            _ => None,
        }
    };

    if fixed_endpoint {
        next_render_geometry = None;
    }
    let next_render_transform = match plan {
        TransformGeometryPlan::Paired { render_frame, .. } if !fixed_endpoint => {
            render_frame.map(|frame| frame.sample(progress))
        }
        _ => None,
    };
    let transform_changed = *row.render_transform != next_render_transform;
    *row.render_transform = next_render_transform;

    let Some(geometry) = row.content.geometry_mut() else {
        unreachable!("compiler rejects geometry-only Transform tracks on text content");
    };
    let mut changed =
        transform_changed | apply_transform_geometry(geometry, plan, from, to, progress);
    if *row.transform != next_transform {
        *row.transform = next_transform;
        changed = true;
    }
    if *row.style != next_style {
        *row.style = next_style;
        changed = true;
    }
    if *row.morph != next_morph {
        *row.morph = next_morph;
        changed = true;
    }
    changed |= set_optional_geometry_if_changed(
        row.render_geometry,
        next_render_geometry,
        owned_render_geometry.is_none(),
    );
    changed
}

// Independent affine drivers take ownership in semantic coordinates. The common
// morph-only lane never enters this conversion, so its compiled pair stays shared.
fn release_render_transform(
    geometry: &mut Option<Arc<GeometryRef>>,
    render_transform: &mut Option<Transform2D>,
    semantic_transform: Transform2D,
) -> bool {
    let Some(render) = *render_transform else {
        return false;
    };
    let Some(GeometryRef::VectorPath(source)) = geometry.as_deref() else {
        return false;
    };
    let Some(target) = source.morph_target() else {
        return false;
    };
    let source = path_relative_to_current(source, render, semantic_transform)
        .expect("fixed morph plan guarantees invertible semantic scale until driver takeover");
    let target = path_relative_to_current(target, render, semantic_transform)
        .expect("fixed morph plan guarantees invertible semantic scale until driver takeover");
    *geometry = Some(Arc::new(GeometryRef::path(
        source.with_morph_target(target),
    )));
    *render_transform = None;
    true
}

fn screen_space_path_pair_relative_to_current(
    prepared: &GeometryRef,
    from: &TransformTrackEndpoint,
    to: &TransformTrackEndpoint,
    current: Transform2D,
) -> Option<GeometryRef> {
    let GeometryRef::VectorPath(source) = prepared else {
        return None;
    };
    let target = source.morph_target()?;
    let source = path_relative_to_current(source, from.transform, current)?;
    let target = path_relative_to_current(target, to.transform, current)?;
    Some(GeometryRef::path(source.with_morph_target(target)))
}

fn path_relative_to_current(
    path: &VectorPath,
    endpoint: Transform2D,
    current: Transform2D,
) -> Option<VectorPath> {
    let mut transformed = VectorPath::new();
    for command in path.commands() {
        transformed = match *command {
            PathCommand::MoveTo { to } => {
                transformed.move_to(point_relative_to_current(to, endpoint, current)?)
            }
            PathCommand::LineTo { to } => {
                transformed.line_to(point_relative_to_current(to, endpoint, current)?)
            }
            PathCommand::QuadraticTo { control, to } => transformed.quadratic_to(
                point_relative_to_current(control, endpoint, current)?,
                point_relative_to_current(to, endpoint, current)?,
            ),
            PathCommand::CubicTo {
                control1,
                control2,
                to,
            } => transformed.cubic_to(
                point_relative_to_current(control1, endpoint, current)?,
                point_relative_to_current(control2, endpoint, current)?,
                point_relative_to_current(to, endpoint, current)?,
            ),
            PathCommand::Close => transformed.close(),
        };
    }
    Some(transformed)
}

fn point_relative_to_current(
    point: Vec2,
    endpoint: Transform2D,
    current: Transform2D,
) -> Option<Vec2> {
    const MIN_SCALE: f32 = 1.0e-7;
    if !current.scale.x.is_finite()
        || !current.scale.y.is_finite()
        || current.scale.x.abs() <= MIN_SCALE
        || current.scale.y.abs() <= MIN_SCALE
    {
        return None;
    }
    let world = endpoint.transform_point(point);
    let relative = (world - current.translation).rotate(-current.rotation);
    let result = Vec2::new(relative.x / current.scale.x, relative.y / current.scale.y);
    (result.x.is_finite() && result.y.is_finite()).then_some(result)
}

fn apply_transform_geometry(
    current: &mut GeometryRef,
    plan: &TransformGeometryPlan,
    from: &TransformTrackEndpoint,
    to: &TransformTrackEndpoint,
    progress: f32,
) -> bool {
    match plan {
        TransformGeometryPlan::Static | TransformGeometryPlan::PointwiseRotation => {
            set_geometry_if_changed(current, &from.geometry)
        }
        TransformGeometryPlan::Circle {
            from_radius,
            to_radius,
        } => {
            let next = lerp(*from_radius, *to_radius, progress);
            match current {
                GeometryRef::Circle { radius } if *radius == next => false,
                GeometryRef::Circle { radius } => {
                    *radius = next;
                    true
                }
                _ => {
                    *current = GeometryRef::circle(next);
                    true
                }
            }
        }
        TransformGeometryPlan::Rectangle { from_size, to_size } => {
            let next = interpolate_vec2(*from_size, *to_size, progress);
            match current {
                GeometryRef::Rectangle { size } if *size == next => false,
                GeometryRef::Rectangle { size } => {
                    *size = next;
                    true
                }
                _ => {
                    *current = GeometryRef::rectangle(next.x, next.y);
                    true
                }
            }
        }
        TransformGeometryPlan::Line {
            from_start,
            from_end,
            to_start,
            to_end,
        } => {
            let next_start = interpolate_vec2(*from_start, *to_start, progress);
            let next_end = interpolate_vec2(*from_end, *to_end, progress);
            match current {
                GeometryRef::Line { start, end } if *start == next_start && *end == next_end => {
                    false
                }
                GeometryRef::Line { start, end } => {
                    *start = next_start;
                    *end = next_end;
                    true
                }
                _ => {
                    *current = GeometryRef::line(next_start, next_end);
                    true
                }
            }
        }
        TransformGeometryPlan::Paired { .. } => {
            let semantic_geometry = if progress >= 1.0 {
                &to.geometry
            } else {
                &from.geometry
            };
            set_geometry_if_changed(current, semantic_geometry)
        }
    }
}

fn interpolate_vec2(from: Vec2, to: Vec2, progress: f32) -> Vec2 {
    Vec2::new(lerp(from.x, to.x, progress), lerp(from.y, to.y, progress))
}

fn set_geometry_if_changed(current: &mut GeometryRef, next: &GeometryRef) -> bool {
    if current == next {
        return false;
    }
    current.clone_from(next);
    true
}

// Compiled resources must recover their registered identity after a temporary
// affine-driver conversion, even when the owned points happen to be identical.
// Only dynamically rebuilt, unregistered geometry may retain a content-equal Arc.
fn set_optional_geometry_if_changed(
    current: &mut Option<Arc<GeometryRef>>,
    next: Option<&Arc<GeometryRef>>,
    require_shared_identity: bool,
) -> bool {
    match next {
        Some(next)
            if current.as_ref().is_some_and(|current| {
                Arc::ptr_eq(current, next)
                    || (!require_shared_identity && current.as_ref() == next.as_ref())
            }) =>
        {
            false
        }
        Some(next) => {
            if let Some(current) = current.as_mut() {
                current.clone_from(next);
            } else {
                *current = Some(next.clone());
            }
            true
        }
        None if current.is_some() => {
            *current = None;
            true
        }
        None => false,
    }
}

fn interpolate_pointwise_rotation_transform(
    from: Transform2D,
    to: Transform2D,
    progress: f32,
) -> Transform2D {
    if progress <= 0.0 {
        return from;
    }
    if progress >= 1.0 {
        return to;
    }
    debug_assert_eq!(from.scale, to.scale);
    let inverse = 1.0 - progress;
    let cosine = inverse * from.rotation.cos() + progress * to.rotation.cos();
    let sine = inverse * from.rotation.sin() + progress * to.rotation.sin();
    let magnitude = cosine.hypot(sine);
    Transform2D {
        translation: interpolate_vec2(from.translation, to.translation, progress),
        rotation: sine.atan2(cosine),
        scale: Vec2::new(from.scale.x * magnitude, from.scale.y * magnitude),
    }
}

fn interpolate_transform(from: Transform2D, to: Transform2D, progress: f32) -> Transform2D {
    Transform2D {
        translation: Vec2::new(
            lerp(from.translation.x, to.translation.x, progress),
            lerp(from.translation.y, to.translation.y, progress),
        ),
        rotation: lerp(from.rotation, to.rotation, progress),
        scale: Vec2::new(
            lerp(from.scale.x, to.scale.x, progress),
            lerp(from.scale.y, to.scale.y, progress),
        ),
    }
}

fn interpolate_style(from: Style, to: Style, progress: f32) -> Style {
    Style {
        fill: interpolate_optional_color(from.fill, to.fill, progress),
        stroke: interpolate_optional_color(from.stroke, to.stroke, progress),
        stroke_width: lerp(from.stroke_width, to.stroke_width, progress),
        background_stroke: interpolate_optional_color(
            from.background_stroke,
            to.background_stroke,
            progress,
        ),
        background_stroke_width: lerp(
            from.background_stroke_width,
            to.background_stroke_width,
            progress,
        ),
        stroke_width_mode: if progress >= 1.0 {
            to.stroke_width_mode
        } else {
            from.stroke_width_mode
        },
        stroke_join: if progress >= 1.0 {
            to.stroke_join
        } else {
            from.stroke_join
        },
        stroke_cap: if progress >= 1.0 {
            to.stroke_cap
        } else {
            from.stroke_cap
        },
        sketch_stroke: if progress >= 1.0 {
            to.sketch_stroke
        } else {
            from.sketch_stroke
        },
        stroke_flow: interpolate_stroke_flow(from.stroke_flow, to.stroke_flow, progress),
        opacity: lerp(from.opacity, to.opacity, progress),
        emission: from
            .emission
            .interpolate(to.emission, f64::from(progress))
            .expect("finite style interpolation"),
    }
}

fn interpolate_stroke_flow(
    from: Option<noon_core::StrokeFlow>,
    to: Option<noon_core::StrokeFlow>,
    progress: f32,
) -> Option<noon_core::StrokeFlow> {
    match (from, to) {
        (Some(source), Some(target)) => Some(source.interpolate(target, progress)),
        (_, target) if progress >= 1.0 => target,
        (source, _) => source,
    }
}

fn interpolate_optional_color(
    from: Option<Color>,
    to: Option<Color>,
    progress: f32,
) -> Option<Color> {
    if progress <= 0.0 {
        return from;
    }
    if progress >= 1.0 {
        return to;
    }
    match (from, to) {
        (None, None) => None,
        (Some(from), Some(to)) => Some(interpolate_color(from, to, progress)),
        (None, Some(to)) => Some(interpolate_color(
            Color::rgba(to.red, to.green, to.blue, 0.0),
            to,
            progress,
        )),
        (Some(from), None) => Some(interpolate_color(
            from,
            Color::rgba(from.red, from.green, from.blue, 0.0),
            progress,
        )),
    }
}

fn interpolate_color(from: Color, to: Color, progress: f32) -> Color {
    Color::rgba(
        lerp(from.red, to.red, progress),
        lerp(from.green, to.green, progress),
        lerp(from.blue, to.blue, progress),
        lerp(from.alpha, to.alpha, progress),
    )
}

fn track_progress(track: &CompiledTrack, time: f64) -> f32 {
    if track.timing.is_instant() {
        return 1.0;
    }
    let raw = ((time - track.timing.start_time) / track.timing.duration).clamp(0.0, 1.0) as f32;
    track.timing.evaluate_progress(raw)
}

fn mapped_track_progress(track: &CompiledTrack, time: f64) -> Option<f32> {
    mapped_continuous_progress(track.timing, &track.time_map, time)
}

fn world_track_progress(track: &CompiledTrack, time: f64) -> Option<f64> {
    if time < track.timing.start_time {
        return None;
    }
    if track.timing.is_instant() {
        return Some(1.0);
    }
    if track.time_map.is_identity() {
        let raw = ((time - track.timing.start_time) / track.timing.duration).clamp(0.0, 1.0);
        return Some(track.timing.evaluate_progress_f64(raw));
    }
    mapped_continuous_progress_f64(track.timing, &track.time_map, time)
}

fn glow_track_progress(track: &CompiledTrack, time: f64) -> Option<f64> {
    let progress = if matches!(
        track.values,
        TrackValues::Effect {
            end_behavior: noon_core::EffectTrackEndBehavior::RestoreSource,
            ..
        }
    ) {
        let raw = mapped_continuous_raw_progress_f64(track.timing, &track.time_map, time)?;
        if raw >= 1.0 {
            track.values.terminal_progress_f64(track.timing)
        } else {
            track.timing.evaluate_progress_f64(raw)
        }
    } else {
        world_track_progress(track, time)?
    };
    // Admission rejects genuinely overshooting leaf rates. Bounded polynomial
    // rates can still exceed an endpoint by a few f64 rounding bits.
    Some(progress.clamp(0.0, 1.0))
}

fn sample_camera_profile(
    from: noon_core::ManimCamera3DProfile,
    to: noon_core::ManimCamera3DProfile,
    near: f64,
    far: f64,
    progress: f64,
) -> Option<(noon_core::ManimCamera3DProfile, noon_core::SemanticCamera3D)> {
    let profile = noon_core::ManimCamera3DProfile::interpolate(from, to, progress)?;
    Some((profile, profile.camera(near, far)?))
}

fn interpolate(
    track: &CompiledTrack,
    progress: f32,
    path_plan: Option<&noon_geometry::PathProportionPlan>,
) -> EvaluatedValue {
    interpolate_track_values_with_path_plan(&track.values, progress, path_plan)
        .expect("compiled continuous track carries an interpolable value kind")
}

fn interpolate_track_values(values: &TrackValues, progress: f32) -> Option<EvaluatedValue> {
    interpolate_track_values_with_path_plan(values, progress, None)
}

fn interpolate_track_values_with_path_plan(
    values: &TrackValues,
    progress: f32,
    path_plan: Option<&noon_geometry::PathProportionPlan>,
) -> Option<EvaluatedValue> {
    match values {
        TrackValues::StrokeFlow { from, to } => Some(EvaluatedValue::StrokeFlow(
            interpolate_stroke_flow(*from, *to, progress),
        )),
        TrackValues::Emission { from, to } => Some(EvaluatedValue::Emission(
            from.interpolate(*to, f64::from(progress))
                .expect("finite material interpolation"),
        )),
        TrackValues::Scalar { from, to } => {
            Some(EvaluatedValue::Scalar(lerp(*from, *to, progress)))
        }
        TrackValues::Vec2 { from, to } => Some(EvaluatedValue::Vec2(Vec2::new(
            lerp(from.x, to.x, progress),
            lerp(from.y, to.y, progress),
        ))),
        TrackValues::ArcVec2 {
            from,
            to,
            arc_angle,
        } => Some(EvaluatedValue::Vec2(interpolate_arc_vec2(
            *from, *to, *arc_angle, progress,
        ))),
        TrackValues::PathVec2 {
            path_transform,
            target_center_offset,
            ..
        } => {
            let point = path_plan?.point_f64(f64::from(progress)).ok()?;
            let local = Vec2::new(point.x as f32, point.y as f32);
            Some(EvaluatedValue::Vec2(
                path_transform.transform_point(local) - *target_center_offset,
            ))
        }
        TrackValues::Color { from, to } => Some(EvaluatedValue::Color(interpolate_optional_color(
            *from, *to, progress,
        ))),
        TrackValues::WorldTransform { from, to } => Some(EvaluatedValue::WorldTransform(
            from.world()?
                .interpolate(to.world()?, f64::from(progress))?,
        )),
        TrackValues::CameraProfile {
            from,
            to,
            near,
            far,
        } => {
            let (profile, camera) =
                sample_camera_profile(*from, *to, *near, *far, f64::from(progress))?;
            Some(EvaluatedValue::CameraProfile { profile, camera })
        }
        TrackValues::Effect { .. }
        | TrackValues::Paint { .. }
        | TrackValues::Bool { .. }
        | TrackValues::ZIndex { .. }
        | TrackValues::Object { .. }
        | TrackValues::PreparedMorph { .. } => None,
    }
}

pub(crate) fn prepare_path_motion_plans(
    compiled: &CompiledScene,
) -> BTreeMap<noon_core::TrackId, Arc<noon_geometry::PathProportionPlan>> {
    let mut plans = BTreeMap::new();
    let mut by_snapshot =
        BTreeMap::<(usize, u32, u32), Arc<noon_geometry::PathProportionPlan>>::new();
    for track in compiled.tracks_iter() {
        let TrackValues::PathVec2 {
            path,
            path_transform,
            ..
        } = &track.values
        else {
            continue;
        };
        let key = path_motion_cache_key(path, *path_transform);
        let plan = by_snapshot.entry(key).or_insert_with(|| {
            Arc::new(
                noon_geometry::PathProportionPlan::with_scale(
                    path,
                    (
                        f64::from(path_transform.scale.x),
                        f64::from(path_transform.scale.y),
                    ),
                )
                .expect("compiled MoveAlongPath track must contain a measurable retained path"),
            )
        });
        plans.insert(track.id, Arc::clone(plan));
    }
    plans
}

fn prepare_path_motion_plan(
    track: &CompiledTrack,
) -> Option<Arc<noon_geometry::PathProportionPlan>> {
    let TrackValues::PathVec2 {
        path,
        path_transform,
        ..
    } = &track.values
    else {
        return None;
    };
    Some(Arc::new(
        noon_geometry::PathProportionPlan::with_scale(
            path,
            (
                f64::from(path_transform.scale.x),
                f64::from(path_transform.scale.y),
            ),
        )
        .expect("compiled MoveAlongPath track must contain a measurable retained path"),
    ))
}

fn path_motion_cache_key(path: &Arc<VectorPath>, transform: Transform2D) -> (usize, u32, u32) {
    (
        Arc::as_ptr(path) as usize,
        transform.scale.x.to_bits(),
        transform.scale.y.to_bits(),
    )
}

fn interpolate_arc_vec2(from: Vec2, to: Vec2, arc_angle: f64, progress: f32) -> Vec2 {
    if progress <= 0.0 {
        return from;
    }
    if progress >= 1.0 {
        return to;
    }
    if arc_angle.abs() < MANIM_STRAIGHT_PATH_ARC_THRESHOLD {
        return Vec2::new(lerp(from.x, to.x, progress), lerp(from.y, to.y, progress));
    }

    let from_x = f64::from(from.x);
    let from_y = f64::from(from.y);
    let dx = f64::from(to.x) - from_x;
    let dy = f64::from(to.y) - from_y;
    let mut center_x = from_x + 0.5 * dx;
    let mut center_y = from_y + 0.5 * dy;
    // Match ManimCE v0.21 `path_along_arc`: only +PI takes the explicit
    // semicircle shortcut; -PI follows the tangent expression.
    if arc_angle != std::f64::consts::PI {
        let tangent = (arc_angle * 0.5).tan();
        center_x -= 0.5 * dy / tangent;
        center_y += 0.5 * dx / tangent;
    }

    let theta = f64::from(progress) * arc_angle;
    let (sin, cos) = theta.sin_cos();
    let relative_x = from_x - center_x;
    let relative_y = from_y - center_y;
    Vec2::new(
        (center_x + cos * relative_x - sin * relative_y) as f32,
        (center_y + sin * relative_x + cos * relative_y) as f32,
    )
}

const fn lerp(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * progress
}

#[cfg(test)]
mod tests {
    use noon_compile::{CompiledFamilyAnimation, CompiledObject, CompiledScene};
    use noon_core::ObjectContentRef;
    use noon_core::TrackId;
    use noon_core::{
        Color, CompositionTimeMap, CompositionTimeMapStep, GeometryRef, Property, RateFunction,
        Style, TrackDefinition, TrackTiming,
    };
    use noon_core::{
        FamilyAnimationMode, FamilyAnimationSpec, RetainedAnimationMembers,
        RetainedFamilyAnimationPlan, SemanticStore, TextResourceArena,
    };

    use super::*;

    fn compile_linear_scene() -> CompiledScene {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(10.0, 0.0),
            },
            timing: TrackTiming::new(1.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        CompiledScene::compile_objects(objects, &tracks).expect("scene must compile")
    }

    #[test]
    fn stroke_flow_phase_uses_authored_transform_time_and_survives_seeks() {
        let object = ObjectId::new(0);
        let geometry = GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(3.0, 0.0))
                .line_to(Vec2::new(3.0, 2.0)),
        );
        let mut from = TransformTrackEndpoint::new(geometry.clone());
        from.style.fill = None;
        from.style.stroke = Some(noon_core::Color::WHITE);
        from.style.stroke_flow = noon_core::StrokeFlow::new(0.25, 0.75, -0.5);
        let mut to = from.clone();
        to.style.stroke_flow = noon_core::StrokeFlow::new(0.25, 0.75, 1.5);
        let track = TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::Transform,
            values: TrackValues::Object {
                from,
                to: to.clone(),
            },
            timing: TrackTiming::new(0.25, 0.5, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                geometry.clone(),
                to.transform,
                to.style,
            )],
            &[track],
        )
        .unwrap();
        let mut instance = SceneInstance::new(compiled);
        for (time, phase) in [
            (0.0, -0.5),
            (0.25, -0.5),
            (0.375, 0.0),
            (0.5, 0.5),
            (0.75, 1.5),
            (1.0, 1.5),
            (0.375, 0.0),
            (0.375, 0.0),
        ] {
            let frame = instance.seek(time).unwrap();
            assert_eq!(frame.objects[0].id, object);
            assert_eq!(frame.objects[0].geometry(), Some(&geometry));
            assert_eq!(frame.objects[0].style.stroke_flow.unwrap().phase(), phase);
            assert_eq!(frame.morph(0), 0.0);
        }
    }

    #[test]
    fn delayed_transform_recovers_its_source_before_start_after_completion() {
        let object = ObjectId::new(0);
        let from = TransformTrackEndpoint::new(GeometryRef::circle(1.0));
        let mut to = TransformTrackEndpoint::new(GeometryRef::circle(2.0));
        to.transform.translation = Vec2::new(10.0, 0.0);
        let track = TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::Transform,
            values: TrackValues::Object {
                from: from.clone(),
                to: to.clone(),
            },
            timing: TrackTiming::new(0.25, 0.5, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        // Completion has reconciled the endpoint into the authored object.
        // The historical track must still recover the source during an earlier wait.
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                to.geometry,
                to.transform,
                to.style,
            )],
            &[track],
        )
        .unwrap();
        let mut instance = SceneInstance::new(compiled);
        for time in [0.0, 0.1, 0.25, 0.75, 0.0] {
            let frame = instance.seek(time).unwrap();
            let expected = if time >= 0.75 { 2.0 } else { 1.0 };
            assert_eq!(
                frame.objects[0].geometry(),
                Some(&GeometryRef::circle(expected))
            );
            assert_eq!(
                frame.objects[0].transform.translation,
                if time >= 0.75 {
                    Vec2::new(10.0, 0.0)
                } else {
                    Vec2::ZERO
                },
            );
        }
    }

    #[test]
    fn delayed_prepared_morph_recovers_its_source_rendering_before_start() {
        let object = ObjectId::new(0);
        let source = VectorPath::new()
            .move_to(Vec2::new(-1.0, 0.0))
            .line_to(Vec2::new(1.0, 0.0));
        let target = VectorPath::new()
            .move_to(Vec2::new(0.0, -1.0))
            .line_to(Vec2::new(0.0, 1.0));
        let pair = GeometryRef::path(source.with_morph_target(target.clone()));
        let track = TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::Morph,
            values: TrackValues::PreparedMorph {
                from: 0.0,
                to: 1.0,
                geometry: pair.clone(),
                render_frame: Some(noon_core::MorphRenderFrame::fixed(Transform2D::IDENTITY)),
                source_transform: Transform2D::IDENTITY,
            },
            timing: TrackTiming::new(0.25, 0.5, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                GeometryRef::path(target),
                Transform2D::IDENTITY,
                Style::default(),
            )],
            &[track],
        )
        .unwrap();
        let mut instance = SceneInstance::new(compiled);
        instance.seek(0.5).unwrap();
        for time in [0.0, 0.1, 0.25] {
            let frame = instance.seek(time).unwrap();
            assert_eq!(frame.morph(0), 0.0);
            assert_eq!(frame.render_geometries[0].as_deref(), Some(&pair));
            assert_eq!(
                frame.render_transforms[0],
                (time >= 0.25).then_some(Transform2D::IDENTITY)
            );
        }
    }

    #[test]
    fn translated_prepared_morph_preserves_pointwise_rotation_through_seek_and_forward_playback() {
        for (rate, morph_from, morph_to) in [
            (RateFunction::Linear, 0.0, 1.0),
            (RateFunction::ThereAndBack, 0.0, 1.0),
            (RateFunction::Linear, 0.5, 1.0),
            (RateFunction::Linear, 1.0, 0.0),
        ] {
            let source = VectorPath::new()
                .move_to(Vec2::new(-1.0, 0.0))
                .line_to(Vec2::new(1.0, 0.0));
            let target = VectorPath::new()
                .move_to(Vec2::new(0.0, -1.0))
                .line_to(Vec2::new(0.0, 1.0));
            let pair = GeometryRef::path(source.clone().with_morph_target(target));
            let mut tracks = Vec::new();
            let mut objects = Vec::new();
            let positions = [
                (Vec2::new(2.0, 3.0), Vec2::new(6.0, 11.0)),
                (Vec2::new(-3.0, 2.0), Vec2::new(8.0, -7.0)),
            ];
            for (index, (from, to)) in positions.into_iter().enumerate() {
                let object = ObjectId::new(index as u64);
                let source_transform = Transform2D {
                    translation: from + (to - from) * morph_from,
                    ..Transform2D::IDENTITY
                };
                objects.push(CompiledObject::new(
                    object,
                    GeometryRef::path(source.clone()),
                    source_transform,
                    Style::default(),
                ));
                tracks.push(TrackDefinition {
                    id: TrackId::new((index * 2) as u64),
                    object,
                    property: Property::Position,
                    values: TrackValues::Vec2 {
                        from: source_transform.translation,
                        to: from + (to - from) * morph_to,
                    },
                    timing: TrackTiming::new(0.25, 1.0, rate),
                    time_map: CompositionTimeMap::identity(),
                });
                tracks.push(TrackDefinition {
                    id: TrackId::new((index * 2 + 1) as u64),
                    object,
                    property: Property::Morph,
                    values: TrackValues::PreparedMorph {
                        from: morph_from,
                        to: morph_to,
                        geometry: pair.clone(),
                        render_frame: Some(noon_core::MorphRenderFrame {
                            from: Transform2D {
                                translation: from,
                                ..Transform2D::IDENTITY
                            },
                            to_translation: to,
                        }),
                        source_transform,
                    },
                    timing: TrackTiming::new(0.25, 1.0, rate),
                    time_map: CompositionTimeMap::identity(),
                });
            }
            let compiled = CompiledScene::compile_objects(objects, &tracks).unwrap();
            let mut direct = SceneInstance::new(compiled.clone());
            for time in [0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 0.1, 0.75] {
                let frame = direct.seek(time).unwrap();
                let mut forward = SceneInstance::new(compiled.clone());
                for step in 0..=(time * 100.0).round() as usize {
                    forward.advance_to(step as f64 / 100.0).unwrap();
                }
                let forward_frame = forward.advance_to(time).unwrap();
                assert_eq!(frame.render_transforms, forward_frame.render_transforms);
                assert_eq!(frame.render_geometries, forward_frame.render_geometries);
                for (index, (from, to)) in positions.into_iter().enumerate() {
                    let progress = rate.evaluate(((time - 0.25) as f32).clamp(0.0, 1.0));
                    let alpha = morph_from + (morph_to - morph_from) * progress;
                    assert_eq!(frame.morph(index), alpha);
                    let transform = frame.render_transform(index);
                    let corner = Vec2::new(-1.0 + alpha, -alpha);
                    let expected = from + (to - from) * alpha + corner;
                    let Some(GeometryRef::VectorPath(path)) = frame.render_geometry(index) else {
                        panic!("prepared morph must retain its path pair")
                    };
                    let noon_core::PathCommand::MoveTo { to: source_point } = path.commands()[0]
                    else {
                        panic!("source endpoint")
                    };
                    let noon_core::PathCommand::MoveTo { to: target_point } =
                        path.morph_target().unwrap().commands()[0]
                    else {
                        panic!("target endpoint")
                    };
                    let actual_point = source_point + (target_point - source_point) * alpha;
                    assert!(
                        (transform.transform_point(actual_point) - expected).length() < 1.0e-6,
                        "object {index}@{time}, morph {morph_from}->{morph_to}"
                    );
                    if time >= 0.25 {
                        assert_eq!(frame.render_geometries[index].as_deref(), Some(&pair));
                    }
                }
            }
        }
    }

    #[test]
    fn future_fixed_morph_keeps_an_earlier_collapsed_scale_driver_and_shared_geometry() {
        let object = ObjectId::new(0);
        let source = VectorPath::new()
            .move_to(Vec2::new(-1.0, 0.0))
            .line_to(Vec2::new(1.0, 0.0));
        let target = VectorPath::new()
            .move_to(Vec2::new(0.0, -1.0))
            .line_to(Vec2::new(0.0, 1.0));
        let source_transform = Transform2D {
            translation: Vec2::new(2.0, 3.0),
            rotation: 0.3,
            scale: Vec2::new(2.0, 3.0),
        };
        let pair = GeometryRef::path(
            source
                .transformed(source_transform)
                .with_morph_target(target.transformed(source_transform)),
        );
        let tracks = [
            TrackDefinition {
                id: TrackId::new(0),
                object,
                property: Property::Scale,
                values: TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: source_transform.scale,
                },
                timing: TrackTiming::new(0.0, 0.5, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            },
            TrackDefinition {
                id: TrackId::new(1),
                object,
                property: Property::Morph,
                values: TrackValues::PreparedMorph {
                    from: 0.0,
                    to: 1.0,
                    geometry: pair,
                    render_frame: Some(noon_core::MorphRenderFrame::fixed(Transform2D::IDENTITY)),
                    source_transform,
                },
                timing: TrackTiming::new(0.75, 0.5, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            },
        ];
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                GeometryRef::path(target),
                source_transform,
                Style::default(),
            )],
            &tracks,
        )
        .unwrap();
        let mut instance = SceneInstance::new(compiled);
        let mut retained = None;
        for time in [0.0, 0.25, 0.5, 1.0, 0.0, 0.25] {
            let frame = instance.seek(time).unwrap();
            if time >= 0.75 {
                assert_eq!(frame.render_transforms[0], Some(Transform2D::IDENTITY));
                continue;
            }
            assert_eq!(frame.render_transforms[0], None);
            assert_eq!(frame.morph(0), 0.0);
            assert_eq!(
                frame.objects[0].transform.scale,
                source_transform.scale * (time / 0.5) as f32,
            );
            let geometry = frame.render_geometries[0].as_ref().unwrap();
            if let Some(previous) = &retained {
                assert!(Arc::ptr_eq(geometry, previous));
            } else {
                retained = Some(Arc::clone(geometry));
            }
            let GeometryRef::VectorPath(path) = geometry.as_ref() else {
                panic!("source frame retains a path");
            };
            for (actual, expected) in path.commands().iter().zip(source.commands()) {
                let (PathCommand::MoveTo { to: actual } | PathCommand::LineTo { to: actual }) =
                    actual
                else {
                    panic!("source frame contains the original line");
                };
                let (PathCommand::MoveTo { to: expected } | PathCommand::LineTo { to: expected }) =
                    expected
                else {
                    unreachable!();
                };
                assert!((*actual - *expected).length() < 1.0e-6);
            }
        }
    }

    #[test]
    fn retained_path_motion_uses_one_prepared_plan_and_retires_it_with_its_track() {
        let object = ObjectId::new(900);
        let path = Arc::new(
            VectorPath::new()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(4.0, 0.0))
                .line_to(Vec2::new(4.0, 4.0)),
        );
        let object_state = CompiledObject::new(
            object,
            GeometryRef::circle(0.25),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let track_id = TrackId::new(901);
        let track = TrackDefinition {
            id: track_id,
            object,
            property: Property::Position,
            values: TrackValues::PathVec2 {
                path,
                path_transform: Transform2D {
                    translation: Vec2::new(1.0, -1.0),
                    rotation: 0.0,
                    scale: Vec2::new(2.0, 0.5),
                },
                target_center_offset: Vec2::ZERO,
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(vec![object_state], std::slice::from_ref(&track))
                .unwrap(),
        );
        assert!(instance.path_motion_plan_retained_bytes() > 0);
        let prepared_plan = Arc::clone(instance.path_motion_plans.get(&track_id).unwrap());
        let prepared_bytes = instance.path_motion_plan_retained_bytes();

        instance.seek(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(6.0, -1.0)
        );
        instance.seek(0.5).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(3.5, -1.0)
        );
        assert!(Arc::ptr_eq(
            &prepared_plan,
            instance.path_motion_plans.get(&track_id).unwrap()
        ));
        assert_eq!(instance.path_motion_plan_retained_bytes(), prepared_bytes);

        // An unrelated channel patch must not rebuild the retained path sampler.
        instance
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(902),
                object,
                property: Property::Opacity,
                values: TrackValues::Scalar { from: 1.0, to: 0.5 },
                timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        assert!(Arc::ptr_eq(
            &prepared_plan,
            instance.path_motion_plans.get(&track_id).unwrap()
        ));

        instance
            .apply_execution_patch(&ExecutionPatch::RemoveTrack(track_id))
            .unwrap();
        assert_eq!(instance.path_motion_plan_retained_bytes(), 0);
    }

    #[test]
    fn zero_scale_path_motion_keeps_a_finite_deterministic_endpoint_contract() {
        let object = ObjectId::new(905);
        let track = TrackDefinition {
            id: TrackId::new(906),
            object,
            property: Property::Position,
            values: TrackValues::PathVec2 {
                path: Arc::new(
                    VectorPath::new()
                        .move_to(Vec2::ZERO)
                        .line_to(Vec2::new(4.0, 0.0)),
                ),
                path_transform: Transform2D {
                    translation: Vec2::new(2.0, -1.0),
                    scale: Vec2::ZERO,
                    ..Transform2D::IDENTITY
                },
                target_center_offset: Vec2::ZERO,
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let object_state = CompiledObject::new(
            object,
            GeometryRef::circle(0.25),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(vec![object_state], &[track]).unwrap(),
        );
        assert!(instance.path_motion_plan_retained_bytes() > 0);
        instance.seek(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(2.0, -1.0)
        );
        instance.seek(2.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(2.0, -1.0)
        );
    }

    #[test]
    fn replay_restores_the_activation_time_path_snapshot_and_prepared_sampler() {
        let object = ObjectId::new(910);
        let original_path = Arc::new(
            VectorPath::new()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(10.0, 0.0)),
        );
        let track_id = TrackId::new(911);
        let track = TrackDefinition {
            id: track_id,
            object,
            property: Property::Position,
            values: TrackValues::PathVec2 {
                path: original_path.clone(),
                path_transform: Transform2D::IDENTITY,
                target_center_offset: Vec2::ZERO,
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let object_state = CompiledObject::new(
            object,
            GeometryRef::circle(0.25),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(vec![object_state], std::slice::from_ref(&track))
                .unwrap(),
        );
        instance
            .begin_replay_retention(ReplayLimits {
                revisions: 16,
                payloads: 4096,
            })
            .unwrap();
        instance.seek(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(5.0, 0.0)
        );

        let original_plan = Arc::clone(instance.path_motion_plans.get(&track_id).unwrap());
        let replacement_path = Arc::new(
            VectorPath::new()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(0.0, 8.0)),
        );
        let replacement = TrackDefinition {
            values: TrackValues::PathVec2 {
                path: replacement_path.clone(),
                path_transform: Transform2D::IDENTITY,
                target_center_offset: Vec2::ZERO,
            },
            ..track.clone()
        };
        instance
            .apply_execution_patch(&ExecutionPatch::ReplaceTrack(replacement))
            .unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(0.0, 4.0)
        );
        assert!(!Arc::ptr_eq(
            &original_plan,
            instance.path_motion_plans.get(&track_id).unwrap()
        ));
        assert!(instance.replay_stats().payloads_retained > 0);
        instance.seal_replay().unwrap();

        instance.seek(0.5).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(2.5, 0.0)
        );
        match &instance.compiled.tracks()[0].values {
            TrackValues::PathVec2 { path, .. } => assert!(Arc::ptr_eq(path, &original_path)),
            _ => panic!("replay must restore the captured path-valued track"),
        }
        assert!(instance.path_motion_plan_retained_bytes() > 0);

        instance.seek(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].transform.translation,
            Vec2::new(0.0, 4.0)
        );
        match &instance.compiled.tracks()[0].values {
            TrackValues::PathVec2 { path, .. } => assert!(Arc::ptr_eq(path, &replacement_path)),
            _ => panic!("replay must reapply the replacement path snapshot"),
        }
    }

    #[test]
    fn shared_family_channel_uses_main_scheduler_and_sparse_active_publication() {
        let object = CompiledObject::new(
            ObjectId::new(40),
            ObjectContentRef::Geometry(GeometryRef::circle(1.0)),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let compiled = CompiledScene::compile_objects(vec![object.clone()], &[]).unwrap();
        let mut semantics = SemanticStore::new();
        let leaf = semantics.insert_authoring_object();
        let members =
            RetainedAnimationMembers::resolve(&object.content, &TextResourceArena::new()).unwrap();
        let plan = RetainedFamilyAnimationPlan::single_leaf(leaf, object.id, members).unwrap();
        let spec = FamilyAnimationSpec::new(
            FamilyAnimationMode::DrawBorderThenFill,
            0.0,
            4.0,
            0.0,
            RateFunction::Linear,
            false,
            false,
        )
        .unwrap();
        let time_map = CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
            0.25,
            0.5,
            RateFunction::Linear,
        )]);
        let mut instance = SceneInstance::new(compiled);
        instance
            .apply_execution_patch(&ExecutionPatch::AddFamilyAnimation(
                CompiledFamilyAnimation {
                    target: object.id,
                    plan: plan.clone(),
                    spec,
                    time_map,
                },
            ))
            .unwrap();
        let reverse = FamilyAnimationSpec::new(
            FamilyAnimationMode::DrawBorderThenFill,
            3.0,
            2.0,
            0.0,
            RateFunction::Linear,
            false,
            true,
        )
        .unwrap();
        instance
            .apply_execution_patch(&ExecutionPatch::AddFamilyAnimation(
                CompiledFamilyAnimation {
                    target: object.id,
                    plan,
                    spec: reverse,
                    time_map: CompositionTimeMap::identity(),
                },
            ))
            .unwrap();

        instance.seek(0.5).unwrap();
        assert!(instance.active_family_animation_indices().is_empty());
        instance.seek(2.0).unwrap();
        assert_eq!(
            instance.frame().family_animations[0]
                .expect("mapped family channel is active")
                .overall_progress,
            0.5
        );
        assert_eq!(
            instance
                .active_family_animation_indices()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![0]
        );
        assert_eq!(instance.frame().family_animation_plan_indices[0], Some(0));
        assert_eq!(instance.family_animation_plans().len(), 2);
        instance.seek(4.0).unwrap();
        assert_eq!(instance.frame().family_animation_plan_indices[0], Some(1));
        instance.seek(2.0).unwrap();
        assert_eq!(instance.frame().family_animation_plan_indices[0], Some(0));
        instance.advance_to(3.0).unwrap();
        assert_eq!(instance.frame().family_animation_plan_indices[0], Some(1));
        instance.advance_to(5.0).unwrap();
        let endpoint = instance.frame().family_animations[0]
            .expect("reverse family channel retains its exact endpoint");
        assert_eq!(endpoint.overall_progress, 1.0);
        assert!(endpoint.reverse_member_order);
        assert_eq!(instance.frame().family_animation_plan_indices[0], Some(1));
        assert_eq!(instance.pending_family_endpoint_expirations.len(), 1);
        instance.advance_to(5.0 + 1e-9).unwrap();
        assert!(instance.active_family_animation_indices().is_empty());
        assert!(instance.frame().family_animations[0].is_none());
        assert!(instance.pending_family_endpoint_expirations.is_empty());
        assert!(instance
            .timeline_scheduler
            .requested_family_animations()
            .is_empty());

        let forward = &instance.compiled.family_animations()[0];
        let (_, forward_end) = family_animation_interval(forward);
        assert_eq!(
            family_state_at(forward, forward_end)
                .expect("forward family channel retains its exact endpoint")
                .overall_progress,
            1.0
        );
        assert!(family_state_at(forward, forward_end + 1e-9).is_none());

        instance.take_frame_changes();
        instance.seek(5.0).unwrap();
        instance.take_frame_changes();
        assert_eq!(instance.pending_family_endpoint_expirations.len(), 1);
        instance
            .apply_execution_patch(&ExecutionPatch::RemoveObject(object.id))
            .unwrap();
        assert!(instance.pending_family_endpoint_expirations.is_empty());
        assert_eq!(instance.take_frame_changes().removed_indices(), &[0]);
        instance.advance_to(5.0 + 1e-9).unwrap();
        assert!(instance.take_frame_changes().is_empty());
        assert!(instance.active_family_animation_indices().is_empty());
        assert!(instance.frame().family_animations[0].is_none());
    }

    #[test]
    fn manim_path_arc_interpolation_matches_direction_threshold_and_endpoints() {
        let from = Vec2::ZERO;
        let to = Vec2::new(2.0, 0.0);
        assert_eq!(
            interpolate_arc_vec2(from, to, std::f64::consts::PI, 0.0),
            from
        );
        assert_eq!(
            interpolate_arc_vec2(from, to, std::f64::consts::PI, 1.0),
            to
        );

        let positive = interpolate_arc_vec2(from, to, std::f64::consts::PI, 0.5);
        assert!((positive.x - 1.0).abs() < 1e-6);
        assert!((positive.y + 1.0).abs() < 1e-6);
        let negative = interpolate_arc_vec2(from, to, -std::f64::consts::PI, 0.5);
        assert!((negative.x - 1.0).abs() < 1e-6);
        assert!((negative.y - 1.0).abs() < 1e-6);

        let straight = interpolate_arc_vec2(from, to, 0.009, 0.5);
        assert_eq!(straight, Vec2::new(1.0, 0.0));
    }

    #[test]
    fn path_arc_direct_seek_matches_forward_playback() {
        let object = CompiledObject::new(
            ObjectId::new(0),
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let track = TrackDefinition {
            id: TrackId::new(0),
            object: object.id,
            property: Property::Position,
            values: TrackValues::ArcVec2 {
                from: Vec2::ZERO,
                to: Vec2::new(2.0, 0.0),
                arc_angle: std::f64::consts::PI,
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled = CompiledScene::compile_objects(vec![object], &[track]).unwrap();
        let mut seek = SceneInstance::new(compiled.clone());
        let mut forward = SceneInstance::new(compiled);
        let seek_mid = seek.seek(1.0).unwrap().objects[0].transform.translation;
        forward.advance_to(0.5).unwrap();
        let forward_mid = forward.advance_to(1.0).unwrap().objects[0]
            .transform
            .translation;
        assert_eq!(seek_mid, forward_mid);
        assert!((seek_mid.x - 1.0).abs() < 1e-6);
        assert!((seek_mid.y + 1.0).abs() < 1e-6);
        assert_eq!(
            seek.seek(2.0).unwrap().objects[0].transform.translation,
            Vec2::new(2.0, 0.0)
        );
    }

    #[test]
    fn timeline_endpoints_and_midpoint_are_exact() {
        let mut instance = SceneInstance::new(compile_linear_scene());
        assert_eq!(
            instance.seek(0.0).expect("valid time").objects[0]
                .transform
                .translation,
            Vec2::ZERO
        );
        assert_eq!(
            instance.seek(1.0).expect("valid time").objects[0]
                .transform
                .translation,
            Vec2::ZERO
        );
        assert_eq!(
            instance.seek(2.0).expect("valid time").objects[0]
                .transform
                .translation,
            Vec2::new(5.0, 0.0)
        );
        assert_eq!(
            instance.seek(3.0).expect("valid time").objects[0]
                .transform
                .translation,
            Vec2::new(10.0, 0.0)
        );
    }

    #[test]
    fn scale_timeline_endpoints_and_midpoint_are_exact() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Scale,
            values: TrackValues::Vec2 {
                from: Vec2::ONE,
                to: Vec2::new(3.0, 2.0),
            },
            timing: TrackTiming::new(1.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        assert_eq!(
            instance.seek(1.0).expect("valid time").objects[0]
                .transform
                .scale,
            Vec2::ONE
        );
        assert_eq!(
            instance.seek(2.0).expect("valid time").objects[0]
                .transform
                .scale,
            Vec2::new(2.0, 1.5)
        );
        assert_eq!(
            instance.seek(3.0).expect("valid time").objects[0]
                .transform
                .scale,
            Vec2::new(3.0, 2.0)
        );
    }

    #[test]
    fn manim_smooth_rate_function_is_evaluated_by_runtime() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(10.0, 0.0),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Smooth),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        let quarter = instance.seek(0.5).expect("valid time").objects[0]
            .transform
            .translation
            .x;
        assert!((quarter - 0.7010372).abs() < 1e-5);
        assert_eq!(
            instance.seek(1.0).expect("valid time").objects[0]
                .transform
                .translation
                .x,
            5.0
        );
    }

    #[test]
    fn nonlinear_composition_time_map_is_evaluated_before_leaf_rate() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(10.0, 0.0),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
                0.0,
                1.0,
                RateFunction::Smooth,
            )]),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        let quarter = instance.seek(0.5).unwrap().objects[0]
            .transform
            .translation
            .x;
        assert!((quarter - 0.7010372).abs() < 1e-5);
    }

    #[test]
    fn mapped_succession_selects_latest_virtual_child() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        for (from, to, start) in [(0.0, 10.0, 0.0), (10.0, 20.0, 0.5)] {
            tracks.push(TrackDefinition {
                id: TrackId::new(tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::new(from, 0.0),
                    to: Vec2::new(to, 0.0),
                },
                timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
                time_map: CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
                    start,
                    0.5,
                    RateFunction::Linear,
                )]),
            });
        }
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        assert_eq!(
            instance.seek(0.5).unwrap().objects[0]
                .transform
                .translation
                .x,
            5.0
        );
        assert_eq!(
            instance.seek(1.25).unwrap().objects[0]
                .transform
                .translation
                .x,
            12.5
        );
        assert_eq!(
            instance.seek(2.0).unwrap().objects[0]
                .transform
                .translation
                .x,
            20.0
        );
    }

    #[test]
    fn reversing_composition_reopens_earlier_child_then_settles_at_finish() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        for (from, to, start) in [(0.0, 10.0, 0.0), (10.0, 20.0, 0.5)] {
            tracks.push(TrackDefinition {
                id: TrackId::new(tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::new(from, 0.0),
                    to: Vec2::new(to, 0.0),
                },
                timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
                time_map: CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
                    start,
                    0.5,
                    RateFunction::ThereAndBack,
                )]),
            });
        }
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        assert_eq!(
            instance.seek(1.0).unwrap().objects[0]
                .transform
                .translation
                .x,
            20.0
        );
        let reopened = instance.seek(1.6).unwrap().objects[0]
            .transform
            .translation
            .x;
        assert!(reopened > 0.0 && reopened < 10.0);
        assert_eq!(
            instance.seek(2.0).unwrap().objects[0]
                .transform
                .translation
                .x,
            20.0
        );
    }

    #[test]
    fn presence_events_are_discrete_and_direct_seek_matches_forward_playback() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: true,
                to: false,
            },
            timing: TrackTiming::instant(3.0),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled =
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile");
        let mut sequential = SceneInstance::new(compiled.clone());
        let mut direct = SceneInstance::new(compiled);
        assert!(!sequential.frame().is_present(0));
        sequential.advance_to(0.999).expect("valid time");
        assert!(!sequential.frame().is_present(0));
        sequential.advance_to(1.0).expect("valid time");
        assert!(sequential.frame().is_present(0));
        sequential.advance_to(2.0).expect("valid time");
        assert!(sequential.frame().is_present(0));
        sequential.advance_to(3.0).expect("valid time");
        assert!(!sequential.frame().is_present(0));
        direct.seek(3.0).expect("valid time");
        assert_eq!(sequential.frame(), direct.frame());
        direct.seek(2.0).expect("valid time");
        assert!(direct.frame().is_present(0));
        direct.seek(0.0).expect("valid time");
        assert!(!direct.frame().is_present(0));
    }

    #[test]
    fn nested_mapped_presence_has_one_forward_and_seek_boundary() {
        let mut store = noon_core::SemanticStore::new();
        let node = store.insert_semantic_object(noon_core::SemanticObjectState::new(
            noon_core::StoredGeometry::Circle { radius: 1.0 },
        ));
        store.attach_semantic_object(node).unwrap();
        let mut index = noon_compile::SemanticExecutionIndex::new();
        let (mut compiled, _) = noon_compile::lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        let object = index.execution_object_id(node).unwrap();
        compiled
            .apply_execution_patch(&noon_compile::ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(0),
                object,
                property: Property::Presence,
                values: TrackValues::Bool {
                    from: false,
                    to: true,
                },
                timing: TrackTiming::new(2.0, 4.0, RateFunction::Linear),
                time_map: CompositionTimeMap::from_steps(vec![
                    CompositionTimeMapStep::new(0.2, 0.6, RateFunction::Smooth),
                    CompositionTimeMapStep::new(0.5, 0.5, RateFunction::Linear),
                ]),
            }))
            .unwrap();
        let boundary = compiled.tracks()[0].timing.start_time;
        assert!(boundary > 2.0 && boundary < 6.0);

        let mut forward = SceneInstance::new(compiled.clone());
        forward.advance_to(boundary - 1e-6).unwrap();
        assert!(!forward.frame().is_present(0));
        forward.advance_to(boundary).unwrap();
        assert!(forward.frame().is_present(0));
        assert_eq!(forward.last_timeline_scheduler_stats().events_crossed, 1);
        forward.advance_to(boundary + 0.25).unwrap();
        assert!(forward.frame().is_present(0));
        assert_eq!(forward.last_timeline_scheduler_stats().groups_requested, 0);

        let mut direct = SceneInstance::new(compiled);
        direct.seek(boundary).unwrap();
        assert_eq!(direct.frame(), forward.seek(boundary).unwrap());
        direct.seek(boundary - 1e-6).unwrap();
        assert!(!direct.frame().is_present(0));
    }

    #[test]
    fn reveal_endpoints_midpoint_and_prestart_state_are_deterministic() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::path(
                noon_core::VectorPath::new()
                    .move_to(Vec2::ZERO)
                    .line_to(Vec2::new(3.0, 4.0)),
            ),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Reveal,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(1.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        assert_eq!(instance.seek(0.0).expect("valid time").reveal(0), 0.0);
        assert_eq!(instance.seek(1.0).expect("valid time").reveal(0), 0.0);
        assert_eq!(instance.seek(2.0).expect("valid time").reveal(0), 0.5);
        assert_eq!(instance.seek(3.0).expect("valid time").reveal(0), 1.0);
    }

    #[test]
    fn appearance_and_semantic_opacity_are_independent() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        objects[object.get() as usize].base_style.opacity = 0.4;
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Appearance,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        let frame = instance.seek(1.0).expect("valid time");
        assert_eq!(frame.objects[0].style.opacity, 0.4);
        assert_eq!(frame.appearance(0), 0.5);
    }

    #[test]
    fn reveal_and_morph_progress_are_independent() {
        let source = noon_core::VectorPath::new()
            .move_to(Vec2::new(-1.0, 0.0))
            .line_to(Vec2::new(1.0, 0.0));
        let target = noon_core::VectorPath::new()
            .move_to(Vec2::new(0.0, -1.0))
            .line_to(Vec2::new(0.0, 1.0));
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::path(source.with_morph_target(target)),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Reveal,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Morph,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 4.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        let frame = instance.seek(1.0).expect("valid time");
        assert_eq!(frame.reveal(0), 0.5);
        assert_eq!(frame.morph(0), 0.25);
    }

    #[test]
    fn backward_and_forward_seeks_are_deterministic() {
        let mut instance = SceneInstance::new(compile_linear_scene());
        let first = instance.seek(2.25).expect("valid time").objects[0].clone();
        instance.seek(3.0).expect("valid time");
        instance.seek(0.5).expect("valid time");
        let second = instance.seek(2.25).expect("valid time").objects[0].clone();
        assert_eq!(first, second);
    }

    #[test]
    fn sequential_stepping_matches_direct_seek() {
        let compiled = compile_linear_scene();
        let mut sequential = SceneInstance::new(compiled.clone());
        let mut direct = SceneInstance::new(compiled);
        for step in 1..=25 {
            sequential
                .advance_to(f64::from(step) * 0.1)
                .expect("valid time");
        }
        direct.seek(2.5).expect("valid time");
        assert_eq!(sequential.frame(), direct.frame());
    }

    #[test]
    fn timeline_publication_advances_only_frame_epoch_and_same_time_is_a_no_op() {
        let mut instance = SceneInstance::new(compile_linear_scene());
        let before = instance.publication_context();

        instance.advance_to(2.0).expect("valid time");
        let advanced = instance.publication_context();
        assert_eq!(advanced.scene_revision(), before.scene_revision());
        assert_eq!(advanced.execution_revision(), before.execution_revision());
        assert_eq!(
            advanced.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );

        instance.advance_to(2.0).expect("same time is valid");
        assert_eq!(instance.publication_context(), advanced);

        instance.seek(1.0).expect("backward seek is valid");
        let sought = instance.publication_context();
        assert_eq!(sought.scene_revision(), advanced.scene_revision());
        assert_eq!(sought.execution_revision(), advanced.execution_revision());
        assert_eq!(
            sought.frame_epoch(),
            advanced.frame_epoch().checked_next().unwrap()
        );
    }

    #[test]
    fn renderer_publication_binds_one_frame_context_and_consumes_its_changes() {
        let mut instance = SceneInstance::new(compile_linear_scene());
        let initial_context = instance.publication_context();
        {
            let publication = instance.take_renderer_publication();
            assert_eq!(publication.context(), initial_context);
            assert!(publication.changes().is_all());
            assert_eq!(publication.frame().time, 0.0);
            assert_eq!(publication.frame().objects.len(), 1);
        }
        assert!(instance.take_frame_changes().is_empty());

        instance.advance_to(2.0).expect("valid time");
        let advanced_context = instance.publication_context();
        let publication = instance.take_renderer_publication();
        assert_eq!(publication.context(), advanced_context);
        assert_eq!(publication.frame().time, 2.0);
        assert!(!publication.changes().is_empty());
        assert_ne!(
            publication.context().frame_epoch(),
            initial_context.frame_epoch()
        );
    }

    #[test]
    fn completed_history_is_not_rescanned_during_forward_steps() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        for index in 0..1_000 {
            let start = f64::from(index);
            let from = index as f32;
            tracks.push(TrackDefinition {
                id: TrackId::new(tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::new(from, 0.0),
                    to: Vec2::new(from + 1.0, 0.0),
                },
                timing: TrackTiming::new(start, 0.5, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            });
        }
        let compiled =
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        instance.seek(999.25).expect("valid time");
        assert!(instance.last_stats().binary_search_steps < 20);
        instance.advance_to(999.30).expect("valid time");
        assert_eq!(instance.last_stats().tracks_advanced, 0);
        assert_eq!(instance.last_stats().binary_search_steps, 0);
        assert_eq!(instance.last_stats().groups_evaluated, 1);
    }

    #[test]
    fn scalar_properties_are_evaluated_without_renderer_state() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled =
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        let opacity = instance.seek(1.0).expect("valid time").objects[0]
            .style
            .opacity;
        assert_eq!(opacity, 0.5);
    }

    #[test]
    fn non_finite_times_are_rejected() {
        let mut instance = SceneInstance::new(compile_linear_scene());
        assert!(matches!(
            instance.seek(f64::NAN),
            Err(EvaluationError::InvalidTime(_))
        ));
    }

    #[test]
    fn live_patch_matches_recompile_of_equivalent_definition() {
        let object = ObjectId::new(0);
        let mut source = CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let track_id = noon_core::TrackId::new(0);
        let initial_track = TrackDefinition {
            id: track_id,
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(4.0, 0.0),
            },
            timing: TrackTiming::new(0.0, 4.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled =
            CompiledScene::compile_objects(vec![source.clone()], &[initial_track]).unwrap();
        let mut live = SceneInstance::new(compiled);
        live.seek(2.0).expect("valid time");
        let replacement = TrackDefinition {
            id: track_id,
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(8.0, 2.0),
            },
            timing: TrackTiming::new(0.0, 4.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let track_patch = ExecutionPatch::ReplaceTrack(replacement.clone());
        source.base_style = Style {
            opacity: 0.75,
            stroke_join: noon_core::StrokeJoin::Round,
            stroke_cap: noon_core::StrokeCap::Round,
            ..Style::default()
        };
        let style_patch = ExecutionPatch::SetStyle {
            fill_paint: None,
            object,
            style: source.base_style,
        };
        live.apply_execution_patch(&track_patch)
            .expect("valid patch");
        live.apply_execution_patch(&style_patch)
            .expect("valid patch");
        let expected_compiled =
            CompiledScene::compile_objects(vec![source], &[replacement]).unwrap();
        let mut expected = SceneInstance::new(expected_compiled);
        expected.seek(2.0).expect("valid time");
        assert_eq!(live.frame(), expected.frame());
    }

    #[test]
    fn adding_presence_event_live_reconciles_at_current_time() {
        let object = ObjectId::new(0);
        let source = CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let mut live =
            SceneInstance::new(CompiledScene::compile_objects(vec![source.clone()], &[]).unwrap());
        live.seek(2.0).expect("valid time");
        assert!(live.frame().is_present(0));
        let presence = TrackDefinition {
            id: noon_core::TrackId::new(7),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: true,
                to: false,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        };
        let patch = ExecutionPatch::AddTrack(presence.clone());
        live.apply_execution_patch(&patch)
            .expect("presence patch must apply");
        let mut expected =
            SceneInstance::new(CompiledScene::compile_objects(vec![source], &[presence]).unwrap());
        expected.seek(2.0).expect("valid time");
        assert_eq!(live.frame(), expected.frame());
        assert!(!live.frame().is_present(0));
    }

    #[test]
    fn removing_track_restores_base_property_at_current_time() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let track_id = TrackId::new(tracks.len() as u64);
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled =
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        instance.seek(1.0).expect("valid time");
        assert_eq!(instance.frame().objects[0].style.opacity, 0.5);
        instance
            .apply_execution_patch(&ExecutionPatch::RemoveTrack(track_id))
            .expect("valid patch");
        assert_eq!(instance.frame().objects[0].style.opacity, 1.0);
    }

    #[test]
    fn fill_track_uses_optional_paint_appearance_and_local_style_dirtying() {
        let object = ObjectId::new(1);
        let track = TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::Fill,
            values: TrackValues::Color {
                from: None,
                to: Some(Color::RED),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::default(),
                Style {
                    fill: None,
                    ..Style::default()
                },
            )],
            &[track],
        )
        .expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        instance.take_frame_changes();

        instance.advance_to(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].style.fill,
            Some(Color {
                alpha: 0.5,
                ..Color::RED
            })
        );
        assert_eq!(instance.take_frame_changes().object_indices(), &[0]);
        instance.advance_to(1.0).unwrap();
        assert!(instance.take_frame_changes().is_empty());
        instance.advance_to(2.0).unwrap();
        assert_eq!(instance.frame().objects[0].style.fill, Some(Color::RED));
    }

    #[test]
    fn stroke_track_uses_optional_paint_appearance_and_local_style_dirtying() {
        let object = ObjectId::new(1);
        let track = TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::Stroke,
            values: TrackValues::Color {
                from: None,
                to: Some(Color {
                    alpha: 0.4,
                    ..Color::BLUE
                }),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::default(),
                Style {
                    stroke: None,
                    ..Style::default()
                },
            )],
            &[track],
        )
        .expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        instance.take_frame_changes();

        instance.advance_to(1.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].style.stroke,
            Some(Color {
                alpha: 0.2,
                ..Color::BLUE
            })
        );
        assert_eq!(instance.take_frame_changes().object_indices(), &[0]);
        instance.advance_to(1.0).unwrap();
        assert!(instance.take_frame_changes().is_empty());
        instance.advance_to(2.0).unwrap();
        assert_eq!(
            instance.frame().objects[0].style.stroke,
            Some(Color {
                alpha: 0.4,
                ..Color::BLUE
            })
        );
    }

    #[test]
    fn stroke_width_track_updates_only_its_style_row_and_spatial_bounds() {
        let target = ObjectId::new(4);
        let untouched = ObjectId::new(9);
        let style = Style {
            stroke: Some(Color::WHITE),
            stroke_width: 0.0,
            ..Style::default()
        };
        let compiled = CompiledScene::compile_objects(
            vec![
                CompiledObject::new(
                    target,
                    GeometryRef::rectangle(2.0, 2.0),
                    Transform2D::IDENTITY,
                    style,
                ),
                CompiledObject::new(
                    untouched,
                    GeometryRef::circle(1.0),
                    Transform2D::IDENTITY,
                    Style::default(),
                ),
            ],
            &[TrackDefinition {
                id: TrackId::new(0),
                object: target,
                property: Property::StrokeWidth,
                values: TrackValues::Scalar { from: 0.0, to: 2.0 },
                timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }],
        )
        .expect("scene must compile");
        let mut instance = SceneInstance::new(compiled);
        instance.take_frame_changes();
        instance.take_spatial_changes();

        instance.advance_to(1.0).expect("valid time");

        assert_eq!(instance.frame().objects[0].style.stroke_width, 1.0);
        assert_eq!(instance.frame().objects[1].id, untouched);
        assert_eq!(instance.take_frame_changes().object_indices(), &[0]);
        assert_eq!(instance.take_spatial_changes().object_indices(), &[0]);

        instance.advance_to(1.0).expect("same time remains valid");
        assert!(instance.take_frame_changes().is_empty());

        instance.seek(2.0).expect("endpoint seek remains valid");
        assert_eq!(instance.frame().objects[0].style.stroke_width, 2.0);
        instance.take_frame_changes();
        instance.take_spatial_changes();
        instance.seek(0.5).expect("historical seek remains valid");
        assert_eq!(instance.frame().objects[0].style.stroke_width, 0.5);
        // Historical seek may invalidate the full frame; both forms must cover
        // the changed width. Normal forward updates above remain strictly local.
        assert!(instance.take_frame_changes().contains_object(0));
        assert!(instance.take_spatial_changes().contains_object(0));
    }

    #[test]
    fn value_patch_updates_base_fields_without_overwriting_animated_values() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        instance.seek(1.0).expect("valid time");
        instance
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object,
                style: Style {
                    fill: Some(Color::rgb(0.2, 0.4, 0.8)),
                    opacity: 0.9,
                    stroke_join: noon_core::StrokeJoin::Round,
                    stroke_cap: noon_core::StrokeCap::Round,
                    ..Style::default()
                },
            })
            .expect("style patch must apply");
        assert_eq!(
            instance.frame().objects[0].style.fill,
            Some(Color::rgb(0.2, 0.4, 0.8))
        );
        assert_eq!(instance.frame().objects[0].style.opacity, 0.5);
        assert_eq!(instance.frame().time, 1.0);
    }

    #[test]
    fn frame_changes_are_consumed_and_static_steps_stay_clean() {
        let mut objects = Vec::new();
        let tracks = Vec::new();
        let _object = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            _object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        assert!(instance.take_frame_changes().is_all());
        instance.advance_to(0.5).expect("valid time");
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn frame_changes_accumulate_animation_and_patches_until_consumed() {
        let mut objects = Vec::new();
        let mut tracks = Vec::new();
        let animated = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            animated,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let patched = ObjectId::new(objects.len() as u64);
        objects.push(CompiledObject::new(
            patched,
            GeometryRef::rectangle(2.0, 1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        tracks.push(TrackDefinition {
            id: TrackId::new(tracks.len() as u64),
            object: animated,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::new(10.0, 0.0),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut instance = SceneInstance::new(
            CompiledScene::compile_objects(objects, &tracks).expect("scene must compile"),
        );
        instance.take_frame_changes();
        instance.advance_to(0.5).expect("valid time");
        instance
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: patched,
                style: Style {
                    opacity: 0.5,
                    stroke_join: noon_core::StrokeJoin::Round,
                    stroke_cap: noon_core::StrokeCap::Round,
                    ..Style::default()
                },
            })
            .expect("valid patch");
        instance.advance_to(0.75).expect("valid time");
        assert_eq!(instance.take_frame_changes().object_indices(), &[0, 1]);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn painter_reorder_keeps_dense_rows_and_publishes_only_shifted_order() {
        let [first, second, third] = [1, 2, 3].map(ObjectId::new);
        let objects = [first, second, third]
            .into_iter()
            .map(|id| {
                CompiledObject::new(
                    id,
                    ObjectContentRef::Geometry(GeometryRef::circle(id.get() as f32)),
                    Transform2D::IDENTITY,
                    Style::default(),
                )
            })
            .collect();
        let mut instance =
            SceneInstance::new(CompiledScene::compile_objects(objects, &[]).unwrap());
        instance.take_frame_changes();

        instance
            .apply_execution_patch(&ExecutionPatch::ReorderObject {
                object: third,
                before: Some(first),
            })
            .expect("live objects can reorder");

        assert_eq!(instance.painter_order(), &[2, 0, 1]);
        assert_eq!(instance.frame().objects[0].id, first);
        assert_eq!(instance.frame().objects[1].id, second);
        assert_eq!(instance.frame().objects[2].id, third);
        let changes = instance.take_frame_changes();
        assert_eq!(changes.painter_order_range(), Some(0..3));
        assert!(changes.object_indices().is_empty());
        assert!(!changes.is_structural());
    }
}
