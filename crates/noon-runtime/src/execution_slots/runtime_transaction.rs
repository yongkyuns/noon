use noon_compile::{
    CompilePatchError, CompiledResources, ExecutionMutationTransaction, ExecutionPatch,
};
use noon_core::{
    ExecutionRevision, FrameEpoch, ObjectId, PublicationContext, ReactiveValue, SceneRevision,
    SignalId, Transform2D,
};
use std::collections::HashSet;

use crate::{
    apply_effective_property_to_row, frame_row_mut, FrameObjectState, FrameRowState, FrameState,
    PreparedEffectivePropertyBatch, PreparedFrameCommitError, PreparedFrameEvaluation,
    SceneInstance,
};

/// Retain the final value write in each region bounded by structural/timeline
/// edits. The caller must preflight all writes, including superseded ones.
pub(super) fn final_value_writes(
    transaction: &ExecutionMutationTransaction,
) -> Vec<&ExecutionPatch> {
    let mut final_writes = HashSet::new();
    let mut retained = Vec::with_capacity(transaction.mutations().len());
    for patch in transaction.mutations().iter().rev() {
        match patch {
            ExecutionPatch::SetContent { object, .. }
            | ExecutionPatch::SetTransform { object, .. }
            | ExecutionPatch::SetSemanticTransform { object, .. }
            | ExecutionPatch::SetSpatialState { object, .. }
            | ExecutionPatch::SetStyle { object, .. }
            | ExecutionPatch::SetEffects { object, .. } => {
                let lane = match patch {
                    ExecutionPatch::SetContent { .. } => 0,
                    ExecutionPatch::SetTransform { .. }
                    | ExecutionPatch::SetSemanticTransform { .. } => 1,
                    ExecutionPatch::SetSpatialState { .. } => 1,
                    ExecutionPatch::SetStyle { .. } => 2,
                    ExecutionPatch::SetEffects { .. } => 3,
                    _ => unreachable!(),
                };
                if !final_writes.insert((*object, lane)) {
                    continue;
                }
            }
            _ => final_writes.clear(),
        }
        retained.push(patch);
    }
    retained.reverse();
    retained
}

#[derive(Clone, Debug, PartialEq)]
pub enum AuthoredPublicationError {
    StalePublication {
        expected: PublicationContext,
        actual: PublicationContext,
    },
    InvalidSceneRevision {
        current: SceneRevision,
        proposed: SceneRevision,
    },
    ExecutionRevisionExhausted(ExecutionRevision),
    FrameEpochExhausted(FrameEpoch),
    StaleEffectiveCarryForward,
    InvalidTransientGlowLifecycle,
    StrokeFlowDriverConflict {
        object: ObjectId,
    },
    Evaluation(crate::EvaluationError),
    PreparedFrame(PreparedFrameCommitError),
    Compile(CompilePatchError),
}

/// Reserved revision transition for an authored mutation whose derived execution
/// change is owned by the enclosing execution session rather than object patches.
#[derive(Clone, Copy, Debug)]
pub struct PreparedAuthoredPlanChange {
    runtime: crate::RuntimeIdentity,
    expected: PublicationContext,
    scene_revision: SceneRevision,
    execution_revision: ExecutionRevision,
    frame_epoch: FrameEpoch,
    scalar_timeline: bool,
}

/// A fully validated authored plan revision plus a sparse reactive update at the
/// current frame. The semantic owner prepares this before committing its matching
/// timeline entry, then applies both under one publication context.
#[derive(Clone, Debug)]
pub struct PreparedAuthoredReactivePlanChange {
    plan: PreparedAuthoredPlanChange,
    frame: PreparedFrameEvaluation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExecutionPublicationPurpose {
    Authored,
    TransientGlowLifecycle,
}

impl std::fmt::Display for AuthoredPublicationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StalePublication { expected, actual } => write!(
                formatter,
                "expected publication context {expected:?}, found {actual:?}"
            ),
            Self::InvalidSceneRevision { current, proposed } => write!(
                formatter,
                "authored publication scene revision must remain at {current:?} or advance once, got {proposed:?}"
            ),
            Self::ExecutionRevisionExhausted(revision) => {
                write!(formatter, "execution revision exhausted after {revision:?}")
            }
            Self::FrameEpochExhausted(epoch) => {
                write!(formatter, "frame epoch exhausted after {epoch:?}")
            }
            Self::StaleEffectiveCarryForward => formatter.write_str(
                "effective carry-forward does not belong to the current runtime publication",
            ),
            Self::InvalidTransientGlowLifecycle => formatter.write_str(
                "transient glow lifecycle requires neutral attachment enrollment or exact unadopted retirement",
            ),
            Self::StrokeFlowDriverConflict { object } => write!(
                formatter,
                "stroke flow on {object:?} conflicts with an active width or shape driver; complete the driver before editing the pattern or its width"
            ),
            Self::Evaluation(error) => error.fmt(formatter),
            Self::PreparedFrame(error) => error.fmt(formatter),
            Self::Compile(error) => write!(formatter, "authored transaction failed: {error}"),
        }
    }
}

impl std::error::Error for AuthoredPublicationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Evaluation(error) => Some(error),
            Self::PreparedFrame(error) => Some(error),
            Self::Compile(error) => Some(error),
            _ => None,
        }
    }
}

impl From<CompilePatchError> for AuthoredPublicationError {
    fn from(value: CompilePatchError) -> Self {
        Self::Compile(value)
    }
}

impl SceneInstance {
    pub fn prepare_authored_plan_change(
        &self,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<PreparedAuthoredPlanChange, AuthoredPublicationError> {
        self.require_replay_writable()?;
        let current = self.publication_context();
        if expected != current {
            return Err(AuthoredPublicationError::StalePublication {
                expected,
                actual: current,
            });
        }
        if current.scene_revision().checked_next() != Some(scene_revision) {
            return Err(AuthoredPublicationError::InvalidSceneRevision {
                current: current.scene_revision(),
                proposed: scene_revision,
            });
        }
        let execution_revision = current.execution_revision().checked_next().ok_or(
            AuthoredPublicationError::ExecutionRevisionExhausted(current.execution_revision()),
        )?;
        let frame_epoch = current.frame_epoch().checked_next().ok_or(
            AuthoredPublicationError::FrameEpochExhausted(current.frame_epoch()),
        )?;
        Ok(PreparedAuthoredPlanChange {
            runtime: self.runtime_identity(),
            expected,
            scene_revision,
            execution_revision,
            frame_epoch,
            scalar_timeline: false,
        })
    }

    pub fn apply_prepared_authored_plan_change(
        &mut self,
        prepared: PreparedAuthoredPlanChange,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.require_replay_writable()?;
        let current = self.publication_context();
        if prepared.runtime != self.runtime_identity() || prepared.expected != current {
            return Err(AuthoredPublicationError::StalePublication {
                expected: prepared.expected,
                actual: current,
            });
        }
        if !prepared.scalar_timeline {
            self.invalidate_replay_domain();
        }
        self.publication = PublicationContext::new(
            prepared.scene_revision,
            prepared.execution_revision,
            prepared.frame_epoch,
        );
        Ok(&self.frame)
    }

    /// A scalar extension is proven by the compiler-derived, runtime-pinned schedule append.
    fn prepare_scalar_timeline_plan_change(
        &self,
        expected: PublicationContext,
        scene_revision: SceneRevision,
        timeline: &crate::PreparedSignalTimelineAppend,
    ) -> Result<PreparedAuthoredPlanChange, AuthoredPublicationError> {
        if timeline.runtime != self.runtime_identity() || timeline.current != self.frame.time {
            return Err(AuthoredPublicationError::StaleEffectiveCarryForward);
        }
        let mut plan = self.prepare_authored_plan_change(expected, scene_revision)?;
        plan.scalar_timeline = true;
        Ok(plan)
    }

    /// Only current-time authored Holds can authorize a persistent scalar input update.
    pub fn prepare_scalar_timeline_value_change(
        &mut self,
        expected: PublicationContext,
        scene_revision: SceneRevision,
        timeline: &crate::PreparedSignalTimelineAppend,
    ) -> Result<PreparedAuthoredReactivePlanChange, AuthoredPublicationError> {
        let plan = self.prepare_scalar_timeline_plan_change(expected, scene_revision, timeline)?;
        let inputs = timeline
            .entries
            .iter()
            .map(|entry| match entry {
                noon_compile::CompiledScalarSignalTimelineEntry::Hold(hold)
                    if hold.start_time() == self.frame.time =>
                {
                    Ok((hold.execution_signal(), ReactiveValue::Scalar(hold.value())))
                }
                _ => Err(AuthoredPublicationError::StaleEffectiveCarryForward),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut prepared =
            self.prepare_authored_reactive_plan_change(expected, scene_revision, &inputs)?;
        prepared.plan = plan;
        prepared.frame.authored_scalar_inputs = true;
        Ok(prepared)
    }

    /// Prepare one current-time reactive value change and the authored plan
    /// revision that makes it persistent. Work is limited to the dirty reactive
    /// dependency closure; neither the scene nor the runtime is cloned.
    pub fn prepare_authored_reactive_plan_change(
        &mut self,
        expected: PublicationContext,
        scene_revision: SceneRevision,
        inputs: &[(SignalId, ReactiveValue)],
    ) -> Result<PreparedAuthoredReactivePlanChange, AuthoredPublicationError> {
        let plan = self.prepare_authored_plan_change(expected, scene_revision)?;
        let time = self.frame.time;
        let frame = self
            .prepare_advance_to_with_reactive_inputs(time, inputs)
            .map_err(AuthoredPublicationError::Evaluation)?;
        let effective = PreparedEffectivePropertyBatch {
            runtime: self.identity,
            expected,
            writes: Vec::new(),
        };
        self.preflight_prepared_frame_commit(&frame, &effective)
            .map_err(AuthoredPublicationError::PreparedFrame)?;
        Ok(PreparedAuthoredReactivePlanChange { plan, frame })
    }

    /// Publish one preflighted persistent reactive value and its authored plan
    /// revision. The caller holds exclusive semantic/runtime ownership across its
    /// infallible semantic commit and this synchronous derived commit.
    pub fn apply_prepared_authored_reactive_plan_change(
        &mut self,
        prepared: PreparedAuthoredReactivePlanChange,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        let current = self.publication_context();
        if prepared.plan.runtime != self.runtime_identity() || prepared.plan.expected != current {
            return Err(AuthoredPublicationError::StalePublication {
                expected: prepared.plan.expected,
                actual: current,
            });
        }
        let effective = PreparedEffectivePropertyBatch {
            runtime: self.identity,
            expected: current,
            writes: Vec::new(),
        };
        self.commit_prepared_frame(prepared.frame, effective)
            .map_err(AuthoredPublicationError::PreparedFrame)?;
        self.publication = PublicationContext::new(
            prepared.plan.scene_revision,
            prepared.plan.execution_revision,
            prepared.plan.frame_epoch,
        );
        Ok(&self.frame)
    }

    pub fn preflight_effective_carry_forward(
        &self,
        effective: &PreparedEffectivePropertyBatch,
        expected: PublicationContext,
    ) -> Result<(), AuthoredPublicationError> {
        if expected != self.publication_context()
            || effective.runtime != self.identity
            || effective.expected != expected
        {
            return Err(AuthoredPublicationError::StaleEffectiveCarryForward);
        }
        Ok(())
    }

    /// Resolve one live object through the stable execution index without scanning
    /// unrelated frame objects. Removed objects have no live index entry.
    pub fn effective_object(&self, id: ObjectId) -> Option<&FrameObjectState> {
        let object_index = self.compiled.object_index(id)? as usize;
        self.frame.objects.get(object_index)
    }

    /// Resolve one live execution object to its current effective transform.
    ///
    /// The stable compiled object index is used to address the corresponding frame
    /// slot directly; callers do not scan renderer-facing frame objects by identity.
    pub fn effective_transform(&self, id: ObjectId) -> Option<Transform2D> {
        self.effective_object(id).map(|object| object.transform)
    }

    /// Finish every fallible runtime check available before transaction-local
    /// semantic identities are assigned. `transaction` contains value edits and
    /// conservative removals; `additional_objects` reserves append-only rows.
    pub fn preflight_authored_transaction_shape(
        &self,
        transaction: &ExecutionMutationTransaction,
        expected: PublicationContext,
        scene_revision: SceneRevision,
        additional_objects: usize,
        structural_change_possible: bool,
    ) -> Result<(), AuthoredPublicationError> {
        self.preflight_authored_transaction_shape_with_resources(
            transaction,
            &CompiledResources::default(),
            expected,
            scene_revision,
            additional_objects,
            structural_change_possible,
        )
    }

    pub fn preflight_authored_transaction_shape_with_resources(
        &self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: &CompiledResources,
        expected: PublicationContext,
        scene_revision: SceneRevision,
        additional_objects: usize,
        structural_change_possible: bool,
    ) -> Result<(), AuthoredPublicationError> {
        self.require_replay_writable()?;
        let current = self.publication_context();
        if expected != current {
            return Err(AuthoredPublicationError::StalePublication {
                expected,
                actual: current,
            });
        }
        let scene_changed = scene_revision != current.scene_revision();
        if scene_changed && current.scene_revision().checked_next() != Some(scene_revision) {
            return Err(AuthoredPublicationError::InvalidSceneRevision {
                current: current.scene_revision(),
                proposed: scene_revision,
            });
        }
        self.compiled
            .preflight_execution_transaction_with_resources(transaction, resource_additions)?;
        self.preflight_stroke_flow_value_edits(transaction)?;
        self.compiled.preflight_object_appends(additional_objects)?;
        let execution_change_possible = structural_change_possible
            || final_value_writes(transaction)
                .into_iter()
                .any(|patch| self.compiled.patch_changes_execution(patch));
        if execution_change_possible && current.execution_revision().checked_next().is_none() {
            return Err(AuthoredPublicationError::ExecutionRevisionExhausted(
                current.execution_revision(),
            ));
        }
        if (scene_changed || execution_change_possible)
            && current.frame_epoch().checked_next().is_none()
        {
            return Err(AuthoredPublicationError::FrameEpochExhausted(
                current.frame_epoch(),
            ));
        }
        Ok(())
    }

    /// Publish one already-authored mutation transaction atomically into the runtime.
    ///
    /// The compiled scene preflights the complete transaction against staged
    /// identity/channel metadata before any frame-visible mutation occurs. Once that
    /// succeeds, each existing patch application is infallible by the compiled
    /// preflight contract, so no partially applied transaction can escape this call.
    pub fn apply_execution_transaction(
        &mut self,
        transaction: &ExecutionMutationTransaction,
    ) -> Result<&FrameState, CompilePatchError> {
        self.require_replay_writable()?;
        self.compiled.preflight_execution_transaction(transaction)?;
        let final_writes = final_value_writes(transaction);
        let changed = self.apply_preflighted_transaction(&final_writes);
        if changed {
            self.publish_execution_change();
        }
        Ok(&self.frame)
    }

    /// Atomically publish an authored semantic revision and its prepared executable edits.
    ///
    /// `expected` pins the complete live context observed by the caller. The supplied
    /// scene revision may remain current for execution-only work or advance by exactly
    /// one for a committed authored transaction. All compile validation and revision
    /// capacity checks finish before the first runtime write.
    pub fn apply_authored_execution_transaction(
        &mut self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: CompiledResources,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.apply_authored_execution_transaction_with_effective(
            transaction,
            resource_additions,
            None,
            expected,
            scene_revision,
        )
    }

    /// Publish authored execution changes and a sparse already-validated effective
    /// carry-forward under one frame epoch. This is used by segment completion so
    /// releasing a timeline driver cannot expose a base-only frame between the
    /// authored endpoint and a continuing host callback value.
    pub fn apply_authored_execution_transaction_with_effective(
        &mut self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: CompiledResources,
        effective: Option<PreparedEffectivePropertyBatch>,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.apply_authored_execution_transaction_with_frame(
            transaction,
            resource_additions,
            effective,
            None,
            expected,
            scene_revision,
        )
    }

    /// Publish a prepared callback/input frame, persistent semantic changes and
    /// final effective writes under one context. Both proofs are checked before
    /// any scheduler, resource, frame or compiled state changes.
    pub fn apply_authored_execution_transaction_with_frame(
        &mut self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: CompiledResources,
        effective: Option<PreparedEffectivePropertyBatch>,
        frame: Option<PreparedFrameEvaluation>,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.apply_execution_transaction_with_frame(
            ExecutionPublicationPurpose::Authored,
            transaction,
            resource_additions,
            effective,
            frame,
            expected,
            scene_revision,
        )
    }

    /// Validate the narrow lifecycle classification before the semantic owner
    /// commits. Ordinary transaction, revision, and prepared-frame preflights
    /// still apply at the shared publication boundary.
    pub fn preflight_transient_glow_lifecycle_transaction(
        &self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: &CompiledResources,
    ) -> Result<(), AuthoredPublicationError> {
        self.require_replay_writable()?;
        if resource_additions != &CompiledResources::default() {
            return Err(AuthoredPublicationError::InvalidTransientGlowLifecycle);
        }
        let mut objects = HashSet::with_capacity(transaction.mutations().len());
        for patch in transaction.mutations() {
            let ExecutionPatch::SetEffectStack {
                object,
                expected,
                effects: next,
            } = patch
            else {
                return Err(AuthoredPublicationError::InvalidTransientGlowLifecycle);
            };
            if !objects.insert(*object) {
                // A remove/add pair is a replacement, not one lifetime suffix.
                return Err(AuthoredPublicationError::InvalidTransientGlowLifecycle);
            }
            let index = self
                .compiled
                .object_index(*object)
                .ok_or(CompilePatchError::UnknownObject(*object))? as usize;
            let compiled = &self.compiled.objects()[index];
            let current = compiled.effects.as_deref();
            let effective = self.frame.objects[index].effects.as_deref();
            let old_ids = current.map_or(&[][..], |stack| stack.attachments());
            let effective_ids = effective.map_or(&[][..], |stack| stack.attachments());
            let next_ids = next.as_ref().map_or(&[][..], |stack| stack.attachments());
            let neutral = |effect: noon_compile::CompiledEffect| {
                effect
                    .definition
                    .as_glow()
                    .is_some_and(|glow| glow.intensity() == 0.0)
            };
            let valid = old_ids == expected.as_ref()
                && effective_ids == old_ids
                && if next_ids.len() == old_ids.len() + 1 {
                    // Enrollment adds one neutral binding after unchanged survivors.
                    next_ids.starts_with(old_ids)
                        && next.as_ref().is_some_and(|stack| {
                            stack.iter().take(old_ids.len()).all(|effect| {
                                current.and_then(|old| old.get(effect.attachment)) == Some(effect)
                            }) && stack.iter().last().is_some_and(neutral)
                        })
                } else if old_ids.len() == next_ids.len() + 1 {
                    let removed: Vec<_> = old_ids
                        .iter()
                        .copied()
                        .filter(|id| !next_ids.contains(id))
                        .collect();
                    removed.as_slice().first().is_some_and(|&attachment| {
                        removed.len() == 1
                            && old_ids
                                .iter()
                                .copied()
                                .filter(|id| *id != attachment)
                                .eq(next_ids.iter().copied())
                            && current
                                .and_then(|stack| stack.get(attachment))
                                .is_some_and(neutral)
                            && next.as_ref().is_none_or(|stack| {
                                stack.iter().all(|effect| {
                                    current.and_then(|old| old.get(effect.attachment))
                                        == Some(effect)
                                })
                            })
                            && current.and_then(|stack| stack.get(attachment)).is_some_and(
                                |effect| {
                                    effect.parameter_properties().all(|property| {
                                        self.compiled
                                            .channel_tracks(
                                                noon_compile::CompiledChannelKey::effect(
                                                    index as u32,
                                                    property,
                                                    attachment,
                                                ),
                                            )
                                            .is_empty()
                                    })
                                },
                            )
                            && self.transient_glow_attachment(*object) == Some((attachment, true))
                    })
                } else {
                    false
                };
            if !valid {
                return Err(AuthoredPublicationError::InvalidTransientGlowLifecycle);
            }
        }
        Ok(())
    }

    /// Publish only an already-admitted temporary glow attachment lifetime.
    /// Classification is rechecked at the actual commit, so a caller cannot
    /// preserve immutable admission by labelling an ordinary edit as transient.
    pub fn apply_transient_glow_lifecycle_transaction_with_frame(
        &mut self,
        transaction: &ExecutionMutationTransaction,
        resource_additions: CompiledResources,
        effective: Option<PreparedEffectivePropertyBatch>,
        frame: Option<PreparedFrameEvaluation>,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.apply_execution_transaction_with_frame(
            ExecutionPublicationPurpose::TransientGlowLifecycle,
            transaction,
            resource_additions,
            effective,
            frame,
            expected,
            scene_revision,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_execution_transaction_with_frame(
        &mut self,
        purpose: ExecutionPublicationPurpose,
        transaction: &ExecutionMutationTransaction,
        resource_additions: CompiledResources,
        effective: Option<PreparedEffectivePropertyBatch>,
        frame: Option<PreparedFrameEvaluation>,
        expected: PublicationContext,
        scene_revision: SceneRevision,
    ) -> Result<&FrameState, AuthoredPublicationError> {
        self.require_replay_writable()?;
        if purpose == ExecutionPublicationPurpose::TransientGlowLifecycle {
            self.preflight_transient_glow_lifecycle_transaction(transaction, &resource_additions)?;
        }
        let current = self.publication_context();
        if expected != current {
            return Err(AuthoredPublicationError::StalePublication {
                expected,
                actual: current,
            });
        }

        let scene_changed = scene_revision != current.scene_revision();
        if scene_changed && current.scene_revision().checked_next() != Some(scene_revision) {
            return Err(AuthoredPublicationError::InvalidSceneRevision {
                current: current.scene_revision(),
                proposed: scene_revision,
            });
        }

        self.compiled
            .preflight_execution_transaction_with_resources(transaction, &resource_additions)?;
        if let Some(effective) = effective.as_ref() {
            self.preflight_effective_carry_forward(effective, current)?;
        }
        let empty = PreparedEffectivePropertyBatch {
            runtime: self.identity,
            expected: current,
            writes: Vec::new(),
        };
        if let Some(frame) = frame.as_ref() {
            self.preflight_prepared_frame_commit(frame, &empty)
                .map_err(AuthoredPublicationError::PreparedFrame)?;
        }
        let final_writes = final_value_writes(transaction);
        let execution_changed = final_writes
            .iter()
            .any(|patch| self.compiled.patch_changes_execution(patch));
        let next_execution = if execution_changed {
            Some(current.execution_revision().checked_next().ok_or(
                AuthoredPublicationError::ExecutionRevisionExhausted(current.execution_revision()),
            )?)
        } else {
            None
        };
        let effective_changed = effective.as_ref().is_some_and(|batch| !batch.is_empty());
        let mut frame_changed = scene_changed || execution_changed || effective_changed;
        let next_frame = if frame_changed
            || frame
                .as_ref()
                .is_some_and(|frame| self.prepared_frame_may_change(frame))
        {
            Some(current.frame_epoch().checked_next().ok_or(
                AuthoredPublicationError::FrameEpochExhausted(current.frame_epoch()),
            )?)
        } else {
            None
        };

        // This is input-time lifetime work, never an authored replay event.
        // Do not invalidate an open history until every fallible check passed.
        if purpose == ExecutionPublicationPurpose::TransientGlowLifecycle && !transaction.is_empty()
        {
            self.invalidate_replay_input();
        }
        let preserve_immutable_admission = purpose
            == ExecutionPublicationPurpose::TransientGlowLifecycle
            && current.execution_revision() == self.immutable_playback_revision;
        if let Some(frame) = frame {
            frame_changed |= self
                .commit_prepared_frame_unpublished(frame, empty)
                .expect("prepared frame remains valid during synchronous authored commit");
        }
        if effective_changed {
            self.invalidate_replay_domain();
        }
        let mut affected = HashSet::new();
        if effective.is_some() {
            for patch in transaction.mutations() {
                let object = match patch {
                    ExecutionPatch::SetContent { object, .. }
                    | ExecutionPatch::SetTransform { object, .. }
                    | ExecutionPatch::SetSemanticTransform { object, .. }
                    | ExecutionPatch::SetSpatialState { object, .. }
                    | ExecutionPatch::SetStyle { object, .. }
                    | ExecutionPatch::SetEffects { object, .. }
                    | ExecutionPatch::SetEffectStack { object, .. }
                    | ExecutionPatch::ReconcileTrack { object, .. } => Some(*object),
                    _ => None,
                };
                if let Some(index) = object.and_then(|object| self.compiled.object_index(object)) {
                    affected.insert(index as usize);
                }
            }
            if let Some(effective) = effective.as_ref() {
                affected.extend(effective.writes.iter().map(|(index, _)| *index));
            }
        }
        let before_rows = affected
            .iter()
            .copied()
            .map(|index| {
                (
                    index,
                    FrameRowState::from_frame(&self.frame, index),
                    self.changes.contains_object(index),
                    self.spatial_changes.contains_object(index),
                )
            })
            .collect::<Vec<_>>();

        self.compiled.merge_prepared_resources(resource_additions);
        let applied_execution_change = self.apply_preflighted_transaction(&final_writes);
        debug_assert_eq!(applied_execution_change, execution_changed);
        if let Some(effective) = effective {
            for (object_index, write) in effective.writes {
                // A structural removal wins over the phase's earlier effective
                // assignment. Never revive a retired row or transfer a write to
                // a newly admitted incarnation of the same execution identity.
                if self.compiled.object_index(write.object()) != Some(object_index as u32) {
                    continue;
                }
                apply_effective_property_to_row(
                    frame_row_mut(&mut self.frame, object_index),
                    write,
                );
                self.effective_driver_rows.insert(object_index);
                self.mark_changed(object_index);
            }
        }
        for (index, before, was_changed, was_spatially_changed) in before_rows {
            if before.differs_from_frame(&self.frame, index) {
                continue;
            }
            if !was_changed {
                self.changes.remove_unchanged_object(index);
            }
            if !was_spatially_changed {
                self.spatial_changes.remove_unchanged_object(index);
            }
        }
        if frame_changed {
            self.publication = PublicationContext::new(
                scene_revision,
                next_execution.unwrap_or(current.execution_revision()),
                next_frame.expect("changed authored publication reserved a frame epoch"),
            );
        }
        if preserve_immutable_admission {
            self.immutable_playback_revision = self.publication.execution_revision();
        }
        if purpose == ExecutionPublicationPurpose::TransientGlowLifecycle
            && self.publication != current
        {
            self.rebase_transient_indicate_publication();
        }
        Ok(&self.frame)
    }

    fn apply_preflighted_transaction(&mut self, final_writes: &[&ExecutionPatch]) -> bool {
        self.last_patch_stats = crate::RuntimePatchStats::default();
        // Intermediate value writes in an atomic batch are not observable. Keep
        // the last write per property, bounded by structural/timeline operations
        // that may change what a property write means. Full preflight above still
        // validates overwritten writes rather than hiding malformed input.
        let mut changed = false;
        for patch in final_writes.iter().copied() {
            if !self.compiled.patch_changes_execution(patch) {
                continue;
            }
            self.apply_patch_unpublished(patch)
                .expect("runtime transaction was fully preflighted");
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use noon_compile::{lower_semantic_execution, SemanticExecutionIndex};
    use noon_core::{
        CompositionTimeMap, FontResourceArena, GeometryResourceArena, Property, RateFunction, Rect,
        SemanticObjectState, SemanticStore, StoredGeometry, Style, TextResource, TextSourceKind,
        TrackDefinition, TrackId, TrackTiming, TrackValues, Transform2D, Vec2,
    };

    use super::*;

    fn semantic_instances<const N: usize>(radii: [f32; N]) -> (SceneInstance, [ObjectId; N]) {
        let mut store = SemanticStore::new();
        let semantic_objects = radii.map(|radius| {
            let object =
                store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                    radius,
                }));
            store.attach_to_scene(object).unwrap();
            object
        });
        let mut index = SemanticExecutionIndex::new();
        let lowered = lower_semantic_execution(&store, &mut index).unwrap();
        let objects = semantic_objects.map(|object| index.execution_object_id(object).unwrap());
        (SceneInstance::from_semantic_execution(lowered), objects)
    }

    fn semantic_instance() -> (SceneInstance, ObjectId) {
        let (instance, [object]) = semantic_instances([1.0]);
        (instance, object)
    }

    fn neutral_glow(attachment: noon_core::SemanticNodeId) -> Arc<noon_compile::CompiledEffect> {
        Arc::new(noon_compile::CompiledEffect {
            attachment,
            definition: (noon_core::Glow::new(noon_core::EffectUpdate::default().intensity(0.0))
                .unwrap())
            .into(),
        })
    }

    fn stack(effect: Arc<noon_compile::CompiledEffect>) -> Arc<noon_compile::CompiledEffectStack> {
        Arc::new(noon_compile::CompiledEffectStack::new([effect.as_ref().clone()]).unwrap())
    }

    fn enroll_temporary_glow(
        instance: &mut SceneInstance,
        object: ObjectId,
        attachment: noon_core::SemanticNodeId,
    ) {
        let glow = neutral_glow(attachment);
        let before = instance.publication_context();
        let proposed = PublicationContext::new(
            before.scene_revision().checked_next().unwrap(),
            before.execution_revision().checked_next().unwrap(),
            before.frame_epoch().checked_next().unwrap(),
        );
        let action = instance
            .prepare_click_glow_pulse(
                object,
                noon_core::SemanticClickGlowPulse::new(2.0, 1.0, RateFunction::ThereAndBack, false),
                glow.as_ref().clone(),
                true,
                proposed,
            )
            .unwrap()
            .unwrap();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetEffectStack {
                object,
                expected: Box::new([]),
                effects: Some(stack(glow)),
            }]);
        instance
            .preflight_transient_glow_lifecycle_transaction(
                &transaction,
                &CompiledResources::default(),
            )
            .unwrap();
        instance
            .apply_transient_glow_lifecycle_transaction_with_frame(
                &transaction,
                CompiledResources::default(),
                None,
                None,
                before,
                proposed.scene_revision(),
            )
            .unwrap();
        assert_eq!(instance.publication_context(), proposed);
        instance.start_transient_animation(action).unwrap();
    }

    fn retire_temporary_glow(instance: &mut SceneInstance, object: ObjectId) {
        let advance = instance.prepare_interaction_retirement().unwrap();
        publish_glow_retirement(instance, object, advance);
    }

    fn publish_glow_retirement(
        instance: &mut SceneInstance,
        object: ObjectId,
        advance: crate::PreparedInteractionAdvance,
    ) {
        let attachment = instance.transient_glow_attachment(object).unwrap().0;
        assert_eq!(
            advance.retirements(),
            &[crate::TransientGlowRetirement { object, attachment }]
        );
        instance.preflight_interaction_advance(&advance).unwrap();
        let (effective, metadata) = advance.into_publication_parts();
        let before = instance.publication_context();
        instance
            .apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetEffectStack {
                    object,
                    expected: Box::new([attachment]),
                    effects: None,
                }]),
                CompiledResources::default(),
                Some(effective),
                None,
                before,
                before.scene_revision().checked_next().unwrap(),
            )
            .unwrap();
        instance.finish_interaction_advance_after_publication(metadata);
    }

    #[test]
    fn transient_glow_lifecycle_preserves_an_unrelated_indicate_clock_and_source() {
        let (mut instance, [pulsed, indicated]) = semantic_instances([1.0, 0.5]);
        let source = instance.effective_object(indicated).unwrap().clone();
        let indicate = instance
            .prepare_click_indicate(
                indicated,
                noon_core::SemanticClickIndicate::new(1.2, noon_core::YELLOW, 3.0),
            )
            .unwrap()
            .unwrap();
        instance.start_transient_animation(indicate).unwrap();
        instance.advance_interactions(0.0).unwrap();
        instance.advance_interactions(0.25).unwrap();
        enroll_temporary_glow(&mut instance, pulsed, noon_core::SemanticNodeId::new(90, 1));
        instance.advance_interactions(0.5).unwrap();
        assert!(
            instance
                .effective_object(indicated)
                .unwrap()
                .transform
                .scale
                .x
                > source.transform.scale.x,
            "attachment enrollment cancelled the unrelated indication"
        );
        let ending = instance.prepare_interactions(1.5).unwrap();
        publish_glow_retirement(&mut instance, pulsed, ending);
        assert!(instance.interactions_active());
        let midpoint = instance.effective_object(indicated).unwrap();
        assert!(
            (midpoint.transform.scale.x - source.transform.scale.x * 1.2).abs() < 1e-6,
            "glow retirement restarted or rebased the indication's clock"
        );
        // A detached target's semantic effect can retire without an execution
        // patch. That classified scene-only revision must preserve the same
        // unrelated indication proof too.
        let before = instance.publication_context();
        instance
            .apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                None,
                None,
                before,
                before.scene_revision().checked_next().unwrap(),
            )
            .unwrap();
        assert_eq!(
            instance.publication_context().execution_revision(),
            before.execution_revision()
        );
        instance.advance_interactions(2.25).unwrap();
        assert!(
            instance
                .effective_object(indicated)
                .unwrap()
                .transform
                .scale
                .x
                > source.transform.scale.x,
            "glow retirement cancelled the remaining indication"
        );
        instance.advance_interactions(3.0).unwrap();
        assert!(!instance.interactions_active());
        let restored = instance.effective_object(indicated).unwrap();
        assert_eq!(restored.transform, source.transform);
        assert_eq!(restored.style, source.style);
        assert!(instance.supports_immutable_playback());
    }

    #[test]
    fn transient_glow_lifecycle_preserves_initial_immutable_admission() {
        let (mut instance, object) = semantic_instance();
        assert!(instance.supports_immutable_playback());
        for generation in [1, 2] {
            enroll_temporary_glow(
                &mut instance,
                object,
                noon_core::SemanticNodeId::new(90, generation),
            );
            assert!(instance.supports_immutable_playback());
            assert!(instance.interactions_active());
            retire_temporary_glow(&mut instance, object);
            assert!(instance.supports_immutable_playback());
            assert!(!instance.interactions_active());
            assert!(instance.effective_object(object).unwrap().effects.is_none());
        }
        assert_ne!(
            instance.publication_context().execution_revision(),
            ExecutionRevision::default()
        );
        assert!(
            instance.clone().supports_immutable_playback(),
            "clone must retain the proven watermark"
        );
    }

    #[test]
    fn transient_glow_lifecycle_never_restores_lost_immutable_admission() {
        let (mut instance, object) = semantic_instance();
        instance
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                object,
                fill_paint: None,
                style: Style {
                    opacity: 0.5,
                    ..Style::default()
                },
            })
            .unwrap();
        assert!(!instance.supports_immutable_playback());
        enroll_temporary_glow(&mut instance, object, noon_core::SemanticNodeId::new(90, 1));
        assert!(!instance.supports_immutable_playback());
        retire_temporary_glow(&mut instance, object);
        assert!(!instance.supports_immutable_playback());
        let before = instance.publication_context();
        instance
            .apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                None,
                None,
                before,
                before.scene_revision(),
            )
            .unwrap();
        assert!(
            !instance.supports_immutable_playback(),
            "empty cleanup cannot reset admission"
        );
        assert!(!instance.clone().supports_immutable_playback());
    }

    #[test]
    fn transient_glow_lifecycle_rejects_mixed_or_non_neutral_edits_atomically() {
        let (mut instance, object) = semantic_instance();
        let attachment = noon_core::SemanticNodeId::new(90, 1);
        let add = ExecutionPatch::SetEffectStack {
            object,
            expected: Box::new([]),
            effects: Some(stack(neutral_glow(attachment))),
        };
        let style = ExecutionPatch::SetStyle {
            object,
            fill_paint: None,
            style: Style {
                opacity: 0.25,
                ..Style::default()
            },
        };
        let non_neutral = ExecutionPatch::SetEffectStack {
            object,
            expected: Box::new([]),
            effects: Some(stack(Arc::new(noon_compile::CompiledEffect {
                attachment,
                definition: (noon_core::Glow::default()).into(),
            }))),
        };
        let remove = ExecutionPatch::SetEffectStack {
            object,
            expected: Box::new([attachment]),
            effects: None,
        };
        instance.take_frame_changes();
        for transaction in [
            ExecutionMutationTransaction::from_mutations([style.clone()]),
            ExecutionMutationTransaction::from_mutations([non_neutral]),
            ExecutionMutationTransaction::from_mutations([add.clone(), style]),
            ExecutionMutationTransaction::from_mutations([add, remove]),
        ] {
            let before = instance.publication_context();
            let before_frame = instance.frame().clone();
            let frame = instance.prepare_advance_to(0.25).unwrap();
            assert!(matches!(
                instance.preflight_transient_glow_lifecycle_transaction(
                    &transaction,
                    &CompiledResources::default(),
                ),
                Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
            ));
            assert!(matches!(
                instance.apply_transient_glow_lifecycle_transaction_with_frame(
                    &transaction,
                    CompiledResources::default(),
                    None,
                    Some(frame),
                    before,
                    before.scene_revision().checked_next().unwrap(),
                ),
                Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
            ));
            assert_eq!(instance.publication_context(), before);
            assert_eq!(instance.frame(), &before_frame);
            assert!(instance.take_frame_changes().is_empty());
            assert!(instance.supports_immutable_playback());
        }
    }

    #[test]
    fn transient_glow_lifecycle_rejects_resource_side_effects() {
        let (mut instance, _) = semantic_instance();
        let mut arena = noon_core::RasterImageResourceArena::new();
        let handle = arena.intern_rgba8(1, 1, vec![255; 4]).unwrap();
        let mut resources = CompiledResources::default();
        resources
            .capture_image_from_arena(&arena, noon_core::SemanticImageContent::new(handle))
            .unwrap();
        let before = instance.publication_context();
        assert!(matches!(
            instance.apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::default(),
                resources,
                None,
                None,
                before,
                before.scene_revision(),
            ),
            Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
        ));
        assert_eq!(instance.publication_context(), before);
        assert!(noon_core::RasterImageResourceLookup::get(&instance, handle).is_none());
        assert!(instance.supports_immutable_playback());
    }

    #[test]
    fn transient_glow_lifecycle_requires_exact_unadopted_retirement() {
        let (mut instance, object) = semantic_instance();
        let attachment = noon_core::SemanticNodeId::new(90, 1);
        enroll_temporary_glow(&mut instance, object, attachment);
        let before = instance.publication_context();
        let before_frame = instance.frame().clone();
        for patch in [
            ExecutionPatch::SetEffectStack {
                object,
                expected: Box::new([noon_core::SemanticNodeId::new(90, 2)]),
                effects: None,
            },
            ExecutionPatch::SetEffectStack {
                object,
                expected: Box::new([attachment]),
                effects: Some(stack(neutral_glow(noon_core::SemanticNodeId::new(91, 1)))),
            },
        ] {
            assert!(matches!(
                instance.apply_transient_glow_lifecycle_transaction_with_frame(
                    &ExecutionMutationTransaction::from_mutations([patch]),
                    CompiledResources::default(),
                    None,
                    None,
                    before,
                    before.scene_revision().checked_next().unwrap(),
                ),
                Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
            ));
            assert_eq!(instance.publication_context(), before);
            assert_eq!(instance.frame(), &before_frame);
        }
        instance.commit_transient_glow_edit(object, attachment, true, false);
        assert!(matches!(
            instance.apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetEffectStack {
                    object,
                    expected: Box::new([attachment]),
                    effects: None,
                }]),
                CompiledResources::default(),
                None,
                None,
                before,
                before.scene_revision().checked_next().unwrap(),
            ),
            Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
        ));
        assert_eq!(instance.publication_context(), before);
        assert_eq!(instance.frame(), &before_frame);
    }

    #[test]
    fn transient_glow_lifecycle_cannot_retire_ordinary_glow_channels() {
        let (mut instance, object) = semantic_instance();
        let attachment = noon_core::SemanticNodeId::new(90, 1);
        enroll_temporary_glow(&mut instance, object, attachment);
        let (property, values) = neutral_glow(attachment)
            .parameter_channels(&noon_core::EffectUpdate::default().radius(0.3))
            .unwrap()
            .pop()
            .unwrap();
        instance
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(99),
                object,
                property,
                values,
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let before = instance.publication_context();
        let before_frame = instance.frame().clone();
        assert!(matches!(
            instance.apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetEffectStack {
                    object,
                    expected: Box::new([attachment]),
                    effects: None,
                }]),
                CompiledResources::default(),
                None,
                None,
                before,
                before.scene_revision().checked_next().unwrap(),
            ),
            Err(AuthoredPublicationError::InvalidTransientGlowLifecycle)
        ));
        assert_eq!(instance.publication_context(), before);
        assert_eq!(instance.frame(), &before_frame);
        assert!(instance
            .compiled
            .channel_for_track(TrackId::new(99))
            .is_some());
    }

    #[test]
    fn transient_glow_lifecycle_is_unrecorded_input_and_keeps_sealed_replay_guard() {
        let (mut instance, object) = semantic_instance();
        instance
            .begin_replay_retention(crate::ReplayLimits::default())
            .unwrap();
        enroll_temporary_glow(&mut instance, object, noon_core::SemanticNodeId::new(90, 1));
        assert_eq!(
            instance.seal_replay(),
            Err(crate::ReplayError::UnrecordedInput)
        );
        assert!(!instance.supports_immutable_playback());
        assert_eq!(instance.replay_stats().revisions_retained, 0);

        let (mut sealed, object) = semantic_instance();
        sealed
            .begin_replay_retention(crate::ReplayLimits::default())
            .unwrap();
        sealed.seal_replay().unwrap();
        let before = sealed.publication_context();
        let before_frame = sealed.frame().clone();
        assert!(matches!(
            sealed.apply_transient_glow_lifecycle_transaction_with_frame(
                &ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetEffectStack {
                    object,
                    expected: Box::new([]),
                    effects: Some(stack(neutral_glow(noon_core::SemanticNodeId::new(90, 1)))),
                }]),
                CompiledResources::default(),
                None,
                None,
                before,
                before.scene_revision().checked_next().unwrap(),
            ),
            Err(AuthoredPublicationError::Compile(
                CompilePatchError::ReplaySealed
            ))
        ));
        assert_eq!(sealed.publication_context(), before);
        assert_eq!(sealed.frame(), &before_frame);
    }

    #[test]
    fn transient_glow_lifecycle_cannot_be_trapped_by_new_replay_retention() {
        let (mut instance, object) = semantic_instance();
        enroll_temporary_glow(&mut instance, object, noon_core::SemanticNodeId::new(90, 1));
        let before = instance.publication_context();
        assert_eq!(
            instance.begin_replay_retention(crate::ReplayLimits::default()),
            Err(crate::ReplayError::UnrecordedInput),
        );
        assert!(!instance.replay_scope_active());
        assert_eq!(instance.publication_context(), before);
        assert!(instance.interactions_active());
        retire_temporary_glow(&mut instance, object);
        assert!(instance.effective_object(object).unwrap().effects.is_none());
        instance
            .begin_replay_retention(crate::ReplayLimits::default())
            .unwrap();
        instance.seal_replay().unwrap();
    }

    #[test]
    fn effective_transform_uses_the_stable_compiled_object_slot() {
        let (mut instance, object) = semantic_instance();
        let transform = Transform2D {
            translation: Vec2::new(3.0, -2.0),
            rotation: 0.25,
            scale: Vec2::new(2.0, 0.5),
        };

        instance
            .apply_execution_patch(&ExecutionPatch::SetTransform { object, transform })
            .unwrap();

        assert_eq!(instance.effective_transform(object), Some(transform));
        assert_eq!(instance.effective_transform(ObjectId::new(999)), None);
    }

    #[test]
    fn transaction_preflight_rejects_late_failure_before_runtime_publication() {
        let (mut instance, object) = semantic_instance();
        let before = instance.frame().clone();
        let publication_before = instance.publication_context();
        let missing = ObjectId::new(999);
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(4.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            },
            ExecutionPatch::SetStyle {
                fill_paint: None,
                object: missing,
                style: Style::default(),
            },
        ]);

        assert_eq!(
            instance
                .apply_execution_transaction(&transaction)
                .unwrap_err(),
            CompilePatchError::UnknownObject(missing)
        );
        assert_eq!(instance.frame(), &before);
        assert_eq!(instance.publication_context(), publication_before);
        assert_eq!(
            instance.effective_transform(object),
            Some(Transform2D::IDENTITY)
        );
    }

    #[test]
    fn text_morph_rejection_leaves_live_frame_and_publication_unchanged() {
        let mut store = SemanticStore::new();
        let text = store
            .import_text_resource(
                TextResource {
                    source: Arc::from("text"),
                    kind: TextSourceKind::Plain,
                    runs: Arc::from([]),
                    vector_items: Arc::from([]),
                    render_items: Arc::from([]),
                    parts: Arc::from([]),
                    bounds: Rect::new(Vec2::ZERO, Vec2::ONE).into(),
                    baseline: 0.0,
                    layout_artifact: None,
                },
                &FontResourceArena::new(),
                &GeometryResourceArena::new(),
            )
            .unwrap();
        let semantic_object = store.insert_semantic_object(SemanticObjectState::new(text));
        store.attach_to_scene(semantic_object).unwrap();
        let mut index = SemanticExecutionIndex::new();
        let lowered = lower_semantic_execution(&store, &mut index).unwrap();
        let object = index.execution_object_id(semantic_object).unwrap();
        let mut instance = SceneInstance::from_semantic_execution(lowered);
        let before_frame = instance.frame().clone();
        let before_publication = instance.publication_context();
        let changed_style = Style {
            opacity: 0.25,
            ..Style::default()
        };
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetStyle {
                fill_paint: None,
                object,
                style: changed_style,
            },
            ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(9),
                object,
                property: Property::Morph,
                values: TrackValues::Scalar { from: 0.0, to: 1.0 },
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }),
        ]);

        assert_eq!(
            instance.apply_execution_transaction(&transaction),
            Err(CompilePatchError::GeometryTrackTargetsText {
                track: TrackId::new(9),
                property: Property::Morph,
            })
        );
        assert_eq!(instance.frame(), &before_frame);
        assert_eq!(instance.publication_context(), before_publication);
    }

    #[test]
    fn callback_frame_and_authored_values_publish_once_and_keep_effective_override() {
        let (mut instance, [authored, driven]) = semantic_instances([1.0, 0.5]);
        instance.take_frame_changes();
        let before = instance.publication_context();
        let frame = instance.prepare_advance_to(0.25).unwrap();
        let effective = instance
            .prepare_effective_property_batch(&[crate::EffectivePropertyWrite::Translation {
                object: driven,
                translation: Vec2::new(4.0, 2.0),
            }])
            .unwrap();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetStyle {
                fill_paint: None,
                object: authored,
                style: Style {
                    opacity: 0.25,
                    ..Style::default()
                },
            }]);
        instance
            .apply_authored_execution_transaction_with_frame(
                &transaction,
                CompiledResources::default(),
                Some(effective),
                Some(frame),
                before,
                before.scene_revision().checked_next().unwrap(),
            )
            .unwrap();
        let after = instance.publication_context();
        assert_eq!(
            after.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
        assert_eq!(
            after.execution_revision(),
            before.execution_revision().checked_next().unwrap()
        );
        assert_eq!(instance.frame().time, 0.25);
        assert_eq!(instance.frame().objects[0].style.opacity, 0.25);
        assert_eq!(
            instance.frame().objects[1].transform.translation,
            Vec2::new(4.0, 2.0)
        );
        assert_eq!(instance.take_frame_changes().object_indices(), &[0, 1]);
    }

    #[test]
    fn callback_authored_failure_preserves_unpublished_time_and_all_rows() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let before_frame = instance.frame().clone();
        let frame = instance.prepare_advance_to(0.5).unwrap();
        let invalid = ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetStyle {
            fill_paint: None,
            object,
            style: Style {
                opacity: f32::NAN,
                ..Style::default()
            },
        }]);
        assert!(instance
            .apply_authored_execution_transaction_with_frame(
                &invalid,
                CompiledResources::default(),
                None,
                Some(frame.clone()),
                before,
                before.scene_revision().checked_next().unwrap(),
            )
            .is_err());
        assert_eq!(instance.publication_context(), before);
        assert_eq!(instance.frame(), &before_frame);
        assert!(instance.take_frame_changes().is_empty());
        instance
            .apply_authored_execution_transaction_with_frame(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                None,
                Some(frame),
                before,
                before.scene_revision(),
            )
            .unwrap();
        assert_eq!(instance.frame().time, 0.5);
        assert_eq!(
            instance.publication_context().frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
    }

    #[test]
    fn authored_scene_only_publication_advances_scene_and_frame_once() {
        let (mut instance, _) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let next_scene = before.scene_revision().checked_next().unwrap();

        // Semantic precision may change while its compact f32 projection remains
        // identical. The empty execution transaction still publishes that authored
        // revision without claiming an executable change or dirtying a render row.
        instance
            .apply_authored_execution_transaction(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                before,
                next_scene,
            )
            .unwrap();

        let after = instance.publication_context();
        assert_eq!(after.scene_revision(), next_scene);
        assert_eq!(after.execution_revision(), before.execution_revision());
        assert_eq!(
            after.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
        assert!(instance.take_frame_changes().is_empty());

        instance
            .apply_authored_execution_transaction(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                after,
                after.scene_revision(),
            )
            .unwrap();
        assert_eq!(instance.publication_context(), after);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn authored_execution_publication_advances_each_changed_domain_once() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(2.0, -1.0),
                    ..Transform2D::IDENTITY
                },
            }]);

        instance
            .apply_authored_execution_transaction(
                &transaction,
                CompiledResources::default(),
                before,
                before.scene_revision().checked_next().unwrap(),
            )
            .unwrap();

        let after = instance.publication_context();
        assert_eq!(
            after.scene_revision(),
            before.scene_revision().checked_next().unwrap()
        );
        assert_eq!(
            after.execution_revision(),
            before.execution_revision().checked_next().unwrap()
        );
        assert_eq!(
            after.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
        assert_eq!(instance.take_frame_changes().object_indices(), &[0]);
    }

    #[test]
    fn authored_execution_only_publication_keeps_scene_revision_current() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetStyle {
                fill_paint: None,
                object,
                style: Style {
                    opacity: 0.25,
                    ..Style::default()
                },
            }]);

        instance
            .apply_authored_execution_transaction(
                &transaction,
                CompiledResources::default(),
                before,
                before.scene_revision(),
            )
            .unwrap();

        let after = instance.publication_context();
        assert_eq!(after.scene_revision(), before.scene_revision());
        assert_eq!(
            after.execution_revision(),
            before.execution_revision().checked_next().unwrap()
        );
        assert_eq!(
            after.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
        assert_eq!(instance.take_frame_changes().object_indices(), &[0]);
    }

    #[test]
    fn authored_publication_rejects_stale_context_and_invalid_scene_revision() {
        let (mut instance, _) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let stale = PublicationContext::new(
            before.scene_revision(),
            before.execution_revision().checked_next().unwrap(),
            before.frame_epoch(),
        );

        assert_eq!(
            instance.apply_authored_execution_transaction(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                stale,
                before.scene_revision(),
            ),
            Err(AuthoredPublicationError::StalePublication {
                expected: stale,
                actual: before,
            })
        );
        let skipped = SceneRevision::new(before.scene_revision().get() + 2);
        assert_eq!(
            instance.apply_authored_execution_transaction(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                before,
                skipped,
            ),
            Err(AuthoredPublicationError::InvalidSceneRevision {
                current: before.scene_revision(),
                proposed: skipped,
            })
        );
        assert_eq!(instance.publication_context(), before);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn authored_compile_failure_leaves_runtime_and_publication_untouched() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let frame_before = instance.frame().clone();
        let before = instance.publication_context();
        let missing = ObjectId::new(999);
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(4.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            },
            ExecutionPatch::SetStyle {
                fill_paint: None,
                object: missing,
                style: Style::default(),
            },
        ]);

        assert_eq!(
            instance.apply_authored_execution_transaction(
                &transaction,
                CompiledResources::default(),
                before,
                before.scene_revision().checked_next().unwrap(),
            ),
            Err(AuthoredPublicationError::Compile(
                CompilePatchError::UnknownObject(missing)
            ))
        );
        assert_eq!(instance.frame(), &frame_before);
        assert_eq!(instance.publication_context(), before);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn authored_publication_rejects_revision_overflow_before_writes() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let base = instance.publication_context();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(1.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            }]);

        let execution_max = PublicationContext::new(
            base.scene_revision(),
            ExecutionRevision::new(u64::MAX),
            base.frame_epoch(),
        );
        instance.publication = execution_max;
        let frame_before = instance.frame().clone();
        assert_eq!(
            instance.apply_authored_execution_transaction(
                &transaction,
                CompiledResources::default(),
                execution_max,
                execution_max.scene_revision(),
            ),
            Err(AuthoredPublicationError::ExecutionRevisionExhausted(
                ExecutionRevision::new(u64::MAX)
            ))
        );
        assert_eq!(instance.frame(), &frame_before);
        assert_eq!(instance.publication_context(), execution_max);
        assert!(instance.take_frame_changes().is_empty());

        let frame_max = PublicationContext::new(
            base.scene_revision(),
            base.execution_revision(),
            FrameEpoch::new(u64::MAX),
        );
        instance.publication = frame_max;
        assert_eq!(
            instance.apply_authored_execution_transaction(
                &ExecutionMutationTransaction::default(),
                CompiledResources::default(),
                frame_max,
                frame_max.scene_revision().checked_next().unwrap(),
            ),
            Err(AuthoredPublicationError::FrameEpochExhausted(
                FrameEpoch::new(u64::MAX)
            ))
        );
        assert_eq!(instance.publication_context(), frame_max);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn successful_execution_transaction_advances_execution_and_frame_once() {
        let (mut instance, object) = semantic_instance();
        let before = instance.publication_context();
        let transaction =
            ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(4.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            }]);

        instance.apply_execution_transaction(&transaction).unwrap();
        let after = instance.publication_context();
        assert_eq!(after.scene_revision(), before.scene_revision());
        assert_eq!(
            after.execution_revision(),
            before.execution_revision().checked_next().unwrap()
        );
        assert_eq!(
            after.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );

        instance.take_frame_changes();
        instance.apply_execution_transaction(&transaction).unwrap();
        assert_eq!(instance.publication_context(), after);
        assert_eq!(
            instance.last_patch_stats(),
            crate::RuntimePatchStats::default()
        );
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn unchanged_value_patches_do_not_publish_or_dirty_the_frame() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let original = instance.effective_object(object).unwrap().clone();
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: original.transform,
            },
            ExecutionPatch::SetStyle {
                fill_paint: None,
                object,
                style: original.style,
            },
            ExecutionPatch::SetContent {
                object,
                content: original.content.clone(),
                text_bounds: None,
            },
        ]);
        instance.apply_execution_transaction(&transaction).unwrap();
        assert_eq!(instance.publication_context(), before);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn cancelling_value_writes_in_one_batch_publish_nothing() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(4.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            },
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D::IDENTITY,
            },
        ]);
        instance.apply_execution_transaction(&transaction).unwrap();
        assert_eq!(instance.publication_context(), before);
        assert_eq!(
            instance.effective_transform(object),
            Some(Transform2D::IDENTITY)
        );
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn overwritten_invalid_value_still_fails_before_publication() {
        let (mut instance, object) = semantic_instance();
        instance.take_frame_changes();
        let before = instance.publication_context();
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(f32::NAN, 0.0),
                    ..Transform2D::IDENTITY
                },
            },
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D::IDENTITY,
            },
        ]);
        assert!(instance.apply_execution_transaction(&transaction).is_err());
        assert_eq!(instance.publication_context(), before);
        assert!(instance.take_frame_changes().is_empty());
    }

    #[test]
    fn direct_patch_publishes_once_and_repeated_or_failed_patch_does_not() {
        let (mut instance, object) = semantic_instance();
        let before = instance.publication_context();
        let patch = ExecutionPatch::SetTransform {
            object,
            transform: Transform2D {
                translation: Vec2::new(2.0, 3.0),
                ..Transform2D::IDENTITY
            },
        };
        instance.apply_execution_patch(&patch).unwrap();
        let committed = instance.publication_context();
        assert_eq!(
            committed.execution_revision(),
            before.execution_revision().checked_next().unwrap()
        );
        assert_eq!(
            committed.frame_epoch(),
            before.frame_epoch().checked_next().unwrap()
        );
        instance.take_frame_changes();
        instance.apply_execution_patch(&patch).unwrap();
        assert_eq!(instance.publication_context(), committed);
        assert!(instance.take_frame_changes().is_empty());
        assert!(instance
            .apply_execution_patch(&ExecutionPatch::RemoveObject(ObjectId::new(999)))
            .is_err());
        assert_eq!(instance.publication_context(), committed);
    }

    #[test]
    fn effective_lookup_rejects_removed_slots_and_preserves_later_objects() {
        let (mut instance, [first, later]) = semantic_instances([1.0, 2.0]);
        let expected = instance.effective_object(later).unwrap().clone();
        instance
            .apply_execution_patch(&ExecutionPatch::RemoveObject(first))
            .unwrap();
        assert!(instance.effective_object(first).is_none());
        assert_eq!(instance.effective_object(later), Some(&expected));
        assert!(instance.effective_object(ObjectId::new(999)).is_none());
    }
}
