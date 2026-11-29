use super::*;
use crate::{execution_session::MeshSample, ExecutionSession, MobjectTarget};
use noon_core::{SemanticNodeId, SemanticStore};

fn invalid_grid() -> AuthoringError {
    AuthoringError::Unsupported(crate::UnsupportedAuthoringOperation::SurfaceParameterGrid)
}

pub(super) fn surface_sample(
    store: &SemanticStore,
    node: SemanticNodeId,
    authored: &Arc<MeshResource>,
    session: Option<&ExecutionSession>,
) -> Result<(SemanticWorldTransform3D, MeshSample), AuthoringError> {
    if let Some(owner) = session {
        let pose = effective_pose_or_authored(owner, store, node)?;
        return Ok((
            pose.world,
            pose.mesh
                .unwrap_or_else(|| MeshSample::Static(authored.clone())),
        ));
    }
    let world = store
        .semantic_object_state_checked(node)?
        .transform
        .world_transform()
        .ok_or(AuthoringError::NonFiniteObjectState)?;
    Ok((world, MeshSample::Static(authored.clone())))
}

pub(super) fn sampled_positions(
    target: MobjectTarget<'_>,
    session: Option<&ExecutionSession>,
) -> Result<([usize; 2], Vec<SemanticVec3>), AuthoringError> {
    let store = target.integration_store().borrow();
    if let MobjectTarget::Object(object) = target {
        let node = object.node_id();
        let state = store.semantic_object_state_checked(node)?;
        let Some(StoredGeometry::Resource(handle)) = state.content.geometry() else {
            return Err(invalid_grid());
        };
        let Some(GeometryResource::Mesh(mesh)) = store.geometry_resources().get(handle) else {
            return Err(invalid_grid());
        };
        let (world, sample) = surface_sample(&store, node, mesh, session)?;
        let grid = match &sample {
            MeshSample::Static(displayed) => displayed.grid_cells(),
            MeshSample::Morph(_, _) => mesh.grid_cells(),
        };
        let cells = grid.ok_or_else(invalid_grid)?.map(|n| n as usize);
        if (cells[0] + 1) * (cells[1] + 1) != sample.vertex_count() {
            return Err(invalid_grid());
        }
        let points = (0..sample.vertex_count())
            .map(|i| {
                world
                    .transform_point(sample.position(i))
                    .ok_or(AuthoringError::NonFiniteGeometry)
            })
            .collect::<Result<_, _>>()?;
        return Ok((cells, points));
    }
    let mut dims = [0usize, 0usize];
    let mut quads = Vec::new();
    for node in store.ordered_leaf_nodes(target.node_id())? {
        let state = store.semantic_object_state_checked(node)?;
        let Some([u, v]) = state.surface_uv_cell() else {
            continue;
        };
        let mesh = validate_surface_leaf(&store, state)?;
        dims[0] = dims[0].max(u.checked_add(1).ok_or_else(invalid_grid)?);
        dims[1] = dims[1].max(v.checked_add(1).ok_or_else(invalid_grid)?);
        let (pose, sample) = surface_sample(&store, node, mesh, session)?;
        if sample.vertex_count() != 4 {
            return Err(invalid_grid());
        }
        quads.push(([u, v], sample, pose));
    }
    let [nu, nv] = dims;
    if quads.is_empty()
        || nu.checked_mul(nv) != Some(quads.len())
        || quads.len() > noon_geometry::MAX_SURFACE_CELLS
    {
        return Err(invalid_grid());
    }
    let mut seen = vec![false; quads.len()];
    let mut points = vec![None; (nu + 1) * (nv + 1)];
    for ([u, v], mesh, pose) in quads {
        if std::mem::replace(&mut seen[u * nv + v], true) {
            return Err(invalid_grid());
        }
        let a = u * (nv + 1) + v;
        let b = a + nv + 1;
        for (corner, i) in [a, b, b + 1, a + 1].into_iter().enumerate() {
            let p = mesh.position(corner);
            let p = pose
                .transform_point(p)
                .ok_or(AuthoringError::NonFiniteGeometry)?;
            if points[i].replace(p).is_some_and(|prev| prev != p) {
                return Err(invalid_grid());
            }
        }
    }
    Ok((
        dims,
        points
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(invalid_grid)?,
    ))
}

impl MobjectTarget<'_> {
    /// Snapshot the source's effective surface into one independently styled grid.
    /// Resolution counts lines including the endpoints of each parameter range.
    pub fn surface_mesh_options(
        self,
        owner: Option<&Scene>,
        resolution: [usize; 2],
        color: Color,
        width: f64,
        normal_nudge: f64,
    ) -> Result<MeshOptions, AuthoringError> {
        if let Some(scene) = owner {
            self.require_store(scene.integration_store())?;
        }
        self.validate()?;
        let style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(color)),
            stroke_width: width,
            stroke_width_mode: StrokeWidthMode::ScreenSpace,
            ..Default::default()
        };
        if !style.is_finite() || width < 0.0 {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        let (cells, points) = sampled_positions(self, owner.and_then(Scene::running_execution))?;
        let mesh = noon_geometry::surface_wire_mesh(cells, points, resolution, normal_nudge)
            .map_err(AuthoringError::SurfaceGeometry)?;
        Ok(MeshOptions::new(mesh).with_style(style))
    }
}

impl Scene {
    pub fn surface_mesh(
        &mut self,
        source: MobjectTarget<'_>,
        resolution: [usize; 2],
        color: Color,
        width: f64,
        normal_nudge: f64,
    ) -> Result<Mobject, AuthoringError> {
        let options =
            source.surface_mesh_options(Some(self), resolution, color, width, normal_nudge)?;
        self.mesh(options)
    }
}
