use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use noon_core::{
    FamilyAnimationState, GeometryRef, ObjectContentRef, ObjectId, RetainedFamilyAnimationPlan,
    Style, TextResourceLookup, Transform2D,
};
use noon_runtime::{
    FrameChanges, FrameState, RetainedFamilyFrame, RetainedPlannedFamilyFrame,
    TransientPresentationOccurrence, TransientPresentationState,
};
use serde::{Deserialize, Serialize};

use crate::{
    RetainedExecutionDeltaEnvelope, RetainedFamilyPlanTransport, RetainedFamilyTransportError,
    RetainedFamilyTransportState, RetainedResourceBundle, RetainedResourceRetirements,
};

pub(crate) type ValidatedFamilyStateUpdate = (usize, Option<FamilyAnimationState>, Option<u32>);

/// Bounded identity duplicated at the genuine worker boundary so JavaScript can
/// route/chunk a publication without deserializing its retained body. Rust still
/// compares every field against the typed body before admission.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainedFamilyExecutionDeltaHeader {
    pub channel: String,
    pub session: u32,
    pub sequence: u64,
    pub snapshot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_view: Option<crate::PointerPresentationView>,
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn decode_worker_execution_delta_carrier(
    packet: &str,
) -> Result<RetainedFamilyExecutionDeltaEnvelope, String> {
    let separator = packet
        .find('\n')
        .filter(|&index| index > 0 && index <= 512 && index + 1 < packet.len())
        .ok_or_else(|| "worker publication has an invalid bounded metadata header".to_owned())?;
    let header: RetainedFamilyExecutionDeltaHeader = serde_json::from_str(&packet[..separator])
        .map_err(|error| format!("worker publication metadata is invalid: {error}"))?;
    let delta: RetainedFamilyExecutionDeltaEnvelope =
        serde_json::from_str(&packet[separator + 1..])
            .map_err(|error| format!("worker publication body is invalid: {error}"))?;
    if header.channel != delta.retained.channel
        || header.session != delta.retained.session
        || header.sequence != delta.retained.sequence
        || header.snapshot != delta.retained.snapshot
        || header.pointer_view != delta.pointer_view
    {
        return Err("worker publication header does not match its retained body".into());
    }
    Ok(delta)
}

/// One identity-free transient presentation occurrence crossing the genuine
/// execution-worker to render-worker boundary. `anchor` is an existing stable
/// source object used only to recover renderer-local painter placement; it never
/// becomes the occurrence's semantic or retained identity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetainedTransientPresentationOccurrence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_paint: Option<Arc<noon_core::SemanticPaint>>,
    pub anchor: ObjectId,
    pub before_anchor: bool,
    pub occurrence_index: u32,
    pub z_index: f64,
    pub geometry: GeometryRef,
    pub transform: Transform2D,
    pub style: Style,
    pub appearance: f32,
    pub presence: bool,
    pub reveal: f32,
    pub morph: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_geometry: Option<GeometryRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_transform: Option<Transform2D>,
}

impl RetainedTransientPresentationOccurrence {
    fn from_runtime(
        frame: &FrameState,
        object: &TransientPresentationOccurrence,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        let anchor_index = object.anchor_object_index() as usize;
        let anchor = frame.objects.get(anchor_index).ok_or(
            RetainedFamilyExecutionTransportError::InvalidTransientAnchorIndex(anchor_index),
        )?;
        let state = object.state();
        let geometry = match &state.content {
            ObjectContentRef::Geometry(geometry) => geometry.clone(),
            ObjectContentRef::Text(_)
            | ObjectContentRef::Image(_)
            | ObjectContentRef::Composed(_) => {
                return Err(
                    RetainedFamilyExecutionTransportError::UnsupportedTransientContent(
                        object.occurrence_index(),
                    ),
                );
            }
        };
        Ok(Self {
            anchor: anchor.id,
            before_anchor: object.anchor_side() == noon_runtime::TransientAnchorSide::Before,
            occurrence_index: object.occurrence_index(),
            z_index: state.z_index,
            fill_paint: state.fill_paint.clone(),
            geometry,
            transform: state.transform,
            style: state.style,
            appearance: state.appearance,
            presence: state.presence,
            reveal: state.reveal,
            morph: state.morph,
            render_geometry: state.render_geometry.as_deref().cloned(),
            render_transform: state.render_transform,
        })
    }

    pub(crate) fn install(&self, anchor_object_index: u32) -> TransientPresentationOccurrence {
        TransientPresentationOccurrence::new(
            anchor_object_index,
            self.occurrence_index,
            TransientPresentationState {
                fill_paint: self.fill_paint.clone(),
                z_index: self.z_index,
                content: ObjectContentRef::Geometry(self.geometry.clone()),
                text_bounds: None,
                transform: self.transform,
                style: self.style,
                appearance: self.appearance,
                presence: self.presence,
                reveal: self.reveal,
                morph: self.morph,
                render_geometry: self.render_geometry.clone().map(Arc::new),
                render_transform: self.render_transform,
            },
        )
        .with_anchor_side(if self.before_anchor {
            noon_runtime::TransientAnchorSide::Before
        } else {
            noon_runtime::TransientAnchorSide::After
        })
    }
}

/// Sparse per-object family scheduler state carried alongside an ordinary retained delta.
///
/// `family_plan_index` identifies the immutable snapshot-installed plan that owns an
/// active state. It is omitted for inactive states and remains optional on decode so
/// pre-multi-plan single-family snapshots remain readable.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetainedFamilyExecutionObjectState {
    pub object: ObjectId,
    #[serde(flatten)]
    pub state: RetainedFamilyTransportState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family_plan_index: Option<u32>,
}

impl RetainedFamilyExecutionObjectState {
    /// Compatibility constructor for the original single-plan transport shape.
    pub fn new(
        object: ObjectId,
        family_animation: Option<FamilyAnimationState>,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        Ok(Self {
            object,
            state: RetainedFamilyTransportState::new(family_animation)?,
            family_plan_index: None,
        })
    }

    /// Construct an explicitly planned state for plural family execution.
    pub fn planned(
        object: ObjectId,
        family_animation: Option<FamilyAnimationState>,
        family_plan_index: Option<u32>,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        let result = Self {
            object,
            state: RetainedFamilyTransportState::new(family_animation)?,
            family_plan_index,
        };
        result.validate_plan_identity()?;
        Ok(result)
    }

    fn validate_plan_identity(&self) -> Result<(), RetainedFamilyExecutionTransportError> {
        if self.state.family_animation.is_none() && self.family_plan_index.is_some() {
            return Err(RetainedFamilyExecutionTransportError::PlanIndexWithoutState(self.object));
        }
        Ok(())
    }
}

/// Additive family-animation envelope over the stable retained execution transport.
///
/// Family-aware producers add sparse evaluated scheduler state plus immutable plan
/// descriptors. Snapshots replace the plan set; incrementals append newly compiled
/// plans in publication order. Plan indices therefore stay stable for the session,
/// while glyph IDs and renderer payloads remain renderer-local.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetainedFamilyExecutionDeltaEnvelope {
    #[serde(flatten)]
    pub retained: RetainedExecutionDeltaEnvelope,
    /// Scene-authored trail length from zero to full strength. Full snapshots carry it.
    #[serde(
        default,
        skip_serializing_if = "motion_blur_off",
        deserialize_with = "read_motion_blur"
    )]
    pub playback_motion_blur: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family_states: Vec<RetainedFamilyExecutionObjectState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family_plans: Vec<RetainedFamilyPlanTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_additions: Option<RetainedResourceBundle>,
    #[serde(default, skip_serializing_if = "RetainedResourceRetirements::is_empty")]
    pub resource_retirements: RetainedResourceRetirements,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transient_presentations: Vec<RetainedTransientPresentationOccurrence>,
    /// Complete session-only overlay for this transport sequence; absence clears.
    /// Ordinary scene/export producers leave it absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_overlay: Option<crate::SelectionOverlayPresentation>,
    /// Logical projection used by a worker-host pointer frame; absence carries
    /// no pointer presentation authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_view: Option<crate::PointerPresentationView>,
}

fn motion_blur_off(strength: &f32) -> bool {
    *strength == 0.0
}

fn read_motion_blur<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum AuthoredBlur {
        Strength(f32),
        Toggle(bool),
    }
    Ok(match AuthoredBlur::deserialize(deserializer)? {
        AuthoredBlur::Strength(strength) => strength,
        AuthoredBlur::Toggle(enabled) => f32::from(u8::from(enabled)),
    })
}

impl RetainedFamilyExecutionDeltaEnvelope {
    /// Compatibility snapshot for one family plan.
    pub fn snapshot(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedFamilyFrame<'_>,
        plans: &[RetainedFamilyAnimationPlan],
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        if !retained.snapshot {
            return Err(RetainedFamilyExecutionTransportError::ExpectedSnapshot);
        }
        let envelope = Self {
            family_states: family_states_for_indices(frame, 0..frame.retained.objects.len())?,
            family_plans: plans
                .iter()
                .map(RetainedFamilyPlanTransport::from_plan)
                .collect(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
            retained,
        };
        envelope.validate()?;
        Ok(envelope)
    }

    /// Snapshot with explicit active-plan ownership for plural family execution.
    pub fn planned_snapshot(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedPlannedFamilyFrame<'_>,
        plans: &[RetainedFamilyAnimationPlan],
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        Self::planned_snapshot_indices(retained, frame, plans, 0..frame.retained.objects.len())
    }

    /// Snapshot with explicit active-plan ownership for the selected live rows.
    pub fn planned_snapshot_indices(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedPlannedFamilyFrame<'_>,
        plans: &[RetainedFamilyAnimationPlan],
        indices: impl IntoIterator<Item = usize>,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        if !retained.snapshot {
            return Err(RetainedFamilyExecutionTransportError::ExpectedSnapshot);
        }
        let envelope = Self {
            family_states: planned_family_states_for_indices(frame, indices)?,
            family_plans: plans
                .iter()
                .map(RetainedFamilyPlanTransport::from_plan)
                .collect(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
            retained,
        };
        envelope.validate()?;
        Ok(envelope)
    }

    /// Compatibility incremental for one family plan.
    pub fn incremental(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedFamilyFrame<'_>,
        changes: &FrameChanges,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        if retained.snapshot {
            return Err(RetainedFamilyExecutionTransportError::ExpectedIncremental);
        }
        let envelope = Self {
            family_states: family_states_for_indices(
                frame,
                changes.object_indices().iter().copied(),
            )?,
            family_plans: Vec::new(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
            retained,
        };
        envelope.validate()?;
        Ok(envelope)
    }

    /// Sparse plural-family incremental. Plan identity is sent only for changed objects.
    pub fn planned_incremental(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedPlannedFamilyFrame<'_>,
        changes: &FrameChanges,
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        Self::planned_incremental_with_plans(retained, frame, changes, &[])
    }

    /// Sparse plural-family incremental with an append-only plan suffix.
    pub fn planned_incremental_with_plans(
        retained: RetainedExecutionDeltaEnvelope,
        frame: &RetainedPlannedFamilyFrame<'_>,
        changes: &FrameChanges,
        added_plans: &[RetainedFamilyAnimationPlan],
    ) -> Result<Self, RetainedFamilyExecutionTransportError> {
        if retained.snapshot {
            return Err(RetainedFamilyExecutionTransportError::ExpectedIncremental);
        }
        let envelope = Self {
            family_states: planned_family_states_for_indices(
                frame,
                changes.object_indices().iter().copied(),
            )?,
            family_plans: added_plans
                .iter()
                .map(RetainedFamilyPlanTransport::from_plan)
                .collect(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
            retained,
        };
        envelope.validate()?;
        Ok(envelope)
    }

    pub fn validate(&self) -> Result<(), RetainedFamilyExecutionTransportError> {
        if !(0.0..=1.0).contains(&self.playback_motion_blur) {
            return Err(RetainedFamilyExecutionTransportError::InvalidMotionBlur);
        }
        if !self.retained.object_patches.is_empty()
            && (self.retained.snapshot
                || self.retained.painter_order.is_some()
                || !self.retained.removed_slots.is_empty()
                || !self.family_plans.is_empty()
                || self.resource_additions.is_some()
                || !self.resource_retirements.is_empty())
        {
            return Err(RetainedFamilyExecutionTransportError::InvalidPatchCombination);
        }
        if let Some(view) = self.pointer_view {
            view.validate()
                .map_err(|_| RetainedFamilyExecutionTransportError::InvalidPointerView)?;
            if !view.drawable() {
                return Err(RetainedFamilyExecutionTransportError::InvalidPointerView);
            }
        }
        if let Some(overlay) = self.selection_overlay {
            overlay.validate()?;
        }
        self.resource_retirements.validate()?;
        let mut seen = HashSet::with_capacity(self.family_states.len());
        for entry in &self.family_states {
            if !seen.insert(entry.object) {
                return Err(RetainedFamilyExecutionTransportError::DuplicateStateObject(
                    entry.object,
                ));
            }
            entry.state.validate()?;
            entry.validate_plan_identity()?;
        }
        for plan in &self.family_plans {
            plan.validate()?;
        }
        let mut occurrences = HashSet::with_capacity(self.transient_presentations.len());
        for object in &self.transient_presentations {
            if !occurrences.insert(object.occurrence_index) {
                return Err(
                    RetainedFamilyExecutionTransportError::DuplicateTransientOccurrence(
                        object.occurrence_index,
                    ),
                );
            }
        }
        Ok(())
    }

    pub fn replace_transient_presentations(
        &mut self,
        frame: &FrameState,
        objects: &[TransientPresentationOccurrence],
    ) -> Result<(), RetainedFamilyExecutionTransportError> {
        let next = objects
            .iter()
            .map(|object| RetainedTransientPresentationOccurrence::from_runtime(frame, object))
            .collect::<Result<Vec<_>, _>>()?;
        self.transient_presentations = next;
        self.validate()
    }
}

fn family_states_for_indices(
    frame: &RetainedFamilyFrame<'_>,
    indices: impl IntoIterator<Item = usize>,
) -> Result<Vec<RetainedFamilyExecutionObjectState>, RetainedFamilyExecutionTransportError> {
    if frame.family_animations.len() != frame.retained.objects.len() {
        return Err(RetainedFamilyExecutionTransportError::FrameShapeMismatch);
    }
    indices
        .into_iter()
        .map(|index| {
            let object = frame.retained.objects.get(index).ok_or(
                RetainedFamilyExecutionTransportError::InvalidObjectIndex(index),
            )?;
            RetainedFamilyExecutionObjectState::new(object.id, frame.family_animation(index))
        })
        .collect()
}

fn planned_family_states_for_indices(
    frame: &RetainedPlannedFamilyFrame<'_>,
    indices: impl IntoIterator<Item = usize>,
) -> Result<Vec<RetainedFamilyExecutionObjectState>, RetainedFamilyExecutionTransportError> {
    if frame.family_animations.len() != frame.retained.objects.len()
        || frame.family_plan_indices.len() != frame.retained.objects.len()
    {
        return Err(RetainedFamilyExecutionTransportError::FrameShapeMismatch);
    }
    indices
        .into_iter()
        .map(|index| {
            let object = frame.retained.objects.get(index).ok_or(
                RetainedFamilyExecutionTransportError::InvalidObjectIndex(index),
            )?;
            RetainedFamilyExecutionObjectState::planned(
                object.id,
                frame.family_animation(index),
                frame.family_plan_index(index),
            )
        })
        .collect()
}

/// Renderer-side family state paired with a resolved retained execution frame.
///
/// Snapshots replace plans/state only after the complete replacement validates.
/// Incrementals likewise validate all sparse updates before mutating live state.
#[derive(Clone, Debug, Default)]
pub struct InstalledRetainedFamilyExecutionState {
    states: Vec<Option<FamilyAnimationState>>,
    plan_indices: Vec<Option<u32>>,
    plans: Vec<RetainedFamilyAnimationPlan>,
    plan_objects: Vec<HashSet<ObjectId>>,
    active_indices: BTreeSet<usize>,
    initialized: bool,
}

pub(crate) enum PreparedInstalledFamilyUpdate {
    Snapshot(InstalledRetainedFamilyExecutionState),
    Incremental {
        frame_len: usize,
        added_plans: Vec<RetainedFamilyAnimationPlan>,
        added_plan_objects: Vec<HashSet<ObjectId>>,
        updates: Vec<ValidatedFamilyStateUpdate>,
    },
}

impl InstalledRetainedFamilyExecutionState {
    pub fn apply(
        &mut self,
        delta: &RetainedFamilyExecutionDeltaEnvelope,
        frame: &FrameState,
        texts: &(impl TextResourceLookup + ?Sized),
    ) -> Result<(), RetainedFamilyExecutionTransportError> {
        let object_indices = frame
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.id, index))
            .collect::<HashMap<_, _>>();
        let prepared = self.prepare_with_lookup(
            delta,
            frame.objects.len(),
            texts,
            |object| object_indices.get(&object).copied(),
            |object| {
                object_indices
                    .get(&object)
                    .map(|&index| &frame.objects[index])
            },
        )?;
        self.commit_prepared(prepared);
        Ok(())
    }

    pub(crate) fn prepare_with_lookup<'a>(
        &self,
        delta: &RetainedFamilyExecutionDeltaEnvelope,
        frame_len: usize,
        texts: &(impl TextResourceLookup + ?Sized),
        mut index_for_object: impl FnMut(ObjectId) -> Option<usize>,
        mut object_for_id: impl FnMut(ObjectId) -> Option<&'a noon_runtime::FrameObjectState>,
    ) -> Result<PreparedInstalledFamilyUpdate, RetainedFamilyExecutionTransportError> {
        delta.validate()?;
        if !delta.retained.snapshot && !self.initialized {
            return Err(RetainedFamilyExecutionTransportError::IncrementalBeforeSnapshot);
        }
        if !delta.retained.snapshot
            && (self.states.len() > frame_len || self.plan_indices.len() > frame_len)
        {
            return Err(RetainedFamilyExecutionTransportError::FrameShapeMismatch);
        }

        let added_plans = delta
            .family_plans
            .iter()
            .map(|plan| plan.install_with_object_lookup(texts, &mut object_for_id))
            .collect::<Result<Vec<_>, _>>()?;
        let added_plan_objects = delta
            .family_plans
            .iter()
            .map(|plan| {
                plan.bindings
                    .iter()
                    .map(|binding| binding.object)
                    .collect::<HashSet<_>>()
            })
            .collect::<Vec<_>>();

        if delta.retained.snapshot {
            let mut next = Self {
                states: vec![None; frame_len],
                plan_indices: vec![None; frame_len],
                plans: added_plans,
                plan_objects: added_plan_objects,
                active_indices: BTreeSet::new(),
                initialized: true,
            };
            let updates = validated_state_updates(
                &delta.family_states,
                frame_len,
                next.plans.len(),
                &mut index_for_object,
                |plan_index, object| {
                    next.plan_objects
                        .get(plan_index as usize)
                        .map(|objects| objects.contains(&object))
                },
            )?;
            next.apply_updates(updates);
            return Ok(PreparedInstalledFamilyUpdate::Snapshot(next));
        }

        let installed_count = self.plans.len();
        let plan_count = installed_count + added_plans.len();
        let updates = validated_state_updates(
            &delta.family_states,
            frame_len,
            plan_count,
            &mut index_for_object,
            |plan_index, object| {
                let index = plan_index as usize;
                if index < installed_count {
                    self.plan_objects
                        .get(index)
                        .map(|objects| objects.contains(&object))
                } else {
                    added_plan_objects
                        .get(index - installed_count)
                        .map(|objects| objects.contains(&object))
                }
            },
        )?;
        Ok(PreparedInstalledFamilyUpdate::Incremental {
            frame_len,
            added_plans,
            added_plan_objects,
            updates,
        })
    }

    pub(crate) fn commit_prepared(&mut self, prepared: PreparedInstalledFamilyUpdate) {
        match prepared {
            PreparedInstalledFamilyUpdate::Snapshot(next) => *self = next,
            PreparedInstalledFamilyUpdate::Incremental {
                frame_len,
                added_plans,
                added_plan_objects,
                updates,
            } => {
                self.states.resize(frame_len, None);
                self.plan_indices.resize(frame_len, None);
                self.plans.extend(added_plans);
                self.plan_objects.extend(added_plan_objects);
                self.apply_updates(updates);
            }
        }
    }

    fn apply_updates(&mut self, updates: Vec<ValidatedFamilyStateUpdate>) {
        for (index, state, plan_index) in updates {
            self.states[index] = state;
            self.plan_indices[index] = plan_index;
            if state.is_some() {
                self.active_indices.insert(index);
            } else {
                self.active_indices.remove(&index);
            }
        }
    }

    pub fn frame<'a>(
        &'a self,
        retained: &'a FrameState,
    ) -> Result<RetainedFamilyFrame<'a>, RetainedFamilyExecutionTransportError> {
        self.validate_frame_shape(retained)?;
        Ok(RetainedFamilyFrame {
            retained,
            family_animations: &self.states,
        })
    }

    pub fn planned_frame<'a>(
        &'a self,
        retained: &'a FrameState,
    ) -> Result<RetainedPlannedFamilyFrame<'a>, RetainedFamilyExecutionTransportError> {
        self.validate_frame_shape(retained)?;
        Ok(RetainedPlannedFamilyFrame {
            retained,
            family_animations: &self.states,
            family_plan_indices: &self.plan_indices,
        })
    }

    pub fn plans(&self) -> &[RetainedFamilyAnimationPlan] {
        &self.plans
    }

    pub fn active_indices(&self) -> &BTreeSet<usize> {
        &self.active_indices
    }

    /// Legacy convenience for callers that deliberately operate on one plan only.
    pub fn single_plan(
        &self,
    ) -> Result<Option<&RetainedFamilyAnimationPlan>, RetainedFamilyExecutionTransportError> {
        match self.plans.as_slice() {
            [] => Ok(None),
            [plan] => Ok(Some(plan)),
            plans => {
                Err(RetainedFamilyExecutionTransportError::MultiplePlansUnsupported(plans.len()))
            }
        }
    }

    fn validate_frame_shape(
        &self,
        retained: &FrameState,
    ) -> Result<(), RetainedFamilyExecutionTransportError> {
        if !self.initialized {
            return Err(RetainedFamilyExecutionTransportError::MissingSnapshot);
        }
        if self.states.len() != retained.objects.len()
            || self.plan_indices.len() != retained.objects.len()
        {
            return Err(RetainedFamilyExecutionTransportError::FrameShapeMismatch);
        }
        Ok(())
    }
}

fn validated_state_updates(
    entries: &[RetainedFamilyExecutionObjectState],
    frame_len: usize,
    plan_count: usize,
    mut index_for_object: impl FnMut(ObjectId) -> Option<usize>,
    mut plan_contains_object: impl FnMut(u32, ObjectId) -> Option<bool>,
) -> Result<Vec<ValidatedFamilyStateUpdate>, RetainedFamilyExecutionTransportError> {
    entries
        .iter()
        .map(|entry| {
            let index = index_for_object(entry.object).ok_or(
                RetainedFamilyExecutionTransportError::UnknownObject(entry.object),
            )?;
            if index >= frame_len {
                return Err(RetainedFamilyExecutionTransportError::InvalidObjectIndex(
                    index,
                ));
            }
            let state = entry.state.family_animation;
            let plan_index = match (state, entry.family_plan_index) {
                (None, _) => None,
                (Some(_), Some(plan_index)) => Some(plan_index),
                (Some(_), None) if plan_count == 1 => Some(0),
                (Some(_), None) => {
                    return Err(RetainedFamilyExecutionTransportError::MissingPlanIndex(
                        entry.object,
                    ));
                }
            };

            if let Some(plan_index) = plan_index {
                let owns_object = plan_contains_object(plan_index, entry.object).ok_or(
                    RetainedFamilyExecutionTransportError::InvalidPlanIndex {
                        object: entry.object,
                        plan_index,
                        plan_count,
                    },
                )?;
                if !owns_object {
                    return Err(
                        RetainedFamilyExecutionTransportError::PlanDoesNotOwnObject {
                            object: entry.object,
                            plan_index,
                        },
                    );
                }
            } else if state.is_some() {
                return Err(RetainedFamilyExecutionTransportError::StateWithoutPlan(
                    entry.object,
                ));
            }
            Ok((index, state, plan_index))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum RetainedFamilyExecutionTransportError {
    Resource(crate::RetainedResourceTransportError),
    Family(RetainedFamilyTransportError),
    ExpectedSnapshot,
    ExpectedIncremental,
    IncrementalBeforeSnapshot,
    MissingSnapshot,
    FrameShapeMismatch,
    InvalidPatchCombination,
    PlanSetShrank {
        published: usize,
        available: usize,
    },
    InvalidObjectIndex(usize),
    DuplicateStateObject(ObjectId),
    InvalidTransientAnchorIndex(usize),
    DuplicateTransientOccurrence(u32),
    UnsupportedTransientContent(u32),
    InvalidSelectionOverlay,
    InvalidPointerView,
    InvalidMotionBlur,
    UnknownTransientAnchor(ObjectId),
    UnknownObject(ObjectId),
    StateWithoutPlan(ObjectId),
    PlanIndexWithoutState(ObjectId),
    MissingPlanIndex(ObjectId),
    InvalidPlanIndex {
        object: ObjectId,
        plan_index: u32,
        plan_count: usize,
    },
    PlanDoesNotOwnObject {
        object: ObjectId,
        plan_index: u32,
    },
    MultiplePlansUnsupported(usize),
}

impl std::fmt::Display for RetainedFamilyExecutionTransportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resource(error) => error.fmt(formatter),
            Self::Family(error) => error.fmt(formatter),
            Self::ExpectedSnapshot => formatter
                .write_str("family execution snapshot requires a retained snapshot envelope"),
            Self::ExpectedIncremental => formatter
                .write_str("family execution incremental requires a retained incremental envelope"),
            Self::IncrementalBeforeSnapshot => formatter
                .write_str("retained family execution requires a snapshot before incrementals"),
            Self::MissingSnapshot => {
                formatter.write_str("retained family execution has no installed snapshot")
            }
            Self::FrameShapeMismatch => formatter
                .write_str("retained family state shape does not match retained frame objects"),
            Self::InvalidPatchCombination => formatter.write_str(
                "retained row patches require a nonstructural delta without resource or plan changes",
            ),
            Self::PlanSetShrank {
                published,
                available,
            } => write!(
                formatter,
                "retained family plan set shrank from {published} published plans to {available}"
            ),
            Self::InvalidObjectIndex(index) => {
                write!(formatter, "invalid retained family object index {index}")
            }
            Self::DuplicateStateObject(object) => write!(
                formatter,
                "retained family delta repeats object {}",
                object.get()
            ),
            Self::InvalidTransientAnchorIndex(index) => write!(
                formatter,
                "transient presentation anchor index {index} is outside the retained frame"
            ),
            Self::DuplicateTransientOccurrence(occurrence) => write!(
                formatter,
                "transient presentation occurrence {occurrence} is duplicated in one retained delta"
            ),
            Self::UnsupportedTransientContent(occurrence) => write!(
                formatter,
                "transient presentation occurrence {occurrence} requires unsupported retained text content"
            ),
            Self::InvalidMotionBlur => formatter.write_str("playback motion blur strength must be between 0 and 1"),
            Self::InvalidPointerView => formatter.write_str("pointer presentation view requires finite positive dimensions and a safe revision"),
            Self::InvalidSelectionOverlay => formatter.write_str(
                "selection overlay requires finite, nondegenerate analytic geometry and transform",
            ),
            Self::UnknownTransientAnchor(object) => write!(
                formatter,
                "transient presentation occurrence references unknown stable anchor {}",
                object.get()
            ),
            Self::UnknownObject(object) => write!(
                formatter,
                "retained family delta references unknown object {}",
                object.get()
            ),
            Self::StateWithoutPlan(object) => write!(
                formatter,
                "retained family state for object {} has no installed member plan",
                object.get()
            ),
            Self::PlanIndexWithoutState(object) => write!(
                formatter,
                "retained family object {} has a plan index without an active state",
                object.get()
            ),
            Self::MissingPlanIndex(object) => write!(
                formatter,
                "active retained family state for object {} does not identify an installed plan",
                object.get()
            ),
            Self::InvalidPlanIndex {
                object,
                plan_index,
                plan_count,
            } => write!(
                formatter,
                "retained family object {} references plan index {plan_index}, but only {plan_count} plans are installed",
                object.get()
            ),
            Self::PlanDoesNotOwnObject { object, plan_index } => write!(
                formatter,
                "retained family plan {plan_index} does not own object {}",
                object.get()
            ),
            Self::MultiplePlansUnsupported(count) => write!(
                formatter,
                "single-plan compatibility helper received {count} retained family plans"
            ),
        }
    }
}

impl std::error::Error for RetainedFamilyExecutionTransportError {}

impl From<crate::RetainedResourceTransportError> for RetainedFamilyExecutionTransportError {
    fn from(value: crate::RetainedResourceTransportError) -> Self {
        Self::Resource(value)
    }
}

impl From<RetainedFamilyTransportError> for RetainedFamilyExecutionTransportError {
    fn from(value: RetainedFamilyTransportError) -> Self {
        Self::Family(value)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use noon_core::{
        Camera2DState, FamilyAnimationMode, GeometryRef, ObjectContentRef, RateFunction, Style,
        TextResourceArena, Transform2D,
    };
    use noon_runtime::FrameObjectState;

    use super::*;
    use crate::{
        RetainedTransportObjectState, TransportObjectContent, TransportSlotId,
        RETAINED_EXECUTION_TRANSPORT_CHANNEL, RETAINED_EXECUTION_TRANSPORT_VERSION,
    };

    fn family_state(progress: f64) -> FamilyAnimationState {
        FamilyAnimationState {
            mode: FamilyAnimationMode::Reveal,
            overall_progress: progress,
            lag_ratio: 1.0,
            rate_function: RateFunction::Linear,
            reverse_rate_function: false,
            reverse_member_order: false,
        }
    }

    fn frame() -> FrameState {
        FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: vec![FrameObjectState {
                fill_paint: None,
                draw_enabled: true,
                effects: None,
                spatial: None,
                z_index: 0.0,
                id: ObjectId::new(7),
                content: ObjectContentRef::Geometry(GeometryRef::circle(1.0)),
                transform: Transform2D::IDENTITY,
                style: Style::default(),
                appearance: 1.0,
                text_bounds: None,
            }],
            presences: vec![true],
            reveals: vec![1.0],
            morphs: vec![0.0],
            render_geometries: vec![None],
            render_transforms: vec![None],
        }
    }

    fn retained(snapshot: bool, sequence: u64) -> RetainedExecutionDeltaEnvelope {
        RetainedExecutionDeltaEnvelope {
            primary_view: None,
            channel: RETAINED_EXECUTION_TRANSPORT_CHANNEL.to_owned(),
            protocol_version: RETAINED_EXECUTION_TRANSPORT_VERSION,
            session: 1,
            sequence,
            publication_context: noon_core::PublicationContext::default(),
            snapshot,
            time: 0.0,
            camera: Camera2DState::default(),
            inset_2d_views: Vec::new(),
            objects: vec![RetainedTransportObjectState {
                fill_paint: None,
                draw_enabled: true,
                slot: TransportSlotId {
                    slot: 0,
                    generation: 0,
                },
                order: 0,
                object: ObjectId::new(7),
                effects: Vec::new(),
                visibility: None,
                z_index: 0.0,
                content: TransportObjectContent::Geometry {
                    geometry: GeometryRef::circle(1.0),
                    resource: None,
                },
                transform: Transform2D::IDENTITY,
                spatial: None,
                style: Style::default(),
                appearance: 1.0,
                text_bounds: None,
                presence: true,
                reveal: 1.0,
                morph: 0.0,
                render_geometry: None,
                render_transform: None,
                render_geometry_resource: None,
            }],
            object_patches: Vec::new(),
            removed_slots: Vec::new(),
            painter_order: None,
        }
    }

    fn geometry_plan() -> RetainedFamilyAnimationPlan {
        let object = noon_runtime::FrameObjectState {
            fill_paint: None,
            draw_enabled: true,
            effects: None,
            spatial: None,
            z_index: 0.0,
            id: ObjectId::new(7),
            content: noon_core::ObjectContentRef::Geometry(GeometryRef::circle(1.0)),
            transform: noon_core::Transform2D::IDENTITY,
            style: noon_core::Style::default(),
            appearance: 1.0,
            text_bounds: None,
        };
        let mut semantics = noon_core::SemanticStore::new();
        let leaf = semantics.insert_authoring_object();
        let mut builder =
            noon_core::RetainedFamilyAnimationPlanBuilder::begin(&semantics, leaf).unwrap();
        builder
            .accept_leaf(leaf, object.id, &object.content, &TextResourceArena::new())
            .unwrap();
        builder.finish().unwrap()
    }

    fn family_snapshot(progress: f64) -> RetainedFamilyExecutionDeltaEnvelope {
        let retained_frame = frame();
        let states = [Some(family_state(progress))];
        let family_frame = RetainedFamilyFrame {
            retained: &retained_frame,
            family_animations: &states,
        };
        RetainedFamilyExecutionDeltaEnvelope::snapshot(
            retained(true, 0),
            &family_frame,
            std::slice::from_ref(&geometry_plan()),
        )
        .unwrap()
    }

    #[test]
    fn worker_carrier_requires_typed_header_body_identity_before_admission() {
        let delta = family_snapshot(0.5);
        let packet = delta.encode_worker_carrier().unwrap();
        assert_eq!(
            decode_worker_execution_delta_carrier(&packet).unwrap(),
            delta
        );

        let (header, body) = packet.split_once('\n').unwrap();
        let header: serde_json::Value = serde_json::from_str(header).unwrap();
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        for (field, value) in [
            ("channel", serde_json::json!("other")),
            ("session", serde_json::json!(delta.retained.session + 1)),
            ("sequence", serde_json::json!(delta.retained.sequence + 1)),
            ("snapshot", serde_json::json!(!delta.retained.snapshot)),
            (
                "pointer_view",
                serde_json::json!({"revision": 1, "width": 10.0, "height": 10.0}),
            ),
        ] {
            let mut mismatched = body.clone();
            mismatched[field] = value;
            let candidate = format!("{}\n{}", header, mismatched);
            assert!(
                decode_worker_execution_delta_carrier(&candidate)
                    .unwrap_err()
                    .contains("does not match"),
                "{field}"
            );
        }

        let mut invalid_resource = body;
        invalid_resource["resource_additions"] = serde_json::json!("invalid resource bundle");
        assert!(decode_worker_execution_delta_carrier(&format!(
            "{}\n{}",
            header, invalid_resource
        ))
        .unwrap_err()
        .contains("body is invalid"));
        assert!(
            decode_worker_execution_delta_carrier(&format!("{}\n{{", header))
                .unwrap_err()
                .contains("body is invalid")
        );
    }

    #[test]
    fn row_patch_cannot_arrive_with_new_family_plan() {
        let mut delta = family_snapshot(0.25);
        delta.retained.snapshot = false;
        delta.retained.sequence = 1;
        let row = &delta.retained.objects[0];
        delta
            .retained
            .object_patches
            .push(crate::RetainedTransportObjectPatch {
                slot: row.slot,
                object: row.object,
                transform: None,
                style: Some(row.style),
                morph: None,
                render_translation: None,
            });
        assert_eq!(
            delta.validate(),
            Err(RetainedFamilyExecutionTransportError::InvalidPatchCombination)
        );
    }

    #[test]
    fn transient_path_occurrence_round_trips_with_only_real_anchor_identity() {
        let path = noon_core::VectorPath::new()
            .move_to(noon_core::Vec2::new(-1.0, 0.0))
            .cubic_to(
                noon_core::Vec2::new(-0.5, 1.0),
                noon_core::Vec2::new(0.5, 1.0),
                noon_core::Vec2::new(1.0, 0.0),
            );
        let frame = frame();
        let occurrence = TransientPresentationOccurrence::new(
            0,
            7,
            TransientPresentationState {
                fill_paint: None,
                z_index: 0.0,
                content: ObjectContentRef::Geometry(GeometryRef::path(path.clone())),
                text_bounds: None,
                transform: Transform2D::IDENTITY,
                style: Style::default(),
                appearance: 0.5,
                presence: true,
                reveal: 1.0,
                morph: 0.25,
                render_geometry: Some(Arc::new(GeometryRef::path(path))),
                render_transform: None,
            },
        );
        let wire =
            RetainedTransientPresentationOccurrence::from_runtime(&frame, &occurrence).unwrap();
        assert_eq!(wire.anchor, ObjectId::new(7));
        assert_eq!(wire.occurrence_index, 7);
        assert!(matches!(
            wire.render_geometry,
            Some(GeometryRef::VectorPath(_))
        ));

        let installed = wire.install(0);
        assert_eq!(installed.anchor_object_index(), 0);
        assert_eq!(installed.occurrence_index(), 7);
        assert_eq!(installed.state().appearance, 0.5);
        assert!(matches!(
            installed.state().effective_render_geometry(),
            Some(GeometryRef::VectorPath(_))
        ));
    }

    #[test]
    fn transient_anchor_side_survives_worker_codec_and_slot_remapping() {
        for side in [
            noon_runtime::TransientAnchorSide::Before,
            noon_runtime::TransientAnchorSide::After,
        ] {
            let frame = frame();
            let occurrence = TransientPresentationOccurrence::new(
                0,
                9,
                TransientPresentationState {
                    fill_paint: None,
                    z_index: 0.0,
                    content: ObjectContentRef::Geometry(GeometryRef::circle(0.5)),
                    text_bounds: None,
                    transform: Transform2D::IDENTITY,
                    style: Style::default(),
                    appearance: 0.5,
                    presence: true,
                    reveal: 1.0,
                    morph: 0.0,
                    render_geometry: None,
                    render_transform: None,
                },
            )
            .with_anchor_side(side);
            let wire =
                RetainedTransientPresentationOccurrence::from_runtime(&frame, &occurrence).unwrap();
            let json = serde_json::to_string(&wire).unwrap();
            let decoded: RetainedTransientPresentationOccurrence =
                serde_json::from_str(&json).unwrap();
            assert_eq!(decoded.anchor, frame.objects[0].id);
            let installed = decoded.install(12);
            assert_eq!(installed.anchor_side(), side);
            assert_eq!(installed.anchor_object_index(), 12);
            assert_eq!(installed.occurrence_index(), 9);
            assert_eq!(installed.state(), occurrence.state());
        }
    }

    #[test]
    fn ordinary_retained_json_decodes_with_empty_family_sidecar() {
        let json = serde_json::to_string(&retained(true, 0)).unwrap();
        let decoded: RetainedFamilyExecutionDeltaEnvelope = serde_json::from_str(&json).unwrap();
        assert!(decoded.family_states.is_empty());
        assert!(decoded.family_plans.is_empty());
        decoded.validate().unwrap();
    }

    #[test]
    fn snapshot_installs_plan_and_incremental_none_clears_state() {
        let retained_frame = frame();
        let snapshot = family_snapshot(0.5);
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(!json.contains("glyph"));

        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(&snapshot, &retained_frame, &TextResourceArena::new())
            .unwrap();
        assert_eq!(
            installed
                .frame(&retained_frame)
                .unwrap()
                .family_animation(0),
            Some(family_state(0.5))
        );
        assert_eq!(
            installed
                .planned_frame(&retained_frame)
                .unwrap()
                .family_plan_index(0),
            Some(0),
            "legacy single-plan state receives deterministic compatibility index zero",
        );

        let cleared = [None];
        let cleared_frame = RetainedFamilyFrame {
            retained: &retained_frame,
            family_animations: &cleared,
        };
        let incremental = RetainedFamilyExecutionDeltaEnvelope::incremental(
            retained(false, 1),
            &cleared_frame,
            &FrameChanges::objects(vec![0]),
        )
        .unwrap();
        installed
            .apply(&incremental, &retained_frame, &TextResourceArena::new())
            .unwrap();
        assert_eq!(
            installed
                .frame(&retained_frame)
                .unwrap()
                .family_animation(0),
            None
        );
        assert_eq!(
            installed
                .planned_frame(&retained_frame)
                .unwrap()
                .family_plan_index(0),
            None
        );
    }

    #[test]
    fn plural_state_requires_and_validates_exact_plan_identity() {
        let retained_frame = frame();
        let plan = geometry_plan();
        let snapshot = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(true, 0),
            family_states: vec![RetainedFamilyExecutionObjectState::planned(
                ObjectId::new(7),
                Some(family_state(0.5)),
                Some(1),
            )
            .unwrap()],
            family_plans: vec![
                RetainedFamilyPlanTransport::from_plan(&plan),
                RetainedFamilyPlanTransport::from_plan(&plan),
            ],
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(&snapshot, &retained_frame, &TextResourceArena::new())
            .unwrap();
        assert_eq!(
            installed
                .planned_frame(&retained_frame)
                .unwrap()
                .family_plan_index(0),
            Some(1)
        );

        let missing = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(false, 1),
            family_states: vec![RetainedFamilyExecutionObjectState::new(
                ObjectId::new(7),
                Some(family_state(0.25)),
            )
            .unwrap()],
            family_plans: Vec::new(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        assert_eq!(
            installed
                .apply(&missing, &retained_frame, &TextResourceArena::new())
                .unwrap_err(),
            RetainedFamilyExecutionTransportError::MissingPlanIndex(ObjectId::new(7))
        );
    }

    #[test]
    fn incremental_plan_append_installs_before_resolving_sparse_state() {
        let retained_frame = frame();
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(
                &family_snapshot(0.5),
                &retained_frame,
                &TextResourceArena::new(),
            )
            .unwrap();

        let appended = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(false, 1),
            family_states: vec![RetainedFamilyExecutionObjectState::planned(
                ObjectId::new(7),
                Some(family_state(0.25)),
                Some(1),
            )
            .unwrap()],
            family_plans: vec![RetainedFamilyPlanTransport::from_plan(&geometry_plan())],
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        installed
            .apply(&appended, &retained_frame, &TextResourceArena::new())
            .unwrap();
        assert_eq!(installed.plans().len(), 2);
        assert_eq!(
            installed
                .planned_frame(&retained_frame)
                .unwrap()
                .family_plan_index(0),
            Some(1)
        );
    }

    #[test]
    fn sparse_prepare_visits_only_changed_state_and_added_plan_leaf() {
        let retained_frame = frame();
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(
                &family_snapshot(0.5),
                &retained_frame,
                &TextResourceArena::new(),
            )
            .unwrap();
        let appended = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(false, 1),
            family_states: vec![RetainedFamilyExecutionObjectState::planned(
                ObjectId::new(7),
                Some(family_state(0.25)),
                Some(1),
            )
            .unwrap()],
            family_plans: vec![RetainedFamilyPlanTransport::from_plan(&geometry_plan())],
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        let index_lookups = Cell::new(0);
        let object_lookups = Cell::new(0);
        let prepared = installed
            .prepare_with_lookup(
                &appended,
                retained_frame.objects.len(),
                &TextResourceArena::new(),
                |object| {
                    index_lookups.set(index_lookups.get() + 1);
                    (object == ObjectId::new(7)).then_some(0)
                },
                |object| {
                    object_lookups.set(object_lookups.get() + 1);
                    (object == ObjectId::new(7)).then_some(&retained_frame.objects[0])
                },
            )
            .unwrap();

        assert_eq!(index_lookups.get(), 1);
        assert_eq!(object_lookups.get(), 1);
        assert_eq!(
            installed.plans().len(),
            1,
            "prepare does not mutate live plans"
        );
        installed.commit_prepared(prepared);
        assert_eq!(installed.plans().len(), 2);
        assert_eq!(
            installed
                .planned_frame(&retained_frame)
                .unwrap()
                .family_plan_index(0),
            Some(1)
        );
    }

    #[test]
    fn failed_incremental_plan_append_preserves_installed_plan_and_state() {
        let retained_frame = frame();
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(
                &family_snapshot(0.5),
                &retained_frame,
                &TextResourceArena::new(),
            )
            .unwrap();
        let invalid = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(false, 1),
            family_states: Vec::new(),
            family_plans: vec![RetainedFamilyPlanTransport {
                target: noon_core::SemanticNodeId::new(1, 0),
                bindings: Vec::new(),
                global_span: None,
            }],
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };

        assert!(installed
            .apply(&invalid, &retained_frame, &TextResourceArena::new())
            .is_err());
        assert_eq!(installed.plans().len(), 1);
        assert_eq!(
            installed
                .frame(&retained_frame)
                .unwrap()
                .family_animation(0),
            Some(family_state(0.5))
        );
    }

    #[test]
    fn unplanned_active_state_fails_closed() {
        let bad = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(false, 1),
            family_states: vec![RetainedFamilyExecutionObjectState::new(
                ObjectId::new(7),
                Some(family_state(0.5)),
            )
            .unwrap()],
            family_plans: Vec::new(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(
                &RetainedFamilyExecutionDeltaEnvelope {
                    retained: retained(true, 0),
                    family_states: Vec::new(),
                    family_plans: Vec::new(),
                    resource_additions: None,
                    resource_retirements: RetainedResourceRetirements::default(),
                    transient_presentations: Vec::new(),
                    selection_overlay: None,
                    pointer_view: None,
                    playback_motion_blur: 0.0,
                },
                &frame(),
                &TextResourceArena::new(),
            )
            .unwrap();
        assert_eq!(
            installed
                .apply(&bad, &frame(), &TextResourceArena::new())
                .unwrap_err(),
            RetainedFamilyExecutionTransportError::MissingPlanIndex(ObjectId::new(7))
        );
    }

    #[test]
    fn failed_snapshot_does_not_replace_installed_family_state() {
        let retained_frame = frame();
        let mut installed = InstalledRetainedFamilyExecutionState::default();
        installed
            .apply(
                &family_snapshot(0.5),
                &retained_frame,
                &TextResourceArena::new(),
            )
            .unwrap();

        let invalid = RetainedFamilyExecutionDeltaEnvelope {
            retained: retained(true, 0),
            family_states: vec![RetainedFamilyExecutionObjectState::new(
                ObjectId::new(7),
                Some(family_state(0.25)),
            )
            .unwrap()],
            family_plans: Vec::new(),
            resource_additions: None,
            resource_retirements: RetainedResourceRetirements::default(),
            transient_presentations: Vec::new(),
            selection_overlay: None,
            pointer_view: None,
            playback_motion_blur: 0.0,
        };
        assert_eq!(
            installed
                .apply(&invalid, &retained_frame, &TextResourceArena::new())
                .unwrap_err(),
            RetainedFamilyExecutionTransportError::MissingPlanIndex(ObjectId::new(7))
        );
        assert!(installed.single_plan().unwrap().is_some());
        assert_eq!(
            installed
                .frame(&retained_frame)
                .unwrap()
                .family_animation(0),
            Some(family_state(0.5))
        );
    }
}
