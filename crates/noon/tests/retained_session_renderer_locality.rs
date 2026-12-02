use noon::{example_scenes::retained_locality, RateFunction, TrackTiming};
use noon_core::Vec2;
use noon_render_wgpu::{text::TextDeviceMetrics, GpuRenderer, RetainedFramePreparer};

#[test]
fn one_typed_session_edit_stays_local_through_retained_upload() {
    let (scene, objects) = retained_locality::scene().expect("large sparse scene must build");
    let object_count = retained_locality::OBJECT_COUNT;
    let changed_index = retained_locality::TARGET_INDEX;

    let mut session = scene
        .into_execution()
        .expect("large scene must lower into one execution session");
    // This backend verifies renderer writes and command encoding, not GPU execution.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut renderer = GpuRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut text_state = renderer.create_retained_text_state(&device, &queue);
    let mut preparer = RetainedFramePreparer::new();
    let metrics = TextDeviceMetrics::uniform(100.0).unwrap();
    let visible_candidates = [changed_index];
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("retained locality test target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());

    {
        let initial = session.session_mut().take_renderer_publication();
        let prepared = preparer
            .prepare_publication_visible(&device, &initial, &visible_candidates, metrics)
            .expect("initial publication must prepare");
        assert_eq!(prepared.stats.semantic_objects, object_count);
        let upload = renderer.upload_retained(&device, &queue, &prepared, &mut text_state);
        assert!(upload.geometry.bytes_uploaded > 0);
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer
            .encode_retained(
                &mut encoder,
                &target_view,
                &prepared,
                &text_state,
                wgpu::Color::BLACK,
                None,
            )
            .expect("initial visible projection must encode");
        queue.submit([encoder.finish()]);
    }

    let mut verify_local_upload = |publication: noon_runtime::RendererPublication<'_>| {
        assert_eq!(publication.frame().objects.len(), object_count);
        assert_eq!(publication.changes().object_indices(), &[changed_index]);

        let prepared = preparer
            .prepare_publication_visible(&device, &publication, &visible_candidates, metrics)
            .expect("local publication must prepare incrementally");
        assert_eq!(prepared.stats.semantic_objects, object_count);
        assert_eq!(prepared.geometry_stats().full_rebuilds, 0);
        assert_eq!(prepared.geometry_stats().instances_repacked, 1);
        assert_eq!(prepared.geometry_stats().dirty_instance_count, 1);

        let upload = renderer.upload_retained(&device, &queue, &prepared, &mut text_state);
        assert_eq!(
            upload.geometry.bytes_uploaded,
            std::mem::size_of::<noon_render_wgpu::CircleInstance>(),
            "only the changed circle should be uploaded"
        );
        assert_eq!(upload.text.bytes_uploaded, 0);
        assert_eq!(upload.images.pixel_bytes_uploaded, 0);
        assert_eq!(upload.images.instance_bytes_uploaded, 0);

        let mut encoder = device.create_command_encoder(&Default::default());
        let draws = renderer
            .encode_retained(
                &mut encoder,
                &target_view,
                &prepared,
                &text_state,
                wgpu::Color::BLACK,
                None,
            )
            .expect("local visible projection must encode");
        assert_eq!(
            draws.instances_drawn(),
            1,
            "one visible circle should be submitted"
        );
        queue.submit([encoder.finish()]);
    };

    for edit in 0..64 {
        let translation_x = 0.75 + edit as f64 * 0.01;
        let translation = Vec2::new(translation_x as f32, -0.25);
        session
            .scene_mut()
            .set_translation(&objects[changed_index], translation_x, -0.25)
            .expect("one live edit must publish");

        verify_local_upload(session.session_mut().take_renderer_publication());

        let effective = session
            .scene()
            .effective(&objects[changed_index])
            .expect("live query must resolve the changed identity");
        assert_eq!(effective.transform.translation, translation);
    }

    let mover = &objects[changed_index];
    let start = session
        .scene()
        .authored(mover)
        .unwrap()
        .transform
        .translation;
    let timing = TrackTiming::new(0.0, 1.0, RateFunction::Linear);
    let movement = session
        .scene_mut()
        .declare_move(mover, (start.x, start.y), (3.0, 0.0), timing)
        .unwrap();
    assert_eq!(session.begin_drawing_preview().unwrap(), Some(1.0));
    session.play_authoring_preview().unwrap();
    session.tick_authoring_preview(10_000.0).unwrap();
    assert_eq!(session.tick_authoring_preview(10_750.0).unwrap().time, 0.75);
    verify_local_upload(session.session_mut().take_renderer_publication());
    session.pause_authoring_preview(10_750.0).unwrap();

    let finish = session
        .scene_mut()
        .edit_planar_track(&movement, timing, Some((4.0, 1.0)))
        .unwrap()
        .unwrap();
    verify_local_upload(session.session_mut().take_renderer_publication());

    session.seek_authoring_preview(0.25).unwrap();
    verify_local_upload(session.session_mut().take_renderer_publication());
    finish.reverse(session.scene_mut()).unwrap();
    verify_local_upload(session.session_mut().take_renderer_publication());

    session.show_authoring_layout().unwrap();
    verify_local_upload(session.session_mut().take_renderer_publication());
    assert!(session
        .session_mut()
        .take_frame_changes()
        .object_indices()
        .is_empty());
}
