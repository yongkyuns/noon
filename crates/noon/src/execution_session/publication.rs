use noon_compile::{
    is_semantic_updater_publication, prepare_semantic_publication,
    prepare_semantic_publication_with_scalar_timeline, prepare_semantic_root_order,
    prepare_semantic_updater_publication, validate_semantic_publication,
    ExecutionMutationTransaction, ExecutionPatch, SemanticPublicationLoweringError,
    SemanticPublicationPreparationStats,
};
use noon_core::{
    PreparedSemanticMutationTransaction, PublicationContext, SceneRevision, SemanticMutation,
    SemanticMutationTransaction, SemanticMutationTransactionError,
    SemanticMutationTransactionResult, SemanticNodeCreation, SemanticNodeId, SemanticStore,
};
use noon_runtime::{
    preflight_execution_slot_membership_shape, AuthoredPublicationError, ExecutionSlotError,
    FrameObjectState, PreparedEffectivePropertyBatch, PreparedReactiveSignalEnrollmentBatch,
};

use super::ExecutionSession;

mod prepared_value;
use prepared_value::PreparedPublication;
mod staged_effects;
mod transient_glow;
pub use staged_effects::StagedEffectPublication;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SemanticPublicationPurpose {
    AuthoredMutation,
    AuthoringTrackEdit,
    TransientGlowLifecycle,
    SegmentCompletion,
    GlowPulseEdit(crate::execution_segment::ExecutionSegmentToken),
    TranslationDrag(SemanticNodeId),
    Callback(super::CallbackPhaseToken),
}

/// Runtime half of the shared authored publication. Native ingress and host
/// callbacks can supply a speculative frame without publishing it first.
#[derive(Default)]
pub(super) struct PreparedRuntimePublication {
    pub effective: Option<PreparedEffectivePropertyBatch>,
    pub frame: Option<noon_runtime::PreparedFrameEvaluation>,
    pub prepared_effect_programs: Vec<noon_core::WgslEffectProgram>,
}

impl From<Option<PreparedEffectivePropertyBatch>> for PreparedRuntimePublication {
    fn from(effective: Option<PreparedEffectivePropertyBatch>) -> Self {
        Self {
            effective,
            frame: None,
            prepared_effect_programs: Vec::new(),
        }
    }
}

pub(crate) struct PreparedReactiveEnrollmentBatch {
    pub projection_enrollments: Vec<noon_compile::PreparedSemanticInputSignalEnrollment>,
    pub runtime_enrollment: PreparedReactiveSignalEnrollmentBatch,
}

pub(super) struct PreparedScalarPublicationContract {
    pub(super) handled_signals: std::collections::HashSet<SemanticNodeId>,
    pub(super) reactive_enrollment: Option<PreparedReactiveEnrollmentBatch>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionSessionPublicationError {
    Interaction(String),
    /// The first audio execution profile is a finite, pre-authored plan.
    AudioExecutionImmutable,
    /// Scene controls currently belong to the same finite pre-authored profile.
    PlaybackControlsExecutionImmutable,
    RequiredCallbackPending,
    SegmentCompletionPending,
    TranslationDragActive,
    AuthoringPreviewActive,
    ForeignSemanticStore,
    ExternalEffectPreparationRequired,
    ReplaySealed,
    StaleSceneRevision {
        expected: SceneRevision,
        actual: SceneRevision,
    },
    UnknownObject(SemanticNodeId),
    Semantic(SemanticMutationTransactionError),
    Lowering(SemanticPublicationLoweringError),
    Runtime(AuthoredPublicationError),
    NumericText(noon_core::NumericTextResourceError),
    Geometry(noon_core::GeometryResourceError),
    ExecutionSlot(ExecutionSlotError),
}

impl std::fmt::Display for ExecutionSessionPublicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Interaction(message) => f.write_str(message),
            Self::AudioExecutionImmutable => f.write_str(
                "audio execution currently requires a pre-authored immutable scene; declare all clips and animation before execution (#2263)",
            ),
            Self::PlaybackControlsExecutionImmutable => f.write_str(
                "scene playback controls currently require a pre-authored immutable scene (#2263)",
            ),
            Self::ReplaySealed => f.write_str("discard sealed replay before authored mutation"),
            Self::RequiredCallbackPending => {
                f.write_str("a required callback publication is pending")
            }
            Self::SegmentCompletionPending => f.write_str(
                "an active animation segment must be completed before authored publication",
            ),
            Self::AuthoringPreviewActive => f.write_str(
                "return to the authored layout before editing the scene",
            ),
            Self::TranslationDragActive => f.write_str(
                "cancel or release the active translation drag before authored publication",
            ),
            Self::ExternalEffectPreparationRequired => f.write_str("newly executable shader programs require the publication-preparation barrier"),
            Self::ForeignSemanticStore => {
                f.write_str("semantic store does not own this execution session")
            }
            Self::StaleSceneRevision { expected, actual } => write!(
                f,
                "semantic revision {} has not been published into execution revision context {}",
                actual.get(),
                expected.get()
            ),
            Self::UnknownObject(node) => write!(
                f,
                "semantic object {}:{} is not live in this execution session",
                node.slot(),
                node.generation()
            ),
            Self::Semantic(error) => error.fmt(f),
            Self::Lowering(error) => error.fmt(f),
            Self::Runtime(error) => error.fmt(f),
            Self::NumericText(error) => error.fmt(f),
            Self::Geometry(error) => error.fmt(f),
            Self::ExecutionSlot(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for ExecutionSessionPublicationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Semantic(error) => Some(error),
            Self::Lowering(error) => Some(error),
            Self::Runtime(error) => Some(error),
            Self::NumericText(error) => Some(error),
            Self::Geometry(error) => Some(error),
            Self::ExecutionSlot(error) => Some(error),
            Self::AudioExecutionImmutable
            | Self::Interaction(_)
            | Self::PlaybackControlsExecutionImmutable
            | Self::RequiredCallbackPending
            | Self::ReplaySealed
            | Self::SegmentCompletionPending
            | Self::AuthoringPreviewActive
            | Self::TranslationDragActive
            | Self::ForeignSemanticStore
            | Self::ExternalEffectPreparationRequired
            | Self::StaleSceneRevision { .. }
            | Self::UnknownObject(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StructuralPublicationStats {
    pub preparation: SemanticPublicationPreparationStats,
    pub entered_objects: usize,
    pub exited_objects: usize,
}

/// A borrowed effective runtime value and the exact context that published it.
/// Active drivers can make this value differ from authored/base state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EffectiveSemanticObject<'a> {
    pub object: &'a FrameObjectState,
    pub publication: PublicationContext,
    authored_content_layout_applicable: bool,
    pub(crate) render_geometry: Option<&'a noon_core::GeometryRef>,
    pub(crate) render_transform: Option<noon_core::Transform2D>,
    pub(crate) reveal: f32,
    pub(crate) morph: f32,
}

impl EffectiveSemanticObject<'_> {
    /// Whether authored content plus the effective affine transform exactly
    /// describes this frame's layout. Morph/reveal render overrides require a
    /// dedicated effective-content layout path and are rejected by the first
    /// ordinary live-query subset.
    pub const fn authored_content_layout_applicable(&self) -> bool {
        self.authored_content_layout_applicable
    }
}

impl ExecutionSession {
    pub(super) fn validate_shader_view_profile(
        &self,
        prepared: &PreparedSemanticMutationTransaction<'_>,
        publication: &noon_compile::PreparedSemanticPublication,
    ) -> Result<(), ExecutionSessionPublicationError> {
        let Some(camera) = self
            .camera_object
            .and_then(|object| self.execution_index.semantic_object_id(object))
        else {
            return Ok(());
        };
        publication
            .validate_shader_view_profile(
                prepared,
                &self.execution_index,
                &self.reachability,
                camera,
            )
            .map_err(ExecutionSessionPublicationError::Lowering)
    }

    pub(crate) fn require_published_store(
        &self,
        store: &SemanticStore,
    ) -> Result<(), ExecutionSessionPublicationError> {
        if store.identity() != self.store_identity {
            return Err(ExecutionSessionPublicationError::ForeignSemanticStore);
        }
        let expected = self.publication_context().scene_revision();
        if store.scene_revision() != expected {
            return Err(ExecutionSessionPublicationError::StaleSceneRevision {
                expected,
                actual: store.scene_revision(),
            });
        }
        Ok(())
    }

    pub(super) fn require_publication_ready(
        &self,
        purpose: SemanticPublicationPurpose,
    ) -> Result<(), ExecutionSessionPublicationError> {
        if !self.authoring_preview_tracks.is_empty()
            && purpose != SemanticPublicationPurpose::AuthoringTrackEdit
        {
            return Err(ExecutionSessionPublicationError::AuthoringPreviewActive);
        }
        if self.has_playback_controls() {
            return Err(ExecutionSessionPublicationError::PlaybackControlsExecutionImmutable);
        }
        if self.runtime.replay_is_sealed() {
            return Err(ExecutionSessionPublicationError::ReplaySealed);
        }
        if self
            .pending_callback_token()
            .is_some_and(|token| purpose != SemanticPublicationPurpose::Callback(token))
        {
            return Err(ExecutionSessionPublicationError::RequiredCallbackPending);
        }
        if let Some(pending) = self.pending_segment_completion.as_ref() {
            let admitted = purpose == SemanticPublicationPurpose::SegmentCompletion
                || purpose == SemanticPublicationPurpose::TransientGlowLifecycle
                || matches!(purpose, SemanticPublicationPurpose::GlowPulseEdit(token)
                    if token == pending.token && !pending.glow_pulse_attachments.is_empty())
                || matches!(purpose, SemanticPublicationPurpose::TranslationDrag(target)
                    if pending.allows_translation_drag(target));
            if !admitted {
                return Err(ExecutionSessionPublicationError::SegmentCompletionPending);
            }
        }
        // Ordinary edits cannot overwrite a held Position. An unrelated segment
        // may still finish through the same atomic publication lane.
        if let Some(target) = self.translation_drag.target() {
            let independent_completion = purpose == SemanticPublicationPurpose::SegmentCompletion
                && self
                    .pending_segment_completion
                    .as_ref()
                    .is_some_and(|pending| pending.allows_translation_drag(target));
            if !independent_completion
                && purpose != SemanticPublicationPurpose::TransientGlowLifecycle
            {
                return Err(ExecutionSessionPublicationError::TranslationDragActive);
            }
        }
        Ok(())
    }

    fn require_audio_schedule_unchanged<'a>(
        &self,
        store: &SemanticStore,
        mutations: impl IntoIterator<Item = &'a SemanticMutation>,
    ) -> Result<(), ExecutionSessionPublicationError> {
        // The authored audio list is complete when this runtime is created. It
        // stays fixed across seeks and unrelated visual publication, including
        // after a rewind to zero.
        if !self.runtime.has_audio() {
            return Ok(());
        }
        let changes_audio = mutations.into_iter().any(|mutation| match mutation {
            SemanticMutation::ReplaceAudioClip { .. }
            | SemanticMutation::AddNode {
                creation: SemanticNodeCreation::AudioClip { .. },
                ..
            } => true,
            SemanticMutation::RemoveNode { node } => node.existing().is_some_and(|id| {
                store.node(id).is_some_and(|node| {
                    matches!(node.kind(), noon_core::SemanticNodeKind::AudioClip(_))
                        || node.has_scoped_audio_clips()
                })
            }),
            _ => false,
        });
        if changes_audio {
            return Err(ExecutionSessionPublicationError::AudioExecutionImmutable);
        }
        Ok(())
    }

    /// Admit resource-producing detached construction before it can change the arena.
    /// Ordinary waits remain admissible: only animation completion and required
    /// callback publication block authored construction. No scene traversal is needed.
    pub(crate) fn require_resource_creation_at_root(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
    ) -> Result<(), ExecutionSessionPublicationError> {
        self.require_published_store(store)?;
        self.require_publication_ready(SemanticPublicationPurpose::AuthoredMutation)?;
        // Match ordinary publication's execution-root precedence before
        // validating root shape, without importing any resource.
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionPublicationError::UnknownObject(root));
        }
        noon_compile::validate_semantic_publication_root(store, root)
            .map_err(ExecutionSessionPublicationError::Lowering)?;
        Ok(())
    }

    /// Commit authored values and their local execution projection together.
    ///
    /// The caller must use this entry point for mutations after initial lowering.
    /// A store modified separately is rejected, never repaired by rebuilding or
    /// overwriting the current effective frame. Preparation holds the store
    /// exclusively; all semantic/compiler/runtime failures precede publication.
    /// The final semantic commit is infallible and synchronous with runtime commit.
    ///
    /// Structural publication admits geometry entries, local
    /// family exits, and content already owned by this store before session bootstrap.
    /// Aliases are reduced to exact net membership after semantic commit. Root-relative
    /// painter reordering uses the owning [`crate::Scene`] or the explicit
    /// root-aware integration entry point. Resource allocation and reactive
    /// membership remain explicit unsupported cases.
    pub fn apply_semantic_transaction(
        &mut self,
        store: &mut SemanticStore,
        transaction: SemanticMutationTransaction,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        self.apply_semantic_transaction_with_execution(
            store,
            transaction,
            Vec::new(),
            None,
            SemanticPublicationPurpose::AuthoredMutation,
        )
    }

    pub(crate) fn apply_semantic_transaction_at_root(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        transaction: SemanticMutationTransaction,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        self.require_audio_schedule_unchanged(store, transaction.mutations())?;
        self.require_published_store(store)?;
        if !is_semantic_updater_publication(transaction.mutations()) {
            validate_semantic_publication(&transaction)
                .map_err(ExecutionSessionPublicationError::Lowering)?;
        }
        let prepared =
            self.prepare_semantic_transaction_with_callback_release(store, transaction)?;
        self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared,
            Vec::new(),
            None.into(),
            SemanticPublicationPurpose::AuthoredMutation,
            None,
            Some(root),
        )
        .map(|(result, _)| result)
    }

    pub(crate) fn apply_semantic_transaction_with_execution(
        &mut self,
        store: &mut SemanticStore,
        transaction: SemanticMutationTransaction,
        execution_prefix: Vec<ExecutionPatch>,
        effective: Option<PreparedEffectivePropertyBatch>,
        purpose: SemanticPublicationPurpose,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        let admission = if purpose == SemanticPublicationPurpose::AuthoredMutation
            && execution_prefix.is_empty()
            && effective.is_none()
        {
            self.glow_pulse_edit_token(transaction.mutations())
                .map(SemanticPublicationPurpose::GlowPulseEdit)
                .unwrap_or(purpose)
        } else {
            purpose
        };
        self.require_audio_schedule_unchanged(store, transaction.mutations())?;
        self.require_publication_ready(admission)?;
        self.require_published_store(store)?;
        if !is_semantic_updater_publication(transaction.mutations()) {
            validate_semantic_publication(&transaction)
                .map_err(ExecutionSessionPublicationError::Lowering)?;
        }
        let prepared =
            self.prepare_semantic_transaction_with_callback_release(store, transaction)?;
        self.apply_prepared_semantic_transaction_with_execution(
            prepared,
            execution_prefix,
            effective,
            purpose,
        )
    }

    fn prepare_semantic_transaction_with_callback_release<'a>(
        &self,
        store: &'a mut SemanticStore,
        transaction: SemanticMutationTransaction,
    ) -> Result<PreparedSemanticMutationTransaction<'a>, ExecutionSessionPublicationError> {
        if self.last_callback_receipt.is_none()
            || !transaction.mutations().iter().any(|mutation| {
                matches!(
                    mutation,
                    SemanticMutation::RemoveUpdater { .. } | SemanticMutation::ClearUpdaters { .. }
                )
            })
        {
            return transaction
                .prepare(store)
                .map_err(ExecutionSessionPublicationError::Semantic);
        }
        let (mut transaction, released) = {
            let prepared = transaction
                .prepare(store)
                .map_err(ExecutionSessionPublicationError::Semantic)?;
            let released = self.released_callback_affine_mutations(&prepared)?;
            (prepared.into_transaction(), released)
        };
        for (target, property, value) in released {
            transaction.set_property(target, property, value);
        }
        if !is_semantic_updater_publication(transaction.mutations()) {
            validate_semantic_publication(&transaction)
                .map_err(ExecutionSessionPublicationError::Lowering)?;
        }
        transaction
            .prepare(store)
            .map_err(ExecutionSessionPublicationError::Semantic)
    }

    /// Publish an already-prepared semantic transaction with its preflighted execution prefix.
    ///
    /// This is the shared infallible suffix for callers that must inspect transaction-local
    /// semantic references while preparing compiler/runtime work. All fallible work remains
    /// before `commit_with_store`, and the returned result is the sole local-name mapping.
    pub(crate) fn apply_prepared_semantic_transaction_with_execution(
        &mut self,
        prepared: PreparedSemanticMutationTransaction<'_>,
        execution_prefix: Vec<ExecutionPatch>,
        effective: Option<PreparedEffectivePropertyBatch>,
        purpose: SemanticPublicationPurpose,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared,
            execution_prefix,
            effective.into(),
            purpose,
            None,
            None,
        )
        .map(|(result, _)| result)
    }

    pub(crate) fn apply_prepared_scalar_timeline_transaction_with_execution(
        &mut self,
        prepared: PreparedSemanticMutationTransaction<'_>,
        execution_prefix: Vec<ExecutionPatch>,
        effective: Option<PreparedEffectivePropertyBatch>,
        purpose: SemanticPublicationPurpose,
        handled_scalar_signals: std::collections::HashSet<SemanticNodeId>,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared,
            execution_prefix,
            effective.into(),
            purpose,
            Some(PreparedScalarPublicationContract {
                handled_signals: handled_scalar_signals,
                reactive_enrollment: None,
            }),
            None,
        )
        .map(|(result, _)| result)
    }

    pub(crate) fn apply_prepared_scalar_timeline_transaction_with_execution_at_root(
        &mut self,
        prepared: PreparedSemanticMutationTransaction<'_>,
        execution_prefix: Vec<ExecutionPatch>,
        effective: Option<PreparedEffectivePropertyBatch>,
        purpose: SemanticPublicationPurpose,
        handled_scalar_signals: std::collections::HashSet<SemanticNodeId>,
        order_root: SemanticNodeId,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionPublicationError> {
        self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared,
            execution_prefix,
            effective.into(),
            purpose,
            Some(PreparedScalarPublicationContract {
                handled_signals: handled_scalar_signals,
                reactive_enrollment: None,
            }),
            Some(order_root),
        )
        .map(|(result, _)| result)
    }

    pub(super) fn apply_prepared_semantic_transaction_with_execution_contract(
        &mut self,
        prepared: PreparedSemanticMutationTransaction<'_>,
        mut execution_prefix: Vec<ExecutionPatch>,
        mut runtime: PreparedRuntimePublication,
        mut purpose: SemanticPublicationPurpose,
        scalar: Option<PreparedScalarPublicationContract>,
        order_root: Option<SemanticNodeId>,
    ) -> Result<
        (
            SemanticMutationTransactionResult,
            Option<super::callback::CallbackCompletion>,
        ),
        ExecutionSessionPublicationError,
    > {
        if purpose != SemanticPublicationPurpose::AuthoringTrackEdit
            && self.runtime.has_timeline_tracks()
        {
            if let Some(index) = prepared.mutations().iter().position(|mutation| {
                matches!(
                    mutation,
                    SemanticMutation::EditPlanarTrack { .. }
                        | SemanticMutation::SetPlanarTrackPresence { .. }
                        | SemanticMutation::RemoveAnimation { .. }
                )
            }) {
                return Err(ExecutionSessionPublicationError::Lowering(
                    SemanticPublicationLoweringError::UnsupportedMutation { index },
                ));
            }
        }
        self.require_audio_schedule_unchanged(prepared.store(), prepared.candidate_mutations())?;
        let pulse_edit = if purpose == SemanticPublicationPurpose::AuthoredMutation
            && self.pending_segment_completion.is_some()
        {
            if !execution_prefix.is_empty()
                || runtime.effective.is_some()
                || runtime.frame.is_some()
                || scalar.is_some()
            {
                return Err(ExecutionSessionPublicationError::SegmentCompletionPending);
            }
            let edit = self.prepare_glow_pulse_edit(&prepared)?;
            purpose = SemanticPublicationPurpose::GlowPulseEdit(edit.token);
            self.require_publication_ready(purpose)?;
            // Remove only the pulse-owned intensity tracks before applying the
            // new persistent base. Value-equal writes may have no compiler patch,
            // but still supersede their effective driver in this same publication.
            execution_prefix.extend(
                edit.removed_tracks
                    .iter()
                    .copied()
                    .map(ExecutionPatch::RemoveTrack),
            );
            Some(edit)
        } else {
            None
        };
        let transient_glow_edits =
            self.prepare_transient_glow_edits(&prepared, &execution_prefix, &mut runtime, purpose)?;
        let result = prepared
            .with_pending_geometry_paths(|prepared| {
                self.publish_materialized_semantic_transaction(
                    prepared,
                    execution_prefix,
                    runtime,
                    purpose,
                    scalar,
                    order_root,
                )
            })
            .map_err(|error| match error {
                noon_core::PendingGeometryPublicationError::Resource(error) => {
                    ExecutionSessionPublicationError::Geometry(error)
                }
                noon_core::PendingGeometryPublicationError::Transaction(error) => {
                    ExecutionSessionPublicationError::Semantic(error)
                }
                noon_core::PendingGeometryPublicationError::Publication(error) => error,
            })?;
        if let Some(edit) = pulse_edit {
            self.commit_glow_pulse_edit(edit);
        }
        self.commit_transient_glow_edits(transient_glow_edits);
        Ok(result)
    }

    // No provisional resource declaration reaches lowering. The outer existing
    // resource scope owns rollback through this complete publication boundary.
    fn publish_materialized_semantic_transaction(
        &mut self,
        prepared: PreparedSemanticMutationTransaction<'_>,
        execution_prefix: Vec<ExecutionPatch>,
        runtime: PreparedRuntimePublication,
        purpose: SemanticPublicationPurpose,
        scalar: Option<PreparedScalarPublicationContract>,
        order_root: Option<SemanticNodeId>,
    ) -> Result<
        (
            SemanticMutationTransactionResult,
            Option<super::callback::CallbackCompletion>,
        ),
        ExecutionSessionPublicationError,
    > {
        let PreparedRuntimePublication {
            effective,
            frame,
            prepared_effect_programs,
        } = runtime;
        debug_assert!(
            frame.is_none() || !matches!(purpose, SemanticPublicationPurpose::Callback(_))
        );
        let prepared_frame = match purpose {
            SemanticPublicationPurpose::Callback(_) => self
                .pending_callback
                .as_ref()
                .map(|pending| &pending.prepared),
            _ => frame.as_ref(),
        };
        if purpose == SemanticPublicationPurpose::AuthoredMutation
            && execution_prefix.is_empty()
            && effective.is_none()
            && frame.is_none()
            && scalar.is_none()
            && !self.runtime.replay_scope_active()
            && PreparedPublication::supports(&prepared)
        {
            return Ok((
                PreparedPublication::prepare(self, prepared, order_root)?.publish(),
                None,
            ));
        }

        self.require_publication_ready(purpose)?;
        self.require_published_store(prepared.store())?;
        if purpose == SemanticPublicationPurpose::TransientGlowLifecycle {
            self.validate_transient_glow_lifecycle(&prepared)?;
        }
        if order_root.is_none() {
            if let Some(SemanticMutation::ReorderMember { family, .. }) = prepared
                .candidate_mutations()
                .find(|mutation| matches!(mutation, SemanticMutation::ReorderMember { .. }))
            {
                return Err(ExecutionSessionPublicationError::Lowering(
                    SemanticPublicationLoweringError::PainterOrderRootRequired { family: *family },
                ));
            }
        }
        let (publication, revised_callbacks) =
            if is_semantic_updater_publication(prepared.mutations()) {
                // Registration publication cannot smuggle an execution prefix or
                // completion carry into its callback-only lowering contract.
                if !execution_prefix.is_empty()
                    || effective.is_some()
                    || scalar.is_some()
                    || purpose != SemanticPublicationPurpose::AuthoredMutation
                {
                    return Err(ExecutionSessionPublicationError::Lowering(
                        SemanticPublicationLoweringError::UnsupportedMutation { index: 0 },
                    ));
                }
                prepare_semantic_updater_publication(
                    &prepared,
                    self.callback_schedule.plan(),
                    self.frame().time,
                )
                .map_err(ExecutionSessionPublicationError::Lowering)?
            } else {
                let publication = match scalar.as_ref() {
                    Some(scalar) => prepare_semantic_publication_with_scalar_timeline(
                        &prepared,
                        &self.execution_index,
                        &self.reachability,
                        &scalar.handled_signals,
                    ),
                    None => prepare_semantic_publication(
                        &prepared,
                        &self.execution_index,
                        &self.reachability,
                    ),
                }
                .map_err(ExecutionSessionPublicationError::Lowering)?;
                let revised = self
                    .callback_schedule
                    .plan()
                    .prepare_registration_revision(&prepared, self.frame().time)
                    .map_err(ExecutionSessionPublicationError::Lowering)?;
                (publication, revised)
            };
        self.validate_shader_view_profile(&prepared, &publication)?;
        if self.require_effect_preparation
            && publication
                .introduced_shader_programs()
                .any(|program| !prepared_effect_programs.contains(program))
        {
            return Err(ExecutionSessionPublicationError::ExternalEffectPreparationRequired);
        }
        let preparation_stats = publication.stats();
        let order_patches = order_root
            .map(|root| prepare_semantic_root_order(&prepared, root))
            .transpose()
            .map_err(ExecutionSessionPublicationError::Lowering)?;
        // Compiler validation preserves stale/wrong-kind root diagnostics. A valid
        // family with the same leaves still cannot select a different execution domain.
        if let Some(root) = order_root {
            if !self.reachability.is_execution_root(root) {
                return Err(ExecutionSessionPublicationError::UnknownObject(root));
            }
        }
        let (execution_suffix, execution_prefix): (Vec<_>, Vec<_>) =
            execution_prefix.into_iter().partition(|patch| {
                matches!(
                    patch,
                    ExecutionPatch::AddTrack(_) | ExecutionPatch::AddFamilyAnimation(_)
                )
            });
        // Root-order targets and anchors remain visible in the proposed projection.
        // Removing every possible old family exit would incorrectly retire a
        // promoted survivor before validating its order patch.
        let ordered_survivors: std::collections::HashSet<_> = order_patches
            .iter()
            .flatten()
            .flat_map(|patch| match patch {
                ExecutionPatch::ReorderObject { object, before } => [Some(*object), *before],
                _ => [None, None],
            })
            .flatten()
            .collect();
        let mut conservative_patches = execution_prefix.clone();
        conservative_patches.extend_from_slice(publication.value_transaction().mutations());
        conservative_patches.extend(
            publication
                .possible_exits()
                .iter()
                .copied()
                .filter(|object| !ordered_survivors.contains(object))
                .map(ExecutionPatch::RemoveObject),
        );
        let graph_patches = publication.conservative_graph_patches().collect::<Vec<_>>();
        conservative_patches.extend(publication.conservative_entry_patches(&prepared));
        conservative_patches.extend(order_patches.iter().flatten().cloned());
        conservative_patches.extend(graph_patches);
        conservative_patches.extend(execution_suffix.iter().cloned());
        let conservative = ExecutionMutationTransaction::from_mutations(conservative_patches);
        let numeric_entries = publication
            .conservative_numeric_text(&prepared)
            .into_iter()
            .map(|entry| noon_runtime::NumericTextDriverRevisionEntry {
                object: entry.object,
                declaration: entry.declaration,
            })
            .collect::<Vec<_>>();
        let mut pending_numeric_signals = scalar
            .as_ref()
            .and_then(|scalar| scalar.reactive_enrollment.as_ref())
            .into_iter()
            .flat_map(|enrollment| &enrollment.projection_enrollments)
            .map(|enrollment| (enrollment.execution_signal(), enrollment.value().clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        if let Some(frame) = prepared_frame {
            for declaration in numeric_entries
                .iter()
                .filter_map(|entry| entry.declaration.as_ref())
            {
                if let Some(value) = self
                    .runtime
                    .prepared_reactive_value(frame, declaration.signal)
                {
                    pending_numeric_signals.insert(declaration.signal, value);
                }
            }
        }
        let prepared_numeric = self
            .runtime
            .prepare_numeric_text_driver_revision(
                &conservative,
                numeric_entries,
                prepared.store().text_resources(),
                &pending_numeric_signals,
            )
            .map_err(ExecutionSessionPublicationError::NumericText)?;
        let structural_change_possible =
            publication.possible_entry_count() != 0 || !publication.possible_exits().is_empty();
        self.runtime
            .preflight_authored_transaction_shape_with_resources(
                &conservative,
                publication.resource_additions(),
                self.publication_context(),
                prepared.proposed_scene_revision(),
                publication.possible_entry_count(),
                structural_change_possible,
            )
            .map_err(ExecutionSessionPublicationError::Runtime)?;
        if purpose == SemanticPublicationPurpose::TransientGlowLifecycle {
            self.runtime
                .preflight_transient_glow_lifecycle_transaction(
                    &conservative,
                    publication.resource_additions(),
                )
                .map_err(ExecutionSessionPublicationError::Runtime)?;
        }
        if let Some(effective) = effective.as_ref() {
            self.runtime
                .preflight_effective_carry_forward(effective, self.publication_context())
                .map_err(ExecutionSessionPublicationError::Runtime)?;
        }
        preflight_execution_slot_membership_shape(
            &self.slots,
            publication.possible_exits(),
            publication.possible_entry_count(),
        )
        .map_err(ExecutionSessionPublicationError::ExecutionSlot)?;

        if let Some(frame) = prepared_frame {
            let empty = self
                .runtime
                .prepare_effective_property_batch(&[])
                .expect("empty effective writes are valid");
            self.runtime
                .preflight_prepared_frame_commit(frame, effective.as_ref().unwrap_or(&empty))
                .map_err(|error| {
                    ExecutionSessionPublicationError::Runtime(
                        AuthoredPublicationError::PreparedFrame(error),
                    )
                })?;
        }

        let changed_native_bindings = prepared
            .mutations()
            .iter()
            .filter_map(|mutation| match mutation {
                noon_core::SemanticMutation::ChangeSubscription { object, .. } => object.existing(),
                _ => None,
            })
            .collect::<Vec<_>>();
        let (result, store) = prepared.commit_with_store();
        let membership = self
            .reachability
            .apply_transaction_result(store, &result)
            .expect("prepared publication validated every possible reachable object");
        let entered = membership.entered_execution_objects().collect::<Vec<_>>();
        let exited = membership.exited_execution_objects().collect::<Vec<_>>();
        let execution = publication.bind(&result, &membership);
        let (execution, resource_additions, exact_numeric) =
            execution.into_parts_with_numeric_text();
        let exact_numeric = exact_numeric
            .into_iter()
            .map(|entry| noon_runtime::NumericTextDriverRevisionEntry {
                object: entry.object,
                declaration: entry.declaration,
            })
            .collect::<Vec<_>>();
        let prepared_numeric = prepared_numeric.retain_exact(&exact_numeric);
        let execution = ExecutionMutationTransaction::from_mutations(
            execution_prefix
                .into_iter()
                .chain(execution.mutations().iter().cloned())
                .chain(order_patches.into_iter().flatten())
                .chain(execution_suffix),
        );
        if let Some(reactive_enrollment) = scalar.and_then(|scalar| scalar.reactive_enrollment) {
            for projection_enrollment in reactive_enrollment.projection_enrollments {
                let expected = projection_enrollment.execution_signal();
                let signal = self
                    .reactive_projection
                    .commit_input_signal_enrollment(projection_enrollment);
                debug_assert_eq!(signal, expected);
            }
            self.runtime
                .commit_reactive_signal_enrollment_batch(reactive_enrollment.runtime_enrollment);
        }
        let callback = match purpose {
            SemanticPublicationPurpose::Callback(_) => Some(
                self.pending_callback
                    .take()
                    .expect("callback remained pending through semantic preflight")
                    .into_parts(),
            ),
            _ => None,
        };
        let (frame, mut completion) = callback.map_or((frame, None), |(frame, completion)| {
            (Some(frame), Some(completion))
        });
        let expected = self.publication_context();
        let publication = if purpose == SemanticPublicationPurpose::TransientGlowLifecycle {
            self.runtime
                .apply_transient_glow_lifecycle_transaction_with_frame(
                    &execution,
                    resource_additions,
                    effective,
                    frame,
                    expected,
                    store.scene_revision(),
                )
        } else {
            self.runtime
                .apply_authored_execution_transaction_with_frame(
                    &execution,
                    resource_additions,
                    effective,
                    frame,
                    expected,
                    store.scene_revision(),
                )
        };
        publication.expect("runtime publication was fully preflighted before semantic commit");
        // Publish the frame's schedule preview before reconciling membership.
        // Otherwise that old preview could undo an enter/exit in this batch.
        if let Some(completion) = completion.as_mut() {
            self.commit_callback_progress(completion);
        }
        if let Some(revision) = revised_callbacks {
            self.callback_schedule
                .apply_revision(revision, store, self.frame().time);
            self.last_callback_receipt = None;
        }
        if !changed_native_bindings.is_empty() {
            self.callback_schedule
                .refresh_native_bindings(store, changed_native_bindings);
        }
        self.runtime
            .commit_numeric_text_driver_revision(prepared_numeric);
        self.publish_replay_membership(&exited, &entered);
        self.reconcile_callback_membership(&exited, false);
        self.execution_index
            .apply_transaction_result(store, &result);
        self.execution_index.apply_reachability_update(&membership);
        self.reconcile_callback_membership(&entered, true);
        self.refresh_interaction_bindings(store, &result, &entered, &exited);
        self.reconcile_pointer_selection();
        self.last_structural_publication = StructuralPublicationStats {
            preparation: preparation_stats,
            entered_objects: entered.len(),
            exited_objects: exited.len(),
        };
        Ok((result, completion))
    }

    pub const fn last_structural_publication_stats(&self) -> StructuralPublicationStats {
        self.last_structural_publication
    }

    /// Borrow the published attachment column for a drawable or composed owner.
    /// A composed controller has no object geometry and cannot use layout queries.
    pub(crate) fn effective_effects(
        &self,
        store: &SemanticStore,
        node: SemanticNodeId,
    ) -> Result<Option<&noon_compile::CompiledEffectStack>, ExecutionSessionPublicationError> {
        self.require_published_store(store)?;
        store
            .node(node)
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        let index = self
            .execution_index
            .execution_object_id(node)
            .and_then(|object| self.runtime.frame_index_for_object(object))
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        Ok(self.runtime.frame().objects[index].effects.as_deref())
    }

    /// Read an isolated family's owned opacity from the indexed coherent row.
    pub(crate) fn effective_family_opacity(
        &self,
        store: &SemanticStore,
        node: SemanticNodeId,
    ) -> Result<f32, ExecutionSessionPublicationError> {
        self.require_published_store(store)?;
        store
            .node(node)
            .and_then(|node| node.family_style())
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        let object = self
            .execution_index
            .execution_object_id(node)
            .and_then(|object| self.runtime.effective_object(object))
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        Ok(object.style.opacity)
    }

    pub(crate) fn base_editable(&self) -> bool {
        self.require_publication_ready(SemanticPublicationPurpose::AuthoredMutation)
            .is_ok()
    }

    pub(crate) fn fill_edit_conflicts(&self, node: SemanticNodeId) -> bool {
        use noon_core::Property;

        self.execution_object_id(node).is_some_and(|object| {
            self.runtime.object_has_effective_driver(object)
                || self
                    .runtime
                    .frame_index_for_object(object)
                    .is_some_and(|index| {
                        self.runtime
                            .object_timeline_properties(index as u32)
                            .any(|property| {
                                matches!(property, Property::Fill | Property::Transform)
                            })
                    })
        })
    }

    /// Query a live semantic object through its originating store in indexed time.
    /// Both provenance and scene revision must match this published session.
    pub(crate) fn effective_semantic_object(
        &self,
        store: &SemanticStore,
        node: SemanticNodeId,
    ) -> Result<EffectiveSemanticObject<'_>, ExecutionSessionPublicationError> {
        self.require_published_store(store)?;
        store
            .semantic_object_state_checked(node)
            .map_err(|_| ExecutionSessionPublicationError::UnknownObject(node))?;
        let execution_object = self
            .execution_index
            .execution_object_id(node)
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        let object_index = self
            .runtime
            .frame_index_for_object(execution_object)
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        let frame = self.runtime.frame();
        let object = frame
            .objects
            .get(object_index)
            .ok_or(ExecutionSessionPublicationError::UnknownObject(node))?;
        let authored_content_layout_applicable = frame.render_geometries[object_index].is_none()
            && frame.render_transforms[object_index].is_none()
            && frame.reveals[object_index] == 1.0
            && frame.morphs[object_index] == 0.0;
        Ok(EffectiveSemanticObject {
            object,
            publication: self.publication_context(),
            authored_content_layout_applicable,
            render_geometry: frame.render_geometries[object_index].as_deref(),
            render_transform: frame.render_transforms[object_index],
            reveal: frame.reveals[object_index],
            morph: frame.morphs[object_index],
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod object_membership_tests;

#[cfg(test)]
mod audio_tests;
