//! Engine-owned reference scene for a small editable diagram.

use crate::{
    Color, ConnectionKind, Mobject, PlanarAnimation, RateFunction, Scene, SceneExecution, Text,
    TrackTiming,
};

/// Two labeled cards connected by an arrow with authored local anchors.
pub fn scene() -> Result<Scene, Box<dyn std::error::Error>> {
    Ok(diagram()?.0)
}

/// The same diagram using the shared editable Reveal and Move playback path.
pub fn preview() -> Result<SceneExecution, Box<dyn std::error::Error>> {
    let (mut scene, [input, output, label]) = diagram()?;
    let intro = TrackTiming::new(0.0, 0.75, RateFunction::Linear);
    let movement = TrackTiming::new(0.75, 1.25, RateFunction::Smooth);
    scene.add_planar_track(&input, PlanarAnimation::Reveal, intro)?;
    let action = PlanarAnimation::Move {
        from: (2.4, 0.0),
        to: (2.4, 1.5),
    };
    for target in [&output, &label] {
        scene.add_planar_track(target, action, movement)?;
    }
    let mut execution = scene.into_execution()?;
    execution.begin_drawing_preview()?;
    Ok(execution)
}

fn diagram() -> Result<(Scene, [Mobject; 3]), Box<dyn std::error::Error>> {
    let mut scene = Scene::new();
    let input = scene.rectangle(2.4, 1.2)?;
    let output = scene.rectangle(2.4, 1.2)?;
    for (card, x, color) in [(&input, -2.4, Color::TEAL), (&output, 2.4, Color::BLUE)] {
        scene.set_fill(card, color, 1.0)?;
        scene.set_translation(card, x, 0.0)?;
    }
    let arrow = scene.connect(
        &input,
        &output,
        (1.2, 0.0),
        (-1.2, 0.0),
        ConnectionKind::Arrow,
    )?;
    scene.add_many(&[(&arrow).into()])?;
    let input_text = scene.text(Text::new("Input").with_font_size(26.0))?;
    let output_text = scene.text(Text::new("Output").with_font_size(26.0))?;
    scene.set_translation(&input_text, -2.4, 0.0)?;
    scene.set_translation(&output_text, 2.4, 0.0)?;
    scene.add_many(&[(&input_text).into(), (&output_text).into()])?;
    Ok((scene, [input, output, output_text]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn connected_diagram_lowers_in_the_ordinary_execution_owner() {
        let execution = super::scene().unwrap().into_execution().unwrap();
        assert_eq!(execution.session().frame().objects.len(), 6);

        let mut preview = super::preview().unwrap();
        let revision = preview.scene().revision();
        let root = preview.scene().root_member_ids().unwrap()[0];
        let store = preview.scene().integration_store();
        let shaft = store
            .borrow()
            .semantic_graph_declaration(root)
            .unwrap()
            .unwrap()
            .edges()
            .next()
            .unwrap()
            .1
            .line();
        let shaft = crate::Mobject::from_node(store.clone(), shaft).unwrap();
        let before = preview.scene().effective_line_endpoints(&shaft).unwrap();
        preview.seek_authoring_preview(2.0).unwrap();
        let end = preview.scene().effective_line_endpoints(&shaft).unwrap();
        assert_eq!(end.start, before.start);
        assert!(end.end.1 > before.end.1 + 1.0);
        preview.seek_authoring_preview(0.25).unwrap();
        preview.show_authoring_layout().unwrap();
        assert_eq!(preview.scene().revision(), revision);
        assert_eq!(preview.session().frame().objects.len(), 6);
    }
}
