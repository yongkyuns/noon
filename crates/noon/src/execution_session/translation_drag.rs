//! Native, session-owned translation dragging over the existing pointer ingress.

use std::{collections::BTreeSet, sync::Arc};

use noon_core::{
    NativePointerId, NativePointerInput, NativePointerInputKind, SemanticMutationTransaction,
    SemanticNodeId, SemanticObjectProperty, SemanticStore, SemanticVec3, Vec2,
};

use super::publication::{PreparedRuntimePublication, SemanticPublicationPurpose};
use super::{
    ExecutionSession, ExecutionSessionInputError, NativePointerInputPublication,
    NativePointerInputToken, PointerFillOutcome,
};
use noon_runtime::{EffectivePropertyWrite, PreparedEffectivePropertyBatch};

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveDrag {
    pointer: NativePointerId,
    node: SemanticNodeId,
    object: noon_core::ObjectId,
    press_scene: Vec2,
    authored_before: SemanticVec3,
    effective_before: Vec2,
    translation: Vec2,
}

/// Unpublished restoration of one captured effective translation.  Input and
/// inspection share this metadata so the runtime lease remains live until their
/// one prepared publication has passed every fallible check.
#[derive(Clone, Copy, Debug)]
pub(super) struct PreparedTranslationDragCancellation {
    pub(super) object: noon_core::ObjectId,
    pub(super) base: Vec2,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TranslationDragState {
    targets: Arc<BTreeSet<SemanticNodeId>>,
    active: Option<ActiveDrag>,
    #[cfg(any(feature = "prepared-prefix", test))]
    pub(super) viewer: super::viewer_drag::ViewerDragState,
}

impl TranslationDragState {
    pub(super) fn has_targets(&self) -> bool {
        !self.targets.is_empty()
    }

    pub(super) const fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn target(&self) -> Option<SemanticNodeId> {
        self.active.map(|active| active.node)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TranslationDragError {
    Input(ExecutionSessionInputError),
    ForeignStore,
    NotTarget,
    DriverConflict,
    RetiredTarget,
    StaleUndo,
    ReplaySealed,
    Publication(super::ExecutionSessionPublicationError),
    Semantic(String),
}
impl std::fmt::Display for TranslationDragError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(error) => error.fmt(f),
            Self::ForeignStore => f.write_str("semantic store does not own this drag session"),
            Self::NotTarget => f.write_str("pointer press did not hit a configured drag target"),
            Self::DriverConflict => {
                f.write_str("translation drag conflicts with an active effective driver")
            }
            Self::RetiredTarget => f.write_str("captured drag target is no longer live"),
            Self::StaleUndo => {
                f.write_str("translation drag undo no longer matches the live scene")
            }
            Self::ReplaySealed => f.write_str(
                "discard sealed replay before configuring or acquiring a translation drag",
            ),
            Self::Publication(error) => error.fmt(f),
            Self::Semantic(error) => f.write_str(error),
        }
    }
}
impl std::error::Error for TranslationDragError {}
impl From<ExecutionSessionInputError> for TranslationDragError {
    fn from(value: ExecutionSessionInputError) -> Self {
        Self::Input(value)
    }
}

/// One committed authored translation with its inverse data. Hosts retain this
/// value as their undo action; applying it uses the normal semantic publication.
#[derive(Clone, Debug, PartialEq)]
pub struct TranslationDragUndo {
    store: noon_core::SemanticStoreIdentity,
    runtime: noon_runtime::RuntimeIdentity,
    scene_revision: noon_core::SceneRevision,
    node: SemanticNodeId,
    before: SemanticVec3,
    after: SemanticVec3,
}
impl TranslationDragUndo {
    /// Whether this receipt still names the unchanged authored drag result.
    pub fn is_current(&self, scene: &crate::Scene) -> bool {
        scene
            .running_execution()
            .is_some_and(|session| self.matches(session, &scene.integration_store().borrow()))
    }

    fn matches(&self, session: &ExecutionSession, store: &SemanticStore) -> bool {
        store.identity() == self.store
            && session.runtime_identity() == self.runtime
            && store.scene_revision() == self.scene_revision
            && store
                .semantic_object_state_checked(self.node)
                .is_ok_and(|state| state.transform.translation == self.after)
    }

    /// Restore the previous translation on the running Scene that issued the receipt.
    pub fn undo(self, scene: &mut crate::Scene) -> Result<(), TranslationDragError> {
        let store = std::rc::Rc::clone(scene.integration_store());
        let session = scene
            .running_execution_mut()
            .ok_or(TranslationDragError::StaleUndo)?;
        let mut store = store.borrow_mut();
        self.undo_in_session(session, &mut store)
    }

    /// Convert a newly committed gesture into a reciprocal authored edit for
    /// chronological undo/redo. Capture this while handling the release receipt.
    pub fn into_scene_edit(
        self,
        scene: &crate::Scene,
    ) -> Result<Option<crate::SceneEditReceipt>, TranslationDragError> {
        if !self.is_current(scene) {
            return Err(TranslationDragError::StaleUndo);
        }
        Ok(crate::SceneEditReceipt::translation(
            scene,
            self.node,
            self.before,
            self.after,
        ))
    }

    pub(super) fn undo_in_session(
        self,
        session: &mut ExecutionSession,
        store: &mut SemanticStore,
    ) -> Result<(), TranslationDragError> {
        if !self.matches(session, store) {
            return Err(TranslationDragError::StaleUndo);
        }
        session.apply_drag_authored_translation(store, self.node, self.before)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TranslationDragReceipt {
    pub input: NativePointerInputPublication,
    pub undo: Option<TranslationDragUndo>,
}

impl ExecutionSession {
    pub(crate) fn translation_edit_conflicts(&self, node: SemanticNodeId) -> bool {
        self.execution_object_id(node)
            .is_some_and(|object| self.runtime.translation_drag_conflicts(object))
    }

    /// Configure the complete native target policy. Frontends supply only typed
    /// pointer occurrences; they never choose an object identity per event.
    pub(crate) fn set_translation_drag_targets(
        &mut self,
        targets: impl IntoIterator<Item = SemanticNodeId>,
    ) -> Result<(), TranslationDragError> {
        self.ensure_direct_input_ingress_available()?;
        if self.runtime.replay_is_sealed() {
            return Err(TranslationDragError::ReplaySealed);
        }
        self.cancel_translation_drag()?;
        self.translation_drag.targets = Arc::new(targets.into_iter().collect());
        if self.translation_drag.has_targets() {
            self.runtime.invalidate_replay_domain();
        }
        Ok(())
    }

    pub fn translation_drag_active(&self) -> bool {
        #[cfg(any(feature = "prepared-prefix", test))]
        if self.translation_drag.viewer.is_active() {
            return true;
        }
        self.translation_drag.active.is_some()
    }

    pub fn has_translation_drag_targets(&self) -> bool {
        self.translation_drag.has_targets()
    }

    pub(super) fn prepare_translation_drag_cancellation(
        &self,
    ) -> Result<Option<PreparedTranslationDragCancellation>, ExecutionSessionInputError> {
        let Some(active) = self.translation_drag.active else {
            return Ok(None);
        };
        let base = self
            .runtime
            .translation_drag_base(active.object)
            .ok_or_else(|| {
                ExecutionSessionInputError::Interaction(
                    "captured translation drag target is no longer live".into(),
                )
            })?;
        Ok(Some(PreparedTranslationDragCancellation {
            object: active.object,
            base,
        }))
    }

    /// Commit cancellation through the same prepared frame used by view/input
    /// publication. The lease is restored if the runtime rejects that frame.
    pub(super) fn commit_translation_drag_cancellation(
        &mut self,
        cancellation: PreparedTranslationDragCancellation,
        frame: noon_runtime::PreparedFrameEvaluation,
        effective: PreparedEffectivePropertyBatch,
    ) -> Result<(), ExecutionSessionInputError> {
        let held = self
            .runtime
            .suspend_translation_drag(cancellation.object)
            .ok_or_else(|| {
                ExecutionSessionInputError::Interaction(
                    "captured translation drag target is no longer live".into(),
                )
            })?;
        if let Err(error) = self.runtime.commit_prepared_frame(frame, effective) {
            self.runtime
                .restore_translation_drag(cancellation.object, held);
            return Err(ExecutionSessionInputError::PreparedCommit(error));
        }
        debug_assert!(self
            .translation_drag
            .active
            .is_some_and(|active| active.object == cancellation.object));
        self.translation_drag.active = None;
        self.runtime
            .clear_translation_drag_effective_driver(cancellation.object);
        Ok(())
    }

    pub fn cancel_translation_drag(&mut self) -> Result<(), TranslationDragError> {
        if let Some(cancellation) = self.prepare_translation_drag_cancellation()? {
            self.ensure_direct_input_ingress_available()?;
            let effective = self.prepared_drag_batch(cancellation.object, cancellation.base)?;
            let frame = self
                .runtime
                .prepare_advance_to(self.frame().time)
                .map_err(ExecutionSessionInputError::Evaluation)?;
            self.commit_translation_drag_cancellation(cancellation, frame, effective)?;
        }
        Ok(())
    }

    /// The drag entry uses the same typed, ordered pointer ingress as ordinary
    /// native input. A held stationary pointer has no scheduler/waker work.
    pub fn submit_translation_drag_input(
        &mut self,
        store: &mut SemanticStore,
        token: &NativePointerInputToken,
        input: NativePointerInput,
    ) -> Result<TranslationDragReceipt, TranslationDragError> {
        if !self.translation_drag.has_targets() && !self.translation_drag.is_active() {
            return self
                .submit_native_pointer_input(store, token, input)
                .map(|input| TranslationDragReceipt { input, undo: None })
                .map_err(TranslationDragError::Input);
        }
        self.require_published_store(store)
            .map_err(|_| TranslationDragError::ForeignStore)?;
        self.preflight_native_pointer_input(token, input)?;
        let press_target = if matches!(
            input.kind(),
            NativePointerInputKind::Press { button: 0, .. }
        ) && self.translation_drag.active.is_none()
        {
            let targets = Arc::clone(&self.translation_drag.targets);
            match self
                .pick_native_pointer_fill(token, input, |node| targets.contains(&node))?
                .outcome()
            {
                PointerFillOutcome::Hit(node) => Some(node),
                PointerFillOutcome::Miss => None,
                PointerFillOutcome::NoPosition | PointerFillOutcome::Unsupported { .. } => None,
            }
        } else {
            None
        };
        let start = if let Some(node) = press_target {
            if self.runtime.replay_is_sealed() {
                return Err(TranslationDragError::ReplaySealed);
            }
            // Admit only when release can reconcile without changing the pending
            // segment's target domains or structural completion assumptions.
            self.require_publication_ready(SemanticPublicationPurpose::TranslationDrag(node))
                .map_err(TranslationDragError::Publication)?;
            let object = self
                .execution_object_id(node)
                .ok_or(TranslationDragError::RetiredTarget)?;
            let state = store
                .semantic_object_state_checked(node)
                .map_err(|_| TranslationDragError::RetiredTarget)?;
            if state
                .signal_bindings()
                .iter()
                .any(|binding| binding.property() == SemanticObjectProperty::Translation)
                || self.runtime.translation_drag_conflicts(object)
            {
                return Err(TranslationDragError::DriverConflict);
            }
            let position = input
                .position()
                .ok_or(TranslationDragError::NotTarget)?
                .scene();
            let effective = self
                .runtime
                .effective_transform(object)
                .ok_or(TranslationDragError::RetiredTarget)?;
            self.prepared_drag_batch(object, effective.translation)?;
            Some(ActiveDrag {
                pointer: input.pointer(),
                node,
                object,
                press_scene: position,
                authored_before: state.transform.translation,
                effective_before: effective.translation,
                translation: effective.translation,
            })
        } else {
            None
        };
        let active = self.translation_drag.active;
        let update = active
            .filter(|active| active.pointer == input.pointer())
            .and_then(|active| {
                let point = match input.kind() {
                    NativePointerInputKind::Move(position) => position,
                    _ => return None,
                };
                let translation = active.effective_before + (point.scene() - active.press_scene);
                Some((active, translation))
            });
        let effective = if let Some(start) = start {
            self.prepared_drag_batch(start.object, start.translation)?
        } else if let Some((active, translation)) = update {
            self.prepared_drag_batch(active.object, translation)?
        } else if let Some(active) = active.filter(|active| {
            active.pointer == input.pointer()
                && matches!(input.kind(), NativePointerInputKind::Cancel(_))
        }) {
            self.prepared_drag_batch(
                active.object,
                self.runtime
                    .translation_drag_base(active.object)
                    .ok_or(TranslationDragError::RetiredTarget)?,
            )?
        } else {
            self.empty_effective_batch()
        };
        let release = active.filter(|active| {
            active.pointer == input.pointer()
                && matches!(
                    input.kind(),
                    NativePointerInputKind::Release { button: 0, .. }
                )
        });
        if let Some(active) = release {
            return self.commit_drag_release(store, token, input, active);
        }

        let cancellation = active.filter(|active| {
            active.pointer == input.pointer()
                && matches!(input.kind(), NativePointerInputKind::Cancel(_))
        });
        let suspended = cancellation.and_then(|active| {
            self.runtime
                .suspend_translation_drag(active.object)
                .map(|translation| (active, translation))
        });
        let captured =
            start.is_some() || active.is_some_and(|active| active.pointer == input.pointer());
        let publication = match self
            .submit_native_pointer_input_with_effective(store, token, input, effective, captured)
        {
            Ok(publication) => publication,
            Err(error) => {
                if let Some((active, translation)) = suspended {
                    self.runtime
                        .restore_translation_drag(active.object, translation);
                }
                return Err(error.into());
            }
        };
        if let Some(start) = start {
            self.runtime.invalidate_replay_domain();
            self.runtime
                .adopt_translation_drag(start.object, start.translation);
            self.translation_drag.active = Some(start);
        }
        if let Some((active, translation)) = update {
            self.runtime
                .adopt_translation_drag(active.object, translation);
            self.translation_drag.active = Some(ActiveDrag {
                translation,
                ..active
            });
        }
        if let Some(cancelled) = cancellation {
            self.translation_drag.active = None;
            self.runtime
                .clear_translation_drag_effective_driver(cancelled.object);
        }
        Ok(TranslationDragReceipt {
            input: publication,
            undo: None,
        })
    }

    fn commit_drag_release(
        &mut self,
        store: &mut SemanticStore,
        token: &NativePointerInputToken,
        input: NativePointerInput,
        active: ActiveDrag,
    ) -> Result<TranslationDragReceipt, TranslationDragError> {
        let translation = input.position().map_or(active.translation, |position| {
            active.effective_before + (position.scene() - active.press_scene)
        });
        let after = SemanticVec3::new(
            f64::from(translation.x),
            f64::from(translation.y),
            active.authored_before.z,
        );
        let mut transaction = SemanticMutationTransaction::new();
        transaction.set_property(active.node, SemanticObjectProperty::Translation, after);
        let prepared_semantic = transaction
            .prepare(store)
            .map_err(|error| TranslationDragError::Semantic(error.to_string()))?;
        let native = self.prepare_native_pointer_input_with_effective(
            token,
            input,
            self.empty_effective_batch(),
            true,
        )?;
        let (frame, effective, timeline, metadata) = native.into_parts();
        self.translation_drag.active = None;
        let publication = self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared_semantic,
            Vec::new(),
            PreparedRuntimePublication {
                effective,
                frame,
                ..Default::default()
            },
            SemanticPublicationPurpose::TranslationDrag(active.node),
            None,
            None,
        );
        if let Err(error) = publication {
            self.translation_drag.active = Some(active);
            return Err(TranslationDragError::Publication(error));
        }
        if let Some(pending) = self.pending_segment_completion.as_mut() {
            // Admission proved the persistent edit disjoint from this segment.
            // Advance its proof only after the coherent publication succeeds.
            pending.activation_scene_revision = store.scene_revision();
        }
        let input = self
            .commit_prepared_native_pointer_metadata(timeline, metadata)
            .expect(
                "prepared drag release suppresses click actions and cannot fail after publication",
            );
        self.runtime.release_translation_drag(active.object);
        Ok(TranslationDragReceipt {
            input,
            undo: Some(TranslationDragUndo {
                store: store.identity().clone(),
                runtime: self.runtime_identity(),
                scene_revision: store.scene_revision(),
                node: active.node,
                before: active.authored_before,
                after,
            }),
        })
    }

    fn apply_drag_authored_translation(
        &mut self,
        store: &mut SemanticStore,
        node: SemanticNodeId,
        value: SemanticVec3,
    ) -> Result<(), TranslationDragError> {
        if self.translation_drag.active.is_some() {
            return Err(TranslationDragError::DriverConflict);
        }
        let mut transaction = SemanticMutationTransaction::new();
        transaction.set_property(node, SemanticObjectProperty::Translation, value);
        self.apply_semantic_transaction(store, transaction)
            .map(|_| ())
            .map_err(TranslationDragError::Publication)
    }

    pub(super) fn empty_effective_batch(&self) -> PreparedEffectivePropertyBatch {
        self.runtime
            .prepare_effective_property_batch(&[])
            .expect("an empty effective-property batch is always valid")
    }

    fn prepared_drag_batch(
        &self,
        object: noon_core::ObjectId,
        translation: Vec2,
    ) -> Result<PreparedEffectivePropertyBatch, TranslationDragError> {
        self.runtime
            .prepare_effective_property_batch(&[EffectivePropertyWrite::Translation {
                object,
                translation,
            }])
            .map_err(|_| TranslationDragError::DriverConflict)
    }
}
