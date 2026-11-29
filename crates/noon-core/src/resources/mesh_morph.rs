//! Immutable vertex correspondence for a seekable, same-topology mesh transform.
use super::{MeshResource, MeshTopology};
use crate::SemanticVec3;
use serde::{Deserialize, Serialize};

/// Packed local position and unit normal at the source and destination.
pub type MeshMorphVertex = [[[f32; 3]; 2]; 2];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "MorphData")]
pub struct MeshMorph {
    vertices: Box<[MeshMorphVertex]>,
    indices: Box<[u32]>,
}

#[derive(Deserialize)]
struct MorphData {
    vertices: Box<[MeshMorphVertex]>,
    indices: Box<[u32]>,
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
        Ok(Self {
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
            && source.cairo_appearance().is_none()
            && target.cairo_appearance().is_none()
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
        MorphData {
            vertices,
            indices: source.indices().into(),
        }
        .try_into()
        .ok()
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
    }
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
