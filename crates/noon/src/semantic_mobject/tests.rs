use super::*;
use crate::{Scene, UnsupportedAuthoringOperation};

#[test]
fn authored_stroke_flow_edits_only_the_selected_vector_style() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::line(-2.0, 0.0, 2.0, 0.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    let initial = noon_core::StrokeFlow::new(0.25, 0.75, -0.5).unwrap();
    options.set_stroke_flow(Some(initial));
    let mut line = scene.geometry(options).unwrap();
    let other = scene
        .geometry(ManimGeometryOptions::circle(1.0).unwrap())
        .unwrap();
    let before = line.state().unwrap();
    let other_before = other.state().unwrap();
    let id = line.node_id();
    assert_eq!(line.stroke_flow().unwrap(), Some(initial));

    let target = noon_core::StrokeFlow::new(0.25, 0.75, 1.5).unwrap();
    line.set_stroke_flow(Some(target)).unwrap();
    let mut expected = before.clone();
    expected.style.stroke_flow = Some(target);
    assert_eq!(line.state().unwrap(), expected);
    assert_eq!(line.node_id(), id);
    assert_eq!(other.state().unwrap(), other_before);

    line.set_stroke_flow(None).unwrap();
    expected.style.stroke_flow = None;
    assert_eq!(line.state().unwrap(), expected);
}

#[test]
fn live_stroke_flow_edits_publish_without_replacing_geometry_or_other_objects() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::line(-2.0, 0.0, 2.0, 0.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    let line = scene.geometry(options).unwrap();
    let other = scene.circle(0.5).unwrap();
    scene.add(&line).unwrap();
    scene.add(&other).unwrap();
    let original = line.state().unwrap();
    let other_original = other.state().unwrap();
    let mut running = scene.into_execution().unwrap();
    let id = running
        .session()
        .execution_object_id(line.node_id())
        .unwrap();
    let other_style = running.scene().effective(&other).unwrap().style;
    let first = noon_core::StrokeFlow::new(0.25, 0.75, -0.5).unwrap();
    let second = noon_core::StrokeFlow::new(0.25, 0.75, 1.5).unwrap();

    for flow in [Some(first), Some(second), None] {
        running.scene_mut().set_stroke_flow(&line, flow).unwrap();
        let mut expected = original.clone();
        expected.style.stroke_flow = flow;
        assert_eq!(line.state().unwrap(), expected);
        assert_eq!(
            running.session().execution_object_id(line.node_id()),
            Some(id)
        );
        assert_eq!(
            running.scene().effective(&line).unwrap().style.stroke_flow,
            flow
        );
        assert_eq!(other.state().unwrap(), other_original);
        assert_eq!(
            running.scene().effective(&other).unwrap().style,
            other_style
        );
    }
}

#[test]
fn arrow_constructor_patterns_only_the_shaft() {
    let scene = Scene::new();
    let mut options = crate::ManimArrowOptions::double_arrow(-2.0, 0.0, 2.0, 0.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    let flow = noon_core::StrokeFlow::new(0.25, 0.75, 0.0).unwrap();
    options.set_stroke_flow(Some(flow));
    let arrow = crate::ManimArrow::create(Rc::clone(scene.integration_store()), options).unwrap();
    assert_eq!(arrow.shaft().stroke_flow().unwrap(), Some(flow));
    assert_eq!(arrow.end_tip().stroke_flow().unwrap(), None);
    assert_eq!(arrow.start_tip().unwrap().stroke_flow().unwrap(), None);
}

#[test]
fn stroke_flow_constructor_rejections_preserve_identity_revision_and_resources() {
    let mut scene = Scene::new();
    let revision = scene.revision();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .stats();
    let path = VectorPath::new()
        .move_to(Vec2::ZERO)
        .line_to(Vec2::new(0.2, 0.0))
        .line_to(Vec2::new(0.2, 0.2))
        .line_to(Vec2::new(0.0, 0.2))
        .close();
    // Requested 0.3 spacing exceeds 0.29 diameter, but three fitted repeats on
    // this 0.8 contour would overlap. Reject before the path resource publishes.
    let mut crowded = ManimGeometryOptions::path(path.clone()).unwrap();
    crowded.set_stroke_width_mode("scale_with_object").unwrap();
    crowded.set_stroke_width(0.29).unwrap();
    crowded.set_stroke_flow(noon_core::StrokeFlow::dots(0.3, 0.0));

    let mut screen = ManimGeometryOptions::line(0.0, 0.0, 1.0, 0.0).unwrap();
    screen.set_stroke_flow(noon_core::StrokeFlow::new(0.25, 0.25, 0.0));
    let mut sketch = screen.clone();
    sketch.set_stroke_width_mode("scale_with_object").unwrap();
    sketch.set_sketch_stroke(Color::WHITE, 1.0, 0).unwrap();
    let mut morph = ManimGeometryOptions::path(path.clone().with_morph_target(path)).unwrap();
    morph.set_stroke_width_mode("scale_with_object").unwrap();
    morph.set_stroke_flow(noon_core::StrokeFlow::new(0.25, 0.25, 0.0));

    for options in [crowded, screen, sketch, morph] {
        assert!(matches!(
            scene.geometry(options),
            Err(AuthoringError::Unsupported(
                UnsupportedAuthoringOperation::StrokeFlowContent
            ))
        ));
        assert_eq!(scene.revision(), revision);
        assert_eq!(
            scene
                .integration_store()
                .borrow()
                .geometry_resources()
                .stats(),
            resources
        );
    }
}

#[test]
fn stroke_flow_style_rejections_are_atomic_detached_cold_and_live() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::line(0.0, 0.0, 2.0, 0.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    options.set_stroke_width(0.1).unwrap();
    options.set_stroke_flow(noon_core::StrokeFlow::dots(0.3, -0.25));
    let mut line = scene.geometry(options).unwrap();
    let before = line.state().unwrap();
    let revision = scene.revision();
    assert!(line.set_stroke_width(0.31).is_err());
    assert!(line.set_stroke_width_mode("screen_space").is_err());
    assert!(scene.set_stroke_width(&line, 0.31).is_err());
    assert_eq!(line.state().unwrap(), before);
    assert_eq!(scene.revision(), revision);

    scene.add(&line).unwrap();
    let mut running = scene.into_execution().unwrap();
    let publication = running.session().publication_context();
    let effective = running.scene().effective(&line).unwrap();
    assert!(running.scene_mut().set_stroke_width(&line, 0.31).is_err());
    assert!(running
        .scene_mut()
        .set_stroke_flow(&line, noon_core::StrokeFlow::dots(0.05, 2.0),)
        .is_err());
    assert_eq!(running.session().publication_context(), publication);
    assert_eq!(running.scene().effective(&line).unwrap(), effective);
    assert_eq!(line.state().unwrap(), before);
    running
        .scene_mut()
        .set_stroke_flow(&line, noon_core::StrokeFlow::dots(0.3, 2.0))
        .unwrap();
    assert_eq!(
        running
            .scene()
            .effective(&line)
            .unwrap()
            .style
            .stroke_flow
            .unwrap()
            .phase(),
        2.0
    );
}

#[test]
fn stroke_flow_shape_morph_rejects_before_animation_publication() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::circle(1.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    options.set_stroke_flow(noon_core::StrokeFlow::new(0.25, 0.25, 0.0));
    let source = scene.geometry(options).unwrap();
    let mut options = ManimGeometryOptions::rectangle(1.0, 1.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    options.set_stroke_flow(noon_core::StrokeFlow::new(0.25, 0.25, 1.0));
    let target = scene.geometry(options).unwrap();
    scene.add(&source).unwrap();
    let mut running = scene.into_execution().unwrap();
    let publication = running.session().publication_context();
    let state = source.state().unwrap();
    let rows = running.session().frame().objects.clone();
    assert!(running
        .live()
        .declare_and_activate_transform_to(
            &source,
            &target,
            crate::AnimationOptions::new().run_time(1.0),
        )
        .is_err());
    assert_eq!(running.session().publication_context(), publication);
    assert_eq!(source.state().unwrap(), state);
    assert_eq!(running.session().frame().objects, rows);
}

#[test]
fn dotted_width_targets_reject_before_activation_even_when_cleared_or_respaced() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::line(0.0, 0.0, 2.0, 0.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    options.set_stroke_width(0.1).unwrap();
    options.set_stroke_flow(noon_core::StrokeFlow::dots(0.2, 0.0));
    let source = scene.geometry(options).unwrap();
    let targets = [None, noon_core::StrokeFlow::dots(0.5, 1.0)].map(|flow| {
        let mut target = source.target_editor().unwrap();
        target.set_stroke_flow(flow).unwrap();
        target.set_stroke_width(0.3).unwrap();
        target
    });
    scene.add(&source).unwrap();
    let mut running = scene.into_execution().unwrap();
    let publication = running.session().publication_context();
    let state = source.state().unwrap();
    let rows = running.session().frame().objects.clone();
    for target in &targets {
        assert!(running
            .live()
            .declare_and_activate_transform_to(
                &source,
                target,
                crate::AnimationOptions::new().run_time(1.0),
            )
            .is_err());
        assert_eq!(running.session().publication_context(), publication);
        assert_eq!(source.state().unwrap(), state);
        assert_eq!(running.session().frame().objects, rows);
    }
}

#[test]
fn dotted_phase_and_affine_pose_targets_keep_retained_geometry() {
    let mut scene = Scene::new();
    let mut options = ManimGeometryOptions::circle(1.0).unwrap();
    options.set_stroke_width_mode("scale_with_object").unwrap();
    options.set_stroke_width(0.1).unwrap();
    options.set_stroke_flow(noon_core::StrokeFlow::dots(0.3, -0.2));
    let source = scene.geometry(options).unwrap();
    let mut target = source.target_editor().unwrap();
    target.set_translation(2.0, -1.0).unwrap();
    target.set_scale(1.5, 0.75).unwrap();
    target.set_rotation(std::f64::consts::FRAC_PI_2).unwrap();
    target
        .set_stroke_flow(noon_core::StrokeFlow::dots(0.3, 1.0))
        .unwrap();
    scene.add(&source).unwrap();
    let mut running = scene.into_execution().unwrap();
    let geometry = running.session().frame().objects[0].geometry().cloned();
    let segment = running
        .live()
        .declare_and_activate_transform_to(
            &source,
            &target,
            crate::AnimationOptions::new()
                .run_time(1.0)
                .rate_func(crate::RateFunction::Linear),
        )
        .unwrap();
    running.live().advance_segment_to(segment, 0.5).unwrap();
    let effective = running.scene().effective(&source).unwrap();
    assert_eq!(effective.transform.translation, Vec2::new(1.0, -0.5));
    assert_eq!(effective.transform.scale, Vec2::new(1.25, 0.875));
    assert!((effective.transform.rotation - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
    assert!((effective.style.stroke_flow.unwrap().phase() - 0.4).abs() < 1e-6);
    assert_eq!(
        running.session().frame().objects[0].geometry(),
        geometry.as_ref()
    );
}

#[test]
fn flow_edits_reject_unfinished_width_and_shape_drivers_atomically() {
    for morph in [false, true] {
        let mut scene = Scene::new();
        let mut options = ManimGeometryOptions::circle(1.0).unwrap();
        options.set_stroke_width_mode("scale_with_object").unwrap();
        options.set_stroke_width(0.1).unwrap();
        let source = scene.geometry(options).unwrap();
        let target = if morph {
            let mut options = ManimGeometryOptions::rectangle(1.0, 1.0).unwrap();
            options.set_stroke_width_mode("scale_with_object").unwrap();
            options.set_stroke_width(0.1).unwrap();
            scene.geometry(options).unwrap()
        } else {
            let mut target = source.target_editor().unwrap();
            target.set_stroke_width(0.25).unwrap();
            target
        };
        scene.add(&source).unwrap();
        let mut running = scene.into_execution().unwrap();
        let segment = running
            .live()
            .declare_and_activate_transform_to(
                &source,
                &target,
                crate::AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(crate::RateFunction::Linear),
            )
            .unwrap();
        running.live().advance_segment_to(segment, 0.8).unwrap();
        let publication = running.session().publication_context();
        let state = source.state().unwrap();
        let rows = running.session().frame().objects.clone();
        assert!(running
            .scene_mut()
            .set_stroke_flow(&source, noon_core::StrokeFlow::dots(0.2, 0.0))
            .is_err());
        assert_eq!(running.session().publication_context(), publication);
        assert_eq!(source.state().unwrap(), state);
        assert_eq!(running.session().frame().objects, rows);
        running.live().advance_segment_to(segment, 1.0).unwrap();
        running.live().complete_segment(segment).unwrap();
        running
            .scene_mut()
            .set_stroke_flow(&source, noon_core::StrokeFlow::dots(0.3, 0.0))
            .unwrap();
    }
}

#[test]
fn empty_path_layout_ignores_pose_until_world_points_exist() {
    let mut scene = Scene::new();
    let mut object = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    object.shift(3.0, -2.0).unwrap();
    object.scale(2.0, 2.0).unwrap();
    let revision = scene.integration_store().borrow().scene_revision();
    assert_eq!(object.center().unwrap(), (0.0, 0.0));
    assert_eq!(object.width().unwrap(), 0.0);
    assert_eq!(object.height().unwrap(), 0.0);
    assert_eq!(object.critical_point(1.0, -1.0).unwrap(), (0.0, 0.0));
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );

    object
        .set_points_as_corners(&[Vec2::new(1.0, 2.0), Vec2::new(3.0, 2.0)])
        .unwrap();
    assert_eq!(object.center().unwrap(), (2.0, 2.0));
    assert_eq!(object.width().unwrap(), 2.0);
}

#[test]
fn manim_interpolate_color_publishes_solid_channels_and_sheen_atomically() {
    let mut scene = Scene::new();
    let mut receiver = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let mut start = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let mut end = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();

    let mut receiver_state = receiver.state().unwrap();
    receiver_state.style.object_opacity = 0.3;
    receiver_state.style.stroke_cap = StrokeCap::Butt;
    receiver.commit_state(receiver_state).unwrap();

    let mut start_state = start.state().unwrap();
    start_state.style.fill = Some(SemanticPaint::Solid(Color {
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    }));
    start_state.style.fill_opacity = 0.2;
    start_state.style.stroke = Some(SemanticPaint::Solid(Color {
        red: 0.0,
        green: 1.0,
        blue: 0.0,
        alpha: 0.25,
    }));
    start_state.style.stroke_opacity = 0.4;
    start_state.style.stroke_width = 1.0;
    start_state.sheen_direction = SemanticSheenDirection::new(SemanticVec3::new(0.0, 2.0, 0.0), 2);
    start.commit_state(start_state).unwrap();

    let mut end_state = end.state().unwrap();
    end_state.style.fill = Some(SemanticPaint::Solid(Color {
        red: 0.0,
        green: 0.0,
        blue: 1.0,
        alpha: 0.5,
    }));
    end_state.style.fill_opacity = 0.8;
    end_state.style.stroke = Some(SemanticPaint::Solid(Color {
        red: 1.0,
        green: 0.0,
        blue: 1.0,
        alpha: 0.75,
    }));
    end_state.style.stroke_opacity = 0.8;
    end_state.style.stroke_width = 5.0;
    end_state.sheen_direction = SemanticSheenDirection::new(SemanticVec3::new(4.0, 6.0, 0.0), 2);
    end.commit_state(end_state).unwrap();

    let before_revision = scene.integration_store().borrow().scene_revision();
    receiver
        .interpolate_manim_style(&start, &end, 0.25)
        .unwrap();
    let result = receiver.state().unwrap();
    assert_eq!(
        result.style.fill,
        Some(SemanticPaint::Solid(Color {
            red: 0.75,
            green: 0.0,
            blue: 0.25,
            alpha: 0.875,
        }))
    );
    assert!((result.style.fill_opacity - 0.35).abs() < 1.0e-12);
    assert_eq!(
        result.style.stroke,
        Some(SemanticPaint::Solid(Color {
            red: 0.25,
            green: 0.75,
            blue: 0.25,
            alpha: 0.375,
        }))
    );
    assert_eq!(result.style.stroke_opacity, 0.5);
    assert_eq!(result.style.stroke_width, 2.0);
    assert_eq!(result.style.object_opacity, 0.3);
    assert_eq!(result.style.stroke_cap, StrokeCap::Butt);
    assert_eq!(
        result.sheen_direction.value,
        SemanticVec3::new(1.0, 3.0, 0.0)
    );
    assert_eq!(result.sheen_direction.dimensions, 2);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        before_revision.checked_next().unwrap()
    );
}

#[test]
fn manim_interpolate_color_rejects_mismatched_paint_without_publication() {
    let mut scene = Scene::new();
    let mut receiver = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let mut start = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let mut end = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let mut start_state = start.state().unwrap();
    start_state.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
    start.commit_state(start_state).unwrap();
    let mut end_state = end.state().unwrap();
    end_state.style.stroke = None;
    end.commit_state(end_state).unwrap();

    let before_state = receiver.state().unwrap();
    let before_revision = scene.integration_store().borrow().scene_revision();
    assert!(matches!(
        receiver.interpolate_manim_style(&start, &end, 0.5),
        Err(AuthoringError::Unsupported(
            UnsupportedAuthoringOperation::ManimStyleInterpolation
        ))
    ));
    assert_eq!(receiver.state().unwrap(), before_state);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        before_revision
    );
}

#[test]
fn manim_interpolate_publishes_world_points_and_style_atomically() {
    let mut scene = Scene::new();
    let mut receiver = scene
        .path(
            VectorPath::from_manim_points(vec![
                Vec2::new(20.0, 0.0),
                Vec2::new(21.0, 0.0),
                Vec2::new(22.0, 0.0),
                Vec2::new(23.0, 0.0),
            ]),
            SemanticStyle::default(),
        )
        .unwrap();
    let mut start = scene
        .path(
            VectorPath::from_manim_points(vec![
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(2.0, 0.0),
                Vec2::new(3.0, 0.0),
            ]),
            SemanticStyle::default(),
        )
        .unwrap();
    let mut end = scene
        .path(
            VectorPath::from_manim_points(vec![
                Vec2::new(4.0, 2.0),
                Vec2::new(5.0, 2.0),
                Vec2::new(6.0, 2.0),
                Vec2::new(7.0, 2.0),
            ]),
            SemanticStyle::default(),
        )
        .unwrap();
    receiver.shift(10.0, 0.0).unwrap();
    start.shift(1.0, 0.0).unwrap();
    end.shift(3.0, -2.0).unwrap();

    let mut start_state = start.state().unwrap();
    start_state.style.fill = Some(SemanticPaint::Solid(Color::RED));
    start_state.style.fill_opacity = 0.2;
    start.commit_state(start_state).unwrap();
    let mut end_state = end.state().unwrap();
    end_state.style.fill = Some(SemanticPaint::Solid(Color::BLUE));
    end_state.style.fill_opacity = 0.8;
    end.commit_state(end_state).unwrap();

    let before_revision = scene.integration_store().borrow().scene_revision();
    receiver.interpolate_manim(&start, &end, 0.25).unwrap();

    assert_eq!(
        receiver.local_path_query().unwrap().points().unwrap(),
        vec![(2.5, 0.0), (3.5, 0.0), (4.5, 0.0), (5.5, 0.0),]
    );
    let state = receiver.state().unwrap();
    assert_eq!(state.transform.translation.x, 0.0);
    assert_eq!(state.transform.translation.y, 0.0);
    let Some(SemanticPaint::Solid(color)) = state.style.fill else {
        panic!("interpolated fill should remain solid paint");
    };
    for (actual, start, end) in [
        (color.red, Color::RED.red, Color::BLUE.red),
        (color.green, Color::RED.green, Color::BLUE.green),
        (color.blue, Color::RED.blue, Color::BLUE.blue),
    ] {
        assert!(
            (f64::from(actual) - (f64::from(start) * 0.75 + f64::from(end) * 0.25)).abs() < 1.0e-6
        );
    }
    assert_eq!(color.alpha, 1.0);
    assert!((state.style.fill_opacity - 0.35).abs() < 1.0e-12);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        before_revision.checked_next().unwrap()
    );
}

#[test]
fn manim_interpolate_rejects_point_count_mismatch_without_mutation() {
    let mut scene = Scene::new();
    let mut receiver = scene
        .path(
            VectorPath::new().move_to(Vec2::ZERO),
            SemanticStyle::default(),
        )
        .unwrap();
    let start = scene
        .path(
            VectorPath::from_manim_points(vec![Vec2::ZERO; 4]),
            SemanticStyle::default(),
        )
        .unwrap();
    let end = scene
        .path(
            VectorPath::from_manim_points(vec![Vec2::ZERO; 8]),
            SemanticStyle::default(),
        )
        .unwrap();
    let before_state = receiver.state().unwrap();
    let before_revision = scene.integration_store().borrow().scene_revision();

    assert!(matches!(
        receiver.interpolate_manim(&start, &end, 0.5),
        Err(AuthoringError::ManimPointArrayLengthMismatch { start: 4, end: 8 })
    ));
    assert_eq!(receiver.state().unwrap(), before_state);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        before_revision
    );
}

#[test]
fn empty_path_layout_authored_and_live_queries_agree_after_seek() {
    let mut scene = Scene::new();
    let mut object = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    object.shift(4.0, 5.0).unwrap();
    scene.add(&object).unwrap();
    let mut execution = scene.into_execution().unwrap();
    for time in [0.0, 0.25, 0.0] {
        execution.seek(time).unwrap();
        let observed = execution.scene().effective_layout(&object).unwrap();
        assert_eq!(observed.center, (0.0, 0.0));
        assert_eq!(observed.width, 0.0);
        assert_eq!(observed.height, 0.0);
        assert_eq!(observed.center, object.center().unwrap());
    }
}

#[test]
fn empty_path_layout_does_not_erase_a_zero_extent_anchor() {
    let mut scene = Scene::new();
    let mut object = scene
        .path(
            VectorPath::new().move_to(Vec2::ZERO),
            SemanticStyle::default(),
        )
        .unwrap();
    object.shift(1.25, -2.5).unwrap();
    assert_eq!(object.center().unwrap(), (1.25, -2.5));
    assert_eq!(object.width().unwrap(), 0.0);
    assert_eq!(object.height().unwrap(), 0.0);
}

#[test]
fn cross_lines_preserve_two_leaf_geometry_and_target_bounds() {
    let bounds = Bounds2D64 {
        min_x: -1.0,
        min_y: 1.0,
        max_x: 3.0,
        max_y: 3.0,
    };
    let [descending, ascending] = ManimGeometryOptions::cross_lines(Some(bounds), 1.5).unwrap();
    assert_eq!(
        descending.geometry,
        GeometryRef::line(Vec2::new(-2.0, 3.5), Vec2::new(4.0, 0.5))
    );
    assert_eq!(
        ascending.geometry,
        GeometryRef::line(Vec2::new(4.0, 3.5), Vec2::new(-2.0, 0.5))
    );

    let [default_descending, default_ascending] =
        ManimGeometryOptions::cross_lines(None, 1.0).unwrap();
    assert_eq!(
        default_descending.geometry,
        GeometryRef::line(Vec2::new(-1.0, 1.0), Vec2::new(1.0, -1.0))
    );
    assert_eq!(
        default_ascending.geometry,
        GeometryRef::line(Vec2::new(1.0, 1.0), Vec2::new(-1.0, -1.0))
    );
    assert!(ManimGeometryOptions::cross_lines(None, f64::NAN).is_err());
}

#[test]
fn aliases_and_copies_share_the_arena_but_only_aliases_share_state() {
    let mut scene = Scene::new();
    let mut circle = scene.circle(2.0).unwrap();
    let alias = circle.clone();
    let mut copy = circle.copy_handle().unwrap();
    assert_eq!(circle.node_id(), alias.node_id());
    assert_ne!(circle.node_id(), copy.node_id());
    assert!(Rc::ptr_eq(
        circle.integration_store(),
        copy.integration_store()
    ));
    circle.shift(3.0, 1.0).unwrap();
    assert_eq!(alias.center().unwrap(), (3.0, 1.0));
    assert_eq!(copy.center().unwrap(), (0.0, 0.0));
    copy.set_fill_opacity(0.25).unwrap();
    assert_eq!(circle.fill_opacity().unwrap(), 0.0);
    let state = scene
        .integration_store()
        .borrow()
        .semantic_object_state_checked(circle.node_id())
        .unwrap()
        .clone();
    assert_eq!(
        state.content,
        SemanticObjectContent::Geometry(StoredGeometry::Circle { radius: 2.0 })
    );
    assert_eq!(
        state.transform.translation,
        SemanticVec3::new(3.0, 1.0, 0.0)
    );
}

#[test]
fn no_op_edits_do_not_publish_and_invalid_compound_edits_roll_back() {
    let mut scene = Scene::new();
    let mut circle = scene.circle(1.0).unwrap();
    let revision = scene.integration_store().borrow().scene_revision();
    circle.shift(0.0, 0.0).unwrap();
    circle.set_fill_opacity(0.0).unwrap();
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );
    let before = circle.state().unwrap();
    let mut invalid = before.clone();
    invalid.transform.translation.x = 9.0;
    invalid.style.stroke_width = f64::NAN;
    assert!(circle.commit_state(invalid).is_err());
    assert_eq!(circle.state().unwrap(), before);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );
}

#[test]
fn become_matches_dimensions_in_manim_order_and_reuses_target_content() {
    let mut scene = Scene::new();
    let mut source = scene.rectangle(4.0, 2.0).unwrap();
    source.set_translation(3.0, -2.0).unwrap();
    let target_path = VectorPath::new()
        .move_to(Vec2::new(-0.5, -1.5))
        .line_to(Vec2::new(0.5, -1.5))
        .line_to(Vec2::new(0.5, 1.5))
        .line_to(Vec2::new(-0.5, 1.5));
    let target = scene.path(target_path, SemanticStyle::default()).unwrap();
    let target_state = target.state().unwrap();
    let target_content = target_state.content;
    let source_id = source.node_id();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();

    source
        .become_handle(
            &target,
            ManimBecomeOptions {
                match_height: true,
                match_width: true,
                match_center: true,
                stretch: false,
            },
        )
        .unwrap();

    assert_eq!(source.node_id(), source_id);
    assert_eq!(source.state().unwrap().content, target_content);
    assert_eq!(target.state().unwrap(), target_state);
    assert_eq!(source.center().unwrap(), (3.0, -2.0));
    assert!((source.width().unwrap() - 4.0).abs() < 1e-9);
    // Height matching occurs first; subsequent uniform width matching scales it again.
    assert!((source.height().unwrap() - 12.0).abs() < 1e-9);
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
fn ellipse_layout_is_shared_by_queries_live_admission_and_become() {
    let mut scene = Scene::new();
    let mut ellipse =
        Mobject::manim_ellipse(Rc::clone(scene.integration_store()), 4.0, 1.5).unwrap();
    ellipse.rotate(std::f64::consts::PI / 6.0).unwrap();
    let expected_width = 3.663_013_982_517_412_6;
    let expected_height = 2.464_228_071_008_26;
    assert!((ellipse.width().unwrap() - expected_width).abs() < 1.0e-12);
    assert!((ellipse.height().unwrap() - expected_height).abs() < 1.0e-12);
    assert!((ellipse.critical_point(1.0, 0.0).unwrap().0 - 3.0_f64.sqrt()).abs() < 1.0e-12);
    let SemanticObjectContent::Geometry(content) = ellipse.state().unwrap().content else {
        panic!("Ellipse remains analytic geometry")
    };
    assert_eq!(content, StoredGeometry::Circle { radius: 1.0 });
    let mut circle = scene.circle(1.0).unwrap();
    circle.scale(2.0, 0.75).unwrap();
    circle.rotate(std::f64::consts::PI / 6.0).unwrap();
    assert_eq!(
        circle.layout_bounds().unwrap(),
        ellipse.layout_bounds().unwrap()
    );
    assert_eq!(
        circle.boundary_bounds().unwrap(),
        ellipse.boundary_bounds().unwrap()
    );
    assert_eq!(
        circle.copy_handle().unwrap().layout_bounds().unwrap(),
        ellipse.layout_bounds().unwrap()
    );
    let family = scene
        .family(&[(&circle).into(), (&ellipse).into()])
        .unwrap();
    assert!((family.layout().unwrap().width() - expected_width).abs() < 1e-12);

    let mut source = scene.rectangle(6.0, 2.0).unwrap();
    let resource_count = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();
    source
        .become_handle(
            &ellipse,
            ManimBecomeOptions {
                match_width: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!((source.width().unwrap() - 6.0).abs() < 1.0e-12);
    assert!((source.height().unwrap() - expected_height * 6.0 / expected_width).abs() < 1.0e-12);
    let SemanticObjectContent::Geometry(content) = source.state().unwrap().content else {
        panic!("become retains Ellipse geometry")
    };
    assert_eq!(content, StoredGeometry::Circle { radius: 1.0 });
    assert_eq!(
        scene
            .integration_store()
            .borrow()
            .geometry_resources()
            .len(),
        resource_count
    );

    scene.add(&ellipse).unwrap();
    let execution = scene.into_execution().unwrap();
    let layout = execution.scene().effective_layout(&ellipse).unwrap();
    assert!((layout.width - expected_width).abs() < 1.0e-6);
    assert!((layout.height - expected_height).abs() < 1.0e-6);
    assert!(matches!(
        execution.session().frame().objects[0].geometry(),
        Some(GeometryRef::Circle { radius: 1.0 })
    ));
}

#[test]
fn become_stretch_is_atomic_for_zero_dimension_targets() {
    let mut scene = Scene::new();
    let mut source = scene.rectangle(3.0, 2.0).unwrap();
    let target = scene
        .path(VectorPath::new(), SemanticStyle::default())
        .unwrap();
    let before = source.state().unwrap();
    let revision = scene.integration_store().borrow().scene_revision();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();

    assert!(source
        .become_handle(
            &target,
            ManimBecomeOptions {
                stretch: true,
                ..ManimBecomeOptions::default()
            },
        )
        .is_err());
    assert_eq!(source.state().unwrap(), before);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );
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
fn foreign_operands_and_stale_handles_fail_without_mutation_or_query_panics() {
    let mut scene = Scene::new();
    let mut other_scene = Scene::new();
    let mut circle = scene.circle(1.0).unwrap();
    let foreign = other_scene.circle(1.0).unwrap();
    assert_eq!(circle.node_id(), foreign.node_id());
    let before = circle.state().unwrap();
    assert!(circle
        .become_handle(&foreign, ManimBecomeOptions::default())
        .is_err());
    assert!(circle.next_to_handle(&foreign, 1.0, 0.0, 0.25).is_err());
    assert_eq!(circle.state().unwrap(), before);
    scene
        .integration_store()
        .borrow_mut()
        .remove_node(circle.node_id())
        .unwrap();
    let replacement = scene.circle(3.0).unwrap();
    assert_eq!(replacement.node_id().slot(), circle.node_id().slot());
    assert_ne!(
        replacement.node_id().generation(),
        circle.node_id().generation()
    );
    assert!(circle.shift(1.0, 0.0).is_err());
    assert!(circle.manim_scale(2.0, 2.0).is_err());
    assert!(circle.center().is_err());
    assert!(circle.layout_bounds().is_err());
    assert!(circle.fill_opacity().is_err());
    assert!(circle.wire_translation().is_err());
}

#[test]
fn resource_geometry_is_store_owned_and_lowers_from_the_same_node() {
    let mut scene = Scene::new();
    let path = VectorPath::new()
        .move_to(Vec2::new(-1.0, -2.0))
        .line_to(Vec2::new(3.0, 4.0));
    let mut object = scene.path(path, SemanticStyle::default()).unwrap();
    let content = object.state().unwrap().content;
    assert!(matches!(
        content,
        SemanticObjectContent::Geometry(StoredGeometry::Resource(_))
    ));
    let copy = object.copy_handle().unwrap();
    assert_eq!(copy.state().unwrap().content, content);
    object.shift(2.0, 3.0).unwrap();
    assert_eq!(object.center().unwrap(), (3.0, 4.0));
    assert_eq!(object.width().unwrap(), 4.0);
    assert_eq!(object.height().unwrap(), 6.0);
    assert_eq!(object.state().unwrap().content, content);
    scene.add(&object).unwrap();
    let session = scene.execution_session().unwrap();
    assert!(session.execution_object_id(object.node_id()).is_some());
    assert_eq!(session.frame().objects.len(), 1);
    let foreign_scene = Scene::new();
    assert!(Mobject::new(
        Rc::clone(foreign_scene.integration_store()),
        object.state().unwrap()
    )
    .is_err());
}

#[test]
fn typed_manim_geometry_preserves_semantic_precision_and_matcher_defaults() {
    let scene = Scene::new();
    let before_revision = scene.integration_store().borrow().scene_revision();
    let before_nodes = scene.integration_store().borrow().len();
    let precise_x = 0.123_456_789_012_345;
    let mut path = ManimGeometryOptions::path(
        VectorPath::new()
            .move_to(Vec2::new(-1.0, 0.0))
            .line_to(Vec2::new(1.0, 0.0)),
    )
    .unwrap();
    path.set_translation(precise_x, -2.0).unwrap();
    path.set_fill(0.2, 0.4, 0.6, 0.75).unwrap();
    let object = Mobject::from_manim_geometry(Rc::clone(scene.integration_store()), path).unwrap();

    assert_eq!(scene.integration_store().borrow().len(), before_nodes + 1);
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        before_revision.checked_next().unwrap()
    );
    assert_eq!(object.state().unwrap().transform.translation.x, precise_x);
    assert!(matches!(
        object.state().unwrap().content,
        SemanticObjectContent::Geometry(StoredGeometry::Resource(_))
    ));

    let point = Bounds2D64::point(3.0, -1.0);
    let surround = Mobject::from_manim_geometry(
        Rc::clone(scene.integration_store()),
        ManimGeometryOptions::surrounding_rectangle(point, 0.25, 0.5, 0.1).unwrap(),
    )
    .unwrap();
    assert_eq!(surround.center().unwrap(), (3.0, -1.0));
    assert!((surround.width().unwrap() - 0.5).abs() < 1.0e-6);
    assert!((surround.height().unwrap() - 1.0).abs() < 1.0e-6);
    assert_eq!(surround.fill_opacity().unwrap(), 0.0);

    let background = Mobject::from_manim_geometry(
        Rc::clone(scene.integration_store()),
        ManimGeometryOptions::background_rectangle(point, 0.25, 0.5, 0.0, 0.4).unwrap(),
    )
    .unwrap();
    let style = background.state().unwrap().style;
    assert_eq!(style.fill_opacity, 0.4);
    assert_eq!(style.stroke_width, 0.0);
    assert_eq!(style.stroke_opacity, 0.0);
}

#[test]
fn invalid_typed_geometry_and_matcher_bounds_are_inert() {
    let scene = Scene::new();
    let revision = scene.integration_store().borrow().scene_revision();
    let nodes = scene.integration_store().borrow().len();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();

    assert!(
        ManimGeometryOptions::path(VectorPath::new().move_to(Vec2::new(f32::NAN, 0.0))).is_err()
    );
    assert!(ManimGeometryOptions::rectangle(0.0, 1.0).is_err());
    assert!(ManimGeometryOptions::surrounding_rectangle(
        Bounds2D64 {
            min_x: 2.0,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
        },
        0.1,
        0.1,
        0.0,
    )
    .is_err());
    assert!(ManimGeometryOptions::background_rectangle(
        Bounds2D64::point(0.0, 0.0),
        0.0,
        0.0,
        0.0,
        0.75,
    )
    .is_err());
    let mut invalid_style = ManimGeometryOptions::path(
        VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(1.0, 0.0)),
    )
    .unwrap();
    invalid_style.style.stroke_width = f64::NAN;
    assert!(
        Mobject::from_manim_geometry(Rc::clone(scene.integration_store()), invalid_style).is_err()
    );

    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );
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
fn invalid_geometry_or_paint_does_not_allocate_or_publish() {
    let mut scene = Scene::new();
    let revision = scene.integration_store().borrow().scene_revision();
    let nodes = scene.integration_store().borrow().len();
    let resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();
    let invalid_path = VectorPath::new().move_to(Vec2::new(f32::NAN, 0.0));
    assert!(scene.path(invalid_path, SemanticStyle::default()).is_err());
    let morph = VectorPath::new()
        .move_to(Vec2::ZERO)
        .with_morph_target(VectorPath::new().line_to(Vec2::new(0.0, f32::INFINITY)));
    assert!(scene.path(morph, SemanticStyle::default()).is_err());
    for geometry in [
        GeometryRef::circle(f32::NAN),
        GeometryRef::rectangle(f32::INFINITY, 1.0),
        GeometryRef::line(Vec2::ZERO, Vec2::new(f32::NAN, 0.0)),
    ] {
        assert!(Mobject::from_geometry(
            Rc::clone(scene.integration_store()),
            geometry,
            SemanticStyle::default()
        )
        .is_err());
    }
    for geometry in [
        StoredGeometry::Circle { radius: f32::NAN },
        StoredGeometry::Rectangle {
            size: Vec2::new(f32::INFINITY, 1.0),
        },
        StoredGeometry::Line {
            start: Vec2::ZERO,
            end: Vec2::new(f32::NAN, 0.0),
        },
    ] {
        assert!(Mobject::new(
            Rc::clone(scene.integration_store()),
            SemanticObjectState::new(geometry)
        )
        .is_err());
    }
    let invalid_style = SemanticStyle {
        fill: Some(SemanticPaint::Solid(Color::rgba(f32::NAN, 1.0, 1.0, 1.0))),
        ..SemanticStyle::default()
    };
    assert!(scene
        .path(VectorPath::new().move_to(Vec2::ZERO), invalid_style.clone())
        .is_err());
    let mut state = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
    state.style = invalid_style;
    assert!(Mobject::new(Rc::clone(scene.integration_store()), state).is_err());
    assert_eq!(
        scene.integration_store().borrow().scene_revision(),
        revision
    );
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
fn analytic_options_materialize_without_resource_admission() {
    let mut circle = ManimGeometryOptions::circle(0.75).unwrap();
    circle.set_translation(2.0, -1.5).unwrap();
    circle.set_z_index(3.0).unwrap();
    circle.set_fill(0.2, 0.3, 0.4, 0.5).unwrap();

    let state = circle.inline_state().unwrap().unwrap();
    assert!(matches!(
        &state.content,
        SemanticObjectContent::Geometry(StoredGeometry::Circle { radius }) if *radius == 0.75
    ));
    assert_eq!(state.transform.translation.x, 2.0);
    assert_eq!(state.transform.translation.y, -1.5);
    assert_eq!(state.z_index(), 3.0);

    let path = ManimGeometryOptions::path(VectorPath::new().move_to(Vec2::ZERO)).unwrap();
    assert_eq!(path.inline_state().unwrap(), None);
}

#[test]
fn manim_line_endpoints_preserve_f64_transform_and_color_prefers_visible_fill() {
    let mut scene = Scene::new();
    let mut line = scene.line((-1.0, -0.5), (1.0, 0.5)).unwrap();
    line.set_scale(1.5, 0.75).unwrap();
    line.set_rotation(std::f64::consts::FRAC_PI_6).unwrap();
    line.set_translation(0.123_456_789_012, -2.234_567_890_123)
        .unwrap();
    line.set_fill(1.0, 0.0, 0.0, 0.9).unwrap();
    line.set_stroke_color(0.2, 0.4, 0.8, 1.0).unwrap();
    line.set_stroke_opacity(0.0).unwrap();
    line.set_object_opacity(0.1).unwrap();

    let (sine, cosine) = std::f64::consts::FRAC_PI_6.sin_cos();
    let expected_start = (
        -1.5 * cosine + 0.375 * sine + 0.123_456_789_012,
        -1.5 * sine + -0.375 * cosine - 2.234_567_890_123,
    );
    let expected_end = (
        1.5 * cosine - 0.375 * sine + 0.123_456_789_012,
        1.5 * sine + 0.375 * cosine - 2.234_567_890_123,
    );
    assert_eq!(
        line.manim_line_endpoints().unwrap(),
        ManimLineEndpoints {
            start: expected_start,
            end: expected_end,
        }
    );
    assert_eq!(line.manim_color().unwrap(), Color::rgb(1.0, 0.0, 0.0));

    let circle = scene.circle(1.0).unwrap();
    let endpoints = circle.manim_line_endpoints().unwrap();
    assert_eq!(
        endpoints.start,
        circle.path_query().unwrap().start().unwrap()
    );
    assert_eq!(endpoints.end, circle.path_query().unwrap().end().unwrap());
    let mut textured = scene.circle(1.0).unwrap();
    textured
        .set_fill_image(
            crate::ImagePaintOptions::rgba8(1, 1, vec![255, 0, 0, 255]).unwrap(),
            Some(1.0),
        )
        .unwrap();
    let mut resource_style = textured.state().unwrap().style;
    resource_style.stroke = Some(SemanticPaint::Solid(Color::RED));
    assert!(style::manim_color_from_semantic(&resource_style).is_err());
    assert_eq!(
        style::manim_color_from_semantic(&SemanticStyle {
            fill: Some(SemanticPaint::Solid(Color::GREEN)),
            fill_opacity: 0.4,
            stroke: None,
            ..SemanticStyle::default()
        })
        .unwrap(),
        Color::GREEN
    );
    assert_eq!(
        style::manim_color_from_semantic(&SemanticStyle {
            fill: None,
            stroke: None,
            ..SemanticStyle::default()
        })
        .unwrap(),
        Color::WHITE
    );
}

#[test]
fn specialized_manim_geometry_uses_one_semantic_identity_per_constructor() {
    let scene = Scene::new();
    let before = scene.integration_store().borrow().scene_revision();
    let before_nodes = scene.integration_store().borrow().len();

    let dot = Mobject::manim_dot(Rc::clone(scene.integration_store()), 1.25, -0.75, 0.08).unwrap();
    let triangle = Mobject::manim_triangle(Rc::clone(scene.integration_store())).unwrap();
    let elbow = Mobject::manim_elbow(
        Rc::clone(scene.integration_store()),
        0.2,
        std::f64::consts::FRAC_PI_4,
    )
    .unwrap();
    let rounded =
        Mobject::manim_rounded_rectangle(Rc::clone(scene.integration_store()), 4.0, 2.0, 0.5)
            .unwrap();
    let annular = Mobject::manim_annular_sector(
        Rc::clone(scene.integration_store()),
        1.0,
        2.0,
        std::f64::consts::FRAC_PI_2,
        0.0,
        9,
        0.0,
        0.0,
    )
    .unwrap();
    let sector = Mobject::manim_sector(
        Rc::clone(scene.integration_store()),
        1.0,
        std::f64::consts::FRAC_PI_2,
        0.0,
        9,
        0.0,
        0.0,
    )
    .unwrap();
    let annulus =
        Mobject::manim_annulus(Rc::clone(scene.integration_store()), 1.0, 2.0, 9, 0.0, 0.0)
            .unwrap();
    let dashed = Mobject::manim_dashed_line(
        Rc::clone(scene.integration_store()),
        -1.0,
        0.0,
        1.0,
        0.0,
        0.05,
        0.5,
    )
    .unwrap();
    let underline = Mobject::manim_underline(&rounded, 0.25).unwrap();

    assert_eq!(dot.center().unwrap(), (1.25, -0.75));
    assert_eq!(dot.fill_opacity().unwrap(), 1.0);
    assert_eq!(dot.state().unwrap().style.stroke_width, 0.0);
    assert_eq!(
        triangle.state().unwrap().style.stroke,
        Some(SemanticPaint::Solid(Color::BLUE))
    );
    assert!(elbow.width().unwrap() > 0.0);
    assert_eq!(underline.width().unwrap(), rounded.width().unwrap());
    assert_eq!(underline.center().unwrap().1, -1.25);
    for object in [triangle, elbow, rounded, annular, sector, annulus, dashed] {
        assert!(matches!(
            object.state().unwrap().content,
            SemanticObjectContent::Geometry(StoredGeometry::Resource(_))
        ));
    }
    assert_eq!(scene.integration_store().borrow().len(), before_nodes + 9);
    assert_eq!(
        scene.integration_store().borrow().scene_revision().get(),
        before.get() + 9
    );
}

#[test]
fn specialized_options_admit_through_one_live_geometry_path_after_wait() {
    let mut scene = Scene::new();
    let anchor = scene.circle(0.1).unwrap();
    scene.add(&anchor).unwrap();
    let mut execution = scene.into_execution().unwrap();
    let wait = execution.live().wait_segment(0.5).unwrap();
    execution
        .live()
        .advance_segment_to(wait, wait.end_time())
        .unwrap();

    let options = [
        ManimGeometryOptions::dot(-4.0, 2.0, 0.3).unwrap(),
        ManimGeometryOptions::triangle().unwrap(),
        ManimGeometryOptions::elbow(0.8, 0.3).unwrap(),
        ManimGeometryOptions::rounded_rectangle(2.0, 1.0, 0.2).unwrap(),
        ManimGeometryOptions::annular_sector(0.3, 0.9, std::f64::consts::PI, 0.0, 8, 0.0, 0.0)
            .unwrap(),
        ManimGeometryOptions::sector(
            0.9,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::FRAC_PI_4,
            8,
            4.0,
            0.0,
        )
        .unwrap(),
        ManimGeometryOptions::annulus(0.5, 0.9, 8, -4.0, -2.0).unwrap(),
        ManimGeometryOptions::dashed_line(-1.0, -2.0, 1.0, -2.0, 0.2, 0.5).unwrap(),
        ManimGeometryOptions::underline(
            Bounds2D64 {
                min_x: -1.0,
                min_y: -0.5,
                max_x: 1.0,
                max_y: 0.5,
            },
            0.2,
        )
        .unwrap(),
    ];

    let mut admitted = Vec::new();
    for options in options {
        let object = execution.scene_mut().geometry(options).unwrap();
        assert!(!execution.scene_mut().contains_direct(&object).unwrap());
        execution.scene_mut().add(&object).unwrap();
        admitted.push(object);
    }

    assert_eq!(execution.session().frame().objects.len(), 10);
    assert_eq!(admitted[0].center().unwrap(), (-4.0, 2.0));
    assert_eq!(admitted[8].center().unwrap(), (0.0, -0.7));
    assert_eq!(admitted[8].width().unwrap(), 2.0);
}

#[test]
fn invalid_specialized_geometry_does_not_allocate_or_publish() {
    let scene = Scene::new();
    let before_revision = scene.integration_store().borrow().scene_revision();
    let before_nodes = scene.integration_store().borrow().len();
    let before_resources = scene
        .integration_store()
        .borrow()
        .geometry_resources()
        .len();

    assert!(ManimGeometryOptions::rounded_rectangle(0.0, 2.0, 0.5).is_err());
    assert!(ManimGeometryOptions::sector(1.0, 1.0, 0.0, 1, 0.0, 0.0).is_err());
    assert!(ManimGeometryOptions::dashed_line(0.0, 0.0, 1.0, 0.0, 0.0, 0.5).is_err());
    assert!(ManimGeometryOptions::underline(
        Bounds2D64 {
            min_x: 1.0,
            min_y: 0.0,
            max_x: -1.0,
            max_y: 0.0,
        },
        0.1,
    )
    .is_err());

    let store = scene.integration_store().borrow();
    assert_eq!(store.scene_revision(), before_revision);
    assert_eq!(store.len(), before_nodes);
    assert_eq!(store.geometry_resources().len(), before_resources);
}

#[test]
fn content_validation_retains_missing_resource_identity_without_mutation() {
    let store = SemanticStore::new();
    let geometry = noon_core::GeometryResourceHandle {
        arena: 0,
        id: noon_core::GeometryId::new(42),
        version: 7,
    };
    let text = noon_core::TextResourceHandle {
        arena: 0,
        id: noon_core::TextResourceId::new(43),
        version: 8,
    };
    let before = store.scene_revision();
    assert_eq!(
        validate_content(&store, StoredGeometry::Resource(geometry).into()),
        Err(AuthoringError::MissingGeometryResource(geometry))
    );
    assert_eq!(
        validate_content(&store, SemanticObjectContent::Text(text)),
        Err(AuthoringError::MissingTextResource(text))
    );
    assert_eq!(store.scene_revision(), before);
    assert!(store.geometry_resources().is_empty());
    assert!(store.text_resources().is_empty());
}
