use std::cell::OnceCell;
use std::collections::HashMap;
use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;

use noon::{
    AuthoringError, ConnectionKind, ConnectionStyle, DeclaredAnimation, GraphAuthoringError,
    ManimGeometryOptions, Mobject, MobjectFamily, MobjectTarget, PlanarAnimation, Scene,
    SceneEditError, SceneEditReceipt, SceneExecution, SceneFileError, Text,
};
#[cfg(feature = "equations")]
use noon::{MathTypst, Typst};
#[cfg(feature = "equations")]
use noon_core::TextSourceKind;
use noon_core::{
    Color, GeometryResource, SemanticAuthoredText, SemanticNodeId, SemanticObjectRole,
    SemanticPaint, SemanticStore, SemanticStyle, StrokeWidthMode, TrackTiming, Transform2D, Vec2,
    VectorPath,
};

const STROKE: Color = Color::from_hex(0xA9BAFF);
pub const DEFAULT_INK: Color = Color::from_hex(0x7D7497);
const FILL_OPACITY: f64 = 0.38;
const STROKE_WIDTH: f64 = 0.05;

pub fn is_canvas_editable(store: &SemanticStore, id: SemanticNodeId) -> bool {
    store
        .node(id)
        .and_then(|node| node.semantic_object_state())
        .is_some_and(|state| {
            !matches!(
                state.role(),
                SemanticObjectRole::ArrowStartTip | SemanticObjectRole::ArrowEndTip
            ) && !store.is_semantic_graph_line(id)
        })
}

pub fn is_shape_pick_target(store: &SemanticStore, id: SemanticNodeId) -> bool {
    is_canvas_editable(store, id)
        && store
            .node(id)
            .and_then(|node| node.semantic_object_state())
            .is_some_and(|state| state.content.text().is_none())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Rectangle,
    Circle,
    Line,
    Ellipse,
    Triangle,
    Diamond,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelKind {
    Plain,
    #[cfg(feature = "equations")]
    Equation,
    #[cfg(feature = "equations")]
    Typst,
}

impl LabelKind {
    #[cfg(target_arch = "wasm32")]
    pub const ALL: &'static [Self] = &[
        Self::Plain,
        #[cfg(feature = "equations")]
        Self::Equation,
        #[cfg(feature = "equations")]
        Self::Typst,
    ];

    pub const fn edit_action(self) -> &'static str {
        match self {
            Self::Plain => "Edit label",
            #[cfg(feature = "equations")]
            Self::Equation => "Edit equation",
            #[cfg(feature = "equations")]
            Self::Typst => "Edit Typst text",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "label",
            #[cfg(feature = "equations")]
            Self::Equation => "equation",
            #[cfg(feature = "equations")]
            Self::Typst => "Typst text",
        }
    }
}

impl Shape {
    pub const MORE: [(Self, &'static str); 4] = [
        (Self::Line, "Line"),
        (Self::Ellipse, "Ellipse"),
        (Self::Triangle, "Triangle"),
        (Self::Diamond, "Diamond"),
    ];

    pub fn half_extents(self, start: Vec2, end: Vec2) -> Vec2 {
        let delta = (end - start) * 0.5;
        let (x, y) = (delta.x.abs(), delta.y.abs());
        match self {
            Self::Circle => Vec2::new(x.min(y), x.min(y)),
            _ => Vec2::new(x, y),
        }
    }

    pub fn polygon_vertices(self, half: Vec2) -> impl Iterator<Item = Vec2> {
        const TRIANGLE: [Vec2; 3] = [
            Vec2::new(0.0, 1.0),
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
        ];
        const DIAMOND: [Vec2; 4] = [
            Vec2::new(0.0, 1.0),
            Vec2::new(-1.0, 0.0),
            Vec2::new(0.0, -1.0),
            Vec2::new(1.0, 0.0),
        ];
        let corners: &[Vec2] = match self {
            Self::Triangle => &TRIANGLE,
            Self::Diamond => &DIAMOND,
            _ => &[],
        };
        corners.iter().map(move |corner| corner.component_mul(half))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScenePlacement {
    Before(SemanticNodeId),
    Last,
}

pub struct ConnectionAnchors {
    pub family: MobjectFamily,
    pub points: [(f64, f64); 2],
    pub poses: [Transform2D; 2],
}

enum Member {
    Object(Mobject),
    Family(MobjectFamily),
}

impl Member {
    fn from_node(scene: &Scene, node: SemanticNodeId) -> Result<Self, AuthoringError> {
        let store = scene.integration_store();
        Mobject::from_node(store.clone(), node)
            .map(Self::Object)
            .or_else(|_| MobjectFamily::from_node(store.clone(), node).map(Self::Family))
    }

    fn target(&self) -> MobjectTarget<'_> {
        match self {
            Self::Object(object) => object.into(),
            Self::Family(family) => family.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Create(Shape),
    DrawStroke,
    EditPath,
    AddConnector,
    EditConnector,
    AddLabel,
    EditLabel,
    Duplicate,
    Group,
    Move,
    Fill,
    Rename,
    Reorder,
    Delete,
    Animate,
    EditAnimation,
    RemoveAnimation,
}

impl EditKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Create(Shape::Rectangle) => "draw rectangle",
            Self::Create(Shape::Circle) => "draw circle",
            Self::Create(Shape::Line) => "draw line",
            Self::Create(Shape::Ellipse) => "draw ellipse",
            Self::Create(Shape::Triangle) => "draw triangle",
            Self::Create(Shape::Diamond) => "draw diamond",
            Self::DrawStroke => "draw stroke",
            Self::EditPath => "edit path",
            Self::AddConnector => "add attached arrow",
            Self::EditConnector => "edit connector",
            Self::AddLabel => "add label",
            Self::EditLabel => "edit label",
            Self::Duplicate => "duplicate object",
            Self::Group => "group objects",
            Self::Move => "move object",
            Self::Fill => "change fill",
            Self::Rename => "rename object",
            Self::Reorder => "reorder object",
            Self::Delete => "delete object",
            Self::Animate => "add animation",
            Self::EditAnimation => "edit animation",
            Self::RemoveAnimation => "remove animation",
        }
    }

    pub fn changes_membership(self) -> bool {
        matches!(
            self,
            Self::Create(_)
                | Self::DrawStroke
                | Self::AddConnector
                | Self::AddLabel
                | Self::Duplicate
                | Self::Group
                | Self::Delete
        )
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
    canvas_objects: OnceCell<Rc<[Mobject]>>,
    history: Vec<HistoryEntry>,
    history_position: usize,
    saved_position: Option<usize>,
    edit_sequence: u64,
}

impl Document {
    pub fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let execution = Scene::new()
            .into_execution()
            .map_err(|error| error.to_string())?;
        Ok(Self::from_execution(execution))
    }

    fn from_execution(execution: SceneExecution) -> Self {
        Self {
            execution,
            canvas_objects: OnceCell::new(),
            history: Vec::new(),
            history_position: 0,
            saved_position: Some(0),
            edit_sequence: 0,
        }
    }

    pub fn open_project(bytes: &[u8]) -> Result<Self, SceneFileError> {
        Scene::decode_authoring_file(bytes).map(Self::from_execution)
    }

    pub fn project_bytes(&self) -> Result<Vec<u8>, SceneFileError> {
        self.execution.scene().encode_authoring_file()
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_position != Some(self.history_position)
    }

    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub fn mark_saved(&mut self) {
        self.saved_position = Some(self.history_position);
    }

    pub fn mark_recovered(&mut self) {
        self.saved_position = None;
    }

    pub fn recovery_checkpoint(&self) -> (u64, bool) {
        (self.edit_sequence, self.is_dirty())
    }

    pub fn is_empty(&self) -> bool {
        self.root_member_count() == 0
    }

    pub fn root_member_count(&self) -> usize {
        let scene = self.execution.scene();
        scene
            .integration_store()
            .borrow()
            .node(scene.root())
            .map_or(0, |root| root.member_count())
    }

    pub fn add_shape(
        &mut self,
        shape: Shape,
        start: Vec2,
        end: Vec2,
        fill: Color,
        sketch: bool,
    ) -> Result<Option<Mobject>, SceneEditError> {
        let half = shape.half_extents(start, end);
        let line = shape == Shape::Line;
        let too_small = if line {
            half.length() < 0.04
        } else {
            half.x < 0.04 || half.y < 0.04
        };
        if too_small {
            return Ok(None);
        }
        let center = (start + end) * 0.5;
        let scene = self.execution.scene_mut();
        let mut options = match shape {
            Shape::Rectangle => {
                ManimGeometryOptions::rectangle(f64::from(half.x) * 2.0, f64::from(half.y) * 2.0)?
            }
            Shape::Circle => ManimGeometryOptions::circle(half.x.into())?,
            Shape::Line => {
                let start = start - center;
                let end = end - center;
                ManimGeometryOptions::line(
                    start.x.into(),
                    start.y.into(),
                    end.x.into(),
                    end.y.into(),
                )?
            }
            Shape::Ellipse => {
                ManimGeometryOptions::ellipse(f64::from(half.x) * 2.0, f64::from(half.y) * 2.0)?
            }
            Shape::Triangle | Shape::Diamond => ManimGeometryOptions::polygon(
                &shape
                    .polygon_vertices(half)
                    .map(|point| (point.x.into(), point.y.into()))
                    .collect::<Vec<_>>(),
            )?,
        };
        if !line {
            options.set_fill(
                fill.red.into(),
                fill.green.into(),
                fill.blue.into(),
                FILL_OPACITY,
            )?;
        }
        options.set_stroke_width(STROKE_WIDTH)?;
        if sketch && !line {
            options.set_sketch_stroke(STROKE, 1.2, 17)?;
        } else {
            let ink = if line { DEFAULT_INK } else { STROKE };
            options.set_stroke(ink.red.into(), ink.green.into(), ink.blue.into(), 1.0)?;
        }
        let object = scene.geometry(options)?;
        scene.set_translation(&object, center.x.into(), center.y.into())?;
        if let Some((_, label)) = Shape::MORE
            .into_iter()
            .find(|(entry, _)| *entry == shape && !line)
        {
            scene.rename((&object).into(), Some(label))?;
        }
        let receipt = scene.place_root_member((&object).into(), None)?;
        self.record_edit(EditKind::Create(shape), receipt);
        Ok(Some(object))
    }

    pub fn canvas_objects(&self) -> Result<Rc<[Mobject]>, AuthoringError> {
        if let Some(objects) = self.canvas_objects.get() {
            return Ok(objects.clone());
        }
        let scene = self.execution.scene();
        let store = scene.integration_store();
        let arena = store.borrow();
        let objects = arena
            .ordered_authoring_nodes(scene.root())?
            .into_iter()
            .filter(|id| is_canvas_editable(&arena, *id))
            .map(|id| Mobject::from_node(store.clone(), id))
            .collect::<Result<Rc<[_]>, _>>()?;
        Ok(self.canvas_objects.get_or_init(|| objects).clone())
    }

    pub fn add_stroke(
        &mut self,
        points: &[Vec2],
        ink: Color,
    ) -> Result<Option<Mobject>, SceneEditError> {
        let [start, rest @ ..] = points else {
            return Ok(None);
        };
        if rest.is_empty() {
            return Ok(None);
        }
        let polyline = rest
            .iter()
            .copied()
            .fold(VectorPath::new().move_to(*start), VectorPath::line_to);
        let path = noon_geometry::change_path_anchor_mode(&polyline, true)
            .map_err(AuthoringError::PathQuery)?;
        let style = SemanticStyle {
            fill: None,
            fill_opacity: 0.0,
            stroke: Some(SemanticPaint::Solid(ink)),
            stroke_width: STROKE_WIDTH,
            stroke_width_mode: StrokeWidthMode::ScreenSpace,
            ..SemanticStyle::default()
        };
        let scene = self.execution.scene_mut();
        let object = scene.path(path, style)?;
        let receipt = scene.place_root_member((&object).into(), None)?;
        self.record_edit(EditKind::DrawStroke, receipt);
        Ok(Some(object))
    }

    pub fn vector_path(&self, object: &Mobject) -> Option<Arc<VectorPath>> {
        let state = object.state().ok()?;
        let handle = state.content.geometry()?.resource_handle()?;
        let store = self.execution.scene().integration_store().borrow();
        let GeometryResource::VectorPath(path) = store.geometry_resources().get(handle)? else {
            return None;
        };
        if path.manim_points().is_some() || path.morph_target().is_some() {
            return None;
        }
        Some(path.clone())
    }

    pub fn replace_path(
        &mut self,
        object: &Mobject,
        path: VectorPath,
    ) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .replace_authored_path(object, path)?;
        Ok(self.record_edit(EditKind::EditPath, receipt))
    }

    pub fn connection_anchors(&self, object: &Mobject) -> Option<ConnectionAnchors> {
        self.connection_for(object.node_id())
            .map(|(_, anchors)| anchors)
    }

    pub fn connector_line(&self, part: SemanticNodeId) -> Option<SemanticNodeId> {
        self.connection_for(part).map(|(line, _)| line)
    }

    pub fn is_connector_line(&self, object: &Mobject) -> bool {
        self.execution
            .scene()
            .integration_store()
            .borrow()
            .is_semantic_graph_line(object.node_id())
    }

    fn connection_for(&self, node: SemanticNodeId) -> Option<(SemanticNodeId, ConnectionAnchors)> {
        let scene = self.execution.scene();
        let store = scene.integration_store();
        let arena = store.borrow();
        let endpoint_pose = |id| {
            let endpoint = Mobject::from_node(store.clone(), id).ok()?;
            Some(scene.effective(&endpoint).ok()?.transform)
        };
        let parents = arena.node(node)?.parents();
        // An owned endpoint is a direct member. The shaft and tip belong to
        // the connection's nested edge family.
        parents
            .iter()
            .copied()
            .chain(parents.iter().flat_map(|&id| {
                arena
                    .node(id)
                    .into_iter()
                    .flat_map(|node| node.parents().iter().copied())
            }))
            .find_map(|id| {
                let family = MobjectFamily::from_node(store.clone(), id).ok()?;
                let points = scene.connection_anchors(&family).ok()??;
                let graph = arena.semantic_graph_declaration(id).ok()??;
                let (edge, binding) = graph.edges().next()?;
                let poses = [
                    endpoint_pose(graph.vertex_node(edge.start)?)?,
                    endpoint_pose(graph.vertex_node(edge.end)?)?,
                ];
                Some((
                    binding.line(),
                    ConnectionAnchors {
                        family,
                        points,
                        poses,
                    },
                ))
            })
    }

    pub fn add_connector(
        &mut self,
        start: (&Mobject, Vec2),
        end: (&Mobject, Vec2),
    ) -> Result<(), GraphAuthoringError> {
        let point = |anchor: Vec2| (f64::from(anchor.x), f64::from(anchor.y));
        let (_, receipt) = self.execution.scene_mut().connect_mounted(
            start.0,
            end.0,
            point(start.1),
            point(end.1),
            ConnectionStyle {
                kind: ConnectionKind::Arrow,
                color: DEFAULT_INK,
            },
        )?;
        self.record_edit(EditKind::AddConnector, Some(receipt));
        Ok(())
    }

    pub fn edit_connection_anchors(
        &mut self,
        family: &MobjectFamily,
        points: [(f64, f64); 2],
    ) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .edit_connection_anchors(family, points)?;
        Ok(self.record_edit(EditKind::EditConnector, receipt))
    }

    pub fn drawing_object(&self, id: SemanticNodeId) -> Option<Mobject> {
        let scene = self.execution.scene();
        let object = Mobject::from_node(scene.integration_store().clone(), id).ok()?;
        scene.contains(&object).ok()?.then_some(object)
    }

    pub fn is_root_object(&self, object: &Mobject) -> bool {
        self.execution
            .scene()
            .contains_direct(object)
            .unwrap_or(false)
    }

    pub fn refresh_drag_targets(&mut self) -> Result<(), Box<dyn Error>> {
        let objects = self.canvas_objects()?;
        let store = self.execution.scene().integration_store().clone();
        self.execution.live().set_translation_drag_targets(
            objects
                .iter()
                .filter(|object| is_shape_pick_target(&store.borrow(), object.node_id())),
        )?;
        Ok(())
    }

    pub fn add_label(
        &mut self,
        kind: LabelKind,
        source: &str,
        anchor: Vec2,
        ink: Color,
    ) -> Result<Mobject, SceneEditError> {
        let scene = self.execution.scene_mut();
        let label = match kind {
            LabelKind::Plain => scene.text(
                Text::new(source)
                    .with_font("Arimo")
                    .with_font_size(36.0)
                    .color(ink)
                    .move_to(anchor),
            ),
            #[cfg(feature = "equations")]
            LabelKind::Equation => scene.math_typst(
                MathTypst::new(source)
                    .with_font_size(36.0)
                    .color(ink)
                    .move_to(anchor),
            ),
            #[cfg(feature = "equations")]
            LabelKind::Typst => scene.typst(
                Typst::new(source)
                    .with_font_size(36.0)
                    .color(ink)
                    .move_to(anchor),
            ),
        }
        .map_err(SceneEditError::Text)?;
        let receipt = scene.place_root_member((&label).into(), None)?;
        self.record_edit(EditKind::AddLabel, receipt);
        Ok(label)
    }

    pub fn label_kind(&self, object: &Mobject) -> Option<LabelKind> {
        let state = object.state().ok()?;
        match state.authored_text()? {
            SemanticAuthoredText::Plain(_) => Some(LabelKind::Plain),
            #[cfg(feature = "equations")]
            SemanticAuthoredText::Typst { .. } => {
                let store = self.execution.scene().integration_store().borrow();
                let resource = store.text_resources().get(state.content.text()?)?;
                match resource.kind {
                    TextSourceKind::MathTypst => Some(LabelKind::Equation),
                    TextSourceKind::Typst => Some(LabelKind::Typst),
                    _ => None,
                }
            }
            #[cfg(not(feature = "equations"))]
            SemanticAuthoredText::Typst { .. } => None,
        }
    }

    pub fn editable_label(&self, object: &Mobject) -> Option<Arc<str>> {
        let observed = self.execution.inspect_editable_object(object).ok()?;
        if !observed.can_edit_text {
            return None;
        }
        let handle = observed.authored.content.text()?;
        let store = self.execution.scene().integration_store().borrow();
        Some(store.text_resources().get(handle)?.source.clone())
    }

    pub fn edit_label(&mut self, object: &Mobject, source: &str) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .edit_text_source(object, source)?;
        Ok(self.record_edit(EditKind::EditLabel, receipt))
    }

    pub fn duplicate(&mut self, source: &Mobject) -> Result<Mobject, SceneEditError> {
        let scene = self.execution.scene_mut();
        let (id, receipt) = scene.duplicate_root_member(source.into())?;
        let copy = Mobject::from_node(scene.integration_store().clone(), id)?;
        self.record_edit(EditKind::Duplicate, Some(receipt));
        Ok(copy)
    }

    pub fn group(&mut self, selected: &[Mobject]) -> Result<MobjectFamily, SceneEditError> {
        let scene = self.execution.scene_mut();
        let mut remaining = selected
            .iter()
            .map(|object| (object.node_id(), object))
            .collect::<HashMap<_, _>>();
        let mut targets = scene
            .root_member_ids()?
            .into_iter()
            .filter_map(|id| remaining.remove(&id))
            .map(MobjectTarget::from)
            .collect::<Vec<_>>();
        // Let engine admission report stale or non-root handles.
        targets.extend(remaining.into_values().map(MobjectTarget::from));
        let (group, receipt) = scene.group_root_members(&targets)?;
        self.record_edit(EditKind::Group, Some(receipt));
        Ok(group)
    }

    pub fn nudge(&mut self, object: &Mobject, dx: f64, dy: f64) -> Result<bool, SceneEditError> {
        let scene = self.execution.scene_mut();
        let position = scene.authored(object)?.transform.translation;
        let receipt = scene.edit_translation(object, position.x + dx, position.y + dy)?;
        Ok(self.record_edit(EditKind::Move, receipt))
    }

    pub fn set_fill(&mut self, object: &Mobject, color: Color) -> Result<bool, SceneEditError> {
        let scene = self.execution.scene_mut();
        let style = scene.authored(object)?.style;
        let opacity = if style.fill.is_none() && style.fill_opacity == 0.0 {
            1.0
        } else {
            style.fill_opacity
        };
        let receipt = scene.edit_fill(object, color, opacity)?;
        Ok(self.record_edit(EditKind::Fill, receipt))
    }

    pub fn rename(&mut self, object: &Mobject, name: &str) -> Result<bool, SceneEditError> {
        let name = name.trim();
        let receipt = self
            .execution
            .scene_mut()
            .rename(object.into(), (!name.is_empty()).then_some(name))?;
        Ok(self.record_edit(EditKind::Rename, receipt))
    }

    pub fn adjacent_placements(&self, object: &Mobject) -> [Option<ScenePlacement>; 2] {
        let scene = self.execution.scene();
        let store = scene.integration_store().borrow();
        let Some(root) = store.node(scene.root()) else {
            return [None, None];
        };
        let node = object.node_id();
        let earlier = root.previous_member(node).map(ScenePlacement::Before);
        let later = root.next_member(node).map(|next| {
            root.next_member(next)
                .map_or(ScenePlacement::Last, ScenePlacement::Before)
        });
        [earlier, later]
    }

    pub fn reorder(
        &mut self,
        object: &Mobject,
        placement: ScenePlacement,
    ) -> Result<bool, SceneEditError> {
        let scene = self.execution.scene_mut();
        if !scene.contains_direct(object)? {
            return Ok(false);
        }
        let before = match placement {
            ScenePlacement::Before(node) => Some(Member::from_node(scene, node)?),
            ScenePlacement::Last => None,
        };
        let receipt =
            scene.place_root_member(object.into(), before.as_ref().map(Member::target))?;
        Ok(self.record_edit(EditKind::Reorder, receipt))
    }

    pub fn remove(&mut self, object: &Mobject) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .detach_root_member(object.into())?;
        Ok(self.record_edit(EditKind::Delete, receipt))
    }

    pub fn add_animation(
        &mut self,
        object: &Mobject,
        action: PlanarAnimation,
        timing: TrackTiming,
    ) -> Result<(), SceneEditError> {
        let (_, receipt) = self
            .execution
            .scene_mut()
            .add_planar_track(object, action, timing)?;
        self.record_edit(EditKind::Animate, Some(receipt));
        Ok(())
    }

    pub fn edit_animation(
        &mut self,
        animation: &DeclaredAnimation,
        timing: TrackTiming,
        endpoint: Option<(f64, f64)>,
    ) -> Result<bool, SceneEditError> {
        let receipt = self
            .execution
            .scene_mut()
            .edit_planar_track(animation, timing, endpoint)?;
        Ok(self.record_edit(EditKind::EditAnimation, receipt))
    }

    pub fn remove_animation(
        &mut self,
        animation: &DeclaredAnimation,
    ) -> Result<bool, SceneEditError> {
        let receipt = self.execution.scene_mut().detach_planar_track(animation)?;
        Ok(self.record_edit(EditKind::RemoveAnimation, receipt))
    }

    pub fn record_edit(&mut self, kind: EditKind, receipt: Option<SceneEditReceipt>) -> bool {
        let Some(receipt) = receipt else {
            return false;
        };
        if self
            .saved_position
            .is_some_and(|saved| saved > self.history_position)
        {
            self.saved_position = None;
        }
        let scene = self.execution.scene_mut();
        // Retire newer dependents first. Ownership checks keep shared members alive.
        for discarded in self.history.drain(self.history_position..).rev() {
            if let Some(node) = discarded.receipt.detached_member() {
                if let Ok(member) = Member::from_node(scene, node) {
                    let _ = scene.release_detached_member(member.target());
                }
            } else {
                let _ = discarded.receipt.release_detached_animation(scene);
            }
        }
        self.history.push(HistoryEntry { kind, receipt });
        self.history_position = self.history.len();
        self.edit_applied(kind);
        true
    }

    fn edit_applied(&mut self, kind: EditKind) {
        self.edit_sequence += 1;
        if kind.changes_membership() || matches!(kind, EditKind::Reorder) {
            self.canvas_objects.take();
        }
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
        let kind = entry.kind;
        self.edit_applied(kind);
        Ok(Some(kind))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_signal_handoff_moves_only_the_output_end_of_its_arrow() {
        let mut document =
            Document::open_project(include_bytes!("../examples/signal-handoff.noon")).unwrap();
        let arrow = {
            let scene = document.execution.scene();
            let store = scene.integration_store().borrow();
            let line = scene
                .root_member_ids()
                .unwrap()
                .into_iter()
                .find_map(|id| {
                    let graph = store.semantic_graph_declaration(id).ok()??;
                    graph.edges().next().map(|(_, edge)| edge.line())
                })
                .unwrap();
            document.drawing_object(line).unwrap()
        };
        let project = document.project_bytes().unwrap();
        let endpoints = |document: &Document| {
            document
                .execution
                .scene()
                .effective_line_endpoints(&arrow)
                .unwrap()
        };
        let duration = document.execution.begin_drawing_preview().unwrap().unwrap();
        let first = endpoints(&document);
        document.execution.play_authoring_preview().unwrap();
        document.execution.tick_authoring_preview(1000.0).unwrap();
        let status = document.execution.tick_authoring_preview(5000.0).unwrap();
        assert_eq!(status.time, duration);
        let last = endpoints(&document);
        assert!((last.start.1 - first.start.1).abs() < 0.03);
        assert!(last.end.1 - first.end.1 > 0.5);
        document.execution.seek_authoring_preview(0.0).unwrap();
        let rewound = endpoints(&document);
        assert_eq!((rewound.start, rewound.end), (first.start, first.end));
        document.execution.seek_authoring_preview(duration).unwrap();
        let direct = endpoints(&document);
        assert_eq!((direct.start, direct.end), (last.start, last.end));
        document.execution.show_authoring_layout().unwrap();
        assert_eq!(document.project_bytes().unwrap(), project);
    }

    #[cfg(feature = "equations")]
    #[test]
    fn bundled_slope_lesson_previews_without_editing_the_drawing() {
        let mut document =
            Document::open_project(include_bytes!("../examples/rise-over-run.noon")).unwrap();
        let objects = document.canvas_objects().unwrap();
        let scene = document.execution.scene();
        let point = objects
            .iter()
            .find(|object| {
                scene.authored_name((*object).into()).unwrap().as_deref() == Some("Moving point")
            })
            .unwrap();
        let start = scene.effective(point).unwrap().transform.translation;
        let track = scene.planar_tracks(point).unwrap().remove(0);
        let (mut timing, end) = track.planar_track().unwrap();
        let end = end.unwrap();
        let project = document.project_bytes().unwrap();

        let duration = document.execution.begin_drawing_preview().unwrap().unwrap();
        document.execution.seek_authoring_preview(duration).unwrap();
        let position = |document: &Document| {
            document
                .execution
                .scene()
                .effective(point)
                .unwrap()
                .transform
                .translation
        };
        assert!((f64::from(position(&document).x) - end.x).abs() < 1e-6);
        assert!((f64::from(position(&document).y) - end.y).abs() < 1e-6);
        document.execution.seek_authoring_preview(0.0).unwrap();
        assert_eq!(position(&document), start);
        document.execution.show_authoring_layout().unwrap();
        assert_eq!(document.project_bytes().unwrap(), project);
        assert!(!document.is_dirty());

        timing.duration = 1.4;
        assert!(document.edit_animation(&track, timing, None).unwrap());
        assert_eq!(
            document.execution.begin_drawing_preview().unwrap(),
            Some(duration)
        );
        document.execution.seek_authoring_preview(2.0).unwrap();
        assert!((f64::from(position(&document).x) - end.x).abs() < 1e-6);
    }

    #[test]
    fn palette_shapes_round_trip_through_shared_geometry_and_history() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        for (shape, label) in Shape::MORE {
            let start = Vec2::new(-2.0, -1.0);
            let end = if shape == Shape::Line {
                Vec2::new(2.0, -1.0)
            } else {
                Vec2::new(2.0, 1.0)
            };
            let object = document
                .add_shape(shape, end, start, Color::TEAL, true)
                .unwrap()
                .unwrap();
            let bounds = object.layout_bounds().unwrap().unwrap();
            assert_eq!(
                (bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
                (start.x.into(), start.y.into(), end.x.into(), end.y.into())
            );
            if shape != Shape::Line {
                let scene = document.execution.scene();
                assert_eq!(
                    scene.authored_name((&object).into()).unwrap().as_deref(),
                    Some(label)
                );
            }
            for direction in [Undo, Redo] {
                assert_eq!(
                    document.step_history(direction).unwrap(),
                    Some(EditKind::Create(shape))
                );
            }
        }

        let saved = document.project_bytes().unwrap();
        let reopened = Document::open_project(&saved).unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), saved);
        let source = reopened.execution.scene().to_authoring_python().unwrap();
        assert!(source.contains("Line("));
        assert!(source.contains("Circle(radius=1,"));
        assert!(source.contains("scale=(2, 1)"));
        assert_eq!(source.matches("Path(VectorPath()").count(), 2);
        assert_eq!(source.matches("stroke=SketchStroke(").count(), 3);
    }

    #[test]
    fn freehand_strokes_save_as_ordinary_smoothed_paths() {
        let mut document = Document::new().unwrap();
        assert!(document
            .add_stroke(&[Vec2::ZERO], Color::TEAL)
            .unwrap()
            .is_none());
        let points = [Vec2::ZERO, Vec2::new(1.0, 2.0), Vec2::new(3.0, 1.0)];
        let stroke = document.add_stroke(&points, Color::TEAL).unwrap().unwrap();
        let style = stroke.state().unwrap().style;
        assert_eq!(style.fill, None);
        assert_eq!(style.fill_opacity, 0.0);
        assert_eq!(style.stroke, Some(SemanticPaint::Solid(Color::TEAL)));
        let project = document.project_bytes().unwrap();
        let mut reopened = Document::open_project(&project).unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), project);
        let python = reopened.execution.scene().to_authoring_python().unwrap();
        assert!(python.contains("Path(VectorPath().move_to((0, 0)).cubic_to("));
        assert!(python.contains("fill=None, fill_opacity=0,"));

        let reopened_stroke = reopened.canvas_objects().unwrap()[0].clone();
        assert!(reopened.set_fill(&reopened_stroke, Color::BLUE).unwrap());
        let filled = reopened_stroke.state().unwrap().style;
        assert_eq!(filled.fill, Some(SemanticPaint::Solid(Color::BLUE)));
        assert_eq!(filled.fill_opacity, 1.0);
        assert_eq!(
            reopened.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::Fill)
        );
        assert_eq!(reopened.project_bytes().unwrap(), project);
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::DrawStroke)
        );
        assert!(document.canvas_objects().unwrap().is_empty());
        assert_eq!(
            document.step_history(HistoryDirection::Redo).unwrap(),
            Some(EditKind::DrawStroke)
        );
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
            std::slice::from_ref(&stroke)
        );
    }

    #[test]
    fn labels_keep_their_source_and_opacity_through_history_and_reopen() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let label = document
            .add_label(
                LabelKind::Plain,
                "Café\nStep two",
                Vec2::new(1.0, 2.0),
                Color::TEAL,
            )
            .unwrap();
        let store = document.execution.scene().integration_store().clone();
        assert!(is_canvas_editable(&store.borrow(), label.node_id()));
        assert!(!is_shape_pick_target(&store.borrow(), label.node_id()));
        let opacity = label.state().unwrap().style.fill_opacity;
        assert!(document.set_fill(&label, Color::BLUE).unwrap());
        assert_eq!(label.state().unwrap().style.fill_opacity, opacity);
        assert!(document.edit_label(&label, "Measure\nthen pour").unwrap());
        assert!(!document.edit_label(&label, "Measure\nthen pour").unwrap());
        assert_eq!(
            document.step_history(Undo).unwrap(),
            Some(EditKind::EditLabel)
        );
        assert_eq!(
            document.editable_label(&label).as_deref(),
            Some("Café\nStep two")
        );
        assert_eq!(
            document.step_history(Redo).unwrap(),
            Some(EditKind::EditLabel)
        );
        let bytes = document.project_bytes().unwrap();
        let reopened = Document::open_project(&bytes).unwrap();
        let labels = reopened.canvas_objects().unwrap();
        assert_eq!(
            reopened.editable_label(&labels[0]).as_deref(),
            Some("Measure\nthen pour")
        );
        assert_eq!(reopened.project_bytes().unwrap(), bytes);
        assert!(reopened
            .execution
            .scene()
            .to_authoring_python()
            .unwrap()
            .contains(r#"Text("Measure\nthen pour", font="Arimo""#));
    }

    #[cfg(feature = "equations")]
    #[test]
    fn equations_reopen_as_editable_source_and_reject_invalid_edits() {
        let mut document = Document::new().unwrap();
        let equation = document
            .add_label(LabelKind::Equation, "frac(x, 2)", Vec2::ZERO, Color::TEAL)
            .unwrap();
        let initial = document.project_bytes().unwrap();
        assert!(document.edit_label(&equation, "frac(").is_err());
        assert_eq!(document.project_bytes().unwrap(), initial);
        assert_eq!(
            document.history_kind(HistoryDirection::Undo),
            Some(EditKind::AddLabel)
        );

        let mut reopened = Document::open_project(&initial).unwrap();
        let equation = reopened.canvas_objects().unwrap()[0].clone();
        assert_eq!(reopened.label_kind(&equation), Some(LabelKind::Equation));
        assert!(reopened.edit_label(&equation, "sqrt(x)").unwrap());
        let source = reopened.execution.scene().to_authoring_python().unwrap();
        assert!(source.contains(r#"MathTypst("sqrt(x)", font_size=36"#));
        reopened.step_history(HistoryDirection::Undo).unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), initial);
    }

    #[test]
    fn grouping_uses_scene_order_and_is_reversible() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let cards = [0.0, 2.0, 4.0].map(|x| {
            document
                .add_shape(
                    Shape::Rectangle,
                    Vec2::new(x, 0.0),
                    Vec2::new(x + 1.0, 1.0),
                    Color::TEAL,
                    false,
                )
                .unwrap()
                .unwrap()
        });
        let initial = document.project_bytes().unwrap();
        assert!(document
            .group(&[cards[2].clone(), cards[0].clone()])
            .is_err());
        assert_eq!(document.project_bytes().unwrap(), initial);

        let group = document
            .group(&[cards[1].clone(), cards[0].clone()])
            .unwrap();
        let root_ids = |document: &Document| document.execution.scene().root_member_ids().unwrap();
        assert_eq!(root_ids(&document), [group.node_id(), cards[2].node_id()]);
        assert_eq!(document.canvas_objects().unwrap().as_ref(), &cards);
        let grouped = document.project_bytes().unwrap();
        let reopened = Document::open_project(&grouped).unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), grouped);
        assert!(reopened
            .execution
            .scene()
            .to_authoring_python()
            .unwrap()
            .contains("Group(object_1, object_2)"));

        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Group));
        assert_eq!(document.project_bytes().unwrap(), initial);
        assert_eq!(document.step_history(Redo).unwrap(), Some(EditKind::Group));
        assert_eq!(root_ids(&document), [group.node_id(), cards[2].node_id()]);
        assert_eq!(document.project_bytes().unwrap(), grouped);
    }

    #[test]
    fn duplicate_and_nudge_keep_independent_positions_through_history() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let source = document
            .add_shape(Shape::Rectangle, -Vec2::ONE, Vec2::ONE, Color::TEAL, true)
            .unwrap()
            .unwrap();
        let copy = document.duplicate(&source).unwrap();
        assert_ne!(source.node_id(), copy.node_id());
        assert_eq!(source.state().unwrap().style, copy.state().unwrap().style);
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
            &[source.clone(), copy.clone()]
        );
        assert!(document.nudge(&copy, 0.1, 0.0).unwrap());

        let x = |object: &Mobject| object.state().unwrap().transform.translation.x;
        assert_eq!((x(&source), x(&copy)), (0.0, 0.1));
        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Move));
        assert_eq!(x(&copy), 0.0);
        assert_eq!(
            document.step_history(Undo).unwrap(),
            Some(EditKind::Duplicate)
        );
        assert!(document.drawing_object(copy.node_id()).is_none());
        assert_eq!(
            document.step_history(Redo).unwrap(),
            Some(EditKind::Duplicate)
        );
        assert_eq!(document.step_history(Redo).unwrap(), Some(EditKind::Move));
        assert_eq!(document.drawing_object(copy.node_id()), Some(copy.clone()));
        assert_eq!((x(&source), x(&copy)), (0.0, 0.1));

        let bytes = document.project_bytes().unwrap();
        let reopened = Document::open_project(&bytes)
            .unwrap()
            .canvas_objects()
            .unwrap();
        assert_eq!((x(&reopened[0]), x(&reopened[1])), (0.0, 0.1));
    }

    #[test]
    fn attached_arrow_is_one_edit_and_reopens_with_independent_endpoints() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let mut shape = |x: f32| {
            document
                .add_shape(
                    Shape::Rectangle,
                    Vec2::new(x - 1.0, -0.5),
                    Vec2::new(x + 1.0, 0.5),
                    Color::BLUE,
                    false,
                )
                .unwrap()
                .unwrap()
        };
        let start = shape(-2.0);
        let end = shape(2.0);
        let before = document.project_bytes().unwrap();
        assert!(document
            .add_connector((&start, Vec2::ZERO), (&start, Vec2::ZERO))
            .is_err());
        assert_eq!(document.project_bytes().unwrap(), before);
        document
            .add_connector((&start, Vec2::new(1.0, 0.0)), (&end, Vec2::new(-1.0, 0.0)))
            .unwrap();
        let attached = document.project_bytes().unwrap();
        assert_ne!(attached, before);
        assert_eq!(
            document.step_history(Undo).unwrap(),
            Some(EditKind::AddConnector)
        );
        assert_eq!(document.project_bytes().unwrap(), before);
        assert_eq!(
            document.step_history(Redo).unwrap(),
            Some(EditKind::AddConnector)
        );
        let mut reopened = Document::open_project(&attached).unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), attached);

        let scene = reopened.execution.scene();
        let root = scene.root_member_ids().unwrap();
        assert_eq!(root.len(), 3);
        let line = {
            let store = scene.integration_store().borrow();
            let graph = store.semantic_graph_declaration(root[2]).unwrap().unwrap();
            let (_, binding) = graph.edges().next().unwrap();
            binding.line()
        };
        let line = reopened.drawing_object(line).unwrap();
        let target = reopened.drawing_object(root[1]).unwrap();
        assert_eq!(
            reopened.connection_anchors(&line).unwrap().points,
            [(1.0, 0.0), (-1.0, 0.0)]
        );
        reopened.nudge(&target, 0.0, 1.0).unwrap();
        let end = reopened
            .execution
            .scene()
            .effective_line_endpoints(&line)
            .unwrap()
            .end;
        assert!(end.1 > 0.8);
    }

    #[test]
    fn connected_card_drag_keeps_the_arrow_attached_in_history_and_preview() {
        use noon::ConnectionKind;
        use noon_core::NativePointerInputKind::{Move, Press, Release};
        use noon_core::{
            NativeInputModifiers, NativePointerId, NativePointerInput, NativePointerPosition,
            RateFunction,
        };

        let mut document = Document::new().unwrap();
        let scene = document.execution.scene_mut();
        let start = scene.rectangle(2.0, 1.25).unwrap();
        let end = scene.rectangle(2.0, 1.25).unwrap();
        scene.set_fill(&start, Color::BLUE, 1.0).unwrap();
        scene.set_fill(&end, Color::TEAL, 1.0).unwrap();
        scene.set_translation(&start, -3.0, 0.0).unwrap();
        scene.set_translation(&end, 3.0, 0.0).unwrap();
        let connection = scene
            .connect(&start, &end, (1.0, 0.0), (-1.0, 0.0), ConnectionKind::Arrow)
            .unwrap();
        scene.place_root_member((&connection).into(), None).unwrap();
        let bytes = document.project_bytes().unwrap();
        let mut document = Document::open_project(&bytes).unwrap();
        document.refresh_drag_targets().unwrap();
        let (end, shaft) = {
            let scene = document.execution.scene();
            let root = scene.root_member_ids().unwrap()[0];
            let store = scene.integration_store().borrow();
            let graph = store.semantic_graph_declaration(root).unwrap().unwrap();
            let (_, edge) = graph.edges().next().unwrap();
            let members = store.semantic_family_members_checked(root).unwrap();
            assert!(!is_canvas_editable(&store, edge.line()));
            (
                document.drawing_object(members[2]).unwrap(),
                document.drawing_object(edge.line()).unwrap(),
            )
        };
        assert!(!document.is_root_object(&end));
        let cards = document.canvas_objects().unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[1], end);
        let arrow_y = |document: &Document| {
            document
                .execution
                .scene()
                .effective_line_endpoints(&shaft)
                .unwrap()
                .end
                .1
        };
        assert_eq!(arrow_y(&document), 0.0);
        document
            .execution
            .session_mut()
            .configure_native_pointer_input(
                NativePointerId {
                    source: 1,
                    pointer: 1,
                },
                1,
            )
            .unwrap();
        let position =
            |y| NativePointerPosition::new(Vec2::new(3.0, y), Vec2::new(30.0, 30.0)).unwrap();
        let submit = |document: &mut Document, sequence, kind| {
            let token = document
                .execution
                .session()
                .native_pointer_input_token()
                .unwrap();
            let input = NativePointerInput::new(
                sequence,
                token.pointer(),
                token.context(),
                NativeInputModifiers::default(),
                kind,
            );
            document
                .execution
                .submit_translation_drag_input(&token, input)
                .unwrap()
                .undo
        };
        submit(
            &mut document,
            1,
            Press {
                position: position(0.0),
                button: 0,
            },
        );
        assert!(document.execution.session().translation_drag_active());
        submit(&mut document, 2, Move(position(1.5)));
        assert!(arrow_y(&document) > 1.3);
        let undo = submit(
            &mut document,
            3,
            Release {
                position: position(1.5),
                button: 0,
            },
        )
        .unwrap();
        let receipt = undo.into_scene_edit(document.execution.scene()).unwrap();
        assert!(document.record_edit(EditKind::Move, receipt));
        let moved = arrow_y(&document);
        assert!(moved > 1.3);
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::Move)
        );
        assert_eq!(arrow_y(&document), 0.0);
        assert_eq!(document.drawing_object(end.node_id()), Some(end.clone()));
        assert_eq!(
            document.step_history(HistoryDirection::Redo).unwrap(),
            Some(EditKind::Move)
        );
        assert_eq!(arrow_y(&document), moved);
        document
            .add_animation(
                &end,
                PlanarAnimation::Move {
                    from: (3.0, 1.5),
                    to: (3.0, 2.5),
                },
                TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            )
            .unwrap();
        document.execution.begin_drawing_preview().unwrap();
        document.execution.seek_authoring_preview(1.0).unwrap();
        assert!(arrow_y(&document) > moved + 0.8);
        document.execution.seek_authoring_preview(0.0).unwrap();
        assert_eq!(arrow_y(&document), moved);
        document.execution.show_authoring_layout().unwrap();
        assert_eq!(arrow_y(&document), moved);
    }

    #[test]
    fn reorder_crosses_a_family_and_keeps_the_selected_objects_track() {
        let mut document = Document::new().unwrap();
        let object = document
            .add_shape(
                Shape::Rectangle,
                Vec2::ZERO,
                Vec2::new(2.0, 1.0),
                Color::BLUE,
                false,
            )
            .unwrap()
            .unwrap();
        let scene = document.execution.scene_mut();
        let child = scene.circle(0.5).unwrap();
        let group = scene.family(&[(&child).into()]).unwrap();
        scene.place_root_member((&group).into(), None).unwrap();
        document
            .add_animation(
                &object,
                PlanarAnimation::Reveal,
                TrackTiming::new(0.0, 1.0, noon_core::RateFunction::Linear),
            )
            .unwrap();
        let track = document.execution.scene().planar_tracks(&object).unwrap()[0].node_id();
        let original = [object.node_id(), group.node_id()];
        let reversed = [group.node_id(), object.node_id()];
        let root_order =
            |document: &Document| document.execution.scene().root_member_ids().unwrap();
        let painter_order = document.execution.session().painter_order().to_vec();
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
            &[object.clone(), child.clone()]
        );

        assert_eq!(
            document.adjacent_placements(&object),
            [None, Some(ScenePlacement::Last)]
        );
        assert!(document.reorder(&object, ScenePlacement::Last).unwrap());
        assert_eq!(root_order(&document), reversed);
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
            &[child, object.clone()]
        );
        assert_ne!(document.execution.session().painter_order(), painter_order);
        let first = ScenePlacement::Before(group.node_id());
        assert_eq!(document.adjacent_placements(&object), [Some(first), None]);
        assert!(document.reorder(&object, first).unwrap());
        assert_eq!(root_order(&document), original);
        assert_eq!(
            document.execution.scene().planar_tracks(&object).unwrap()[0].node_id(),
            track
        );
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::Reorder)
        );
        assert_eq!(root_order(&document), reversed);
        let bytes = document.project_bytes().unwrap();
        assert_eq!(
            Document::open_project(&bytes)
                .unwrap()
                .project_bytes()
                .unwrap(),
            bytes
        );
    }

    #[test]
    fn replacing_redo_branch_releases_its_detached_member_and_animation() {
        let mut document = Document::new().unwrap();
        let retained = document
            .add_shape(
                Shape::Rectangle,
                Vec2::ZERO,
                Vec2::new(2.0, 1.0),
                Color::BLUE,
                false,
            )
            .unwrap()
            .unwrap();
        let abandoned = document
            .add_shape(
                Shape::Circle,
                Vec2::ZERO,
                Vec2::new(1.0, 1.0),
                Color::BLUE,
                false,
            )
            .unwrap()
            .unwrap();
        document
            .add_animation(
                &retained,
                PlanarAnimation::Reveal,
                TrackTiming::new(0.0, 1.0, noon_core::RateFunction::Linear),
            )
            .unwrap();
        let scene = document.execution.scene();
        let abandoned_track = scene.planar_tracks(&retained).unwrap()[0].node_id();
        let store = scene.integration_store().clone();
        document.step_history(HistoryDirection::Undo).unwrap();
        document.step_history(HistoryDirection::Undo).unwrap();
        assert!(store.borrow().node(abandoned.node_id()).is_some());
        assert!(store.borrow().node(abandoned_track).is_some());

        assert!(document.set_fill(&retained, Color::TEAL).unwrap());
        assert!(store.borrow().node(abandoned.node_id()).is_none());
        assert!(store.borrow().node(abandoned_track).is_none());
        assert_eq!(document.history_kind(HistoryDirection::Redo), None);
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::Fill)
        );
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
            std::slice::from_ref(&retained)
        );
    }

    #[test]
    fn animation_preview_and_layout_preserve_the_committed_project_and_history() {
        use noon_core::RateFunction;

        let mut document = Document::new().unwrap();
        let object = document
            .add_shape(
                Shape::Rectangle,
                Vec2::new(-0.5, -0.5),
                Vec2::new(0.5, 0.5),
                Color::TEAL,
                false,
            )
            .unwrap()
            .unwrap();
        let timing = TrackTiming::new(0.0, 1.0, RateFunction::Linear);
        document
            .add_animation(
                &object,
                PlanarAnimation::Move {
                    from: (0.0, 0.0),
                    to: (3.0, 0.0),
                },
                timing,
            )
            .unwrap();
        let tracks = document.execution.scene().planar_tracks(&object).unwrap();
        assert!(document
            .edit_animation(&tracks[0], timing, Some((2.0, 0.0)))
            .unwrap());
        let stored = document.project_bytes().unwrap();
        document.mark_saved();
        let checkpoint = document.recovery_checkpoint();

        assert_eq!(
            document.execution.begin_drawing_preview().unwrap(),
            Some(1.0)
        );
        for (time, expected) in [(1.0, 2.0), (0.0, 0.0), (0.5, 1.0)] {
            document.execution.seek_authoring_preview(time).unwrap();
            assert_eq!(
                document
                    .execution
                    .scene()
                    .effective(&object)
                    .unwrap()
                    .transform
                    .translation
                    .x,
                expected
            );
        }
        document.execution.show_authoring_layout().unwrap();
        assert_eq!(
            document
                .execution
                .scene()
                .effective(&object)
                .unwrap()
                .transform
                .translation
                .x,
            0.0
        );
        assert_eq!(document.project_bytes().unwrap(), stored);
        assert_eq!(document.recovery_checkpoint(), checkpoint);
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::EditAnimation)
        );
        assert_eq!(tracks[0].planar_track().unwrap().1.unwrap().x, 3.0);
        assert_eq!(
            document.step_history(HistoryDirection::Undo).unwrap(),
            Some(EditKind::Animate)
        );
        assert!(document
            .execution
            .scene()
            .planar_tracks(&object)
            .unwrap()
            .is_empty());
        assert_eq!(
            document.step_history(HistoryDirection::Redo).unwrap(),
            Some(EditKind::Animate)
        );
        assert!(document.rename(&object, "Input").unwrap());
        let renamed_tracks = document.execution.scene().planar_tracks(&object).unwrap();
        assert_eq!(renamed_tracks[0].node_id(), tracks[0].node_id());
    }

    #[test]
    fn project_reopens_hierarchy_at_a_clean_savepoint() {
        let mut document = Document::new().unwrap();
        let card = document
            .add_shape(
                Shape::Rectangle,
                Vec2::ZERO,
                Vec2::new(2.0, 1.0),
                Color::BLUE,
                true,
            )
            .unwrap()
            .unwrap();
        assert!(document.rename(&card, "Result").unwrap());
        let scene = document.execution.scene_mut();
        let child = scene
            .geometry(ManimGeometryOptions::circle(0.5).unwrap())
            .unwrap();
        let group = scene.family(&[(&child).into()]).unwrap();
        scene.place_root_member((&group).into(), None).unwrap();
        scene.rename((&group).into(), Some("Legend")).unwrap();

        assert!(document.is_dirty());
        let project = document.project_bytes().unwrap();
        document.mark_saved();
        assert!(!document.is_dirty());
        document.set_fill(&card, Color::TEAL).unwrap();
        assert!(document.is_dirty());
        document.step_history(HistoryDirection::Undo).unwrap();
        assert!(!document.is_dirty());
        document.step_history(HistoryDirection::Redo).unwrap();
        document.mark_saved();
        document.step_history(HistoryDirection::Undo).unwrap();
        document.set_fill(&card, Color::RED).unwrap();
        assert!(
            document.is_dirty(),
            "another edit at the same history position is a different savepoint"
        );

        let mut reopened = Document::open_project(&project).unwrap();
        reopened.refresh_drag_targets().unwrap();
        assert_eq!(reopened.project_bytes().unwrap(), project);
        let objects = reopened.canvas_objects().unwrap();
        assert_eq!(objects.len(), 2);
        assert!(reopened.is_root_object(&objects[0]));
        assert!(!reopened.is_root_object(&objects[1]));
        assert_eq!(
            reopened
                .execution
                .scene()
                .authored_name((&objects[0]).into())
                .unwrap()
                .as_deref(),
            Some("Result")
        );
        assert!(!reopened.has_history());
        assert!(!reopened.is_dirty());
        assert!(matches!(
            Document::open_project(br#"{"version":99}"#),
            Err(SceneFileError::Version(99))
        ));
    }

    #[test]
    fn generated_source_follows_the_canonical_rectangle() {
        let mut document = Document::new().unwrap();
        assert!(document
            .add_shape(Shape::Rectangle, Vec2::ZERO, Vec2::ZERO, Color::BLUE, true)
            .unwrap()
            .is_none());
        let rectangle = document
            .add_shape(
                Shape::Rectangle,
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
        let scene = document.execution.scene();
        let source = scene.to_authoring_python().unwrap();
        assert!(source.contains("Rectangle(width=3, height=2"));
        assert!(source.contains("position=(2, 1)"));
        assert!(source.contains("stroke=SketchStroke("));
        assert!(source.contains("roughness=1.2, seed=17)"));
        assert!(source.contains("self.add(object_1)"));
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
        assert!(!document
            .execution
            .scene()
            .to_authoring_python()
            .unwrap()
            .contains("self.add"));
    }

    #[test]
    fn history_reverses_consecutive_engine_receipts_in_both_directions() {
        use HistoryDirection::{Redo, Undo};

        let mut document = Document::new().unwrap();
        let rectangle = document
            .add_shape(
                Shape::Rectangle,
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
        assert!(document.canvas_objects().unwrap().is_empty());

        assert_eq!(document.step_history(Undo).unwrap(), Some(EditKind::Delete));
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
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
        assert_eq!(
            document.step_history(Undo).unwrap(),
            Some(EditKind::Create(Shape::Rectangle))
        );
        assert!(document.canvas_objects().unwrap().is_empty());
        assert_eq!(document.step_history(Undo).unwrap(), None);

        assert_eq!(
            document.step_history(Redo).unwrap(),
            Some(EditKind::Create(Shape::Rectangle))
        );
        assert_eq!(
            document.canvas_objects().unwrap().as_ref(),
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
