//! Immutable vertex correspondence for a seekable, same-topology mesh transform.
use super::{CairoSurfaceAppearance, MeshResource, MeshTopology};
use crate::SemanticVec3;
use serde::{Deserialize, Serialize};

/// Packed local position and unit normal at the source and destination.
pub type MeshMorphVertex = [[[f32; 3]; 2]; 2];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "MorphData")]
pub struct MeshMorph {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    surface_reveal: bool,
    #[serde(skip)]
    bounds: [super::MeshBounds3D; 2],
    vertices: Box<[MeshMorphVertex]>,
    indices: Box<[u32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cairo: Option<Box<[CairoCellEndpoint; 2]>>,
}

#[derive(Deserialize)]
struct MorphData {
    #[serde(default)]
    surface_reveal: bool,
    vertices: Box<[MeshMorphVertex]>,
    indices: Box<[u32]>,
    #[serde(default)]
    cairo: Option<Box<[CairoCellEndpoint; 2]>>,
}

/// The four mapped anchors and cubic shading samples of a Cairo surface cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CairoCellEndpoint {
    pub positions: [SemanticVec3; 4],
    pub appearance: CairoSurfaceAppearance,
}

impl TryFrom<MorphData> for MeshMorph {
    type Error = &'static str;
    fn try_from(data: MorphData) -> Result<Self, Self::Error> {
        if data.vertices.is_empty()
            || !MeshTopology::Triangles.valid_index_count(data.indices.len())
            || data
                .indices
                .iter()
                .any(|&i| i as usize >= data.vertices.len())
            || !data
                .vertices
                .iter()
                .flatten()
                .flatten()
                .flatten()
                .all(|v| v.is_finite())
        {
            return Err("invalid mesh morph endpoints or triangle indices");
        }
        if data.surface_reveal && data.cairo.is_none() {
            return Err("a surface reveal requires a sampled Cairo cell");
        }
        if let Some(cells) = &data.cairo {
            if data.vertices.len() != 4
                || cells.iter().any(|cell| {
                    cell.positions.iter().any(|p| !p.is_finite())
                        || cell.appearance.boundary_controls.is_none()
                        || !cell
                            .appearance
                            .is_valid_for_mesh(&cell.positions, &data.indices)
                })
            {
                return Err("invalid Cairo surface cell correspondence");
            }
        }
        let bounds = std::array::from_fn(|i| {
            super::mesh::mesh_bounds(
                data.vertices
                    .iter()
                    .map(|v| {
                        let [x, y, z] = v[i][0].map(f64::from);
                        SemanticVec3::new(x, y, z)
                    })
                    .chain(data.cairo.iter().flat_map(|pair| {
                        pair[i]
                            .appearance
                            .boundary_controls
                            .into_iter()
                            .flatten()
                            .flatten()
                    })),
            )
        });
        Ok(Self {
            bounds,
            surface_reveal: data.surface_reveal,
            cairo: data.cairo,
            vertices: data.vertices,
            indices: data.indices,
        })
    }
}

impl MeshMorph {
    pub fn compatible(source: &MeshResource, target: &MeshResource) -> bool {
        source.topology() == MeshTopology::Triangles
            && target.topology() == source.topology()
            && source.positions().len() == target.positions().len()
            && source.grid_cells() == target.grid_cells()
            && source.normals().is_some() == target.normals().is_some()
            && match (source.cairo_appearance(), target.cairo_appearance()) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.boundary_controls.is_some() && b.boundary_controls.is_some()
                }
                _ => false,
            }
            && source.indices() == target.indices()
            && source.uvs() == target.uvs()
    }
    pub fn between(source: &MeshResource, target: &MeshResource) -> Option<Self> {
        if !Self::compatible(source, target) {
            return None;
        }
        let endpoint = |mesh: &MeshResource, index| {
            let p: SemanticVec3 = mesh.positions()[index];
            let normal = mesh
                .normals()
                .map_or([0.; 3], |n| unit_mesh_normal(n[index]));
            [[p.x as f32, p.y as f32, p.z as f32], normal]
        };
        let vertices = (0..source.positions().len())
            .map(|i| [endpoint(source, i), endpoint(target, i)])
            .collect();
        let endpoint = |mesh: &MeshResource| -> Option<CairoCellEndpoint> {
            Some(CairoCellEndpoint {
                positions: mesh.positions().try_into().ok()?,
                appearance: *mesh.cairo_appearance()?,
            })
        };
        let cairo = endpoint(source)
            .zip(endpoint(target))
            .map(|(a, b)| Box::new([a, b]));
        MorphData {
            surface_reveal: false,
            cairo,
            vertices,
            indices: source.indices().into(),
        }
        .try_into()
        .ok()
    }

    /// Open a sampled cell from its low-U edge. Both perimeter curves and the
    /// fill fan use the same correspondence; shading stays on the authored surface.
    pub fn surface_reveal(mesh: &MeshResource) -> Option<Self> {
        let &[a, _, _, d] = mesh.positions() else {
            return None;
        };
        let mut appearance = *mesh.cairo_appearance()?;
        let left = appearance.boundary_controls?[3];
        appearance.boundary_controls = Some([[a; 2], [left[1], left[0]], [d; 2], left]);
        let start = MeshResource::new(
            vec![a, a, d, d],
            mesh.normals().map(<[_]>::to_vec),
            mesh.indices().to_vec(),
        )
        .ok()?
        .with_cairo_appearance(appearance)
        .ok()?;
        let mut pair = Self::between(&start, mesh)?;
        pair.surface_reveal = true;
        Some(pair)
    }

    pub fn is_surface_reveal(&self) -> bool {
        self.surface_reveal
    }

    /// Local triangle position at the displayed morph sample.
    pub fn position_at(&self, index: usize, t: f32) -> SemanticVec3 {
        let [[a, _], [b, _]] = self.vertices[index];
        let point = |[x, y, z]: [f32; 3]| SemanticVec3::new(x.into(), y.into(), z.into());
        mix(point(a), point(b), t)
    }

    /// Authoring pivots use the bounds of the sampled points. Extrema can
    /// change vertex during a morph, so interpolating endpoint boxes is insufficient.
    pub fn sampled_bounds(&self, t: f32) -> super::MeshBounds3D {
        let vertices = (0..self.vertices.len()).map(|i| self.position_at(i, t));
        let controls = self.boundary_controls_at(t).into_iter().flatten().flatten();
        super::mesh::mesh_bounds(vertices.chain(controls))
    }

    pub fn boundary_controls_at(&self, t: f32) -> Option<[[SemanticVec3; 2]; 4]> {
        let [a, b] = self.cairo_cells()?;
        let a = a.appearance.boundary_controls?;
        let b = b.appearance.boundary_controls?;
        Some(std::array::from_fn(|i| {
            std::array::from_fn(|j| mix(a[i][j], b[i][j], t))
        }))
    }

    /// Interpolated endpoint boxes conservatively enclose every interpolated vertex.
    pub fn bounds_at(&self, t: f32) -> super::MeshBounds3D {
        super::MeshBounds3D {
            min: mix(self.bounds[0].min, self.bounds[1].min, t),
            max: mix(self.bounds[0].max, self.bounds[1].max, t),
        }
    }
    pub fn cairo_cells(&self) -> Option<&[CairoCellEndpoint; 2]> {
        self.cairo.as_deref()
    }

    pub fn vertices(&self) -> &[MeshMorphVertex] {
        &self.vertices
    }
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(size_of_val(self.vertices()))
            .saturating_add(size_of_val(self.indices()))
            .saturating_add(self.cairo_cells().map_or(0, size_of_val))
    }
}

fn mix(a: SemanticVec3, b: SemanticVec3, t: f32) -> SemanticVec3 {
    let t = f64::from(t);
    SemanticVec3::new(
        a.x * (1. - t) + b.x * t,
        a.y * (1. - t) + b.y * t,
        a.z * (1. - t) + b.z * t,
    )
}

/// Normalize in semantic precision before converting a vertex for rendering.
pub fn unit_mesh_normal(value: SemanticVec3) -> [f32; 3] {
    let largest = value.x.abs().max(value.y.abs()).max(value.z.abs());
    if largest == 0.0 {
        return [0.; 3];
    }
    let [x, y, z] = [value.x, value.y, value.z].map(|v| v / largest);
    let length = x.hypot(y).hypot(z);
    [x, y, z].map(|v| (v / length) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sampled_bounds_follow_vertices_that_exchange_extrema() {
        let triangle = |xs: [f64; 3]| {
            MeshResource::new(
                vec![
                    SemanticVec3::new(xs[0], 0., 0.),
                    SemanticVec3::new(xs[1], 1., 0.),
                    SemanticVec3::new(xs[2], 0., 1.),
                ],
                None,
                vec![0, 1, 2],
            )
            .unwrap()
        };
        let pair = MeshMorph::between(&triangle([0., 4., 2.]), &triangle([4., 0., 3.])).unwrap();
        let bounds = pair.sampled_bounds(0.5);
        assert_eq!((bounds.min.x, bounds.max.x), (2., 2.5));
    }

    #[test]
    fn correspondence_requires_shared_indices_and_renderable_endpoints() {
        let points = vec![
            SemanticVec3::ZERO,
            SemanticVec3::new(1., 0., 0.),
            SemanticVec3::new(0., 1., 0.),
        ];
        let mesh = |points, indices| MeshResource::new(points, None, indices).unwrap();
        let source = mesh(points.clone(), vec![0, 1, 2]);
        let reordered = mesh(points.clone(), vec![1, 0, 2]);
        assert!(MeshMorph::between(&source, &reordered).is_none());
        let mut huge = points;
        huge[2].z = f64::MAX;
        assert!(MeshMorph::between(&source, &mesh(huge, vec![0, 1, 2])).is_none());
    }
}
