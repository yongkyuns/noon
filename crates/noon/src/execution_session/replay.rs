//! Finite, opt-in historical execution. Semantic membership stays at the authored
//! frontier; the existing execution projection selects a time-qualified revision.
use super::ExecutionSession;
use noon_core::ObjectId;
use noon_runtime::{
    apply_execution_slot_membership_changes, ReplayError, ReplayLimits, ReplayStats,
};

/// Shared engine reasons why the current source needs observed execution.
/// These are capability metadata, not permission to speculate callback/input work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceExecutionRequirement {
    /// The host continuation has no contract permitting execution ahead of presentation.
    HostEffects,
    HostCallbacks,
    EffectiveDisplay,
    NativeInput,
    Signals,
    /// The existing retained scope or new sparse suffix cannot supply playback.
    ReplayUnavailable(ReplayError),
    /// The original program must complete its existing rendering-host handshake.
    ExternalResources,
}

#[cfg(test)]
mod prefix_probe;

impl ExecutionSession {
    /// Classify before any headless advance. The original source/continuation
    /// must keep executing through its ordinary callback/input protocol; a host
    /// may not reconstruct it or treat an endpoint-only callback sample as history.
    /// Numeric text with fixed driver declarations uses the retained scalar
    /// schedule. Driver changes after the history starts invalidate that scope.
    pub fn source_execution_requirement(&self) -> Option<SourceExecutionRequirement> {
        if !self.callback_schedule.is_empty() {
            Some(SourceExecutionRequirement::HostCallbacks)
        } else if self.derived_display_plan.is_some() {
            Some(SourceExecutionRequirement::EffectiveDisplay)
        } else if self.translation_drag.has_targets()
            || !self.interaction_bindings.is_empty()
            || self.reactive_projection.has_native_input_routes()
        {
            Some(SourceExecutionRequirement::NativeInput)
        } else if self.runtime.inset_2d_views().next().is_some() {
            Some(SourceExecutionRequirement::ReplayUnavailable(
                ReplayError::UnsupportedDomain,
            ))
        } else {
            None
        }
    }

    /// Read the original journal's status without sealing or advancing it.
    pub fn replay_retention_status(&self) -> Result<(), ReplayError> {
        self.runtime.replay_retention_status()
    }

    /// Admit viewer transport over the initial complete immutable projection.
    /// Prior live execution edits retain their explicit history requirements;
    /// seeking to zero does not turn the latest projection into replayable history.
    /// Native reactive inputs, source/callback barriers, effective producers and
    /// retained history need their own recorded playback profile. Ordinary
    /// pointer selection, inspection, click controls and immutable scalar
    /// timelines do not grant those external domains and remain admissible.
    ///
    /// This constant-time check does not prove a finite duration; hosts obtain
    /// the endpoint once with [`Self::finite_playback_end_time`] and may recheck
    /// this ownership condition before applying an explicit control.
    pub fn supports_immutable_playback(&self) -> bool {
        self.runtime.supports_immutable_playback()
            && !self.has_required_callbacks()
            && self.pending_callback.is_none()
            && self.callback_termination.is_none()
            && self.pending_segment_completion.is_none()
            && self.derived_display_plan.is_none()
            && !self.reactive_projection.has_native_input_routes()
            && !self.translation_drag.has_targets()
    }

    /// Engine-admitted endpoint for the finite immutable viewer-control profile.
    /// This read-only admission query uses the existing timeline indices. It
    /// creates neither historical snapshots nor a new clock, and is intended for
    /// host admission/reconfiguration rather than each frame or input occurrence.
    pub fn finite_playback_end_time(&self) -> Option<f64> {
        self.supports_immutable_playback()
            .then(|| self.finite_timeline_end_time())
            .flatten()
    }

    /// Begin finite history retention before driving a deterministic source program.
    /// Ordinary long-lived editable sessions do not retain history by default.
    pub fn begin_replay_retention(&mut self, limits: ReplayLimits) -> Result<(), ReplayError> {
        // Immutable audio schedules are retained with the original runtime;
        // later audio schedule mutations still invalidate this history scope.
        // Playback-control binding history remains outside this profile.
        if self.has_playback_controls() || !self.authoring_preview_tracks.is_empty() {
            return Err(ReplayError::UnsupportedDomain);
        }
        if self.pending_segment_completion.is_some()
            || self.pending_callback.is_some()
            || self.translation_drag_active()
        {
            return Err(ReplayError::Incomplete);
        }
        self.runtime.begin_replay_retention_with_initial_payloads(
            limits,
            self.signal_timeline.entry_count(),
        )?;
        if !self.callback_schedule.is_empty()
            || self.derived_display_plan.is_some()
            || self.translation_drag.has_targets()
        {
            self.runtime.invalidate_replay_domain();
        }
        self.replay_pinned_exits = Some(Default::default());
        Ok(())
    }
    /// Admit backward playback only after all retained revisions and completion
    /// barriers are coherent. Failure never changes the current authored scene.
    pub fn seal_replay(&mut self) -> Result<(), ReplayError> {
        self.ensure_replay_completion()?;
        self.runtime.seal_replay()
    }

    /// Seal only when the viewer may safely take over the still-live owner.
    /// Explicit callers may seal a snapshot with declared input routes; later
    /// input is then rejected by the sealed history scope as usual.
    pub fn seal_replay_for_viewer(&mut self) -> Result<(), ReplayError> {
        if self.reactive_projection.has_native_input_routes() {
            return Err(ReplayError::UnrecordedInput);
        }
        self.seal_replay()
    }

    // Inspect the original session before any ownership/snapshot operation:
    // cloning intentionally retires pending continuation tokens. Runtime history
    // validity and its budget are still checked by runtime.seal_replay().
    fn ensure_replay_completion(&self) -> Result<(), ReplayError> {
        if self.has_playback_controls() {
            return Err(ReplayError::UnsupportedDomain);
        }
        if self.pending_segment_completion.is_some()
            || self.pending_callback.is_some()
            || self.translation_drag_active()
        {
            return Err(ReplayError::Incomplete);
        }
        if !self.callback_schedule.is_empty()
            || self.derived_display_plan.is_some()
            || self.translation_drag.has_targets()
        {
            return Err(ReplayError::UnsupportedDomain);
        }
        Ok(())
    }
    pub fn replay_scope_active(&self) -> bool {
        self.runtime.replay_scope_active()
    }
    pub fn replay_is_sealed(&self) -> bool {
        self.runtime.replay_is_sealed()
    }
    /// The original journal's endpoint, available only after successful sealing.
    pub fn replay_end_time(&self) -> Option<f64> {
        self.runtime.replay_end_time()
    }
    pub fn replay_stats(&self) -> ReplayStats {
        self.runtime.replay_stats()
    }
    /// Explicitly return to the authored frontier and release history and pinned
    /// execution identities. The historical projection cannot be edited in place.
    pub fn discard_replay_retention(&mut self) {
        if let Some(end) = self.runtime.replay_end_time() {
            self.evaluate_signal_timeline(end, super::ExecutionEvaluationMode::Seek)
                .expect("a sealed scalar timeline can restore its authored frontier");
        }
        self.runtime.discard_replay_retention();
        self.pointer_selection.reset();
        self.inspection.clear_indications();
        self.sync_spatial_index();
        self.release_replay_slots();
    }
    /// Retain only the immutable extension's budget marker, not another schedule.
    pub(super) fn commit_scalar_timeline_append(
        &mut self,
        prepared: noon_runtime::PreparedSignalTimelineAppend,
    ) {
        self.runtime.retain_scalar_timeline_change(&prepared);
        self.signal_timeline.commit_append(prepared);
        if self.runtime.replay_scope_active() && !self.runtime.replay_retention_valid() {
            self.release_replay_slots();
        }
    }

    fn release_replay_slots(&mut self) {
        if let Some(pinned) = self.replay_pinned_exits.take() {
            for object in pinned {
                self.slots
                    .remove_object(object)
                    .expect("replay pins own existing slots");
            }
        }
    }
    /// Membership is published once through the normal slot table. During a finite
    /// recording, removed identities remain pinned for earlier renderer frames;
    /// re-entry uses the same slot instead of an unrelated recycled generation.
    pub(super) fn publish_replay_membership(&mut self, exited: &[ObjectId], entered: &[ObjectId]) {
        if let Some(pinned) = self.replay_pinned_exits.as_mut() {
            pinned.extend(exited.iter().copied());
            let additions: Vec<_> = entered
                .iter()
                .copied()
                .filter(|id| !pinned.remove(id))
                .collect();
            apply_execution_slot_membership_changes(&mut self.slots, &[], &additions)
                .expect("exact membership is a subset of the preflighted structural shape");
            if !self.runtime.replay_retention_valid() {
                // Capacity/unsupported-domain failure ends retention immediately,
                // rather than leaking slots until an arbitrarily late source end.
                self.release_replay_slots();
            }
        } else {
            apply_execution_slot_membership_changes(&mut self.slots, exited, entered)
                .expect("exact membership is a subset of the preflighted structural shape");
        }
    }
}

#[cfg(feature = "prepared-prefix")]
mod prefix;

#[cfg(feature = "prepared-prefix")]
pub use prefix::PrefixReader;
#[cfg(all(test, feature = "prepared-prefix"))]
mod playback_tests;
