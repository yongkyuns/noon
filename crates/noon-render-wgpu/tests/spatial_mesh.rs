use noon_compile::{
    lower_semantic_execution, lower_semantic_execution_root,
    lower_semantic_execution_root_with_animation_root, ExecutionPatch, SemanticExecutionIndex,
};
use noon_core::{
    AnimationOptions, Color, CompositionTimeMap, MeshResource, Property, RateFunction,
    SemanticAnimationCompositionKind, SemanticMutationTransaction, SemanticObjectRole,
    SemanticObjectState, SemanticObjectTrackProperty, SemanticObjectTrackValues, SemanticPaint,
    SemanticProjection3D, SemanticRotation3D, SemanticSpatialMaterial, SemanticStore,
    SemanticStyle, SemanticTransform, SemanticVec3, SemanticWorldTransform3D, StoredGeometry,
    TrackDefinition, TrackId, TrackTiming, TrackValues, WorldTransformTrackEndpoint,
};
use noon_render_wgpu::text::TextDeviceMetrics;
use noon_render_wgpu::{
    Camera2D, FramePreparer, GpuRenderer, RetainedFramePreparer, SpatialPrepareError,
};
use noon_runtime::SceneInstance;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
}

impl Target {
    fn new(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spatial mesh qualification target"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spatial mesh readback"),
            size: u64::from(WIDTH * HEIGHT * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            texture,
            view,
            readback,
        }
    }

    fn read(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
    ) -> Vec<u8> {
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
                    rows_per_image: Some(HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap();
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let bytes = self.readback.slice(..).get_mapped_range().unwrap().to_vec();
        self.readback.unmap();
        bytes
    }
}

fn mesh() -> MeshResource {
    MeshResource::new(
        vec![
            SemanticVec3::new(-1.0, -1.0, 0.0),
            SemanticVec3::new(1.0, -1.0, 0.0),
            SemanticVec3::new(0.0, 1.0, 0.0),
        ],
        None,
        vec![0, 1, 2],
    )
    .unwrap()
}

fn projection(kind: bool) -> SemanticProjection3D {
    if kind {
        SemanticProjection3D::Orthographic {
            height: 6.0,
            near: 0.1,
            far: 30.0,
        }
    } else {
        SemanticProjection3D::Perspective {
            vertical_fov_radians: 1.0,
            near: 0.1,
            far: 30.0,
        }
    }
}

fn opaque_style(color: Color) -> SemanticStyle {
    SemanticStyle {
        fill: Some(SemanticPaint::Solid(color)),
        fill_opacity: 1.0,
        stroke: None,
        stroke_opacity: 1.0,
        stroke_width: 0.0,
        object_opacity: 1.0,
        ..SemanticStyle::default()
    }
}

fn attach(store: &mut SemanticStore, state: SemanticObjectState) -> noon_core::SemanticNodeId {
    let node = store.insert_semantic_object(state);
    store.attach_semantic_object(node).unwrap();
    node
}

fn build_scene(
    with_overlay: bool,
    projection_kind: bool,
    huge_vertex: bool,
) -> (
    SceneInstance,
    SemanticExecutionIndex,
    noon_core::SemanticNodeId,
    noon_core::SemanticNodeId,
    noon_core::SemanticNodeId,
) {
    let mut store = SemanticStore::new();
    let payload = if huge_vertex {
        MeshResource::new(
            vec![
                SemanticVec3::new(f64::MAX, 0.0, 0.0),
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::new(0.0, 1.0, 0.0),
            ],
            None,
            vec![0, 1, 2],
        )
        .unwrap()
    } else {
        mesh()
    };
    let handle = store.insert_geometry_mesh(payload);

    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(projection(projection_kind)))
        .unwrap();
    camera.transform = SemanticTransform {
        translation: SemanticVec3::new(0.0, 0.0, 5.0),
        ..SemanticTransform::default()
    };
    let camera_id = attach(&mut store, camera);

    // The near red mesh is deliberately earlier in painter order than the far
    // blue mesh. Depth must decide the winner when the far mesh is drawn last.
    let mut near = SemanticObjectState::new(StoredGeometry::Resource(handle));
    near.style = opaque_style(Color::RED);
    near.transform.translation = SemanticVec3::new(0.0, 0.0, 1.0);
    near.set_z_index(-5.0);
    let near_id = attach(&mut store, near);

    let mut far = SemanticObjectState::new(StoredGeometry::Resource(handle));
    far.style = opaque_style(Color::BLUE);
    far.transform.translation = SemanticVec3::ZERO;
    far.set_z_index(5.0);
    let far_id = attach(&mut store, far);

    if with_overlay {
        let mut overlay = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.42 });
        overlay.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        overlay.style = opaque_style(Color::GREEN);
        attach(&mut store, overlay);
    }

    let mut index = SemanticExecutionIndex::new();
    let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
        .unwrap()
        .into_parts();
    let near_object = index.execution_object_id(near_id).unwrap();
    let camera_object = index.execution_object_id(camera_id).unwrap();
    let start_near = SemanticWorldTransform3D::new(
        SemanticVec3::new(0.0, 0.0, 1.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    let end_near = SemanticWorldTransform3D::new(
        SemanticVec3::new(0.0, 0.0, -1.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    let start_camera = SemanticWorldTransform3D::new(
        SemanticVec3::new(0.0, 0.0, 5.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    let end_camera = SemanticWorldTransform3D::new(
        SemanticVec3::new(0.25, 0.0, 5.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    for (id, object, from, to) in [
        (0, near_object, start_near, end_near),
        (1, camera_object, start_camera, end_camera),
    ] {
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(id),
                object,
                property: Property::WorldTransform,
                values: TrackValues::WorldTransform {
                    from: WorldTransformTrackEndpoint::from_world(from),
                    to: WorldTransformTrackEndpoint::from_world(to),
                },
                timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
    }
    (
        SceneInstance::new(compiled),
        index,
        near_id,
        camera_id,
        far_id,
    )
}

fn build_many_mesh_scene(count: usize) -> SceneInstance {
    let mut store = SemanticStore::new();
    let handle = store.insert_geometry_mesh(mesh());
    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(projection(true)))
        .unwrap();
    camera.transform.translation = SemanticVec3::new(0.0, 0.0, 5.0);
    attach(&mut store, camera);

    let mut animated_node = None;
    for index in 0..count {
        let mut object = SemanticObjectState::new(StoredGeometry::Resource(handle));
        object.style = opaque_style(Color::RED);
        let column = index % 30;
        let row = index / 30;
        object.transform.translation =
            SemanticVec3::new(column as f64 * 0.15 - 2.175, row as f64 * 0.15 - 1.425, 0.0);
        let node = attach(&mut store, object);
        if index == 0 {
            animated_node = Some(node);
        }
    }

    let mut index = SemanticExecutionIndex::new();
    let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
        .unwrap()
        .into_parts();
    let object = index
        .execution_object_id(animated_node.expect("non-empty mesh fixture"))
        .unwrap();
    let from = SemanticWorldTransform3D::new(
        SemanticVec3::new(-2.175, -1.425, 0.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    let to = SemanticWorldTransform3D::new(
        SemanticVec3::new(-2.075, -1.425, 0.0),
        noon_core::SemanticRotation3D::IDENTITY,
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap();
    compiled
        .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
            id: TrackId::new(0),
            object,
            property: Property::WorldTransform,
            values: TrackValues::WorldTransform {
                from: WorldTransformTrackEndpoint::from_world(from),
                to: WorldTransformTrackEndpoint::from_world(to),
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        }))
        .unwrap();
    SceneInstance::new(compiled)
}

fn build_lighting_scene(
    material: SemanticSpatialMaterial,
    light_count: usize,
    animate_light: bool,
) -> SceneInstance {
    build_lighting_scene_with_normal(
        material,
        light_count,
        animate_light,
        SemanticVec3::new(0.0, 0.0, 1.0),
        Color::BLACK,
    )
}

fn build_lighting_scene_with_normal(
    material: SemanticSpatialMaterial,
    light_count: usize,
    animate_light: bool,
    normal: SemanticVec3,
    surface_color: Color,
) -> SceneInstance {
    build_lighting_scene_with_normals(
        material,
        light_count,
        animate_light,
        vec![normal; 3],
        surface_color,
    )
}

fn build_lighting_scene_with_normals(
    material: SemanticSpatialMaterial,
    light_count: usize,
    animate_light: bool,
    normals: Vec<SemanticVec3>,
    surface_color: Color,
) -> SceneInstance {
    let mut store = SemanticStore::new();
    let root = store.insert_family();
    let payload = MeshResource::new(
        vec![
            SemanticVec3::new(-1.0, -1.0, 0.0),
            SemanticVec3::new(1.0, -1.0, 0.0),
            SemanticVec3::new(0.0, 1.0, 0.0),
        ],
        Some(normals),
        vec![0, 1, 2],
    )
    .unwrap();
    let handle = store.insert_geometry_mesh(payload);

    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(SemanticProjection3D::Orthographic {
            height: 4.0,
            near: 0.1,
            far: 30.0,
        }))
        .unwrap();
    camera.transform.translation.z = 5.0;
    let camera_id = attach(&mut store, camera);
    store.add_semantic_family_member(root, camera_id).unwrap();

    let mut surface = SemanticObjectState::new(StoredGeometry::Resource(handle));
    surface.style = opaque_style(surface_color);
    surface.set_spatial_material(material);
    let surface_id = store.insert_semantic_object(surface);
    store.add_semantic_family_member(root, surface_id).unwrap();

    let mut light_id = None;
    for i in 0..light_count {
        let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        light.set_role(SemanticObjectRole::PointLight3D);
        light.transform.translation.z = 2.0;
        light.style = opaque_style(if i == 0 {
            Color::rgba(1., 0., 0., 1.)
        } else {
            Color::rgba(0., 1., 0., 1.)
        });
        let id = store.insert_semantic_object(light);
        store.add_semantic_family_member(root, id).unwrap();
        light_id.get_or_insert(id);
    }

    let mut index = SemanticExecutionIndex::new();
    if animate_light {
        let light_id = light_id.expect("animated light fixture includes its point light");
        let world_pose = |x| {
            SemanticWorldTransform3D::new(
                SemanticVec3::new(x, 0.0, 2.0),
                noon_core::SemanticRotation3D::IDENTITY,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap()
        };
        let mut transaction = SemanticMutationTransaction::new();
        let track = transaction.create_object_property_track(
            light_id,
            SemanticObjectTrackProperty::WorldTransform,
            SemanticObjectTrackValues::WorldTransform {
                from: world_pose(0.0),
                to: world_pose(2.0),
            },
            TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            CompositionTimeMap::identity(),
        );
        let animation_root = transaction.create_animation_composition(
            SemanticAnimationCompositionKind::Parallel,
            [track],
            AnimationOptions::new(),
        );
        let committed = transaction.apply(&mut store).unwrap();
        let animation_root = committed.resolve(animation_root).unwrap();
        SceneInstance::from_semantic_execution(
            lower_semantic_execution_root_with_animation_root(
                &store,
                root,
                &mut index,
                animation_root,
            )
            .unwrap(),
        )
    } else {
        SceneInstance::from_semantic_execution(
            lower_semantic_execution_root(&store, root, &mut index).unwrap(),
        )
    }
}

fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut GpuRenderer,
    frame_preparer: &mut FramePreparer,
    scene: &mut SceneInstance,
    target: &Target,
) -> Result<(noon_render_wgpu::SpatialUploadStats, Vec<u8>), SpatialPrepareError> {
    render_with_query(device, queue, renderer, frame_preparer, scene, target, None)
}

fn render_with_query(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut GpuRenderer,
    frame_preparer: &mut FramePreparer,
    scene: &mut SceneInstance,
    target: &Target,
    query: Option<&wgpu::QuerySet>,
) -> Result<(noon_render_wgpu::SpatialUploadStats, Vec<u8>), SpatialPrepareError> {
    let publication = scene.take_renderer_publication();
    let stats = renderer.prepare_spatial(device, queue, &publication)?;
    let retry = renderer.prepare_spatial(device, queue, &publication)?;
    assert_eq!(
        retry.bytes_uploaded(),
        0,
        "same publication retry is idempotent"
    );
    assert_eq!(retry.rows_visited, 0);
    let prepared = frame_preparer
        .prepare_incremental(publication.frame(), publication.changes())
        .unwrap();
    renderer.upload(device, queue, &prepared);
    let mut encoder = device.create_command_encoder(&Default::default());
    if let Some(query) = query {
        renderer.encode_profiled(
            &mut encoder,
            &target.view,
            &prepared,
            wgpu::Color::BLACK,
            query,
        );
    } else {
        renderer.encode(&mut encoder, &target.view, &prepared, wgpu::Color::BLACK);
    }
    let pixels = target.read(device, queue, encoder);
    if let Some(query) = query {
        // Metal can resolve counter memory before pass samples become visible.
        // The pixel read already waits for this render; resolve afterward so
        // this assertion tests the renderer's writes, not resolution ordering.
        let mut encoder = device.create_command_encoder(&Default::default());
        let resolved = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spatial timestamp validation"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        encoder.resolve_query_set(query, 0..2, &resolved, 0);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spatial timestamp readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&resolved, 0, &readback, 0, 16);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                sender.send(result).unwrap()
            });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let bytes = readback.slice(..).get_mapped_range().unwrap();
        let begin = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let end = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        assert!(
            end > begin,
            "both spatial/mixed GPU timestamps must be written: {begin}..{end}, time={}, planar batches={}",
            prepared.time, prepared.ordered_render_batches().count()
        );
        drop(bytes);
        readback.unmap();
    }
    Ok((stats, pixels))
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let start = ((y * WIDTH + x) * 4) as usize;
    bytes[start..start + 4].try_into().unwrap()
}

fn cairo_surface_scene(shared_unlit: bool) -> SceneInstance {
    let mut store = SemanticStore::new();
    let payload = MeshResource::new(
        vec![
            SemanticVec3::new(-1., -1., 0.),
            SemanticVec3::new(1., -1., 0.),
            SemanticVec3::new(1., 1., 0.),
            SemanticVec3::new(-1., 1., 0.),
        ],
        None,
        vec![0, 1, 3, 1, 2, 3],
    )
    .unwrap()
    .with_cairo_appearance(noon_core::CairoSurfaceAppearance {
        p0: SemanticVec3::new(-1., -1., 0.),
        p6: SemanticVec3::new(1., 1., 0.),
        span_p3_p0: SemanticVec3::new(2., 0., 0.),
        span_p12_p0: SemanticVec3::new(0., 2., 0.),
        span_p9_p6: SemanticVec3::new(-2., 0., 0.),
        span_p3_p6: SemanticVec3::new(0., -2., 0.),
        boundary_controls: None,
    })
    .unwrap();
    let handle = store.insert_geometry_mesh(payload);
    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0. });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(SemanticProjection3D::Orthographic {
            height: 4.,
            near: 0.1,
            far: 30.,
        }))
        .unwrap();
    camera.transform.translation.z = 5.;
    let camera_node = attach(&mut store, camera);
    let mut surface = SemanticObjectState::new(StoredGeometry::Resource(handle));
    surface.style = opaque_style(Color::rgba(0.8, 0.8, 0.8, 1.));
    surface.set_spatial_material(SemanticSpatialMaterial::CairoSurface);
    surface.set_surface_uv_cell(Some([0, 0]));
    if shared_unlit {
        surface.transform.scale = SemanticVec3::new(0.45, 0.45, 1.);
        surface.transform.translation.x = -0.75;
    }
    attach(&mut store, surface);
    if shared_unlit {
        let mut unlit = SemanticObjectState::new(StoredGeometry::Resource(handle));
        unlit.style = opaque_style(Color::rgba(0.8, 0.8, 0.8, 1.));
        unlit.transform.scale = SemanticVec3::new(0.45, 0.45, 1.);
        unlit.transform.translation.x = 0.75;
        attach(&mut store, unlit);
    }
    let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0. });
    light.set_role(SemanticObjectRole::PointLight3D);
    // Cairo's white scalar response deliberately ignores this red native light.
    light.style = opaque_style(Color::RED);
    light.transform.translation = SemanticVec3::new(-1., -1., 1.);
    let light_node = attach(&mut store, light);
    let mut index = SemanticExecutionIndex::new();
    let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
        .unwrap()
        .into_parts();
    let pose = |x| {
        SemanticWorldTransform3D::new(
            SemanticVec3::new(x, x, 1.),
            noon_core::SemanticRotation3D::IDENTITY,
            SemanticVec3::new(1., 1., 1.),
        )
        .unwrap()
    };
    compiled
        .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
            id: TrackId::new(0),
            object: index.execution_object_id(light_node).unwrap(),
            property: Property::WorldTransform,
            values: TrackValues::WorldTransform {
                from: WorldTransformTrackEndpoint::from_world(pose(-1.)),
                to: WorldTransformTrackEndpoint::from_world(pose(1.)),
            },
            timing: TrackTiming::new(0., 1., RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        }))
        .unwrap();
    let camera_pose = |x| {
        SemanticWorldTransform3D::new(
            SemanticVec3::new(x, 0., 5.),
            noon_core::SemanticRotation3D::IDENTITY,
            SemanticVec3::new(1., 1., 1.),
        )
        .unwrap()
    };
    compiled
        .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
            id: TrackId::new(1),
            object: index.execution_object_id(camera_node).unwrap(),
            property: Property::WorldTransform,
            values: TrackValues::WorldTransform {
                from: WorldTransformTrackEndpoint::from_world(camera_pose(0.)),
                to: WorldTransformTrackEndpoint::from_world(camera_pose(0.5)),
            },
            timing: TrackTiming::new(1., 1., RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        }))
        .unwrap();
    SceneInstance::new(compiled)
}

#[test]
fn cairo_surface_retains_projected_clamped_gradient_and_only_updates_light() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping Cairo Surface GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();
        let mut scene = cairo_surface_scene(false);
        let (initial, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(initial.resident_meshes, 1);
        // Authored vertices/triangles and one retained appearance uniform.
        // Ordinary mesh vertex/instance layouts stay intact.
        assert_eq!(initial.geometry_bytes, 4 * 24 + 6 * 4 + 384);
        // Independent analytic stops: clamp(.8 + .5) = 1; .8 + .5/27.
        // At the center their midpoint is .909259..., not clamp(1.059259...).
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        for channel in &center[..3] {
            assert!(
                (230..=234).contains(channel),
                "Cairo clamped-stop gradient: {center:?}"
            );
        }
        let first = pixel(&pixels, 40, 87);
        let last = pixel(&pixels, 87, 40);
        assert!(
            first[0] > last[0] + 25,
            "projected gradient follows p0 to p6: {first:?}, {last:?}"
        );
        scene.advance_to(1.).unwrap();
        let (moved, end_pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(moved.geometry_bytes, 0);
        assert_eq!(moved.instance_bytes, 0);
        assert_eq!(moved.camera_bytes, 0);
        assert_eq!(moved.light_bytes, 32);
        assert!(pixel(&end_pixels, 40, 87)[0] + 25 < pixel(&end_pixels, 87, 40)[0]);
        scene.advance_to(2.).unwrap();
        let (camera_moved, camera_pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(camera_moved.geometry_bytes, 0);
        assert_eq!(camera_moved.instance_bytes, 0);
        assert_eq!(camera_moved.camera_bytes, 64);
        assert_eq!(camera_moved.light_bytes, 0);
        assert_eq!(
            pixel(&camera_pixels, 48, 64),
            pixel(&end_pixels, 64, 64),
            "camera motion projects the same retained shading gradient"
        );
        scene.seek(0.).unwrap();
        let (rewound, replay) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(rewound.geometry_bytes, 0);
        assert_eq!(
            pixels, replay,
            "deterministic seek restores the endpoint gradient"
        );

        let mut shared = cairo_surface_scene(true);
        let mut shared_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        shared_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let (stats, pixels) = render(
            &device,
            &queue,
            &mut shared_renderer,
            &mut preparer,
            &mut shared,
            &target,
        )
        .unwrap();
        assert_eq!(
            stats.resident_meshes, 1,
            "different materials retain one shared topology"
        );
        assert_eq!(stats.resident_instances, 2);
        let unlit = pixel(&pixels, 88, 64);
        assert_eq!(
            unlit,
            [204, 204, 204, 255],
            "Cairo pipeline must not shade the Unlit instance"
        );
        assert_ne!(pixel(&pixels, 40, 64), unlit);
    });
}

fn cairo_path_scene() -> SceneInstance {
    let mut store = SemanticStore::new();
    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(SemanticProjection3D::Orthographic {
            height: 4.0,
            near: 0.1,
            far: 30.0,
        }))
        .unwrap();
    camera.transform.translation.z = 5.0;
    let camera_node = attach(&mut store, camera);
    let mut shaft = SemanticObjectState::new(StoredGeometry::Line {
        start: noon_core::Vec2::new(-1.0, 0.0),
        end: noon_core::Vec2::new(1.0, 0.0),
    });
    shaft.style = SemanticStyle {
        fill: None,
        stroke: Some(SemanticPaint::Solid(Color::rgba(0.4, 0.4, 0.4, 1.0))),
        stroke_width: 0.25,
        stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
        ..SemanticStyle::default()
    };
    shaft.transform = SemanticWorldTransform3D::new(
        SemanticVec3::ZERO,
        noon_core::SemanticRotation3D::from_axis_angle(
            SemanticVec3::new(1.0, 0.0, 0.0),
            std::f64::consts::FRAC_PI_2,
        )
        .unwrap(),
        SemanticVec3::new(1.0, 1.0, 1.0),
    )
    .unwrap()
    .into();
    shaft.set_spatial_material(SemanticSpatialMaterial::CairoPath);
    shaft
        .set_cairo_path_appearance(noon_core::SemanticCairoPathAppearance {
            sheen_factor: 0.2,
            gradient_direction: Some(SemanticVec3::new(1.0, 0.0, 0.0)),
        })
        .unwrap();
    attach(&mut store, shaft);
    let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    light.set_role(SemanticObjectRole::PointLight3D);
    light.style = opaque_style(Color::RED);
    light.transform.translation = SemanticVec3::new(-1.0, 1.0, 0.0);
    let light_node = attach(&mut store, light);
    let mut index = SemanticExecutionIndex::new();
    let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
        .unwrap()
        .into_parts();
    for (track, node, start, from, to) in [
        (
            0,
            light_node,
            0.0,
            SemanticVec3::new(-1.0, 1.0, 0.0),
            SemanticVec3::new(-1.0, -1.0, 0.0),
        ),
        (
            1,
            camera_node,
            1.0,
            SemanticVec3::new(0.0, 0.0, 5.0),
            SemanticVec3::new(0.5, 0.0, 5.0),
        ),
    ] {
        let pose = |translation| {
            SemanticWorldTransform3D::new(
                translation,
                noon_core::SemanticRotation3D::IDENTITY,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap()
        };
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(track),
                object: index.execution_object_id(node).unwrap(),
                property: Property::WorldTransform,
                values: TrackValues::WorldTransform {
                    from: WorldTransformTrackEndpoint::from_world(pose(from)),
                    to: WorldTransformTrackEndpoint::from_world(pose(to)),
                },
                timing: TrackTiming::new(start, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
    }
    SceneInstance::new(compiled)
}

#[test]
fn cairo_path_world_up_shading_and_sheen_reuse_geometry_across_light_camera_and_seek() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping Cairo path GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();
        let mut scene = cairo_path_scene();
        let (initial, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(initial.resident_instances, 1);
        assert!(initial.geometry_bytes > 0);
        // A single-curve Cairo path keeps world UP after the X rotation. Its
        // independently derived stops are .4 + .5 = .9 and clamp(.6 + .5) = 1.
        let center = pixel(&pixels, 64, 64);
        assert!(
            (241..=244).contains(&center[0]),
            "world-UP clamped sheen: {center:?}"
        );
        assert!(pixel(&pixels, 88, 64)[0] > pixel(&pixels, 40, 64)[0]);
        scene.advance_to(1.0).unwrap();
        let (moved, moved_pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(moved.geometry_bytes, 0);
        assert_eq!(moved.instance_bytes, 0);
        assert_eq!(moved.camera_bytes, 0);
        assert_eq!(moved.light_bytes, 32);
        // Negative illumination uses half of the signed cubic response:
        // -.25, giving .15/.35 stops and .25 at the center.
        let center = pixel(&moved_pixels, 64, 64);
        assert!(
            (62..=66).contains(&center[0]),
            "negative Cairo response: {center:?}"
        );
        scene.advance_to(2.0).unwrap();
        let (camera, camera_pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(camera.geometry_bytes, 0);
        assert_eq!(camera.instance_bytes, 0);
        assert_eq!(camera.camera_bytes, 64);
        assert_eq!(camera.light_bytes, 0);
        assert_eq!(pixel(&camera_pixels, 48, 64), pixel(&moved_pixels, 64, 64));
        scene.seek(0.0).unwrap();
        let (rewound, replay) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(rewound.geometry_bytes, 0);
        assert_eq!(pixels, replay);
    });
}

#[test]
fn world_path_create_fades_fill_smoothly_over_depth_and_repeats_on_seek() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping world path Create raster test: no adapter is available");
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();

        let mut store = SemanticStore::new();
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(projection(true)))
            .unwrap();
        camera.transform.translation.z = 5.0;
        attach(&mut store, camera);

        let rectangle = StoredGeometry::Rectangle {
            size: Vec2::new(2.0, 2.0),
        };
        let mut rear = SemanticObjectState::new(rectangle);
        rear.style = opaque_style(Color::from_hex(0xFF0000));
        rear.transform = SemanticWorldTransform3D {
            translation: SemanticVec3::new(0.0, 0.0, -1.0),
            ..SemanticWorldTransform3D::IDENTITY
        }
        .into();
        attach(&mut store, rear);

        let mut panel = SemanticObjectState::new(rectangle);
        panel.style = opaque_style(Color::from_hex(0x0000FF));
        panel.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
        panel.style.stroke_width = 0.04;
        panel.style.sketch_stroke = noon_core::SketchStroke::new(1.2, 7);
        panel.transform = SemanticWorldTransform3D {
            rotation: noon_core::SemanticRotation3D::from_axis_angle(
                SemanticVec3::new(1.0, 0.0, 0.0),
                0.3,
            )
            .unwrap(),
            ..SemanticWorldTransform3D::IDENTITY
        }
        .into();
        let panel = attach(&mut store, panel);
        let mut index = SemanticExecutionIndex::new();
        let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(0),
                object: index.execution_object_id(panel).unwrap(),
                property: Property::Reveal,
                values: TrackValues::Scalar { from: 0.0, to: 1.0 },
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let mut scene = SceneInstance::new(compiled);
        let mut draw = |scene: &mut SceneInstance| {
            render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                scene,
                &target,
            )
            .unwrap()
        };
        let mut midpoint = Vec::new();
        for (time, blue) in [(0.0, 0u8), (0.25, 40), (0.5, 128), (0.75, 215), (1.0, 255)] {
            scene.advance_to(time).unwrap();
            let (stats, pixels) = draw(&mut scene);
            let actual = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
            let expected = [255 - blue, 0, blue, 255];
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "t={time}: expected {expected:?}, got {actual:?}"
            );
            if time > 0.0 {
                assert_eq!(stats.geometry_bytes, 0);
            }
            if time == 0.5 {
                midpoint = pixels;
            }
        }
        scene.seek(0.5).unwrap();
        let (stats, replayed) = draw(&mut scene);
        assert_eq!(stats.geometry_bytes, 0);
        assert!(replayed == midpoint, "the midpoint changed after rewind");
    });
}

// A flood from the projected center must stay inside the closed ink.
fn outline_encloses_center(pixels: &[u8]) -> bool {
    let mut seen = vec![false; (WIDTH * HEIGHT) as usize];
    let mut stack = vec![(WIDTH / 2, HEIGHT / 2)];
    while let Some((x, y)) = stack.pop() {
        if pixel(pixels, x, y)[0] > 150 {
            continue;
        }
        let index = (y * WIDTH + x) as usize;
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        if x == 0 || x == WIDTH - 1 || y == 0 || y == HEIGHT - 1 {
            return false;
        }
        stack.extend([(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]);
    }
    true
}

#[test]
fn analytic_sketch_contours_reuse_geometry_when_the_camera_moves() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping analytic contour raster test: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        use SemanticSpatialMaterial::{
            ConeSilhouette, CylinderSilhouette, SphereSilhouette, TorusSilhouette,
        };
        let torus_outer = TorusSilhouette(noon_core::TorusContour::new(0.36, false).unwrap());
        let torus_inner = TorusSilhouette(noon_core::TorusContour::new(0.36, true).unwrap());
        for (material, orthographic, edge_x) in [
            (SphereSilhouette, false, 105),
            (SphereSilhouette, true, 85),
            (CylinderSilhouette, false, 123),
            (CylinderSilhouette, true, 85),
            (ConeSilhouette, false, 97),
            (ConeSilhouette, true, 85),
            (torus_outer, false, 113),
            (torus_outer, true, 93),
        ] {
            let mut store = SemanticStore::new();
            let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
            camera.set_role(SemanticObjectRole::Camera3D);
            let close_torus = material == torus_outer && !orthographic;
            let camera_projection = if close_torus {
                SemanticProjection3D::Perspective {
                    vertical_fov_radians: 2.0,
                    near: 0.1,
                    far: 30.0,
                }
            } else {
                projection(orthographic)
            };
            camera
                .set_camera_projection(Some(camera_projection))
                .unwrap();
            // The interpolated camera crosses a chord of the orbit. Leave
            // room for the cone throughout the sweep in this small viewport.
            let distance = if close_torus {
                2.5
            } else if matches!(material, ConeSilhouette | TorusSilhouette(_)) {
                4.5
            } else {
                3.0
            };
            let end_on = SemanticWorldTransform3D {
                translation: SemanticVec3::new(0.0, 0.0, distance),
                ..SemanticWorldTransform3D::IDENTITY
            };
            let axial_view = |angle| {
                let rotation =
                    SemanticRotation3D::from_axis_angle(SemanticVec3::new(1.0, 0.0, 0.0), angle)
                        .unwrap();
                SemanticWorldTransform3D {
                    rotation,
                    translation: rotation.rotate_vector(end_on.translation).unwrap(),
                    ..end_on
                }
            };
            let (start, end) = if material == ConeSilhouette {
                (
                    axial_view(std::f64::consts::FRAC_PI_2),
                    axial_view(std::f64::consts::PI),
                )
            } else if material == torus_outer {
                // The perspective camera starts inside the bounding sphere,
                // but the entire ring is visible in front of the camera.
                let mut start = end_on;
                if close_torus {
                    start.translation.z = 1.3;
                }
                (start, axial_view(std::f64::consts::FRAC_PI_2))
            } else {
                (
                    end_on,
                    SemanticWorldTransform3D {
                        translation: SemanticVec3::new(0.7, 0.0, 3.0),
                        ..end_on
                    },
                )
            };
            camera.transform = start.into();
            let camera_id = attach(&mut store, camera);
            let mesh = match material {
                SphereSilhouette => noon_geometry::sphere_mesh(1.0, [64, 32]),
                CylinderSilhouette => noon_geometry::cylinder_mesh(1.0, 2.0, 96),
                ConeSilhouette => noon_geometry::cone_mesh(1.0, 2.0, 96),
                TorusSilhouette(_) => noon_geometry::torus_mesh(1.0, 0.36, [128, 48]),
                _ => unreachable!(),
            }
            .unwrap();
            let mesh = store.insert_geometry_mesh(mesh);
            let mut fill = SemanticObjectState::new(StoredGeometry::Resource(mesh));
            if matches!(material, CylinderSilhouette | ConeSilhouette) {
                fill.transform.translation.z = -1.0;
            }
            fill.style = opaque_style(Color::from_hex(0x0000FF));
            attach(&mut store, fill);

            let circle =
                noon_geometry::canonical_outline_path(&noon_core::GeometryRef::circle(1.0))
                    .unwrap();
            let path = store.insert_geometry_path(circle).unwrap();
            for outline_material in [
                Some(material),
                (material == torus_outer).then_some(torus_inner),
            ]
            .into_iter()
            .flatten()
            {
                let mut outline = SemanticObjectState::new(StoredGeometry::Resource(path));
                outline.set_spatial_material(outline_material);
                outline.style.fill = None;
                outline.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
                outline.style.stroke_width = 0.14;
                outline.style.stroke_width_mode = noon_core::StrokeWidthMode::ScreenSpace;
                outline.style.sketch_stroke = noon_core::SketchStroke::new(0.7, 27);
                attach(&mut store, outline);
            }
            let mut index = SemanticExecutionIndex::new();
            let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
                .unwrap()
                .into_parts();
            compiled
                .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                    id: TrackId::new(0),
                    object: index.execution_object_id(camera_id).unwrap(),
                    property: Property::WorldTransform,
                    values: TrackValues::WorldTransform {
                        from: WorldTransformTrackEndpoint::from_world(start),
                        to: WorldTransformTrackEndpoint::from_world(end),
                    },
                    timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                    time_map: CompositionTimeMap::identity(),
                }))
                .unwrap();

            let mut scene = SceneInstance::new(compiled);
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            let mut preparer = FramePreparer::new();
            let mut draw = |scene: &mut SceneInstance| {
                render(
                    &device,
                    &queue,
                    &mut renderer,
                    &mut preparer,
                    scene,
                    &target,
                )
                .unwrap()
            };
            let (_, initial) = draw(&mut scene);
            if material == ConeSilhouette {
                // The +Z tip projects upward in the side-on camera.
                let tip_y = if orthographic { 43 } else { 38 };
                assert!(
                    (tip_y - 4..=tip_y + 4)
                        .any(|y| (60..=68).any(|x| pixel(&initial, x, y)[0] > 150)),
                    "side-on cone tip missing (orthographic={orthographic})"
                );
                assert!(
                    outline_encloses_center(&initial),
                    "side-on cone outline opened at a join (orthographic={orthographic})"
                );
            } else {
                // The tangent sphere projects at f/sqrt(d²-r²), the nearest
                // cylinder cap at f/(d - h/2). A face-on torus has a
                // projected outer radius close to f*(R + r)/d.
                assert!((edge_x - 2..=edge_x + 2).any(|x| pixel(&initial, x, 64)[0] > 150));
            }
            if material == torus_outer {
                let inner_x = if orthographic { 78 } else { 83 };
                assert_eq!(pixel(&initial, 64, 64), [0, 0, 0, 255]);
                assert!((inner_x - 2..=inner_x + 2).any(|x| pixel(&initial, x, 64)[0] > 150));
                assert!(outline_encloses_center(&initial));
            } else {
                assert!(pixel(&initial, 64, 64)[2] > 230);
            }
            if material == ConeSilhouette {
                scene.advance_to(0.3).unwrap();
                let (stats, intermediate) = draw(&mut scene);
                assert_eq!(stats.geometry_bytes, 0);
                assert!(
                    outline_encloses_center(&intermediate),
                    "tilted cone outline opened at a join (orthographic={orthographic})"
                );
            }
            scene.advance_to(1.0).unwrap();
            let (stats, moved) = draw(&mut scene);
            assert_eq!(
                (
                    stats.geometry_bytes,
                    stats.instance_bytes,
                    stats.camera_bytes
                ),
                (0, 0, 64)
            );
            if material == ConeSilhouette {
                assert!(
                    (edge_x - 2..=edge_x + 2).any(|x| pixel(&moved, x, 64)[0] > 150),
                    "base-on cone rim missing (orthographic={orthographic})"
                );
                assert_eq!(pixel(&moved, 64, 64), [0, 0, 255, 255]);
            } else if material == torus_outer {
                assert_eq!(pixel(&moved, 64, 64), [0, 0, 255, 255]);
                assert!(
                    outline_encloses_center(&moved),
                    "edge-on torus needs an unbroken outer contour"
                );
                assert!(
                    (58..=70).all(|x| pixel(&moved, x, 64)[0] < 40),
                    "inner ink persists after the hole closes"
                );
            } else {
                assert!(pixel(&moved, edge_x, 64)[0] < 40);
            }
            scene.seek(0.0).unwrap();
            assert_eq!(draw(&mut scene).1, initial);
        }
    });
}

#[test]
fn fixed_orientation_miter_preserves_frame_geometry_with_anisotropic_clip_scale() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping fixed-orientation stroke qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let mut store = SemanticStore::new();
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(projection(true)))
            .unwrap();
        camera.transform.translation.z = 5.0;
        attach(&mut store, camera);
        let handle = store
            .insert_geometry_path(
                noon_core::VectorPath::new()
                    .move_to(noon_core::Vec2::new(-1.0, -0.25))
                    .line_to(noon_core::Vec2::new(0.0, 0.25))
                    .line_to(noon_core::Vec2::new(1.0, -0.25)),
            )
            .unwrap();
        let mut path = SemanticObjectState::new(StoredGeometry::Resource(handle));
        path.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::WHITE)),
            stroke_width: 1.0,
            stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
            stroke_join: noon_core::StrokeJoin::Miter,
            stroke_cap: noon_core::StrokeCap::Butt,
            ..SemanticStyle::default()
        };
        path.set_spatial_composition_domain(
            noon_core::SemanticSpatialCompositionDomain::FixedOrientation,
        )
        .unwrap();
        attach(&mut store, path);
        let (compiled, _) = lower_semantic_execution(&store, &mut SemanticExecutionIndex::new())
            .unwrap()
            .into_parts();
        let mut runtime = SceneInstance::new(compiled);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        // Unequal logical scales expose an erroneous second aspect correction
        // of the world XY tangent. The retained miter must be constructed in
        // frame coordinates before those coordinates are projected to pixels.
        renderer.set_camera(
            &queue,
            Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(8.0, 2.0)).unwrap(),
        );
        let target = Target::new(&device);
        let mut preparer = FramePreparer::new();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|rgba| (1..255).contains(&rgba[0])),
            "a spatial-only path keeps fractional edge coverage without a planar path batch"
        );
        // The two incident unit directions have Y components +/-1/sqrt(5).
        // Their outer miter rises sqrt(5)/4 frame units above y=0.25.
        let top = (0..HEIGHT)
            .find(|&y| (60..68).any(|x| pixel(&pixels, x, y)[0] > 128))
            .expect("the miter must remain visible");
        let expected = ((1.0 - (0.25 + 5.0_f64.sqrt() / 4.0)) * HEIGHT as f64 / 2.0).floor() as u32;
        assert!(
            top.abs_diff(expected) <= 1,
            "frame-space miter top {top}, expected {expected}"
        );
        assert!(
            pixel(&pixels, WIDTH / 2, 14)[0] > 128,
            "the correct miter reaches the independently computed outer wedge"
        );
    });
}

#[test]
fn cairo_path_miter_keeps_acute_tip_while_ordinary_path_keeps_its_limit() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping Cairo miter qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        for cairo in [false, true] {
            let mut store = SemanticStore::new();
            let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
            camera.set_role(SemanticObjectRole::Camera3D);
            camera
                .set_camera_projection(Some(SemanticProjection3D::Orthographic {
                    height: 8.0,
                    near: 0.1,
                    far: 30.0,
                }))
                .unwrap();
            camera.transform.translation.z = 5.0;
            attach(&mut store, camera);
            let handle = store
                .insert_geometry_path(
                    noon_core::VectorPath::new()
                        .move_to(noon_core::Vec2::new(-0.5, -1.0))
                        .line_to(noon_core::Vec2::new(0.0, 1.5))
                        .line_to(noon_core::Vec2::new(0.5, -1.0)),
                )
                .unwrap();
            let mut path = SemanticObjectState::new(StoredGeometry::Resource(handle));
            path.style = SemanticStyle {
                fill: None,
                stroke: Some(SemanticPaint::Solid(Color::WHITE)),
                stroke_width: 0.5,
                stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
                stroke_join: noon_core::StrokeJoin::Miter,
                stroke_cap: noon_core::StrokeCap::Butt,
                ..SemanticStyle::default()
            };
            path.transform = SemanticWorldTransform3D::new(
                SemanticVec3::ZERO,
                noon_core::SemanticRotation3D::IDENTITY,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap()
            .into();
            if cairo {
                path.set_spatial_material(SemanticSpatialMaterial::CairoPath);
                path.set_cairo_path_appearance(noon_core::SemanticCairoPathAppearance {
                    sheen_factor: 0.0,
                    gradient_direction: None,
                })
                .unwrap();
                let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
                light.set_role(SemanticObjectRole::PointLight3D);
                light.transform.translation.z = 5.0;
                attach(&mut store, light);
            }
            attach(&mut store, path);
            let (compiled, _) =
                lower_semantic_execution(&store, &mut SemanticExecutionIndex::new())
                    .unwrap()
                    .into_parts();
            let mut runtime = SceneInstance::new(compiled);
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            renderer.set_camera(
                &queue,
                Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(8.0, 8.0)).unwrap(),
            );
            let (_, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut FramePreparer::new(),
                &mut runtime,
                &target,
            )
            .unwrap();
            // The apex is at pixel y=40. Its incident slopes give an outer
            // miter distance 0.25*sqrt(26), or 20.4 pixels at 16 pixels/unit.
            // That lies between the ordinary 4x and Cairo 10x miter limits.
            assert_eq!(pixel(&pixels, WIDTH / 2, 24)[0] > 128, cairo);
            assert!(pixel(&pixels, WIDTH / 2 - 7, 75)[0] > 128);
        }
    });
}

#[test]
fn world_screen_stroke_keeps_width_across_perspective_distance_and_object_scale() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping screen-stroke GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let mut store = SemanticStore::new();
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(SemanticProjection3D::Perspective {
                vertical_fov_radians: 1.0,
                near: 0.1,
                far: 30.0,
            }))
            .unwrap();
        camera.transform.translation.z = 5.0;
        let camera_id = attach(&mut store, camera);
        let mut line = SemanticObjectState::new(StoredGeometry::Line {
            start: noon_core::Vec2::new(-1.0, 0.0),
            end: noon_core::Vec2::new(1.0, 0.0),
        });
        line.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::WHITE)),
            stroke_width: 0.25,
            stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
            ..SemanticStyle::default()
        };
        line.transform = SemanticWorldTransform3D::new(
            SemanticVec3::ZERO,
            noon_core::SemanticRotation3D::IDENTITY,
            SemanticVec3::new(2.0, 0.01, 1.0),
        )
        .unwrap()
        .into();
        let line_id = attach(&mut store, line);
        let mut circle = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.65 });
        circle.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::WHITE)),
            stroke_width: 0.25,
            stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
            ..SemanticStyle::default()
        };
        circle.transform = SemanticWorldTransform3D::new(
            SemanticVec3::new(-1.3, 1.35, 0.0),
            noon_core::SemanticRotation3D::from_axis_angle(SemanticVec3::new(0.0, 1.0, 0.0), 0.45)
                .unwrap(),
            SemanticVec3::new(1.1, 0.7, 1.0),
        )
        .unwrap()
        .into();
        let circle_id = attach(&mut store, circle);
        let path_handle = store
            .insert_geometry_path(
                noon_core::VectorPath::new()
                    .move_to(noon_core::Vec2::new(-1.0, -0.5))
                    .cubic_to(
                        noon_core::Vec2::new(-0.4, 1.0),
                        noon_core::Vec2::new(0.3, -1.0),
                        noon_core::Vec2::new(1.0, -0.5),
                    ),
            )
            .unwrap();
        let mut path = SemanticObjectState::new(StoredGeometry::Resource(path_handle));
        path.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::WHITE)),
            stroke_width: 0.25,
            stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
            stroke_join: noon_core::StrokeJoin::Bevel,
            stroke_cap: noon_core::StrokeCap::Square,
            ..SemanticStyle::default()
        };
        path.transform = SemanticWorldTransform3D::new(
            SemanticVec3::new(1.25, -1.2, 0.0),
            noon_core::SemanticRotation3D::from_axis_angle(SemanticVec3::new(0.0, 1.0, 0.0), 0.35)
                .unwrap(),
            SemanticVec3::new(1.1, 0.7, 1.0),
        )
        .unwrap()
        .into();
        let path_id = attach(&mut store, path);
        let corner_handle = store
            .insert_geometry_path(
                noon_core::VectorPath::new()
                    .move_to(noon_core::Vec2::new(-0.55, -0.4))
                    .line_to(noon_core::Vec2::new(0.0, -0.4))
                    .line_to(noon_core::Vec2::new(0.0, 0.55)),
            )
            .unwrap();
        let mut corner = SemanticObjectState::new(StoredGeometry::Resource(corner_handle));
        corner.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::WHITE)),
            stroke_width: 0.25,
            stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
            stroke_join: noon_core::StrokeJoin::Miter,
            stroke_cap: noon_core::StrokeCap::Square,
            ..SemanticStyle::default()
        };
        let corner_world = SemanticWorldTransform3D::new(
            SemanticVec3::new(-1.6, -1.2, 0.0),
            noon_core::SemanticRotation3D::from_axis_angle(SemanticVec3::new(0.0, 1.0, 0.0), 0.7)
                .unwrap(),
            SemanticVec3::new(1.5, 0.7, 1.0),
        )
        .unwrap();
        corner.transform = corner_world.into();
        let corner_id = attach(&mut store, corner);
        let mut index = SemanticExecutionIndex::new();
        let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(0),
                object: index.execution_object_id(camera_id).unwrap(),
                property: Property::WorldTransform,
                values: TrackValues::WorldTransform {
                    from: WorldTransformTrackEndpoint::from_world(
                        SemanticWorldTransform3D::new(
                            SemanticVec3::new(0.0, 0.0, 5.0),
                            noon_core::SemanticRotation3D::IDENTITY,
                            SemanticVec3::new(1.0, 1.0, 1.0),
                        )
                        .unwrap(),
                    ),
                    to: WorldTransformTrackEndpoint::from_world(
                        SemanticWorldTransform3D::new(
                            SemanticVec3::new(0.0, 0.0, 10.0),
                            noon_core::SemanticRotation3D::IDENTITY,
                            SemanticVec3::new(1.0, 1.0, 1.0),
                        )
                        .unwrap(),
                    ),
                },
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let mut runtime = SceneInstance::new(compiled);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        renderer.set_camera(
            &queue,
            Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(8.0, 8.0)).unwrap(),
        );
        let target = Target::new(&device);
        let mut preparer = FramePreparer::new();
        let mut counts = Vec::new();
        let mut circle_widths = Vec::new();
        let mut circle_pixel_counts = Vec::new();
        let mut circle_rasters = Vec::new();
        let mut path_pixel_counts = Vec::new();
        let mut corner_pixel_counts = Vec::new();
        let mut corner_rasters = Vec::new();
        for (index, time) in [0.0, 0.5, 1.0, 0.0].into_iter().enumerate() {
            runtime.seek(time).unwrap();
            let (uploads, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut runtime,
                &target,
            )
            .unwrap();
            // Other paths can project onto this column as the camera recedes;
            // measure only the centered horizontal line's cross-section.
            let width = (HEIGHT / 2 - 8..HEIGHT / 2 + 8)
                .filter(|&y| pixel(&pixels, WIDTH / 2, y)[0] > 128)
                .count();
            assert_eq!(width, 4, "screen width must remain 0.25 frame units, despite perspective and 0.01 object Y scale at {time}");
            let circle_pixels: Vec<_> = (8..60)
                .flat_map(|y| (5..60).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
                .collect();
            assert!(
                circle_pixels.len() > 30,
                "tilted Circle stroke disappeared at {time}"
            );
            let path_pixels = (72..108)
                .flat_map(|y| (58..104).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
                .count();
            assert!(
                path_pixels > 12,
                "curved World path stroke disappeared at {time}"
            );
            path_pixel_counts.push(path_pixels);
            let corner_pixels = (65..94)
                .flat_map(|y| (28..60).map(move |x| (x, y)))
                .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
                .count();
            assert!(
                corner_pixels > 16,
                "projected miter path vanished at {time}"
            );
            corner_pixel_counts.push(corner_pixels);
            corner_rasters.push(pixels.clone());
            if index == 0 {
                // Locate cross-sections from the independent scalar projection,
                // rather than guessing screen windows for this rotated pose.
                let project = |x: f64, y: f64| {
                    let world = corner_world
                        .transform_point(SemanticVec3::new(x, y, 0.0))
                        .unwrap();
                    let focal = 1.0 / (0.5_f64).tan();
                    let depth = 5.0 - world.z;
                    [
                        (1.0 + focal * world.x / depth) * f64::from(WIDTH) * 0.5,
                        (1.0 - focal * world.y / depth) * f64::from(HEIGHT) * 0.5,
                    ]
                };
                let width_across = |start: [f64; 2], end: [f64; 2]| {
                    let dx = end[0] - start[0];
                    let dy = end[1] - start[1];
                    let length = dx.hypot(dy);
                    let center = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
                    let samples = (-6..=6)
                        .map(|step| {
                            let step = f64::from(step);
                            (
                                (center[0] - step * dy / length).floor() as u32,
                                (center[1] + step * dx / length).floor() as u32,
                            )
                        })
                        .collect::<std::collections::BTreeSet<_>>();
                    samples
                        .into_iter()
                        .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
                        .count()
                };
                let horizontal_width = width_across(project(-0.55, -0.4), project(0.0, -0.4));
                let vertical_width = width_across(project(0.0, -0.4), project(0.0, 0.55));
                assert!(
                    (3..=5).contains(&horizontal_width),
                    "projected horizontal segment width {horizontal_width}px"
                );
                assert!(
                    (3..=5).contains(&vertical_width),
                    "projected vertical segment width {vertical_width}px"
                );
            }
            let min_x = circle_pixels.iter().map(|(x, _)| *x).min().unwrap();
            let max_x = circle_pixels.iter().map(|(x, _)| *x).max().unwrap();
            let min_y = circle_pixels.iter().map(|(_, y)| *y).min().unwrap();
            let max_y = circle_pixels.iter().map(|(_, y)| *y).max().unwrap();
            assert!(max_x - min_x >= 8 && max_y - min_y >= 8);
            let center_x = (min_x + max_x) / 2;
            let center_y = (min_y + max_y) / 2;
            assert!(
                pixel(&pixels, center_x, center_y)[0] < 32,
                "Circle stroke must preserve its inner silhouette at {time}"
            );
            let left_edge = (5..center_x).find(|x| pixel(&pixels, *x, center_y)[0] > 128);
            let right_edge = (center_x..60)
                .rev()
                .find(|x| pixel(&pixels, *x, center_y)[0] > 128);
            let top_edge = (8..center_y).find(|y| pixel(&pixels, center_x, *y)[0] > 128);
            let bottom_edge = (center_y..60)
                .rev()
                .find(|y| pixel(&pixels, center_x, *y)[0] > 128);
            assert!(
                left_edge.is_some()
                    && right_edge.is_some()
                    && top_edge.is_some()
                    && bottom_edge.is_some(),
                "Circle stroke must cover all four outer cardinal silhouettes at {time}"
            );
            let left_width = (left_edge.unwrap()..=center_x)
                .take_while(|x| pixel(&pixels, *x, center_y)[0] > 128)
                .count();
            let top_width = (top_edge.unwrap()..=center_y)
                .take_while(|y| pixel(&pixels, center_x, *y)[0] > 128)
                .count();
            assert!(
                (3..=5).contains(&left_width),
                "left cardinal stroke thickness {left_width} at {time}"
            );
            assert!(
                (3..=5).contains(&top_width),
                "top cardinal stroke thickness {top_width} at {time}"
            );
            circle_widths.push((left_width, top_width));
            circle_pixel_counts.push(circle_pixels.len());
            circle_rasters.push(pixels.clone());
            counts.push(
                (0..WIDTH)
                    .filter(|&x| pixel(&pixels, x, HEIGHT / 2)[0] > 128)
                    .count(),
            );
            if index > 0 {
                assert_eq!(
                    uploads.geometry_bytes, 0,
                    "camera frames reuse stroke topology"
                );
                assert_eq!(
                    uploads.instance_bytes, 0,
                    "camera frames do not rewrite object instances"
                );
            }
        }
        assert!(
            counts[0] > counts[1] && counts[1] > counts[2],
            "perspective still changes centerline length"
        );
        assert_eq!(
            counts[0], counts[3],
            "backward seek restores the same projected extent"
        );
        assert!(
            circle_widths
                .iter()
                .take(3)
                .all(|(left, top)| left.abs_diff(circle_widths[0].0) <= 1
                    && top.abs_diff(circle_widths[0].1) <= 1),
            "screen stroke thickness remains stable across perspective distances: {circle_widths:?}"
        );
        assert_eq!(circle_widths[0], circle_widths[3]);
        assert_eq!(
            circle_rasters[0], circle_rasters[3],
            "Circle raster exactly replays after backward seek"
        );
        assert_eq!(
            corner_rasters[0], corner_rasters[3],
            "projected corner joins exactly replay after backward seek"
        );
        assert_eq!(corner_pixel_counts[0], corner_pixel_counts[3]);
        assert!(index.execution_object_id(corner_id).is_some());
        let line_object = index.execution_object_id(line_id).unwrap();
        let circle_object = index.execution_object_id(circle_id).unwrap();
        let style = noon_core::Style {
            stroke_width: 0.5,
            ..runtime
                .frame()
                .objects
                .iter()
                .find(|object| object.id == line_object)
                .unwrap()
                .style
        };
        runtime
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: line_object,
                style,
            })
            .unwrap();
        let (uploads, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(
            uploads.geometry_bytes, 0,
            "width edits reuse the unit stroke topology"
        );
        assert!(
            uploads.instance_bytes > 0,
            "width edits update the affected instance"
        );
        assert_eq!(
            (0..HEIGHT)
                .filter(|&y| pixel(&pixels, WIDTH / 2, y)[0] > 128)
                .count(),
            8
        );
        let circle_frame = runtime.frame();
        let circle_style = noon_core::Style {
            stroke_width: 0.5,
            ..circle_frame
                .objects
                .iter()
                .find(|object| object.id == circle_object)
                .unwrap()
                .style
        };
        runtime
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: circle_object,
                style: circle_style,
            })
            .unwrap();
        let (uploads, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(
            uploads.geometry_bytes, 0,
            "Circle width edits reuse retained topology"
        );
        assert!(
            uploads.instance_bytes > 0,
            "Circle width edits update its instance"
        );
        let widened = (8..60)
            .flat_map(|y| (5..60).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
            .count();
        assert!(
            widened > circle_pixel_counts[3] + 20,
            "Circle width edit visibly thickens the retained stroke: {widened} vs {}",
            circle_pixel_counts[3]
        );

        let path_object = index.execution_object_id(path_id).unwrap();
        let path_style = noon_core::Style {
            stroke_width: 0.5,
            ..runtime
                .frame()
                .objects
                .iter()
                .find(|object| object.id == path_object)
                .unwrap()
                .style
        };
        runtime
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: path_object,
                style: path_style,
            })
            .unwrap();
        let (uploads, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(
            uploads.geometry_bytes, 0,
            "path width edits reuse retained curve/join topology"
        );
        assert!(
            uploads.instance_bytes > 0,
            "path width edits update the instance"
        );
        let widened_path = (72..108)
            .flat_map(|y| (58..104).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&pixels, x, y)[0] > 128)
            .count();
        assert!(
            widened_path > path_pixel_counts[3],
            "screen width edit thickens the retained path: {widened_path} vs {}",
            path_pixel_counts[3]
        );
    });
}

#[test]
fn spatial_renderer_rejects_an_older_publication_after_advancing() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping spatial mesh GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let (mut scene, _, _, _, _) = build_scene(false, false, false);
        let mut older_scene = scene.clone();
        let older_publication = older_scene.take_renderer_publication();
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer
            .prepare_spatial(&device, &queue, &older_publication)
            .unwrap();
        scene.seek(0.5).unwrap();
        let newer_publication = scene.take_renderer_publication();
        renderer
            .prepare_spatial(&device, &queue, &newer_publication)
            .unwrap();
        assert_eq!(
            renderer.prepare_spatial(&device, &queue, &older_publication),
            Err(SpatialPrepareError::StalePublication)
        );
    });
}

#[test]
fn spatial_and_mixed_composition_write_gpu_timestamps_when_seeking() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping spatial pass GPU qualification: no adapter is available");
            return;
        };
        eprintln!("spatial pass adapter: {:?}", adapter.get_info());
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features: if timestamps {
                    wgpu::Features::TIMESTAMP_QUERY
                } else {
                    wgpu::Features::empty()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        let query = timestamps.then(|| {
            device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("spatial and mixed pass timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            })
        });
        let target = Target::new(&device);
        for mut scene in [
            build_scene(false, false, false).0,
            build_scene(true, false, false).0,
            build_scene(false, true, false).0,
            build_scene(true, true, false).0,
            cairo_path_scene(),
        ] {
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            let mut preparer = FramePreparer::new();
            for time in [0.0, 0.5, 1.5, 0.0] {
                scene.seek(time).unwrap();
                let (_, pixels) = render_with_query(
                    &device,
                    &queue,
                    &mut renderer,
                    &mut preparer,
                    &mut scene,
                    &target,
                    query.as_ref(),
                )
                .unwrap();
                assert!(pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3].iter().any(|channel| *channel > 0)));
            }
        }
    });
}

#[test]
fn semantic_meshes_use_depth_projection_shared_residency_local_updates_and_atomic_validation() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping spatial mesh GPU qualification: no adapter is available");
            return;
        };
        eprintln!("spatial mesh adapter: {:?}", adapter.get_info());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        renderer.set_camera(
            &queue,
            Camera2D::new(Vec2::ZERO, Vec2::new(10.0, 10.0)).unwrap(),
        );
        let mut frame_preparer = FramePreparer::new();
        let (mut runtime, index, near_id, _, far_id) = build_scene(true, false, false);

        let (initial, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(
            initial.resident_meshes, 1,
            "two objects sharing one resource allocate one mesh"
        );
        assert_eq!(initial.resident_instances, 2);
        assert!(initial.geometry_bytes > 0);
        assert_eq!(initial.instance_bytes, 2 * 128);
        assert_eq!(initial.camera_bytes, 64);
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            center[0] > 220
                && u16::from(center[0]) > u16::from(center[1]) * 2
                && u16::from(center[0]) > u16::from(center[2]) * 2,
            "front red triangle must win although blue is later in painter order: {center:?}"
        );
        let overlay = pixel(&pixels, 116, HEIGHT / 2);
        assert!(
            u16::from(overlay[1]) * 10 > u16::from(overlay[0]) * 13
                && u16::from(overlay[1]) * 10 > u16::from(overlay[2]) * 14,
            "2D overlay composes over the spatial scene on the same target: {overlay:?}"
        );

        let (clean, _) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(clean.bytes_uploaded(), 0);
        assert_eq!(clean.rows_visited, 0);

        runtime.advance_to(0.5).unwrap();
        let (moved, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(
            moved.geometry_bytes, 0,
            "world motion reuses immutable mesh buffers"
        );
        assert_eq!(
            moved.instance_bytes, 128,
            "one changed world transform writes one instance"
        );
        assert_eq!(
            moved.camera_bytes, 64,
            "camera motion updates one projection uniform"
        );
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            center[0] > 220
                && u16::from(center[0]) > u16::from(center[1]) * 2
                && u16::from(center[0]) > u16::from(center[2]) * 2,
            "intermediate front pose remains red: {center:?}"
        );

        runtime.seek(2.0).unwrap();
        let (ended, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut runtime,
            &target,
        )
        .unwrap();
        assert_eq!(ended.geometry_bytes, 0);
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            center[2] > 220 && u16::from(center[2]) > u16::from(center[0]) * 2,
            "far blue triangle becomes visible after the animated red mesh moves behind it: {center:?}"
        );

        // Orthographic projection uses the same retained target and shared mesh
        // payload, with no vertex re-upload when only the camera declaration differs.
        let (mut ortho_scene, _, _, _, _) = build_scene(true, true, false);
        let mut ortho_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        ortho_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        ortho_renderer.set_camera(
            &queue,
            Camera2D::new(Vec2::ZERO, Vec2::new(10.0, 10.0)).unwrap(),
        );
        let (ortho, ortho_pixels) = render(
            &device,
            &queue,
            &mut ortho_renderer,
            &mut frame_preparer,
            &mut ortho_scene,
            &target,
        )
        .unwrap();
        assert_eq!(
            ortho.geometry_bytes, initial.geometry_bytes,
            "orthographic camera uses the same mesh payload size"
        );
        assert_eq!(ortho.resident_meshes, 1);
        assert!(pixel(&ortho_pixels, WIDTH / 2, HEIGHT / 2)[0] > 220);

        let (mut invalid_scene, invalid_index, invalid_near, _, invalid_far) =
            build_scene(false, false, true);
        let mut invalid_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        invalid_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let publication = invalid_scene.take_renderer_publication();
        assert_eq!(
            invalid_renderer.prepare_spatial(&device, &queue, &publication),
            Err(SpatialPrepareError::UnrepresentableVertex)
        );
        assert_eq!(
            invalid_renderer.prepare_spatial(&device, &queue, &publication),
            Err(SpatialPrepareError::UnrepresentableVertex),
            "retry must revalidate the rejected frame without publishing partial residency"
        );
        drop(publication);
        for node in [invalid_near, invalid_far] {
            let object = invalid_index.execution_object_id(node).unwrap();
            invalid_scene
                .apply_execution_patch(&ExecutionPatch::RemoveObject(object))
                .unwrap();
        }
        let camera_only_publication = invalid_scene.take_renderer_publication();
        let after_rejection = invalid_renderer
            .prepare_spatial(&device, &queue, &camera_only_publication)
            .unwrap();
        assert_eq!(
            after_rejection.bytes_uploaded(),
            0,
            "removing rejected meshes admits a camera-only frame without uploads"
        );
        assert_eq!(after_rejection.resident_meshes, 0);
        assert_eq!(after_rejection.resident_instances, 0);

        for node in [near_id, far_id] {
            let object = index.execution_object_id(node).unwrap();
            runtime
                .apply_execution_patch(&ExecutionPatch::RemoveObject(object))
                .unwrap();
            let publication = runtime.take_renderer_publication();
            let retired = renderer
                .prepare_spatial(&device, &queue, &publication)
                .unwrap();
            if node == near_id {
                assert_eq!(
                    retired.resident_meshes, 1,
                    "shared mesh stays resident while one object still uses it"
                );
                assert_eq!(retired.resident_instances, 1);
            } else {
                assert_eq!(
                    retired.resident_meshes, 0,
                    "last user removal retires the mesh allocation"
                );
                assert_eq!(retired.resident_instances, 0);
            }
        }
    });
}

#[test]
fn native_publication_preparation_skips_spatial_rows_in_retained_vector_stream() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!(
                "skipping retained/spatial integration qualification: no adapter is available"
            );
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        renderer.set_camera(
            &queue,
            Camera2D::new(Vec2::ZERO, Vec2::new(10.0, 10.0)).unwrap(),
        );
        let mut text_state = renderer.create_retained_text_state(&device, &queue);
        let mut retained = RetainedFramePreparer::new();
        let (mut runtime, _, _, _, _) = build_scene(true, false, false);
        let publication = runtime.take_renderer_publication();
        let spatial = renderer
            .prepare_spatial(&device, &queue, &publication)
            .unwrap();
        assert_eq!(spatial.resident_meshes, 1);

        // This is the native/direct-WASM host preparation order. A visible list
        // containing every row ensures the retained pass itself must classify
        // and bypass the camera and mesh declarations.
        let visible: Vec<_> = (0..publication.frame().objects.len()).collect();
        let transient = retained
            .prepare_transient_presentations_visible(&publication, &visible)
            .unwrap();
        let prepared = retained
            .prepare_planned_publication_visible(
                &device,
                &publication,
                &visible,
                TextDeviceMetrics::uniform(1.0).unwrap(),
            )
            .unwrap();
        renderer.upload_retained(&device, &queue, &prepared, &mut text_state);
        if !transient.slots.is_empty() {
            renderer.upload_derived(&device, &queue, &transient);
        }

        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .encode_retained(
                &mut encoder,
                &target.view,
                &prepared,
                &text_state,
                wgpu::Color::BLACK,
                None,
            )
            .unwrap();
        let pixels = target.read(&device, &queue, encoder);
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            center[0] > 220 && u16::from(center[0]) > u16::from(center[2]) * 2,
            "spatial mesh draws after the retained pass prepares the mixed frame: {center:?}"
        );

        let retained_before_motion = retained.incremental_stats();
        runtime.advance_to(0.5).unwrap();
        let publication = runtime.take_renderer_publication();
        let spatial = renderer
            .prepare_spatial(&device, &queue, &publication)
            .unwrap();
        assert_eq!(spatial.resident_meshes, 1);
        assert_eq!(spatial.geometry_bytes, 0);

        let visible: Vec<_> = (0..publication.frame().objects.len()).collect();
        let transient = retained
            .prepare_transient_presentations_visible(&publication, &visible)
            .unwrap();
        let prepared = retained
            .prepare_planned_publication_visible(
                &device,
                &publication,
                &visible,
                TextDeviceMetrics::uniform(1.0).unwrap(),
            )
            .unwrap();
        assert_eq!(prepared.geometry_stats().full_rebuilds, 0);
        let upload = renderer.upload_retained(&device, &queue, &prepared, &mut text_state);
        assert_eq!(upload.geometry.bytes_uploaded, 0);
        if !transient.slots.is_empty() {
            renderer.upload_derived(&device, &queue, &transient);
        }

        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .encode_retained(
                &mut encoder,
                &target.view,
                &prepared,
                &text_state,
                wgpu::Color::BLACK,
                None,
            )
            .unwrap();
        let pixels = target.read(&device, &queue, encoder);
        let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            center[0] > 220 && u16::from(center[0]) > u16::from(center[2]) * 2,
            "mixed frame remains drawable after spatial-only motion: {center:?}"
        );
        assert_eq!(
            retained.incremental_stats().scratch_rebuilds,
            retained_before_motion.scratch_rebuilds,
            "world/camera-only motion must not rebuild the retained planar scratch frame"
        );
    });
}

#[test]
fn point_lit_mesh_uses_cubic_normal_response_and_light_only_updates() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping point-light GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut frame_preparer = FramePreparer::new();
        let mut lit = build_lighting_scene(SemanticSpatialMaterial::PointLit, 1, true);

        let (initial, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut lit,
            &target,
        )
        .unwrap();
        assert_eq!(initial.resident_meshes, 1);
        assert_eq!(initial.resident_instances, 1);
        assert_eq!(initial.light_bytes, 32);
        let lit_center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            (110..=145).contains(&lit_center[0]) && lit_center[1] < 4 && lit_center[2] < 4,
            "front-facing +Z normal receives the cubic positive response: {lit_center:?}"
        );

        lit.advance_to(0.5).unwrap();
        let (moved, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut frame_preparer,
            &mut lit,
            &target,
        )
        .unwrap();
        assert_eq!(
            moved.rows_visited, 1,
            "only the animated light row is visited"
        );
        assert_eq!(
            moved.light_bytes, 32,
            "the changed point-light uniform is uploaded"
        );
        assert_eq!(
            moved.instance_bytes, 0,
            "light motion does not rewrite mesh instances"
        );
        assert_eq!(
            moved.geometry_bytes, 0,
            "light motion preserves mesh residency"
        );
        assert_eq!(moved.camera_bytes, 0);
        let moved_center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            moved_center[0] + 25 < lit_center[0],
            "moving the light off the face normal lowers the cubic response: {moved_center:?}"
        );

        let mut unlit_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        unlit_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut unlit_preparer = FramePreparer::new();
        let mut unlit = build_lighting_scene(SemanticSpatialMaterial::Unlit, 1, false);
        let (_, pixels) = render(
            &device,
            &queue,
            &mut unlit_renderer,
            &mut unlit_preparer,
            &mut unlit,
            &target,
        )
        .unwrap();
        assert_eq!(
            pixel(&pixels, WIDTH / 2, HEIGHT / 2),
            [0, 0, 0, 255],
            "Unlit remains byte-identical when a light is present"
        );

        let mut reverse_normal_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        reverse_normal_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut reverse_normal_preparer = FramePreparer::new();
        let mut reverse_normal = build_lighting_scene_with_normal(
            SemanticSpatialMaterial::PointLit,
            1,
            false,
            SemanticVec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
        );
        let (_, pixels) = render(
            &device,
            &queue,
            &mut reverse_normal_renderer,
            &mut reverse_normal_preparer,
            &mut reverse_normal,
            &target,
        )
        .unwrap();
        let reverse_center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            (185..=200).contains(&reverse_center[0])
                && reverse_center[1] > 250
                && reverse_center[2] > 250,
            "negative dot contribution is half-strength (-0.25 at -1): {reverse_center:?}"
        );

        // At the center sample the two lower +Z normals and upper -Z normal
        // interpolate to zero. The fragment shader must take the unlit
        // fallback instead of normalizing zero and producing NaNs.
        let zero_normal_color = Color::rgba(0.0, 0.0, 1.0, 1.0);
        let mut zero_normal_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        zero_normal_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut zero_normal_preparer = FramePreparer::new();
        let mut zero_normal = build_lighting_scene_with_normals(
            SemanticSpatialMaterial::PointLit,
            1,
            false,
            vec![
                SemanticVec3::new(0.0, 0.0, 1.0),
                SemanticVec3::new(0.0, 0.0, 1.0),
                SemanticVec3::new(0.0, 0.0, -1.0),
            ],
            zero_normal_color,
        );
        // The pixel center at (64,64) is world y=-1/64 for this four-unit
        // orthographic viewport. Align the zero-normal interpolation line with
        // that sample rather than testing a nonzero neighboring normal.
        let row = zero_normal
            .frame()
            .objects
            .iter()
            .find(|row| {
                row.content
                    .geometry()
                    .is_some_and(|geometry| matches!(geometry, noon_core::GeometryRef::External(_)))
            })
            .unwrap();
        let object = row.id;
        let mut pose = row.world_transform().unwrap();
        pose.translation.y = -1.0 / 64.0;
        zero_normal
            .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                object,
                transform: pose.into(),
            })
            .unwrap();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut zero_normal_renderer,
            &mut zero_normal_preparer,
            &mut zero_normal,
            &target,
        )
        .unwrap();
        let zero_normal_pixel = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            zero_normal_pixel[0] <= 2
                && zero_normal_pixel[1] <= 2
                && zero_normal_pixel[2] == 255
                && zero_normal_pixel[3] == 255,
            "zero interpolated normal falls back to the base color: {zero_normal_pixel:?}"
        );

        let mut missing_light = build_lighting_scene(SemanticSpatialMaterial::PointLit, 0, false);
        let publication = missing_light.take_renderer_publication();
        let mut missing_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        assert_eq!(
            missing_renderer.prepare_spatial(&device, &queue, &publication),
            Err(SpatialPrepareError::MissingPointLight)
        );

        let mut pair = build_lighting_scene(SemanticSpatialMaterial::PointLit, 2, true);
        let mut pair_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        pair_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut pair_preparer = FramePreparer::new();
        let (initial, pixels) = render(
            &device,
            &queue,
            &mut pair_renderer,
            &mut pair_preparer,
            &mut pair,
            &target,
        )
        .unwrap();
        let both = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert_eq!(initial.light_bytes, 64);
        assert_eq!(both, [lit_center[0], lit_center[0], 0, 255]);
        pair.seek(0.5).unwrap();
        let (moved, pixels) = render(
            &device,
            &queue,
            &mut pair_renderer,
            &mut pair_preparer,
            &mut pair,
            &target,
        )
        .unwrap();
        assert_eq!(moved.light_bytes, 32);
        assert_eq!(moved.geometry_bytes, 0);
        assert_eq!(
            pixel(&pixels, WIDTH / 2, HEIGHT / 2),
            [moved_center[0], both[1], 0, 255]
        );
        pair.seek(0.0).unwrap();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut pair_renderer,
            &mut pair_preparer,
            &mut pair,
            &target,
        )
        .unwrap();
        assert_eq!(pixel(&pixels, WIDTH / 2, HEIGHT / 2), both);
        let mut over_limit = build_lighting_scene(SemanticSpatialMaterial::PointLit, 9, false);
        assert_eq!(
            GpuRenderer::new(&device, &queue, FORMAT).prepare_spatial(
                &device,
                &queue,
                &over_limit.take_renderer_publication()
            ),
            Err(SpatialPrepareError::TooManyPointLights { count: 9, limit: 8 })
        );
    });
}

fn cairo_boundary_test_scene(
    with_occluder: bool,
    sloped_unlit: bool,
    curved_fill: bool,
) -> (SceneInstance, noon_core::ObjectId) {
    cairo_boundary_test_scene_with_straight_controls(
        with_occluder,
        sloped_unlit,
        curved_fill,
        false,
    )
}

fn cairo_boundary_test_scene_with_straight_controls(
    with_occluder: bool,
    sloped_unlit: bool,
    curved_fill: bool,
    straight_controls: bool,
) -> (SceneInstance, noon_core::ObjectId) {
    let (store, surface_node, _) = cairo_boundary_test_store(
        with_occluder,
        sloped_unlit,
        curved_fill,
        straight_controls,
        None,
    );
    let mut index = SemanticExecutionIndex::new();
    let (compiled, _) = lower_semantic_execution(&store, &mut index)
        .unwrap()
        .into_parts();
    let surface_object = index.execution_object_id(surface_node).unwrap();
    (SceneInstance::new(compiled), surface_object)
}

fn cairo_boundary_test_store(
    with_occluder: bool,
    sloped_unlit: bool,
    curved_fill: bool,
    straight_controls: bool,
    horizontal_controls: Option<[f64; 2]>,
) -> (
    SemanticStore,
    noon_core::SemanticNodeId,
    noon_core::SemanticNodeId,
) {
    assert!(!(with_occluder && sloped_unlit));
    assert!(!(sloped_unlit && curved_fill));
    let mut store = SemanticStore::new();
    let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    camera.set_role(SemanticObjectRole::Camera3D);
    camera
        .set_camera_projection(Some(SemanticProjection3D::Orthographic {
            height: 4.0,
            near: 0.1,
            far: 30.0,
        }))
        .unwrap();
    camera.transform.translation.z = 5.0;
    let camera_node = attach(&mut store, camera);

    let positions = if sloped_unlit {
        vec![
            SemanticVec3::new(-0.5, -0.5, 1.0),
            SemanticVec3::new(0.5, -0.5, 0.0),
            SemanticVec3::new(0.5, 0.5, 0.0),
            SemanticVec3::new(-0.5, 0.5, 1.0),
        ]
    } else {
        vec![
            SemanticVec3::new(-0.5, -0.5, 0.0),
            SemanticVec3::new(0.5, -0.5, 0.0),
            SemanticVec3::new(0.5, 0.5, 0.0),
            SemanticVec3::new(-0.5, 0.5, 0.0),
        ]
    };
    let mesh = MeshResource::new(positions, None, vec![0, 1, 3, 1, 2, 3]).unwrap();
    let mesh = if sloped_unlit {
        mesh
    } else {
        let [bottom, top] =
            horizontal_controls.unwrap_or([if curved_fill { -1.5 } else { -0.5 }, 0.5]);
        mesh.with_cairo_appearance(noon_core::CairoSurfaceAppearance {
            p0: SemanticVec3::new(-0.5, -0.5, 0.0),
            p6: SemanticVec3::new(0.5, 0.5, 0.0),
            span_p3_p0: SemanticVec3::new(1.0, 0.0, 0.0),
            span_p12_p0: SemanticVec3::new(0.0, 1.0, 0.0),
            span_p9_p6: SemanticVec3::new(-1.0, 0.0, 0.0),
            span_p3_p6: SemanticVec3::new(0.0, -1.0, 0.0),
            boundary_controls: (curved_fill || straight_controls).then_some([
                [
                    SemanticVec3::new(-1.0 / 6.0, bottom, 0.0),
                    SemanticVec3::new(1.0 / 6.0, bottom, 0.0),
                ],
                [
                    SemanticVec3::new(0.5, -1.0 / 6.0, 0.0),
                    SemanticVec3::new(0.5, 1.0 / 6.0, 0.0),
                ],
                [
                    SemanticVec3::new(1.0 / 6.0, top, 0.0),
                    SemanticVec3::new(-1.0 / 6.0, top, 0.0),
                ],
                [
                    SemanticVec3::new(-0.5, 1.0 / 6.0, 0.0),
                    SemanticVec3::new(-0.5, -1.0 / 6.0, 0.0),
                ],
            ]),
        })
        .unwrap()
    };
    let surface_handle = store.insert_geometry_mesh(mesh);
    let mut surface = SemanticObjectState::new(StoredGeometry::Resource(surface_handle));
    surface.style = SemanticStyle {
        fill: if sloped_unlit {
            Some(SemanticPaint::Solid(Color::BLACK))
        } else if curved_fill {
            Some(SemanticPaint::Solid(Color::rgba(0.2, 0.5, 0.8, 1.0)))
        } else {
            None
        },
        fill_opacity: if sloped_unlit || curved_fill {
            1.0
        } else {
            0.0
        },
        stroke: Some(SemanticPaint::Solid(Color::WHITE)),
        stroke_opacity: 1.0,
        stroke_width: 0.02,
        stroke_width_mode: noon_core::StrokeWidthMode::ScreenSpace,
        stroke_join: noon_core::StrokeJoin::Miter,
        stroke_cap: noon_core::StrokeCap::Butt,
        object_opacity: 1.0,
        ..SemanticStyle::default()
    };
    if !sloped_unlit {
        surface.set_spatial_material(SemanticSpatialMaterial::CairoSurface);
        surface.set_surface_uv_cell(Some([0, 0]));
    }
    let surface_node = attach(&mut store, surface);

    if with_occluder {
        let occluder_handle = store.insert_geometry_mesh(
            MeshResource::new(
                vec![
                    SemanticVec3::new(0.4, -0.3, 0.0),
                    SemanticVec3::new(0.7, -0.3, 0.0),
                    SemanticVec3::new(0.7, 0.3, 0.0),
                    SemanticVec3::new(0.4, 0.3, 0.0),
                ],
                None,
                vec![0, 1, 3, 1, 2, 3],
            )
            .unwrap(),
        );
        let mut occluder = SemanticObjectState::new(StoredGeometry::Resource(occluder_handle));
        occluder.style = opaque_style(Color::GREEN);
        // Keep the foreground very close to the border's face. Its coverage
        // must survive the boundary's small depth-roundoff margin.
        occluder.transform.translation.z = 0.001;
        attach(&mut store, occluder);
    }

    let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
    light.set_role(SemanticObjectRole::PointLight3D);
    attach(&mut store, light);

    (store, surface_node, camera_node)
}

#[test]
fn cairo_sampled_fill_conserves_white_area_across_subpixel_translations() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping Cairo sampled fill area qualification: no adapter is available");
            return;
        };
        eprintln!("Cairo sampled fill adapter: {:?}", adapter.get_info());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let camera = Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(4.0, 4.0)).unwrap();
        renderer.set_camera(&queue, camera);
        let mut preparer = FramePreparer::new();
        let (mut scene, surface_object) =
            cairo_boundary_test_scene_with_straight_controls(false, false, false, true);
        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: surface_object,
                style: noon_core::Style {
                    fill: Some(Color::WHITE),
                    stroke: None,
                    stroke_width: 0.0,
                    opacity: 1.0,
                    ..noon_core::Style::default()
                },
            })
            .unwrap();

        let mut observations = Vec::new();
        for subpixel_pixels in [0.0_f64, 0.25, 0.5, 0.75] {
            let transform = SemanticWorldTransform3D::new(
                SemanticVec3::new(subpixel_pixels / 32.0, 0.0, 0.0),
                noon_core::SemanticRotation3D::IDENTITY,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap();
            scene
                .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                    object: surface_object,
                    transform: transform.into(),
                })
                .unwrap();
            let (_, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            let mut area = [0.0; 3];
            let mut fractional_edge_pixels = 0;
            let (rgba_pixels, trailing_bytes) = pixels.as_chunks::<4>();
            assert!(trailing_bytes.is_empty());
            for rgba in rgba_pixels {
                for channel in 0..3 {
                    area[channel] += f64::from(rgba[channel]) / 255.0;
                }
                fractional_edge_pixels += usize::from(rgba[0] > 0 && rgba[0] < 255);
            }
            let [red_area, green_area, blue_area] = area;
            let center = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
            eprintln!(
                "Cairo sampled fill area: x_shift_px={subpixel_pixels:.2} red={red_area:.4} green={green_area:.4} blue={blue_area:.4} center_rgba={center:?}"
            );
            eprintln!(
                "Cairo sampled fill fractional edge pixels: x_shift_px={subpixel_pixels:.2} count={fractional_edge_pixels}"
            );
            observations.push((
                subpixel_pixels,
                red_area,
                green_area,
                blue_area,
                center,
                fractional_edge_pixels,
            ));
        }
        assert_eq!(observations.len(), 4);
        for (subpixel, red, green, blue, center, fractional_edge_pixels) in &observations {
            assert_eq!(
                *center, [255; 4],
                "white fill center at x shift {subpixel:.2}px"
            );
            assert!(
                (red - 1024.0).abs() <= 2.0
                    && (green - 1024.0).abs() <= 2.0
                    && (blue - 1024.0).abs() <= 2.0,
                "white fill area at x shift {subpixel:.2}px: RGB integrated pixel areas were {red:.4}, {green:.4}, {blue:.4}; expected 1024 within 2"
            );
            if *subpixel > 0.0 {
                assert!(
                    *fractional_edge_pixels > 0,
                    "white fill at x shift {subpixel:.2}px has no fractional edge pixels"
                );
            }
        }
        // Surface cells can be narrower than a pixel near a silhouette or
        // cone tip. Their two opposite edges must filter together, rather
        // than treating the cell as an unbounded half-plane.
        for (width_pixels, angle) in [
            (0.25_f64, 0.0),
            (0.5, 0.0),
            (1.0, 0.0),
            (0.25, std::f64::consts::FRAC_PI_4),
            (0.5, std::f64::consts::FRAC_PI_2 - 0.001),
        ] {
            let transform = SemanticWorldTransform3D::new(
                SemanticVec3::new(0.5 / 32.0, 0.0, 0.0),
                noon_core::SemanticRotation3D::from_axis_angle(
                    SemanticVec3::new(0.0, 0.0, 1.0),
                    angle,
                )
                .unwrap(),
                SemanticVec3::new(width_pixels / 32.0, 1.0, 1.0),
            )
            .unwrap();
            scene
                .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                    object: surface_object,
                    transform: transform.into(),
                })
                .unwrap();
            let (stats, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            assert_eq!(stats.geometry_bytes, 0);
            let area = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|rgba| f64::from(rgba[0]) / 255.0)
                .sum::<f64>();
            eprintln!(
                "Cairo thin-cell area: width_px={width_pixels:.2} angle={angle:.6} red={area:.4}"
            );
            assert!(
                (area - width_pixels * 32.0).abs() <= 1.0,
                "Cairo thin-cell area: width_px={width_pixels:.2}, area={area:.4}, expected={}",
                width_pixels * 32.0
            );
        }
    });
}

#[test]
fn cairo_curved_fill_preserves_perimeter_area_for_each_winding() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let adapter = match instance.request_adapter(&Default::default()).await {
            Ok(adapter) => adapter,
            Err(wgpu::RequestAdapterError::NotFound { .. }) => {
                eprintln!("skipping Cairo curved area: no adapter is available");
                return;
            }
            Err(error) => panic!("Cairo curved area adapter request failed: {error}"),
        };
        eprintln!("Cairo curved area adapter: {:?}", adapter.get_info());
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        // Each curved edge contributes four trapezoids. In the last case the
        // opposing insets each remove 288 square pixels and leave no fan kernel.
        for (controls, expected_area, opacities) in [
            ([-1.5, 0.5], 1504.0, &[1.0][..]),
            ([-0.25, 0.5], 904.0, &[1.0][..]),
            ([0.0, 0.5], 784.0, &[1.0, 0.45][..]),
            ([0.1, -0.1], 448.0, &[1.0, 0.45][..]),
        ] {
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            renderer.set_camera(
                &queue,
                Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(4.0, 4.0)).unwrap(),
            );
            let mut preparer = FramePreparer::new();
            let (store, node, _) =
                cairo_boundary_test_store(false, false, true, false, Some(controls));
            let mut index = SemanticExecutionIndex::new();
            let (compiled, _) = lower_semantic_execution(&store, &mut index)
                .unwrap()
                .into_parts();
            let object = index.execution_object_id(node).unwrap();
            let mut scene = SceneInstance::new(compiled);
            for &opacity in opacities {
                scene
                    .apply_execution_patch(&ExecutionPatch::SetStyle {
                        fill_paint: None,
                        object,
                        style: noon_core::Style {
                            fill: Some(Color::WHITE),
                            stroke: None,
                            stroke_width: 0.0,
                            opacity,
                            ..Default::default()
                        },
                    })
                    .unwrap();
                for mirror in [1.0, -1.0] {
                    for (axis, angle, area_scale) in [
                        (SemanticVec3::new(0.0, 0.0, 1.0), 0.0, 1.0),
                        (
                            SemanticVec3::new(0.0, 0.0, 1.0),
                            std::f64::consts::FRAC_PI_4,
                            1.0,
                        ),
                        (
                            SemanticVec3::new(0.0, 1.0, 0.0),
                            std::f64::consts::FRAC_PI_6,
                            std::f64::consts::FRAC_PI_6.cos(),
                        ),
                    ] {
                        for offset in [0.0, 0.25, 0.5, 0.75] {
                            let transform = SemanticWorldTransform3D::new(
                                SemanticVec3::new(offset / 32.0, 0.0, 0.0),
                                noon_core::SemanticRotation3D::from_axis_angle(axis, angle)
                                    .unwrap(),
                                SemanticVec3::new(mirror, 1.0, 1.0),
                            )
                            .unwrap();
                            scene
                                .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                                    object,
                                    transform: transform.into(),
                                })
                                .unwrap();
                            let (_, image) = render(
                                &device,
                                &queue,
                                &mut renderer,
                                &mut preparer,
                                &mut scene,
                                &target,
                            )
                            .unwrap();
                            let area: f64 = image
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .map(|p| f64::from(p[0]) / 255.0)
                                .sum();
                            let expected_area = expected_area * area_scale * f64::from(opacity);
                            eprintln!("Cairo curved area: controls={controls:?} opacity={opacity} mirror={mirror} angle={angle} offset={offset} area={area} expected={expected_area}");
                            assert!(
                                (area - expected_area).abs() <= 2.0,
                                "{area} versus {expected_area}"
                            );
                            let (stats, repeated) = render(
                                &device,
                                &queue,
                                &mut renderer,
                                &mut preparer,
                                &mut scene,
                                &target,
                            )
                            .unwrap();
                            assert_eq!(stats.bytes_uploaded(), 0);
                            assert_eq!(stats.rows_visited, 0);
                            assert_eq!(image, repeated);
                        }
                    }
                }
            }
        }
    });
}

#[test]
fn cairo_concave_planar_proxy_preserves_sloped_depth() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping Cairo planar proxy depth: no adapter is available");
            return;
        };
        eprintln!("Cairo planar proxy depth adapter: {:?}", adapter.get_info());
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();
        let (store, node, camera) =
            cairo_boundary_test_store(true, false, true, false, Some([0.1, -0.1]));
        let mut index = SemanticExecutionIndex::new();
        let (compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        let object = index.execution_object_id(node).unwrap();
        let mut scene = SceneInstance::new(compiled);
        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object,
                style: noon_core::Style {
                    fill: Some(Color::WHITE),
                    stroke: None,
                    ..Default::default()
                },
            })
            .unwrap();
        for angle in [-std::f64::consts::FRAC_PI_6, std::f64::consts::FRAC_PI_6] {
            scene
                .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                    object,
                    transform: SemanticWorldTransform3D::new(
                        SemanticVec3::ZERO,
                        noon_core::SemanticRotation3D::from_axis_angle(
                            SemanticVec3::new(0.0, 1.0, 0.0),
                            angle,
                        )
                        .unwrap(),
                        SemanticVec3::new(1.0, 1.0, 1.0),
                    )
                    .unwrap()
                    .into(),
                })
                .unwrap();
            let (_, image) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            let edge = pixel(&image, 77, 64);
            let background = [Color::GREEN.red, Color::GREEN.green, Color::GREEN.blue]
                .map(|channel| (channel * 255.0).round() as u8);
            if angle < 0.0 {
                // Projected right edge is x=64+16*cos(pi/6), covering 0.8564
                // of pixel 77. Its positive depth is nearer than the green plane.
                let coverage = 64.0 + 16.0 * std::f64::consts::FRAC_PI_6.cos() - 77.0;
                for (actual, background) in edge[..3].iter().zip(background) {
                    let expected =
                        f64::from(background) + (255.0 - f64::from(background)) * coverage;
                    assert!(
                        (f64::from(*actual) - expected).abs() <= 1.0,
                        "near face: {edge:?}"
                    );
                }
            } else {
                assert_eq!(edge[..3], background, "far face is occluded");
            }
            assert_eq!(edge[3], 255);
        }
        scene
            .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                object: index.execution_object_id(camera).unwrap(),
                transform: SemanticWorldTransform3D::new(
                    SemanticVec3::new(0.25, 0.0, 5.0),
                    noon_core::SemanticRotation3D::IDENTITY,
                    SemanticVec3::new(1.0, 1.0, 1.0),
                )
                .unwrap()
                .into(),
            })
            .unwrap();
        let (stats, _) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(
            stats.geometry_bytes, 0,
            "camera motion reuses the two mesh resources"
        );
        assert_eq!(stats.resident_meshes, 2);
    });
}

fn unit_grid() -> MeshResource {
    MeshResource::new(
        vec![
            SemanticVec3::new(-1., -1., 0.),
            SemanticVec3::new(-1., 1., 0.),
            SemanticVec3::new(1., -1., 0.),
            SemanticVec3::new(1., 1., 0.),
        ],
        None,
        vec![0, 2, 1, 2, 3, 1],
    )
    .unwrap()
    .with_grid_cells([1, 1])
    .unwrap()
}

#[test]
fn surface_reveal_interpolates_grid_rows_before_depth_and_rewinds_without_uploads() {
    pollster::block_on(async {
        let Ok(adapter) = wgpu::Instance::default()
            .request_adapter(&Default::default())
            .await
        else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();
        let mut store = SemanticStore::new();
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0. });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(projection(true)))
            .unwrap();
        camera.transform.translation.z = 5.;
        attach(&mut store, camera);

        let grid = store.insert_geometry_mesh(unit_grid());
        let mut background = SemanticObjectState::new(StoredGeometry::Resource(grid));
        background.style = opaque_style(Color::RED);
        attach(&mut store, background);
        // The widening top edge distinguishes interpolation of the U rows
        // from clipping the original triangles along their diagonal.
        let quad = unit_grid();
        let mut vertices = quad.positions().to_vec();
        vertices[3].x = 3.;
        let skewed = MeshResource::new(vertices, None, quad.indices().to_vec())
            .unwrap()
            .with_grid_cells([1, 1])
            .unwrap();
        let mut plane =
            SemanticObjectState::new(StoredGeometry::Resource(store.insert_geometry_mesh(skewed)));
        plane.style = opaque_style(Color::BLUE);
        plane.transform.orientation = noon_core::SemanticOrientation::Spatial(
            SemanticRotation3D::from_axis_angle(
                SemanticVec3::new(1., 0., 0.),
                std::f64::consts::FRAC_PI_4,
            )
            .unwrap(),
        );
        let surface = attach(&mut store, plane);
        let mut index = SemanticExecutionIndex::new();
        let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(0),
                object: index.execution_object_id(surface).unwrap(),
                property: Property::Reveal,
                values: TrackValues::Scalar { from: 0., to: 1. },
                timing: TrackTiming::new(0., 1., RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let mut scene = SceneInstance::new(compiled);
        let mut sample = |time| {
            scene.seek(time).unwrap();
            let (stats, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            if time != 0. {
                assert_eq!(stats.geometry_bytes, 0);
            }
            pixels
        };
        let start = sample(0.);
        let red = pixel(&start, 55, 56);
        let quarter = sample(0.25);
        let blue = pixel(&quarter, 46, 56);
        assert_ne!(blue, red);
        assert_eq!(pixel(&quarter, 58, 56), blue);
        assert_eq!(pixel(&quarter, 65, 56), red);
        assert_eq!(pixel(&sample(0.4), 65, 56), blue);
        let end = sample(1.);
        assert_eq!(pixel(&end, 80, 56), blue);
        assert_eq!(
            pixel(&end, 55, 72),
            red,
            "the far half stays behind the red plane"
        );
        assert_eq!(sample(0.25), quarter);
    });
}

#[test]
fn mesh_texture_maps_surface_parameters_and_keeps_pixels_resident_across_pose_edits() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        for (explicit, translucent) in [(false, false), (true, false), (false, true), (true, true)]
        {
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            let mut text = renderer.create_retained_text_state(&device, &queue);
            let mut preparer = RetainedFramePreparer::new();
            let (mut store, original, _) =
                cairo_boundary_test_store(false, false, false, true, None);
            store.detach_semantic_object(original).unwrap();
            // Unit U points to the right and unit V upwards. Image rows start at the top.
            let mesh = unit_grid();
            let mesh = if explicit {
                mesh.with_uvs(vec![[1., 0.], [1., 1.], [0., 0.], [0., 1.]])
                    .unwrap()
            } else {
                mesh
            };
            if translucent {
                let points = mesh
                    .positions()
                    .iter()
                    .map(|p| SemanticVec3::new(2. * p.x, 2. * p.y, p.x))
                    .collect();
                let crossing = store.insert_geometry_mesh(
                    MeshResource::new(points, None, mesh.indices().to_vec()).unwrap(),
                );
                let mut state = SemanticObjectState::new(StoredGeometry::Resource(crossing));
                state.style = opaque_style(Color::rgba(1., 1., 1., 0.5));
                attach(&mut store, state);
            }
            let geometry = store.insert_geometry_mesh(mesh);
            let mut colors = [
                [241, 10, 82, 255],
                [21, 248, 9, 255],
                [78, 16, 249, 255],
                [250, 236, 20, 255],
            ];
            if translucent {
                colors[1][3] = 128;
                colors[2][3] = 0;
            }
            let node = store
                .with_raster_image_rgba8(2, 2, colors.concat(), |store, handle| {
                    let mut panel = SemanticObjectState::new(StoredGeometry::Resource(geometry));
                    panel.style = opaque_style(Color::WHITE);
                    panel.style.fill = Some(SemanticPaint::Image(std::sync::Arc::new(
                        noon_core::ImagePaint::new(
                            handle,
                            noon_core::ImageMapping::default(),
                            noon_core::RasterImageSampling::Nearest,
                        ),
                    )));
                    Ok::<_, noon_core::RasterImageResourceError>(attach(store, panel))
                })
                .unwrap();
            let mut index = SemanticExecutionIndex::new();
            let (compiled, _) = lower_semantic_execution(&store, &mut index)
                .unwrap()
                .into_parts();
            let mut scene = SceneInstance::new(compiled);
            for (step, shift) in [0., 0.25, 0.].into_iter().enumerate() {
                let mut pose = SemanticWorldTransform3D::IDENTITY;
                pose.translation.x = shift;
                scene
                    .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                        object: index.execution_object_id(node).unwrap(),
                        transform: pose.into(),
                    })
                    .unwrap();
                let publication = scene.take_renderer_publication();
                let spatial = renderer
                    .prepare_spatial(&device, &queue, &publication)
                    .unwrap();
                let frame = preparer
                    .prepare_publication(
                        &device,
                        &publication,
                        TextDeviceMetrics::uniform(1.).unwrap(),
                    )
                    .unwrap();
                let upload = renderer.upload_retained(&device, &queue, &frame, &mut text);
                assert_eq!(
                    upload.images.pixel_bytes_uploaded,
                    if step == 0 { 16 } else { 0 }
                );
                if step > 0 && !translucent {
                    assert_eq!(spatial.geometry_bytes, 0);
                }
                let mut encoder = device.create_command_encoder(&Default::default());
                renderer
                    .encode_retained(
                        &mut encoder,
                        &target.view,
                        &frame,
                        &text,
                        wgpu::Color::BLACK,
                        None,
                    )
                    .unwrap();
                let image = target.read(&device, &queue, encoder);
                let dx = (shift * 32.) as u32;
                let expected = if explicit {
                    [colors[1], colors[0], colors[3], colors[2]]
                } else {
                    colors
                };
                for ((x, y), color) in [(48, 48), (80, 48), (48, 80), (80, 80)]
                    .into_iter()
                    .zip(expected)
                {
                    let actual = pixel(&image, x + dx, y);
                    if translucent {
                        let alpha = f32::from(color[3]) / 255.;
                        for i in 0..3 {
                            let sample = f32::from(color[i]) * alpha;
                            let expected = if x + dx < 64 {
                                sample + 127.5 * (1. - alpha)
                            } else {
                                127.5 + sample * 0.5
                            };
                            assert!(
                                actual[i].abs_diff(expected.round() as u8) <= 1,
                                "pixel {x},{y}: {actual:?} expected channel {i}={expected}"
                            );
                        }
                    } else {
                        assert_eq!(actual, color);
                    }
                }
            }
        }
    });
}

#[test]
fn crossing_wire_uses_pixel_depth_at_opaque_cairo_faces_and_their_shared_seam() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        renderer.set_camera(
            &queue,
            Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(4., 4.)).unwrap(),
        );
        let (mut store, original, _) = cairo_boundary_test_store(false, false, false, true, None);
        let mut cell = store
            .semantic_object_state_checked(original)
            .unwrap()
            .clone();
        cell.style = opaque_style(Color::WHITE);
        store.detach_semantic_object(original).unwrap();
        for x in [-0.5, 0.5] {
            cell.transform.translation.x = x + 0.5 / 32.;
            attach(&mut store, cell.clone());
        }
        // The first segment crosses the plane. The second is in front of the
        // shared subpixel seam. They share one mesh and hence one sorting center.
        let mesh = MeshResource::indexed(
            noon_core::MeshTopology::Lines,
            vec![
                SemanticVec3::new(-1., 0., -0.5),
                SemanticVec3::new(1., 0., 0.5),
                SemanticVec3::new(-1., 0.25, 0.1),
                SemanticVec3::new(1., 0.25, 0.1),
            ],
            None,
            vec![0, 1, 2, 3],
        )
        .unwrap();
        let handle = store.insert_geometry_mesh(mesh);
        let mut wire = SemanticObjectState::new(StoredGeometry::Resource(handle));
        wire.style = SemanticStyle {
            fill: None,
            stroke: Some(SemanticPaint::Solid(Color::RED)),
            stroke_width: 0.15,
            ..Default::default()
        };
        attach(&mut store, wire);
        let (compiled, _) = lower_semantic_execution(&store, &mut SemanticExecutionIndex::new())
            .unwrap()
            .into_parts();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut FramePreparer::new(),
            &mut SceneInstance::new(compiled),
            &target,
        )
        .unwrap();
        let red =
            [Color::RED.red, Color::RED.green, Color::RED.blue].map(|c| (c * 255.).round() as u8);
        assert_eq!(pixel(&pixels, 48, 64), [255; 4], "far part is hidden");
        assert_eq!(pixel(&pixels, 80, 64)[..3], red, "near part stays visible");
        assert_eq!(
            pixel(&pixels, 64, 56)[..3],
            red,
            "near wire covers the seam"
        );
    });
}

#[test]
fn deforming_cairo_cell_matches_independently_sampled_curvature_and_stroke() {
    pollster::block_on(async {
        let gpu = wgpu::Instance::default();
        let Ok(adapter) = gpu.request_adapter(&Default::default()).await else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let cell = |bottom| {
            let (store, node, _) =
                cairo_boundary_test_store(true, false, true, false, Some([bottom, 0.5]));
            let StoredGeometry::Resource(handle) = store
                .semantic_object_state_checked(node)
                .unwrap()
                .content
                .geometry()
                .unwrap()
            else {
                panic!("cell resource")
            };
            let Some(noon_core::GeometryResource::Mesh(mesh)) =
                store.geometry_resources().get(handle)
            else {
                panic!("cell mesh")
            };
            let mut index = SemanticExecutionIndex::new();
            let (scene, _) = lower_semantic_execution(&store, &mut index)
                .unwrap()
                .into_parts();
            (
                SceneInstance::new(scene),
                index.execution_object_id(node).unwrap(),
                mesh.clone(),
            )
        };
        let (mut scene, id, start) = cell(-0.5);
        let (_, _, end) = cell(-1.5);
        let (mut reference, _, _) = cell(-1.);
        let pair = noon_core::MeshMorph::between(&start, &end).unwrap();
        scene
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(1),
                object: id,
                property: Property::Morph,
                values: TrackValues::PreparedMorph {
                    from: 0.,
                    to: 1.,
                    geometry: noon_core::GeometryRef::MeshMorph(std::sync::Arc::new(pair)),
                    render_frame: None,
                    anchor_bases: None,
                    source_transform: noon_core::Transform2D::IDENTITY,
                },
                timing: TrackTiming::new(0., 1., RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let renderer = || {
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            (renderer, FramePreparer::new())
        };
        let (mut r, mut p) = renderer();
        let (_, expected) =
            render(&device, &queue, &mut r, &mut p, &mut reference, &target).unwrap();
        let (mut r, mut p) = renderer();
        let (_, initial) = render(&device, &queue, &mut r, &mut p, &mut scene, &target).unwrap();
        scene.seek(0.5).unwrap();
        let (stats, actual) = render(&device, &queue, &mut r, &mut p, &mut scene, &target).unwrap();
        assert_eq!(stats.geometry_bytes, 0);
        assert_ne!(initial, actual);
        assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1));
    });
}

#[test]
fn adjacent_cairo_cells_blend_independent_pixel_coverage_without_reupload() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping adjacent Cairo fill qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let camera = Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(4.0, 4.0)).unwrap();
        renderer.set_camera(&queue, camera);
        let mut preparer = FramePreparer::new();
        let (mut store, original, _) = cairo_boundary_test_store(false, false, false, true, None);
        let mut cell = store
            .semantic_object_state_checked(original)
            .unwrap()
            .clone();
        cell.style = opaque_style(Color::WHITE);
        store.detach_semantic_object(original).unwrap();
        // Both cells share one immutable mesh. Their common boundary passes
        // through the center of a pixel, where each covers exactly one half.
        for x in [-0.5, 0.5] {
            cell.transform.translation.x = x + 0.5 / 32.0;
            attach(&mut store, cell.clone());
        }
        let mut index = SemanticExecutionIndex::new();
        let (compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        let mut scene = SceneInstance::new(compiled);
        let (first, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(first.resident_meshes, 1);
        assert_eq!(first.resident_instances, 2);
        let common_edge = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        eprintln!("adjacent Cairo half-pixel edge: {common_edge:?}");
        // Cairo paints independent face coverage with source-over: .5 over
        // .5 gives .75. A geometric sample union incorrectly produces white.
        for channel in &common_edge[..3] {
            assert!(
                (190..=193).contains(channel),
                "adjacent Cairo coverage: {common_edge:?}"
            );
        }
        assert_eq!(common_edge[3], 255);
        assert_eq!(pixel(&pixels, WIDTH / 2 - 4, HEIGHT / 2), [255; 4]);
        assert_eq!(pixel(&pixels, WIDTH / 2 + 4, HEIGHT / 2), [255; 4]);
        let (clean, repeated) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(clean.bytes_uploaded(), 0);
        assert_eq!(clean.rows_visited, 0);
        assert_eq!(repeated, pixels);
    });
}

#[test]
fn cairo_mesh_boundary_has_fractional_subpixel_coverage_and_respects_occlusion() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!(
                "skipping Cairo boundary coverage GPU qualification: no adapter is available"
            );
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let camera = Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(4.0, 4.0)).unwrap();
        renderer.set_camera(&queue, camera);
        let mut preparer = FramePreparer::new();
        let (mut scene, surface_object) = cairo_boundary_test_scene(false, false, false);

        let mut coverage_profiles = Vec::new();
        for subpixel in [0.0_f64, 0.25, 0.5, 0.75] {
            let transform = SemanticWorldTransform3D::new(
                SemanticVec3::new(subpixel / 32.0, 0.0, 0.0),
                noon_core::SemanticRotation3D::IDENTITY,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap();
            scene
                .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                    object: surface_object,
                    transform: transform.into(),
                })
                .unwrap();
            let (_, pixels) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            let profile: Vec<u8> = (78..=82)
                .map(|x| pixel(&pixels, x, HEIGHT / 2)[0])
                .collect();
            assert!(
                profile.iter().any(|value| *value > 0),
                "thin Cairo boundary remains visible at {subpixel}px: {profile:?}"
            );
            assert!(
                profile.iter().any(|value| (1..255).contains(value)),
                "thin Cairo boundary has fractional pixel coverage at {subpixel}px: {profile:?}"
            );
            if subpixel == 0.5 {
                assert!(
                    profile[2] > 0,
                    "the centered subpixel stroke contributes at its pixel center: {profile:?}"
                );
            }
            coverage_profiles.push(profile);
        }
        assert!(
            coverage_profiles.windows(2).all(|pair| {
                let left_sum: u16 = pair[0].iter().map(|value| u16::from(*value)).sum();
                let right_sum: u16 = pair[1].iter().map(|value| u16::from(*value)).sum();
                left_sum.abs_diff(right_sum) <= 48
            }),
            "integrated edge coverage changes continuously across subpixel placements: {coverage_profiles:?}"
        );
        assert!(
            coverage_profiles.windows(2).any(|pair| pair[0] != pair[1]),
            "subpixel motion redistributes coverage between neighboring pixels"
        );

        let (mut sloped, _) = cairo_boundary_test_scene(false, true, false);
        let mut sloped_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        sloped_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        sloped_renderer.set_camera(&queue, camera);
        let mut sloped_preparer = FramePreparer::new();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut sloped_renderer,
            &mut sloped_preparer,
            &mut sloped,
            &target,
        )
        .unwrap();
        let sloped_profile: Vec<_> = (77..=82).map(|x| pixel(&pixels, x, 64)).collect();
        for x in [79, 80] {
            let edge_pixel = pixel(&pixels, x, 64);
            assert!(
                edge_pixel[..3]
                    .iter()
                    .all(|channel| (1..255).contains(channel)),
                "sloped unlit mesh keeps fractional white boundary coverage at ({x},64): {edge_pixel:?}; scanline {sloped_profile:?}"
            );
        }

        let (mut occluded, surface_object) = cairo_boundary_test_scene(true, false, false);
        let mut occlusion_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        occlusion_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        occlusion_renderer.set_camera(&queue, camera);
        let mut occlusion_preparer = FramePreparer::new();
        let transform = SemanticWorldTransform3D::new(
            SemanticVec3::new(0.5 / 32.0, 0.0, 0.0),
            noon_core::SemanticRotation3D::IDENTITY,
            SemanticVec3::new(1.0, 1.0, 1.0),
        )
        .unwrap();
        occluded
            .apply_execution_patch(&ExecutionPatch::SetSemanticTransform {
                object: surface_object,
                transform: transform.into(),
            })
            .unwrap();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut occlusion_renderer,
            &mut occlusion_preparer,
            &mut occluded,
            &target,
        )
        .unwrap();
        let hidden_border = pixel(&pixels, 80, 64);
        assert!(
            hidden_border[..3]
                .iter()
                .zip([Color::GREEN.red, Color::GREEN.green, Color::GREEN.blue])
                .all(|(actual, expected)| (f32::from(*actual) - expected * 255.0).abs() < 3.0),
            "opaque foreground occluder hides the Cairo mesh border: {hidden_border:?}"
        );

        let (mut curved, _) = cairo_boundary_test_scene(false, false, true);
        let mut curved_renderer = GpuRenderer::new(&device, &queue, FORMAT);
        curved_renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        curved_renderer.set_camera(&queue, camera);
        let mut curved_preparer = FramePreparer::new();
        let (_, pixels) = render(
            &device,
            &queue,
            &mut curved_renderer,
            &mut curved_preparer,
            &mut curved,
            &target,
        )
        .unwrap();
        let bulge_fill = pixel(&pixels, 64, 96);
        assert!(
            bulge_fill[..3].iter().any(|channel| *channel > 8),
            "opaque Cairo fill reaches the interior of the retained-control bulge: {bulge_fill:?}"
        );
        let below_outline = pixel(&pixels, 64, 109);
        assert!(
            below_outline[..3].iter().all(|channel| *channel <= 2),
            "the curved fill and boundary stay inside the retained-control outline: {below_outline:?}"
        );
        for x in [63, 64, 65] {
            let profile: Vec<_> = (102..=105).map(|y| pixel(&pixels, x, y)).collect();
            assert!(
                profile.iter().any(|pixel| pixel[..3].iter().all(|channel| (1..255).contains(channel))),
                "curved Cairo boundary remains continuously visible with fractional coverage near its midpoint at x={x}: {profile:?}"
            );
        }
    });
}

#[test]
fn mesh_fill_and_stroke_changes_preserve_residency_atomically() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping spatial mesh GPU qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let (mut scene, index, near_node, _, _) = build_scene(false, false, false);
        let near_object = index.execution_object_id(near_node).unwrap();
        let original_style = scene
            .frame()
            .objects
            .iter()
            .find(|row| row.id == near_object)
            .unwrap()
            .style;

        let initial_publication = scene.take_renderer_publication();
        let initial = renderer
            .prepare_spatial(&device, &queue, &initial_publication)
            .unwrap();
        assert_eq!(initial.resident_meshes, 1);
        assert_eq!(initial.resident_instances, 2);
        drop(initial_publication);

        let mut no_fill = original_style;
        no_fill.fill = None;
        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: near_object,
                style: no_fill,
            })
            .unwrap();
        let no_fill_publication = scene.take_renderer_publication();
        let no_fill_stats = renderer
            .prepare_spatial(&device, &queue, &no_fill_publication)
            .unwrap();
        assert_eq!(
            no_fill_stats.resident_meshes, 1,
            "the other user retains the mesh"
        );
        assert_eq!(
            no_fill_stats.resident_instances, 1,
            "fill-less mesh has no draw row"
        );
        assert_eq!(no_fill_stats.geometry_bytes, 0);
        drop(no_fill_publication);

        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: near_object,
                style: original_style,
            })
            .unwrap();
        let restored_publication = scene.take_renderer_publication();
        let restored = renderer
            .prepare_spatial(&device, &queue, &restored_publication)
            .unwrap();
        assert_eq!(restored.resident_meshes, 1);
        assert_eq!(restored.resident_instances, 2);
        assert_eq!(
            restored.geometry_bytes, 0,
            "restoring fill reuses the mesh retained by the other instance"
        );
        drop(restored_publication);

        let mut stroked = original_style;
        stroked.stroke = Some(Color::WHITE);
        stroked.stroke_width = 1.0;
        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: near_object,
                style: stroked,
            })
            .unwrap();
        let stroke_publication = scene.take_renderer_publication();
        let stroke_stats = renderer
            .prepare_spatial(&device, &queue, &stroke_publication)
            .unwrap();
        assert_eq!(stroke_stats.rows_visited, 1);
        assert!(
            stroke_stats.geometry_bytes > 0,
            "boundary geometry is derived once"
        );
        assert_eq!(stroke_stats.resident_meshes, 1);
        let retry = renderer
            .prepare_spatial(&device, &queue, &stroke_publication)
            .unwrap();
        assert_eq!(retry.bytes_uploaded(), 0);
        drop(stroke_publication);

        scene
            .apply_execution_patch(&ExecutionPatch::SetStyle {
                fill_paint: None,
                object: near_object,
                style: original_style,
            })
            .unwrap();
        let valid_retry = scene.take_renderer_publication();
        let retry_stats = renderer
            .prepare_spatial(&device, &queue, &valid_retry)
            .unwrap();
        assert_eq!(retry_stats.resident_meshes, 1);
        assert_eq!(retry_stats.resident_instances, 2);
        assert_eq!(retry_stats.geometry_bytes, 0);
    });
}

#[test]
fn mesh_deformation_crosses_a_depth_occluder_and_scrubs_without_geometry_uploads() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut preparer = FramePreparer::new();
        let (mut scene, index, near, _, _) = build_scene(false, true, false);
        for id in [0, 1] {
            scene
                .apply_execution_patch(&ExecutionPatch::RemoveTrack(TrackId::new(id)))
                .unwrap();
        }
        let start = mesh();
        let mut points = start.positions().to_vec();
        // The left corner crosses behind the fixed blue triangle; the right stays in front.
        points[0].z = -4.;
        let end = MeshResource::new(points, None, start.indices().to_vec()).unwrap();
        let pair = noon_core::MeshMorph::between(&start, &end).unwrap();
        scene
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(2),
                object: index.execution_object_id(near).unwrap(),
                property: Property::Morph,
                values: TrackValues::PreparedMorph {
                    from: 0.,
                    to: 1.,
                    geometry: noon_core::GeometryRef::MeshMorph(std::sync::Arc::new(pair)),
                    render_frame: None,
                    anchor_bases: None,
                    source_transform: noon_core::Transform2D::IDENTITY,
                },
                timing: TrackTiming::new(0., 1., RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();
        let mut sample = |t| {
            scene.seek(t).unwrap();
            render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap()
        };
        let (_, first) = sample(0.);
        let (stats, half) = sample(0.5);
        let (_, last) = sample(1.);
        let (rewind, repeated) = sample(0.5);
        let red = |image: &[u8]| {
            image
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] > p[2].saturating_add(40))
                .count()
        };
        assert!(red(&first) > red(&half) && red(&half) > red(&last) && red(&last) > 0);
        assert_eq!(half, repeated);
        assert_eq!((stats.geometry_bytes, rewind.geometry_bytes), (0, 0));
        assert_eq!(stats.instance_bytes, 128);
    });
}

#[test]
fn many_shared_meshes_upload_only_the_changed_instance_and_batch_one_draw() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance.request_adapter(&Default::default()).await else {
            eprintln!("skipping spatial mesh locality qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let target = Target::new(&device);
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let mut frame_preparer = FramePreparer::new();
        let mut runtime = build_many_mesh_scene(600);

        let initial_publication = runtime.take_renderer_publication();
        let initial = renderer
            .prepare_spatial(&device, &queue, &initial_publication)
            .unwrap();
        assert_eq!(initial.resident_meshes, 1);
        assert_eq!(initial.resident_instances, 600);
        assert!(initial.geometry_bytes > 0);
        drop(initial_publication);

        let clean_publication = runtime.take_renderer_publication();
        let clean = renderer
            .prepare_spatial(&device, &queue, &clean_publication)
            .unwrap();
        assert_eq!(clean.bytes_uploaded(), 0);
        assert_eq!(clean.rows_visited, 0);
        drop(clean_publication);

        runtime.advance_to(0.5).unwrap();
        let moved_publication = runtime.take_renderer_publication();
        let moved = renderer
            .prepare_spatial(&device, &queue, &moved_publication)
            .unwrap();
        assert_eq!(moved.rows_visited, 1, "only the animated row is staged");
        assert_eq!(moved.geometry_bytes, 0, "mesh buffers remain resident");
        assert_eq!(
            moved.instance_bytes, 128,
            "one 128-byte instance is written"
        );
        assert_eq!(
            moved.camera_bytes, 0,
            "the unchanged camera uniform is retained"
        );
        assert_eq!(moved.resident_meshes, 1);
        assert_eq!(moved.resident_instances, 600);

        let prepared = frame_preparer
            .prepare_incremental(moved_publication.frame(), moved_publication.changes())
            .unwrap();
        renderer.upload(&device, &queue, &prepared);
        let mut encoder = device.create_command_encoder(&Default::default());
        let draw = renderer.encode(&mut encoder, &target.view, &prepared, wgpu::Color::BLACK);
        target.read(&device, &queue, encoder);
        assert_eq!(
            draw.draw_calls, 1,
            "contiguous shared-mesh instances batch together"
        );
        assert_eq!(draw.instances_drawn, 600);
    });
}

use noon_core::Vec2;

#[test]
fn translucent_faces_sort_after_opaque_geometry_and_reorder_on_pose_changes() {
    pollster::block_on(async {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
        else {
            eprintln!("skipping spatial face qualification: no adapter is available");
            return;
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
        renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
        let target = Target::new(&device);
        let mut preparer = FramePreparer::new();
        let (mut scene, index, near, _, far) = build_scene(false, false, false);
        for node in [near, far] {
            let object = index.execution_object_id(node).unwrap();
            let mut style = scene
                .frame()
                .objects
                .iter()
                .find(|row| row.id == object)
                .unwrap()
                .style;
            style.opacity = 0.5;
            scene
                .apply_execution_patch(&ExecutionPatch::SetStyle {
                    fill_paint: None,
                    object,
                    style,
                })
                .unwrap();
        }
        scene.seek(0.0).unwrap();
        let (initial, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        let first = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            first[0] > first[2],
            "near red face must blend after far blue: {first:?}"
        );
        assert_eq!(initial.resident_meshes, 1);
        scene.seek(1.0).unwrap();
        let (moved, pixels) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        let second = pixel(&pixels, WIDTH / 2, HEIGHT / 2);
        assert!(
            second[2] > second[0],
            "blue must blend after red moved behind it: {second:?}"
        );
        assert_eq!(moved.geometry_bytes, 0);
        scene.seek(0.0).unwrap();
        let (_, replayed) = render(
            &device,
            &queue,
            &mut renderer,
            &mut preparer,
            &mut scene,
            &target,
        )
        .unwrap();
        assert_eq!(pixel(&replayed, WIDTH / 2, HEIGHT / 2), first);
        let settled = scene.take_renderer_publication();
        assert_eq!(
            renderer
                .prepare_spatial(&device, &queue, &settled)
                .unwrap()
                .bytes_uploaded(),
            0
        );
    });
}

#[test]
fn crossing_translucent_meshes_blend_by_pixel_depth_and_respect_an_opaque_occluder() {
    pollster::block_on(async {
        let Ok(adapter) = wgpu::Instance::default()
            .request_adapter(&Default::default())
            .await
        else {
            return;
        };
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        for (stroked, multisample) in [(false, false), (true, false), (true, true)] {
            let mut renderer = GpuRenderer::new(&device, &queue, FORMAT);
            renderer.set_viewport(&device, &queue, WIDTH, HEIGHT);
            let target = Target::new(&device);
            let mut preparer = FramePreparer::new();
            let mut store = SemanticStore::new();
            let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
            camera.set_role(SemanticObjectRole::Camera3D);
            camera
                .set_camera_projection(Some(projection(true)))
                .unwrap();
            camera.transform.translation.z = 5.;
            attach(&mut store, camera);
            for (slope, offset, color, extent, alpha) in [
                (-0.5, 0., Color::rgb(1., 0., 0.), 2., 0.5),
                (0.5, 0., Color::rgb(0., 0., 1.), 2., 0.5),
                (0., 1., Color::rgb(0., 1., 0.), 0.25, 1.0),
            ] {
                // The center vertex makes these general indexed meshes. Both translucent
                // surfaces have the same centroid but exchange depth across the image.
                let points = [
                    (-extent, -extent),
                    (extent, -extent),
                    (extent, extent),
                    (-extent, extent),
                    (0., 0.),
                ];
                let mesh = MeshResource::new(
                    points
                        .map(|(x, y)| SemanticVec3::new(x, y, x * slope + offset))
                        .to_vec(),
                    None,
                    vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4],
                )
                .unwrap();
                let handle = store.insert_geometry_mesh(mesh);
                let mut state = SemanticObjectState::new(StoredGeometry::Resource(handle));
                state.style = opaque_style(color);
                state.style.fill_opacity = alpha;
                if stroked && slope < 0. {
                    state.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
                    state.style.stroke_width = 0.25;
                }
                attach(&mut store, state);
            }
            // Nine coplanar fragments exceed the register sort's eight slots.
            // Paint the backmost layer red so truncation and reversed ties are observable.
            let deep = stroked && !multisample;
            if deep {
                let triangle = store.insert_geometry_mesh(mesh());
                for layer in 0..9 {
                    let mut sheet = SemanticObjectState::new(StoredGeometry::Resource(triangle));
                    sheet.style = opaque_style(if layer == 0 {
                        Color::rgb(1., 0., 0.)
                    } else {
                        Color::rgb(0., 0., 1.)
                    });
                    sheet.style.fill_opacity = 0.125;
                    sheet.transform.translation = SemanticVec3::new(0., 2.6, 0.);
                    attach(&mut store, sheet);
                }
            }
            if multisample {
                // A retained world path selects the shared multisampled scene target.
                let mut path = SemanticObjectState::new(StoredGeometry::Rectangle {
                    size: Vec2::new(0.1, 0.1),
                });
                path.transform = SemanticWorldTransform3D {
                    translation: SemanticVec3::new(2.1, 2.1, -0.2),
                    ..SemanticWorldTransform3D::IDENTITY
                }
                .into();
                path.style = opaque_style(Color::WHITE);
                attach(&mut store, path);
            }
            let (compiled, _) =
                lower_semantic_execution(&store, &mut SemanticExecutionIndex::new())
                    .unwrap()
                    .into_parts();
            let mut scene = SceneInstance::new(compiled);
            scene.seek(0.).unwrap();
            let (_, image) = render(
                &device,
                &queue,
                &mut renderer,
                &mut preparer,
                &mut scene,
                &target,
            )
            .unwrap();
            for (x, front, back) in [(40, 0, 2), (88, 2, 0)] {
                let color = pixel(&image, x, 64);
                assert!(
                    color[front].abs_diff(128) <= 1 && color[back].abs_diff(64) <= 1,
                    "x={x}: {color:?}"
                );
            }
            assert_eq!(pixel(&image, 64, 64), [0, 255, 0, 255]);
            if deep {
                let pixel = pixel(&image, 64, 8);
                let transmission = (1. - 32. / 255_f64).powi(8);
                assert!(
                    pixel[0].abs_diff((32. * transmission).round() as u8) <= 1
                        && pixel[2].abs_diff((255. * (1. - transmission)).round() as u8) <= 1,
                    "nine coplanar layers: {pixel:?}"
                );
            }
        }
    });
}
