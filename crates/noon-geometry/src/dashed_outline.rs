//! Authoring-time dashed outlines in the existing flattened-contour metric.
//!
//! This is a static geometry operation and an independent reference for retained
//! patterned stroke rendering. Do not rebuild these outlines on animation ticks.

use crate::{flatten::flatten_path, GeometryError};
use noon_core::{Vec2, VectorPath};

#[derive(Clone, Debug, PartialEq)]
pub enum DashedOutlineError {
    InvalidParameters,
    UnsupportedClosedContour,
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
            Self::UnsupportedClosedContour => {
                f.write_str("dashed outlines currently require open contours")
            }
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
/// and successive open contours without charging distance for pen lifts.
///
/// Adjacent ink pieces retain their joins across segment boundaries; gaps and
/// pen lifts begin distinct subpaths. The caller retains the original path for
/// the underlying rail, fill, or arrowhead. Draw the result with fill disabled.
///
/// This authoring/reference operation is not a per-frame animation mechanism.
/// Closed seams and unresolved morphs are rejected in this first profile.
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
    if contours.iter().any(|contour| contour.closed) {
        return Err(DashedOutlineError::UnsupportedClosedContour);
    }

    let cycle = (-phase).rem_euclid(period);
    // Floating-point rem_euclid can round an extremely small negative residue
    // to the divisor. Canonicalize that equivalent phase to the cycle origin.
    let cycle = if cycle == period { 0.0 } else { cycle };
    let mut ink = cycle < dash_length;
    let mut remaining = if ink {
        dash_length - cycle
    } else {
        period - cycle
    };
    let mut budget = max_pieces;
    let mut outline = VectorPath::new();
    for contour in contours {
        let mut active = false;
        for pair in contour.points.windows(2) {
            let from = pair[0];
            let to = pair[1];
            let dx = f64::from(to.x) - f64::from(from.x);
            let dy = f64::from(to.y) - f64::from(from.y);
            let length = dx.hypot(dy);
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
                        if !active {
                            outline = outline.move_to(start);
                        }
                        outline = outline.line_to(end);
                        active = true;
                    }
                }
                if piece == remaining {
                    ink = !ink;
                    remaining = if ink { dash_length } else { gap_length };
                    if !ink {
                        active = false;
                    }
                } else {
                    remaining -= piece;
                }
                offset = next;
            }
        }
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
            dashed_outline_at_phase(&path.clone().close(), 0.5, 0.5, 0.0, 0.002, 64),
            Err(DashedOutlineError::UnsupportedClosedContour)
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
