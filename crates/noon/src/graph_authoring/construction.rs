//! Graph input planning and one Scene-owned publication. No graph runtime.

use super::{
    ConnectionKind, ConnectionStyle, GraphAuthoringError, GraphEdge, GraphEdgeEntry, GraphEdgeId,
    GraphEdgeMobject, GraphEndpoint, GraphOptions, GraphTopology, GraphVertexEntry, GraphVertexId,
    RetainedGraph,
};
use crate::{
    arrow_authoring::{resolve_staged_arrow, stage_prepared_arrow, PreparedArrow, StagedArrow},
    AuthoringError, ManimArrow, ManimArrowOptions, ManimGeometryOptions, Mobject, MobjectFamily,
    Scene, SceneEditReceipt,
};
use noon_core::{
    GeometryResourceHandle, SemanticLocalNodeToken, SemanticMutationTransaction,
    SemanticNodeCreation, SemanticObjectState, SemanticTransactionGraphDeclaration,
    SemanticTransactionGraphEdgeBinding, VectorPath,
};
use std::{collections::HashMap, hash::Hash, rc::Rc};

struct PlannedVertex<K> {
    key: K,
    id: GraphVertexId,
    options: ManimGeometryOptions,
}

enum PlannedEdgeGeometry {
    Line(ManimGeometryOptions),
    Arrow(ManimArrowOptions),
}

struct PlannedEdge {
    edge: GraphEdge,
    geometry: PlannedEdgeGeometry,
}

enum PreparedEdgeGeometry {
    Line(SemanticObjectState),
    Arrow(PreparedArrow),
}

struct PreparedEdge {
    edge: GraphEdge,
    geometry: PreparedEdgeGeometry,
}

struct StagedVertex<K> {
    key: K,
    id: GraphVertexId,
    node: SemanticLocalNodeToken,
}

enum StagedEdgeGeometry {
    Line {
        family: SemanticLocalNodeToken,
        line: SemanticLocalNodeToken,
    },
    Arrow(StagedArrow),
}

struct StagedEdge {
    edge: GraphEdge,
    geometry: StagedEdgeGeometry,
}

impl PlannedEdgeGeometry {
    fn between(
        kind: ConnectionKind,
        start: (f64, f64),
        end: (f64, f64),
        options: &GraphOptions,
    ) -> Result<Self, AuthoringError> {
        match kind {
            ConnectionKind::Line => line_options(start, end, options).map(Self::Line),
            ConnectionKind::Arrow => arrow_options(start, end, options).map(Self::Arrow),
        }
    }

    fn prepare(
        self,
        store: &mut noon_core::SemanticStore,
    ) -> Result<PreparedEdgeGeometry, AuthoringError> {
        match self {
            Self::Line(options) => options.into_state(store).map(PreparedEdgeGeometry::Line),
            Self::Arrow(options) => options.prepare(store).map(PreparedEdgeGeometry::Arrow),
        }
    }
}

impl PreparedEdgeGeometry {
    fn tip_paths(&self) -> impl Iterator<Item = &VectorPath> {
        match self {
            Self::Line(_) => [None, None],
            Self::Arrow(arrow) => [Some(&arrow.end_tip), arrow.start_tip.as_ref()],
        }
        .into_iter()
        .flatten()
    }

    fn stage(
        self,
        transaction: &mut SemanticMutationTransaction,
        handles: &mut impl Iterator<Item = GeometryResourceHandle>,
    ) -> StagedEdgeGeometry {
        match self {
            Self::Line(state) => {
                let line = transaction.create_node(SemanticNodeCreation::object(state));
                let family = transaction.create_node(SemanticNodeCreation::family());
                transaction.add_member(family, line);
                StagedEdgeGeometry::Line { family, line }
            }
            Self::Arrow(arrow) => {
                let end_tip = handles.next().expect("prepared end tip has a resource");
                let start_tip = arrow
                    .start_tip
                    .as_ref()
                    .map(|_| handles.next().expect("prepared start tip has a resource"));
                StagedEdgeGeometry::Arrow(stage_prepared_arrow(
                    transaction,
                    &arrow,
                    end_tip,
                    start_tip,
                ))
            }
        }
    }
}

impl StagedEdgeGeometry {
    fn family(&self) -> SemanticLocalNodeToken {
        match self {
            Self::Line { family, .. } => *family,
            Self::Arrow(arrow) => arrow.family,
        }
    }

    fn binding(&self, id: GraphEdgeId) -> SemanticTransactionGraphEdgeBinding {
        match self {
            Self::Line { family, line } => {
                SemanticTransactionGraphEdgeBinding::new(id, (*family).into(), (*line).into())
            }
            Self::Arrow(arrow) => SemanticTransactionGraphEdgeBinding::new_arrow(
                id,
                arrow.family.into(),
                arrow.shaft.into(),
                arrow.end_tip.into(),
                arrow.start_tip.map(Into::into),
                arrow.endpoint_policy,
            ),
        }
    }
}

pub(super) fn build_graph<K, V, E>(
    scene: &mut Scene,
    vertices: V,
    edges: E,
    directed: bool,
    options: GraphOptions,
) -> Result<RetainedGraph<K>, GraphAuthoringError>
where
    K: Clone + Eq + Hash,
    V: IntoIterator<Item = (K, (f64, f64))>,
    E: IntoIterator<Item = (K, K)>,
{
    // Validate the complete configuration independently of input cardinality.
    // These are inert requests: no semantic node or path is admitted here.
    vertex_options((0.0, 0.0), &options)?;
    line_options((0.0, 0.0), (1.0, 0.0), &options)?;
    arrow_options((0.0, 0.0), (1.0, 0.0), &options)?;

    let mut topology = GraphTopology::new();
    let mut vertex_lookup = HashMap::new();
    let mut planned_vertices = Vec::new();
    let mut positions = Vec::new();
    for (vertex_index, (key, position)) in vertices.into_iter().enumerate() {
        if vertex_lookup.contains_key(&key) {
            return Err(GraphAuthoringError::DuplicateVertexKey { vertex_index });
        }
        let id = topology.add_vertex();
        let options = vertex_options(position, &options)?;
        vertex_lookup.insert(key.clone(), planned_vertices.len());
        positions.push(position);
        planned_vertices.push(PlannedVertex { key, id, options });
    }

    let kind = if directed {
        ConnectionKind::Arrow
    } else {
        ConnectionKind::Line
    };
    let mut planned_edges = Vec::new();
    for (edge_index, (start_key, end_key)) in edges.into_iter().enumerate() {
        let start_index =
            *vertex_lookup
                .get(&start_key)
                .ok_or(GraphAuthoringError::UnknownEdgeEndpoint {
                    edge_index,
                    endpoint: GraphEndpoint::Start,
                })?;
        let end_index =
            *vertex_lookup
                .get(&end_key)
                .ok_or(GraphAuthoringError::UnknownEdgeEndpoint {
                    edge_index,
                    endpoint: GraphEndpoint::End,
                })?;
        let start = planned_vertices[start_index].id;
        let end = planned_vertices[end_index].id;
        if start == end {
            return Err(GraphAuthoringError::SelfEdgeUnsupported { edge_index });
        }
        let id = topology.add_edge(start, end, directed)?;
        let edge = topology.edge(id).expect("new graph edge is present");
        let geometry = PlannedEdgeGeometry::between(
            kind,
            positions[start_index],
            positions[end_index],
            &options,
        )?;
        planned_edges.push(PlannedEdge { edge, geometry });
    }

    let store_rc = Rc::clone(scene.integration_store());
    let (result, root, staged_vertices, staged_edges) =
        scene.with_semantic_publication(|store, publish| {
            let vertices = planned_vertices
                .into_iter()
                .map(|vertex| Ok((vertex.key, vertex.id, vertex.options.into_state(store)?)))
                .collect::<Result<Vec<_>, AuthoringError>>()?;
            let edges = planned_edges
                .into_iter()
                .map(|edge| {
                    Ok(PreparedEdge {
                        edge: edge.edge,
                        geometry: edge.geometry.prepare(store)?,
                    })
                })
                .collect::<Result<Vec<_>, AuthoringError>>()?;

            let paths: Vec<_> = edges
                .iter()
                .flat_map(|edge| edge.geometry.tip_paths())
                .cloned()
                .collect();
            store.with_geometry_paths(paths, |store, handles| {
                let mut transaction = SemanticMutationTransaction::new();
                let root = transaction.create_node(SemanticNodeCreation::family());
                let mut staged_edges = Vec::with_capacity(edges.len());
                let mut handles = handles.iter().copied();
                // Equal-priority vertex disks paint above their connecting leaves.
                for edge in edges {
                    let geometry = edge.geometry.stage(&mut transaction, &mut handles);
                    transaction.add_member(root, geometry.family());
                    staged_edges.push(StagedEdge {
                        edge: edge.edge,
                        geometry,
                    });
                }
                debug_assert!(handles.next().is_none());

                let mut staged_vertices = Vec::with_capacity(vertices.len());
                for (key, id, state) in vertices {
                    let node = transaction.create_node(SemanticNodeCreation::object(state));
                    transaction.add_member(root, node);
                    staged_vertices.push(StagedVertex { key, id, node });
                }
                let graph_vertices = staged_vertices
                    .iter()
                    .map(|vertex| (vertex.id, vertex.node));
                let graph_edges = staged_edges
                    .iter()
                    .map(|edge| edge.geometry.binding(edge.edge.id));
                transaction.set_graph_declaration(
                    root,
                    SemanticTransactionGraphDeclaration::new(topology, graph_vertices, graph_edges),
                );
                let result = publish(store, transaction)?;
                Ok::<_, AuthoringError>((result, root, staged_vertices, staged_edges))
            })
        })?;

    // Publication has succeeded. All remaining resolutions are invariants of
    // the exact transaction above, not fallible user input. In particular, a
    // post-commit error must not trigger removal of committed Arrow resources.
    let resolve = |token| {
        result
            .resolve(token)
            .expect("created graph token resolves after commit")
    };
    let family = MobjectFamily::from_node(Rc::clone(&store_rc), resolve(root))
        .expect("committed graph root is a family");
    let vertices = staged_vertices
        .into_iter()
        .map(|vertex| GraphVertexEntry {
            key: vertex.key,
            id: vertex.id,
            object: Mobject::from_node(Rc::clone(&store_rc), resolve(vertex.node))
                .expect("committed graph vertex is an object"),
        })
        .collect();
    let edges = staged_edges
        .into_iter()
        .map(|edge| {
            let object = match edge.geometry {
                StagedEdgeGeometry::Line { family, line } => GraphEdgeMobject::Line {
                    family: MobjectFamily::from_node(Rc::clone(&store_rc), resolve(family))
                        .expect("committed edge root is a family"),
                    line: Mobject::from_node(Rc::clone(&store_rc), resolve(line))
                        .expect("committed edge Line is an object"),
                },
                StagedEdgeGeometry::Arrow(arrow) => {
                    let committed = resolve_staged_arrow(arrow, |token| result.resolve(token))
                        .expect("committed Arrow component tokens resolve");
                    GraphEdgeMobject::Arrow(
                        ManimArrow::from_committed(Rc::clone(&store_rc), committed)
                            .expect("committed graph Arrow is structurally valid"),
                    )
                }
            };
            GraphEdgeEntry {
                edge: edge.edge,
                object,
            }
        })
        .collect::<Vec<_>>();
    let edge_lookup = edges
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.edge.id, index))
        .collect();
    Ok(RetainedGraph {
        directed,
        family,
        vertices,
        vertex_lookup,
        edges,
        edge_lookup,
        options,
    })
}

pub(super) fn vertex_options(
    position: (f64, f64),
    options: &GraphOptions,
) -> Result<ManimGeometryOptions, AuthoringError> {
    let mut vertex = ManimGeometryOptions::circle(options.vertex_radius)?;
    vertex.set_translation(position.0, position.1)?;
    let fill = options.vertex_fill;
    vertex.set_fill(
        f64::from(fill.red),
        f64::from(fill.green),
        f64::from(fill.blue),
        f64::from(fill.alpha),
    )?;
    vertex.set_fill_opacity(options.vertex_fill_opacity)?;
    let stroke = options.vertex_stroke;
    vertex.set_stroke(
        f64::from(stroke.red),
        f64::from(stroke.green),
        f64::from(stroke.blue),
        f64::from(stroke.alpha),
    )?;
    vertex.set_stroke_width(options.vertex_stroke_width)?;
    Ok(vertex)
}

pub(super) fn line_options(
    start: (f64, f64),
    end: (f64, f64),
    options: &GraphOptions,
) -> Result<ManimGeometryOptions, AuthoringError> {
    let mut line = ManimGeometryOptions::line(start.0, start.1, end.0, end.1)?;
    line.disable_fill();
    let color = options.edge_color;
    line.set_stroke(
        f64::from(color.red),
        f64::from(color.green),
        f64::from(color.blue),
        f64::from(color.alpha),
    )?;
    line.set_stroke_width(options.edge_stroke_width)?;
    Ok(line)
}

pub(super) fn arrow_options(
    start: (f64, f64),
    end: (f64, f64),
    options: &GraphOptions,
) -> Result<ManimArrowOptions, AuthoringError> {
    let mut arrow = ManimArrowOptions::arrow(start.0, start.1, end.0, end.1)?;
    arrow.set_buff(options.directed_edge_buff.unwrap_or(options.vertex_radius))?;
    let color = options.edge_color;
    arrow.set_color(
        f64::from(color.red),
        f64::from(color.green),
        f64::from(color.blue),
        f64::from(color.alpha),
    )?;
    arrow.set_stroke_width(options.edge_stroke_width)?;
    Ok(arrow)
}

/// Identify a constructor-owned edge that can be rebuilt from anchors and ink.
#[cfg(feature = "authoring-files")]
pub(crate) fn portable_anchored_edge(
    store: &noon_core::SemanticStore,
    binding: noon_core::SemanticGraphEdgeBinding,
) -> Option<ConnectionStyle> {
    use noon_core::{SemanticGraphEdgeDependency, SemanticPaint, StoredGeometry};

    let leaf = |id| {
        let node = store.node(id)?;
        (node.parents() == [binding.family()]
            && node.member_count() == 0
            && node.effect_ids().is_empty()
            && node.host_updaters().is_empty()
            && node.scoped_signals().is_empty()
            && !node.has_scoped_audio_clips()
            && !node.updating_suspended()
            && store.authored_name(id).is_none()
            && node.source_identity().is_none())
        .then_some(node.semantic_object_state()?)
    };
    let shaft = leaf(binding.line())?;
    let StoredGeometry::Line { start, end } = shaft.content.geometry()? else {
        return None;
    };
    let Some(SemanticPaint::Solid(color)) = shaft.style.stroke else {
        return None;
    };
    let family = store.node(binding.family())?;
    let mut scratch = noon_core::SemanticStore::new();
    let point = |p: noon_core::Vec2| (f64::from(p.x), f64::from(p.y));
    let options = GraphOptions {
        directed_edge_buff: Some(0.0),
        edge_color: color,
        ..GraphOptions::default()
    };
    match binding.dependency() {
        SemanticGraphEdgeDependency::Line => {
            let expected = line_options(point(start), point(end), &options)
                .ok()?
                .into_state(&mut scratch)
                .ok()?;
            (family.members_iter().eq([binding.line()])
                && shaft.matches_authored_state_of(&expected))
            .then_some(ConnectionStyle {
                kind: ConnectionKind::Line,
                color,
            })
        }
        SemanticGraphEdgeDependency::Arrow {
            end_tip,
            start_tip: None,
            policy,
        } => {
            let tip = leaf(end_tip)?;
            let handle = tip.content.geometry()?.resource_handle()?;
            let noon_core::GeometryResource::VectorPath(path) =
                store.geometry_resources().get(handle)?
            else {
                return None;
            };
            let noon_core::PathCommand::MoveTo { to: apex } = *path.commands().first()? else {
                return None;
            };
            let mut expected = arrow_options(point(start), point(apex), &options)
                .ok()?
                .prepare(&mut scratch)
                .ok()?;
            let expected_tip = crate::arrow_authoring::tip_state(
                &expected,
                handle,
                noon_core::SemanticObjectRole::ArrowEndTip,
            );
            expected.shaft.content = shaft.content;
            // The original constructor capped the width before lowering its
            // basis to f32. Allow that rounding when checking the stored style.
            if (expected.shaft.style.stroke_width - shaft.style.stroke_width).abs() > 1e-7 {
                return None;
            }
            expected.shaft.style.stroke_width = shaft.style.stroke_width;
            (family.members_iter().eq([binding.line(), end_tip])
                && policy == expected.endpoint_policy
                && shaft.matches_authored_state_of(&expected.shaft)
                && tip.matches_authored_state_of(&expected_tip)
                && same_tip_basis(path, &expected.end_tip))
            .then_some(ConnectionStyle {
                kind: ConnectionKind::Arrow,
                color,
            })
        }
        SemanticGraphEdgeDependency::Arrow { .. } => None,
    }
}

#[cfg(feature = "authoring-files")]
fn same_tip_basis(path: &VectorPath, expected: &VectorPath) -> bool {
    use noon_core::PathCommand;

    let basis = |path: &VectorPath| {
        let [PathCommand::MoveTo { to: apex }, PathCommand::LineTo { to: first }, PathCommand::LineTo { to: second }, PathCommand::Close] =
            path.commands()
        else {
            return None;
        };
        if path.manim_points().is_some() || path.morph_target().is_some() {
            return None;
        }
        let edge = *second - *first;
        let axis = (*apex - *first) - edge * 0.5;
        let length_squared = axis.x * axis.x + axis.y * axis.y;
        if length_squared <= 0.0 {
            return None;
        }
        Some((
            (axis.x * edge.x + axis.y * edge.y) / length_squared,
            (axis.x * edge.y - axis.y * edge.x) / length_squared,
        ))
    };
    basis(path)
        .zip(basis(expected))
        .is_some_and(|(a, b)| (a.0 - b.0).abs() <= 1e-4 && (a.1 - b.1).abs() <= 1e-4)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionPlacement {
    OwnEndpoints,
    ReferenceEndpoints,
    Mount,
}

impl Scene {
    /// Construct a detached family containing a line or arrow and two
    /// existing endpoint objects. Adding the family enrolls the relationship.
    ///
    /// The first child is the connector family, followed by the original
    /// endpoint objects. Anchors use local geometry units and follow effective
    /// affine transforms. An arrow's tip reaches the end anchor.
    pub fn connect(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        start_anchor: (f64, f64),
        end_anchor: (f64, f64),
        style: impl Into<ConnectionStyle>,
    ) -> Result<MobjectFamily, GraphAuthoringError> {
        self.build_connection(
            start,
            end,
            start_anchor,
            end_anchor,
            style.into(),
            ConnectionPlacement::OwnEndpoints,
        )
    }

    /// Create a detached connector that references its endpoint objects.
    ///
    /// The connector owns the line or arrow geometry. Add it to a scene
    /// containing both endpoint objects, or add all three in one membership
    /// edit. Anchors use the endpoint objects' local geometry coordinates.
    pub fn connect_referenced(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        start_anchor: (f64, f64),
        end_anchor: (f64, f64),
        style: impl Into<ConnectionStyle>,
    ) -> Result<MobjectFamily, GraphAuthoringError> {
        self.build_connection(
            start,
            end,
            start_anchor,
            end_anchor,
            style.into(),
            ConnectionPlacement::ReferenceEndpoints,
        )
    }

    /// Attach an arrow or line to two objects already in this Scene.
    ///
    /// The connection is appended in one reversible edit. Endpoint objects
    /// retain their existing parents, painter order, and identities.
    pub fn connect_mounted(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        start_anchor: (f64, f64),
        end_anchor: (f64, f64),
        style: impl Into<ConnectionStyle>,
    ) -> Result<(MobjectFamily, SceneEditReceipt), GraphAuthoringError> {
        if !self.contains(start)? || !self.contains(end)? {
            return Err(GraphAuthoringError::InvalidConnection(
                "both endpoints must already belong to this scene",
            ));
        }
        if !self.foreground_member_ids()?.is_empty() {
            return Err(GraphAuthoringError::InvalidConnection(
                "reversible connector placement requires an ordinary painter layer",
            ));
        }
        let family = self.build_connection(
            start,
            end,
            start_anchor,
            end_anchor,
            style.into(),
            ConnectionPlacement::Mount,
        )?;
        let receipt = SceneEditReceipt::appended_root_member(self, family.node_id());
        Ok((family, receipt))
    }

    /// Resolve a world-space pointer sample to a local planar connection anchor.
    pub fn connection_anchor_at(
        &self,
        object: &Mobject,
        point: noon_core::Vec2,
    ) -> Result<noon_core::Vec2, GraphAuthoringError> {
        self.require_effective_capture()?;
        let pose = self.connection_endpoint_pose(object)?;
        if pose.scale.x == 0.0 || pose.scale.y == 0.0 {
            return Err(GraphAuthoringError::InvalidConnection(
                "a pointer anchor requires a shape with nonzero planar scale",
            ));
        }
        let point = (f64::from(point.x), f64::from(point.y));
        let (x, y) = crate::arrow_scale::inverse_transform_point(pose, point, "anchor")?;
        Ok(noon_core::Vec2::new(x as f32, y as f32))
    }

    fn connection_endpoint_pose(
        &self,
        object: &Mobject,
    ) -> Result<noon_core::SemanticTransform2_5D, GraphAuthoringError> {
        self.require_object(object)?;
        if self
            .integration_store()
            .borrow()
            .is_semantic_graph_line(object.node_id())
        {
            return Err(GraphAuthoringError::InvalidConnection(
                "a connector cannot be an endpoint",
            ));
        }
        let state = self.capture_mobject_state(object)?;
        if matches!(
            state.role(),
            noon_core::SemanticObjectRole::ArrowStartTip
                | noon_core::SemanticObjectRole::ArrowEndTip
        ) {
            return Err(GraphAuthoringError::InvalidConnection(
                "an arrow tip cannot be an endpoint",
            ));
        }
        if state.content.geometry().is_none() {
            return Err(GraphAuthoringError::InvalidConnection(
                "endpoints must have planar geometry",
            ));
        }
        state
            .transform
            .as_planar()
            .ok_or(GraphAuthoringError::InvalidConnection(
                "endpoints must have planar transforms",
            ))
    }

    fn build_connection(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        start_anchor: (f64, f64),
        end_anchor: (f64, f64),
        style: ConnectionStyle,
        placement: ConnectionPlacement,
    ) -> Result<MobjectFamily, GraphAuthoringError> {
        let ConnectionStyle { kind, color } = style;
        if start.node_id() == end.node_id() {
            return Err(GraphAuthoringError::InvalidConnection(
                "endpoints must be distinct",
            ));
        }
        self.require_effective_capture()?;
        let initial_point = |object, (x, y)| -> Result<_, GraphAuthoringError> {
            let checked = crate::semantic_mobject::authoring_render_f64;
            let pose = self.connection_endpoint_pose(object)?;
            let (x, y) = pose.transform_xy(checked("anchor x", x)?, checked("anchor y", y)?);
            Ok((checked("world anchor x", x)?, checked("world anchor y", y)?))
        };
        let mut start_point = initial_point(start, start_anchor)?;
        let mut end_point = initial_point(end, end_anchor)?;
        let lowered = |(x, y): (f64, f64)| (x as f32, y as f32);
        if kind == ConnectionKind::Arrow && lowered(start_point) == lowered(end_point) {
            // The runtime fits the source tip to effective anchors. Keep a
            // usable tip basis when the anchors coincide in Layout.
            start_point = (0.0, 0.0);
            end_point = (1.0, 0.0);
        }
        let options = GraphOptions {
            directed_edge_buff: Some(0.0),
            edge_color: color,
            ..GraphOptions::default()
        };
        let geometry = PlannedEdgeGeometry::between(kind, start_point, end_point, &options)?;
        let mut topology = GraphTopology::new();
        let start_id = topology.add_vertex();
        let end_id = topology.add_vertex();
        let edge = topology.add_edge(start_id, end_id, kind == ConnectionKind::Arrow)?;
        let anchors = noon_core::SemanticGraphAnchors::new(start_anchor, end_anchor);
        let store = Rc::clone(self.integration_store());
        let scene_root = self.root();
        let root = self.with_semantic_publication(|store, publish| {
            let geometry = geometry.prepare(store)?;
            let paths: Vec<_> = geometry.tip_paths().cloned().collect();
            store.with_geometry_paths(paths, |store, handles| {
                let mut tx = SemanticMutationTransaction::new();
                let root = tx.create_node(SemanticNodeCreation::family());
                let staged = geometry.stage(&mut tx, &mut handles.iter().copied());
                tx.add_member(root, staged.family());
                match placement {
                    ConnectionPlacement::Mount => {
                        tx.add_member(scene_root, root);
                    }
                    ConnectionPlacement::OwnEndpoints => {
                        tx.add_member(root, start.node_id())
                            .add_member(root, end.node_id());
                    }
                    ConnectionPlacement::ReferenceEndpoints => {}
                }
                tx.set_graph_declaration(
                    root,
                    SemanticTransactionGraphDeclaration::new(
                        topology,
                        [(start_id, start.node_id()), (end_id, end.node_id())],
                        [staged.binding(edge).with_anchors(Some(anchors))],
                    )
                    .with_external_vertices(placement != ConnectionPlacement::OwnEndpoints),
                );
                publish(store, tx)?
                    .resolve(root)
                    .ok_or(AuthoringError::UnresolvedCreatedNode(root))
            })
        })?;
        MobjectFamily::from_node(store, root).map_err(Into::into)
    }
}
