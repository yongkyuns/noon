use std::{error::Error, fmt::Write as _};

use noon::{
    ManimGeometryOptions, Mobject, Scene, SceneEditError, SceneEditReceipt, SceneExecution,
};
use noon_core::{Color, SemanticNodeId, SemanticPaint, StoredGeometry, Vec2};

const STROKE: Color = Color::from_hex(0xA9BAFF);
const FILL_OPACITY: f64 = 0.38;
const STROKE_WIDTH: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Create,
    Move,
    Fill,
    Delete,
}

impl EditKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Create => "draw rectangle",
            Self::Move => "move rectangle",
            Self::Fill => "change fill",
            Self::Delete => "delete rectangle",
        }
    }

    pub fn changes_membership(self) -> bool {
        matches!(self, Self::Create | Self::Delete)
    }
}

#[derive(Clone, Copy)]
pub enum HistoryDirection {
    Undo,
    Redo,
}

struct HistoryEntry {
    kind: EditKind,
    receipt: SceneEditReceipt,
}

pub struct Document {
    pub execution: SceneExecution,
    history: Vec<HistoryEntry>,
    history_position: usize,
}

impl Document {
    pub fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Ok(Self {
            execution: Scene::new()
                .into_execution()
                .map_err(|error| error.to_string())?,
            history: Vec::new(),
            history_position: 0,
        })
    }

    pub fn add_rectangle(
        &mut self,
        start: Vec2,
        end: Vec2,
        fill: Color,
        sketch: bool,
    ) -> Result<Option<Mobject>, SceneEditError> {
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
        let receipt = scene.place_root_member((&rectangle).into(), None)?;
        self.record_edit(EditKind::Create, receipt);
        Ok(Some(rectangle))
    }

    pub fn rectangles(&self) -> Result<Vec<Mobject>, noon::AuthoringError> {
        let scene = self.execution.scene();
        scene
            .root_member_ids()?
            .into_iter()
            .map(|id| Mobject::from_node(scene.integration_store().clone(), id))
            .collect()
    }

    pub fn rectangle(&self, id: SemanticNodeId) -> Option<Mobject> {
        let scene = self.execution.scene();
        let object = Mobject::from_node(scene.integration_store().clone(), id).ok()?;
        scene.contains_direct(&object).ok()?.then_some(object)
    }

    pub fn refresh_drag_targets(&mut self) -> Result<(), Box<dyn Error>> {
        let rectangles = self.rectangles()?;
        self.execution
            .live()
            .set_translation_drag_targets(&rectangles)?;
        Ok(())
    }

    pub fn set_fill(&mut self, object: &Mobject, color: Color) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .edit_fill(object, color, FILL_OPACITY)?;
        Ok(self.record_edit(EditKind::Fill, receipt))
    }

    pub fn remove(&mut self, object: &Mobject) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .detach_root_member(object.into())?;
        Ok(self.record_edit(EditKind::Delete, receipt))
    }

    pub fn record_edit(&mut self, kind: EditKind, receipt: Option<SceneEditReceipt>) -> bool {
        let Some(receipt) = receipt else {
            return false;
        };
        self.history.truncate(self.history_position);
        self.history.push(HistoryEntry { kind, receipt });
        self.history_position = self.history.len();
        true
    }

    pub fn has_history(&self) -> bool {
        !self.history.is_empty()
    }

    fn history_index(&self, direction: HistoryDirection) -> Option<usize> {
        match direction {
            HistoryDirection::Undo => self.history_position.checked_sub(1),
            HistoryDirection::Redo => {
                (self.history_position < self.history.len()).then_some(self.history_position)
            }
        }
    }

    pub fn history_kind(&self, direction: HistoryDirection) -> Option<EditKind> {
        self.history_index(direction)
            .map(|index| self.history[index].kind)
    }

    pub fn step_history(
        &mut self,
        direction: HistoryDirection,
    ) -> Result<Option<EditKind>, SceneEditError> {
        let Some(index) = self.history_index(direction) else {
            return Ok(None);
        };
        let entry = &mut self.history[index];
        // Keep the current entry and cursor if the engine rejects the reverse.
        entry.receipt = entry.receipt.reverse(self.execution.scene_mut())?;
        self.history_position = match direction {
            HistoryDirection::Undo => index,
            HistoryDirection::Redo => index + 1,
        };
        Ok(Some(entry.kind))
    }

    pub fn python(&self) -> Result<String, noon::AuthoringError> {
        let mut source = String::from(
            "from noon import Rectangle, Scene\nfrom noon import SketchStroke, color_from_hex\n\n\n\
             class Diagram(Scene):\n    def construct(self):\n",
        );
        for (index, rectangle) in self.rectangles()?.into_iter().enumerate() {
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
        assert!(document
            .add_rectangle(Vec2::ZERO, Vec2::ZERO, Color::BLUE, true)
            .unwrap()
            .is_none());
        let rectangle = document
            .add_rectangle(
                Vec2::new(-1.0, 1.0),
                Vec2::new(2.0, -1.0),
                Color::BLUE,
                true,
            )
            .unwrap()
            .unwrap();
        document
            .execution
            .scene_mut()
            .set_translation(&rectangle, 2.0, 1.0)
            .unwrap();
        document.set_fill(&rectangle, Color::TEAL).unwrap();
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
        document.remove(&rectangle).unwrap();
        assert!(!document.python().unwrap().contains("self.add"));
    }

    #[test]
    fn history_reverses_consecutive_engine_receipts_in_both_directions() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let rectangle = document
            .add_rectangle(
                Vec2::new(-1.0, -1.0),
                Vec2::new(1.0, 1.0),
                Color::BLUE,
                true,
            )
            .unwrap()
            .unwrap();
        let original = rectangle.state().unwrap();
        let movement = document
            .execution
            .scene_mut()
            .edit_translation(&rectangle, 2.0, 3.0)
            .unwrap();
        assert!(document.record_edit(EditKind::Move, movement));
        assert!(document.set_fill(&rectangle, Color::TEAL).unwrap());
        let edited = rectangle.state().unwrap();
        assert!(document.remove(&rectangle).unwrap());
        assert!(document.rectangles().unwrap().is_empty());

        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Delete));
        assert_eq!(
            document.rectangles().unwrap(),
            std::slice::from_ref(&rectangle)
        );
        assert_eq!(rectangle.state().unwrap().transform, edited.transform);

        document
            .execution
            .scene_mut()
            .set_fill(&rectangle, Color::RED, FILL_OPACITY)
            .unwrap();
        assert!(matches!(
            document.step_history(Undo),
            Err(SceneEditError::Stale)
        ));
        assert_eq!(document.history_kind(Undo), Some(EditKind::Fill));
        assert_eq!(document.history_kind(Redo), Some(EditKind::Delete));
        document
            .execution
            .scene_mut()
            .set_fill(&rectangle, Color::TEAL, FILL_OPACITY)
            .unwrap();
        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Fill));
        assert_eq!(rectangle.state().unwrap().style, original.style);
        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Move));
        assert_eq!(rectangle.state().unwrap().transform, original.transform);
        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Create));
        assert!(document.rectangles().unwrap().is_empty());
        assert_eq!(document.step_history(Undo).unwrap(), None);

        assert_eq!(document.step_history(Redo).unwrap(), Some(EditKind::Create));
        assert_eq!(
            document.rectangles().unwrap(),
            std::slice::from_ref(&rectangle)
        );
        assert_eq!(document.step_history(Redo).unwrap(), Some(EditKind::Move));
        assert_eq!(document.step_history(Redo).unwrap(), Some(EditKind::Fill));
        assert_eq!(rectangle.state().unwrap().transform, edited.transform);
        assert_eq!(rectangle.state().unwrap().style, edited.style);

        assert!(!document.set_fill(&rectangle, Color::TEAL).unwrap());
        assert_eq!(document.history_kind(Redo), Some(EditKind::Delete));
        assert!(document.set_fill(&rectangle, Color::RED).unwrap());
        assert_eq!(document.step_history(Redo).unwrap(), None);
    }
}
