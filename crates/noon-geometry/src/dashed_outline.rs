//! Authoring-time dashed outlines in the existing flattened-contour metric.
//!
//! This is a static geometry operation and an independent reference for retained
//! patterned stroke rendering. Do not rebuild these outlines on animation ticks.

use crate::{flatten::flatten_path, GeometryError};
use noon_core::{Vec2, VectorPath};

#[derive(Clone, Debug, PartialEq)]
pub enum DashedOutlineError {
    InvalidParameters,
    UnsupportedMorph,
    PieceLimit,
    Geometry(GeometryError),
}

impl std::fmt::Display for DashedOutlineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidParameters => f.write_str(
                "dash and gap lengths and tolerance must be positive and finite; phase must be finite",
            ),
            Self::UnsupportedMorph => {
                f.write_str("dashed outlines require a resolved, non-morphing source path")
            }
            Self::PieceLimit => f.write_str("dashed outline exceeds its subdivision budget"),
            Self::Geometry(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for DashedOutlineError {}

/// Build a single ordinary stroke-only path at a chosen signed phase.
///
/// Lengths and phase are measured in the source's local coordinates. Positive
/// phase translates the pattern in the traversal direction. Curves reuse the
/// shared contour flattening tolerance, and distance accumulates across bends
/// and successive contours without charging distance for pen lifts. A closed
/// contour of length `L` fits `max(round(L / (dash + gap)), 1)` repeats, preserving
/// the requested ink-to-period ratio. Phase remains a physical distance and is
/// reduced against that contour's fitted period.
///
/// Adjacent ink pieces retain their joins across segment boundaries; gaps and
/// pen lifts begin distinct subpaths. Ink that crosses a closed seam is joined
/// into one subpath, so the seam does not acquire two caps. The caller retains
/// the original path for the underlying rail, fill, or arrowhead. Draw the
/// result with fill disabled.
///
/// This authoring/reference operation is not a per-frame animation mechanism.
/// Unresolved morphs require a resolved source path first.
/// `max_pieces` bounds the number of ink and gap pieces traversed after
/// flattening, including pieces that round to a single render-space point.
pub fn dashed_outline_at_phase(
    path: &VectorPath,
    dash_length: f64,
    gap_length: f64,
    phase: f64,
    tolerance: f32,
    max_pieces: usize,
) -> Result<VectorPath, DashedOutlineError> {
    let period = dash_length + gap_length;
    if !dash_length.is_finite()
        || !gap_length.is_finite()
        || dash_length <= 0.0
        || gap_length <= 0.0
        || !period.is_finite()
        || period <= dash_length
        || period <= gap_length
        || !phase.is_finite()
        || !tolerance.is_finite()
        || tolerance <= 0.0
    {
        return Err(DashedOutlineError::InvalidParameters);
    }
    if path.morph_target().is_some() {
        return Err(DashedOutlineError::UnsupportedMorph);
    }
    let contours = flatten_path(path, tolerance).map_err(DashedOutlineError::Geometry)?;
    let mut budget = max_pieces;
    let mut outline = VectorPath::new();
    let mut distance = 0.0;
    for contour in contours {
        let points = &contour.points;
        if points.len() < 2 {
            continue;
        }
        let segments = points.len() - usize::from(!contour.closed);
        let segment_length = |index: usize| {
            let from = points[index];
            let to = points[(index + 1) % points.len()];
            (f64::from(to.x) - f64::from(from.x)).hypot(f64::from(to.y) - f64::from(from.y))
        };
        let length: f64 = (0..segments).map(segment_length).sum();
        if length == 0.0 {
            continue;
        }
        let (period, dash, gap) = if contour.closed {
            let repeats = (length / period).round().max(1.0);
            // Each repeat consumes at least one budgeted piece. Check before
            // dividing so an overflowing repeat count cannot make a zero period.
            if repeats > budget as f64 {
                return Err(DashedOutlineError::PieceLimit);
            }
            let fitted = length / repeats;
            let dash = fitted * (dash_length / period);
            (fitted, dash, fitted - dash)
        } else {
            (period, dash_length, gap_length)
        };
        let cycle = (distance - phase).rem_euclid(period);
        // rem_euclid can round an extremely small negative residue to its
        // divisor. Canonicalize that equivalent phase to the cycle origin.
        let cycle = if cycle == period { 0.0 } else { cycle };
        let mut ink = cycle < dash;
        let mut remaining = if ink { dash - cycle } else { period - cycle };
        let mut runs: Vec<Vec<Vec2>> = Vec::new();
        let mut active = false;
        for segment in 0..segments {
            let from = points[segment];
            let to = points[(segment + 1) % points.len()];
            let dx = f64::from(to.x) - f64::from(from.x);
            let dy = f64::from(to.y) - f64::from(from.y);
            let length = segment_length(segment);
            if length == 0.0 {
                continue;
            }
            let point = |distance: f64| {
                if distance == 0.0 {
                    from
                } else if distance == length {
                    to
                } else {
                    let t = distance / length;
                    Vec2::new(
                        (f64::from(from.x) + t * dx) as f32,
                        (f64::from(from.y) + t * dy) as f32,
                    )
                }
            };
            let mut offset = 0.0;
            while offset < length {
                budget = budget
                    .checked_sub(1)
                    .ok_or(DashedOutlineError::PieceLimit)?;
                let available = length - offset;
                let piece = remaining.min(available);
                let next = if piece == available {
                    length
                } else {
                    offset + piece
                };
                if next <= offset {
                    return Err(DashedOutlineError::PieceLimit);
                }
                if ink {
                    let start = point(offset);
                    let end = point(next);
                    if start != end {
                        if active {
                            runs.last_mut().expect("active ink run").push(end);
                        } else {
                            runs.push(vec![start, end]);
                        }
                        active = true;
                    }
                }
                if piece == remaining {
                    ink = !ink;
                    remaining = if ink { dash } else { gap };
                    if !ink {
                        active = false;
                    }
                } else {
                    remaining -= piece;
                }
                offset = next;
            }
        }
        if contour.closed
            && runs.len() > 1
            && runs[0][0] == points[0]
            && runs.last().and_then(|run| run.last()) == Some(&points[0])
        {
            let first = runs.remove(0);
            runs.last_mut()
                .expect("closing ink run")
                .extend(first.into_iter().skip(1));
        }
        for run in runs {
            outline = outline.move_to(run[0]);
            for point in run.into_iter().skip(1) {
                outline = outline.line_to(point);
            }
        }
        distance += length;
    }
    Ok(outline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::{PathCommand, StrokeCap, StrokeJoin};

    fn line(x: f32, y: f32) -> PathCommand {
        PathCommand::LineTo {
            to: Vec2::new(x, y),
        }
    }

    fn start(x: f32, y: f32) -> PathCommand {
        PathCommand::MoveTo {
            to: Vec2::new(x, y),
        }
    }

    #[test]
    fn negative_phase_preserves_bend_joins_and_wraps_without_state() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0));
        let outline = dashed_outline_at_phase(&path, 2.0, 1.0, -0.5, 0.002, 64).unwrap();
        assert_eq!(
            outline.commands(),
            &[
                start(0.0, 0.0),
                line(1.5, 0.0),
                start(2.5, 0.0),
                line(3.0, 0.0),
                line(3.0, 1.5),
                start(3.0, 2.5),
                line(3.0, 4.0),
            ]
        );
        let forward = dashed_outline_at_phase(&path, 2.0, 1.0, 0.5, 0.002, 64).unwrap();
        assert_eq!(
            forward.commands(),
            &[
                start(0.5, 0.0),
                line(2.5, 0.0),
                start(3.0, 0.5),
                line(3.0, 2.5),
                start(3.0, 3.5),
                line(3.0, 4.0),
            ]
        );
        for phase in [2.5, -3.5, 5.5, -0.5] {
            assert_eq!(
                dashed_outline_at_phase(&path, 2.0, 1.0, phase, 0.002, 64).unwrap(),
                outline,
            );
        }
    }

    #[test]
    fn pen_lifts_do_not_consume_distance_or_bridge_contours() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .move_to(Vec2::new(10.0, 0.0))
            .line_to(Vec2::new(12.0, 0.0));
        let outline = dashed_outline_at_phase(&path, 2.0, 2.0, 0.0, 0.002, 64).unwrap();
        assert_eq!(
            outline.commands(),
            &[
                start(0.0, 0.0),
                line(2.0, 0.0),
                start(11.0, 0.0),
                line(12.0, 0.0),
            ]
        );
    }

    #[test]
    fn closed_outline_fits_repeats_and_joins_ink_across_the_seam() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close();
        // The 3-4-5 perimeter is 12. Requested period 5 fits two repeats,
        // each with three units of ink and three units of gap.
        let outline = dashed_outline_at_phase(&path, 2.5, 2.5, -1.0, 0.002, 32).unwrap();
        assert_eq!(
            outline.commands(),
            &[
                start(3.0, 2.0),
                line(3.0, 4.0),
                line(2.4, 3.2),
                start(0.6, 0.8),
                line(0.0, 0.0),
                line(2.0, 0.0),
            ]
        );
        for phase in [-13.0, -7.0, 5.0, 11.0] {
            assert_eq!(
                dashed_outline_at_phase(&path, 2.5, 2.5, phase, 0.002, 32).unwrap(),
                outline,
            );
        }
        // A seam-crossing dash is one ordinary subpath: the source anchor is
        // an interior join, even when callers choose round caps for dash ends.
        let mesh = crate::tessellate_styled_with_fill(
            &outline,
            0.05,
            StrokeJoin::Round,
            StrokeCap::Round,
            false,
        )
        .unwrap();
        assert!(!mesh.indices.is_empty());
        assert!(mesh
            .vertices
            .iter()
            .all(|vertex| vertex.surface == crate::PathSurface::Stroke));
    }

    #[test]
    fn closed_fit_preserves_unequal_duty_and_rounds_half_a_repeat_up() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 2.0))
            .line_to(Vec2::new(0.0, 2.0))
            .close();
        let outline = dashed_outline_at_phase(&path, 3.0, 1.0, -0.5, 0.002, 64).unwrap();
        let runs = flatten_path(&outline, 0.002).unwrap();
        // Perimeter 10 fits three repeats rather than 2.5. Three quarters of
        // that perimeter is ink, including the run that crosses the seam.
        assert_eq!(runs.len(), 3);
        let ink: f64 = runs
            .iter()
            .flat_map(|run| run.points.windows(2))
            .map(|points| {
                (f64::from(points[1].x) - f64::from(points[0].x))
                    .hypot(f64::from(points[1].y) - f64::from(points[0].y))
            })
            .sum();
        assert!((ink - 7.5).abs() < 1e-5);
    }

    #[test]
    fn closed_contours_keep_global_distance_and_share_the_piece_budget() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close()
            .move_to(Vec2::new(10.0, 0.0))
            .line_to(Vec2::new(14.0, 0.0))
            .line_to(Vec2::new(14.0, 1.0))
            .line_to(Vec2::new(10.0, 1.0))
            .close();
        // The second perimeter is 10 and keeps period 5. Its global origin
        // is distance 12, so its first ink run is only half a unit long.
        let outline = dashed_outline_at_phase(&path, 2.5, 2.5, 0.0, 0.002, 13).unwrap();
        assert_eq!(
            outline.commands(),
            &[
                start(0.0, 0.0),
                line(3.0, 0.0),
                start(3.0, 3.0),
                line(3.0, 4.0),
                line(1.8, 2.4),
                start(13.0, 0.0),
                line(14.0, 0.0),
                line(14.0, 1.0),
                line(13.5, 1.0),
                start(11.0, 1.0),
                line(10.0, 1.0),
                line(10.0, 0.0),
                line(10.5, 0.0),
            ]
        );
        assert_eq!(
            dashed_outline_at_phase(&path, 2.5, 2.5, 0.0, 0.002, 12),
            Err(DashedOutlineError::PieceLimit)
        );
    }

    #[test]
    fn closed_contours_fit_at_least_one_repeat_and_skip_degenerate_geometry() {
        let empty = VectorPath::new()
            .move_to(Vec2::ZERO)
            .close()
            .move_to(Vec2::new(1.0, 1.0))
            .line_to(Vec2::new(1.0, 1.0))
            .close();
        assert!(dashed_outline_at_phase(&empty, 50.0, 50.0, 0.0, 0.002, 0)
            .unwrap()
            .commands()
            .is_empty());
        let path = empty
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close();
        assert_eq!(
            dashed_outline_at_phase(&path, 50.0, 50.0, 0.0, 0.002, 8)
                .unwrap()
                .commands(),
            &[start(0.0, 0.0), line(3.0, 0.0), line(3.0, 3.0)]
        );
        assert_eq!(
            dashed_outline_at_phase(&path, 1e-308, 1e-308, 0.0, 0.002, 64),
            Err(DashedOutlineError::PieceLimit)
        );
    }

    #[test]
    fn curved_outline_uses_physical_distance_and_ordinary_stroke_mesh() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .quadratic_to(Vec2::new(1.0, 1.0), Vec2::new(2.0, 0.0));
        let outline = dashed_outline_at_phase(&path, 0.5, 0.5, 0.0, 0.0001, 4096).unwrap();
        // The analytic arc length of (2t, 2t(1-t)) is sqrt(2) + asinh(1).
        // This crosses two full periods and ends within the third dash.
        let expected_ink_length = 2.0_f64.sqrt() + 1.0_f64.asinh() - 1.0;
        let mut previous = None;
        let mut actual = 0.0;
        let mut moves = 0;
        for &command in outline.commands() {
            match command {
                PathCommand::MoveTo { to } => {
                    moves += 1;
                    previous = Some(to);
                }
                PathCommand::LineTo { to } => {
                    let from = previous.unwrap();
                    actual += f64::from((to - from).length());
                    previous = Some(to);
                }
                _ => panic!("expected a flattened ordinary stroke outline"),
            }
        }
        assert_eq!(moves, 3);
        assert!((actual - expected_ink_length).abs() < 0.002);
        let mesh = crate::tessellate_styled_with_fill(
            &outline,
            0.05,
            StrokeJoin::Round,
            StrokeCap::Butt,
            false,
        )
        .unwrap();
        assert!(!mesh.indices.is_empty());
        assert!(mesh
            .vertices
            .iter()
            .all(|vertex| vertex.surface == crate::PathSurface::Stroke));
    }

    #[test]
    fn invalid_and_unbounded_requests_fail_explicitly() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(2.0, 0.0));
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                dashed_outline_at_phase(&path, invalid, 0.5, 0.0, 0.002, 64),
                Err(DashedOutlineError::InvalidParameters)
            );
            assert_eq!(
                dashed_outline_at_phase(&path, 0.5, invalid, 0.0, 0.002, 64),
                Err(DashedOutlineError::InvalidParameters)
            );
        }
        assert_eq!(
            dashed_outline_at_phase(&path, 0.5, 0.5, f64::NAN, 0.002, 64),
            Err(DashedOutlineError::InvalidParameters)
        );
        assert_eq!(
            dashed_outline_at_phase(&path, 0.5, 0.5, 0.0, 0.0, 64),
            Err(DashedOutlineError::InvalidParameters)
        );
        assert_eq!(
            dashed_outline_at_phase(&path, 1e-8, 1e-8, 0.0, 0.002, 64),
            Err(DashedOutlineError::PieceLimit)
        );
        assert_eq!(
            dashed_outline_at_phase(
                &path.clone().with_morph_target(path.clone()),
                0.5,
                0.5,
                0.0,
                0.002,
                64,
            ),
            Err(DashedOutlineError::UnsupportedMorph)
        );
    }
}
