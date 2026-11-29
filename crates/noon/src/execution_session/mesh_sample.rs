//! Geometry used by read-only spatial queries on a displayed frame.
use noon_core::{
    GeometryRef, GeometryResource, GeometryResourceLookup, MeshBounds3D, MeshMorph, MeshResource,
    MeshTopology, SemanticVec3,
};
use std::sync::Arc;

pub(crate) enum MeshSample {
    Static(Arc<MeshResource>),
    Morph(Arc<MeshMorph>, f32),
}

impl MeshSample {
    pub(crate) fn resolve(
        geometry: Option<&GeometryRef>,
        progress: f32,
        resources: &dyn GeometryResourceLookup,
    ) -> Option<Self> {
        match geometry? {
            GeometryRef::MeshMorph(pair) => Some(Self::Morph(pair.clone(), progress)),
            GeometryRef::External(id) => match resources.get(resources.current_handle(*id)?)? {
                GeometryResource::Mesh(mesh) => Some(Self::Static(mesh.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn conservative_bounds(&self) -> MeshBounds3D {
        match self {
            Self::Static(mesh) => mesh.bounds(),
            Self::Morph(pair, t) => pair.bounds_at(*t),
        }
    }

    pub(crate) fn bounds(&self) -> MeshBounds3D {
        match self {
            Self::Static(mesh) => mesh.bounds(),
            Self::Morph(pair, t) => pair.sampled_bounds(*t),
        }
    }

    pub(crate) fn vertex_count(&self) -> usize {
        match self {
            Self::Static(mesh) => mesh.positions().len(),
            Self::Morph(pair, _) => pair.vertices().len(),
        }
    }

    pub(crate) fn boundary_controls(&self) -> Option<[[SemanticVec3; 2]; 4]> {
        match self {
            Self::Static(mesh) => mesh.cairo_appearance()?.boundary_controls,
            Self::Morph(pair, t) => pair.boundary_controls_at(*t),
        }
    }

    pub(super) fn triangles(&self) -> &[[u32; 3]] {
        let indices = match self {
            Self::Static(mesh) if mesh.topology() == MeshTopology::Triangles => mesh.indices(),
            Self::Static(_) => return &[],
            Self::Morph(pair, _) => pair.indices(),
        };
        indices.as_chunks::<3>().0
    }

    pub(crate) fn position(&self, index: usize) -> SemanticVec3 {
        match self {
            Self::Static(mesh) => mesh.positions()[index],
            Self::Morph(pair, t) => pair.position_at(index, *t),
        }
    }
}

impl PartialEq for MeshSample {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Static(a), Self::Static(b)) => Arc::ptr_eq(a, b),
            (Self::Morph(a, t), Self::Morph(b, u)) => t == u && Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
