use crate::surface::{cross, normalize, subtract, SurfaceError, MAX_SURFACE_VERTICES};
use noon_core::{MeshResource, MeshTopology, SemanticVec3};

/// Build constant-u and constant-v lines on the sampled triangles. Intersections
/// with each cell diagonal keep off-grid lines on the same piecewise surface.
pub fn surface_wire_mesh(
    cells: [usize; 2],
    mut points: Vec<SemanticVec3>,
    lines: [usize; 2],
    normal_nudge: f64,
) -> Result<MeshResource, SurfaceError> {
    let [nu, nv] = cells;
    if !normal_nudge.is_finite() {
        return Err(SurfaceError::InvalidRange);
    }
    if cells.contains(&0) || lines.contains(&0) {
        return Err(SurfaceError::InvalidResolution);
    }
    let count = nu
        .checked_add(1)
        .and_then(|n| n.checked_mul(nv.checked_add(1)?));
    if count != Some(points.len()) || points.len() > MAX_SURFACE_VERTICES {
        return Err(SurfaceError::InvalidResolution);
    }
    let capacity = lines
        .into_iter()
        .zip([nv, nu])
        .try_fold(0usize, |sum, (lines, cells)| {
            sum.checked_add(lines.checked_mul(cells.checked_mul(2)?.checked_add(1)?)?)
        })
        .filter(|n| *n <= MAX_SURFACE_VERTICES)
        .ok_or(SurfaceError::SurfaceTooLarge)?;
    let at = |u: usize, v: usize| u * (nv + 1) + v;
    if normal_nudge != 0.0 {
        let original = points.clone();
        for u in 0..=nu {
            for v in 0..=nv {
                let du = subtract(
                    original[at((u + 1).min(nu), v)],
                    original[at(u.saturating_sub(1), v)],
                );
                let dv = subtract(
                    original[at(u, (v + 1).min(nv))],
                    original[at(u, v.saturating_sub(1))],
                );
                if let Some(n) = normalize(cross(du, dv)) {
                    let p = &mut points[at(u, v)];
                    p.x += normal_nudge * n.x;
                    p.y += normal_nudge * n.y;
                    p.z += normal_nudge * n.z;
                }
            }
        }
    }
    let mut vertices = Vec::with_capacity(capacity);
    let mut indices = Vec::with_capacity((capacity - lines[0] - lines[1]) * 2);
    let mix = |a: SemanticVec3, b: SemanticVec3, t: f64| {
        SemanticVec3::new(
            (1.0 - t) * a.x + t * b.x,
            (1.0 - t) * a.y + t * b.y,
            (1.0 - t) * a.z + t * b.z,
        )
    };
    for axis in 0..2 {
        let along = cells[1 - axis];
        let across = cells[axis];
        let point = |i, j| {
            if axis == 0 {
                points[at(i, j)]
            } else {
                points[at(j, i)]
            }
        };
        for line in 0..lines[axis] {
            let pos = line as f64 * across as f64 / (lines[axis] - 1).max(1) as f64;
            let lo = (pos as usize).min(across - 1);
            let f = pos - lo as f64;
            let first = vertices.len() as u32;
            vertices.push(mix(point(lo, 0), point(lo + 1, 0), f));
            for j in 0..along {
                if f > 0.0 && f < 1.0 {
                    vertices.push(mix(point(lo, j + 1), point(lo + 1, j), f));
                }
                vertices.push(mix(point(lo, j + 1), point(lo + 1, j + 1), f));
            }
            for a in first..vertices.len() as u32 - 1 {
                indices.extend([a, a + 1]);
            }
        }
    }
    MeshResource::indexed(MeshTopology::Lines, vertices, None, indices).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_grid_lines_follow_both_triangles_of_a_folded_cell() {
        let points = vec![
            SemanticVec3::ZERO,
            SemanticVec3::new(0., 1., 0.),
            SemanticVec3::new(1., 0., 0.),
            SemanticVec3::new(1., 1., 2.),
        ];
        let grid = surface_wire_mesh([1, 1], points.clone(), [3, 1], 0.).unwrap();
        assert_eq!(
            &grid.positions()[2..5],
            &[
                SemanticVec3::new(0.5, 0., 0.),
                SemanticVec3::new(0.5, 0.5, 0.),
                SemanticVec3::new(0.5, 1., 1.)
            ]
        );
        assert_eq!(grid.indices(), [0, 1, 2, 3, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            surface_wire_mesh([1, 1], points, [usize::MAX, 1], 0.),
            Err(SurfaceError::SurfaceTooLarge)
        );
    }
}
