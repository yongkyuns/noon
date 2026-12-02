//! Preparation-time source measure for retained foreground stroke patterns.
//! No pattern phase, repeat count, or per-dot objects are stored in this mesh.
use crate::{flatten::flatten_path_with_reveal, GeometryError};
use noon_core::{StrokeFlow, Vec2, VectorPath};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeFlowSegment {
    pub start: Vec2,
    pub end: Vec2,
    /// Cumulative physical distance, excluding pen lifts.
    pub distance: [f32; 2],
    /// Existing authored-curve Create coordinates, independent of distance.
    pub progress: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrokeFlowContour {
    pub source_index: u32,
    pub segments: Range<usize>,
    pub distance: Range<f32>,
    pub progress: Range<f32>,
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrokeFlowGeometry {
    pub segments: Vec<StrokeFlowSegment>,
    pub contours: Vec<StrokeFlowContour>,
    pub stroke_width: f32,
    /// Source contour of each tessellated vertex. This lane is allocated only
    /// for flow meshes; equal reveal coordinates at a pen lift stay distinct.
    pub vertex_contours: Vec<u32>,
}

/// Shared authoring/compiler admission for the supported static source metric.
/// Callers may skip this when only phase changes on an already admitted path.
pub fn validate_stroke_flow_geometry(
    path: &VectorPath,
    flow: StrokeFlow,
    stroke_width: f32,
) -> Result<(), GeometryError> {
    if path.morph_target().is_some() {
        return Err(GeometryError::Tessellation(
            "retained stroke flow requires a static source path".into(),
        ));
    }
    if !stroke_width.is_finite() || stroke_width < 0.0 {
        return Err(GeometryError::InvalidStrokeWidth(stroke_width));
    }
    StrokeFlowGeometry::prepare(path, stroke_width)?.validate(flow)
}

impl StrokeFlowGeometry {
    pub fn validate(&self, flow: StrokeFlow) -> Result<(), GeometryError> {
        let period = flow.period();
        let mut overlaps = flow.is_dotted() && period < self.stroke_width;
        for contour in self.contours.iter().filter(|contour| contour.closed) {
            let length = contour.distance.end - contour.distance.start;
            let repeats = (length / period).round().max(1.0);
            let fitted = length / repeats;
            if !repeats.is_finite() || !fitted.is_finite() || fitted <= 0.0 {
                return Err(GeometryError::Tessellation(
                    "closed stroke-flow period exceeds physical-distance precision".into(),
                ));
            }
            overlaps |= flow.is_dotted() && fitted < self.stroke_width;
        }
        if overlaps {
            return Err(GeometryError::Tessellation(
                "dot spacing after closed-contour fitting must be at least the stroke width".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn prepare(path: &VectorPath, stroke_width: f32) -> Result<Self, GeometryError> {
        if path.morph_target().is_some() {
            return Err(GeometryError::Tessellation(
                "retained stroke flow requires a static source path".into(),
            ));
        }
        let (flattened, curves) = flatten_path_with_reveal(path, 0.002)?;
        let denominator = curves.max(1) as f32;
        let mut result = Self {
            segments: Vec::new(),
            contours: Vec::new(),
            stroke_width,
            vertex_contours: Vec::new(),
        };
        let mut distance = 0.0;
        for (source_index, contour) in flattened.into_iter().enumerate() {
            if contour.points.len() < 2 {
                continue;
            }
            let first = result.segments.len();
            let start_distance = distance;
            let start_progress = contour.reveal[0] / denominator;
            let count = contour.points.len() - usize::from(!contour.closed);
            for index in 0..count {
                let next = (index + 1) % contour.points.len();
                let start = contour.points[index];
                let end = contour.points[next];
                let length = (end - start).length();
                if length <= 0.0 {
                    continue;
                }
                let next_distance = distance + length;
                if !next_distance.is_finite() || next_distance <= distance {
                    return Err(GeometryError::Tessellation(
                        "stroke flow path length exceeds physical-distance precision".into(),
                    ));
                }
                result.segments.push(StrokeFlowSegment {
                    start,
                    end,
                    distance: [distance, next_distance],
                    progress: [
                        contour.reveal[index] / denominator,
                        if next == 0 {
                            contour.end_reveal
                        } else {
                            contour.reveal[next]
                        } / denominator,
                    ],
                });
                distance = next_distance;
            }
            if result.segments.len() != first {
                result.contours.push(StrokeFlowContour {
                    source_index: source_index as u32,
                    segments: first..result.segments.len(),
                    distance: start_distance..distance,
                    progress: start_progress..contour.end_reveal / denominator,
                    closed: contour.closed,
                });
            }
        }
        Ok(result)
    }

    /// Source distance at an existing tessellation's authored reveal coordinate.
    /// The contour is explicit so a closing join never interpolates across an
    /// entire loop, and pen lifts never contribute physical distance.
    pub fn distance_at_progress(&self, contour: &StrokeFlowContour, progress: f32) -> f32 {
        let segments = &self.segments[contour.segments.clone()];
        let index = segments
            .partition_point(|segment| segment.progress[1] < progress)
            .min(segments.len() - 1);
        let segment = segments[index];
        let span = segment.progress[1] - segment.progress[0];
        let t = if span > 0.0 {
            ((progress - segment.progress[0]) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        segment.distance[0] + (segment.distance[1] - segment.distance[0]) * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_measure_keeps_closed_edges_pen_lifts_and_reveal_separate() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close()
            .move_to(Vec2::new(100.0, 0.0))
            .line_to(Vec2::new(102.0, 0.0));
        let geometry = StrokeFlowGeometry::prepare(&path, 0.2).unwrap();
        assert_eq!(geometry.segments.len(), 4);
        assert_eq!(geometry.contours[0].distance, 0.0..12.0);
        assert_eq!(geometry.contours[1].distance, 12.0..14.0);
        assert!(geometry.contours[0].closed);
        assert!(!geometry.contours[1].closed);
        assert_eq!(geometry.segments[0].progress, [0.0, 0.25]);
        assert_eq!(geometry.segments[2].progress, [0.5, 0.75]);
        assert_eq!(
            geometry.distance_at_progress(&geometry.contours[0], 0.375),
            5.0
        );
    }

    #[test]
    fn curved_source_measure_is_finite_and_morphs_are_explicitly_unsupported() {
        let path = VectorPath::new().move_to(Vec2::ZERO).cubic_to(
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 0.0),
        );
        let geometry = StrokeFlowGeometry::prepare(&path, 0.1).unwrap();
        assert!(geometry.segments.len() > 4);
        assert!(geometry.contours[0].distance.end > 1.9);
        assert_eq!(geometry.segments.last().unwrap().progress[1], 1.0);
        assert!(StrokeFlowGeometry::prepare(&path.clone().with_morph_target(path), 0.1).is_err());
    }

    #[test]
    fn fitted_dot_admission_checks_each_contour_and_metric_precision() {
        let triangle = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close();
        // P=5 fits two centers six units apart, keeping diameter unchanged.
        assert!(validate_stroke_flow_geometry(
            &triangle,
            StrokeFlow::dots(5.0, -1.0).unwrap(),
            5.0
        )
        .is_ok());
        // P=4.7 fits three centers four units apart: authored spacing alone is insufficient.
        assert!(
            validate_stroke_flow_geometry(&triangle, StrokeFlow::dots(4.7, 0.0).unwrap(), 4.5)
                .is_err()
        );
        let imprecise = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(1.0e10, 0.0))
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(0.001, 0.0));
        assert!(StrokeFlowGeometry::prepare(&imprecise, 0.1).is_err());
        assert!(validate_stroke_flow_geometry(
            &triangle,
            StrokeFlow::new(f32::from_bits(1), f32::from_bits(1), 0.0).unwrap(),
            0.1
        )
        .is_err());
    }
}
