use std::{ops::RangeInclusive, rc::Rc};

use noon_core::{semantic_scene_root_contains, SemanticNodeId, TrackTiming};

use super::{SceneEditError, SceneEditReceipt};
use crate::{
    execution_session::authoring_preview::supported_timing, AuthoringError, DeclaredAnimation,
    Scene,
};

/// Which values an interactive timing edit can change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanarTimingDragMode {
    /// Move either edge to a snap point while preserving the action's duration.
    Move,
    /// Move the end of the action while preserving its start time.
    TrimEnd,
}

/// Authored timing and snap points captured at the start of an interactive edit.
/// Sampling this value leaves the scene and its preview untouched.
pub struct PlanarTimingDrag {
    animation: DeclaredAnimation,
    root: SemanticNodeId,
    base: TrackTiming,
    mode: PlanarTimingDragMode,
    minimum_duration: f64,
    snap_window: RangeInclusive<f64>,
    snap_times: Vec<f64>,
}

impl PlanarTimingDrag {
    pub fn animation_id(&self) -> SemanticNodeId {
        self.animation.node_id()
    }

    pub fn mode(&self) -> PlanarTimingDragMode {
        self.mode
    }

    /// Sample a displacement in seconds. A snap tolerance in seconds enables
    /// snapping and the second return value gives the chosen guide time.
    pub fn sample(
        &self,
        delta: f64,
        snap_tolerance: Option<f64>,
    ) -> Result<(TrackTiming, Option<f64>), SceneEditError> {
        if !delta.is_finite() || snap_tolerance.is_some_and(|value| !valid_time(value)) {
            return Err(SceneEditError::Unsupported("invalid timing drag sample"));
        }
        let mut timing = self.base;
        match self.mode {
            PlanarTimingDragMode::Move => timing.start_time = (timing.start_time + delta).max(0.0),
            PlanarTimingDragMode::TrimEnd => {
                timing.duration = (timing.duration + delta).max(self.minimum_duration);
            }
        }
        let snapped = snap_tolerance.and_then(|tolerance| self.snap(&mut timing, tolerance));
        if snapped.is_none() {
            timing = self.shorten_unsnapped(timing);
        }
        if !supported_timing(timing) {
            return Err(SceneEditError::Unsupported(
                "timing drag exceeds the drawing time range",
            ));
        }
        Ok((timing, snapped))
    }

    fn shorten_unsnapped(&self, timing: TrackTiming) -> TrackTiming {
        let mut concise = timing;
        match self.mode {
            PlanarTimingDragMode::Move => {
                concise.start_time = shorter_drag_time(timing.start_time, self.base.start_time);
            }
            PlanarTimingDragMode::TrimEnd => {
                concise.duration = shorter_drag_time(timing.duration, self.base.duration);
                if concise.duration < self.minimum_duration {
                    return timing;
                }
            }
        }
        let same_order = |before: f64, after: f64| {
            if before == after {
                return true;
            }
            let low = before.min(after);
            let high = before.max(after);
            if !self.snap_window.contains(&low) || !self.snap_window.contains(&high) {
                return false;
            }
            let first = self.snap_times.partition_point(|&time| time < low);
            self.snap_times.get(first).is_none_or(|&time| time > high)
        };
        if same_order(timing.start_time, concise.start_time)
            && same_order(
                timing.start_time + timing.duration,
                concise.start_time + concise.duration,
            )
        {
            concise
        } else {
            timing
        }
    }

    fn snap(&self, timing: &mut TrackTiming, tolerance: f64) -> Option<f64> {
        let start = timing.start_time;
        let end = start + timing.duration;
        let nearest = |time: f64, minimum: f64| {
            let split = self
                .snap_times
                .partition_point(|&point| point < time.max(minimum));
            self.snap_times[..split]
                .last()
                .into_iter()
                .chain(self.snap_times.get(split))
                .copied()
                .filter(|&point| point >= minimum && (point - time).abs() <= tolerance)
                .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
        };
        match self.mode {
            PlanarTimingDragMode::Move => {
                let leading = nearest(start, 0.0);
                let trailing = nearest(end, timing.duration);
                if let Some(time) = trailing.filter(|&time| {
                    leading.is_none_or(|leading| (time - end).abs() < (leading - start).abs())
                }) {
                    timing.start_time = time_before(time, timing.duration);
                    Some(time)
                } else {
                    leading.inspect(|&time| timing.start_time = time)
                }
            }
            PlanarTimingDragMode::TrimEnd => {
                let time = nearest(end, start + self.minimum_duration)?;
                let duration = time_before(time, start);
                if duration < self.minimum_duration {
                    return None;
                }
                timing.duration = duration;
                Some(time)
            }
        }
    }
}

impl Scene {
    /// Prepare a timing drag for a mounted drawing action. Snap points come
    /// from other mounted drawing actions and cues in the given time window.
    /// The minimum duration is in seconds and cannot lengthen the original action.
    pub fn begin_planar_timing_drag(
        &self,
        animation: &DeclaredAnimation,
        mode: PlanarTimingDragMode,
        minimum_duration: f64,
        snap_window: RangeInclusive<f64>,
    ) -> Result<PlanarTimingDrag, SceneEditError> {
        if !(valid_time(minimum_duration)
            && minimum_duration > 0.0
            && valid_time(*snap_window.start())
            && valid_time(*snap_window.end()))
            || snap_window.is_empty()
        {
            return Err(SceneEditError::Unsupported("invalid timing drag bounds"));
        }
        let base = self.timing_drag_track(animation)?;
        let mut snap_times = self.timing_snap_points(animation.node_id(), snap_window.clone())?;
        snap_times.sort_unstable_by(f64::total_cmp);
        snap_times.dedup();
        Ok(PlanarTimingDrag {
            animation: animation.clone(),
            root: self.root(),
            base,
            mode,
            minimum_duration: base.duration.min(minimum_duration),
            snap_window,
            snap_times,
        })
    }

    /// Apply the sampled timing through the existing reversible track edit.
    /// Reject an edit if its original timing or its chosen snap time changed.
    pub fn commit_planar_timing_drag(
        &mut self,
        drag: &PlanarTimingDrag,
        delta: f64,
        snap_tolerance: Option<f64>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let current = self.timing_drag_track(&drag.animation)?;
        if self.root() != drag.root || current != drag.base {
            return Err(SceneEditError::Stale);
        }
        let (timing, snapped) = drag.sample(delta, snap_tolerance)?;
        if let Some(time) = snapped {
            if self
                .timing_snap_points(drag.animation_id(), time..=time)?
                .is_empty()
            {
                return Err(SceneEditError::Stale);
            }
        }
        self.edit_planar_track(&drag.animation, timing, None)
    }

    fn timing_drag_track(
        &self,
        animation: &DeclaredAnimation,
    ) -> Result<TrackTiming, SceneEditError> {
        if !Rc::ptr_eq(animation.integration_store(), self.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        let store = self.integration_store().borrow();
        let state = store
            .semantic_animation_state(animation.node_id())
            .map_err(|_| SceneEditError::Stale)?;
        let target = state.intent().target().ok_or(SceneEditError::Unsupported(
            "expected a planar drawing action",
        ))?;
        if !state.in_drawing()
            || !semantic_scene_root_contains(&store, self.root(), target)
                .map_err(AuthoringError::from)?
        {
            return Err(SceneEditError::Stale);
        }
        state
            .planar_edit_values()
            .map(|(timing, _)| timing)
            .filter(|&timing| supported_timing(timing))
            .ok_or(SceneEditError::Unsupported(
                "expected a planar drawing action",
            ))
    }

    fn timing_snap_points(
        &self,
        animation: SemanticNodeId,
        window: RangeInclusive<f64>,
    ) -> Result<Vec<f64>, SceneEditError> {
        let store = self.integration_store().borrow();
        let mut times = Vec::new();
        for (node, state) in store.animation_declarations() {
            if node == animation || !state.in_drawing() {
                continue;
            }
            let (Some(target), Some((timing, _))) =
                (state.intent().target(), state.planar_edit_values())
            else {
                continue;
            };
            if !supported_timing(timing) {
                continue;
            }
            let endpoints = [timing.start_time, timing.start_time + timing.duration];
            if endpoints.iter().any(|time| window.contains(time))
                && semantic_scene_root_contains(&store, self.root(), target)
                    .map_err(AuthoringError::from)?
            {
                times.extend(endpoints.into_iter().filter(|time| window.contains(time)));
            }
        }
        times.extend(
            self.sections()
                .iter()
                .map(|cue| cue.time)
                .filter(|time| window.contains(time)),
        );
        Ok(times)
    }
}

fn valid_time(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn shorter_drag_time(value: f64, original: f64) -> f64 {
    if value == original || !value.is_finite() {
        return value;
    }
    // A decimal neighbor can remove pointer arithmetic noise without imposing a timing grid.
    let neighbors = [value.next_down(), value.next_up()];
    for scale in [1.0, 10.0, 100.0, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9] {
        let decimal = (value * scale).round() / scale;
        if decimal == value
            || (decimal > 0.0 && decimal != original && neighbors.contains(&decimal))
        {
            return decimal;
        }
    }
    value
}

fn time_before(time: f64, offset: f64) -> f64 {
    let value = time - offset;
    // In a sequence, the preceding action cannot round past the join.
    if value + offset > time {
        value.next_down()
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlanarAnimation, RateFunction, SectionType};

    fn timing(start: f64, duration: f64) -> TrackTiming {
        TrackTiming::new(start, duration, RateFunction::Linear)
    }

    fn reveal(scene: &mut Scene, start: f64, duration: f64) -> (crate::Mobject, DeclaredAnimation) {
        let object = scene.square(1.0).unwrap();
        scene.add(&object).unwrap();
        let (track, _) = scene
            .add_planar_track(&object, PlanarAnimation::Reveal, timing(start, duration))
            .unwrap();
        (object, track)
    }

    #[test]
    fn move_uses_visible_mounted_edges_and_commits_one_reversible_timing() {
        let mut scene = Scene::new();
        let card = scene.square(1.0).unwrap();
        scene.add(&card).unwrap();
        let (target, _) = scene
            .add_planar_track(
                &card,
                PlanarAnimation::Move {
                    from: (0.0, 0.0),
                    to: (2.0, 0.0),
                },
                timing(1.0, 1.0),
            )
            .unwrap();
        reveal(&mut scene, 2.0, 1.05);
        reveal(&mut scene, 1.92, 5.0);
        let (detached, _) = reveal(&mut scene, 1.96, 1.0);
        scene.remove(&detached).unwrap();
        let drag = scene
            .begin_planar_timing_drag(&target, PlanarTimingDragMode::Move, 0.01, 1.95..=4.0)
            .unwrap();
        let before = scene.revision();
        assert_eq!(drag.sample(0.95, None).unwrap(), (timing(1.95, 1.0), None));
        assert_eq!(
            drag.sample(0.95, Some(0.1)).unwrap(),
            (timing(2.0, 1.0), Some(2.0))
        );
        assert_eq!(target.planar_track().unwrap().0, timing(1.0, 1.0));
        assert_eq!(scene.revision(), before);
        let undo = scene
            .commit_planar_timing_drag(&drag, 0.95, Some(0.1))
            .unwrap()
            .unwrap();
        assert_eq!(target.planar_track().unwrap().0, timing(2.0, 1.0));
        let redo = undo.reverse(&mut scene).unwrap();
        assert_eq!(target.planar_track().unwrap().0, timing(1.0, 1.0));
        redo.reverse(&mut scene).unwrap();
        assert_eq!(target.planar_track().unwrap().0, timing(2.0, 1.0));
    }

    #[test]
    fn unsnapped_drag_shortens_pointer_noise_and_preserves_precise_joins() {
        let mut scene = Scene::new();
        let (_, target) = reveal(&mut scene, 0.0, 1.0);
        let delta = 23.0 * 0.0125;
        let begin = |scene: &Scene, window| {
            scene
                .begin_planar_timing_drag(&target, PlanarTimingDragMode::Move, 0.0125, window)
                .unwrap()
        };
        let drag = begin(&scene, 0.0..=2.0);
        assert_eq!(
            drag.sample(delta, None).unwrap(),
            (timing(0.2875, 1.0), None)
        );
        let tiny = f64::from_bits(1);
        assert_eq!(drag.sample(tiny, None).unwrap().0.start_time, tiny);
        let undo = scene
            .commit_planar_timing_drag(&drag, delta, None)
            .unwrap()
            .unwrap();
        assert_eq!(target.planar_track().unwrap().0, timing(0.2875, 1.0));
        undo.reverse(&mut scene).unwrap();

        assert_eq!(
            begin(&scene, 0.0..=0.25).sample(delta, None).unwrap(),
            (timing(delta, 1.0), None)
        );
        reveal(&mut scene, delta, 0.5);
        assert_eq!(
            begin(&scene, 0.0..=2.0).sample(delta, None).unwrap(),
            (timing(delta, 1.0), None)
        );
        scene
            .edit_planar_track(&target, timing(delta, 1.0), None)
            .unwrap();
        assert_eq!(
            begin(&scene, 0.0..=2.0).sample(0.0, None).unwrap(),
            (timing(delta, 1.0), None)
        );
    }

    #[test]
    fn timing_snap_respects_trim_limits_and_float_joins() {
        let mut scene = Scene::new();
        let (_, target) = reveal(&mut scene, 0.076, 0.04);
        scene
            .next_section_at("Join", SectionType::Normal, 0.11)
            .unwrap();
        let shifted = scene
            .begin_planar_timing_drag(&target, PlanarTimingDragMode::Move, 0.001, 0.0..=1.0)
            .unwrap();
        let (moved, guide) = shifted.sample(0.0, Some(0.01)).unwrap();
        assert_eq!(guide, Some(0.11));
        assert_eq!(moved, timing(0.07_f64.next_down(), 0.04));
        assert!(moved.start_time + moved.duration <= 0.11);

        let trimmed = scene
            .begin_planar_timing_drag(&target, PlanarTimingDragMode::TrimEnd, 0.035, 0.0..=1.0)
            .unwrap();
        assert_eq!(
            trimmed.sample(-1.0, Some(0.01)).unwrap(),
            (timing(0.076, 0.035), None)
        );
        let trimmed = scene
            .begin_planar_timing_drag(&target, PlanarTimingDragMode::TrimEnd, 0.01, 0.0..=1.0)
            .unwrap();
        let (ending, guide) = trimmed.sample(0.0, Some(0.01)).unwrap();
        assert_eq!(guide, Some(0.11));
        assert_eq!(ending, timing(0.076, 0.11 - 0.076));
    }

    #[test]
    fn commit_rejects_foreign_or_stale_drag_without_mutating_the_scene() {
        let mut scene = Scene::new();
        let (_, target) = reveal(&mut scene, 0.25, 0.5);
        let (_, reference) = reveal(&mut scene, 0.5, 0.7);
        let drag = scene
            .begin_planar_timing_drag(&target, PlanarTimingDragMode::Move, 0.01, 0.0..=1.0)
            .unwrap();
        assert_eq!(
            drag.sample(0.23, Some(0.06)).unwrap(),
            (timing(0.5, 0.5), Some(0.5))
        );
        let mut foreign = Scene::new();
        assert!(matches!(
            foreign.commit_planar_timing_drag(&drag, 0.23, None),
            Err(SceneEditError::Authoring(AuthoringError::ForeignStore))
        ));

        scene
            .edit_planar_track(&reference, timing(0.55, 0.7), None)
            .unwrap();
        let before = scene.revision();
        assert!(matches!(
            scene.commit_planar_timing_drag(&drag, 0.23, Some(0.06)),
            Err(SceneEditError::Stale)
        ));
        assert_eq!(scene.revision(), before);
        assert_eq!(target.planar_track().unwrap().0, timing(0.25, 0.5));
        scene
            .edit_planar_track(&target, timing(0.3, 0.5), None)
            .unwrap();
        assert!(matches!(
            scene.commit_planar_timing_drag(&drag, 0.23, None),
            Err(SceneEditError::Stale)
        ));
        assert_eq!(target.planar_track().unwrap().0, timing(0.3, 0.5));
    }
}
