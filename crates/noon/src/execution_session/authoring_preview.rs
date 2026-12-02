//! Noncommitting preview of exact authored Reveal and Move tracks.

mod transport;

use crate::integration::playback_clock::ClockError;
pub(super) use transport::AuthoringPreviewState;
pub use transport::AuthoringPreviewStatus;

use super::{
    publication::SemanticPublicationPurpose, ExecutionSession, ExecutionSessionPublicationError,
};
use crate::{AuthoringError, DeclaredAnimation, Scene, SceneExecution};
use noon_compile::{
    lower_object_track_values, ExecutionMutationTransaction, ExecutionPatch,
    SemanticInitialAnimationError,
};
use noon_core::{
    AnimationOptions, Property, RateFunction, SemanticAnimationIntent, SemanticMutationTransaction,
    SemanticNodeId, SemanticObjectProperty, SemanticObjectTrackProperty, SemanticStore,
    SemanticVec3, TrackDefinition, TrackId, TrackTiming, TrackValues,
};
use noon_runtime::{AuthoredPublicationError, EvaluationError, FrameState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
#[non_exhaustive]
pub enum AuthoringPreviewError {
    UnsupportedExecution,
    UnsupportedTrack,
    ForeignOrStaleTrack,
    DriverConflict,
    TrackIdExhausted,
    Publication(ExecutionSessionPublicationError),
    Lowering(SemanticInitialAnimationError),
    Runtime(AuthoredPublicationError),
    Evaluation(EvaluationError),
    Clock(ClockError),
}

impl std::fmt::Display for AuthoringPreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedExecution => f.write_str(
                "this execution has other timeline, input, callback, or resource owners",
            ),
            Self::UnsupportedTrack => {
                f.write_str("preview requires an exact planar Reveal or Move track")
            }
            Self::ForeignOrStaleTrack => {
                f.write_str("the animation or target no longer belongs to this scene")
            }
            Self::DriverConflict => f.write_str("preview has more than one driver for a property"),
            Self::TrackIdExhausted => f.write_str("execution track identity exhausted"),
            Self::Publication(error) => error.fmt(f),
            Self::Lowering(error) => error.fmt(f),
            Self::Runtime(error) => error.fmt(f),
            Self::Evaluation(error) => error.fmt(f),
            Self::Clock(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AuthoringPreviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Publication(error) => Some(error),
            Self::Lowering(error) => Some(error),
            Self::Runtime(error) => Some(error),
            Self::Evaluation(error) => Some(error),
            Self::Clock(error) => Some(error),
            _ => None,
        }
    }
}

impl SceneExecution {
    /// Install already authored exact tracks into the existing runtime timeline.
    /// This supports one Move and one Reveal channel per target. Use Layout for
    /// authored edits, then restart preview with the desired declarations.
    pub fn begin_authoring_preview(
        &mut self,
        animations: &[&DeclaredAnimation],
    ) -> Result<(), AuthoringPreviewError> {
        if self.scene().time() != 0.0 {
            return Err(AuthoringPreviewError::UnsupportedExecution);
        }
        if animations.is_empty() {
            return Err(AuthoringPreviewError::UnsupportedTrack);
        }
        let animations = animations
            .iter()
            .map(|animation| {
                animation
                    .require_store(self.scene().integration_store())
                    .map(|()| animation.node_id())
                    .map_err(|_| AuthoringPreviewError::ForeignOrStaleTrack)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.with_store_and_session(|store, session| {
            session.begin_authoring_preview(store, animations)
        })
    }

    /// Preview the attached drawing's authored animation declarations and return its duration.
    /// A static drawing returns `None`. Detached targets can remain in undo history.
    pub fn begin_drawing_preview(&mut self) -> Result<Option<f64>, AuthoringPreviewError> {
        if self.scene().time() != 0.0 {
            return Err(AuthoringPreviewError::UnsupportedExecution);
        }
        self.with_store_and_session(|store, session| {
            let animations = store
                .animation_declarations()
                .filter(|(_, state)| {
                    state.in_drawing()
                        && state
                            .intent()
                            .target()
                            .is_none_or(|target| session.reachability.is_reachable(target))
                })
                .map(|(id, _)| id)
                .collect::<Vec<_>>();
            session.begin_authoring_preview(store, animations)?;
            Ok(session
                .authoring_preview
                .as_ref()
                .map(|preview| preview.duration))
        })
    }

    /// Sample a finite preview at the requested authored time, independent of
    /// the platform clock and sequential source completion.
    pub fn seek_authoring_preview(
        &mut self,
        time: f64,
    ) -> Result<&FrameState, AuthoringPreviewError> {
        self.with_store_and_session(|store, session| {
            session
                .require_published_store(store)
                .map_err(AuthoringPreviewError::Publication)?;
            session.sample_authoring_preview(time)
        })?;
        Ok(self.session().frame())
    }

    /// Present the authored base even when a Reveal begins hidden at time zero.
    pub fn show_authoring_layout(&mut self) -> Result<(), AuthoringPreviewError> {
        self.with_store_and_session(|store, session| {
            session
                .require_published_store(store)
                .map_err(AuthoringPreviewError::Publication)?;
            let Some(preview) = &session.authoring_preview else {
                return Ok(());
            };
            let patches = preview
                .tracks
                .values()
                .copied()
                .map(ExecutionPatch::RemoveTrack);
            session.publish_preview_tracks(patches.collect())?;
            session.authoring_preview = None;
            Ok(())
        })
    }
}

impl Scene {
    pub(crate) fn publish_planar_track_edit(
        &mut self,
        animation: SemanticNodeId,
        timing: TrackTiming,
        endpoint: Option<SemanticVec3>,
        transaction: SemanticMutationTransaction,
    ) -> Result<(), AuthoringError> {
        if !supported_timing(timing) {
            return Err(AuthoringError::InvalidAnimationDeclaration(
                "authoring preview requires finite nonnegative start time, positive duration, and linear, smooth, or sine easing",
            ));
        }
        let Some(session) = self.running_execution() else {
            return self.apply_semantic_transaction(transaction).map(|_| ());
        };
        if !session.authoring_preview_active() {
            if session.finite_timeline_end_time() != Some(0.0)
                || session.runtime.has_timeline_tracks()
            {
                return Err(AuthoringError::InvalidAnimationDeclaration(
                    "cannot edit a track in an ordinary running timeline",
                ));
            }
            return self.apply_semantic_transaction(transaction).map(|_| ());
        }
        self.with_running_execution(|store, _, session| {
            let id = session
                .authoring_preview
                .as_ref()
                .and_then(|preview| preview.tracks.get(&animation))
                .copied()
                .ok_or(AuthoringError::InvalidAnimationDeclaration(
                    "return to Layout to edit a track outside the current preview",
                ))?;
            let mut store = store.borrow_mut();
            let state = store.semantic_animation_state(animation).map_err(|_| {
                AuthoringError::InvalidAnimationDeclaration("the preview track is stale")
            })?;
            let SemanticAnimationIntent::ObjectPropertyTrack {
                target,
                property,
                values,
                time_map,
                timing: previous_timing,
            } = state.intent()
            else {
                unreachable!("preview scope retains exact tracks")
            };
            let object = session
                .execution_object_id(*target)
                .ok_or(ExecutionSessionPublicationError::UnknownObject(*target))?;
            let (property, mut values) =
                lower_object_track_values(&store, animation, *property, values).map_err(|_| {
                    AuthoringError::InvalidAnimationDeclaration("cannot lower the preview track")
                })?;
            if let Some(endpoint) = endpoint {
                let TrackValues::Vec2 { to, .. } = &mut values else {
                    unreachable!("only the Move track carries a positional endpoint")
                };
                *to = endpoint.lower_xy_f32().map_err(|_| {
                    AuthoringError::InvalidAnimationDeclaration(
                        "Move endpoint exceeds the rendering range",
                    )
                })?;
            }
            let duration_changed = previous_timing.start_time + previous_timing.duration
                != timing.start_time + timing.duration;
            let patch = ExecutionPatch::ReplaceTrack(TrackDefinition {
                id,
                object,
                property,
                values,
                timing,
                time_map: time_map.clone(),
            });
            session.apply_semantic_transaction_with_execution(
                &mut store,
                transaction,
                vec![patch],
                None,
                SemanticPublicationPurpose::AuthoringTrackEdit,
            )?;
            if duration_changed {
                session.refresh_authoring_preview_duration();
            }
            Ok(())
        })
    }
}

pub(crate) fn supported_timing(timing: TrackTiming) -> bool {
    timing.start_time.is_finite()
        && timing.start_time >= 0.0
        && timing.duration > 0.0
        && (timing.start_time + timing.duration).is_finite()
        && !timing.reverse_rate_function
        && matches!(
            timing.easing,
            RateFunction::Linear
                | RateFunction::Smooth
                | RateFunction::EaseInSine
                | RateFunction::EaseOutSine
                | RateFunction::EaseInOutSine
        )
}

impl ExecutionSession {
    /// Whether the shared timeline is presenting noncommitting authoring preview.
    pub fn authoring_preview_active(&self) -> bool {
        self.authoring_preview.is_some()
    }

    fn begin_authoring_preview(
        &mut self,
        store: &SemanticStore,
        animations: Vec<noon_core::SemanticNodeId>,
    ) -> Result<(), AuthoringPreviewError> {
        self.require_published_store(store)
            .map_err(AuthoringPreviewError::Publication)?;
        self.require_publication_ready(SemanticPublicationPurpose::AuthoredMutation)
            .map_err(AuthoringPreviewError::Publication)?;
        if self.finite_timeline_end_time() != Some(0.0)
            || self.runtime.has_timeline_tracks()
            || self.reactive_projection.has_native_input_routes()
            || !self.interaction_bindings.is_empty()
            || self.translation_drag_active()
            || !self.runtime.can_sample_authoring_timeline()
        {
            return Err(AuthoringPreviewError::UnsupportedExecution);
        }
        if animations.is_empty() {
            return Ok(());
        }
        let mut patches = Vec::with_capacity(animations.len());
        let mut tracks = BTreeMap::new();
        let mut occupied = BTreeSet::new();
        let mut next = self.next_activation_track_id;
        for animation in animations {
            let state = store
                .semantic_animation_state(animation)
                .map_err(|_| AuthoringPreviewError::ForeignOrStaleTrack)?;
            let SemanticAnimationIntent::ObjectPropertyTrack {
                target,
                property,
                values,
                timing,
                time_map,
            } = state.intent()
            else {
                return Err(AuthoringPreviewError::UnsupportedTrack);
            };
            if !state.in_drawing()
                || !time_map.is_identity()
                || !supported_timing(*timing)
                || state.options() != AnimationOptions::new()
            {
                return Err(AuthoringPreviewError::UnsupportedTrack);
            }
            let semantic_property = match property {
                SemanticObjectTrackProperty::Position => SemanticObjectProperty::Translation,
                SemanticObjectTrackProperty::Reveal => SemanticObjectProperty::Reveal,
                _ => return Err(AuthoringPreviewError::UnsupportedTrack),
            };
            let target_state = store
                .semantic_object_state_checked(*target)
                .map_err(|_| AuthoringPreviewError::ForeignOrStaleTrack)?;
            let object = self
                .execution_object_id(*target)
                .ok_or(AuthoringPreviewError::ForeignOrStaleTrack)?;
            if target_state.transform.as_planar().is_none()
                || target_state.spatial_properties().is_some()
                || target_state
                    .signal_bindings()
                    .iter()
                    .any(|binding| binding.property() == semantic_property)
            {
                return Err(AuthoringPreviewError::DriverConflict);
            }
            let (property, values) = lower_object_track_values(store, animation, *property, values)
                .map_err(AuthoringPreviewError::Lowering)?;
            if !occupied.insert((object, property == Property::Reveal)) {
                return Err(AuthoringPreviewError::DriverConflict);
            }
            let raw = next.ok_or(AuthoringPreviewError::TrackIdExhausted)?;
            next = raw.checked_add(1);
            let id = TrackId::new(raw);
            tracks.insert(animation, id);
            patches.push(ExecutionPatch::AddTrack(TrackDefinition {
                id,
                object,
                property,
                values,
                timing: *timing,
                time_map: time_map.clone(),
            }));
        }
        let epoch = self.publication_context().frame_epoch();
        if self.frame().time != 0.0
            && epoch
                .checked_next()
                .and_then(|epoch| epoch.checked_next())
                .is_none()
        {
            return Err(AuthoringPreviewError::Evaluation(
                EvaluationError::FrameEpochExhausted(epoch),
            ));
        }
        self.publish_preview_tracks(patches)?;
        self.next_activation_track_id = next;
        if self.frame().time != 0.0 {
            self.runtime
                .seek_authoring_timeline(0.0)
                .expect("authoring preview was validated before installation");
        }
        let duration = self
            .finite_timeline_end_time()
            .expect("admitted drawing has a finite preview duration");
        self.authoring_preview = Some(AuthoringPreviewState::new(tracks, duration));
        Ok(())
    }

    fn publish_preview_tracks(
        &mut self,
        patches: Vec<ExecutionPatch>,
    ) -> Result<(), AuthoringPreviewError> {
        let current = self.publication_context();
        self.runtime
            .apply_authored_execution_transaction(
                &ExecutionMutationTransaction::from_mutations(patches),
                noon_compile::CompiledResources::default(),
                current,
                current.scene_revision(),
            )
            .map_err(AuthoringPreviewError::Runtime)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, RateFunction, Scene, SemanticAnimationCompositionKind, Vec2};
    use noon_core::TrackTiming;

    fn drawing() -> (Scene, crate::Mobject, [DeclaredAnimation; 2]) {
        let mut scene = Scene::new();
        let card = scene.rectangle(2.0, 1.0).unwrap();
        let unrelated = scene.circle(1.0).unwrap();
        scene.set_fill(&card, Color::BLUE, 1.0).unwrap();
        scene.add(&card).unwrap();
        scene.set_translation(&unrelated, -4.0, 0.0).unwrap();
        scene.add(&unrelated).unwrap();
        let reveal = scene
            .declare_reveal(&card, TrackTiming::new(0.0, 1.0, RateFunction::Linear))
            .unwrap();
        let movement = scene
            .declare_move(
                &card,
                (0.0, 0.0),
                (4.0, 0.0),
                TrackTiming::new(1.0, 2.0, RateFunction::Linear),
            )
            .unwrap();
        (scene, card, [reveal, movement])
    }

    #[test]
    fn preview_transport_pauses_during_a_gap_and_reanchors_after_scrubbing() {
        use noon_runtime::TimelineWakeState::{Continuous, Deadline, Quiescent};

        let (mut scene, _, [reveal, _]) = drawing();
        scene
            .edit_planar_track(
                &reveal,
                TrackTiming::new(0.5, 0.5, RateFunction::Linear),
                None,
            )
            .unwrap();
        let mut execution = scene.into_execution().unwrap();
        let revision = execution.scene().revision();
        assert_eq!(execution.begin_drawing_preview().unwrap(), Some(3.0));
        assert_eq!(
            execution
                .authoring_preview_status()
                .unwrap()
                .wake
                .timeline(),
            Quiescent
        );

        assert_eq!(
            execution.play_authoring_preview().unwrap().wake.timeline(),
            Continuous
        );
        let start = execution.tick_authoring_preview(10_000.0).unwrap();
        assert_eq!(start.time, 0.0);
        assert_eq!(start.wake.timeline(), Deadline(0.5));

        let paused = execution.pause_authoring_preview(10_250.0).unwrap();
        assert!(!paused.playing);
        assert_eq!(paused.time, 0.25);
        assert_eq!(paused.wake.timeline(), Quiescent);
        assert_eq!(
            execution.tick_authoring_preview(13_000.0).unwrap().time,
            0.25
        );

        assert_eq!(
            execution.seek_authoring_preview(0.75).unwrap().reveals[0],
            0.5
        );
        execution.play_authoring_preview().unwrap();
        assert_eq!(
            execution.tick_authoring_preview(15_000.0).unwrap().time,
            0.75
        );
        assert_eq!(
            execution.tick_authoring_preview(15_250.0).unwrap().time,
            1.0
        );
        let before = execution.session().publication_context();
        let status = execution.authoring_preview_status();
        assert!(matches!(
            execution.tick_authoring_preview(15_000.0),
            Err(AuthoringPreviewError::Clock(
                ClockError::TimestampWentBackwards { .. }
            ))
        ));
        assert_eq!(execution.authoring_preview_status(), status);
        assert_eq!(execution.session().publication_context(), before);

        execution.seek_authoring_preview(0.75).unwrap();
        let reanchored = execution.tick_authoring_preview(16_500.0).unwrap();
        assert_eq!(reanchored.time, 0.75);
        assert!(reanchored.playing);

        let end = execution.tick_authoring_preview(19_000.0).unwrap();
        assert_eq!(end.time, 3.0);
        assert!(!end.playing);
        assert_eq!(end.wake.timeline(), Quiescent);
        let restarted = execution.play_authoring_preview().unwrap();
        assert_eq!(restarted.time, 0.0);
        assert!(restarted.playing);
        execution.show_authoring_layout().unwrap();
        assert_eq!(execution.authoring_preview_status(), None);
        assert_eq!(execution.scene().revision(), revision);
    }

    #[test]
    fn preview_edits_replace_one_active_channel_and_can_be_reversed_in_place() {
        let (scene, card, [reveal, movement]) = drawing();
        let mut execution = scene.into_execution().unwrap();
        execution
            .begin_authoring_preview(&[&reveal, &movement])
            .unwrap();
        execution.seek_authoring_preview(2.0).unwrap();
        let revision = execution.scene().revision();
        let track_id = movement.node_id();
        execution.session_mut().take_frame_changes();
        let edit = execution
            .scene_mut()
            .edit_planar_track(
                &movement,
                TrackTiming::new(1.0, 1.0, RateFunction::Linear),
                Some((6.0, -2.0)),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            execution.scene().revision(),
            revision.checked_next().unwrap()
        );
        assert_eq!(movement.node_id(), track_id);
        assert_eq!(execution.authoring_preview_status().unwrap().duration, 2.0);
        assert_eq!(
            execution
                .scene()
                .effective(&card)
                .unwrap()
                .transform
                .translation,
            Vec2::new(6.0, -2.0)
        );
        assert_eq!(execution.session().last_patch_stats().objects_recomputed, 1);
        assert_eq!(
            execution
                .session_mut()
                .take_frame_changes()
                .object_indices(),
            &[0]
        );

        let context = execution.session().publication_context();
        assert!(execution
            .scene_mut()
            .edit_planar_track(
                &movement,
                TrackTiming::new(1.0, 1.0, RateFunction::Linear),
                Some((f64::INFINITY, 0.0)),
            )
            .is_err());
        assert_eq!(execution.session().publication_context(), context);
        edit.reverse(execution.scene_mut()).unwrap();
        assert_eq!(execution.authoring_preview_status().unwrap().duration, 3.0);
        assert_eq!(
            execution
                .scene()
                .effective(&card)
                .unwrap()
                .transform
                .translation,
            Vec2::new(2.0, 0.0)
        );
    }

    #[test]
    fn layout_and_local_backward_preview_agree_with_the_ordinary_immutable_plan() {
        let (scene, card, [reveal, movement]) = drawing();
        let mut execution = scene.into_execution().unwrap();
        let revision = execution.scene().revision();
        let authored = execution.scene().authored(&card).unwrap();

        let (mut source, _, tracks) = drawing();
        let root = source
            .declare_animation(
                SemanticAnimationIntent::Composition {
                    kind: SemanticAnimationCompositionKind::Parallel,
                    children: tracks.iter().map(DeclaredAnimation::node_id).collect(),
                },
                AnimationOptions::new(),
            )
            .unwrap();
        let mut ordinary = source.into_execution_with_animation_root(&root).unwrap();
        assert_eq!(execution.session().frame().reveals[0], 1.0);
        execution
            .begin_authoring_preview(&[&reveal, &movement])
            .unwrap();
        assert_eq!(execution.session().frame().reveals[0], 0.0);
        for time in [0.25, 3.0, 2.25, 0.0] {
            execution.session_mut().take_frame_changes();
            let preview = execution.seek_authoring_preview(time).unwrap();
            let expected = ordinary.seek(time).unwrap();
            assert_eq!(preview.objects[0].transform, expected.objects[0].transform);
            assert_eq!(preview.reveals, expected.reveals);
            let changes = execution.session_mut().take_frame_changes();
            assert!(changes.object_indices().iter().all(|&index| index == 0));
        }
        assert_eq!(execution.scene().revision(), revision);
        assert_eq!(execution.scene().authored(&card).unwrap(), authored);
        execution.show_authoring_layout().unwrap();
        assert_eq!(execution.session().frame().reveals[0], 1.0);
        assert_eq!(execution.scene().revision(), revision);
        assert_eq!(
            execution
                .scene()
                .effective(&card)
                .unwrap()
                .transform
                .translation,
            Vec2::ZERO
        );
        assert_eq!(execution.scene().authored(&card).unwrap(), authored);
    }
}
