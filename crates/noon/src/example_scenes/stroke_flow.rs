//! Retained dashes and circular dots, paired with `web/python/examples/stroke_flow.py`.
use crate::{
    AnimationCompositionRequest as Animation, AnimationOptions, ContinuationEffects,
    ContinuationScene, ContinuationStep, LiveContinuation, LiveProgram, ManimGeometryOptions,
    Mobject, RateFunction, Scene, ScriptError, SemanticAnimationCompositionKind, StrokeFlow,
    TransformToRequest, Vec2, VectorPath, TEAL, YELLOW,
};

pub struct FlowingPaths {
    paths: [Mobject; 2],
    stage: u8,
}

impl LiveContinuation for FlowingPaths {
    const EFFECTS: ContinuationEffects = ContinuationEffects::SceneOnly;
    type Error = ScriptError;

    fn resume(&mut self, scene: &mut ContinuationScene) -> Result<ContinuationStep, ScriptError> {
        let options = AnimationOptions::new().rate_func(RateFunction::Linear);
        let segment = match self.stage {
            0 => scene.live().declare_and_activate_composition(
                &Animation::Composition {
                    kind: SemanticAnimationCompositionKind::Parallel,
                    children: self
                        .paths
                        .iter()
                        .map(|target| Animation::Create { target, options })
                        .collect(),
                    options,
                },
                options.run_time(1.0),
            )?,
            1 | 3 => {
                let phase = if self.stage == 1 { 1.57 } else { -0.23 };
                let targets = [
                    scene.target_editor(&self.paths[0])?,
                    scene.target_editor(&self.paths[1])?,
                ];
                scene.set_stroke_flow(&targets[0], StrokeFlow::new(0.25, 0.35, phase))?;
                scene.set_stroke_flow(&targets[1], StrokeFlow::dots(0.6, phase))?;
                scene.live().declare_and_activate_composition(
                    &Animation::Composition {
                        kind: SemanticAnimationCompositionKind::Parallel,
                        children: self
                            .paths
                            .iter()
                            .zip(&targets)
                            .map(|(source, target)| {
                                Animation::TransformTo(
                                    TransformToRequest::new(source, target, options)
                                        .method_target(),
                                )
                            })
                            .collect(),
                        options,
                    },
                    options.run_time(if self.stage == 1 { 2.0 } else { 1.0 }),
                )?
            }
            2 => scene.live().wait_segment(0.25)?,
            4 => {
                scene.set_stroke_flow(&self.paths[0], None)?;
                scene.live().wait_segment(0.25)?
            }
            _ => return Ok(ContinuationStep::Finished),
        };
        self.stage += 1;
        Ok(ContinuationStep::Await(segment))
    }
}

pub fn program() -> Result<LiveProgram<FlowingPaths>, ScriptError> {
    let mut scene = Scene::new();
    let curve = VectorPath::new().move_to(Vec2::new(-3.7, -0.7)).cubic_to(
        Vec2::new(-3.4, 2.0),
        Vec2::new(-1.35, -2.0),
        Vec2::new(-0.65, 0.75),
    );
    let mut options = ManimGeometryOptions::path(curve)?;
    options.disable_fill();
    options.set_stroke_width(0.18)?;
    options.set_stroke_width_mode("scale_with_object")?;
    options.set_stroke_color(
        YELLOW.red.into(),
        YELLOW.green.into(),
        YELLOW.blue.into(),
        1.0,
    )?;
    options.set_stroke_flow(StrokeFlow::new(0.25, 0.35, -0.23));
    let curve = scene.geometry(options)?;

    let mut options = ManimGeometryOptions::circle(1.25)?;
    options.set_translation(2.0, 0.0)?;
    options.disable_fill();
    options.set_stroke_width(0.18)?;
    options.set_stroke_width_mode("scale_with_object")?;
    options.set_stroke_color(TEAL.red.into(), TEAL.green.into(), TEAL.blue.into(), 1.0)?;
    options.set_stroke_flow(StrokeFlow::dots(0.6, -0.23));
    let ring = scene.geometry(options)?;

    Ok(scene.into_live_program(FlowingPaths {
        paths: [curve, ring],
        stage: 0,
    })?)
}

#[cfg(all(test, feature = "prepared-prefix"))]
#[test]
fn pattern_targets_keep_geometry_and_unwrapped_phase_across_pause_reverse_and_seek() {
    use crate::RustHostCallbackTable;

    let mut player = program().unwrap().into_playback().unwrap();
    let mut callbacks = RustHostCallbackTable::new();
    for _ in 0..8 {
        if player.end_time().is_some() {
            break;
        }
        player.prepare_until(&mut callbacks, 4.6).unwrap();
    }
    assert_eq!(player.end_time(), Some(4.5));

    player.advance_to(&mut callbacks, 2.0).unwrap();
    let frame = player.session().unwrap().frame();
    assert_eq!(frame.objects.len(), 2);
    let saved = frame.objects.clone();
    for row in &saved {
        assert!((row.style.stroke_flow.unwrap().phase() - 0.67).abs() < 1e-6);
    }
    for (time, phase) in [(3.125, 1.57), (3.75, 0.67), (4.25, -0.23)] {
        player.advance_to(&mut callbacks, time).unwrap();
        for (row, original) in player.session().unwrap().frame().objects.iter().zip(&saved) {
            assert_eq!(row.geometry(), original.geometry());
            if let Some(flow) = row.style.stroke_flow {
                assert!((flow.phase() - phase).abs() < 1e-6);
            }
        }
    }
    player.seek(2.0).unwrap();
    assert_eq!(player.session().unwrap().frame().objects, saved);
    player.seek(0.5).unwrap();
    let frame = player.session().unwrap().frame();
    assert_eq!([frame.reveal(0), frame.reveal(1)], [0.5, 0.5]);
    player.seek(4.5).unwrap();
    let frame = player.session().unwrap().frame();
    assert!(frame.objects[0].style.stroke_flow.is_none());
    assert!(frame.objects[1].style.stroke_flow.unwrap().is_dotted());
}
