//! Host timestamp controls for the bounded authoring preview.

use super::{AuthoringPreviewError, ExecutionSession, SceneExecution};
use crate::integration::playback_clock::PlaybackClock;
use noon_core::{SemanticNodeId, TrackId};
use noon_runtime::{RuntimeWakeState, TimelineWakeState};
use std::collections::BTreeMap;

/// The current authored-time sample and the runtime's request for the next wake.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AuthoringPreviewStatus {
    pub time: f64,
    pub duration: f64,
    pub playing: bool,
    pub wake: RuntimeWakeState,
}

#[derive(Clone, Debug)]
pub(in crate::execution_session) struct AuthoringPreviewState {
    pub(super) tracks: BTreeMap<SemanticNodeId, TrackId>,
    pub(super) duration: f64,
    clock: PlaybackClock,
}

impl AuthoringPreviewState {
    pub(super) fn new(tracks: BTreeMap<SemanticNodeId, TrackId>, duration: f64) -> Self {
        let mut clock = PlaybackClock::once();
        clock.pause();
        Self {
            tracks,
            duration,
            clock,
        }
    }

    pub(in crate::execution_session) fn snapshot(&self, time: f64) -> Self {
        let mut snapshot = Self::new(self.tracks.clone(), self.duration);
        snapshot
            .clock
            .seek(time)
            .expect("preview samples are finite and nonnegative");
        snapshot
    }
}

impl SceneExecution {
    /// Read Preview status. A Layout scene has no active Preview transport.
    pub fn authoring_preview_status(&self) -> Option<AuthoringPreviewStatus> {
        let session = self.session();
        let preview = session.authoring_preview.as_ref()?;
        let mut wake = session.wake_state();
        if !preview.clock.is_playing() {
            wake = wake.without_timeline_wake();
        } else if preview.clock.awaiting_anchor() {
            wake = wake.with_additional_timeline(TimelineWakeState::Continuous);
        }
        Some(AuthoringPreviewStatus {
            time: session.frame().time,
            duration: preview.duration,
            playing: preview.clock.is_playing(),
            wake,
        })
    }

    /// Resume on the next host timestamp. Playing from the endpoint starts at zero.
    pub fn play_authoring_preview(
        &mut self,
    ) -> Result<AuthoringPreviewStatus, AuthoringPreviewError> {
        self.control_authoring_preview(|session| {
            let end = session
                .authoring_preview
                .as_ref()
                .expect("active preview")
                .duration;
            if session.frame().time >= end {
                session.sample_authoring_preview(0.0)?;
            }
            session
                .authoring_preview
                .as_mut()
                .expect("active preview")
                .clock
                .resume();
            Ok(())
        })
    }

    /// Pause at one monotonic host timestamp in milliseconds.
    pub fn pause_authoring_preview(
        &mut self,
        timestamp_ms: f64,
    ) -> Result<AuthoringPreviewStatus, AuthoringPreviewError> {
        self.control_authoring_preview(|session| session.sample_authoring_clock(timestamp_ms, true))
    }

    /// Sample the playing preview from a monotonic host timestamp in milliseconds.
    pub fn tick_authoring_preview(
        &mut self,
        timestamp_ms: f64,
    ) -> Result<AuthoringPreviewStatus, AuthoringPreviewError> {
        self.control_authoring_preview(|session| {
            session.sample_authoring_clock(timestamp_ms, false)
        })
    }

    fn control_authoring_preview(
        &mut self,
        control: impl FnOnce(&mut ExecutionSession) -> Result<(), AuthoringPreviewError>,
    ) -> Result<AuthoringPreviewStatus, AuthoringPreviewError> {
        self.with_store_and_session(|store, session| {
            session
                .require_published_store(store)
                .map_err(AuthoringPreviewError::Publication)?;
            if !session.authoring_preview_active() {
                return Err(AuthoringPreviewError::UnsupportedExecution);
            }
            control(session)
        })?;
        Ok(self
            .authoring_preview_status()
            .expect("controls require active preview"))
    }
}

impl ExecutionSession {
    pub(super) fn sample_authoring_preview(
        &mut self,
        time: f64,
    ) -> Result<(), AuthoringPreviewError> {
        let preview = self
            .authoring_preview
            .as_mut()
            .ok_or(AuthoringPreviewError::UnsupportedExecution)?;
        let mut clock = preview.clock.clone();
        if time >= preview.duration {
            clock.pause();
        }
        clock.seek(time).map_err(AuthoringPreviewError::Clock)?;
        self.runtime
            .seek_authoring_timeline(time)
            .map_err(AuthoringPreviewError::Evaluation)?;
        preview.clock = clock;
        Ok(())
    }

    fn sample_authoring_clock(
        &mut self,
        timestamp_ms: f64,
        pause: bool,
    ) -> Result<(), AuthoringPreviewError> {
        let preview = self
            .authoring_preview
            .as_mut()
            .expect("controls require active preview");
        if !preview.clock.is_playing() {
            return Ok(());
        }
        let mut clock = preview.clock.clone();
        let time = clock
            .scene_time(timestamp_ms)
            .map_err(AuthoringPreviewError::Clock)?
            .min(preview.duration);
        if pause || time == preview.duration {
            clock.pause();
            clock
                .seek(time)
                .expect("preview samples are finite and nonnegative");
        }
        self.runtime
            .seek_authoring_timeline(time)
            .map_err(AuthoringPreviewError::Evaluation)?;
        preview.clock = clock;
        Ok(())
    }

    pub(super) fn refresh_authoring_preview_duration(&mut self) {
        let duration = self
            .finite_timeline_end_time()
            .expect("admitted drawing has a finite preview duration");
        let time = self.frame().time;
        let preview = self
            .authoring_preview
            .as_mut()
            .expect("editing an active preview");
        preview.duration = duration;
        if time >= duration {
            preview.clock.pause();
            preview
                .clock
                .seek(time)
                .expect("preview samples are finite and nonnegative");
        }
    }
}
