use std::{error::Error, fmt::Write as _};

use noon::{ManimGeometryOptions, Mobject, Scene, SceneExecution};
use noon_core::{Color, ObjectId, SemanticObjectState, SemanticPaint, StoredGeometry, Vec2};

const STROKE: Color = Color::from_hex(0xA9BAFF);
const FILL_OPACITY: f64 = 0.38;
const STROKE_WIDTH: f64 = 0.05;

pub struct Document {
    pub execution: SceneExecution,
    // Handles preserve painter order for export. Geometry and paint live in Noon.
    rectangles: Vec<Mobject>,
}

impl Document {
    pub fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Ok(Self {
            execution: Scene::new()
                .into_execution()
                .map_err(|error| error.to_string())?,
            rectangles: Vec::new(),
        })
    }

    pub fn add_rectangle(
        &mut self,
        start: Vec2,
        end: Vec2,
        fill: Color,
        sketch: bool,
    ) -> Result<Option<usize>, noon::AuthoringError> {
        let width = (end.x - start.x).abs();
        let height = (end.y - start.y).abs();
        if width < 0.08 || height < 0.08 {
            return Ok(None);
        }
        let center = (start + end) * 0.5;
        let scene = self.execution.scene_mut();
        let mut options = ManimGeometryOptions::rectangle(width.into(), height.into())?;
        options.set_fill(
            fill.red.into(),
            fill.green.into(),
            fill.blue.into(),
            FILL_OPACITY,
        )?;
        options.set_stroke_width(STROKE_WIDTH)?;
        if sketch {
            options.set_sketch_stroke(STROKE, 1.2, 17)?;
        } else {
            options.set_stroke(
                STROKE.red.into(),
                STROKE.green.into(),
                STROKE.blue.into(),
                1.0,
            )?;
        }
        let rectangle = scene.geometry(options)?;
        scene.set_translation(&rectangle, center.x.into(), center.y.into())?;
        scene.add(&rectangle)?;
        self.rectangles.push(rectangle);
        Ok(Some(self.rectangles.len() - 1))
    }

    pub fn index_for_pick(&self, id: ObjectId) -> Option<usize> {
        let session = self.execution.session();
        self.rectangles
            .iter()
            .position(|object| session.execution_object_id(object.node_id()) == Some(id))
    }

    pub fn state(&self, index: usize) -> Result<SemanticObjectState, noon::AuthoringError> {
        self.rectangles[index].state()
    }

    pub fn move_rectangle(
        &mut self,
        index: usize,
        position: Vec2,
    ) -> Result<(), noon::AuthoringError> {
        self.execution.scene_mut().set_translation(
            &self.rectangles[index],
            position.x.into(),
            position.y.into(),
        )
    }

    pub fn set_fill(&mut self, index: usize, color: Color) -> Result<(), noon::AuthoringError> {
        self.execution
            .scene_mut()
            .set_fill(&self.rectangles[index], color, FILL_OPACITY)
    }

    pub fn remove(&mut self, index: usize) -> Result<(), noon::AuthoringError> {
        self.execution.scene_mut().remove(&self.rectangles[index])?;
        self.rectangles.remove(index);
        Ok(())
    }

    pub fn python(&self) -> Result<String, noon::AuthoringError> {
        let mut source = String::from(
            "from noon import Rectangle, Scene\nfrom noon import SketchStroke, color_from_hex\n\n\n\
             class Diagram(Scene):\n    def construct(self):\n",
        );
        for (index, rectangle) in self.rectangles.iter().enumerate() {
            let state = rectangle.state()?;
            let Some(StoredGeometry::Rectangle { size }) = state.content.geometry() else {
                unreachable!("the editor creates only rectangles");
            };
            let position = state.transform.translation;
            let style = state.style;
            let (Some(SemanticPaint::Solid(fill)), Some(SemanticPaint::Solid(stroke))) =
                (style.fill, style.stroke)
            else {
                unreachable!("the editor uses only solid fill and stroke colors");
            };
            let name = format!("rectangle_{}", index + 1);
            let stroke = if let Some(sketch) = style.sketch_stroke {
                format!(
                    "stroke=SketchStroke(\n                {},\n                roughness={}, seed={},\n            )",
                    python_color(stroke),
                    number(sketch.roughness().into()),
                    sketch.seed(),
                )
            } else {
                format!("stroke_color={}", python_color(stroke))
            };
            writeln!(
                source,
                concat!(
                    "        {name} = Rectangle(\n",
                    "            width={}, height={},\n",
                    "            fill_color={},\n",
                    "            fill_opacity={},\n",
                    "            {stroke},\n",
                    "            stroke_width={},\n",
                    "        ).move_to(({}, {}, 0))\n",
                    "        self.add({name})\n",
                ),
                number(size.x.into()),
                number(size.y.into()),
                python_color(fill),
                number(style.fill_opacity),
                number(style.stroke_width * 100.0),
                number(position.x),
                number(position.y),
                name = name,
                stroke = stroke,
            )
            .unwrap();
        }
        source.push_str("        self.wait(1)\n");
        Ok(source)
    }
}

fn python_color(color: Color) -> String {
    let byte = |channel: f32| (channel * 255.0).round() as u8;
    format!(
        "color_from_hex(0x{:02X}{:02X}{:02X})",
        byte(color.red),
        byte(color.green),
        byte(color.blue)
    )
}

fn number(value: f64) -> String {
    let rounded = format!("{value:.5}");
    rounded
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_source_follows_the_canonical_rectangle() {
        let mut document = Document::new().unwrap();
        assert_eq!(
            document
                .add_rectangle(Vec2::ZERO, Vec2::ZERO, Color::BLUE, true)
                .unwrap(),
            None
        );
        let index = document
            .add_rectangle(
                Vec2::new(-1.0, 1.0),
                Vec2::new(2.0, -1.0),
                Color::BLUE,
                true,
            )
            .unwrap()
            .unwrap();
        document.move_rectangle(index, Vec2::new(2.0, 1.0)).unwrap();
        document.set_fill(index, Color::TEAL).unwrap();
        let source = document.python().unwrap();
        assert!(source.contains("width=3, height=2"));
        assert!(source.contains(".move_to((2, 1, 0))"));
        assert!(source.contains("fill_color=color_from_hex(0x5CD0B3)"));
        assert!(source.contains("stroke=SketchStroke(\n                color_from_hex(0xA9BAFF),"));
        assert!(source.contains("roughness=1.2, seed=17,"));
        assert_eq!(
            document
                .execution
                .session()
                .frame()
                .objects
                .iter()
                .filter(|object| {
                    matches!(
                        object.content.geometry(),
                        Some(noon_core::GeometryRef::Rectangle { .. })
                    )
                })
                .count(),
            1
        );
        document.remove(index).unwrap();
        assert!(!document.python().unwrap().contains("self.add"));
    }
}
