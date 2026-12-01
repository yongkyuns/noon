//! Insert a guard and remove a debug print in one reserved Code panel.
//! Paired with crates/noon-python/examples/code_line_splices.py.

use noon::{
    AnimationCompositionRequest as Request, AnimationOptions, Code, CodeBackground, CodeOptions,
    CodeParagraphConfig, ContinuationScene, ContinuationStep, LiveContinuation, Mobject, Scene,
    SemanticAnimationCompositionKind::Parallel, SemanticFadeDirection, Text, TransformToRequest,
};

const BEFORE: &str = "for item in items:\n    print(item)\n    seen += 1";
const GUARD: &str = "    if item is None: continue";

struct EditCode {
    beat: u8,
    code: Code,
    debug: Mobject,
    counter: Mobject,
    counter_destination: Option<Mobject>,
}

impl LiveContinuation for EditCode {
    type Error = Box<dyn std::error::Error>;

    fn resume(&mut self, scene: &mut ContinuationScene) -> Result<ContinuationStep, Self::Error> {
        let beat = self.beat;
        self.beat += 1;
        let segment = match beat {
            0 => scene.live().wait_segment(0.6)?,
            1 => {
                let debug_start = scene.authored(&self.debug)?.transform.translation;
                let counter_start = scene.authored(&self.counter)?.transform.translation;
                let edit = scene.splice_code_lines(&self.code, 1..1, &[GUARD])?;
                let debug_end = scene.target_editor(&self.debug)?;
                let counter_end = scene.target_editor(&self.counter)?;
                scene.set_translation(&self.debug, debug_start.x, debug_start.y)?;
                scene.set_translation(&self.counter, counter_start.x, counter_start.y)?;
                scene.set_opacity(&edit.inserted[0], 0.0)?;
                let options = AnimationOptions::new().run_time(0.35);
                scene.live().declare_and_activate_animation_composition(
                    Parallel,
                    &[
                        Request::TransformTo(TransformToRequest::new(
                            &self.debug,
                            &debug_end,
                            options,
                        )),
                        Request::TransformTo(TransformToRequest::new(
                            &self.counter,
                            &counter_end,
                            options,
                        )),
                    ],
                    options,
                    AnimationOptions::new(),
                )?
            }
            2 => {
                let guard = self.code.line(1)?;
                scene.set_opacity(&guard, 1.0)?;
                scene.live().declare_and_activate_text_write(
                    &guard,
                    false,
                    AnimationOptions::new().run_time(0.4),
                )?
            }
            3 => scene.live().wait_segment(0.4)?,
            4 => {
                let counter_start = scene.authored(&self.counter)?.transform.translation;
                let edit = scene.splice_code_lines(&self.code, 2..3, &[])?;
                self.counter_destination = Some(scene.target_editor(&self.counter)?);
                scene.set_translation(&self.counter, counter_start.x, counter_start.y)?;
                scene.add_many(&[(&edit.removed[0]).into()])?;
                scene.live().declare_and_activate_fade(
                    &edit.removed[0],
                    SemanticFadeDirection::Out,
                    AnimationOptions::new().run_time(0.3),
                )?
            }
            5 => {
                let target = self
                    .counter_destination
                    .take()
                    .expect("the deletion moved the counter");
                scene.live().declare_and_activate_transform_to(
                    &self.counter,
                    &target,
                    AnimationOptions::new().run_time(0.3),
                )?
            }
            6 => scene.live().wait_segment(0.6)?,
            _ => return Ok(ContinuationStep::Finished),
        };
        Ok(ContinuationStep::Await(segment))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut scene = Scene::new();
    let mut title = scene.text(Text::new("Skip missing items").with_font_size(40.0))?;
    title.set_translation(0.0, 2.3)?;
    let code = Code::new(
        &mut scene,
        BEFORE,
        CodeOptions {
            language: Some("python".into()),
            formatter_style: "monokai".into(),
            background: CodeBackground::Window,
            reserved_source: Some(format!(
                "for item in items:\n{GUARD}\n    print(item)\n    seen += 1"
            )),
            line_capacity: Some(4),
            paragraph_config: CodeParagraphConfig {
                font_size: 34.0,
                ..Default::default()
            },
            ..Default::default()
        },
    )?;
    scene.add_many(&[(&title).into(), code.family().into()])?;
    let (debug, counter) = (code.line(1)?, code.line(2)?);
    noon_native::run_live_program(scene.into_live_program(EditCode {
        beat: 0,
        code,
        debug,
        counter,
        counter_destination: None,
    })?)?;
    Ok(())
}
