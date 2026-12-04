use super::*;
use noon_core::{SemanticMutationTransaction, SemanticPaint, StoredGeometry, BLUE, GREEN, RED};

fn graph(scene: &mut Scene) -> Graph<&'static str> {
    scene
        .graph(
            [("a", (-2.0, 0.0)), ("b", (0.0, 1.0)), ("c", (2.0, 0.0))],
            [("a", "b"), ("b", "c")],
        )
        .unwrap()
}

#[test]
fn graph_binds_stable_ids_and_publishes_once_in_edge_then_vertex_order() {
    let mut scene = Scene::new();
    let before = scene.revision();
    let graph = graph(&mut scene);
    assert_eq!(scene.revision(), before.checked_next().unwrap());
    let a = graph.vertex_id(&"a").unwrap();
    let b = graph.vertex_id(&"b").unwrap();
    let c = graph.vertex_id(&"c").unwrap();
    assert_eq!(
        graph.topology().unwrap().vertices().collect::<Vec<_>>(),
        vec![a, b, c]
    );
    let ab = graph.edge_id(&"a", &"b").unwrap();
    assert_eq!(graph.edge_id(&"b", &"a"), Some(ab));
    let declaration = graph.semantic_declaration().unwrap();
    assert_eq!(
        declaration.vertex_node(a),
        Some(graph.vertex(&"a").unwrap().node_id())
    );
    let binding = declaration.edge_binding(ab).unwrap();
    assert_eq!(
        binding.family(),
        graph.edge(&"a", &"b").unwrap().family().node_id()
    );
    assert_eq!(
        binding.line(),
        graph.edge(&"a", &"b").unwrap().line().node_id()
    );
    assert_eq!(declaration.incident_edge_nodes(b).unwrap().len(), 2);
    let store = scene.integration_store().borrow();
    let members = store
        .semantic_family_members_checked(graph.family().node_id())
        .unwrap();
    assert_eq!(members.len(), 5);
    assert_eq!(members[0], binding.family());
    assert_eq!(members[2], graph.vertex(&"a").unwrap().node_id());
    assert!(matches!(
        graph
            .edge(&"a", &"b")
            .unwrap()
            .line()
            .state()
            .unwrap()
            .content
            .geometry(),
        Some(StoredGeometry::Line { .. })
    ));
}

#[test]
fn topology_and_declaration_reads_borrow_the_authority_without_cloning() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let before = scene.revision();
    let topology = graph.topology().unwrap();
    let declaration = graph.semantic_declaration().unwrap();
    let store = scene.integration_store().borrow();
    let authored = store
        .semantic_graph_declaration(graph.family().node_id())
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(&*declaration, authored));
    assert!(std::ptr::eq(&*topology, authored.topology()));
    assert_eq!(scene.revision(), before);
}

#[test]
fn declaration_survives_wrapper_drop() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let root = graph.family().node_id();
    let edge_id = graph.edge_id(&"a", &"b").unwrap();
    let edge_family = graph.edge(&"a", &"b").unwrap().family().node_id();
    drop(graph);
    let store = scene.integration_store().borrow();
    assert_eq!(
        store
            .semantic_graph_declaration(root)
            .unwrap()
            .unwrap()
            .edge_binding(edge_id)
            .unwrap()
            .family(),
        edge_family
    );
}

#[test]
fn stale_root_reads_return_typed_errors_even_after_slot_reuse() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let root = graph.family().node_id();
    let mut tx = SemanticMutationTransaction::new();
    tx.remove_node(root);
    tx.apply(&mut scene.integration_store().borrow_mut())
        .unwrap();
    let replacement = scene.family(&[]).unwrap();
    assert_eq!(replacement.node_id().slot(), root.slot());
    assert_ne!(replacement.node_id(), root);
    assert!(matches!(graph.semantic_declaration(),
        Err(GraphAuthoringError::Store(SemanticStoreError::UnknownNode(node))) if node == root));
    assert!(matches!(
        graph.topology(),
        Err(GraphAuthoringError::Store(_))
    ));
    assert_eq!(graph.edge_id(&"a", &"b"), None);
}

#[test]
fn conflicting_integration_borrow_returns_error_instead_of_refcell_panic() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let exclusive = scene.integration_store().borrow_mut();
    assert!(matches!(
        graph.semantic_declaration(),
        Err(GraphAuthoringError::StoreBorrowed)
    ));
    assert!(matches!(
        graph.topology(),
        Err(GraphAuthoringError::StoreBorrowed)
    ));
    drop(exclusive);
    assert!(graph.semantic_declaration().is_ok());
}

#[test]
fn digraph_reuses_arrow_family_and_preserves_direction() {
    let mut scene = Scene::new();
    let before = scene.revision();
    let graph = scene
        .digraph(
            [("a", (-1.0, 0.0)), ("b", (1.0, 0.0))],
            [("a", "b"), ("b", "a")],
        )
        .unwrap();
    assert_eq!(scene.revision(), before.checked_next().unwrap());
    let ab = graph.edge_id(&"a", &"b").unwrap();
    assert_ne!(ab, graph.edge_id(&"b", &"a").unwrap());
    assert!(graph.edge(&"a", &"b").unwrap().arrow().is_some());
    assert!(graph.edge(&"b", &"a").unwrap().arrow().is_some());
    let declaration = graph.semantic_declaration().unwrap();
    assert_eq!(
        declaration.edge_binding(ab).unwrap().line(),
        graph.edge(&"a", &"b").unwrap().line().node_id()
    );
    let topology = graph.topology().unwrap();
    assert!(std::ptr::eq(&*topology, declaration.topology()));
}

#[test]
fn invalid_keys_endpoints_duplicate_edges_and_self_loops_do_not_publish() {
    let mut scene = Scene::new();
    let revision = scene.revision();
    let nodes = scene.integration_store().borrow().len();
    assert!(matches!(
        scene.graph(
            [("a", (0.0, 0.0)), ("a", (1.0, 0.0))],
            std::iter::empty::<(&str, &str)>(),
        ),
        Err(GraphAuthoringError::DuplicateVertexKey { .. })
    ));
    assert!(matches!(
        scene.graph([("a", (0.0, 0.0))], [("a", "missing")]),
        Err(GraphAuthoringError::UnknownEdgeEndpoint {
            endpoint: GraphEndpoint::End,
            ..
        })
    ));
    assert!(matches!(
        scene.graph([("a", (0.0, 0.0))], [("missing", "a")]),
        Err(GraphAuthoringError::UnknownEdgeEndpoint {
            endpoint: GraphEndpoint::Start,
            ..
        })
    ));
    assert!(matches!(
        scene.graph(
            [("a", (-1.0, 0.0)), ("b", (1.0, 0.0))],
            [("a", "b"), ("b", "a")],
        ),
        Err(GraphAuthoringError::Topology(
            GraphTopologyError::DuplicateEdge {
                directed: false,
                ..
            }
        ))
    ));
    assert!(matches!(
        scene.graph([("a", (0.0, 0.0))], [("a", "a")]),
        Err(GraphAuthoringError::SelfEdgeUnsupported { edge_index: 0 })
    ));
    assert!(matches!(
        scene.digraph([("a", (0.0, 0.0))], [("a", "a")]),
        Err(GraphAuthoringError::SelfEdgeUnsupported { edge_index: 0 })
    ));
    assert_eq!(scene.revision(), revision);
    assert_eq!(scene.integration_store().borrow().len(), nodes);
}

#[test]
fn invalid_options_are_rejected_even_without_vertices_or_edges() {
    let bad_options = [
        GraphOptions {
            vertex_radius: f64::NAN,
            ..GraphOptions::default()
        },
        GraphOptions {
            vertex_stroke_width: -1.0,
            ..GraphOptions::default()
        },
        GraphOptions {
            edge_stroke_width: f64::NAN,
            ..GraphOptions::default()
        },
        GraphOptions {
            directed_edge_buff: Some(f64::INFINITY),
            ..GraphOptions::default()
        },
    ];
    for options in bad_options {
        let mut scene = Scene::new();
        let revision = scene.revision();
        let nodes = scene.integration_store().borrow().len();
        assert!(scene
            .graph_with_options(
                std::iter::empty::<(u8, (f64, f64))>(),
                std::iter::empty::<(u8, u8)>(),
                options.clone(),
            )
            .is_err());
        assert!(scene
            .digraph_with_options([(0, (0.0, 0.0))], std::iter::empty::<(u8, u8)>(), options)
            .is_err());
        assert_eq!(scene.revision(), revision);
        assert_eq!(scene.integration_store().borrow().len(), nodes);
    }
}

fn styled_graph_options() -> GraphOptions {
    GraphOptions {
        vertex_radius: 0.21,
        vertex_fill: RED,
        vertex_fill_opacity: 0.35,
        vertex_stroke: BLUE,
        vertex_stroke_width: 0.07,
        edge_color: GREEN,
        edge_stroke_width: 0.09,
        ..GraphOptions::default()
    }
}

fn assert_vertex_style(vertex: &Mobject) {
    let state = vertex.state().unwrap();
    assert!(matches!(
        state.content.geometry(),
        Some(StoredGeometry::Circle { radius }) if (radius - 0.21).abs() < f32::EPSILON
    ));
    assert_eq!(state.style.fill, Some(SemanticPaint::Solid(RED)));
    assert_eq!(state.style.fill_opacity, 0.35);
    assert_eq!(state.style.stroke, Some(SemanticPaint::Solid(BLUE)));
    assert_eq!(state.style.stroke_width, 0.07);
}

fn assert_edge_style(edge: &GraphEdgeMobject) {
    let state = edge.line().state().unwrap();
    assert_eq!(state.style.stroke, Some(SemanticPaint::Solid(GREEN)));
    if let Some(arrow) = edge.arrow() {
        // Directed edges retain Arrow's length cap, including after graph copy
        // and topology edits. The requested width stays in its semantic policy.
        assert_eq!(
            state.role(),
            noon_core::SemanticObjectRole::ArrowShaft(noon_core::SemanticArrowShaftRole::new(
                0.09,
                crate::DEFAULT_ARROW_STROKE_WIDTH_RATIO
            ))
        );
        let endpoints = arrow.shaft().manim_line_endpoints().unwrap();
        let shaft_length =
            (endpoints.end.0 - endpoints.start.0).hypot(endpoints.end.1 - endpoints.start.1);
        let expected = 0.09_f64.min(crate::DEFAULT_ARROW_STROKE_WIDTH_RATIO * shaft_length);
        assert!((state.style.stroke_width - expected).abs() < 1e-7);
    } else {
        assert_eq!(state.style.stroke_width, 0.09);
    }
}

#[test]
fn global_options_preserve_graph_and_digraph_style_through_copy_and_mutation() {
    let mut scene = Scene::new();
    let mut graph = Graph::with_options(
        &mut scene,
        [("a", (-1.0, 0.0)), ("b", (1.0, 0.0))],
        [("a", "b")],
        styled_graph_options(),
    )
    .unwrap();
    assert_vertex_style(graph.vertex(&"a").unwrap());
    assert_edge_style(graph.edge(&"a", &"b").unwrap());
    let copied = graph.copy().unwrap();
    assert_vertex_style(copied.vertex(&"a").unwrap());
    assert_edge_style(copied.edge(&"a", &"b").unwrap());
    graph.add_vertices(&mut scene, [("c", (0.0, 1.0))]).unwrap();
    graph.add_edges(&mut scene, [("b", "c")]).unwrap();
    assert_vertex_style(graph.vertex(&"c").unwrap());
    assert_edge_style(graph.edge(&"b", &"c").unwrap());

    let mut digraph = DiGraph::with_options(
        &mut scene,
        [("a", (-1.0, 0.0)), ("b", (1.0, 0.0))],
        [("a", "b")],
        styled_graph_options(),
    )
    .unwrap();
    assert_vertex_style(digraph.vertex(&"a").unwrap());
    assert_edge_style(digraph.edge(&"a", &"b").unwrap());
    digraph
        .add_vertices(&mut scene, [("c", (0.0, 1.0))])
        .unwrap();
    digraph.add_edges(&mut scene, [("b", "c")]).unwrap();
    assert_vertex_style(digraph.vertex(&"c").unwrap());
    assert_edge_style(digraph.edge(&"b", &"c").unwrap());
}

#[test]
fn valid_empty_graph_publishes_one_detached_declared_family() {
    let mut scene = Scene::new();
    let revision = scene.revision();
    let nodes = scene.integration_store().borrow().len();
    let graph = scene
        .graph(
            std::iter::empty::<(u8, (f64, f64))>(),
            std::iter::empty::<(u8, u8)>(),
        )
        .unwrap();
    assert_eq!(scene.revision(), revision.checked_next().unwrap());
    assert_eq!(scene.integration_store().borrow().len(), nodes + 1);
    assert_eq!(graph.topology().unwrap().vertices().count(), 0);
    assert_eq!(graph.topology().unwrap().edges().count(), 0);
    assert!(scene
        .integration_store()
        .borrow()
        .node(scene.root())
        .unwrap()
        .members()
        .is_empty());
}

#[test]
fn nonfinite_late_vertex_is_rejected_without_publication() {
    let mut scene = Scene::new();
    let revision = scene.revision();
    let nodes = scene.integration_store().borrow().len();
    assert!(scene
        .digraph(
            [("a", (0.0, 0.0)), ("b", (1.0, 0.0)), ("c", (f64::NAN, 0.0))],
            [("a", "b")],
        )
        .is_err());
    assert_eq!(scene.revision(), revision);
    assert_eq!(scene.integration_store().borrow().len(), nodes);
}

#[test]
fn running_scene_constructs_detached_graph_in_one_coherent_publication() {
    let mut scene = Scene::new();
    let sentinel = scene.circle(0.25).unwrap();
    scene.add(&sentinel).unwrap();
    let execution = scene.execution_session().unwrap();
    scene.install_execution(execution);
    let before = scene.revision();
    let graph = graph(&mut scene);
    assert_eq!(scene.revision(), before.checked_next().unwrap());
    assert_eq!(
        scene
            .owned_execution()
            .publication_context()
            .scene_revision(),
        scene.revision()
    );
    assert!(scene
        .owned_execution()
        .execution_object_id(graph.vertex(&"a").unwrap().node_id())
        .is_none());
    scene
        .add_many(&[crate::MobjectTarget::Family(graph.family())])
        .unwrap();
    assert!(scene
        .owned_execution()
        .execution_object_id(graph.vertex(&"a").unwrap().node_id())
        .is_some());
    assert!(scene
        .owned_execution()
        .execution_object_id(graph.edge(&"a", &"b").unwrap().line().node_id())
        .is_some());
}

#[test]
fn live_graph_construction_keeps_independent_authoritative_ids() {
    let mut scene = Scene::new();
    let sentinel = scene.circle(0.25).unwrap();
    scene.add(&sentinel).unwrap();
    let mut running = scene.into_execution().unwrap();

    let first = Graph::new(
        running.scene_mut(),
        [(1_u32, (-1.0, 0.0)), (2, (1.0, 0.0))],
        [(1_u32, 2_u32)],
    )
    .unwrap();
    let second = Graph::new(
        running.scene_mut(),
        [(1_u32, (-1.0, 0.0)), (2, (1.0, 0.0))],
        [(1_u32, 2_u32)],
    )
    .unwrap();
    assert_ne!(first.family().node_id(), second.family().node_id());
    assert_ne!(
        first.vertex(&1).unwrap().node_id(),
        second.vertex(&1).unwrap().node_id()
    );
    assert_ne!(
        first.edge(&1, &2).unwrap().family().node_id(),
        second.edge(&1, &2).unwrap().family().node_id()
    );
    assert_eq!(first.topology().unwrap().edges().count(), 1);
    assert_eq!(second.topology().unwrap().edges().count(), 1);
}

#[test]
fn stale_live_publication_rolls_back_directed_graph_nodes_and_tip_resources() {
    let mut scene = Scene::new();
    let mut sentinel = scene.circle(0.25).unwrap();
    scene.add(&sentinel).unwrap();
    let execution = scene.execution_session().unwrap();
    scene.install_execution(execution);
    sentinel.shift(1.0, 0.0).unwrap();
    let revision = scene.revision();
    let publication = scene.owned_execution().publication_context();
    let nodes = scene.integration_store().borrow().len();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();
    let result = scene.digraph([("a", (-1.0, 0.0)), ("b", (1.0, 0.0))], [("a", "b")]);
    assert!(matches!(
        result,
        Err(GraphAuthoringError::Authoring(
            AuthoringError::ExecutionPublication(
                crate::ExecutionSessionPublicationError::StaleSceneRevision { .. }
            )
        ))
    ));
    assert_eq!(scene.revision(), revision);
    assert_eq!(scene.owned_execution().publication_context(), publication);
    assert_eq!(scene.integration_store().borrow().len(), nodes);
    assert_eq!(
        scene
            .integration_store()
            .borrow()
            .geometry_resources()
            .len(),
        resources
    );
}

#[test]
fn iteration_preserves_authored_vertex_and_edge_order() {
    let mut scene = Scene::new();
    let graph = scene
        .graph(
            [(10, (-1.0, 0.0)), (20, (0.0, 0.0)), (30, (1.0, 0.0))],
            [(20, 30), (10, 20)],
        )
        .unwrap();
    assert_eq!(
        graph.vertex_keys().copied().collect::<Vec<_>>(),
        vec![10, 20, 30]
    );
    assert_eq!(
        graph
            .edge_mobjects()
            .map(|(edge, _)| edge.id)
            .collect::<Vec<_>>(),
        graph
            .topology()
            .unwrap()
            .edges()
            .map(|edge| edge.id)
            .collect::<Vec<_>>()
    );
}

#[test]
fn generic_family_edits_cannot_silently_stale_public_graph_semantics() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let extra = scene.circle(0.2).unwrap();
    let ab = graph.edge_id(&"a", &"b").unwrap();
    let before = scene.revision();

    assert!(matches!(
        graph.family().add((&extra).into()),
        Err(AuthoringError::Transaction(
            noon_core::SemanticMutationTransactionError::InvalidGraphDeclaration { .. }
        ))
    ));
    assert_eq!(scene.revision(), before);

    let edge = graph.edge(&"a", &"b").unwrap();
    assert!(matches!(
        edge.family().remove(edge.line().into()),
        Err(AuthoringError::Transaction(
            noon_core::SemanticMutationTransactionError::InvalidGraphDeclaration { .. }
        ))
    ));
    assert_eq!(scene.revision(), before);

    let declaration = graph.semantic_declaration().unwrap();
    let binding = declaration.edge_binding(ab).unwrap();
    assert_eq!(binding.family(), edge.family().node_id());
    assert_eq!(binding.line(), edge.line().node_id());
}

#[test]
fn topology_mutations_replace_the_declaration_without_churning_unrelated_bindings() {
    let mut scene = Scene::new();
    let mut graph = graph(&mut scene);
    let a = graph.vertex_id(&"a").unwrap();
    let b = graph.vertex_id(&"b").unwrap();
    let ab = graph.edge_id(&"a", &"b").unwrap();
    let a_node = graph.vertex(&"a").unwrap().node_id();
    let ab_line = graph.edge(&"a", &"b").unwrap().line().node_id();
    let before = scene.revision();

    let added = graph.add_vertices(&mut scene, [("d", (3.0, 1.0))]).unwrap();
    assert_eq!(added.added_vertices.len(), 1);
    assert_eq!(scene.revision(), before.checked_next().unwrap());
    let d = graph.vertex_id(&"d").unwrap();
    assert!(d > b);
    let declaration = graph.semantic_declaration().unwrap();
    assert_eq!(declaration.vertex_node(a), Some(a_node));
    assert_eq!(declaration.edge_binding(ab).unwrap().line(), ab_line);
    drop(declaration);

    let added = graph.add_edges(&mut scene, [("b", "d")]).unwrap();
    assert_eq!(added.added_edges.len(), 1);
    let bd = graph.edge_id(&"b", &"d").unwrap();
    assert!(bd > ab);
    assert_eq!(
        graph
            .semantic_declaration()
            .unwrap()
            .incident_edges(b)
            .unwrap()
            .len(),
        3
    );
    let root_members = scene
        .integration_store()
        .borrow()
        .semantic_family_members_checked(graph.family().node_id())
        .unwrap()
        .to_vec();
    let edge_members = graph
        .edge_mobjects()
        .map(|(_, edge)| edge.family().node_id())
        .collect::<Vec<_>>();
    let vertex_members = graph
        .vertex_keys()
        .map(|key| graph.vertex(key).unwrap().node_id())
        .collect::<Vec<_>>();
    assert_eq!(
        root_members,
        edge_members
            .into_iter()
            .chain(vertex_members)
            .collect::<Vec<_>>()
    );

    let removed = graph.remove_vertices(&mut scene, ["b"]).unwrap();
    assert_eq!(removed.removed_vertices.len(), 1);
    assert_eq!(removed.removed_edges.len(), 3);
    assert_eq!(graph.vertex_id(&"b"), None);
    assert_eq!(graph.edge_id(&"a", &"b"), None);
    let declaration = graph.semantic_declaration().unwrap();
    assert!(declaration.topology().contains_vertex(a));
    assert!(declaration.topology().contains_vertex(d));
    assert!(!declaration.topology().contains_edge(ab));
    assert!(!declaration.topology().contains_edge(bd));
}

#[test]
fn topology_mutation_validation_rolls_back_before_publication() {
    let mut scene = Scene::new();
    let mut graph = graph(&mut scene);
    let revision = scene.revision();
    let vertices = graph.topology().unwrap().vertices().collect::<Vec<_>>();
    let edges = graph.topology().unwrap().edges().collect::<Vec<_>>();

    assert!(matches!(
        graph.add_edges(&mut scene, [("a", "missing")]),
        Err(GraphAuthoringError::UnknownVertexKey)
    ));
    assert!(matches!(
        graph.add_edges(&mut scene, [("a", "b"), ("b", "a")]),
        Err(GraphAuthoringError::Topology(
            GraphTopologyError::DuplicateEdge { .. }
        )) | Err(GraphAuthoringError::DuplicateMutationEdgeKey)
    ));
    assert_eq!(scene.revision(), revision);
    assert_eq!(
        graph.topology().unwrap().vertices().collect::<Vec<_>>(),
        vertices
    );
    assert_eq!(graph.topology().unwrap().edges().collect::<Vec<_>>(), edges);
}

#[test]
fn directed_topology_mutations_use_shared_arrow_bindings() {
    let mut scene = Scene::new();
    let mut graph = scene
        .digraph([("a", (-1.0, 0.0)), ("b", (1.0, 0.0))], [("a", "b")])
        .unwrap();
    graph.add_vertices(&mut scene, [("c", (0.0, 2.0))]).unwrap();
    let added = graph
        .add_edges(&mut scene, [("b", "c"), ("c", "b")])
        .unwrap();
    assert!(added.added_edges.iter().all(|edge| edge.arrow().is_some()));
    assert_ne!(graph.edge_id(&"b", &"c"), graph.edge_id(&"c", &"b"));
    let removed = graph.remove_edges(&mut scene, [("b", "c")]).unwrap();
    assert_eq!(removed.removed_edges.len(), 1);
    assert!(graph.edge_id(&"c", &"b").is_some());
}

#[test]
fn author_time_layouts_are_seeded_deterministic_and_persistent() {
    let options = GraphLayoutOptions {
        layout: GraphLayout::Spring,
        scale: 3.0,
        center: (1.0, -2.0),
        seed: 42,
        iterations: 24,
        threshold: 0.0,
    };
    let mut first_scene = Scene::new();
    let mut first = graph(&mut first_scene);
    let before = first_scene.revision();
    first
        .change_layout(&mut first_scene, options.clone())
        .unwrap();
    assert_eq!(first_scene.revision(), before.checked_next().unwrap());
    let first_positions = first
        .vertex_keys()
        .map(|key| {
            let translation = first
                .vertex(key)
                .unwrap()
                .state()
                .unwrap()
                .transform
                .translation;
            (translation.x, translation.y)
        })
        .collect::<Vec<_>>();

    let mut second_scene = Scene::new();
    let mut second = graph(&mut second_scene);
    second.change_layout(&mut second_scene, options).unwrap();
    let second_positions = second
        .vertex_keys()
        .map(|key| {
            let translation = second
                .vertex(key)
                .unwrap()
                .state()
                .unwrap()
                .transform
                .translation;
            (translation.x, translation.y)
        })
        .collect::<Vec<_>>();
    assert_eq!(first_positions, second_positions);

    first
        .change_layout_positions(&mut first_scene, &[(-3.0, 2.0), (0.0, -1.0), (4.0, 3.0)])
        .unwrap();
    let explicit = first
        .vertex_keys()
        .map(|key| {
            let translation = first
                .vertex(key)
                .unwrap()
                .state()
                .unwrap()
                .transform
                .translation;
            (translation.x, translation.y)
        })
        .collect::<Vec<_>>();
    assert_eq!(explicit, vec![(-3.0, 2.0), (0.0, -1.0), (4.0, 3.0)]);
}

#[test]
fn graph_copy_preserves_edited_appearance_and_isolates_topology_mutations() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    let mut vertex = graph.vertex(&"a").unwrap().clone();
    vertex.set_fill(1.0, 0.0, 0.0, 0.35).unwrap();
    vertex.scale(1.5, 0.75).unwrap();
    let mut line = graph.edge(&"a", &"b").unwrap().line().clone();
    line.set_stroke_color(1.0, 1.0, 0.0, 0.17).unwrap();
    let mut copied = graph.copy().unwrap();
    let copied_vertex = copied.vertex(&"a").unwrap();
    assert_ne!(vertex.node_id(), copied_vertex.node_id());
    let source_vertex = vertex.state().unwrap();
    let copied_vertex_state = copied_vertex.state().unwrap();
    assert_eq!(source_vertex.content, copied_vertex_state.content);
    assert_eq!(source_vertex.transform, copied_vertex_state.transform);
    assert_eq!(source_vertex.style, copied_vertex_state.style);
    let source_line = line.state().unwrap();
    let copied_line = copied.edge(&"a", &"b").unwrap().line().state().unwrap();
    assert_eq!(source_line.content, copied_line.content);
    assert_eq!(source_line.transform, copied_line.transform);
    assert_eq!(source_line.style, copied_line.style);
    let declaration = copied.semantic_declaration().unwrap();
    assert_eq!(
        declaration.vertex_node(copied.vertex_id(&"a").unwrap()),
        Some(copied_vertex.node_id())
    );
    drop(declaration);
    copied.remove_vertices(&mut scene, ["b"]).unwrap();
    assert!(copied.vertex(&"b").is_none());
    assert!(graph.vertex(&"b").is_some());
    assert_eq!(graph.topology().unwrap().edges().count(), 2);
}

#[test]
fn detached_graph_copy_preserves_authored_endpoint_queries() {
    let mut scene = Scene::new();
    let mut graph = graph(&mut scene);
    graph
        .change_layout_positions(&mut scene, &[(-3.0, 2.0), (0.5, -1.0), (4.0, 3.0)])
        .unwrap();
    let copied = graph.copy().unwrap();

    for edge in [("a", "b"), ("b", "c")] {
        let source = graph.edge(&edge.0, &edge.1).unwrap().line();
        let target = copied.edge(&edge.0, &edge.1).unwrap().line();
        assert_eq!(
            source.path_query().unwrap().start().unwrap(),
            target.path_query().unwrap().start().unwrap()
        );
        assert_eq!(
            source.path_query().unwrap().end().unwrap(),
            target.path_query().unwrap().end().unwrap()
        );
        assert_eq!(
            source.state().unwrap().transform,
            target.state().unwrap().transform
        );
    }
}

#[test]
fn digraph_live_copy_preserves_arrow_style_and_remaps_endpoint_dependencies() {
    let mut scene = Scene::new();
    let graph = scene
        .digraph([(1, (-1.0, 0.0)), (2, (1.0, 0.0))], [(1, 2)])
        .unwrap();
    scene
        .add_many(&[crate::MobjectTarget::Family(graph.family())])
        .unwrap();
    let mut session = scene.into_execution().unwrap();
    let source_arrow = graph.edge(&1, &2).unwrap().arrow().unwrap();
    session
        .scene_mut()
        .set_fill_rgb(source_arrow.end_tip(), 1.0, 0.0, 0.0, 0.4)
        .unwrap();
    session
        .scene_mut()
        .set_stroke(source_arrow.shaft(), 1.0, 1.0, 0.0, 0.12)
        .unwrap();
    let source_shaft_transform = source_arrow.shaft().state().unwrap().transform;
    let source_tip_transform = source_arrow.end_tip().state().unwrap().transform;
    let copied = graph.copy_in_scene(session.scene_mut()).unwrap();
    let copied_arrow = copied.edge(&1, &2).unwrap().arrow().unwrap();
    assert_ne!(
        source_arrow.shaft().node_id(),
        copied_arrow.shaft().node_id()
    );
    assert_eq!(
        source_arrow.shaft().state().unwrap().style,
        copied_arrow.shaft().state().unwrap().style
    );
    assert_eq!(
        source_arrow.end_tip().state().unwrap().style,
        copied_arrow.end_tip().state().unwrap().style
    );
    assert_eq!(
        copied_arrow.shaft().state().unwrap().transform,
        source_shaft_transform
    );
    assert_eq!(
        copied_arrow.end_tip().state().unwrap().transform,
        source_tip_transform
    );
    let declaration = copied.semantic_declaration().unwrap();
    let binding = declaration
        .edge_binding(copied.edge_id(&1, &2).unwrap())
        .unwrap();
    assert_eq!(binding.line(), copied_arrow.shaft().node_id());
    assert_eq!(
        declaration.vertex_node(copied.vertex_id(&1).unwrap()),
        Some(copied.vertex(&1).unwrap().node_id())
    );
    drop(declaration);
    session
        .scene_mut()
        .add_many(&[crate::MobjectTarget::Family(copied.family())])
        .unwrap();
    let source_path = session
        .scene()
        .effective_path_query(source_arrow.shaft())
        .unwrap();
    let copied_path = session
        .scene()
        .effective_path_query(copied_arrow.shaft())
        .unwrap();
    assert_eq!(source_path.start().unwrap(), copied_path.start().unwrap());
    assert_eq!(source_path.end().unwrap(), copied_path.end().unwrap());
}

#[test]
fn graph_live_copy_rejects_active_reveal_on_dependency_rows() {
    let mut scene = Scene::new();
    let graph = graph(&mut scene);
    scene
        .add_many(&[crate::MobjectTarget::Family(graph.family())])
        .unwrap();
    let dependency_row = graph.edge(&"a", &"b").unwrap().line().clone();
    let mut transaction = SemanticMutationTransaction::new();
    let reveal = transaction.create_object_property_track(
        dependency_row.node_id(),
        noon_core::SemanticObjectTrackProperty::Reveal,
        noon_core::SemanticObjectTrackValues::Scalar { from: 1.0, to: 0.0 },
        noon_core::TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
        noon_core::CompositionTimeMap::identity(),
    );
    let result = transaction
        .apply(&mut scene.integration_store().borrow_mut())
        .unwrap();
    let animation = scene
        .declare_animation(
            noon_core::SemanticAnimationIntent::Composition {
                kind: crate::SemanticAnimationCompositionKind::Parallel,
                children: vec![result.resolve(reveal).unwrap()],
            },
            crate::AnimationOptions::new(),
        )
        .unwrap();
    let mut session = scene
        .execution_session_with_animation_root(&animation)
        .unwrap();
    session.advance_to(0.5).unwrap();
    assert_eq!(
        session
            .effective_semantic_object(
                &scene.integration_store().borrow(),
                dependency_row.node_id()
            )
            .unwrap()
            .reveal,
        0.5
    );

    let error = crate::effective_capture::capture_mobject_state_with_graph_dependency(
        scene.integration_store(),
        &session,
        &dependency_row,
        true,
    )
    .expect_err("active graph reveal must remain unsupported for copy capture");
    assert!(
        matches!(
            error,
            AuthoringError::Unsupported(
                crate::UnsupportedAuthoringOperation::CaptureRenderOverride
            )
        ),
        "unexpected copy error: {error:?}"
    );
}

#[test]
fn late_graph_admission_and_topology_edits_keep_endpoint_dependencies_live() {
    let mut scene = Scene::new();
    let sentinel = scene.circle(0.1).unwrap();
    scene.add(&sentinel).unwrap();
    let mut graph = scene
        .digraph([(1, (-2.0, 0.0)), (2, (2.0, 0.0))], [(1, 2)])
        .unwrap();
    graph
        .change_layout_positions(&mut scene, &[(-1.0, 1.0), (1.0, -1.0)])
        .unwrap();
    let mut running = scene.into_execution().unwrap();
    let store = std::rc::Rc::clone(running.scene().integration_store());

    {
        running
            .scene_mut()
            .add_many(&[crate::MobjectTarget::Family(graph.family())])
            .unwrap();
    }
    let shaft = graph.edge(&1, &2).unwrap().arrow().unwrap().shaft().clone();
    let admitted = running
        .session()
        .effective_semantic_object(&store.borrow(), shaft.node_id())
        .unwrap();
    assert!(admitted.render_transform.is_some());
    let admitted_transform = admitted.render_transform.unwrap();

    {
        graph
            .change_layout_positions(running.scene_mut(), &[(0.0, 2.0), (3.0, 0.0)])
            .unwrap();
        graph
            .add_vertices(running.scene_mut(), [(3, (-3.0, 0.0))])
            .unwrap();
        graph.add_edges(running.scene_mut(), [(2, 3)]).unwrap();
    }
    let moved = running
        .session()
        .effective_semantic_object(&store.borrow(), shaft.node_id())
        .unwrap();
    assert_ne!(moved.render_transform.unwrap(), admitted_transform);
    let added_shaft = graph.edge(&2, &3).unwrap().arrow().unwrap().shaft().clone();
    assert!(running
        .session()
        .effective_semantic_object(&store.borrow(), added_shaft.node_id())
        .unwrap()
        .render_transform
        .is_some());

    let removed = { graph.remove_edges(running.scene_mut(), [(2, 3)]).unwrap() };
    assert_eq!(removed.removed_edges.len(), 1);
    assert!(running
        .session()
        .effective_semantic_object(&store.borrow(), added_shaft.node_id())
        .is_err());

    {
        running
            .scene_mut()
            .remove_many(&[crate::MobjectTarget::Family(graph.family())])
            .unwrap();
    }
    assert!(running
        .session()
        .effective_semantic_object(&store.borrow(), shaft.node_id())
        .is_err());
}

#[test]
fn an_anchored_line_follows_live_affine_edits_and_copies_its_anchors() {
    let mut scene = Scene::new();
    let left = scene.rectangle(2.0, 1.0).unwrap();
    let right = scene.rectangle(2.0, 1.0).unwrap();
    scene.set_translation(&left, -2.5, 0.5).unwrap();
    scene.set_translation(&right, 3.0, 0.0).unwrap();
    let before = scene.revision();
    assert!(scene
        .connect(&left, &left, (1.0, 0.0), (0.0, 0.0), ConnectionKind::Line)
        .is_err());
    assert!(scene
        .connect(
            &left,
            &right,
            (f64::NAN, 0.0),
            (0.0, 0.0),
            ConnectionKind::Line
        )
        .is_err());
    assert_eq!(scene.revision(), before);
    let family = scene
        .connect(&left, &right, (1.0, 0.0), (-1.0, 0.0), ConnectionKind::Line)
        .unwrap();

    let line_for = |family: &MobjectFamily| {
        let store = family.integration_store();
        let line = {
            let store = store.borrow();
            let declaration = store
                .semantic_graph_declaration(family.node_id())
                .unwrap()
                .unwrap();
            let edge = declaration.edges().next().unwrap().1;
            edge.line()
        };
        Mobject::from_node(std::rc::Rc::clone(store), line).unwrap()
    };
    let line = line_for(&family);
    let copied = family.copy_family().unwrap();
    let other_line = line_for(copied.root());
    scene
        .add_many(&[(&family).into(), copied.root().into()])
        .unwrap();
    let mut running = scene.into_execution().unwrap();
    let initial = running.scene().effective_line_endpoints(&line).unwrap();
    assert_eq!(initial.start, (-1.5, 0.5));
    assert!((initial.end.0 - 2.0).abs() < 1e-6 && initial.end.1.abs() < 1e-6);

    let scene = running.scene_mut();
    scene.set_scale(&left, 1.5, 1.0).unwrap();
    scene
        .set_rotation(&right, std::f64::consts::FRAC_PI_2)
        .unwrap();
    let edited = scene.effective_line_endpoints(&line).unwrap();
    assert!((edited.start.0 + 1.0).abs() < 1e-6);
    assert!((edited.start.1 - 0.5).abs() < 1e-6);
    assert!((edited.end.0 - 3.0).abs() < 1e-6);
    assert!((edited.end.1 + 1.0).abs() < 1e-6);
    assert_eq!(
        scene.effective_line_endpoints(&other_line).unwrap(),
        initial
    );

    let target = scene.target_editor(&left).unwrap();
    scene.set_translation(&target, -2.5, 1.5).unwrap();
    let mut live = running.live();
    let segment = live
        .declare_and_activate_transform_to(
            &left,
            &target,
            crate::AnimationOptions::new()
                .run_time(1.0)
                .rate_func(crate::RateFunction::Linear),
        )
        .unwrap();
    live.advance_segment_to(segment, 0.5).unwrap();
    let halfway = running.scene().effective_line_endpoints(&line).unwrap();
    assert!((halfway.start.0 + 1.0).abs() < 1e-6);
    assert!((halfway.start.1 - 1.0).abs() < 1e-6);
    assert!((halfway.end.1 + 1.0).abs() < 1e-6);
}

#[test]
fn attached_arrow_tip_follows_rendered_anchors_through_live_edits_and_point_morphs() {
    use noon_core::{GeometryRef, PathCommand};

    let mut scene = Scene::new();
    let start = scene.rectangle(2.0, 1.0).unwrap();
    let end = scene.rectangle(2.0, 1.0).unwrap();
    scene.set_translation(&start, -3.0, 0.0).unwrap();
    scene.set_translation(&end, 3.0, 0.0).unwrap();
    scene.add_many(&[(&start).into(), (&end).into()]).unwrap();
    let mut running = scene.into_execution().unwrap();

    let connection = running
        .scene_mut()
        .connect(
            &start,
            &end,
            (1.0, 0.0),
            (-1.0, 0.25),
            ConnectionKind::Arrow,
        )
        .unwrap();
    let store = std::rc::Rc::clone(running.scene().integration_store());
    let tip = {
        let store = store.borrow();
        let graph = store
            .semantic_graph_declaration(connection.node_id())
            .unwrap()
            .unwrap();
        let binding = graph.edges().next().unwrap().1;
        let noon_core::SemanticGraphEdgeDependency::Arrow { end_tip, .. } = binding.dependency()
        else {
            panic!("connection did not use a shared Arrow");
        };
        end_tip
    };
    running
        .scene_mut()
        .add_many(&[(&connection).into()])
        .unwrap();
    let check_tip = |running: &crate::SceneExecution, x: f32, y: f32| {
        let store = store.borrow();
        let observed = running
            .session()
            .effective_semantic_object(&store, tip)
            .unwrap();
        let Some(GeometryRef::VectorPath(path)) = observed.render_geometry else {
            panic!("expected the retained Arrow tip basis");
        };
        let PathCommand::MoveTo { to: apex } = path.commands()[0] else {
            panic!("Arrow tip basis must start at its apex");
        };
        let point = observed.render_transform.unwrap().transform_point(apex);
        assert!(
            (point.x - x).abs() < 1e-6 && (point.y - y).abs() < 1e-6,
            "{point:?}"
        );
    };
    check_tip(&running, 2.0, 0.25);

    running.scene_mut().set_scale(&end, 0.5, 1.5).unwrap();
    running
        .scene_mut()
        .set_rotation(&end, std::f64::consts::FRAC_PI_2)
        .unwrap();
    check_tip(&running, 2.625, -0.5);

    let scene = running.scene_mut();
    let target = scene.target_editor(&end).unwrap();
    scene.set_scale(&target, 1.2, 1.0).unwrap();
    scene.set_rotation(&target, 0.0).unwrap();
    scene.set_translation(&target, 3.5, 0.0).unwrap();
    let options = crate::AnimationOptions::new()
        .run_time(1.0)
        .rate_func(crate::RateFunction::Linear);
    let mut live = running.live();
    let segment = live
        .declare_and_activate_composition(
            &crate::AnimationCompositionRequest::TransformTo(
                crate::TransformToRequest::point_correspondence(&end, &target, options),
            ),
            crate::AnimationOptions::new(),
        )
        .unwrap();
    live.advance_segment_to(segment, 0.5).unwrap();
    let store_ref = store.borrow();
    let endpoint = running
        .session()
        .effective_semantic_object(&store_ref, end.node_id())
        .unwrap();
    assert!(
        endpoint.render_transform.is_some(),
        "this fixture must use the fixed render frame"
    );
    assert!((endpoint.morph - 0.5).abs() < 1e-6);
    drop(store_ref);
    check_tip(&running, (2.625 + 2.3) * 0.5, (-0.5 + 0.25) * 0.5);
}

#[test]
fn connection_pointer_anchor_inverts_the_effective_planar_pose() {
    use noon_core::Vec2;

    let mut scene = Scene::new();
    let shape = scene.rectangle(2.0, 1.0).unwrap();
    scene.set_translation(&shape, 3.0, -2.0).unwrap();
    scene.set_scale(&shape, 2.0, 3.0).unwrap();
    scene
        .set_rotation(&shape, std::f64::consts::FRAC_PI_2)
        .unwrap();
    scene.add(&shape).unwrap();
    let anchor = scene
        .connection_anchor_at(&shape, Vec2::new(1.5, 0.0))
        .unwrap();
    assert!((anchor - Vec2::new(1.0, 0.5)).length() < 1e-6);
    scene.set_scale(&shape, 0.0, 3.0).unwrap();
    assert!(scene
        .connection_anchor_at(&shape, Vec2::new(1.5, 0.0))
        .is_err());
}

#[test]
fn mounted_connection_keeps_endpoint_ownership_and_one_reversible_edit() {
    let mut scene = Scene::new();
    let left = scene.rectangle(2.0, 1.0).unwrap();
    let middle = scene.circle(0.75).unwrap();
    let right = scene.rectangle(2.0, 1.0).unwrap();
    scene.set_translation(&left, -3.0, 0.0).unwrap();
    scene.set_translation(&right, 3.0, 0.0).unwrap();
    scene
        .add_many(&[(&left).into(), (&middle).into(), (&right).into()])
        .unwrap();
    let original = scene.root_member_ids().unwrap();
    let mut execution = scene.into_execution().unwrap();

    let (connection, edit) = execution
        .scene_mut()
        .connect_mounted(
            &left,
            &right,
            (1.0, 0.25),
            (-1.0, -0.25),
            ConnectionKind::Arrow,
        )
        .unwrap();
    let root = execution.scene().root();
    let connection_id = connection.node_id();
    let followed = execution.scene().root_member_ids().unwrap();
    assert_eq!(followed, [&original[..], &[connection_id]].concat());
    let store = execution.scene().integration_store().clone();
    let (line, tip) = {
        let store = store.borrow();
        for id in &original {
            assert_eq!(store.node(*id).unwrap().parents(), [root]);
        }
        let graph = store
            .semantic_graph_declaration(connection_id)
            .unwrap()
            .unwrap();
        assert!(graph.has_external_vertices());
        let binding = graph.edges().next().unwrap().1;
        let noon_core::SemanticGraphEdgeDependency::Arrow { end_tip, .. } = binding.dependency()
        else {
            panic!("expected an Arrow tip");
        };
        (binding.line(), end_tip)
    };
    let line = Mobject::from_node(store.clone(), line).unwrap();
    let check_tip = |execution: &crate::SceneExecution, x: f32, y: f32| {
        let store = store.borrow();
        let observed = execution
            .session()
            .effective_semantic_object(&store, tip)
            .unwrap();
        let Some(noon_core::GeometryRef::VectorPath(path)) = observed.render_geometry else {
            panic!("expected the retained Arrow tip basis");
        };
        let noon_core::PathCommand::MoveTo { to: apex } = path.commands()[0] else {
            panic!("the tip path starts at its apex");
        };
        let point = observed.render_transform.unwrap().transform_point(apex);
        assert!(
            (point.x - x).abs() < 1e-6 && (point.y - y).abs() < 1e-6,
            "{point:?}"
        );
    };
    assert_eq!(
        execution
            .scene()
            .effective_line_endpoints(&line)
            .unwrap()
            .start,
        (-2.0, 0.25)
    );
    check_tip(&execution, 2.0, -0.25);

    let redo = edit.reverse(execution.scene_mut()).unwrap();
    assert_eq!(execution.scene().root_member_ids().unwrap(), original);
    let _undo = redo.reverse(execution.scene_mut()).unwrap();
    assert_eq!(execution.scene().root_member_ids().unwrap(), followed);
    check_tip(&execution, 2.0, -0.25);

    assert!(execution
        .scene_mut()
        .detach_root_member((&right).into())
        .is_err());
    assert_eq!(execution.scene().root_member_ids().unwrap(), followed);
    let anchor_edit = execution
        .scene_mut()
        .edit_connection_anchors(&connection, [(1.0, 0.25), (-0.5, 0.5)])
        .unwrap()
        .unwrap();
    check_tip(&execution, 2.5, 0.5);
    anchor_edit.reverse(execution.scene_mut()).unwrap();
    check_tip(&execution, 2.0, -0.25);

    execution
        .scene_mut()
        .add_planar_track(
            &right,
            crate::PlanarAnimation::Move {
                from: (3.0, 0.0),
                to: (4.0, 2.0),
            },
            noon_core::TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
        )
        .unwrap();
    assert_eq!(execution.begin_drawing_preview().unwrap(), Some(1.0));
    execution.seek_authoring_preview(1.0).unwrap();
    check_tip(&execution, 3.0, 1.75);
    execution.seek_authoring_preview(0.25).unwrap();
    check_tip(&execution, 2.25, 0.25);
    execution.show_authoring_layout().unwrap();
    check_tip(&execution, 2.0, -0.25);

    let (copy_id, copy_edit) = execution
        .scene_mut()
        .duplicate_root_member((&connection).into())
        .unwrap();
    assert_ne!(copy_id, connection_id);
    let retired = copy_edit.reverse(execution.scene_mut()).unwrap();
    assert_eq!(retired.detached_member(), Some(copy_id));
    let copy =
        MobjectFamily::from_node(execution.scene().integration_store().clone(), copy_id).unwrap();
    execution
        .scene_mut()
        .release_detached_member((&copy).into())
        .unwrap();
    assert_eq!(execution.scene().root_member_ids().unwrap(), followed);
    execution.scene_mut().clear().unwrap();
    assert!(execution.scene().root_member_ids().unwrap().is_empty());
}
