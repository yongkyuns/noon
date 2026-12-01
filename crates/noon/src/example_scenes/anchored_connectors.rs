//! A paired Rust version of the Python queue-to-worker connector example.
use crate::{AnimationOptions, Color, ConnectionKind, LiveProgram, Scene, SceneScript, Text, Vec2};

pub fn program() -> Result<LiveProgram<SceneScript>, Box<dyn std::error::Error>> {
    let mut scene = Scene::new();
    let queue_card = scene.rectangle(2.8, 1.1)?;
    let worker_card = scene.rectangle(2.4, 1.1)?;
    for (card, x, color) in [
        (&queue_card, -2.65, Color::TEAL),
        (&worker_card, 2.65, Color::BLUE),
    ] {
        scene.set_translation(card, x, -0.25)?;
        scene.set_color(card, color)?;
        scene.set_fill_opacity(card, 0.14)?;
    }
    let title = scene.text(Text::new("From queue to worker").with_font_size(42.0))?;
    scene.set_translation(&title, 0.0, 2.15)?;
    let queue_label = scene.text(Text::new("Request queue").with_font_size(24.0))?;
    scene.set_translation(&queue_label, -2.65, -0.25)?;
    let worker_label = scene.text(Text::new("Worker").with_font_size(24.0))?;
    scene.set_translation(&worker_label, 2.65, -0.25)?;

    let queue = scene.family(&[(&queue_card).into(), (&queue_label).into()])?;
    let connection = scene.connect(
        &queue_card,
        &worker_card,
        (1.4, 0.0),
        (-1.2, 0.0),
        ConnectionKind::Arrow,
    )?;
    let diagram = scene.family(&[
        (&connection).into(),
        (&queue).into(),
        (&worker_label).into(),
    ])?;

    let program = scene.into_script(move |scene| async move {
        scene.add(&title)?;
        scene.add(&diagram)?;
        let timing = AnimationOptions::new().run_time(0.8);
        scene.wait(0.65).await?;
        scene
            .play_with(queue_card.animate().scale(1.35).rotate(0.15), timing)
            .await?;
        scene.wait(0.25).await?;
        scene
            .play_with(queue.animate().shift(Vec2::new(0.25, 0.9)), timing)
            .await?;
        scene.wait(0.6).await?;
        Ok(())
    })?;
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::program;
    use crate::{LiveProgramStatus, RustHostCallbackTable};

    #[test]
    fn paired_connector_scene_completes_with_seven_distinct_objects() {
        let mut program = program().unwrap();
        let mut callbacks = RustHostCallbackTable::new();
        for end in [0.65, 1.45, 1.7, 2.5, 3.1] {
            assert!(matches!(
                program.resume().unwrap(),
                LiveProgramStatus::Awaiting(_)
            ));
            match program.drive_to(&mut callbacks, end + 1e-8).unwrap() {
                LiveProgramStatus::PublicationPending(expected) => {
                    let publication = program.take_renderer_publication().context();
                    assert_eq!(publication, expected);
                    program.admit_publication(publication).unwrap();
                }
                LiveProgramStatus::ReadyToResume => {}
                status => panic!("segment ending at {end} reported {status:?}"),
            }
            assert_eq!(program.session().frame().objects.len(), 7);
        }
        assert_eq!(program.resume().unwrap(), LiveProgramStatus::Finished);
    }
}
