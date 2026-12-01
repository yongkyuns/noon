//! Retained source geometry for flowing dashes and Euclidean circular dots.
//! Pattern dimensions and phase remain instance data. One quad per source
//! segment owns a half-open interval of dot centers, independent of spacing.
use crate::{
    pack_path_surface, PathVertex, POLYGON_CORNER_SHIFT, POLYGON_COVERAGE_FLAG, STROKE_FLOW_FLAG,
    TRIANGLE_QUAD_INDICES,
};
use noon_geometry::{
    MeshVertex, PathSurface, StrokeFlowContour, StrokeFlowGeometry, TessellatedPath,
};

pub(crate) fn counts(mesh: &TessellatedPath) -> Option<(usize, usize)> {
    let flow = mesh.stroke_flow_geometry()?;
    let ordinary = mesh
        .vertices
        .iter()
        .filter(|v| v.surface != PathSurface::Stroke)
        .count();
    let stroke_indices = mesh
        .indices
        .iter()
        .filter(|&&i| mesh.vertices[i as usize].surface == PathSurface::Stroke)
        .count();
    let retained_stroke_indices = mesh
        .indices
        .iter()
        .filter(|&&index| {
            mesh.vertices[index as usize].surface == PathSurface::Stroke
                && source_contour(flow, flow.vertex_contours[index as usize]).is_some()
        })
        .count();
    Some((
        ordinary + retained_stroke_indices + 4 * flow.segments.len(),
        mesh.indices.len() - stroke_indices + retained_stroke_indices + 6 * flow.segments.len(),
    ))
}

fn ordinary(vertex: MeshVertex) -> PathVertex {
    PathVertex {
        position: [vertex.position.x, vertex.position.y],
        target_position: [vertex.target_position.x, vertex.target_position.y],
        surface: pack_path_surface(vertex.surface, vertex.path_progress),
        distance_bits: vertex.path_distance.to_bits(),
        polygon: [[[0.0; 2]; 2]; 3],
    }
}

fn source_contour(flow: &StrokeFlowGeometry, index: u32) -> Option<&StrokeFlowContour> {
    flow.contours
        .binary_search_by_key(&index, |contour| contour.source_index)
        .ok()
        .map(|index| &flow.contours[index])
}

pub(crate) fn pack(mesh: &TessellatedPath) -> Option<(Vec<PathVertex>, Vec<u32>)> {
    let flow = mesh.stroke_flow_geometry()?;
    let (vertex_count, index_count) = counts(mesh)?;
    let mut vertices = Vec::with_capacity(vertex_count);
    let mut indices = Vec::with_capacity(index_count);
    let mut mapping = vec![0; mesh.vertices.len()];
    for (index, &vertex) in mesh.vertices.iter().enumerate() {
        if vertex.surface != PathSurface::Stroke {
            mapping[index] = vertices.len() as u32;
            vertices.push(ordinary(vertex));
        }
    }
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let source = triangle.map(|index| mesh.vertices[index as usize]);
        if source[0].surface != PathSurface::Stroke {
            indices.extend(triangle.map(|index| mapping[index as usize]));
            continue;
        }
        let source_index = flow.vertex_contours[triangle[0] as usize];
        let Some(contour) = source_contour(flow, source_index) else {
            continue;
        };
        debug_assert!(triangle
            .iter()
            .all(|&index| flow.vertex_contours[index as usize] == source_index));
        let length = contour.distance.end - contour.distance.start;
        let mut distances =
            source.map(|vertex| flow.distance_at_progress(contour, vertex.path_progress));
        // A closing anchor may carry either endpoint's reveal attribute. Pick
        // the short equivalent interval around each triangle, rather than
        // interpolating the rest of the circumference through a seam join.
        let minimum = distances.into_iter().fold(f32::INFINITY, f32::min);
        let maximum = distances.into_iter().fold(f32::NEG_INFINITY, f32::max);
        if contour.closed && maximum - minimum > length * 0.5 {
            let reference = distances[0];
            for distance in &mut distances {
                *distance += ((reference - *distance) / length).round() * length;
            }
            if distances
                .iter()
                .any(|&distance| distance < contour.distance.start)
            {
                for distance in &mut distances {
                    *distance += length;
                }
            }
        }
        let minimum = distances.into_iter().fold(f32::INFINITY, f32::min);
        let maximum = distances.into_iter().fold(f32::NEG_INFINITY, f32::max);
        if maximum > minimum {
            // Inner join vertices are shortened along the body, while Lyon's
            // endpoint advancement stays at the authored corner. Interpolating
            // that advancement would shear/stretch physical dash lengths. Use
            // the body's source segment to recover the longitudinal plane;
            // constant-distance join/cap triangles keep their corner measure.
            let reference = minimum + (maximum - minimum) * 0.5;
            let measured = if contour.closed {
                contour.distance.start + (reference - contour.distance.start).rem_euclid(length)
            } else {
                reference
            };
            let segments = &flow.segments[contour.segments.clone()];
            let index = segments
                .partition_point(|segment| segment.distance[1] < measured)
                .min(segments.len() - 1);
            let segment = segments[index];
            let delta = segment.end - segment.start;
            let denominator = delta.x * delta.x + delta.y * delta.y;
            let cycle_offset = reference - measured;
            for (vertex, distance) in source.iter().zip(&mut distances) {
                let offset = vertex.position - segment.start;
                let fraction = (offset.x * delta.x + offset.y * delta.y) / denominator;
                *distance = segment.distance[0]
                    + fraction * (segment.distance[1] - segment.distance[0])
                    + cycle_offset;
            }
        }
        for (vertex, distance) in source.into_iter().zip(distances) {
            let mut packed = ordinary(vertex);
            packed.surface |= STROKE_FLOW_FLAG;
            packed.distance_bits = distance.to_bits();
            packed.polygon[2][0] = [
                contour.distance.start,
                if contour.closed { length } else { 0.0 },
            ];
            indices.push(vertices.len() as u32);
            vertices.push(packed);
        }
    }
    let radius = flow.stroke_width * 0.5;
    for contour in &flow.contours {
        let length = contour.distance.end - contour.distance.start;
        for index in contour.segments.clone() {
            let segment = flow.segments[index];
            let delta = segment.end - segment.start;
            let tangent = delta / delta.length();
            let along = tangent * radius;
            let across = noon_core::Vec2::new(-tangent.y, tangent.x) * radius;
            let corners = [
                segment.start - along - across,
                segment.end + along - across,
                segment.end + along + across,
                segment.start - along + across,
            ];
            let base = vertices.len() as u32;
            for (corner, point) in corners.into_iter().enumerate() {
                vertices.push(PathVertex {
                    position: [point.x, point.y],
                    target_position: [point.x, point.y],
                    surface: pack_path_surface(PathSurface::Stroke, segment.progress[0])
                        | STROKE_FLOW_FLAG
                        | POLYGON_COVERAGE_FLAG
                        | ((corner as u32) << POLYGON_CORNER_SHIFT),
                    distance_bits: segment.distance[0].to_bits(),
                    polygon: [
                        [
                            [segment.start.x, segment.start.y],
                            [segment.end.x, segment.end.y],
                        ],
                        [segment.distance, segment.progress],
                        [
                            [
                                contour.distance.start,
                                if contour.closed { length } else { 0.0 },
                            ],
                            [
                                if !contour.closed && index + 1 == contour.segments.end {
                                    1.0
                                } else {
                                    0.0
                                },
                                if contour.closed && index + 1 == contour.segments.end {
                                    1.0
                                } else {
                                    0.0
                                },
                            ],
                        ],
                    ],
                });
            }
            indices.extend(TRIANGLE_QUAD_INDICES.map(|index| base + index));
        }
    }
    Some((vertices, indices))
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::{StrokeCap, StrokeJoin, Vec2, VectorPath};

    #[test]
    fn degenerate_dot_paths_keep_residency_counts_exact() {
        for path in [
            VectorPath::new(),
            VectorPath::new().move_to(Vec2::ZERO),
            VectorPath::new().move_to(Vec2::ZERO).line_to(Vec2::ZERO),
        ] {
            let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
                &path,
                0.4,
                0.0,
                StrokeJoin::Round,
                StrokeCap::Round,
                false,
            )
            .unwrap();
            let packed = pack(&mesh).unwrap();
            assert_eq!((packed.0.len(), packed.1.len()), counts(&mesh).unwrap());
            assert!(packed.1.is_empty());
        }
    }

    #[test]
    fn packed_dot_owners_include_full_caps_without_per_dot_geometry() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(2.0, 0.0))
            .line_to(Vec2::new(2.0, 1.0));
        let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
            &path,
            0.4,
            0.0,
            StrokeJoin::Miter,
            StrokeCap::Butt,
            false,
        )
        .unwrap();
        let (vertices, indices) = pack(&mesh).unwrap();
        assert_eq!((vertices.len(), indices.len()), counts(&mesh).unwrap());
        let owners: Vec<_> = vertices
            .iter()
            .filter(|v| v.surface & POLYGON_COVERAGE_FLAG != 0)
            .collect();
        assert_eq!(owners.len(), 8);
        assert_eq!(owners[0].position, [-0.2, -0.2]);
        assert_eq!(owners[1].position, [2.2, -0.2]);
        assert_eq!(owners[0].polygon[1], [[0.0, 2.0], [0.0, 0.5]]);
        assert_eq!(owners[4].polygon[1], [[2.0, 3.0], [0.5, 1.0]]);
        assert_eq!(owners[0].polygon[2][1][0], 0.0);
        assert_eq!(owners[4].polygon[2][1][0], 1.0);
    }

    #[test]
    fn closed_triangle_metadata_keeps_seam_distance_local() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close();
        let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
            &path,
            0.2,
            0.0,
            StrokeJoin::Round,
            StrokeCap::Round,
            true,
        )
        .unwrap();
        let (vertices, indices) = pack(&mesh).unwrap();
        for triangle in indices.as_chunks::<3>().0 {
            let v = triangle.map(|index| vertices[index as usize]);
            if v[0].surface & STROKE_FLOW_FLAG == 0 {
                continue;
            }
            assert_eq!(v[0].polygon[2][0], [0.0, 12.0]);
            if v[0].surface & POLYGON_COVERAGE_FLAG != 0 {
                assert_eq!(v[0].polygon[2][1][0], 0.0);
            } else {
                let distances = v.map(|v| f32::from_bits(v.distance_bits));
                let span = distances.into_iter().fold(f32::NEG_INFINITY, f32::max)
                    - distances.into_iter().fold(f32::INFINITY, f32::min);
                assert!(
                    span <= 5.001,
                    "a join must not interpolate the whole circumference: {distances:?}"
                );
            }
        }
    }

    #[test]
    fn pen_lift_round_caps_keep_their_explicit_contour_metric() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(3.0, 0.0))
            .line_to(Vec2::new(3.0, 4.0))
            .close()
            .move_to(Vec2::new(100.0, 0.0))
            .line_to(Vec2::new(102.0, 0.0));
        let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
            &path,
            0.4,
            0.6,
            StrokeJoin::Round,
            StrokeCap::Round,
            false,
        )
        .unwrap();
        let (vertices, indices) = pack(&mesh).unwrap();
        let mut caps = 0;
        for triangle in indices.as_chunks::<3>().0 {
            let points = triangle.map(|index| vertices[index as usize]);
            if points[0].surface & STROKE_FLOW_FLAG == 0
                || points[0].surface & POLYGON_COVERAGE_FLAG != 0
            {
                continue;
            }
            if points
                .iter()
                .all(|point| point.position[0] < 100.01 && point.position[0] > 99.5)
            {
                assert_eq!(
                    points[0].polygon[2][0],
                    [12.0, 0.0],
                    "second contour cap must not inherit the preceding loop's fitted period"
                );
                caps += 1;
            }
        }
        assert!(caps > 0);
        assert_eq!((vertices.len(), indices.len()), counts(&mesh).unwrap());
    }

    #[test]
    fn closed_stroke_triangle_interpolation_keeps_physical_segment_distance() {
        let path = VectorPath::new()
            .move_to(Vec2::new(-3.0, -2.0))
            .line_to(Vec2::new(0.0, -2.0))
            .line_to(Vec2::new(0.0, 2.0))
            .close();
        let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
            &path,
            0.2,
            0.4,
            StrokeJoin::Round,
            StrokeCap::Butt,
            false,
        )
        .unwrap();
        let (vertices, indices) = pack(&mesh).unwrap();
        let sample = Vec2::new(-0.01, 0.15625);
        let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
        let mut checked = 0;
        for triangle in indices.as_chunks::<3>().0 {
            let packed = triangle.map(|index| vertices[index as usize]);
            if packed[0].surface & STROKE_FLOW_FLAG == 0
                || packed[0].surface & POLYGON_COVERAGE_FLAG != 0
            {
                continue;
            }
            let points = packed.map(|vertex| Vec2::new(vertex.position[0], vertex.position[1]));
            let denominator = cross(points[1] - points[0], points[2] - points[0]);
            if denominator.abs() < 1.0e-8 {
                continue;
            }
            let weights = [
                cross(points[1] - sample, points[2] - sample),
                cross(points[2] - sample, points[0] - sample),
                cross(points[0] - sample, points[1] - sample),
            ]
            .map(|weight| weight / denominator);
            if weights.iter().all(|&weight| weight >= -1.0e-6) {
                let distances = packed.map(|vertex| f32::from_bits(vertex.distance_bits));
                let measured: f32 = weights
                    .into_iter()
                    .zip(distances)
                    .map(|(weight, distance)| weight * distance)
                    .sum();
                assert!((measured.rem_euclid(12.0) - 5.15625).abs() < 0.01,
                    "physical distance {measured} at {sample:?}, triangle {points:?}, measures {distances:?}");
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}
