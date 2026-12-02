//! Target-neutral scene builders shared by executable Rust examples.

pub mod affine_fade;
pub mod analytic_profile;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod anchored_connectors;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod area_helpers;
#[cfg(all(feature = "native-text", feature = "typst", feature = "bundled-fonts"))]
pub mod automatic_wait_text;
pub mod background_audio;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod background_music_lesson;
#[cfg(all(feature = "native-text", feature = "latex"))]
pub mod bar_chart;
pub mod blocking_authoring;
pub mod blur;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod brace_text;
pub mod camera_bloom;
pub mod character_rigs;
pub mod circle_surround;
pub mod click_glow_pulse;
#[cfg(all(feature = "code", feature = "bundled-fonts"))]
pub mod code_block;
pub mod composed_effects;
pub mod cone_sketch_silhouette;
pub mod cube_sketch_wireframe;
pub mod cyclic_replace;
pub mod cylinder_sketch_silhouette;
pub mod dimension_fitting;
pub mod dissolve;
pub mod draw_border_then_fill;
pub mod effect_restore;
pub mod exact_property_tracks;
pub mod family_affine;
pub mod family_arrangement;
pub mod family_grid;
pub mod family_member_queries;
pub mod family_paint;
pub mod family_placement;
pub mod family_replacement;
pub mod family_root_points;
pub mod family_transform_indicate;
#[cfg(all(feature = "native-text", feature = "typst", feature = "bundled-fonts"))]
pub mod first_lesson;
pub mod following_graph_camera;
pub mod foreground_matching;
pub mod foreground_membership;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod glass_lens;
pub mod glow_churn;
pub mod glow_profile;
pub mod glow_pulse;
pub mod graph_queries;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod group_animation;
pub mod hand_drawn;
pub mod hand_drawn_paths;
pub mod hatch_paint;
pub mod image_fill;
pub mod image_glow;
pub mod line3d_sketch_silhouette;
pub mod line_passing_flash;
pub mod linear_gradient;
pub mod live_geometry_construction;
pub mod live_updater_lifecycle;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod markup_text;
#[cfg(feature = "latex")]
pub mod matrix;
pub mod mesh_sketch_creases;
pub mod mixed_scalar_composition;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod mounted_callout;
pub mod moving_around;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod moving_zoomed_scene_around;
pub mod noise_dissolve;
pub mod noise_paint;
#[cfg(feature = "latex")]
pub mod numeric_decimal;
pub mod object_membership;
pub mod object_membership_queries;
pub mod ordered_effects;
pub mod ordinary_become_semantics;
pub mod ordinary_membership;
pub mod ordinary_subset_display;
pub mod ordinary_uncreate_options;
pub mod painter_order_overlap;
pub mod pixelate;
pub mod point_promotion;
pub mod pointer_input_trace;
pub mod polar_plane;
pub mod prism_sketch_wireframe;
pub mod radial_gradient;
pub mod raster_image;
pub mod renderer_fixtures;
pub mod renderer_recovery;
pub mod retained_locality;
pub mod retarget_outlines;
pub mod sample_space;
pub mod scope_opacity;
#[cfg(feature = "wgsl-effects")]
pub mod shader_sweep;
pub mod shadow;
#[cfg(all(feature = "typst", feature = "bundled-fonts"))]
pub mod spatial_camera_labels;
pub mod spatial_mesh;
pub mod spatial_primitives;
pub mod spatial_sketch_paths;
pub mod spatial_surface;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod spatial_three_d_axes;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod special_camera_settings;
pub mod specialized_geometry;
pub mod sphere_sketch_silhouette;
pub mod static_hold;
pub mod surface_create;
pub mod surface_deformation;
pub mod surface_relief;
pub mod svg_morph;
#[cfg(all(feature = "native-text", feature = "bundled-fonts", feature = "latex"))]
pub mod table;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_family_fade;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_family_reveal;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_family_write;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_range_colors;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_source_parts;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod text_write;
pub mod textured_surface;
pub mod timed_composition;
pub mod torus_sketch_silhouette;
#[cfg(feature = "latex")]
pub mod variable;
pub mod vector_space;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod vector_space_features;
pub mod zoomed_scene;

#[cfg(all(feature = "typst", feature = "bundled-fonts"))]
use crate::{MathTypst, Typst};
use std::{error::Error, rc::Rc};

use crate::{
    AffineLifecycleDirection, AffineLifecycleEndpoint, AnimationCompositionRequest,
    AnimationOptions, Color, LiveContinuation, LiveProgram, Mobject, RateFunction,
    RustHostCallbackTable, Scene, SemanticAnimationCompositionKind, SemanticFadeDirection,
    SemanticNodeId, SemanticPaint, SemanticStyle, SemanticVec3, StoredGeometry, StrokeCap,
    StrokeJoin, StrokeWidthMode, TransformToRequest, ValueTracker, Vec2, VectorPath,
};
use crate::{
    ContinuationEffects, ContinuationScene, ContinuationStep, DeclaredAnimation, ScriptError,
};
use noon_core::HostCallbackId;

/// Play one declared animation with a short hold at either end.
pub struct SinglePlay {
    movement: DeclaredAnimation,
    step: u8,
}

impl SinglePlay {
    fn new(movement: DeclaredAnimation) -> Self {
        Self { movement, step: 0 }
    }
}

impl LiveContinuation for SinglePlay {
    const EFFECTS: ContinuationEffects = ContinuationEffects::SceneOnly;
    type Error = ScriptError;

    fn resume(&mut self, scene: &mut ContinuationScene) -> Result<ContinuationStep, ScriptError> {
        let segment = match self.step {
            0 | 2 => scene.live().wait_segment(0.25)?,
            1 => scene.live().play_animation(&self.movement)?,
            _ => return Ok(ContinuationStep::Finished),
        };
        self.step += 1;
        Ok(ContinuationStep::Await(segment))
    }
}

/// Direct counterpart of Manim's DifferentRotations example.
pub struct OrdinaryDifferentRotations {
    left: Mobject,
    left_target: Mobject,
    right: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryDifferentRotations {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, String> {
        match self.stage {
            0 => {
                self.stage = 1;
                let options = AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Smooth);
                scene
                    .live()
                    .declare_and_activate_animation_composition(
                        SemanticAnimationCompositionKind::Parallel,
                        &[
                            AnimationCompositionRequest::TransformTo(
                                TransformToRequest::point_correspondence(
                                    &self.left,
                                    &self.left_target,
                                    options,
                                ),
                            ),
                            AnimationCompositionRequest::Rotate {
                                target: &self.right,
                                angle: std::f64::consts::PI,
                                options,
                            },
                        ],
                        AnimationOptions::new().rate_func(RateFunction::Linear),
                        AnimationOptions::new()
                            .run_time(2.0)
                            .rate_func(RateFunction::Linear),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let left = scene
                    .effective(&self.left)
                    .map_err(|error| error.to_string())?;
                let right = scene
                    .effective(&self.right)
                    .map_err(|error| error.to_string())?;
                if (left.transform.rotation - std::f32::consts::PI).abs() > 1.0e-5
                    || (right.transform.rotation - std::f32::consts::PI).abs() > 1.0e-5
                {
                    return Err("DifferentRotations did not publish both endpoints".into());
                }
                self.stage = 2;
                scene
                    .live()
                    .wait_segment(1.0)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                self.stage = 3;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("DifferentRotations resumed after completion".into()),
        }
    }
}

pub fn ordinary_different_rotations_program(
) -> Result<LiveProgram<OrdinaryDifferentRotations>, String> {
    let mut scene = Scene::new();
    let mut left = scene.square(2.0).map_err(|error| error.to_string())?;
    left.set_translation(-2.0, 0.0)
        .map_err(|error| error.to_string())?;
    left.set_color(
        f64::from(Color::BLUE.red),
        f64::from(Color::BLUE.green),
        f64::from(Color::BLUE.blue),
        1.0,
    )
    .map_err(|error| error.to_string())?;
    left.set_fill(
        f64::from(Color::BLUE.red),
        f64::from(Color::BLUE.green),
        f64::from(Color::BLUE.blue),
        0.7,
    )
    .map_err(|error| error.to_string())?;
    let mut left_target = left.target_editor().map_err(|error| error.to_string())?;
    left_target
        .rotate(std::f64::consts::PI)
        .map_err(|error| error.to_string())?;
    let mut right = scene.square(2.0).map_err(|error| error.to_string())?;
    right
        .set_translation(2.0, 0.0)
        .map_err(|error| error.to_string())?;
    right
        .set_color(
            f64::from(Color::GREEN.red),
            f64::from(Color::GREEN.green),
            f64::from(Color::GREEN.blue),
            1.0,
        )
        .map_err(|error| error.to_string())?;
    right
        .set_fill(
            f64::from(Color::GREEN.red),
            f64::from(Color::GREEN.green),
            f64::from(Color::GREEN.blue),
            0.7,
        )
        .map_err(|error| error.to_string())?;
    scene
        .into_live_program(OrdinaryDifferentRotations {
            left,
            left_target,
            right,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

const SET_Y: HostCallbackId = HostCallbackId::new(1);
const SET_OPACITY: HostCallbackId = HostCallbackId::new(2);
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
const ACCUMULATE_DT: HostCallbackId = HostCallbackId::new(3);
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
const ACCUMULATE_TEXT_DT: HostCallbackId = HostCallbackId::new(4);
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
const ROTATE_LINE_FORWARD: HostCallbackId = HostCallbackId::new(5);
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
const ROTATE_LINE_BACKWARD: HostCallbackId = HostCallbackId::new(6);
const FOLLOW_SPARSE_READS: HostCallbackId = HostCallbackId::new(7);
const RECOLOR_PAINT: HostCallbackId = HostCallbackId::new(8);
const FILL_AND_COMPOSITE_OPACITY: HostCallbackId = HostCallbackId::new(9);
const MOVE_MATCH_DOT: HostCallbackId = HostCallbackId::new(10);
const MATCH_LINE_ENDPOINTS: HostCallbackId = HostCallbackId::new(11);

fn ordered_affine_callbacks(
    fill_opacity: Option<f32>,
) -> Result<RustHostCallbackTable, Box<dyn Error>> {
    let mut callbacks = RustHostCallbackTable::new();
    callbacks.insert(SET_Y, |context| {
        let mut transform = context.target_state().transform;
        transform.translation.y = 1.0;
        context.set_target_transform(transform)
    })?;
    callbacks.insert(SET_OPACITY, move |context| {
        let prior_y = context.target_state().transform.translation.y;
        let mut style = context.target_state().style;
        // The visible result depends on reading SET_Y from this same phase overlay.
        style.opacity = if prior_y == 1.0 { 0.5 } else { 0.0 };
        if let (Some(fill), Some(alpha)) = (style.fill.as_mut(), fill_opacity) {
            fill.alpha = alpha;
        }
        context.set_target_style(style)
    })?;
    Ok(callbacks)
}

/// Build the paired affine callback example without selecting a platform host.
///
/// Both native and direct single-context Rust/WASM examples consume these typed
/// values. The execution schedule remains owned by [`crate::ExecutionSession`], while
/// the callable table contains only host-owned Rust closures.
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub fn live_affine_callbacks(
) -> Result<(crate::SceneExecution, RustHostCallbackTable), Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut label = scene.text("Noon")?;
    label.set_translation(0.0, -2.0)?;
    let mut source = scene.circle(1.0)?;
    source.set_fill(1.0, 1.0, 1.0, 1.0)?;
    let mut drift = scene.circle(0.5)?;
    drift.set_fill(1.0, 1.0, 1.0, 1.0)?;
    drift.set_translation(-3.0, 0.0)?;
    scene.add(&label).map_err(|error| error.to_string())?;
    scene.add(&source).map_err(|error| error.to_string())?;
    scene.add(&drift).map_err(|error| error.to_string())?;

    let mut target = source.target_editor()?;
    target.set_translation(2.0, 0.0)?;
    let animation = scene.declare_transform_to(
        &source,
        &target,
        AnimationOptions::new()
            .run_time(2.0)
            .rate_func(RateFunction::Linear),
    )?;

    let mut callbacks = ordered_affine_callbacks(None)?;
    callbacks.insert(ACCUMULATE_DT, |context| {
        let mut transform = context.target_state().transform;
        transform.translation.y += context.delta_time() as f32;
        context.set_target_transform(transform)
    })?;
    callbacks.insert(ACCUMULATE_TEXT_DT, |context| {
        let mut transform = context.target_state().transform;
        transform.translation.x += context.delta_time() as f32;
        context.set_target_transform(transform)
    })?;

    {
        let mut store = scene.integration_store().borrow_mut();
        callbacks.add_updater(&mut store, label.node_id(), ACCUMULATE_TEXT_DT, 0.0, None)?;
        callbacks.add_updater(&mut store, source.node_id(), SET_Y, 0.0, None)?;
        callbacks.add_updater(&mut store, source.node_id(), SET_OPACITY, 0.0, None)?;
        callbacks.add_updater(&mut store, drift.node_id(), ACCUMULATE_DT, 0.0, None)?;
    }

    let mut execution = scene.into_execution()?;
    execution.live().play_animation(&animation)?;
    Ok((execution, callbacks))
}

/// Build the paired callback paint example over the canonical effective-style batch.
///
/// The first callback recolors both enabled paint layers while retaining their
/// independent alpha. The second observes that write, changes only fill alpha,
/// and separately changes object-composite opacity.
pub fn live_callback_paint(
) -> Result<(crate::SceneExecution, RustHostCallbackTable), Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut source = scene.circle(1.0)?;
    source.set_fill(0.1, 0.2, 0.8, 0.25)?;
    source.set_stroke_color(0.9, 0.9, 0.9, 0.75)?;
    source.set_stroke_opacity(0.75)?;
    source.set_stroke_width(0.12)?;
    assert_eq!(source.fill_opacity()?, 0.25);
    assert_eq!(source.stroke_opacity()?, 0.75);
    scene.add(&source).map_err(|error| error.to_string())?;

    let nested = scene.family(&[(&source).into()])?;
    let family = scene.family(&[(&nested).into(), (&source).into()])?;
    let mut target = source.target_editor()?;
    target.set_translation(2.0, 0.0)?;
    let animation = scene.declare_transform_to(
        &source,
        &target,
        AnimationOptions::new()
            .run_time(1.0)
            .rate_func(RateFunction::Linear),
    )?;

    let mut callbacks = RustHostCallbackTable::new();
    callbacks.insert(RECOLOR_PAINT, |context| {
        let style = context
            .target_style_with_color(0.8, 0.4, 0.2, 0.9)
            .map_err(std::io::Error::other)?;
        context
            .set_target_style(style)
            .map_err(|error| std::io::Error::other(error.to_string()))
    })?;
    callbacks.insert(FILL_AND_COMPOSITE_OPACITY, move |context| {
        let before = context.target_state().style;
        let expected_fill_alpha = if context.time() == 0.0 { 0.25 } else { 0.4 };
        let expected_stroke_alpha = if context.time() == 0.0 { 0.75 } else { 0.4 };
        if before.fill.map(|color| color.alpha) != Some(expected_fill_alpha)
            || before.stroke.map(|color| color.alpha) != Some(expected_stroke_alpha)
        {
            return Err(std::io::Error::other(
                "ordered paint callback did not observe preserved layer alpha",
            ));
        }
        context
            .paint_family(
                &family,
                crate::FamilyPaint::Fill {
                    color: None,
                    opacity: Some(0.4),
                },
            )
            .map_err(std::io::Error::other)?;
        let mut style = crate::integration::effective_style_with_paint_opacity(
            context.target_state().style,
            0.4,
        )
        .map_err(std::io::Error::other)?;
        assert_eq!(style.fill.map(|color| color.alpha), Some(0.4));
        assert_eq!(style.stroke.map(|color| color.alpha), Some(0.4));
        style.opacity = 0.5;
        context
            .set_target_style(style)
            .map_err(|error| std::io::Error::other(error.to_string()))
    })?;
    {
        let mut store = scene.integration_store().borrow_mut();
        callbacks.add_updater(&mut store, source.node_id(), RECOLOR_PAINT, 0.0, None)?;
        callbacks.add_updater(
            &mut store,
            source.node_id(),
            FILL_AND_COMPOSITE_OPACITY,
            0.0,
            None,
        )?;
    }

    let mut execution = scene.into_execution()?;
    execution.live().play_animation(&animation)?;
    Ok((execution, callbacks))
}

/// Build the paired Line callback example used by renderer-observation proofs.
///
/// The compiler owns the adjacent forward and reverse callback windows. Circle,
/// reference-Line, and Text siblings stay resident while only the moving Line's
/// one effective transform changes.
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub fn live_line_callback_rotation(
) -> Result<(crate::SceneExecution, RustHostCallbackTable), Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut marker = scene.circle(0.35)?;
    marker.set_fill(0.1, 0.4, 1.0, 1.0)?;
    marker.set_translation(-3.0, 0.0)?;
    let mut reference = scene.line((0.0, 0.0), (-1.0, 0.0))?;
    reference.set_color(1.0, 1.0, 1.0, 1.0)?;
    let mut moving = scene.line((0.0, 0.0), (-1.0, 0.0))?;
    moving.set_color(1.0, 0.8, 0.0, 1.0)?;
    let mut label = scene.text("Noon")?;
    label.set_translation(0.0, -2.0)?;
    scene.add(&marker).map_err(|error| error.to_string())?;
    scene.add(&reference).map_err(|error| error.to_string())?;
    scene.add(&moving).map_err(|error| error.to_string())?;
    scene.add(&label).map_err(|error| error.to_string())?;

    let mut callbacks = RustHostCallbackTable::new();
    callbacks.insert(ROTATE_LINE_FORWARD, |context| {
        let transform = context
            .target_transform_rotated_about_point(context.delta_time(), Vec2::ZERO)
            .map_err(std::io::Error::other)?;
        context
            .set_target_transform(transform)
            .map_err(|error| std::io::Error::other(error.to_string()))
    })?;
    callbacks.insert(ROTATE_LINE_BACKWARD, |context| {
        let transform = context
            .target_transform_rotated_about_point(-context.delta_time(), Vec2::ZERO)
            .map_err(std::io::Error::other)?;
        context
            .set_target_transform(transform)
            .map_err(|error| std::io::Error::other(error.to_string()))
    })?;
    {
        let mut store = scene.integration_store().borrow_mut();
        callbacks.add_updater(&mut store, moving.node_id(), ROTATE_LINE_FORWARD, 0.0, None)?;
        callbacks.add_updater(
            &mut store,
            moving.node_id(),
            ROTATE_LINE_BACKWARD,
            2.0,
            None,
        )?;
        let mut close_windows = noon_core::SemanticMutationTransaction::new();
        close_windows.remove_updater(moving.node_id(), ROTATE_LINE_FORWARD, 2.0);
        close_windows.remove_updater(moving.node_id(), ROTATE_LINE_BACKWARD, 4.0);
        close_windows.apply(&mut store)?;
    }

    Ok((scene.into_execution()?, callbacks))
}

/// Rust-authored counterpart of MovingDots' analytic Line callback.
///
/// The first callback moves one dot. The later callback observes that ordered
/// overlay write, derives the red Line transform from its immutable local
/// endpoints, and stages only that transform in the same phase.
pub fn live_line_match_callback(
) -> Result<(crate::SceneExecution, RustHostCallbackTable), Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut left = scene.circle(0.08)?;
    left.set_translation(-0.5, 0.0)?;
    let mut right = scene.circle(0.08)?;
    right.set_translation(0.5, 0.0)?;
    let mut line = scene.line((-0.5, 0.0), (0.5, 0.0))?;
    let red = Color::RED;
    line.set_color(
        red.red.into(),
        red.green.into(),
        red.blue.into(),
        red.alpha.into(),
    )?;
    scene.add(&left).map_err(|error| error.to_string())?;
    scene.add(&right).map_err(|error| error.to_string())?;
    scene.add(&line).map_err(|error| error.to_string())?;

    let left_id = left.node_id();
    let right_id = right.node_id();
    let line_source = line.clone();
    let mut callbacks = RustHostCallbackTable::new();
    callbacks.insert(MOVE_MATCH_DOT, |context| {
        let mut transform = context.target_state().transform;
        transform.translation.x = 2.0;
        context.set_target_transform(transform)
    })?;
    callbacks.insert(MATCH_LINE_ENDPOINTS, move |context| {
        let left = context
            .read_object(left_id)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let right = context
            .read_object(right_id)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let start = left
            .bounds
            .ok_or_else(|| std::io::Error::other("left dot has no callback bounds"))?
            .center();
        let end = right
            .bounds
            .ok_or_else(|| std::io::Error::other("right dot has no callback bounds"))?
            .center();
        let transform = line_source
            .line_match_transform(start, end)
            .map_err(std::io::Error::other)?;
        context
            .set_target_transform(transform)
            .map_err(|error| std::io::Error::other(error.to_string()))
    })?;
    {
        let mut store = scene.integration_store().borrow_mut();
        callbacks.add_updater(&mut store, left_id, MOVE_MATCH_DOT, 0.0, None)?;
        callbacks.add_updater(&mut store, line.node_id(), MATCH_LINE_ENDPOINTS, 0.0, None)?;
    }
    Ok((scene.into_execution()?, callbacks))
}

/// Build the static Typst reference scene through the shared semantic text resource path.
#[cfg(all(feature = "typst", feature = "bundled-fonts"))]
pub fn typst_text_reference() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let label = scene.typst(
        Typst::new("*Hello* from _Typst!_")
            .with_font_size(72.0)
            .color(Color::rgba(
                247.0 / 255.0,
                217.0 / 255.0,
                111.0 / 255.0,
                1.0,
            )),
    )?;
    scene.add(&label).map_err(|error| error.to_string())?;
    Ok(scene.into_execution()?)
}

/// Build the static MathTypst reference scene through the shared semantic text resource path.
#[cfg(all(feature = "typst", feature = "bundled-fonts"))]
pub fn math_typst_text_reference() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let equation = scene
        .math_typst(MathTypst::new("sum_(k=1)^n k = frac(n(n + 1), 2)").with_font_size(72.0))?;
    scene.add(&equation).map_err(|error| error.to_string())?;
    Ok(scene.into_execution()?)
}

/// Execute the paired affine-completion example and return its settled session.
///
/// Both animation declarations exist before execution starts. Completion persists
/// each endpoint into authored state and releases its timeline driver, so an
/// intervening authored setter and a later replay use the same canonical path.
pub fn live_affine_completion() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let circle = scene.circle(1.0)?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    let mut first_target = circle.target_editor()?;
    first_target.set_translation(2.0, -2.0)?;
    let first = scene.declare_transform_to(
        &circle,
        &first_target,
        AnimationOptions::new()
            .run_time(2.0)
            .rate_func(RateFunction::Linear),
    )?;
    let mut second_target = circle.target_editor()?;
    second_target.set_translation(5.0, -2.0)?;
    let mut session = scene.into_execution()?;
    {
        let first_segment = session.live().play_animation(&first)?;
        session
            .live()
            .advance_segment_to(first_segment, first_segment.end_time())?;
        assert!(!session.live().segment_state(first_segment).is_complete());
        session.live().complete_segment(first_segment)?;
        assert!(session.live().segment_state(first_segment).is_complete());
        assert_eq!(
            session.scene().effective(&circle)?.transform.translation,
            Vec2::new(2.0, -2.0)
        );
        let first_authored = session.scene().authored(&circle)?.transform.translation;
        assert_eq!((first_authored.x, first_authored.y), (2.0, -2.0));

        session.scene_mut().set_translation(&circle, 3.0, -2.0)?;
        assert_eq!(
            session.scene().effective(&circle)?.transform.translation,
            Vec2::new(3.0, -2.0)
        );

        let next_frame = session.live().wait_segment(0.25)?;
        session
            .live()
            .advance_segment_to(next_frame, next_frame.end_time())?;
        session.live().complete_segment(next_frame)?;
        assert_eq!(
            session.scene().effective(&circle)?.transform.translation,
            Vec2::new(3.0, -2.0),
            "released timeline state must not overwrite the later authored setter",
        );
        let edited_authored = session.scene().authored(&circle)?.transform.translation;
        assert_eq!((edited_authored.x, edited_authored.y), (3.0, -2.0));

        let second = session.scene_mut().declare_transform_to(
            &circle,
            &second_target,
            AnimationOptions::new()
                .run_time(2.0)
                .rate_func(RateFunction::Linear),
        )?;
        let second_segment = session.live().play_animation(&second)?;
        session
            .live()
            .advance_segment_to(second_segment, second_segment.start_time() + 1.0)?;
        assert_eq!(
            session.scene().effective(&circle)?.transform.translation,
            Vec2::new(4.0, -2.0),
            "the second declaration must capture the current effective source",
        );
        session
            .live()
            .advance_segment_to(second_segment, second_segment.end_time())?;
        session.live().complete_segment(second_segment)?;
        assert!(session.live().segment_state(second_segment).is_complete());
        assert_eq!(
            session.scene().effective(&circle)?.transform.translation,
            Vec2::new(5.0, -2.0)
        );
        let final_authored = session.scene().authored(&circle)?.transform.translation;
        assert_eq!((final_authored.x, final_authored.y), (5.0, -2.0));
    }
    Ok(session)
}

/// Execute the paired ordinary affine-play example on one live runtime.
///
/// Targets are authored before execution. Each play is declared and activated
/// atomically against the current effective state, while the intervening wait
/// and authored shift publish through the same continuation/session authority.
pub fn ordinary_affine_play() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4)?;
    circle.set_fill(0.0, 0.4, 1.0, 1.0)?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    let mut first_target = circle.target_editor()?;
    first_target.set_translation(2.0, -1.0)?;
    let linear = |duration| {
        AnimationOptions::new()
            .run_time(duration)
            .rate_func(RateFunction::Linear)
    };

    let mut session = scene.into_execution()?;
    {
        let first = session.live().declare_and_activate_transform_to(
            &circle,
            &first_target,
            linear(2.0),
        )?;
        assert_eq!((first.start_time(), first.end_time()), (0.0, 2.0));
        session.live().advance_segment_to(first, first.end_time())?;
        session.live().complete_segment(first)?;
        assert_eq!(
            session.scene().effective_layout(&circle)?.center,
            (2.0, -1.0)
        );
    }
    assert_eq!(session.session().frame().time, 2.0);

    {
        let wait = session.live().wait_segment(1.0)?;
        assert_eq!((wait.start_time(), wait.end_time()), (2.0, 3.0));
        session.live().advance_segment_to(wait, wait.end_time())?;
        session.live().complete_segment(wait)?;
        assert_eq!(
            session.scene().effective_layout(&circle)?.center,
            (2.0, -1.0)
        );
        session
            .scene_mut()
            .shift_3d(&circle, crate::SemanticVec3::new(1.0, 0.0, 0.0))?;
        assert_eq!(
            session.scene().effective_layout(&circle)?.center,
            (3.0, -1.0)
        );
    }
    assert_eq!(session.session().frame().time, 3.0);

    {
        let second_target = session.scene_mut().target_editor(&circle)?;
        session
            .scene_mut()
            .set_translation(&second_target, 5.0, -1.0)?;
        let second = session.live().declare_and_activate_transform_to(
            &circle,
            &second_target,
            linear(1.0),
        )?;
        assert_eq!((second.start_time(), second.end_time()), (3.0, 4.0));
        session
            .live()
            .advance_segment_to(second, second.end_time())?;
        session.live().complete_segment(second)?;
        assert_eq!(
            session.scene().effective_layout(&circle)?.center,
            (5.0, -1.0)
        );
        let authored = session.scene().authored(&circle)?.transform.translation;
        assert_eq!((authored.x, authored.y), (5.0, -1.0));
    }
    assert_eq!(session.session().frame().time, 4.0);
    Ok(session)
}

/// Ordinary Rust continuation used unchanged by native and direct Rust/WASM hosts.
///
/// Persistent edits and target construction use the owning [`Scene`].
/// [`crate::LiveSession`] schedules the segments. The host drives each returned
/// segment and admits its renderer publication.
pub struct OrdinaryAffineContinuation {
    circle: Mobject,
    first_target: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryAffineContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        let linear = |duration| {
            AnimationOptions::new()
                .run_time(duration)
                .rate_func(RateFunction::Linear)
        };
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_transform_to(
                        &self.circle,
                        &self.first_target,
                        linear(2.0),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                self.stage = 2;
                scene
                    .live()
                    .wait_segment(1.0)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                // This resumes after the wait's no-op endpoint. It proves that
                // authored edits and late targets keep using the one live session.
                scene
                    .shift_3d(&self.circle, crate::SemanticVec3::new(1.0, 0.0, 0.0))
                    .map_err(|error| error.to_string())?;
                let late_target = scene
                    .target_editor(&self.circle)
                    .map_err(|error| error.to_string())?;
                scene
                    .set_translation(&late_target, 5.0, -1.0)
                    .map_err(|error| error.to_string())?;
                self.stage = 3;
                scene
                    .live()
                    .declare_and_activate_transform_to(&self.circle, &late_target, linear(1.0))
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                self.stage = 4;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary affine continuation resumed after it finished".to_owned()),
        }
    }
}

/// Build the ordinary affine continuation program without selecting a platform host.
///
/// The scene matches the ordinary affine example: an opaque blue radius-0.4 circle
/// moves to `(2, -1)` over two seconds, waits one second, is shifted to `(3, -1)`,
/// then a late live target moves it to `(5, -1)` over one second.
pub fn ordinary_affine_continuation_program(
) -> Result<LiveProgram<OrdinaryAffineContinuation>, String> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4).map_err(|error| error.to_string())?;
    circle
        .set_fill(0.0, 0.4, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    let mut first_target = circle.target_editor().map_err(|error| error.to_string())?;
    first_target
        .set_translation(2.0, -1.0)
        .map_err(|error| error.to_string())?;
    scene
        .into_live_program(OrdinaryAffineContinuation {
            circle,
            first_target,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Ordinary continuation that creates fully configured detached primitives after
/// a shared wait, then admits them through the same live session.
pub struct OrdinaryLivePrimitiveConstructionContinuation {
    stage: u8,
}

impl LiveContinuation for OrdinaryLivePrimitiveConstructionContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .wait_segment(1.0)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let mut circle_options =
                    crate::ManimGeometryOptions::circle(0.3).map_err(|error| error.to_string())?;
                circle_options
                    .set_translation(2.0, -1.0)
                    .map_err(|error| error.to_string())?;
                circle_options
                    .set_scale(1.5, 1.5)
                    .map_err(|error| error.to_string())?;
                circle_options
                    .set_fill(0.0, 0.4, 1.0, 0.6)
                    .map_err(|error| error.to_string())?;
                circle_options
                    .set_stroke_width(0.08)
                    .map_err(|error| error.to_string())?;
                circle_options
                    .set_stroke_opacity(0.9)
                    .map_err(|error| error.to_string())?;
                let circle = scene
                    .geometry(circle_options)
                    .map_err(|error| error.to_string())?;
                if scene
                    .contains_direct(&circle)
                    .map_err(|error| error.to_string())?
                {
                    return Err("new live Circle must be detached before admission".into());
                }
                scene.add(&circle).map_err(|error| error.to_string())?;

                let mut square_options =
                    crate::ManimGeometryOptions::square(0.5).map_err(|error| error.to_string())?;
                square_options
                    .set_translation(-2.0, 1.0)
                    .map_err(|error| error.to_string())?;
                square_options
                    .set_rotation(0.25)
                    .map_err(|error| error.to_string())?;
                square_options
                    .set_color(0.2, 0.9, 0.3, 1.0)
                    .map_err(|error| error.to_string())?;
                square_options
                    .set_fill_opacity(0.7)
                    .map_err(|error| error.to_string())?;
                square_options
                    .set_object_opacity(0.75)
                    .map_err(|error| error.to_string())?;
                let square = scene
                    .geometry(square_options)
                    .map_err(|error| error.to_string())?;
                if scene
                    .contains_direct(&square)
                    .map_err(|error| error.to_string())?
                {
                    return Err("new live Square must be detached before admission".into());
                }
                scene.add(&square).map_err(|error| error.to_string())?;

                self.stage = 2;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary live primitive construction resumed after it finished".into()),
        }
    }
}

/// Build the paired Python/Rust live primitive construction example without a
/// platform host. Circle and Square options are validated before either
/// detached identity is published; admission remains a separate live action.
pub fn ordinary_live_primitive_construction_program(
) -> Result<LiveProgram<OrdinaryLivePrimitiveConstructionContinuation>, String> {
    let mut scene = Scene::new();
    let mut anchor = scene.circle(0.2).map_err(|error| error.to_string())?;
    anchor
        .set_fill(1.0, 1.0, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    scene.add(&anchor).map_err(|error| error.to_string())?;
    scene
        .into_live_program(OrdinaryLivePrimitiveConstructionContinuation { stage: 0 })
        .map_err(|error| error.to_string())
}

/// Scalar continuation that keeps the signal timeline and persistent setter in Rust.
pub struct OrdinaryValueTrackerContinuation {
    tracker: ValueTracker,
    stage: u8,
}

impl LiveContinuation for OrdinaryValueTrackerContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .associate_value_tracker(&self.tracker)
                    .map_err(|error| error.to_string())?;
                scene
                    .live()
                    .declare_and_activate_value_tracker(
                        &self.tracker,
                        2.0,
                        2.0,
                        RateFunction::Linear,
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                // Completion releases the first track. This setter is one
                // authored hold at t=2, not a host-side scalar cache.
                scene
                    .set_value(&self.tracker, 3.0)
                    .map_err(|error| error.to_string())?;
                self.stage = 2;
                scene
                    .live()
                    .wait_segment(1.0)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                self.stage = 3;
                scene
                    .live()
                    .declare_and_activate_value_tracker(
                        &self.tracker,
                        5.0,
                        1.0,
                        RateFunction::Linear,
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                self.stage = 4;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary ValueTracker continuation resumed after it finished".to_owned()),
        }
    }
}

/// Build the paired Python/Rust scalar continuation without selecting a host.
///
/// A white circle follows `offset + tracker * RIGHT`: the tracker moves from
/// `0` to `2` over two seconds, is held at `3` through a one-second wait, and
/// then moves from `3` to `5` over one second. The returned `LiveProgram` owns
/// the one session, segment lifecycle, and renderer publication barriers.
pub fn ordinary_value_tracker_continuation_program(
) -> Result<LiveProgram<OrdinaryValueTrackerContinuation>, String> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4).map_err(|error| error.to_string())?;
    circle
        .set_fill(1.0, 1.0, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    // Model a host-language tracker constructed before its eventual Scene body:
    // the shared store owns its identity/value while it is detached. The first
    // continuation step enrolls this same handle through Scene.
    let tracker = ValueTracker::detached(Rc::clone(scene.integration_store()), 0.0)
        .map_err(|error| error.to_string())?;
    let position = scene
        .position_from_tracker(
            &tracker,
            SemanticVec3::new(1.0, 0.0, 0.0),
            SemanticVec3::new(-2.0, 0.0, 0.0),
        )
        .map_err(|error| error.to_string())?;
    scene
        .bind_position(&circle, &position)
        .map_err(|error| error.to_string())?;

    scene
        .into_live_program(OrdinaryValueTrackerContinuation { stage: 0, tracker })
        .map_err(|error| error.to_string())
}

/// One flat Parallel/Sequence continuation over the same shared live session.
pub struct OrdinaryCompositionContinuation {
    left: Mobject,
    right: Mobject,
    left_position: Mobject,
    right_position: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryCompositionContinuation {
    type Error = String;
    // This paired composition only queries and mutates its owned scene and
    // builds local requests; it performs no callbacks or external host work.
    const EFFECTS: crate::ContinuationEffects = crate::ContinuationEffects::SceneOnly;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        let linear = |duration| {
            AnimationOptions::new()
                .run_time(duration)
                .rate_func(RateFunction::Linear)
        };
        match self.stage {
            0 => {
                self.stage = 1;
                let requests = [
                    TransformToRequest::new(&self.left, &self.left_position, linear(2.0)),
                    TransformToRequest::new(&self.right, &self.right_position, linear(2.0)),
                ];
                scene
                    .live()
                    .declare_and_activate_transform_composition(
                        SemanticAnimationCompositionKind::Parallel,
                        &requests,
                        AnimationOptions::new()
                            .lag_ratio(0.0)
                            .rate_func(RateFunction::Linear),
                        AnimationOptions::new().rate_func(RateFunction::Linear),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let left_fill = scene
                    .target_editor(&self.left)
                    .map_err(|error| error.to_string())?;
                scene
                    .set_fill_rgb(&left_fill, 1.0, 0.0, 0.0, 1.0)
                    .map_err(|error| error.to_string())?;
                let right_fill = scene
                    .target_editor(&self.right)
                    .map_err(|error| error.to_string())?;
                scene
                    .set_fill_rgb(&right_fill, 0.0, 0.0, 1.0, 1.0)
                    .map_err(|error| error.to_string())?;
                self.stage = 2;
                let requests = [
                    TransformToRequest::new(&self.left, &left_fill, linear(1.0)),
                    TransformToRequest::new(&self.right, &right_fill, linear(1.0)),
                ];
                scene
                    .live()
                    .declare_and_activate_transform_composition(
                        SemanticAnimationCompositionKind::Sequence,
                        &requests,
                        AnimationOptions::new()
                            .lag_ratio(1.0)
                            .rate_func(RateFunction::Linear),
                        AnimationOptions::new().rate_func(RateFunction::Linear),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                self.stage = 3;
                scene
                    .set_fill_rgb(&self.left, 0.0, 1.0, 0.0, 1.0)
                    .map_err(|error| error.to_string())?;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary composition continuation resumed after it finished".to_owned()),
        }
    }
}

/// Build the paired Python/Rust flat composition continuation without choosing a host.
pub fn ordinary_composition_continuation_program(
) -> Result<LiveProgram<OrdinaryCompositionContinuation>, String> {
    let mut scene = Scene::new();
    let mut left = scene.circle(0.4).map_err(|error| error.to_string())?;
    left.set_fill(1.0, 1.0, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    left.set_translation(-2.0, 0.0)
        .map_err(|error| error.to_string())?;
    let mut right = scene.circle(0.4).map_err(|error| error.to_string())?;
    right
        .set_fill(1.0, 1.0, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    right
        .set_translation(2.0, 0.0)
        .map_err(|error| error.to_string())?;
    scene.add(&left).map_err(|error| error.to_string())?;
    scene.add(&right).map_err(|error| error.to_string())?;

    let mut left_position = left.target_editor().map_err(|error| error.to_string())?;
    left_position
        .set_translation(-2.0, 1.0)
        .map_err(|error| error.to_string())?;
    let mut right_position = right.target_editor().map_err(|error| error.to_string())?;
    right_position
        .set_translation(2.0, -1.0)
        .map_err(|error| error.to_string())?;
    scene
        .into_live_program(OrdinaryCompositionContinuation {
            left,
            right,
            left_position,
            right_position,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// The four-dot Succession tutorial with default Smooth child timing.
pub struct OrdinarySuccession {
    dots: Vec<Mobject>,
    targets: Vec<Mobject>,
    activated: bool,
}

impl LiveContinuation for OrdinarySuccession {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, String> {
        let live = &mut scene.live();
        if self.activated {
            return Ok(crate::ContinuationStep::Finished);
        }
        let requests = self
            .dots
            .iter()
            .zip(&self.targets)
            .map(|(source, target)| {
                TransformToRequest::new(source, target, AnimationOptions::new())
            })
            .collect::<Vec<_>>();
        let segment = live
            .declare_and_activate_transform_composition(
                SemanticAnimationCompositionKind::Sequence,
                &requests,
                AnimationOptions::new()
                    .lag_ratio(1.0)
                    .rate_func(RateFunction::Linear),
                AnimationOptions::new().rate_func(RateFunction::Linear),
            )
            .map_err(|error| error.to_string())?;
        self.activated = true;
        Ok(crate::ContinuationStep::Await(segment))
    }
}

/// Same geometry, colors, eager target capture and timing as `manim_example_succession.py`.
pub fn ordinary_succession_program() -> Result<LiveProgram<OrdinarySuccession>, String> {
    let mut scene = Scene::new();
    let positions = [(-2.0, 2.0), (-2.0, -2.0), (2.0, -2.0), (2.0, 2.0)];
    let colors = [
        (88.0, 196.0, 221.0),
        (197.0, 95.0, 115.0),
        (131.0, 193.0, 103.0),
        (247.0, 217.0, 111.0),
    ];
    let mut dots = Vec::with_capacity(4);
    let mut targets = Vec::with_capacity(4);
    for (index, ((x, y), (red, green, blue))) in positions.iter().zip(colors).enumerate() {
        let mut dot = scene.circle(0.16).map_err(|error| error.to_string())?;
        dot.set_fill(red / 255.0, green / 255.0, blue / 255.0, 1.0)
            .map_err(|error| error.to_string())?;
        dot.set_stroke_width(0.0)
            .map_err(|error| error.to_string())?;
        dot.set_translation(*x, *y)
            .map_err(|error| error.to_string())?;
        scene.add(&dot).map_err(|error| error.to_string())?;
        let mut target = dot.target_editor().map_err(|error| error.to_string())?;
        let (target_x, target_y) = positions[(index + 1) % positions.len()];
        target
            .set_translation(target_x, target_y)
            .map_err(|error| error.to_string())?;
        dots.push(dot);
        targets.push(target);
    }
    scene
        .into_live_program(OrdinarySuccession {
            dots,
            targets,
            activated: false,
        })
        .map_err(|error| error.to_string())
}

/// One ordinary transform continuation whose effective frame is completed by
/// two ordered host callbacks at every required phase.
pub struct OrdinaryCallbackContinuation {
    circle: Mobject,
    family: crate::MobjectFamily,
    target: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryCallbackContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_transform_to(
                        &self.circle,
                        &self.target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Linear),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let paint = scene
                    .effective(&self.circle)
                    .map_err(|error| error.to_string())?;
                assert_eq!(paint.fill_opacity(), 0.75);
                assert_eq!(paint.stroke_opacity(), 1.0);
                // Captured callback alpha must survive RGB edits; absolute
                // opacity edits must not multiply its intrinsic alpha again.
                let copied = scene
                    .target_editor(&self.circle)
                    .map_err(|error| error.to_string())?;
                scene
                    .set_color_rgba(&copied, 1.0, 0.0, 0.0, 1.0)
                    .map_err(|error| error.to_string())?;
                assert_eq!(
                    copied.fill_opacity().map_err(|error| error.to_string())?,
                    0.75
                );
                scene
                    .set_fill_opacity(&copied, 0.5)
                    .map_err(|error| error.to_string())?;
                assert_eq!(
                    copied.fill_opacity().map_err(|error| error.to_string())?,
                    0.5
                );
                scene
                    .set_stroke_opacity(&copied, 0.25)
                    .map_err(|error| error.to_string())?;
                assert_eq!(
                    copied.stroke_opacity().map_err(|error| error.to_string())?,
                    0.25
                );
                scene
                    .set_opacity(&copied, 0.4)
                    .map_err(|error| error.to_string())?;
                assert_eq!(
                    copied.fill_opacity().map_err(|error| error.to_string())?,
                    0.4
                );
                assert_eq!(
                    copied.stroke_opacity().map_err(|error| error.to_string())?,
                    0.4
                );
                assert_eq!(
                    copied
                        .state()
                        .map_err(|error| error.to_string())?
                        .style
                        .object_opacity,
                    0.5
                );
                let layout = scene
                    .effective_family_layout(&self.family)
                    .map_err(|error| error.to_string())?;
                assert!((layout.center.0 - 2.0).abs() < 1e-6);
                assert!((layout.center.1 - 1.0).abs() < 1e-6);
                assert!((layout.width - 0.8).abs() < 1e-6);
                assert!((layout.height - 0.8).abs() < 1e-6);
                let probe = scene
                    .geometry(
                        crate::ManimGeometryOptions::square(0.2)
                            .map_err(|error| error.to_string())?,
                    )
                    .map_err(|error| error.to_string())?;
                let source = crate::LayoutAnchor::from(&probe);
                let args = crate::semantic_mobject::ManimNextToArgs {
                    direction: (1.0, 0.0),
                    buff: 0.1,
                    aligned_edge: (0.0, 0.0),
                    mask: (1.0, 1.0),
                };
                scene
                    .next_layout_to_aligned(
                        &source,
                        crate::LayoutTarget::Mobject(&self.circle),
                        &source,
                        args,
                    )
                    .map_err(|error| error.to_string())?;
                let center = probe.center().map_err(|error| error.to_string())?;
                assert!((center.0 - 2.6).abs() < 1e-6);
                assert!((center.1 - 1.0).abs() < 1e-6);
                let before = scene
                    .effective(&self.circle)
                    .map_err(|error| error.to_string())?;
                let source = crate::LayoutAnchor::from(&self.circle);
                let error = scene
                    .next_layout_to_aligned(
                        &source,
                        crate::LayoutTarget::Mobject(&probe),
                        &source,
                        args,
                    )
                    .unwrap_err();
                assert!(matches!(
                    error,
                    crate::AuthoringError::Unsupported(
                        crate::UnsupportedAuthoringOperation::PlacementEffectiveAffineDriver
                    )
                ));
                assert_eq!(
                    scene
                        .effective(&self.circle)
                        .map_err(|error| error.to_string())?,
                    before
                );
                self.stage = 2;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary callback continuation resumed after it finished".to_owned()),
        }
    }
}

/// Build the paired callback-aware continuation for direct Rust hosts.
///
/// The blue circle moves to `(2, 0)` over one second. At each compiler-selected
/// phase, callback A moves the effective row to `y=1`; callback B observes A's
/// write, sets fill alpha to `0.75`, and sets object opacity to `0.5`. The returned callable table owns only
/// opaque Rust functions; the program/session retains schedule and timeline state.
pub fn ordinary_callback_continuation_program() -> Result<
    (
        LiveProgram<OrdinaryCallbackContinuation>,
        RustHostCallbackTable,
    ),
    String,
> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4).map_err(|error| error.to_string())?;
    circle
        .set_fill(0.0, 0.4, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    scene.add(&circle).map_err(|error| error.to_string())?;
    let family = scene
        .family(&[(&circle).into()])
        .map_err(|error| error.to_string())?;

    let callbacks = ordered_affine_callbacks(Some(0.75)).map_err(|error| error.to_string())?;
    {
        let mut store = scene.integration_store().borrow_mut();
        callbacks
            .add_updater(&mut store, circle.node_id(), SET_Y, 0.0, None)
            .map_err(|error| error.to_string())?;
        callbacks
            .add_updater(&mut store, circle.node_id(), SET_OPACITY, 0.0, None)
            .map_err(|error| error.to_string())?;
    }
    // The paired Python proof creates its target after callback registration too.
    // Before bootstrap, this remains an authored detached target with no runtime
    // copy or callback-table duplication.
    let mut target = circle.target_editor().map_err(|error| error.to_string())?;
    target
        .set_translation(2.0, 0.0)
        .map_err(|error| error.to_string())?;

    let program = scene
        .into_live_program(OrdinaryCallbackContinuation {
            circle,
            family,
            target,
            stage: 0,
        })
        .map_err(|error| error.to_string())?;
    Ok((program, callbacks))
}

/// Continuation for the paired sparse callback-read example.
pub struct OrdinaryCallbackSparseReadsContinuation {
    tracker: ValueTracker,
    stage: u8,
}

impl LiveContinuation for OrdinaryCallbackSparseReadsContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .wait_segment(0.25)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                self.stage = 2;
                scene
                    .live()
                    .declare_and_activate_value_tracker(
                        &self.tracker,
                        2.0,
                        1.0,
                        RateFunction::Linear,
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                scene
                    .set_value(&self.tracker, 3.0)
                    .map_err(|error| error.to_string())?;
                self.stage = 3;
                scene
                    .live()
                    .wait_segment(0.25)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                self.stage = 4;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary sparse-read continuation resumed after it finished".to_owned()),
        }
    }
}

#[derive(Debug)]
struct SparseReadExampleError(String);

impl std::fmt::Display for SparseReadExampleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for SparseReadExampleError {}

/// Build the paired sparse callback-read scene for native and direct Rust/WASM hosts.
///
/// A callback on the blue circle reads an unbound, root-scoped scalar and a
/// separate static anchor through the exact pending phase. It first observes the
/// scalar before any track exists, then follows `0 -> 2` over one second and a
/// persistent hold at `3` through the final wait. The callable rejects a repeated
/// invocation at one authored phase time instead of replaying host behavior.
pub fn ordinary_callback_sparse_reads_program() -> Result<
    (
        LiveProgram<OrdinaryCallbackSparseReadsContinuation>,
        RustHostCallbackTable,
    ),
    String,
> {
    let mut scene = Scene::new();
    let mut anchor = scene.circle(0.4).map_err(|error| error.to_string())?;
    anchor
        .set_fill(0.0, 0.4, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    anchor
        .set_translation(-1.0, 1.0)
        .map_err(|error| error.to_string())?;
    let mut circle = scene.circle(0.4).map_err(|error| error.to_string())?;
    circle
        .set_fill(0.0, 0.4, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    scene.add(&anchor).map_err(|error| error.to_string())?;
    scene.add(&circle).map_err(|error| error.to_string())?;
    let tracker = scene
        .value_tracker(0.0)
        .map_err(|error| error.to_string())?;

    let nested = scene
        .family(&[(&circle).into(), (&anchor).into()])
        .map_err(|error| error.to_string())?;
    let family = scene
        .family(&[(&nested).into(), (&circle).into()])
        .map_err(|error| error.to_string())?;
    let missing = scene.circle(0.1).map_err(|error| error.to_string())?;
    let invalid_family = scene
        .family(&[(&circle).into(), (&missing).into()])
        .map_err(|error| error.to_string())?;
    let tracker_id = tracker.node_id();
    let anchor_id = anchor.node_id();
    let mut observed_phase_times = Vec::new();
    let mut callbacks = RustHostCallbackTable::new();
    callbacks
        .insert(FOLLOW_SPARSE_READS, move |context| {
            if observed_phase_times.contains(&context.time()) {
                return Err(SparseReadExampleError(format!(
                    "sparse-read callback repeated authored phase {}",
                    context.time()
                )));
            }
            observed_phase_times.push(context.time());
            // Same operation as the paired Python callback: a preceding leaf
            // edit, nested alias translation, caught late failure, then retry.
            let mut prior = context.target_state().transform;
            prior.translation.x += 0.25;
            context
                .set_target_transform(prior)
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            context
                .shift_family(&family, 1.0, 0.0)
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            assert!(
                (context.target_state().transform.translation.x - (prior.translation.x + 1.0))
                    .abs()
                    < 1e-5
            );
            let shifted = *context.target_state();
            assert!(context.shift_family(&invalid_family, 1.0, 0.0).is_err());
            assert_eq!(*context.target_state(), shifted);
            context
                .shift_family(&family, -1.0, 0.0)
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            assert!(
                (context.target_state().transform.translation.x - prior.translation.x).abs() < 1e-5
            );
            context
                .paint_family(
                    &family,
                    crate::FamilyPaint::Fill {
                        color: None,
                        opacity: Some(0.6),
                    },
                )
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            context
                .paint_family(
                    &family,
                    crate::FamilyPaint::Color(Color::rgba(0.0, 0.4, 1.0, 0.9)),
                )
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            assert!((context.target_state().style.fill.unwrap().alpha - 0.6).abs() < 1e-6);
            assert!(context
                .paint_family(
                    &invalid_family,
                    crate::FamilyPaint::Fill {
                        color: None,
                        opacity: Some(0.1)
                    }
                )
                .is_err());
            assert!((context.target_state().style.fill.unwrap().alpha - 0.6).abs() < 1e-6);
            let scalar = context
                .scalar_signal(tracker_id)
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            let anchor = context
                .read_object(anchor_id)
                .map_err(|error| SparseReadExampleError(error.to_string()))?;
            let center = anchor.bounds.ok_or_else(|| {
                SparseReadExampleError("sparse-read anchor has no layout bounds".to_owned())
            })?;
            let mut transform = context.target_state().transform;
            let center = center.center();
            transform.translation = Vec2::new(center.x + scalar, center.y);
            context
                .set_target_transform(transform)
                .map_err(|error| SparseReadExampleError(error.to_string()))
        })
        .map_err(|error| error.to_string())?;
    callbacks
        .add_updater(
            &mut scene.integration_store().borrow_mut(),
            circle.node_id(),
            FOLLOW_SPARSE_READS,
            0.0,
            None,
        )
        .map_err(|error| error.to_string())?;

    let program = scene
        .into_live_program(OrdinaryCallbackSparseReadsContinuation { tracker, stage: 0 })
        .map_err(|error| error.to_string())?;
    Ok((program, callbacks))
}

/// Ordinary FadeIn/FadeOut continuation used unchanged by native and direct Rust/WASM hosts.
///
/// The circle begins detached, enters and exits through the shared appearance/membership
/// publication, remains absent for one ordinary wait, then re-enters with the same semantic
/// identity. This continuation owns no membership mirror or appearance scheduler.
pub struct OrdinaryFadeContinuation {
    circle: Mobject,
    semantic_id: SemanticNodeId,
    authored_style: SemanticStyle,
    stage: u8,
}

impl LiveContinuation for OrdinaryFadeContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        let linear = AnimationOptions::new()
            .run_time(1.0)
            .rate_func(RateFunction::Linear);
        match self.stage {
            0 => {
                if scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                {
                    return Err("FadeIn example target must begin detached".into());
                }
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_fade(&self.circle, SemanticFadeDirection::In, linear)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let effective = scene
                    .effective(&self.circle)
                    .map_err(|error| error.to_string())?;
                let authored = scene
                    .authored(&self.circle)
                    .map_err(|error| error.to_string())?;
                if !scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                    || effective.appearance != 1.0
                    || authored.style != self.authored_style
                {
                    return Err("FadeIn did not publish its exact shared endpoint".into());
                }
                self.stage = 2;
                scene
                    .live()
                    .declare_and_activate_fade(&self.circle, SemanticFadeDirection::Out, linear)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                if scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                    || scene.effective(&self.circle).is_ok()
                    || self.circle.node_id() != self.semantic_id
                {
                    return Err("FadeOut did not detach the original semantic handle".into());
                }
                self.stage = 3;
                scene
                    .live()
                    .wait_segment(0.25)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                if scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                {
                    return Err("fade target re-entered before the detached wait completed".into());
                }
                scene.add(&self.circle).map_err(|error| error.to_string())?;
                let effective = scene
                    .effective(&self.circle)
                    .map_err(|error| error.to_string())?;
                let authored = scene
                    .authored(&self.circle)
                    .map_err(|error| error.to_string())?;
                if self.circle.node_id() != self.semantic_id
                    || !scene
                        .contains_direct(&self.circle)
                        .map_err(|error| error.to_string())?
                    || effective.appearance != 1.0
                    || authored.style != self.authored_style
                {
                    return Err("ordinary re-add did not preserve fade identity and style".into());
                }
                self.stage = 4;
                scene
                    .live()
                    .wait_segment(0.0)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            4 => {
                if self.circle.node_id() != self.semantic_id
                    || !scene
                        .contains_direct(&self.circle)
                        .map_err(|error| error.to_string())?
                    || scene
                        .authored(&self.circle)
                        .map_err(|error| error.to_string())?
                        .style
                        != self.authored_style
                {
                    return Err("re-added fade handle changed before final admission".into());
                }
                self.stage = 5;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary fade continuation resumed after it finished".into()),
        }
    }
}

/// Build the paired ordinary fade program without selecting a platform host.
///
/// The authored circle stays blue and fully opaque throughout. Only runtime appearance and exact
/// root membership change, and the final ordinary add reuses the original semantic handle.
pub fn ordinary_fade_continuation_program() -> Result<LiveProgram<OrdinaryFadeContinuation>, String>
{
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4).map_err(|error| error.to_string())?;
    circle
        .set_fill(0.0, 0.4, 1.0, 1.0)
        .map_err(|error| error.to_string())?;
    let semantic_id = circle.node_id();
    let authored_style = circle.state().map_err(|error| error.to_string())?.style;
    scene
        .into_live_program(OrdinaryFadeContinuation {
            circle,
            semantic_id,
            authored_style,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Ordinary single-leaf Create continuation shared by native and direct Rust/WASM hosts.
pub struct OrdinaryCreateContinuation {
    circle: Mobject,
    semantic_id: SemanticNodeId,
    authored_style: SemanticStyle,
    stage: u8,
}

impl LiveContinuation for OrdinaryCreateContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                if scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                {
                    return Err("Create example target must begin detached".into());
                }
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_create(
                        &self.circle,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let authored = scene
                    .authored(&self.circle)
                    .map_err(|error| error.to_string())?;
                if self.circle.node_id() != self.semantic_id
                    || !scene
                        .contains_direct(&self.circle)
                        .map_err(|error| error.to_string())?
                    || authored.style != self.authored_style
                {
                    return Err("Create did not publish its exact shared endpoint".into());
                }
                self.stage = 2;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary Create continuation resumed after it finished".into()),
        }
    }
}

/// Build the paired ordinary Create program without selecting a platform host.
pub fn ordinary_create_continuation_program(
) -> Result<LiveProgram<OrdinaryCreateContinuation>, String> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(1.0).map_err(|error| error.to_string())?;
    circle
        .set_fill(209.0 / 255.0, 71.0 / 255.0, 189.0 / 255.0, 0.5)
        .map_err(|error| error.to_string())?;
    let semantic_id = circle.node_id();
    let authored_style = circle.state().map_err(|error| error.to_string())?.style;
    scene
        .into_live_program(OrdinaryCreateContinuation {
            circle,
            semantic_id,
            authored_style,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Target-neutral shared Grow/Spin/Shrink lifecycle proof.
pub struct OrdinaryAffineLifecycleContinuation {
    square: Mobject,
    semantic_id: SemanticNodeId,
    authored_style: SemanticStyle,
    stage: u8,
}

impl LiveContinuation for OrdinaryAffineLifecycleContinuation {
    type Error = String;
    // This paired scene continuation only queries and mutates its owned scene;
    // it performs no host I/O, callback dispatch, or external-time work.
    const EFFECTS: crate::ContinuationEffects = crate::ContinuationEffects::SceneOnly;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, String> {
        let options = AnimationOptions::new()
            .run_time(1.0)
            .rate_func(RateFunction::Smooth);
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_affine_lifecycle(
                        &self.square,
                        AffineLifecycleDirection::IntroduceFrom,
                        AffineLifecycleEndpoint::Point {
                            x: 0.0,
                            y: 0.0,
                            rotation_offset: -std::f64::consts::PI / 2.0,
                            point_color: Some(Color::RED),
                        },
                        options,
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                if self.square.node_id() != self.semantic_id
                    || !scene
                        .contains_direct(&self.square)
                        .map_err(|error| error.to_string())?
                    || scene
                        .authored(&self.square)
                        .map_err(|error| error.to_string())?
                        .style
                        != self.authored_style
                {
                    return Err("affine introduction changed authored identity or style".into());
                }
                self.stage = 2;
                scene
                    .live()
                    .declare_and_activate_affine_lifecycle(
                        &self.square,
                        AffineLifecycleDirection::RemoveTo,
                        AffineLifecycleEndpoint::EffectiveCenter,
                        options,
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                if scene
                    .contains_direct(&self.square)
                    .map_err(|error| error.to_string())?
                    || self.square.node_id() != self.semantic_id
                {
                    return Err("affine removal did not detach the original object".into());
                }
                self.stage = 3;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("affine lifecycle continuation resumed after completion".into()),
        }
    }
}

pub fn ordinary_affine_lifecycle_program(
) -> Result<LiveProgram<OrdinaryAffineLifecycleContinuation>, String> {
    let scene = Scene::new();
    let mut square = Mobject::manim_square(Rc::clone(scene.integration_store()), 1.0)
        .map_err(|error| error.to_string())?;
    square
        .set_fill(
            f64::from(Color::BLUE.red),
            f64::from(Color::BLUE.green),
            f64::from(Color::BLUE.blue),
            0.7,
        )
        .map_err(|error| error.to_string())?;
    let semantic_id = square.node_id();
    let authored_style = square.state().map_err(|error| error.to_string())?.style;
    scene
        .into_live_program(OrdinaryAffineLifecycleContinuation {
            square,
            semantic_id,
            authored_style,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Literal `Uncreate(Square())` continuation shared by native and direct Rust/WASM hosts.
pub struct OrdinaryUncreateContinuation {
    square: Mobject,
    semantic_id: SemanticNodeId,
    stage: u8,
}

impl LiveContinuation for OrdinaryUncreateContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                if scene
                    .contains_direct(&self.square)
                    .map_err(|error| error.to_string())?
                {
                    return Err("Uncreate example target must begin detached".into());
                }
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_uncreate(
                        &self.square,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                if self.square.node_id() != self.semantic_id
                    || scene
                        .contains_direct(&self.square)
                        .map_err(|error| error.to_string())?
                {
                    return Err("Uncreate did not remove its exact shared target".into());
                }
                self.stage = 2;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary Uncreate continuation resumed after it finished".into()),
        }
    }
}

pub fn ordinary_uncreate_continuation_program(
) -> Result<LiveProgram<OrdinaryUncreateContinuation>, String> {
    let mut scene = Scene::new();
    let square = scene.square(2.0).map_err(|error| error.to_string())?;
    let semantic_id = square.node_id();
    scene
        .into_live_program(OrdinaryUncreateContinuation {
            square,
            semantic_id,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Ordinary flat Parallel Create continuation shared by native and direct Rust/WASM hosts.
///
/// This is the target-neutral counterpart of `manim_parity_square_and_circle.py`:
/// a pink circle and blue square stay detached until one shared Parallel Create
/// admits and reveals both over one second.
pub struct OrdinarySquareAndCircleCreateContinuation {
    circle: Mobject,
    square: Mobject,
    circle_semantic_id: SemanticNodeId,
    square_semantic_id: SemanticNodeId,
    circle_style: SemanticStyle,
    square_style: SemanticStyle,
    stage: u8,
}

impl LiveContinuation for OrdinarySquareAndCircleCreateContinuation {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                if scene
                    .contains_direct(&self.circle)
                    .map_err(|error| error.to_string())?
                    || scene
                        .contains_direct(&self.square)
                        .map_err(|error| error.to_string())?
                {
                    return Err("parallel Create targets must begin detached".into());
                }
                self.stage = 1;
                let child_options = AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Smooth);
                scene
                    .live()
                    .declare_and_activate_create_parallel(
                        &[(&self.circle, child_options), (&self.square, child_options)],
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Linear),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                let circle = scene
                    .authored(&self.circle)
                    .map_err(|error| error.to_string())?;
                let square = scene
                    .authored(&self.square)
                    .map_err(|error| error.to_string())?;
                if self.circle.node_id() != self.circle_semantic_id
                    || self.square.node_id() != self.square_semantic_id
                    || !scene
                        .contains_direct(&self.circle)
                        .map_err(|error| error.to_string())?
                    || !scene
                        .contains_direct(&self.square)
                        .map_err(|error| error.to_string())?
                    || circle.style != self.circle_style
                    || square.style != self.square_style
                {
                    return Err("parallel Create did not publish its exact shared endpoint".into());
                }
                self.stage = 2;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary parallel Create continuation resumed after it finished".into()),
        }
    }
}

/// Build the paired ordinary Square-and-Circle Create program without selecting a platform host.
pub fn ordinary_square_and_circle_create_continuation_program(
) -> Result<LiveProgram<OrdinarySquareAndCircleCreateContinuation>, String> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(1.0).map_err(|error| error.to_string())?;
    circle
        .set_fill(209.0 / 255.0, 71.0 / 255.0, 189.0 / 255.0, 0.5)
        .map_err(|error| error.to_string())?;
    let mut square = scene.square(2.0).map_err(|error| error.to_string())?;
    square
        .set_fill(88.0 / 255.0, 196.0 / 255.0, 221.0 / 255.0, 0.5)
        .map_err(|error| error.to_string())?;
    square
        .set_translation(2.5, 0.0)
        .map_err(|error| error.to_string())?;

    let circle_semantic_id = circle.node_id();
    let square_semantic_id = square.node_id();
    let circle_style = circle.state().map_err(|error| error.to_string())?.style;
    let square_style = square.state().map_err(|error| error.to_string())?.style;
    scene
        .into_live_program(OrdinarySquareAndCircleCreateContinuation {
            circle,
            square,
            circle_semantic_id,
            square_semantic_id,
            circle_style,
            square_style,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Ordinary Create followed by a Circle/Rectangle content morph on one shared session.
pub struct OrdinaryCreateThenContentMorph {
    square: Mobject,
    circle_target: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryCreateThenContentMorph {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .declare_and_activate_create(
                        &self.square,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                self.stage = 2;
                scene
                    .live()
                    .declare_and_activate_transform_to(
                        &self.square,
                        &self.circle_target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                let authored = scene
                    .authored(&self.square)
                    .map_err(|error| error.to_string())?;
                if !matches!(
                    authored.content.geometry(),
                    Some(StoredGeometry::Circle { .. })
                ) || authored.style
                    != scene
                        .authored(&self.circle_target)
                        .map_err(|error| error.to_string())?
                        .style
                {
                    return Err("content morph did not publish its exact target endpoint".into());
                }
                self.stage = 3;
                scene
                    .live()
                    .declare_and_activate_fade(
                        &self.square,
                        SemanticFadeDirection::Out,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                if scene
                    .contains_direct(&self.square)
                    .map_err(|error| error.to_string())?
                {
                    return Err("SquareToCircle FadeOut did not detach its source".into());
                }
                self.stage = 4;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("ordinary content morph continuation resumed after it finished".into()),
        }
    }
}

/// Build the target-neutral Rust counterpart of Manim's ordinary SquareToCircle sequence.
pub fn ordinary_create_then_content_morph_program(
) -> Result<LiveProgram<OrdinaryCreateThenContentMorph>, String> {
    let mut scene = Scene::new();
    let mut square = scene.square(2.0).map_err(|error| error.to_string())?;
    square
        .rotate(std::f64::consts::FRAC_PI_4)
        .map_err(|error| error.to_string())?;
    let mut circle_target = scene.circle(1.0).map_err(|error| error.to_string())?;
    circle_target
        .set_fill(209.0 / 255.0, 71.0 / 255.0, 189.0 / 255.0, 0.5)
        .map_err(|error| error.to_string())?;
    scene
        .into_live_program(OrdinaryCreateThenContentMorph {
            square,
            circle_target,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Target-neutral continuation for Manim's unchanged MovingCameraCenter source.
pub struct OrdinaryMovingCameraCenter {
    frame: Mobject,
    left_target: Mobject,
    right_target: Mobject,
    square: Mobject,
    triangle: Mobject,
    stage: u8,
}

impl LiveContinuation for OrdinaryMovingCameraCenter {
    type Error = String;

    fn resume(
        &mut self,
        scene: &mut crate::ContinuationScene,
    ) -> Result<crate::ContinuationStep, Self::Error> {
        match self.stage {
            0 => {
                self.stage = 1;
                scene
                    .live()
                    .wait_segment(0.3)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            1 => {
                scene.add(&self.square).map_err(|error| error.to_string())?;
                scene
                    .add(&self.triangle)
                    .map_err(|error| error.to_string())?;
                self.stage = 2;
                scene
                    .live()
                    .declare_and_activate_transform_to(
                        &self.frame,
                        &self.left_target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            2 => {
                if scene
                    .effective(&self.frame)
                    .map_err(|error| error.to_string())?
                    .transform
                    .translation
                    != Vec2::new(-2.0, 0.0)
                {
                    return Err("first camera move did not publish its exact endpoint".into());
                }
                self.stage = 3;
                scene
                    .live()
                    .wait_segment(0.3)
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            3 => {
                self.stage = 4;
                scene
                    .live()
                    .declare_and_activate_transform_to(
                        &self.frame,
                        &self.right_target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Smooth),
                    )
                    .map(crate::ContinuationStep::Await)
                    .map_err(|error| error.to_string())
            }
            4 => {
                if scene
                    .effective(&self.frame)
                    .map_err(|error| error.to_string())?
                    .transform
                    .translation
                    != Vec2::new(2.0, 0.0)
                {
                    return Err("second camera move did not publish its exact endpoint".into());
                }
                self.stage = 5;
                Ok(crate::ContinuationStep::Finished)
            }
            _ => Err("moving-camera continuation resumed after it finished".into()),
        }
    }
}

/// Build the paired Rust counterpart of the unchanged Python MovingCameraCenter scene.
pub fn ordinary_moving_camera_center_program(
) -> Result<LiveProgram<OrdinaryMovingCameraCenter>, String> {
    let mut scene = Scene::new();
    let frame = scene.camera_frame().map_err(|error| error.to_string())?;
    let mut left_target = frame.target_editor().map_err(|error| error.to_string())?;
    left_target
        .set_translation(-2.0, 0.0)
        .map_err(|error| error.to_string())?;
    let mut right_target = frame.target_editor().map_err(|error| error.to_string())?;
    right_target
        .set_translation(2.0, 0.0)
        .map_err(|error| error.to_string())?;

    let mut square = scene.square(2.0).map_err(|error| error.to_string())?;
    let red = Color::RED;
    square
        .set_color(
            f64::from(red.red),
            f64::from(red.green),
            f64::from(red.blue),
            1.0,
        )
        .map_err(|error| error.to_string())?;
    square
        .set_fill(
            f64::from(red.red),
            f64::from(red.green),
            f64::from(red.blue),
            0.5,
        )
        .map_err(|error| error.to_string())?;
    square
        .set_translation(-2.0, 0.0)
        .map_err(|error| error.to_string())?;
    let triangle_path = VectorPath::new()
        .move_to(Vec2::new(0.0, 1.0))
        .line_to(Vec2::new(-0.866_025_4, -0.5))
        .line_to(Vec2::new(0.866_025_4, -0.5))
        .close();
    let triangle_style = SemanticStyle {
        fill: Some(SemanticPaint::Solid(Color::GREEN)),
        fill_opacity: 0.5,
        stroke: Some(SemanticPaint::Solid(Color::GREEN)),
        stroke_opacity: 1.0,
        stroke_width: 0.04,
        background_stroke: Some(SemanticPaint::Solid(Color::BLACK)),
        background_stroke_opacity: 1.0,
        background_stroke_width: 0.0,
        stroke_width_mode: StrokeWidthMode::ScreenSpace,
        stroke_join: StrokeJoin::Miter,
        stroke_cap: StrokeCap::Butt,
        sketch_stroke: None,
        object_opacity: 1.0,
        emission: noon_core::Emission::NONE,
    };
    let mut triangle = scene
        .path(triangle_path, triangle_style)
        .map_err(|error| error.to_string())?;
    triangle
        .move_to(2.0, 0.0)
        .map_err(|error| error.to_string())?;

    scene
        .into_live_program(OrdinaryMovingCameraCenter {
            frame,
            left_target,
            right_target,
            square,
            triangle,
            stage: 0,
        })
        .map_err(|error| error.to_string())
}

/// Execute paired flat Parallel and Sequence compositions on one live runtime.
///
/// Child intervals, root timing, transaction-local declaration identity, and
/// endpoint release are all owned by the shared compiler/session. This builder
/// is used unchanged by native Rust and direct single-context Rust/WASM hosts.
pub fn ordinary_composition_play() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut left = scene.circle(0.4)?;
    left.set_fill(1.0, 1.0, 1.0, 1.0)?;
    left.set_translation(-2.0, 0.0)?;
    let mut right = scene.circle(0.4)?;
    right.set_fill(1.0, 1.0, 1.0, 1.0)?;
    right.set_translation(2.0, 0.0)?;
    let mut left_position = left.target_editor()?;
    left_position.set_translation(-2.0, 1.0)?;
    let mut right_position = right.target_editor()?;
    right_position.set_translation(2.0, -1.0)?;
    scene.add(&left).map_err(|error| error.to_string())?;
    scene.add(&right).map_err(|error| error.to_string())?;
    let linear = |duration| {
        AnimationOptions::new()
            .run_time(duration)
            .rate_func(RateFunction::Linear)
    };

    let mut session = scene.into_execution()?;
    {
        let parallel = [
            TransformToRequest::new(&left, &left_position, linear(2.0)),
            TransformToRequest::new(&right, &right_position, linear(2.0)),
        ];
        let segment = session.live().declare_and_activate_transform_composition(
            SemanticAnimationCompositionKind::Parallel,
            &parallel,
            AnimationOptions::new()
                .lag_ratio(0.0)
                .rate_func(RateFunction::Linear),
            AnimationOptions::new().rate_func(RateFunction::Linear),
        )?;
        assert_eq!((segment.start_time(), segment.end_time()), (0.0, 2.0));
        session.live().advance_segment_to(segment, 1.0)?;
        assert_eq!(session.scene().effective_layout(&left)?.center, (-2.0, 0.5));
        assert_eq!(
            session.scene().effective_layout(&right)?.center,
            (2.0, -0.5)
        );
        session
            .live()
            .advance_segment_to(segment, segment.end_time())?;
        session.live().complete_segment(segment)?;
        assert_eq!(session.scene().effective_layout(&left)?.center, (-2.0, 1.0));
        assert_eq!(
            session.scene().effective_layout(&right)?.center,
            (2.0, -1.0)
        );

        let left_fill = session.scene_mut().target_editor(&left)?;
        session
            .scene_mut()
            .set_fill_rgb(&left_fill, 1.0, 0.0, 0.0, 1.0)?;
        let right_fill = session.scene_mut().target_editor(&right)?;
        session
            .scene_mut()
            .set_fill_rgb(&right_fill, 0.0, 0.0, 1.0, 1.0)?;
        let sequence = [
            TransformToRequest::new(&left, &left_fill, linear(1.0)),
            TransformToRequest::new(&right, &right_fill, linear(1.0)),
        ];
        let segment = session.live().declare_and_activate_transform_composition(
            SemanticAnimationCompositionKind::Sequence,
            &sequence,
            AnimationOptions::new()
                .lag_ratio(1.0)
                .rate_func(RateFunction::Linear),
            AnimationOptions::new().rate_func(RateFunction::Linear),
        )?;
        assert_eq!((segment.start_time(), segment.end_time()), (2.0, 4.0));
        session.live().advance_segment_to(segment, 3.0)?;
        assert_eq!(
            session.scene().effective(&left)?.style.fill,
            Some(Color::rgb(1.0, 0.0, 0.0))
        );
        assert_eq!(
            session.scene().effective(&right)?.style.fill,
            Some(Color::rgb(1.0, 1.0, 1.0))
        );
        session
            .live()
            .advance_segment_to(segment, segment.end_time())?;
        assert_eq!(
            session.scene().effective(&right)?.style.fill,
            Some(Color::rgb(0.0, 0.0, 1.0))
        );
        session.live().complete_segment(segment)?;

        // An ordinary edit after root completion proves every mapped driver was released.
        session
            .scene_mut()
            .set_fill_rgb(&left, 0.0, 1.0, 0.0, 1.0)?;
        assert_eq!(
            session.scene().effective(&left)?.style.fill,
            Some(Color::rgb(0.0, 1.0, 0.0))
        );
    }
    assert_eq!(session.session().frame().time, 4.0);
    Ok(session)
}

/// Execute one ordinary style play and a following authored style edit.
///
/// The animation's fill and object-opacity channels share one runtime segment.
/// Completion reconciles their exact semantic endpoint before the ordinary green
/// edit publishes through the same live session.
pub fn ordinary_style_play() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4)?;
    circle.set_fill(0.0, 0.4, 1.0, 1.0)?;
    circle.set_object_opacity(1.0)?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    let mut session = scene.into_execution()?;
    {
        let target = session.scene_mut().target_editor(&circle)?;
        session
            .scene_mut()
            .set_fill_rgb(&target, 1.0, 0.0, 0.0, 0.4)?;
        session.scene_mut().set_object_opacity(&target, 0.5)?;
        let target_style = session.scene().authored(&target)?.style;

        let segment = session.live().declare_and_activate_transform_to(
            &circle,
            &target,
            AnimationOptions::new()
                .run_time(2.0)
                .rate_func(RateFunction::Linear),
        )?;
        session.live().advance_segment_to(segment, 1.0)?;
        let midpoint = session.scene().effective(&circle)?.style;
        let midpoint_fill = midpoint.fill.expect("the style play retains its fill");
        assert!((midpoint_fill.red - 0.5).abs() < 1e-6);
        assert!((midpoint_fill.green - 0.2).abs() < 1e-6);
        assert!((midpoint_fill.blue - 0.5).abs() < 1e-6);
        assert!((midpoint_fill.alpha - 0.7).abs() < 1e-6);
        assert!((midpoint.opacity - 0.75).abs() < 1e-6);

        session
            .live()
            .advance_segment_to(segment, segment.end_time())?;
        let endpoint = session.scene().effective(&circle)?.style;
        assert_eq!(endpoint.fill, Some(Color::rgba(1.0, 0.0, 0.0, 0.4)));
        assert!((endpoint.opacity - 0.5).abs() < 1e-6);
        session.live().complete_segment(segment)?;
        assert_eq!(session.scene().authored(&circle)?.style, target_style);

        session
            .scene_mut()
            .set_fill_rgb(&circle, 0.0, 1.0, 0.0, 1.0)?;
        session.scene_mut().set_object_opacity(&circle, 1.0)?;
        let final_style = session.scene().authored(&circle)?.style;
        assert_eq!(
            final_style.fill,
            Some(SemanticPaint::Solid(Color::rgb(0.0, 1.0, 0.0)))
        );
        assert_eq!(final_style.fill_opacity, 1.0);
        assert_eq!(final_style.object_opacity, 1.0);
        let effective = session.scene().effective(&circle)?.style;
        assert_eq!(effective.fill, Some(Color::rgb(0.0, 1.0, 0.0)));
        assert_eq!(effective.opacity, 1.0);
    }
    assert_eq!(session.session().frame().time, 2.0);
    Ok(session)
}

/// Execute ordinary Manim paint animations and a following authored edit.
///
/// Both fill and stroke use the shared color and paint-opacity operations. The
/// exact midpoint and endpoint assertions protect their independent starting
/// colors, while the final yellow edit proves completion released both drivers.
pub fn ordinary_paint_play() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut circle = scene.circle(0.4)?;
    circle.set_fill(0.0, 0.0, 1.0, 1.0)?;
    circle.set_stroke_color(1.0, 1.0, 1.0, 1.0)?;
    scene.add(&circle).map_err(|error| error.to_string())?;

    let mut session = scene.into_execution()?;
    {
        session
            .scene_mut()
            .set_fill_rgb(&circle, 0.0, 0.0, 1.0, 0.75)?;
        let fill_only = session.scene().effective(&circle)?.style;
        assert_eq!(fill_only.fill, Some(Color::rgba(0.0, 0.0, 1.0, 0.75)));
        assert_eq!(fill_only.stroke, Some(Color::rgb(1.0, 1.0, 1.0)));
        session
            .scene_mut()
            .set_stroke(&circle, 1.0, 1.0, 1.0, 0.4)?;
        let stroke_only = session.scene().effective(&circle)?.style;
        assert_eq!(stroke_only.fill, fill_only.fill);
        assert_eq!(stroke_only.stroke, Some(Color::rgba(1.0, 1.0, 1.0, 0.4)));
        session.scene_mut().set_opacity(&circle, 0.2)?;
        let paint_opacity = session.scene().effective(&circle)?.style;
        assert_eq!(paint_opacity.fill, Some(Color::rgba(0.0, 0.0, 1.0, 0.2)));
        assert_eq!(paint_opacity.stroke, Some(Color::rgba(1.0, 1.0, 1.0, 0.2)));
        assert_eq!(paint_opacity.opacity, 1.0);

        let independent_target = session.scene_mut().target_editor(&circle)?;
        session
            .scene_mut()
            .set_fill_rgb(&independent_target, 1.0, 0.25, 0.75, 0.8)?;
        session
            .scene_mut()
            .set_stroke(&independent_target, 0.1, 0.8, 0.2, 0.3)?;
        let independent = session.live().declare_and_activate_transform_to(
            &circle,
            &independent_target,
            AnimationOptions::new()
                .run_time(0.4)
                .rate_func(RateFunction::Linear),
        )?;
        session
            .live()
            .advance_segment_to(independent, independent.end_time())?;
        let independent_endpoint = session.scene().effective(&circle)?.style;
        assert_eq!(
            independent_endpoint.fill,
            Some(Color::rgba(1.0, 0.25, 0.75, 0.8))
        );
        assert_eq!(
            independent_endpoint.stroke,
            Some(Color::rgba(0.1, 0.8, 0.2, 0.3))
        );
        assert_eq!(independent_endpoint.opacity, 1.0);
        session.live().complete_segment(independent)?;
        let independent_authored = session.scene().authored(&circle)?.style;
        assert_eq!(
            independent_authored.fill,
            Some(SemanticPaint::Solid(Color::rgb(1.0, 0.25, 0.75)))
        );
        assert_eq!(
            independent_authored.stroke,
            Some(SemanticPaint::Solid(Color::rgb(0.1, 0.8, 0.2)))
        );
        assert_eq!(independent_authored.fill_opacity, 0.8);
        assert_eq!(independent_authored.stroke_opacity, 0.3);
        assert_eq!(independent_authored.object_opacity, 1.0);

        session
            .scene_mut()
            .set_fill_rgb(&circle, 0.0, 0.0, 1.0, 1.0)?;
        session
            .scene_mut()
            .set_stroke(&circle, 1.0, 1.0, 1.0, 1.0)?;
        let target = session.scene_mut().target_editor(&circle)?;
        session
            .scene_mut()
            .set_color_rgba(&target, 1.0, 0.0, 0.0, 1.0)?;
        session.scene_mut().set_opacity(&target, 0.5)?;

        let segment = session.live().declare_and_activate_transform_to(
            &circle,
            &target,
            AnimationOptions::new()
                .run_time(2.0)
                .rate_func(RateFunction::Linear),
        )?;
        session.live().advance_segment_to(segment, 1.4)?;
        let midpoint = session.scene().effective(&circle)?.style;
        assert_eq!(midpoint.fill, Some(Color::rgba(0.5, 0.0, 0.5, 0.75)));
        assert_eq!(midpoint.stroke, Some(Color::rgba(1.0, 0.5, 0.5, 0.75)));
        assert_eq!(midpoint.opacity, 1.0);

        session
            .live()
            .advance_segment_to(segment, segment.end_time())?;
        let endpoint = session.scene().effective(&circle)?.style;
        assert_eq!(endpoint.fill, Some(Color::rgba(1.0, 0.0, 0.0, 0.5)));
        assert_eq!(endpoint.stroke, Some(Color::rgba(1.0, 0.0, 0.0, 0.5)));
        assert_eq!(endpoint.opacity, 1.0);
        session.live().complete_segment(segment)?;

        session
            .scene_mut()
            .set_color_rgba(&circle, 1.0, 1.0, 0.0, 1.0)?;
        session.scene_mut().set_opacity(&circle, 1.0)?;
        let final_style = session.scene().authored(&circle)?.style;
        assert_eq!(
            final_style.fill,
            Some(SemanticPaint::Solid(Color::rgb(1.0, 1.0, 0.0)))
        );
        assert_eq!(
            final_style.stroke,
            Some(SemanticPaint::Solid(Color::rgb(1.0, 1.0, 0.0)))
        );
        assert_eq!(final_style.fill_opacity, 1.0);
        assert_eq!(final_style.stroke_opacity, 1.0);
        assert_eq!(final_style.object_opacity, 1.0);
        let effective = session.scene().effective(&circle)?.style;
        assert_eq!(effective.fill, Some(Color::rgb(1.0, 1.0, 0.0)));
        assert_eq!(effective.stroke, Some(Color::rgb(1.0, 1.0, 0.0)));
        assert_eq!(effective.opacity, 1.0);
    }
    assert_eq!(session.session().frame().time, 2.4);
    Ok(session)
}

/// Build a canonical scene whose native sources lower into one execution session.
///
/// Browser/native hosts deliver normalized source occurrences to the returned
/// session. They do not own signal identities, routing tables, or reactive state.
pub fn live_native_signals() -> Result<crate::SceneExecution, Box<dyn Error>> {
    let mut scene = Scene::new();
    let mut square = scene.square(0.9)?;
    square.set_fill(0.0, 0.4, 1.0, 1.0)?;
    scene.add(&square).map_err(|error| error.to_string())?;

    let pointer = scene.pointer_position_signal()?;
    scene.bind_native_translation(&square, &pointer)?;
    let opacity = scene.control_signal("opacity", 1.0)?;
    scene.bind_opacity(&square, &opacity)?;
    let clicks = scene.pointer_down_events(0)?;
    scene.bind_rotation(&square, &clicks)?;

    // These declarations prove the remaining normalized source vocabulary is
    // authored on semantic signal nodes. Unbound sources lower to runtime no-ops.
    let visible = scene.key_state_signal("Space", false)?;
    scene.bind_presence(&square, &visible)?;
    let _ = scene.viewport_size_signal()?;
    let _ = scene.wheel_delta_signal()?;
    let _ = scene.wheel_events()?;
    let _ = scene.control_commit_events("opacity")?;

    Ok(scene.into_execution()?)
}

#[cfg(test)]
mod continuation_tests {
    use super::*;
    use crate::LiveProgramStatus;
    use noon_runtime::TimelineWakeState;

    #[test]
    fn different_rotations_keeps_point_transform_distinct_from_angular_path() {
        let mut program = ordinary_different_rotations_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        let frame = program.session().frame();
        assert_eq!(frame.objects.len(), 2);
        assert!((frame.morph(0) - 0.5).abs() < 1e-6);
        let Some(noon_core::GeometryRef::VectorPath(left_path)) = frame.render_geometry(0) else {
            panic!("builder rotation must install point-correspondence geometry");
        };
        let left_target = left_path
            .morph_target()
            .expect("builder rotation must retain its correspondence target");
        for (source, target) in left_path.commands().iter().zip(left_target.commands()) {
            let point = match (*source, *target) {
                (
                    noon_core::PathCommand::MoveTo { to: source },
                    noon_core::PathCommand::MoveTo { to: target },
                )
                | (
                    noon_core::PathCommand::LineTo { to: source },
                    noon_core::PathCommand::LineTo { to: target },
                ) => (source + target) * 0.5,
                (noon_core::PathCommand::Close, noon_core::PathCommand::Close) => continue,
                _ => panic!("square correspondence changed command shape"),
            };
            // Resource points live in the reusable fixed frame; verify the
            // point-correspondence midpoint in world space, as it is rendered.
            let point = frame.render_transform(0).transform_point(point);
            assert!((point.x + 2.0).abs() < 1e-5);
            assert!(point.y.abs() < 1e-5);
        }
        let detached_geometry = left_path.clone();
        let mut bound_scene = Scene::new();
        let mut bound_square = bound_scene.square(2.0).unwrap();
        bound_square.set_translation(-2.0, 0.0).unwrap();
        let mut bound_target = bound_square.target_editor().unwrap();
        bound_target.rotate(std::f64::consts::PI).unwrap();
        bound_scene.add(&bound_square).unwrap();
        let mut bound_session = bound_scene.execution_session().unwrap();
        let bound_segment = bound_scene
            .live(&mut bound_session)
            .declare_and_activate_transform_composition(
                SemanticAnimationCompositionKind::Parallel,
                &[TransformToRequest::point_correspondence(
                    &bound_square,
                    &bound_target,
                    AnimationOptions::new()
                        .run_time(2.0)
                        .rate_func(RateFunction::Smooth),
                )],
                AnimationOptions::new().rate_func(RateFunction::Linear),
                AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        bound_scene
            .live(&mut bound_session)
            .advance_segment_to(bound_segment, 1.0)
            .unwrap();
        assert_eq!(bound_session.frame().morph(0), frame.morph(0));
        assert_eq!(
            bound_session.frame().render_geometry(0),
            Some(&noon_core::GeometryRef::VectorPath(detached_geometry))
        );
        assert_eq!(frame.morph(1), 0.0);
        assert!(matches!(
            frame.render_geometry(1),
            Some(noon_core::GeometryRef::Rectangle { .. })
        ));
        assert!((frame.objects[1].transform.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 2.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().render_transforms,
            vec![None, None]
        );
        assert!(program.session().frame().render_geometry(0).is_some());
    }

    #[test]
    fn ordinary_succession_preserves_smooth_children_and_exact_sequence_endpoints() {
        let mut program = ordinary_succession_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.drive_to(&mut callbacks, 0.25).unwrap();
        let frame = program.session().frame();
        let quarter = RateFunction::Smooth.evaluate(0.25);
        assert!((frame.objects[0].transform.translation.y - (2.0 - 4.0 * quarter)).abs() < 1e-5);
        assert_eq!(
            frame.objects[1].transform.translation,
            Vec2::new(-2.0, -2.0)
        );
        program.drive_to(&mut callbacks, 1.25).unwrap();
        let frame = program.session().frame();
        assert_eq!(
            frame.objects[0].transform.translation,
            Vec2::new(-2.0, -2.0)
        );
        assert!((frame.objects[1].transform.translation.x - (-2.0 + 4.0 * quarter)).abs() < 1e-5);
        assert!(matches!(
            program.drive_to(&mut callbacks, 4.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let expected = [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)];
        for (object, (x, y)) in program.session().frame().objects.iter().zip(expected) {
            assert_eq!(object.transform.translation, Vec2::new(x, y));
        }
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }

    #[test]
    fn ordinary_live_primitive_construction_publishes_detached_options_then_admits_locally() {
        let mut program = ordinary_live_primitive_construction_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::ReadyToResume
        ));
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert!(
            program.session().wake_state().frame_pending(),
            "final live admissions must retain one renderer publication"
        );
        program.take_renderer_publication();

        let live = program.session();
        assert_eq!(live.frame().time, 1.0);
        assert_eq!(live.frame().objects.len(), 3);
        assert_eq!(live.frame().objects[1].transform.translation.x, 2.0);
        assert_eq!(live.frame().objects[1].transform.translation.y, -1.0);
        assert_eq!(live.frame().objects[2].transform.translation.x, -2.0);
        assert_eq!(live.frame().objects[2].transform.translation.y, 1.0);
    }

    #[test]
    fn ordinary_affine_continuation_uses_shared_segments_and_publication_admission() {
        let mut program = ordinary_affine_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[0].transform.translation,
            Vec2::new(1.0, -0.5)
        );

        let endpoint = program.drive_to(&mut callbacks, 2.0).unwrap();
        assert!(matches!(endpoint, LiveProgramStatus::PublicationPending(_)));
        let publication = program.take_renderer_publication().context();
        assert!(matches!(
            program.admit_publication(publication).unwrap(),
            LiveProgramStatus::ReadyToResume
        ));

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 3.0).unwrap(),
            LiveProgramStatus::ReadyToResume
        ));
        assert!(
            !program.session().wake_state().frame_pending(),
            "an unchanged wait endpoint must not create a synthetic renderer publication"
        );

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 3.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[0].transform.translation,
            Vec2::new(4.0, -1.0)
        );
        assert!(matches!(
            program.drive_to(&mut callbacks, 4.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert_eq!(
            program.session().frame().objects[0].transform.translation,
            Vec2::new(5.0, -1.0)
        );
    }

    #[test]
    fn ordinary_composition_continuation_reuses_one_program_across_segments() {
        let mut program = ordinary_composition_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[0].transform.translation,
            Vec2::new(-2.0, 0.5)
        );
        assert_eq!(
            program.session().frame().objects[1].transform.translation,
            Vec2::new(2.0, -0.5)
        );

        assert!(matches!(
            program.drive_to(&mut callbacks, 2.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let first_publication = program.take_renderer_publication().context();
        assert!(matches!(
            program.admit_publication(first_publication).unwrap(),
            LiveProgramStatus::ReadyToResume
        ));

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 3.0).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[0].style.fill,
            Some(Color::rgb(1.0, 0.0, 0.0))
        );
        assert_eq!(
            program.session().frame().objects[1].style.fill,
            Some(Color::rgb(1.0, 1.0, 1.0))
        );

        assert!(matches!(
            program.drive_to(&mut callbacks, 4.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let second_publication = program.take_renderer_publication().context();
        program.admit_publication(second_publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert_eq!(
            program.session().frame().objects[0].style.fill,
            Some(Color::rgb(0.0, 1.0, 0.0))
        );
        assert_eq!(
            program.session().frame().objects[1].style.fill,
            Some(Color::rgb(0.0, 0.0, 1.0))
        );
    }

    #[test]
    fn ordinary_callback_continuation_uses_ordered_shared_barriers() {
        let (mut program, mut callbacks) = ordinary_callback_continuation_program().unwrap();

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 0.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        let midpoint = &program.session().frame().objects[0];
        assert_eq!(midpoint.transform.translation, Vec2::new(1.0, 1.0));
        assert_eq!(midpoint.style.opacity, 0.5);

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let endpoint = &program.session().frame().objects[0];
        assert_eq!(endpoint.transform.translation, Vec2::new(2.0, 1.0));
        assert_eq!(endpoint.style.opacity, 0.5);
        let publication = program.take_renderer_publication().context();
        assert_eq!(
            program.admit_publication(publication).unwrap(),
            LiveProgramStatus::ReadyToResume
        );
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }

    #[test]
    fn ordinary_sparse_reads_cover_initial_signal_track_and_persistent_hold() {
        let (mut program, mut callbacks) = ordinary_callback_sparse_reads_program().unwrap();

        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.drive_to(&mut callbacks, 0.0).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[1].transform.translation,
            Vec2::new(-1.0, 1.0),
            "the first phase must read the scoped tracker before any track exists"
        );

        let wait_endpoint = program.drive_to(&mut callbacks, 0.25).unwrap();
        match wait_endpoint {
            LiveProgramStatus::PublicationPending(expected) => {
                let publication = program.take_renderer_publication().context();
                assert_eq!(publication, expected);
                assert_eq!(
                    program.admit_publication(publication).unwrap(),
                    LiveProgramStatus::ReadyToResume
                );
            }
            LiveProgramStatus::ReadyToResume => {}
            other => panic!("initial wait did not reach its resume barrier: {other:?}"),
        }
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));

        assert!(matches!(
            program.drive_to(&mut callbacks, 0.75).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.session().frame().objects[1].transform.translation,
            Vec2::new(0.0, 1.0)
        );
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.25).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let track_publication = program.take_renderer_publication().context();
        program.admit_publication(track_publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.5).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        assert_eq!(
            program.session().frame().objects[1].transform.translation,
            Vec2::new(2.0, 1.0),
            "the callback must read the persistent hold during the inactive wait"
        );
        let hold_publication = program.take_renderer_publication().context();
        program.admit_publication(hold_publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert_eq!(program.session().frame().time, 1.5);
    }

    #[test]
    fn ordinary_create_continuation_reveals_and_preserves_authored_style() {
        let mut program = ordinary_create_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(program.session().frame().reveals, vec![0.0]);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 0.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(program.session().frame().reveals, vec![0.5]);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        assert_eq!(program.session().frame().reveals, vec![1.0]);
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }

    #[test]
    fn ordinary_uncreate_admits_reverses_and_removes_one_detached_square() {
        let mut program = ordinary_uncreate_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(program.session().frame().is_present(0));
        assert_eq!(program.session().frame().reveal(0), 1.0);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 0.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!((program.session().frame().reveal(0) - 0.5).abs() < 1e-6);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        assert!(!program.session().frame().is_present(0));
        // Completion releases the reveal driver back to its authored default so a
        // later re-add of this same semantic object is fully visible.
        assert_eq!(program.session().frame().reveal(0), 1.0);
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert!(!program.session().frame().is_present(0));
    }

    #[test]
    fn ordinary_square_and_circle_create_reveals_both_leaves_in_one_segment() {
        let mut program = ordinary_square_and_circle_create_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(program.session().frame().reveals, vec![0.0, 0.0]);
        assert_eq!(
            program.session().frame().objects[0].transform.translation,
            Vec2::new(0.0, 0.0)
        );
        assert_eq!(
            program.session().frame().objects[1].transform.translation,
            Vec2::new(2.5, 0.0)
        );
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 0.25).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        let smooth_quarter = RateFunction::Smooth.evaluate(0.25);
        assert_eq!(
            program.session().frame().reveals,
            vec![smooth_quarter, smooth_quarter],
            "the root timeline stays linear while each Create leaf applies Smooth once"
        );
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        assert_eq!(program.session().frame().reveals, vec![1.0, 1.0]);
        let publication = program.take_renderer_publication().context();
        program.admit_publication(publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }

    #[test]
    fn ordinary_create_continues_into_shared_content_morph() {
        let mut program = ordinary_create_then_content_morph_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let create_publication = program.take_renderer_publication().context();
        program.admit_publication(create_publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!((program.session().frame().morph(0) - 0.5).abs() < 1e-6);
        assert!(
            (program.session().frame().objects[0].transform.rotation - std::f32::consts::FRAC_PI_8)
                .abs()
                < 1e-6
        );
        assert_eq!(
            program.session().frame().render_transform(0),
            noon_core::Transform2D::IDENTITY
        );
        assert!(matches!(
            program.session().frame().render_geometry(0),
            Some(noon_core::GeometryRef::VectorPath(path)) if path.morph_target().is_some()
        ));
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 2.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let morph_publication = program.take_renderer_publication().context();
        program.admit_publication(morph_publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert!(matches!(
            program.session().frame().render_geometry(0),
            Some(noon_core::GeometryRef::Circle { .. })
        ));
        assert!(program.session().frame().render_transforms[0].is_none());
        program.take_renderer_publication();
        assert!(matches!(
            program.drive_to(&mut callbacks, 3.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let fade_publication = program.take_renderer_publication().context();
        program.admit_publication(fade_publication).unwrap();
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
        assert!(!program.session().frame().is_present(0));
    }

    #[test]
    fn ordinary_fade_continuation_exposes_absent_boundary_then_readds() {
        let mut program = ordinary_fade_continuation_program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(program.session().frame().objects[0].appearance, 0.0);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 0.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(program.session().frame().objects[0].appearance, 0.5);
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        let fade_in_publication = program.take_renderer_publication().context();
        program.admit_publication(fade_in_publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 1.5).unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        let fading_index = program
            .query_viewport(crate::Rect::new(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)))
            .object_indices()[0];
        assert_eq!(
            program.session().frame().objects[fading_index].appearance,
            0.5
        );
        program.take_renderer_publication();

        assert!(matches!(
            program.drive_to(&mut callbacks, 2.0).unwrap(),
            LiveProgramStatus::PublicationPending(_)
        ));
        assert!(program
            .query_viewport(crate::Rect::new(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0),))
            .object_indices()
            .is_empty());
        let absent_publication = program.take_renderer_publication().context();
        program.admit_publication(absent_publication).unwrap();
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        assert_eq!(
            program.wake_state().timeline(),
            TimelineWakeState::Deadline(2.25)
        );

        assert_eq!(
            program.drive_to(&mut callbacks, 2.25).unwrap(),
            LiveProgramStatus::ReadyToResume
        );
        assert!(matches!(
            program.resume().unwrap(),
            LiveProgramStatus::Awaiting(_)
        ));
        let readded =
            program.query_viewport(crate::Rect::new(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)));
        assert_eq!(readded.object_indices().len(), 1);
        let index = readded.object_indices()[0];
        assert_eq!(program.session().frame().objects[index].appearance, 1.0);
        program.take_renderer_publication();
        assert_eq!(
            program.drive_to(&mut callbacks, 2.25).unwrap(),
            LiveProgramStatus::ReadyToResume
        );
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }
}

#[cfg(test)]
mod callback_paint_tests {
    use super::*;

    #[test]
    fn paired_callback_paint_preserves_layer_alpha_and_composite_domain() {
        let (mut session, mut callbacks) = live_callback_paint().unwrap();
        callbacks.advance_to(session.session_mut(), 0.0).unwrap();
        let initial = &session.session().frame().objects[0];
        let initial_style = initial.style;
        assert_eq!(initial.transform.translation, Vec2::ZERO);
        assert_eq!(initial.style.fill, Some(Color::rgba(0.8, 0.4, 0.2, 0.4)));
        assert_eq!(initial.style.stroke, Some(Color::rgba(0.8, 0.4, 0.2, 0.4)));
        assert_eq!(initial.style.stroke_width, 0.12);
        assert_eq!(initial.style.opacity, 0.5);

        callbacks.advance_to(session.session_mut(), 1.0).unwrap();
        let endpoint = &session.session().frame().objects[0];
        assert_eq!(endpoint.transform.translation, Vec2::new(2.0, 0.0));
        assert_eq!(endpoint.style.fill, initial_style.fill);
        assert_eq!(endpoint.style.stroke, initial_style.stroke);
        assert_eq!(endpoint.style.opacity, 0.5);
        assert_eq!(
            session.session_mut().take_frame_changes().object_indices(),
            &[0]
        );
    }
}

#[cfg(test)]
mod line_callback_tests {
    use super::*;

    #[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
    #[test]
    fn line_callback_windows_reverse_one_local_effective_transform() {
        let (mut session, mut callbacks) = live_line_callback_rotation().unwrap();
        callbacks.advance_to(session.session_mut(), 0.0).unwrap();
        session.session_mut().take_frame_changes();
        let siblings = [0, 1, 3].map(|index| session.session().frame().objects[index].transform);

        callbacks.advance_to(session.session_mut(), 1.0).unwrap();
        assert!((session.session().frame().objects[2].transform.rotation - 1.0).abs() < 1.0e-6);
        assert_eq!(
            session.session_mut().take_frame_changes().object_indices(),
            &[2]
        );

        callbacks.advance_to(session.session_mut(), 3.0).unwrap();
        assert!((session.session().frame().objects[2].transform.rotation + 1.0).abs() < 1.0e-6);
        assert_eq!(
            session.session_mut().take_frame_changes().object_indices(),
            &[2]
        );
        assert_eq!(
            [0, 1, 3].map(|index| session.session().frame().objects[index].transform),
            siblings
        );
    }

    #[test]
    fn line_match_callback_observes_prior_dot_overlay_and_preserves_red_paint() {
        let (mut session, mut callbacks) = live_line_match_callback().unwrap();
        callbacks.advance_to(session.session_mut(), 0.0).unwrap();
        let frame = session.session().frame();
        assert_eq!(frame.objects[0].transform.translation.x, 2.0);
        let line = &frame.objects[2];
        let start = line.transform.transform_point(Vec2::new(-0.5, 0.0));
        let end = line.transform.transform_point(Vec2::new(0.5, 0.0));
        assert!((start.x - 2.0).abs() < 1.0e-6 && start.y.abs() < 1.0e-6);
        assert!((end.x - 0.5).abs() < 1.0e-6 && end.y.abs() < 1.0e-6);
        assert_eq!(line.style.stroke, Some(Color::RED));
    }
}

pub mod ordinary_focus_on;

pub mod ordinary_rotating;

pub mod apply_matrix;

pub mod scale_in_place;

pub mod family_membership_order;
pub mod family_state;
pub mod style_operations;

pub mod paint_queries_gradients;

pub mod planar_affine;

pub mod scale_pivots;

pub mod path_queries;
pub mod z_index;

pub mod animated_stroke_width;
pub mod arc_geometry;

pub mod path_arrangement;

pub mod canonical_curve_layout;

pub mod point_matching;

pub mod path_editing;

pub mod cubic_bezier;
pub mod path_construction;

pub mod path_selection;

pub mod path_refinement;

pub mod path_subcurves;

pub mod path_smoothing;

pub mod boolean_geometry;

pub mod path_alignment;

pub mod animated_priority;

pub mod complex_plane;
pub mod graph;
pub mod implicit_plotting;
pub mod number_plane;
pub mod pointer_selection;

#[cfg(feature = "latex")]
pub mod latex_text;
#[cfg(all(feature = "latex", feature = "native-text", feature = "bundled-fonts"))]
pub mod sketch_text;

pub mod polynomial_rates;

#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod visual_authoring;
