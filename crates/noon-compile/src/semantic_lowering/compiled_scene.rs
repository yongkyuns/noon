use std::collections::{BTreeMap, HashMap};

use noon_core::{
    GeometryRef, GeometryResource, GeometryResourceHandle, ObjectContentRef, Rect, SemanticNodeId,
    SemanticObjectContent, SemanticStore, StoredGeometry,
};

use crate::{
    CompiledGraphEdgeDependency, CompiledGraphEdgeKind, CompiledNumericTextDriver, CompiledObject,
    CompiledResourceError, CompiledResources, CompiledScene, DynamicProperties,
};

use super::{
    SemanticExecutionGraphEdgeKind, SemanticExecutionProjection, SemanticReactiveProjection,
};

/// Failure while materializing the object-value projection into compiled slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticCompiledSceneError {
    InvalidComposedSource(crate::CompiledComposedSourceError),
    TooManyObjects(usize),
    TooManyGraphDependencies(usize),
    InvalidPresentation {
        node: SemanticNodeId,
    },
    InvalidClickIndicate {
        node: SemanticNodeId,
    },
    UnsupportedSignalBindings {
        node: SemanticNodeId,
        count: usize,
    },
    InvalidAnalyticGeometry {
        node: SemanticNodeId,
    },
    UnsupportedGeometryResource {
        node: SemanticNodeId,
        resource: GeometryResourceHandle,
    },
    Resource {
        node: SemanticNodeId,
        error: CompiledResourceError,
    },
    UnknownNumericSignal {
        node: SemanticNodeId,
        signal: SemanticNodeId,
    },
}

impl std::fmt::Display for SemanticCompiledSceneError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidComposedSource(error) => error.fmt(formatter),
            Self::InvalidPresentation { node } => write!(
                formatter,
                "semantic object {}:{} contains a non-finite z-index",
                node.slot(),
                node.generation()
            ),
            Self::InvalidClickIndicate { node } => write!(
                formatter,
                "semantic object {}:{} requires a valid analytic click Indicate binding without signal drivers",
                node.slot(),
                node.generation()
            ),
            Self::TooManyObjects(count) => {
                write!(
                    formatter,
                    "semantic projection contains too many objects: {count}"
                )
            }
            Self::TooManyGraphDependencies(count) => write!(
                formatter,
                "semantic projection contains too many graph endpoint dependencies: {count}"
            ),
            Self::UnsupportedSignalBindings { node, count } => write!(
                formatter,
                "semantic object {}:{} carries {count} native-reactive signal binding(s) before compiled execution slots consume semantic bindings",
                node.slot(),
                node.generation()
            ),
            Self::InvalidAnalyticGeometry { node } => write!(
                formatter,
                "semantic object {}:{} contains non-finite analytic geometry",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedGeometryResource { node, resource } => write!(
                formatter,
                "semantic object {}:{} uses unresolved geometry resource {}@{}",
                node.slot(),
                node.generation(),
                resource.id.get(),
                resource.version
            ),
            Self::Resource { node, error } => write!(
                formatter,
                "semantic object {}:{} has invalid execution resources: {error}",
                node.slot(),
                node.generation()
            ),
            Self::UnknownNumericSignal { node, signal } => write!(
                formatter,
                "semantic numeric object {}:{} references unlowered scalar signal {}:{}",
                node.slot(),
                node.generation(),
                signal.slot(),
                signal.generation()
            ),
        }
    }
}

impl std::error::Error for SemanticCompiledSceneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Resource { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl CompiledScene {
    /// Materialize the already value-lowered semantic object projection into the
    /// existing stable compiled object representation.
    ///
    /// This standalone compatibility entry remains fail-closed when native-reactive
    /// bindings are present. Callers that need the complete semantic execution
    /// boundary must use `lower_semantic_execution`, which lowers those bindings
    /// through the native reactive graph before object materialization.
    pub fn from_semantic_projection(
        projection: &SemanticExecutionProjection,
    ) -> Result<Self, SemanticCompiledSceneError> {
        materialize_semantic_projection(projection, false, None, None)
    }

    /// Materialize object values after the canonical A1.6 entry point has
    /// successfully consumed every semantic signal binding into the native reactive
    /// projection. Kept crate-private so standalone callers cannot silently drop
    /// bindings by opting into this path directly.
    pub(crate) fn from_semantic_projection_after_reactive_lowering(
        projection: &SemanticExecutionProjection,
        store: &SemanticStore,
        reactive: &SemanticReactiveProjection,
    ) -> Result<Self, SemanticCompiledSceneError> {
        materialize_semantic_projection(projection, true, Some(store), Some(reactive))
    }
}

fn materialize_semantic_projection(
    projection: &SemanticExecutionProjection,
    reactive_bindings_lowered: bool,
    store: Option<&SemanticStore>,
    reactive: Option<&SemanticReactiveProjection>,
) -> Result<CompiledScene, SemanticCompiledSceneError> {
    let mut ordered = projection.objects().iter().collect::<Vec<_>>();
    // Root/family traversal already carries the authoritative same-z painter order.
    // Stable sorting applies z layers without restoring global creation order.
    for object in &ordered {
        if !object.presentation.z_index.is_finite() {
            return Err(SemanticCompiledSceneError::InvalidPresentation {
                node: object.semantic_id,
            });
        }
    }
    ordered.sort_by(|left, right| {
        matches!(left.content, super::SemanticExecutionContent::Composed(_))
            .cmp(&matches!(
                right.content,
                super::SemanticExecutionContent::Composed(_)
            ))
            .then_with(|| {
                left.presentation
                    .z_index
                    .partial_cmp(&right.presentation.z_index)
                    .unwrap()
            })
    });

    let count = ordered.len();
    if u32::try_from(count).is_err() {
        return Err(SemanticCompiledSceneError::TooManyObjects(count));
    }

    let mut objects = Vec::with_capacity(count);
    let mut object_indices = BTreeMap::new();
    let mut resources = CompiledResources::default();
    let mut numeric_text_drivers = Vec::new();
    for clip in &projection.audio_clips {
        let store = store.ok_or(SemanticCompiledSceneError::Resource {
            node: clip.clip(),
            error: CompiledResourceError::MissingAudio(clip.definition().resource()),
        })?;
        resources
            .capture_audio(store, clip.definition())
            .map_err(|error| SemanticCompiledSceneError::Resource {
                node: clip.clip(),
                error,
            })?;
    }
    let audio_end_time = projection
        .audio_clips
        .iter()
        .map(|clip| clip.definition().end_time())
        .reduce(f64::max);

    for (index, object) in ordered.into_iter().enumerate() {
        if !reactive_bindings_lowered && !object.signal_bindings.is_empty() {
            return Err(SemanticCompiledSceneError::UnsupportedSignalBindings {
                node: object.semantic_id,
                count: object.signal_bindings.len(),
            });
        }

        let object_index =
            u32::try_from(index).map_err(|_| SemanticCompiledSceneError::TooManyObjects(count))?;
        let (content, text_bounds) = match &object.content {
            super::SemanticExecutionContent::Object(content) => {
                lower_content(object.semantic_id, *content, store, &mut resources)?
            }
            super::SemanticExecutionContent::Composed(source) => {
                (ObjectContentRef::Composed(source.clone()), None)
            }
        };
        if (object.click_indicate.is_some() && !object.signal_bindings.is_empty())
            || crate::validate_click_indicate_binding(
                object.execution_id,
                crate::is_click_indicate_target(&content),
                object.click_indicate.as_deref(),
            )
            .is_err()
        {
            return Err(SemanticCompiledSceneError::InvalidClickIndicate {
                node: object.semantic_id,
            });
        }
        if let Some(paint) = object.fill_paint.as_deref() {
            if let Some(image) = paint.as_image() {
                let store = store.ok_or(SemanticCompiledSceneError::Resource {
                    node: object.semantic_id,
                    error: CompiledResourceError::MissingImage(image.resource()),
                })?;
                resources
                    .capture_paint_from_arena(store.raster_image_resources(), paint)
                    .map_err(|error| SemanticCompiledSceneError::Resource {
                        node: object.semantic_id,
                        error,
                    })?;
            }
        }
        objects.push(CompiledObject {
            view_color_profile: object.view_color_profile,
            fill_paint: object.fill_paint.clone(),
            draw_enabled: object.presentation.draw_enabled,
            effects: object.effects.clone(),
            click_indicate: object.click_indicate.clone(),
            viewer_draggable: object.viewer_draggable,
            viewer_group: object.viewer_group,
            id: object.execution_id,
            content,
            text_bounds,
            base_transform: object.base_transform,
            spatial: object.spatial.clone().map(Box::new),
            base_style: object.base_style,
            base_z_index: object.presentation.z_index,
            dynamic: DynamicProperties::default(),
            live: true,
        });
        if let Some(number) = object.decimal_number.as_ref() {
            if let Some(binding) = number.binding() {
                let reactive =
                    reactive.ok_or(SemanticCompiledSceneError::UnknownNumericSignal {
                        node: object.semantic_id,
                        signal: binding.signal(),
                    })?;
                let signal = reactive.execution_signal_id(binding.signal()).ok_or(
                    SemanticCompiledSceneError::UnknownNumericSignal {
                        node: object.semantic_id,
                        signal: binding.signal(),
                    },
                )?;
                for (_, handle) in binding.token_resources() {
                    resources
                        .capture_text(store.expect("bound numeric lowering has store"), *handle)
                        .map_err(|error| SemanticCompiledSceneError::Resource {
                            node: object.semantic_id,
                            error,
                        })?;
                }
                numeric_text_drivers.push(CompiledNumericTextDriver {
                    signal,
                    object_index,
                    format: noon_core::DecimalFormat {
                        decimal_places: number.decimal_places(),
                        include_sign: number.include_sign(),
                        group_with_commas: number.group_with_commas(),
                        show_ellipsis: number.show_ellipsis(),
                        unit: number.unit().map(str::to_owned),
                    },
                    font_size: number.font_size(),
                    point_to_scene_scale: binding.point_to_scene_scale(),
                    anchor_left: store
                        .and_then(|store| {
                            store.text_resources().get(objects[index].content.text()?)
                        })
                        .expect("lowered numeric object has its authored text resource")
                        .bounds
                        .min
                        .x,
                    token_resources: binding.token_resources().to_vec().into(),
                });
            }
        }
        object_indices.insert(object.execution_id, object_index);
    }

    let painter_order = (0..objects.len() as u32).collect::<Vec<_>>();
    let family_order = projection
        .objects()
        .iter()
        .map(|object| object_indices[&object.execution_id])
        .collect::<Vec<_>>();
    let mut family_ranks = vec![None; objects.len()];
    for (rank, &index) in family_order.iter().enumerate() {
        family_ranks[index as usize] = Some(rank as u32);
    }

    let mut graph_edge_dependencies = Vec::with_capacity(projection.graph_edges().len());
    let mut graph_incident_dependencies = HashMap::<u32, Vec<u32>>::new();
    let mut graph_dirty_dependencies = HashMap::<u32, Vec<u32>>::new();
    let mut graph_authored_content = HashMap::<u32, ObjectContentRef>::new();
    for dependency in projection.graph_edges() {
        let dependency_index = u32::try_from(graph_edge_dependencies.len()).map_err(|_| {
            SemanticCompiledSceneError::TooManyGraphDependencies(projection.graph_edges().len())
        })?;
        let start_vertex_index = object_indices[&dependency.start_vertex];
        let end_vertex_index = object_indices[&dependency.end_vertex];
        let line_index = object_indices[&dependency.line];
        let kind = match dependency.kind {
            SemanticExecutionGraphEdgeKind::Line => CompiledGraphEdgeKind::Line,
            SemanticExecutionGraphEdgeKind::AnchoredLine(anchors) => {
                CompiledGraphEdgeKind::AnchoredLine(anchors)
            }
            SemanticExecutionGraphEdgeKind::Arrow {
                end_tip,
                start_tip,
                policy,
            } => CompiledGraphEdgeKind::Arrow {
                end_tip_index: object_indices[&end_tip],
                start_tip_index: start_tip.map(|tip| object_indices[&tip]),
                policy,
            },
        };
        graph_authored_content
            .entry(line_index)
            .or_insert_with(|| objects[line_index as usize].content.clone());
        objects[line_index as usize].content = crate::graph_line_execution_content();
        if let CompiledGraphEdgeKind::Arrow {
            end_tip_index,
            start_tip_index,
            ..
        } = kind
        {
            graph_authored_content
                .entry(end_tip_index)
                .or_insert_with(|| objects[end_tip_index as usize].content.clone());
            objects[end_tip_index as usize].content = crate::graph_tip_execution_content();
            if let Some(start_tip_index) = start_tip_index {
                graph_authored_content
                    .entry(start_tip_index)
                    .or_insert_with(|| objects[start_tip_index as usize].content.clone());
                objects[start_tip_index as usize].content = crate::graph_tip_execution_content();
            }
        }
        graph_edge_dependencies.push(CompiledGraphEdgeDependency::new(
            dependency.owner,
            dependency.edge,
            start_vertex_index,
            end_vertex_index,
            line_index,
            kind,
        ));
        graph_incident_dependencies
            .entry(start_vertex_index)
            .or_default()
            .push(dependency_index);
        graph_dirty_dependencies
            .entry(start_vertex_index)
            .or_default()
            .push(dependency_index);
        if end_vertex_index != start_vertex_index {
            graph_incident_dependencies
                .entry(end_vertex_index)
                .or_default()
                .push(dependency_index);
            graph_dirty_dependencies
                .entry(end_vertex_index)
                .or_default()
                .push(dependency_index);
        }
        for owned_row in std::iter::once(line_index).chain(match kind {
            CompiledGraphEdgeKind::Line | CompiledGraphEdgeKind::AnchoredLine(_) => {
                [None, None].into_iter().flatten()
            }
            CompiledGraphEdgeKind::Arrow {
                end_tip_index,
                start_tip_index,
                ..
            } => [Some(end_tip_index), start_tip_index].into_iter().flatten(),
        }) {
            graph_dirty_dependencies
                .entry(owned_row)
                .or_default()
                .push(dependency_index);
        }
    }

    let graph_dependency_indices = projection
        .graph_edges()
        .iter()
        .enumerate()
        .map(|(index, dependency)| ((dependency.owner, dependency.edge), index as u32))
        .collect();
    let graph_owner_dependencies = graph_edge_dependencies.iter().enumerate().fold(
        HashMap::<_, Vec<_>>::new(),
        |mut owners, (index, dependency)| {
            owners
                .entry(dependency.owner())
                .or_default()
                .push(index as u32);
            owners
        },
    );

    let mut compiled = CompiledScene {
        audio_clips: projection.audio_clips.clone(),
        audio_end_time,
        family_order,
        family_ranks,
        live_object_count: objects.len(),
        viewer_groups: CompiledScene::index_viewer_groups(&objects),
        viewer_drag_target_count: objects
            .iter()
            .filter(|object| object.viewer_draggable)
            .count(),
        click_indicate_count: objects
            .iter()
            .filter(|object| object.click_indicate.is_some())
            .count(),
        painter_ranks: painter_order.iter().copied().map(Some).collect(),
        painter_order,
        objects,
        tracks: BTreeMap::new(),
        track_count: 0,
        object_indices,
        retired_object_indices: BTreeMap::new(),
        inset_2d_views: projection.inset_2d_views.clone(),
        composed_dependencies: Default::default(),
        track_locators: BTreeMap::new(),
        family_animation_plans: Vec::new(),
        family_animations: Vec::new(),
        graph_edge_dependencies,
        graph_dependency_indices,
        free_graph_dependency_indices: Vec::new(),
        graph_owner_dependencies,
        graph_incident_dependencies,
        graph_dirty_dependencies,
        graph_authored_content,
        numeric_text_drivers,
        spatial_anchor_groups: Vec::new(),
        spatial_anchor_group_indices: HashMap::new(),
        spatial_anchor_row_groups: HashMap::new(),
        spatial_anchor_bounds_row_groups: HashMap::new(),
        spatial_anchor_local_bounds: HashMap::new(),
        cairo_path_control_points: HashMap::new(),
        cairo_path_points_by_resource: Default::default(),
        resources,
    };
    compiled.rebuild_spatial_anchor_groups();
    compiled
        .rebuild_composed_dependencies()
        .map_err(SemanticCompiledSceneError::InvalidComposedSource)?;
    if let Some(store) = store {
        let anchors = compiled.spatial_anchor_families();
        for anchor in anchors {
            let members = store
                .ordered_leaf_nodes(anchor)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|node| {
                    let execution_id = super::membership::semantic_execution_object_id(node);
                    compiled.object_index(execution_id)
                })
                .collect::<Vec<_>>();
            compiled.set_spatial_anchor_group_bounds_members(anchor, &members);
        }
    }
    Ok(compiled)
}

pub(super) fn lower_content(
    node: SemanticNodeId,
    content: SemanticObjectContent,
    store: Option<&SemanticStore>,
    resources: &mut CompiledResources,
) -> Result<(ObjectContentRef, Option<Rect>), SemanticCompiledSceneError> {
    match content {
        SemanticObjectContent::Geometry(content) => {
            if let (StoredGeometry::Resource(handle), Some(store)) = (content, store) {
                if matches!(
                    store.geometry_resources().get(handle),
                    Some(GeometryResource::Mesh(_))
                ) {
                    resources
                        .capture_geometry_from_arena(store.geometry_resources(), handle)
                        .map_err(|error| SemanticCompiledSceneError::Resource { node, error })?;
                    return Ok((
                        ObjectContentRef::Geometry(GeometryRef::External(handle.id)),
                        None,
                    ));
                }
            }
            lower_semantic_geometry_value(content, store)
                .map(|geometry| (ObjectContentRef::Geometry(geometry), None))
                .map_err(|error| match error {
                    SemanticGeometryValueError::InvalidAnalyticGeometry => {
                        SemanticCompiledSceneError::InvalidAnalyticGeometry { node }
                    }
                    SemanticGeometryValueError::UnsupportedGeometryResource(resource) => {
                        SemanticCompiledSceneError::UnsupportedGeometryResource { node, resource }
                    }
                })
        }
        SemanticObjectContent::Image(image) => {
            let store = store.ok_or(SemanticCompiledSceneError::Resource {
                node,
                error: CompiledResourceError::MissingImage(image.resource()),
            })?;
            let content = resources
                .capture_image(store, image)
                .map_err(|error| SemanticCompiledSceneError::Resource { node, error })?;
            Ok((ObjectContentRef::Image(content), None))
        }
        SemanticObjectContent::Text(text) => {
            let store = store.ok_or(SemanticCompiledSceneError::Resource {
                node,
                error: CompiledResourceError::MissingText(text),
            })?;
            let bounds = resources
                .capture_text(store, text)
                .map_err(|error| SemanticCompiledSceneError::Resource { node, error })?;
            Ok((ObjectContentRef::Text(text), Some(bounds)))
        }
    }
}

/// Geometry content lowering usable while a transaction-local object has no final ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticGeometryValueError {
    InvalidAnalyticGeometry,
    UnsupportedGeometryResource(GeometryResourceHandle),
}

impl std::fmt::Display for SemanticGeometryValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidAnalyticGeometry => formatter.write_str("non-finite analytic geometry"),
            Self::UnsupportedGeometryResource(resource) => write!(
                formatter,
                "unresolved geometry resource {}@{}",
                resource.id.get(),
                resource.version
            ),
        }
    }
}

impl std::error::Error for SemanticGeometryValueError {}

pub(crate) fn lower_semantic_geometry_value(
    geometry: StoredGeometry,
    store: Option<&SemanticStore>,
) -> Result<GeometryRef, SemanticGeometryValueError> {
    match geometry {
        StoredGeometry::Circle { radius } => radius
            .is_finite()
            .then(|| GeometryRef::circle(radius))
            .ok_or(SemanticGeometryValueError::InvalidAnalyticGeometry),
        StoredGeometry::Rectangle { size } => (size.x.is_finite() && size.y.is_finite())
            .then_some(GeometryRef::Rectangle { size })
            .ok_or(SemanticGeometryValueError::InvalidAnalyticGeometry),
        StoredGeometry::Line { start, end } => {
            (start.x.is_finite() && start.y.is_finite() && end.x.is_finite() && end.y.is_finite())
                .then(|| GeometryRef::line(start, end))
                .ok_or(SemanticGeometryValueError::InvalidAnalyticGeometry)
        }
        StoredGeometry::Resource(resource) => {
            match store.and_then(|store| store.geometry_resources().get(resource)) {
                Some(GeometryResource::VectorPath(path)) => {
                    Ok(GeometryRef::VectorPath(path.clone()))
                }
                Some(GeometryResource::Mesh(_)) => Ok(GeometryRef::External(resource.id)),
                None => Err(SemanticGeometryValueError::UnsupportedGeometryResource(
                    resource,
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use noon_core::{
        Color, GeometryId, SemanticObjectProperty, SemanticObjectState, SemanticPaint,
        SemanticStore, SemanticVec3, TextResourceHandle, TextResourceId, Vec2,
    };

    use super::*;
    use crate::SemanticExecutionIndex;

    #[test]
    fn canonical_lowering_resolves_only_the_owning_stores_path() {
        use noon_core::VectorPath;
        let mut store = SemanticStore::new();
        let path = VectorPath::new().move_to(Vec2::ZERO).line_to(Vec2::ONE);
        let resource = store.insert_geometry_path(path.clone()).unwrap();
        let node = store
            .insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(resource)));
        store.attach_to_scene(node).unwrap();
        let mut index = SemanticExecutionIndex::new();
        let lowered = crate::lower_semantic_execution(&store, &mut index).unwrap();
        let Some(GeometryRef::VectorPath(lowered_path)) =
            lowered.compiled().objects()[0].geometry()
        else {
            panic!("qualified path lowers to an immutable shared path");
        };
        let Some(GeometryResource::VectorPath(stored_path)) =
            store.geometry_resources().get(resource)
        else {
            panic!("owning store retains the path resource");
        };
        assert!(std::sync::Arc::ptr_eq(lowered_path, stored_path));
        assert_eq!(
            lowered.compiled().objects()[0].geometry(),
            Some(&GeometryRef::path(path))
        );
        let mut foreign = SemanticStore::new();
        foreign.insert_geometry_path(VectorPath::new()).unwrap();
        let node = foreign
            .insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(resource)));
        foreign.attach_to_scene(node).unwrap();
        assert!(
            crate::lower_semantic_execution(&foreign, &mut SemanticExecutionIndex::new()).is_err()
        );
    }

    fn circle(radius: f32) -> SemanticObjectState {
        SemanticObjectState::new(StoredGeometry::Circle { radius })
    }

    #[test]
    fn analytic_projection_materializes_values_and_semantic_painter_order() {
        let mut store = SemanticStore::new();

        let mut first_state = circle(1.0);
        first_state.set_z_index(5);
        first_state.transform.translation = SemanticVec3::new(2.0, 3.0, 4.0);
        first_state.style.fill = Some(SemanticPaint::Solid(Color::rgba(0.2, 0.3, 0.4, 0.5)));
        let first = store.insert_semantic_object(first_state);

        let mut second_state = circle(2.0);
        second_state.set_z_index(-1);
        let second = store.insert_semantic_object(second_state);

        let mut third_state = circle(3.0);
        third_state.set_z_index(5);
        let third = store.insert_semantic_object(third_state);

        let family = store.insert_family();
        for member in [third, first, second] {
            store.add_member(family, member).unwrap();
        }
        store.attach_to_scene(family).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let projection = index.lower_scene(&store).unwrap();
        assert_eq!(
            projection
                .objects()
                .iter()
                .map(|object| object.semantic_id)
                .collect::<Vec<_>>(),
            vec![third, first, second]
        );

        let compiled = CompiledScene::from_semantic_projection(&projection).unwrap();
        assert_eq!(
            compiled
                .objects()
                .iter()
                .map(|object| object.id)
                .collect::<Vec<_>>(),
            vec![
                index.execution_object_id(second).unwrap(),
                index.execution_object_id(third).unwrap(),
                index.execution_object_id(first).unwrap(),
            ]
        );
        assert_eq!(compiled.objects()[2].base_transform.translation.x, 2.0);
        assert_eq!(compiled.objects()[2].base_transform.translation.y, 3.0);
        assert_eq!(compiled.objects()[2].base_style.fill.unwrap().alpha, 0.5);
        assert!(compiled.tracks().is_empty());
    }

    #[test]
    fn non_finite_analytic_geometry_is_rejected_before_compiled_scene_creation() {
        let cases = [
            StoredGeometry::Circle { radius: f32::NAN },
            StoredGeometry::Rectangle {
                size: Vec2::new(f32::INFINITY, 1.0),
            },
            StoredGeometry::Line {
                start: Vec2::new(0.0, f32::NEG_INFINITY),
                end: Vec2::ZERO,
            },
        ];

        for geometry in cases {
            let mut store = SemanticStore::new();
            let node = store.insert_semantic_object(SemanticObjectState::new(geometry));
            store.attach_to_scene(node).unwrap();

            let mut index = SemanticExecutionIndex::new();
            let projection = index.lower_scene(&store).unwrap();
            assert_eq!(
                CompiledScene::from_semantic_projection(&projection).unwrap_err(),
                SemanticCompiledSceneError::InvalidAnalyticGeometry { node }
            );
        }
    }

    #[test]
    fn native_reactive_bindings_are_not_silently_dropped() {
        let mut store = SemanticStore::new();
        let signal = store.insert_semantic_input_signal(0.4_f64).unwrap();
        let node = store.insert_semantic_object(circle(1.0));
        store.attach_to_scene(node).unwrap();
        store
            .bind_semantic_signal(signal, node, SemanticObjectProperty::ObjectOpacity)
            .unwrap();

        let mut index = SemanticExecutionIndex::new();
        let projection = index.lower_scene(&store).unwrap();
        assert_eq!(
            CompiledScene::from_semantic_projection(&projection).unwrap_err(),
            SemanticCompiledSceneError::UnsupportedSignalBindings { node, count: 1 }
        );
    }

    #[test]
    fn versioned_geometry_resource_is_not_degraded_to_an_unversioned_key() {
        let mut store = SemanticStore::new();
        let resource = GeometryResourceHandle {
            arena: 0,
            id: GeometryId::new(7),
            version: 3,
        };
        let node = store
            .insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(resource)));
        store.attach_to_scene(node).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let projection = index.lower_scene(&store).unwrap();
        assert_eq!(
            CompiledScene::from_semantic_projection(&projection).unwrap_err(),
            SemanticCompiledSceneError::UnsupportedGeometryResource { node, resource }
        );
    }

    #[test]
    fn standalone_projection_rejects_text_without_its_owning_resource_scope() {
        let mut store = SemanticStore::new();
        let text = TextResourceHandle {
            arena: 0,
            id: TextResourceId::new(11),
            version: 4,
        };
        let node = store.insert_semantic_object(SemanticObjectState::new(text));
        store.attach_to_scene(node).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let projection = index.lower_scene(&store).unwrap();
        assert_eq!(
            CompiledScene::from_semantic_projection(&projection),
            Err(SemanticCompiledSceneError::Resource {
                node,
                error: CompiledResourceError::MissingText(text),
            })
        );
    }
}
