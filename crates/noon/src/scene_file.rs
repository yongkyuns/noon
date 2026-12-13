//! Portable exchange of the finite authored drawing profile.

use crate::{
    AuthoringError, AuthoringPreviewError, Color, ConnectionKind, DeclaredAnimation, Mobject,
    MobjectFamily, MobjectTarget, PathCommand, Scene, SceneExecution, SceneExecutionError,
    SemanticPaint, SemanticStyle, StoredGeometry, StrokeJoin, Vec2, VectorPath,
};
use noon_core::{
    GeometryResource, SemanticAnimationIntent, SemanticAnimationState, SemanticMutationTransaction,
    SemanticNodeId, SemanticObjectRole, SemanticObjectTrackProperty, SemanticObjectTrackValues,
    SemanticStore, SemanticTransform2_5D, TrackTiming,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write,
};

const VERSION: u32 = 1;

#[derive(Debug)]
#[non_exhaustive]
pub enum SceneFileError {
    Format(serde_json::Error),
    Version(u32),
    Unsupported(&'static str),
    MissingGeometry,
    MissingText,
    #[cfg(any(feature = "native-text", feature = "typst"))]
    Text(crate::TextAuthoringError),
    Authoring(AuthoringError),
    Connection(crate::GraphAuthoringError),
    Execution(SceneExecutionError),
    Preview(AuthoringPreviewError),
}

impl std::fmt::Display for SceneFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(error) => error.fmt(f),
            Self::Version(version) => write!(f, "unsupported scene file version {version}"),
            Self::Unsupported(reason) => f.write_str(reason),
            Self::MissingGeometry => f.write_str("the authored path resource is missing"),
            Self::MissingText => f.write_str("the authored text resource is missing"),
            #[cfg(any(feature = "native-text", feature = "typst"))]
            Self::Text(error) => error.fmt(f),
            Self::Authoring(error) => error.fmt(f),
            Self::Connection(error) => error.fmt(f),
            Self::Execution(error) => error.fmt(f),
            Self::Preview(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SceneFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Format(error) => Some(error),
            Self::Authoring(error) => Some(error),
            Self::Connection(error) => Some(error),
            #[cfg(any(feature = "native-text", feature = "typst"))]
            Self::Text(error) => Some(error),
            Self::Execution(error) => Some(error),
            Self::Preview(error) => Some(error),
            _ => None,
        }
    }
}

impl From<AuthoringError> for SceneFileError {
    fn from(error: AuthoringError) -> Self {
        Self::Authoring(error)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneFile {
    version: u32,
    objects: Vec<FileObject>,
    roots: Vec<FileMember>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tracks: Vec<FileTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sections: Vec<crate::SceneSection>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum FileMember {
    Object(usize),
    Group {
        members: Vec<FileMember>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Connection {
        endpoints: [usize; 2],
        anchors: [(f64, f64); 2],
        arrow: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<Color>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reference_endpoints: bool,
        #[serde(skip)]
        pending_endpoints: Option<[SemanticNodeId; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

enum RestoredMember<'a> {
    Object(&'a Mobject),
    Group(MobjectFamily),
}

impl RestoredMember<'_> {
    fn target(&self) -> MobjectTarget<'_> {
        match self {
            Self::Object(object) => (*object).into(),
            Self::Group(family) => family.into(),
        }
    }
}

impl FileMember {
    fn restore<'a>(
        self,
        scene: &mut Scene,
        objects: &'a [Mobject],
        used: &mut BTreeSet<usize>,
    ) -> Result<RestoredMember<'a>, SceneFileError> {
        match self {
            Self::Object(key) => take_object(objects, used, key).map(RestoredMember::Object),
            Self::Group { members, name } => {
                let objects = members
                    .into_iter()
                    .map(|member| member.restore(scene, objects, used))
                    .collect::<Result<Vec<_>, _>>()?;
                let targets = objects
                    .iter()
                    .map(RestoredMember::target)
                    .collect::<Vec<_>>();
                let family = scene.family(&targets)?;
                restore_family_name(scene, &family, name)?;
                Ok(RestoredMember::Group(family))
            }
            Self::Connection {
                endpoints: [start, end],
                anchors: [a, b],
                arrow,
                color,
                reference_endpoints,
                name,
                ..
            } => {
                let style = crate::ConnectionStyle {
                    kind: if arrow {
                        ConnectionKind::Arrow
                    } else {
                        ConnectionKind::Line
                    },
                    color: color.unwrap_or(Color::WHITE),
                };
                let family = if reference_endpoints {
                    scene.connect_referenced(
                        object_at(objects, start)?,
                        object_at(objects, end)?,
                        a,
                        b,
                        style,
                    )
                } else {
                    let start = take_object(objects, used, start)?;
                    let end = take_object(objects, used, end)?;
                    scene.connect(start, end, a, b, style)
                }
                .map_err(SceneFileError::Connection)?;
                restore_family_name(scene, &family, name)?;
                Ok(RestoredMember::Group(family))
            }
        }
    }

    fn visit_referenced_endpoints(&self, visit: &mut impl FnMut([usize; 2])) {
        match self {
            Self::Group { members, .. } => {
                for member in members {
                    member.visit_referenced_endpoints(visit);
                }
            }
            Self::Connection {
                endpoints,
                reference_endpoints: true,
                ..
            } => visit(*endpoints),
            _ => {}
        }
    }

    fn resolve_referenced_endpoints(
        &mut self,
        indices: &HashMap<SemanticNodeId, usize>,
    ) -> Result<(), SceneFileError> {
        match self {
            Self::Group { members, .. } => {
                for member in members {
                    member.resolve_referenced_endpoints(indices)?;
                }
            }
            Self::Connection {
                endpoints,
                pending_endpoints,
                ..
            } => {
                let Some([start, end]) = pending_endpoints.take() else {
                    return Ok(());
                };
                let key = |node| {
                    indices
                        .get(&node)
                        .copied()
                        .ok_or(SceneFileError::Unsupported(
                            "both referenced connection endpoints must belong to the drawing",
                        ))
                };
                *endpoints = [key(start)?, key(end)?];
            }
            _ => {}
        }
        Ok(())
    }

    fn write_python(&self, source: &mut String, group: &mut usize) -> String {
        match self {
            Self::Object(index) => format!("object_{}", index + 1),
            Self::Group { members, name } => {
                let args = members
                    .iter()
                    .map(|member| member.write_python(source, group))
                    .collect::<Vec<_>>()
                    .join(", ");
                *group += 1;
                if let Some(name) = name {
                    writeln!(source, "        # {name:?}").expect("writing to a string");
                }
                let name = format!("group_{group}");
                writeln!(source, "        {name} = Group({args})").expect("writing to a string");
                name
            }
            Self::Connection {
                endpoints: [start, end],
                anchors: [a, b],
                arrow,
                color,
                reference_endpoints,
                name,
                ..
            } => {
                *group += 1;
                if let Some(name) = name {
                    writeln!(source, "        # {name:?}").expect("writing to a string");
                }
                let name = format!("connection_{group}");
                let kind = if *arrow { "arrow" } else { "line" };
                let ownership = if *reference_endpoints {
                    ", reference_endpoints=True"
                } else {
                    ""
                };
                let ink = color.map_or_else(String::new, |color| {
                    format!(
                        ", color=Color({}, {}, {}, {})",
                        color.red, color.green, color.blue, color.alpha
                    )
                });
                let (ax, ay) = a;
                let (bx, by) = b;
                writeln!(source, "        {name} = self.connect(object_{}, object_{}, start_anchor=({ax}, {ay}), end_anchor=({bx}, {by}), kind={kind:?}{ownership}{ink})",
                    start + 1, end + 1,
                ).expect("writing to a string");
                name
            }
        }
    }
}

fn take_object<'a>(
    objects: &'a [Mobject],
    used: &mut BTreeSet<usize>,
    key: usize,
) -> Result<&'a Mobject, SceneFileError> {
    if !used.insert(key) {
        return Err(SceneFileError::Unsupported(
            "object aliases are outside the file profile",
        ));
    }
    object_at(objects, key)
}

fn object_at(objects: &[Mobject], key: usize) -> Result<&Mobject, SceneFileError> {
    objects.get(key).ok_or(SceneFileError::Unsupported(
        "object key is absent from the file",
    ))
}

fn restore_family_name(
    scene: &mut Scene,
    family: &MobjectFamily,
    name: Option<String>,
) -> Result<(), SceneFileError> {
    if let Some(name) = name {
        let mut tx = SemanticMutationTransaction::new();
        tx.set_authored_name(family.node_id(), Some(name.into()));
        scene.apply_semantic_transaction(tx)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileObject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    content: FileContent,
    transform: SemanticTransform2_5D,
    style: SemanticStyle,
    z_index: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case", deny_unknown_fields)]
enum FileContent {
    Rectangle {
        size: Vec2,
    },
    Circle {
        radius: f32,
    },
    Line {
        start: Vec2,
        end: Vec2,
    },
    Path {
        path: VectorPath,
    },
    Text {
        source: String,
        input: noon_core::SemanticPlainText,
    },
    Typst {
        source: String,
        math: bool,
        font_size: f32,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileTrack {
    object: usize,
    timing: TrackTiming,
    action: FileAction,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FileAction {
    Reveal,
    Move { from: (f64, f64), to: (f64, f64) },
}

impl Scene {
    /// Encode the current authored drawing as a versioned file. Running frame
    /// state and history are outside the file format.
    pub fn encode_authoring_file(&self) -> Result<Vec<u8>, SceneFileError> {
        serde_json::to_vec_pretty(&SceneFile::capture(self)?).map_err(SceneFileError::Format)
    }

    /// Prepare a new scene and its execution before replacing the caller's scene.
    /// The caller keeps the old owner on error.
    pub fn decode_authoring_file(bytes: &[u8]) -> Result<SceneExecution, SceneFileError> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }

        let Version { version } = serde_json::from_slice(bytes).map_err(SceneFileError::Format)?;
        if version != VERSION {
            return Err(SceneFileError::Version(version));
        }
        let file: SceneFile = serde_json::from_slice(bytes).map_err(SceneFileError::Format)?;
        let mut scene = Self::new();
        let objects = file
            .objects
            .into_iter()
            .map(|object| object.construct(&mut scene))
            .collect::<Result<Vec<_>, _>>()?;
        let mut used = BTreeSet::new();
        let roots = file
            .roots
            .into_iter()
            .map(|member| member.restore(&mut scene, &objects, &mut used))
            .collect::<Result<Vec<_>, _>>()?;
        if used.len() != objects.len() {
            return Err(SceneFileError::Unsupported(
                "the file declares objects without membership",
            ));
        }
        let targets = roots.iter().map(RestoredMember::target).collect::<Vec<_>>();
        scene.add_many(&targets)?;
        for track in file.tracks {
            track.declare(&mut scene, &objects)?;
        }
        if file
            .sections
            .windows(2)
            .any(|pair| pair[0].time > pair[1].time)
        {
            return Err(SceneFileError::Unsupported(
                "drawing sections must be ordered by time",
            ));
        }
        for section in file.sections {
            scene
                .mark_section(section.name, section.section_type, section.time)
                .map_err(SceneFileError::Unsupported)?;
        }
        let mut execution = scene.into_execution().map_err(SceneFileError::Execution)?;
        if execution
            .begin_drawing_preview()
            .map_err(SceneFileError::Preview)?
            .is_some()
        {
            execution
                .show_authoring_layout()
                .map_err(SceneFileError::Preview)?;
        }
        Ok(execution)
    }

    /// Generate an ordinary Noon Python Scene from authored drawing content.
    pub fn to_authoring_python(&self) -> Result<String, SceneFileError> {
        let file = SceneFile::capture(self)?;
        let mut source = String::from(
            "from noon import Circle, Color, Create, Group, Line, MathTypst, Path, Rectangle, Scene, SketchStroke, Text, Typst, VectorPath, rate_functions\n\n\nclass Drawing(Scene):\n    def construct(self):\n",
        );
        for section in &file.sections {
            let name = python_literal(&section.name);
            let kind = match section.section_type {
                crate::SectionType::Normal => "",
                crate::SectionType::Skip => ", type=\"skip\"",
            };
            writeln!(
                source,
                "        self.next_section({name}{kind}, at={})",
                section.time
            )
            .expect("writing to a string");
        }
        if !file.sections.is_empty() {
            source.push('\n');
        }
        // Exact Move holds its first source pose before its scheduled interval.
        let move_starts: HashMap<_, _> = file
            .tracks
            .iter()
            .filter_map(|track| match track.action {
                FileAction::Move { from, .. } => Some((track.object, from)),
                FileAction::Reveal => None,
            })
            .collect();
        for (index, object) in file.objects.iter().enumerate() {
            let mut pose = object.transform;
            if let Some(&(x, y)) = move_starts.get(&index) {
                pose.translation.x = x;
                pose.translation.y = y;
            }
            object.write_python(index + 1, pose, &mut source)?;
        }
        file.write_python_timeline(&mut source)?;
        Ok(source)
    }
}

fn python_animation_options(timing: TrackTiming) -> String {
    let rate = timing.easing.semantic_id();
    format!(
        "run_time={}, rate_func=rate_functions.{rate}",
        timing.duration
    )
}

impl SceneFile {
    fn write_python_timeline(&self, source: &mut String) -> Result<(), SceneFileError> {
        let mut tracks: Vec<_> = self.tracks.iter().collect();
        tracks.sort_by(|left, right| left.timing.start_time.total_cmp(&right.timing.start_time));
        let delayed_reveals: Vec<_> = tracks
            .iter()
            .filter_map(|track| {
                (track.timing.start_time > 0.0 && matches!(track.action, FileAction::Reveal))
                    .then_some(track.object)
            })
            .collect();
        let Some(initial_roots) = self.roots.len().checked_sub(delayed_reveals.len()) else {
            return Err(SceneFileError::Unsupported(
                "delayed Python Reveal requires a trailing direct root",
            ));
        };
        if !self.roots[initial_roots..]
            .iter()
            .zip(&delayed_reveals)
            .all(|(root, key)| matches!(root, FileMember::Object(index) if index == key))
        {
            return Err(SceneFileError::Unsupported(
                "delayed Python Reveal requires direct roots in authored painter order",
            ));
        }
        let roots = &self.roots[..initial_roots];
        let mut has_references = false;
        let mut delayed_endpoint = false;
        for root in roots {
            root.visit_referenced_endpoints(&mut |keys| {
                has_references = true;
                delayed_endpoint |= keys.iter().any(|key| delayed_reveals.contains(key));
            });
        }
        if delayed_endpoint {
            return Err(SceneFileError::Unsupported(
                "Python source requires referenced connection endpoints to be mounted from the start",
            ));
        }
        let mut group = 0;
        if has_references {
            // A connector can precede an endpoint in painter order. Mount the
            // initial roots together so every dependency resolves in one edit.
            let names: Vec<_> = roots
                .iter()
                .map(|member| member.write_python(source, &mut group))
                .collect();
            writeln!(source, "        self.add({})", names.join(", "))
                .expect("writing to a string");
        } else {
            for member in roots {
                let name = member.write_python(source, &mut group);
                writeln!(source, "        self.add({name})").expect("writing to a string");
            }
        }
        if tracks.is_empty() {
            source.push_str("        self.wait(1)\n");
            return Ok(());
        }

        let reveal_times: HashMap<_, _> = tracks
            .iter()
            .filter_map(|track| {
                matches!(track.action, FileAction::Reveal)
                    .then_some((track.object, track.timing.start_time))
            })
            .collect();
        let mut cursor = 0.0;
        for batch in tracks.chunk_by(|a, b| a.timing.start_time == b.timing.start_time) {
            let timing = batch[0].timing;
            let start_time = timing.start_time;
            if start_time < cursor {
                return Err(SceneFileError::Unsupported(
                    "Python source requires nonoverlapping batches of actions with a shared start time",
                ));
            }
            if start_time > cursor {
                writeln!(source, "        self.wait({})", start_time - cursor)
                    .expect("writing to a string");
            }
            let shared_options = batch.iter().all(|track| track.timing == timing);
            let mut actions = Vec::with_capacity(batch.len());
            let mut duration = timing.duration;
            for track in batch {
                let name = format!("object_{}", track.object + 1);
                let options = if shared_options {
                    String::new()
                } else {
                    python_animation_options(track.timing)
                };
                let action = match track.action {
                    FileAction::Reveal if shared_options => format!("Create({name})"),
                    FileAction::Reveal => format!("Create({name}, {options})"),
                    FileAction::Move { from, to } => {
                        if reveal_times
                            .get(&track.object)
                            .is_some_and(|time| *time > start_time)
                        {
                            return Err(SceneFileError::Unsupported(
                                "Python Move source requires the target to be introduced by its start time",
                            ));
                        }
                        let animate = if shared_options {
                            format!("{name}.animate")
                        } else {
                            format!("{name}.animate({options})")
                        };
                        format!("{animate}.shift(({}, {}, 0))", to.0 - from.0, to.1 - from.1)
                    }
                };
                actions.push(action);
                duration = duration.max(track.timing.duration);
            }
            if shared_options {
                actions.push(python_animation_options(timing));
            }
            writeln!(source, "        self.play({})", actions.join(", "))
                .expect("writing to a string");
            cursor = start_time + duration;
        }
        Ok(())
    }

    fn capture(scene: &Scene) -> Result<Self, SceneFileError> {
        let store = scene.integration_store().borrow();
        let root = store.node(scene.root()).expect("scene owns its root");
        if scene.time() != 0.0
            || scene.running_execution().is_some_and(|session| {
                !session.authoring_preview_active()
                    && session.finite_timeline_end_time() != Some(0.0)
            })
            || root.has_scoped_audio_clips()
            || !root.scoped_signals().is_empty()
            || !root.effect_ids().is_empty()
            || !root.foreground_members().is_empty()
            || !root.host_updaters().is_empty()
        {
            return Err(SceneFileError::Unsupported(
                "the drawing file profile requires ordinary painter order and no external timeline owners",
            ));
        }
        let mut objects = Vec::with_capacity(root.member_count());
        let mut object_indices = HashMap::with_capacity(root.member_count());
        let mut roots = root
            .members_iter()
            .map(|id| capture_member(&store, id, scene.root(), &mut objects, &mut object_indices))
            .collect::<Result<Vec<_>, _>>()?;
        for root in &mut roots {
            root.resolve_referenced_endpoints(&object_indices)?;
        }
        let mut tracks = Vec::new();
        let mut channels = BTreeSet::new();
        for (_, state) in store.animation_declarations() {
            if !state.in_drawing()
                || state.intent().target().is_some_and(|target| {
                    !object_indices.contains_key(&target)
                        && !crate::scene_edit::drawing_contains_member(&store, scene.root(), target)
                })
            {
                continue;
            }
            let track = FileTrack::capture(state, &object_indices)?;
            if !channels.insert((track.object, matches!(track.action, FileAction::Reveal))) {
                return Err(SceneFileError::Unsupported(
                    "a drawing has more than one driver per object channel",
                ));
            }
            tracks.push(track);
        }
        Ok(Self {
            version: VERSION,
            objects,
            roots,
            tracks,
            sections: scene.sections().to_vec(),
        })
    }
}

fn capture_member(
    store: &SemanticStore,
    id: SemanticNodeId,
    parent: SemanticNodeId,
    objects: &mut Vec<FileObject>,
    indices: &mut HashMap<SemanticNodeId, usize>,
) -> Result<FileMember, SceneFileError> {
    let node = store.node(id).expect("validated family member");
    if node.parents() != [parent]
        || node.updating_suspended()
        || !node.scoped_signals().is_empty()
        || node.has_scoped_audio_clips()
        || !node.effect_ids().is_empty()
        || !node.host_updaters().is_empty()
        || !node.foreground_members().is_empty()
    {
        return Err(SceneFileError::Unsupported(
            "the drawing profile supports ordinary unaliased groups without derived content",
        ));
    }
    let Some(state) = node.semantic_object_state() else {
        if !ordinary_family_style(node) {
            return Err(SceneFileError::Unsupported(
                "the drawing profile requires ordinary group style",
            ));
        }
        if let Some(graph) = node.graph_declaration() {
            let unsupported = SceneFileError::Unsupported(
                "the drawing file profile supports a single default anchored line or arrow per connection",
            );
            let mut edges = graph.edges();
            let (edge, binding) = edges.next().ok_or(unsupported)?;
            let anchors = binding
                .anchors()
                .ok_or(SceneFileError::Unsupported(
                    "portable connections require authored local anchors",
                ))?
                .points();
            let (Some(start), Some(end)) =
                (graph.vertex_node(edge.start), graph.vertex_node(edge.end))
            else {
                return Err(SceneFileError::Unsupported("connection endpoint is absent"));
            };
            let edge_family = store
                .node(binding.family())
                .ok_or(SceneFileError::Unsupported(
                    "connection backing family is absent",
                ))?;
            let reference_endpoints = graph.has_external_vertices();
            let members = [binding.family(), start, end];
            let expected = if reference_endpoints {
                &members[..1]
            } else {
                &members[..]
            };
            if edges.next().is_some()
                || graph.vertices().count() != 2
                || !node.members_iter().eq(expected.iter().copied())
                || !ordinary_family_style(edge_family)
                || edge_family.parents() != [id]
                || edge_family.graph_declaration().is_some()
                || !edge_family.effect_ids().is_empty()
                || !edge_family.host_updaters().is_empty()
                || !edge_family.foreground_members().is_empty()
                || !edge_family.scoped_signals().is_empty()
                || edge_family.has_scoped_audio_clips()
                || edge_family.updating_suspended()
                || store.authored_name(binding.family()).is_some()
            {
                return Err(SceneFileError::Unsupported(
                    "unsupported connection structure",
                ));
            }
            let style = crate::graph_authoring::portable_anchored_edge(store, binding).ok_or(
                SceneFileError::Unsupported(
                    "the drawing file profile supports connectors with their original geometry and a solid color",
                ),
            )?;
            let mut endpoints = [0; 2];
            if !reference_endpoints {
                for (key, node) in endpoints.iter_mut().zip([start, end]) {
                    let FileMember::Object(index) =
                        capture_member(store, node, id, objects, indices)?
                    else {
                        return Err(SceneFileError::Unsupported(
                            "a connection endpoint must be a shape",
                        ));
                    };
                    *key = index;
                }
            }
            return Ok(FileMember::Connection {
                endpoints,
                anchors,
                arrow: style.kind == ConnectionKind::Arrow,
                color: (style.color != Color::WHITE).then_some(style.color),
                reference_endpoints,
                pending_endpoints: reference_endpoints.then_some([start, end]),
                name: store.authored_name(id).map(ToString::to_string),
            });
        }
        let members = node
            .members_iter()
            .map(|member| capture_member(store, member, id, objects, indices))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(FileMember::Group {
            members,
            name: store.authored_name(id).map(ToString::to_string),
        });
    };
    if state.role() != SemanticObjectRole::Ordinary
        || !state.draw_enabled()
        || state.spatial_properties().is_some()
        || state.click_action().is_some()
        || state.viewer_draggable()
        || state.sheen_direction != noon_core::SemanticSheenDirection::DEFAULT
        || !state.signal_bindings().is_empty()
        || node.member_count() != 0
    {
        return Err(SceneFileError::Unsupported(
            "the drawing file profile requires ordinary planar leaves",
        ));
    }
    let content = match state.content.geometry() {
        Some(StoredGeometry::Rectangle { size }) => FileContent::Rectangle { size },
        Some(StoredGeometry::Circle { radius }) => FileContent::Circle { radius },
        Some(StoredGeometry::Line { start, end }) => FileContent::Line { start, end },
        Some(StoredGeometry::Resource(handle)) => match store.geometry_resources().get(handle) {
            Some(GeometryResource::VectorPath(path)) => FileContent::Path {
                path: path.as_ref().clone(),
            },
            Some(GeometryResource::Mesh(_)) => {
                return Err(SceneFileError::Unsupported(
                    "the drawing file profile requires planar geometry",
                ))
            }
            None => return Err(SceneFileError::MissingGeometry),
        },
        None => {
            let input = state.authored_text().ok_or(SceneFileError::Unsupported(
                "the drawing file profile requires supported text inputs and bundled fonts",
            ))?;
            let resource = state
                .content
                .text()
                .and_then(|handle| store.text_resources().get(handle))
                .ok_or(SceneFileError::MissingText)?;
            let source = resource.source.to_string();
            match input {
                noon_core::SemanticAuthoredText::Plain(input) => FileContent::Text {
                    source,
                    input: input.clone(),
                },
                noon_core::SemanticAuthoredText::Typst { font_size } => FileContent::Typst {
                    source,
                    math: resource.kind == noon_core::TextSourceKind::MathTypst,
                    font_size: *font_size,
                },
            }
        }
    };
    let transform = state
        .transform
        .as_planar()
        .ok_or(SceneFileError::Unsupported(
            "the drawing file profile requires planar transforms",
        ))?;
    let object = FileObject {
        name: store.authored_name(id).map(ToString::to_string),
        content,
        transform,
        style: state.style.clone(),
        z_index: state.z_index(),
    };
    object.validate()?;
    let key = objects.len();
    indices.insert(id, key);
    objects.push(object);
    Ok(FileMember::Object(key))
}

fn ordinary_family_style(node: &noon_core::SemanticNode) -> bool {
    node.family_style()
        .is_some_and(|style| *style == SemanticStyle::manim_family_root(Color::WHITE))
        && node.sheen_direction() == Some(noon_core::SemanticSheenDirection::DEFAULT)
        && node
            .presentation()
            .is_some_and(|presentation| presentation.z_index == 0.0 && presentation.draw_enabled)
}

impl FileTrack {
    fn capture(
        state: &SemanticAnimationState,
        indices: &HashMap<noon_core::SemanticNodeId, usize>,
    ) -> Result<Self, SceneFileError> {
        let unsupported = || {
            SceneFileError::Unsupported(
                "the drawing file profile supports exact planar Reveal and Move tracks",
            )
        };
        let SemanticAnimationIntent::ObjectPropertyTrack {
            target,
            property,
            values,
            timing,
            time_map,
        } = state.intent()
        else {
            return Err(unsupported());
        };
        if !time_map.is_identity()
            || !crate::execution_session::authoring_preview::supported_timing(*timing)
        {
            return Err(unsupported());
        }
        let object = indices.get(target).copied().ok_or_else(unsupported)?;
        let action = match (property, values) {
            (
                SemanticObjectTrackProperty::Reveal,
                SemanticObjectTrackValues::Scalar { from, to },
            ) if *from == 0.0 && *to == 1.0 => FileAction::Reveal,
            (
                SemanticObjectTrackProperty::Position,
                SemanticObjectTrackValues::Vec3 { from, to },
            ) if from.z == 0.0 && to.z == 0.0 => FileAction::Move {
                from: from.xy(),
                to: to.xy(),
            },
            _ => return Err(unsupported()),
        };
        Ok(Self {
            object,
            timing: *timing,
            action,
        })
    }

    fn declare(
        self,
        scene: &mut Scene,
        objects: &[Mobject],
    ) -> Result<DeclaredAnimation, SceneFileError> {
        let object = objects.get(self.object).ok_or(SceneFileError::Unsupported(
            "animation target key is absent from the file",
        ))?;
        match self.action {
            FileAction::Reveal => scene.declare_reveal(object, self.timing),
            FileAction::Move { from, to } => scene.declare_move(object, from, to, self.timing),
        }
        .map_err(Into::into)
    }
}

impl FileObject {
    fn validate(&self) -> Result<(), SceneFileError> {
        let supported_paint = |paint: &Option<SemanticPaint>| {
            paint.as_ref().is_none_or(
                |paint| matches!(paint, SemanticPaint::Solid(color) if color.alpha == 1.0),
            )
        };
        let style = &self.style;
        if self.transform.translation.z != 0.0
            || self.transform.scale.z != 1.0
            || !style.is_finite()
            || !supported_paint(&style.fill)
            || !supported_paint(&style.stroke)
            || style.background_stroke != Some(SemanticPaint::Solid(Color::BLACK))
            || style.background_stroke_opacity != 1.0
            || style.background_stroke_width != 0.0
            || !style.emission.is_neutral()
            || (style.sketch_stroke.is_some() && style.stroke.is_none())
        {
            return Err(SceneFileError::Unsupported(
                "the drawing file profile requires a planar pose and solid foreground paint",
            ));
        }
        if let FileContent::Path { path } = &self.content {
            if !path.is_finite() || path.morph_target().is_some() || path.manim_points().is_some() {
                return Err(SceneFileError::Unsupported(
                    "the drawing file profile requires finite path commands",
                ));
            }
        }
        Ok(())
    }

    fn construct(self, scene: &mut Scene) -> Result<Mobject, SceneFileError> {
        self.validate()?;
        let object = match self.content {
            FileContent::Rectangle { size } => scene.rectangle(size.x.into(), size.y.into())?,
            FileContent::Circle { radius } => scene.circle(radius.into())?,
            FileContent::Line { start, end } => scene.line(
                (start.x.into(), start.y.into()),
                (end.x.into(), end.y.into()),
            )?,
            FileContent::Path { path } => scene.path(path, self.style.clone())?,
            #[cfg(feature = "native-text")]
            FileContent::Text { source, input } => scene
                .text(
                    crate::Text::new(source)
                        .with_font(input.font)
                        .with_font_size(input.font_size)
                        .with_line_spacing(input.line_spacing),
                )
                .map_err(SceneFileError::Text)?,
            #[cfg(not(feature = "native-text"))]
            FileContent::Text { .. } => {
                return Err(SceneFileError::Unsupported(
                    "the file requires native text support",
                ))
            }
            #[cfg(feature = "typst")]
            FileContent::Typst {
                source,
                math,
                font_size,
            } => if math {
                scene.math_typst(crate::MathTypst::new(source).with_font_size(font_size))
            } else {
                scene.typst(crate::Typst::new(source).with_font_size(font_size))
            }
            .map_err(SceneFileError::Text)?,
            #[cfg(not(feature = "typst"))]
            FileContent::Typst { .. } => {
                return Err(SceneFileError::Unsupported(
                    "the file requires Typst support",
                ))
            }
        };
        let mut transaction = SemanticMutationTransaction::new();
        transaction.set_object_transform(object.node_id(), self.transform.into());
        transaction.set_z_index(object.node_id(), self.z_index);
        transaction.replace_style(object.node_id(), self.style);
        if self.name.is_some() {
            transaction.set_authored_name(object.node_id(), self.name.map(Into::into));
        }
        scene.apply_semantic_transaction(transaction)?;
        Ok(object)
    }

    fn write_python(
        &self,
        index: usize,
        pose: SemanticTransform2_5D,
        out: &mut String,
    ) -> Result<(), SceneFileError> {
        if let Some(name) = &self.name {
            writeln!(out, "        # {name:?}").expect("writing to a string");
        }
        let name = format!("object_{index}");
        let shape = match &self.content {
            FileContent::Rectangle { size } => {
                format!("Rectangle(width={}, height={}", size.x, size.y)
            }
            FileContent::Circle { radius } => format!("Circle(radius={radius}"),
            FileContent::Line { start, end } => format!("Line({}, {}", point(*start), point(*end)),
            FileContent::Path { path } => {
                let mut source = String::from("VectorPath()");
                for command in path.commands() {
                    match *command {
                        PathCommand::MoveTo { to } => write!(source, ".move_to({})", point(to)),
                        PathCommand::LineTo { to } => write!(source, ".line_to({})", point(to)),
                        PathCommand::QuadraticTo { control, to } => {
                            write!(source, ".quadratic_to({}, {})", point(control), point(to))
                        }
                        PathCommand::CubicTo {
                            control1,
                            control2,
                            to,
                        } => write!(
                            source,
                            ".cubic_to({}, {}, {})",
                            point(control1),
                            point(control2),
                            point(to)
                        ),
                        PathCommand::Close => write!(source, ".close()"),
                    }
                    .expect("writing to a string");
                }
                format!("Path({source}")
            }
            FileContent::Text { source, input } => {
                return self.write_python_text(
                    out,
                    &name,
                    format_args!(
                        "Text({}, font={}, font_size={}, line_spacing={}",
                        python_literal(source),
                        python_literal(&input.font),
                        input.font_size,
                        input.line_spacing
                    ),
                    1.0 / 72.0,
                    pose,
                );
            }
            FileContent::Typst {
                source,
                math,
                font_size,
            } => {
                let constructor = if *math { "MathTypst" } else { "Typst" };
                return self.write_python_text(
                    out,
                    &name,
                    format_args!(
                        "{constructor}({}, font_size={font_size}",
                        python_literal(source)
                    ),
                    f64::from(*font_size) * (1.0 / 960.0),
                    pose,
                );
            }
        };
        let style = &self.style;
        let mut stroke = color(&style.stroke);
        if let Some(sketch) = style.sketch_stroke {
            stroke = format!(
                "SketchStroke({stroke}, roughness={}, seed={})",
                sketch.roughness(),
                sketch.seed()
            );
        }
        let join = match style.stroke_join {
            StrokeJoin::Round => "round",
            StrokeJoin::Miter => "miter",
            StrokeJoin::Bevel => "bevel",
        };
        writeln!(
            out,
            concat!(
            "        {} = {},\n",
            "            position=({}, {}), scale=({}, {}), rotation={}, z_index={},\n",
            "            fill={}, fill_opacity={},\n",
            "            stroke={}, stroke_width={}, stroke_opacity={},\n",
            "            stroke_width_mode={:?}, stroke_join={:?}, stroke_cap={:?}, opacity={},\n",
            "        )\n",
        ),
            name,
            shape,
            pose.translation.x,
            pose.translation.y,
            pose.scale.x,
            pose.scale.y,
            pose.rotation_z,
            self.z_index,
            color(&style.fill),
            style.fill_opacity,
            stroke,
            style.stroke_width * 100.0,
            style.stroke_opacity,
            if style.stroke_width_mode.is_scale_with_object() {
                "scale_with_object"
            } else {
                "screen_space"
            },
            join,
            style.stroke_cap.as_str(),
            style.object_opacity,
        )
        .expect("writing to a string");
        Ok(())
    }

    fn write_python_text(
        &self,
        out: &mut String,
        name: &str,
        constructor: std::fmt::Arguments<'_>,
        constructor_scale: f64,
        pose: SemanticTransform2_5D,
    ) -> Result<(), SceneFileError> {
        if self.style.fill.is_none()
            || self.style.fill_opacity != 1.0
            || self.style.stroke.is_some()
            || pose.scale.x != pose.scale.y
            || pose.scale.x <= 0.0
        {
            return Err(SceneFileError::Unsupported(
                "Python text requires solid fill and a positive uniform scale",
            ));
        }
        writeln!(
            out,
            "        {name} = {constructor}, color={}, opacity={})",
            color(&self.style.fill),
            self.style.object_opacity,
        )
        .expect("writing to a string");
        let scale = pose.scale.x / constructor_scale;
        if scale != 1.0 {
            writeln!(out, "        {name}.scale({scale})").expect("writing to a string");
        }
        if pose.rotation_z != 0.0 {
            writeln!(out, "        {name}.rotate({})", pose.rotation_z)
                .expect("writing to a string");
        }
        if pose.translation.x != 0.0 || pose.translation.y != 0.0 {
            writeln!(
                out,
                "        {name}.shift(({}, {}, 0))",
                pose.translation.x, pose.translation.y
            )
            .expect("writing to a string");
        }
        if self.z_index != 0.0 {
            writeln!(out, "        {name}.set_z_index({})", self.z_index)
                .expect("writing to a string");
        }
        Ok(())
    }
}

fn python_literal(value: &str) -> String {
    serde_json::to_string(value).expect("string is encodable")
}

fn point(value: Vec2) -> String {
    format!("({}, {})", value.x, value.y)
}

fn color(paint: &Option<SemanticPaint>) -> String {
    match paint {
        Some(SemanticPaint::Solid(color)) => {
            format!("Color({}, {}, {})", color.red, color.green, color.blue)
        }
        None => "None".to_owned(),
        Some(_) => unreachable!("the file profile validates paint first"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnimationOptions, ManimGeometryOptions, SemanticVec3};

    #[test]
    fn drawing_sections_round_trip_as_reversible_metadata_at_exact_times() {
        use crate::{SceneSection, SectionNavigation, SectionType};

        let mut scene = Scene::new();
        let card = scene.rectangle(1.0, 1.0).unwrap();
        scene.add(&card).unwrap();
        let marker = |name: &str, time| SceneSection {
            name: name.to_owned(),
            section_type: SectionType::Normal,
            time,
        };
        scene
            .declare_reveal(
                &card,
                TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
            )
            .unwrap();
        let mut preview = scene.into_execution().unwrap();
        preview.begin_drawing_preview().unwrap();
        preview.seek_authoring_preview(0.25).unwrap();
        let scene = preview.scene_mut();
        let context = scene.revision();
        scene
            .edit_section(None, Some(marker("Intro", 0.25)))
            .unwrap();
        scene
            .edit_section(None, Some(marker("Detail", 0.5)))
            .unwrap();
        let original = scene.encode_authoring_file().unwrap();
        let undo = scene
            .edit_section(Some(0), Some(marker("Wrap up", 0.75)))
            .unwrap()
            .unwrap();
        assert_eq!(
            scene.sections(),
            &[marker("Detail", 0.5), marker("Wrap up", 0.75)]
        );
        assert_eq!(scene.revision(), context);
        assert_eq!(scene.time(), 0.0);
        let bytes = scene.encode_authoring_file().unwrap();
        let reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);
        let next = reopened
            .scene()
            .section_target(0.5, SectionNavigation::Next)
            .unwrap()
            .unwrap();
        assert_eq!(next, (1, &marker("Wrap up", 0.75)));
        let python = reopened.scene().to_authoring_python().unwrap();
        assert!(python.contains("self.next_section(\"Detail\", at=0.5)"));
        assert!(python.contains("self.next_section(\"Wrap up\", at=0.75)"));
        assert!(python.contains("self.play(Create(object_1), run_time=1"));
        undo.reverse(scene).unwrap();
        assert_eq!(scene.encode_authoring_file().unwrap(), original);
        assert_eq!(preview.session().frame().time, 0.25);
    }

    #[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
    #[test]
    fn connected_reference_reopens_and_keeps_following_the_previewed_endpoint() {
        let mut source = crate::example_scenes::visual_authoring::preview().unwrap();
        source.seek_authoring_preview(1.5).unwrap();
        let bytes = source.scene().encode_authoring_file().unwrap();
        let mut reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);
        let connection = |scene: &Scene| {
            let root = scene.root_member_ids().unwrap()[0];
            let store = scene.integration_store();
            let store_ref = store.borrow();
            let graph = store_ref.semantic_graph_declaration(root).unwrap().unwrap();
            let (_, edge) = graph.edges().next().unwrap();
            let shaft = Mobject::from_node(store.clone(), edge.line()).unwrap();
            assert_eq!(edge.anchors().unwrap().points(), [(1.2, 0.0), (-1.2, 0.0)]);
            shaft
        };
        let shaft = connection(reopened.scene());
        let before = reopened.scene().effective_line_endpoints(&shaft).unwrap();
        assert_eq!(reopened.begin_drawing_preview().unwrap(), Some(2.0));
        reopened.seek_authoring_preview(1.5).unwrap();
        let after = reopened.scene().effective_line_endpoints(&shaft).unwrap();
        let expected = source
            .scene()
            .effective_line_endpoints(&connection(source.scene()))
            .unwrap();
        assert!((after.end.1 - expected.end.1).abs() < 1e-5);
        assert!(after.end.1 > before.end.1);
        reopened.show_authoring_layout().unwrap();
        assert_eq!(
            reopened.scene().effective_line_endpoints(&shaft).unwrap(),
            before
        );
        let python = reopened.scene().to_authoring_python().unwrap();
        assert!(python.contains("self.connect(object_1, object_2"));
        assert!(python.contains(
            "self.play(object_2.animate.shift((0, 1.5, 0)), object_4.animate.shift((0, 1.5, 0))"
        ));
        reopened
            .scene_mut()
            .set_stroke_color(&shaft, 0.0, 0.0, 1.0, 1.0)
            .unwrap();
        assert!(matches!(
            reopened.scene().encode_authoring_file(),
            Err(SceneFileError::Unsupported(_))
        ));
    }

    #[test]
    fn mounted_arrow_reopens_with_references_to_later_painter_members() {
        let mut scene = Scene::new();
        let ink = Color::from_hex(0x7D7497);
        let left = scene.rectangle(2.0, 1.0).unwrap();
        let marker = scene.circle(0.25).unwrap();
        let right = scene.rectangle(2.0, 1.0).unwrap();
        scene.set_translation(&left, -3.0, 0.0).unwrap();
        scene.set_translation(&right, 3.0, 0.0).unwrap();
        let group = scene.family(&[(&marker).into(), (&right).into()]).unwrap();
        scene.add_many(&[(&left).into(), (&group).into()]).unwrap();
        let (arrow, _) = scene
            .connect_mounted(
                &left,
                &right,
                (1.0, 0.25),
                (-1.0, -0.25),
                crate::ConnectionStyle {
                    kind: ConnectionKind::Arrow,
                    color: ink,
                },
            )
            .unwrap();
        scene
            .place_root_member((&arrow).into(), Some((&left).into()))
            .unwrap();
        scene
            .add_planar_track(
                &right,
                crate::PlanarAnimation::Move {
                    from: (3.0, 0.0),
                    to: (3.0, 2.0),
                },
                TrackTiming::new(0.5, 1.0, crate::RateFunction::Linear),
            )
            .unwrap();

        let bytes = scene.encode_authoring_file().unwrap();
        let mut file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(file["objects"].as_array().unwrap().len(), 3);
        assert_eq!(
            file["roots"][0]["connection"]["endpoints"],
            serde_json::json!([0, 2])
        );
        assert_eq!(file["roots"][0]["connection"]["reference_endpoints"], true);
        assert_eq!(
            serde_json::from_value::<Color>(file["roots"][0]["connection"]["color"].clone())
                .unwrap(),
            ink,
        );
        let mut reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);

        let store = reopened.scene().integration_store().clone();
        let roots = reopened.scene().root_member_ids().unwrap();
        let (shaft, tip) = {
            let store = store.borrow();
            let group = store.semantic_family_members_checked(roots[2]).unwrap();
            let graph = store.semantic_graph_declaration(roots[0]).unwrap().unwrap();
            assert_eq!(
                graph.vertices().map(|(_, id)| id).collect::<Vec<_>>(),
                [roots[1], group[1]]
            );
            assert_eq!(store.node(group[1]).unwrap().parents(), [roots[2]]);
            let edge = graph.edges().next().unwrap().1;
            let noon_core::SemanticGraphEdgeDependency::Arrow { end_tip, .. } = edge.dependency()
            else {
                panic!("expected an Arrow tip");
            };
            (edge.line(), end_tip)
        };
        let shaft = Mobject::from_node(store.clone(), shaft).unwrap();
        assert_eq!(reopened.begin_drawing_preview().unwrap(), Some(1.5));
        for (time, expected_y) in [(0.25, -0.25), (1.5, 1.75), (1.0, 0.75), (0.25, -0.25)] {
            reopened.seek_authoring_preview(time).unwrap();
            assert_eq!(
                reopened
                    .scene()
                    .effective_line_endpoints(&shaft)
                    .unwrap()
                    .start,
                (-2.0, 0.25)
            );
            let tip = reopened
                .session()
                .effective_semantic_object(&store.borrow(), tip)
                .unwrap();
            let Some(noon_core::GeometryRef::VectorPath(path)) = tip.render_geometry else {
                panic!("expected an Arrow tip basis");
            };
            let noon_core::PathCommand::MoveTo { to: apex } = path.commands()[0] else {
                panic!("the tip path starts at its apex");
            };
            let actual = tip.render_transform.unwrap().transform_point(apex);
            assert!(
                (actual - Vec2::new(2.0, expected_y)).length() < 1e-6,
                "time {time}: {actual:?}"
            );
        }
        let python = reopened.scene().to_authoring_python().unwrap();
        assert!(python.contains("self.connect(object_1, object_3, start_anchor=(1, 0.25), end_anchor=(-1, -0.25), kind=\"arrow\", reference_endpoints=True, color=Color("));
        assert!(python.contains("group_2 = Group(object_2, object_3)\n        self.add(connection_1, object_1, group_2)"));
        assert!(
            python.contains("self.wait(0.5)\n        self.play(object_3.animate.shift((0, 2, 0))")
        );

        file["roots"][0]["connection"]["endpoints"][1] = 99.into();
        let invalid = serde_json::to_vec(&file).unwrap();
        assert!(matches!(
            Scene::decode_authoring_file(&invalid),
            Err(SceneFileError::Unsupported(
                "object key is absent from the file"
            ))
        ));
    }

    #[test]
    fn file_round_trip_preserves_authored_order_and_recreates_resources() {
        let mut scene = Scene::new();
        let mut rectangle = ManimGeometryOptions::rectangle(2.0, 1.0).unwrap();
        rectangle.set_sketch_stroke(Color::BLUE, 0.8, 42).unwrap();
        let card = scene.geometry(rectangle).unwrap();
        let path = VectorPath::default()
            .move_to(Vec2::ZERO)
            .quadratic_to(Vec2::new(0.5, 1.0), Vec2::new(1.0, 1.0));
        let curve = scene.path(path, SemanticStyle::default()).unwrap();
        let group = scene.family(&[(&curve).into(), (&card).into()]).unwrap();
        scene.add_many(&[(&group).into()]).unwrap();
        scene
            .set_translation(&card, 0.12345678901234567, 2.0)
            .unwrap();
        scene.set_fill(&card, Color::TEAL, 0.72).unwrap();
        scene.rename((&card).into(), Some("Reply card")).unwrap();
        scene.rename((&group).into(), Some("Diagram")).unwrap();
        let mut source = scene.into_execution().unwrap();
        source.session_mut().advance_to(0.5).unwrap();
        let bytes = source.scene().encode_authoring_file().unwrap();

        let reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);
        assert_eq!(reopened.session().frame().time, 0.0);
        assert!(matches!(
            reopened.scene().authored(&card),
            Err(AuthoringError::ForeignStore)
        ));
        assert_eq!(reopened.session().frame().objects.len(), 2);
        let mut expected: Vec<_> = source
            .session()
            .frame()
            .objects
            .iter()
            .map(|row| (row.transform, row.style))
            .collect();
        let mut actual: Vec<_> = reopened
            .session()
            .frame()
            .objects
            .iter()
            .map(|row| (row.transform, row.style))
            .collect();
        expected.sort_by(|left, right| left.0.translation.x.total_cmp(&right.0.translation.x));
        actual.sort_by(|left, right| left.0.translation.x.total_cmp(&right.0.translation.x));
        assert_eq!(actual, expected);
        assert_eq!(
            source
                .scene()
                .authored(&card)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(0.12345678901234567, 2.0, 0.0)
        );

        let python = source.scene().to_authoring_python().unwrap();
        assert!(python.contains(".quadratic_to((0.5, 1), (1, 1))"));
        assert!(python.contains("seed=42"));
        assert!(python.contains("Group(object_1, object_2)"));
        assert!(python.contains(r#"# "Reply card""#));
        assert!(python.contains(r#"# "Diagram""#));
        assert_eq!(reopened.scene().to_authoring_python().unwrap(), python);
    }

    #[test]
    fn collapsed_arrow_grows_its_tip_after_reopening() {
        let mut scene = Scene::new();
        let left = scene.rectangle(1.0, 1.0).unwrap();
        let right = scene.rectangle(1.0, 1.0).unwrap();
        scene.set_translation(&right, 3.0, 0.0).unwrap();
        let arrow = scene
            .connect(&left, &right, (0.0, 0.0), (0.0, 0.0), ConnectionKind::Arrow)
            .unwrap();
        scene.add_many(&[(&arrow).into()]).unwrap();
        scene.set_translation(&right, 0.0, 0.0).unwrap();
        scene
            .declare_move(
                &right,
                (0.0, 0.0),
                (3.0, 0.0),
                TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
            )
            .unwrap();
        let bytes = scene.encode_authoring_file().unwrap();
        let mut reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);

        let (tip, movement) = {
            let scene = reopened.scene();
            let root = scene.root_member_ids().unwrap()[0];
            let store = scene.integration_store().borrow();
            let graph = store.semantic_graph_declaration(root).unwrap().unwrap();
            let (_, edge) = graph.edges().next().unwrap();
            let noon_core::SemanticGraphEdgeDependency::Arrow { end_tip, .. } = edge.dependency()
            else {
                panic!("expected the saved arrow")
            };
            let node = store.animation_declarations().next().unwrap().0;
            (
                end_tip,
                DeclaredAnimation::new(scene.integration_store().clone(), node),
            )
        };
        let tip_id = reopened.session().execution_object_id(tip).unwrap();
        let index = reopened
            .session()
            .frame()
            .objects
            .iter()
            .position(|object| object.id == tip_id)
            .unwrap();
        reopened.begin_authoring_preview(&[&movement]).unwrap();
        let scale =
            |frame: &noon_runtime::FrameState| frame.render_transforms[index].unwrap().scale.x;
        assert_eq!(scale(reopened.seek_authoring_preview(0.0).unwrap()), 0.0);
        assert!(scale(reopened.seek_authoring_preview(1.0).unwrap()) > 0.0);
        assert_eq!(scale(reopened.seek_authoring_preview(0.0).unwrap()), 0.0);
    }

    #[test]
    fn file_round_trip_preserves_edited_motion_from_active_preview() {
        use crate::RateFunction;
        let mut scene = Scene::new();
        let circle = scene.circle(1.0).unwrap();
        scene.add(&circle).unwrap();
        let timing = TrackTiming::new(0.0, 2.0, RateFunction::Linear);
        let movement = scene
            .declare_move(&circle, (0.0, 0.0), (4.0, 2.0), timing)
            .unwrap();
        scene
            .declare_reveal(&circle, TrackTiming::new(0.0, 1.0, RateFunction::Linear))
            .unwrap();
        let mut execution = scene.into_execution().unwrap();
        execution.begin_authoring_preview(&[&movement]).unwrap();
        execution.seek_authoring_preview(1.0).unwrap();
        execution
            .scene_mut()
            .edit_planar_track(
                &movement,
                TrackTiming::new(0.0, 2.0, RateFunction::EaseInSine),
                Some((6.0, 2.0)),
            )
            .unwrap();

        let bytes = execution.scene().encode_authoring_file().unwrap();
        let mut reopened = Scene::decode_authoring_file(&bytes).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);
        assert_eq!(
            reopened.session().frame().objects[0].transform.translation,
            Vec2::ZERO
        );

        let node = reopened.scene().root_member_ids().unwrap()[0];
        let circle =
            Mobject::from_node(reopened.scene().integration_store().clone(), node).unwrap();
        reopened
            .live()
            .set_translation_drag_targets([&circle])
            .unwrap();
        assert_eq!(reopened.begin_drawing_preview().unwrap(), Some(2.0));
        let halfway = reopened.seek_authoring_preview(0.5).unwrap();
        let fraction = RateFunction::EaseInSine.evaluate(0.25);
        assert_eq!(
            halfway.objects[0].transform.translation,
            Vec2::new(6.0, 2.0) * fraction
        );
        assert_eq!(halfway.reveals[0], 0.5);
        let python = reopened.scene().to_authoring_python().unwrap();
        assert!(python.contains("Create(object_1, run_time=1, rate_func=rate_functions.linear)"));
        assert!(python.contains(
            "object_1.animate(run_time=2, rate_func=rate_functions.ease_in_sine).shift((6, 2, 0))"
        ));

        reopened.show_authoring_layout().unwrap();
        let removal = reopened
            .scene_mut()
            .detach_root_member((&circle).into())
            .unwrap()
            .unwrap();
        assert_eq!(reopened.begin_drawing_preview().unwrap(), None);
        let empty = reopened.scene().encode_authoring_file().unwrap();
        let empty = Scene::decode_authoring_file(&empty).unwrap();
        assert!(empty.scene().root_member_ids().unwrap().is_empty());
        removal.reverse(reopened.scene_mut()).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), bytes);
        assert_eq!(reopened.begin_drawing_preview().unwrap(), Some(2.0));
    }

    #[test]
    fn python_uses_a_delayed_moves_absolute_start_after_layout_is_edited() {
        let mut scene = Scene::new();
        let card = scene.rectangle(2.0, 1.0).unwrap();
        scene.add(&card).unwrap();
        scene
            .add_planar_track(
                &card,
                crate::PlanarAnimation::Move {
                    from: (0.0, 0.0),
                    to: (4.0, 0.0),
                },
                TrackTiming::new(0.5, 1.0, crate::RateFunction::Linear),
            )
            .unwrap();
        scene.edit_translation(&card, -2.0, 1.0).unwrap();
        let mut execution =
            Scene::decode_authoring_file(&scene.encode_authoring_file().unwrap()).unwrap();
        execution.begin_drawing_preview().unwrap();
        for (time, expected) in [
            (0.25, Vec2::ZERO),
            (0.5, Vec2::ZERO),
            (0.75, Vec2::new(1.0, 0.0)),
            (0.25, Vec2::ZERO),
        ] {
            let frame = execution.seek_authoring_preview(time).unwrap();
            assert_eq!(
                frame.objects[0].transform.translation, expected,
                "time {time}"
            );
        }
        let python = execution.scene().to_authoring_python().unwrap();
        assert!(python.contains("position=(0, 0)"));
        assert!(
            python.contains("self.wait(0.5)\n        self.play(object_1.animate.shift((4, 0, 0))")
        );
        execution.show_authoring_layout().unwrap();
        assert_eq!(
            execution.session().frame().objects[0].transform.translation,
            Vec2::new(-2.0, 1.0)
        );
    }

    #[test]
    fn animation_history_replays_creation_and_endpoint_edit_on_one_identity() {
        let mut scene = Scene::new();
        let circle = scene.circle(1.0).unwrap();
        scene.add(&circle).unwrap();
        let mut editing = scene.into_execution().unwrap();
        let baseline = editing.scene().encode_authoring_file().unwrap();
        let timing = TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear);
        let move_action = crate::PlanarAnimation::Move {
            from: (0.0, 0.0),
            to: (2.0, 0.0),
        };
        let (movement, creation) = editing
            .scene_mut()
            .add_planar_track(&circle, move_action, timing)
            .unwrap();
        let context = editing.session().publication_context();
        assert!(matches!(
            editing
                .scene_mut()
                .add_planar_track(&circle, move_action, timing),
            Err(crate::SceneEditError::DriverConflict)
        ));
        assert_eq!(editing.session().publication_context(), context);
        let endpoint = editing
            .scene_mut()
            .edit_planar_track(&movement, timing, Some((4.0, 0.0)))
            .unwrap()
            .unwrap();
        assert!(matches!(
            creation.reverse(editing.scene_mut()),
            Err(crate::SceneEditError::Stale)
        ));

        let redo_endpoint = endpoint.reverse(editing.scene_mut()).unwrap();
        let redo_creation = creation.reverse(editing.scene_mut()).unwrap();
        assert!(editing.scene().planar_tracks(&circle).unwrap().is_empty());
        assert_eq!(editing.begin_drawing_preview().unwrap(), None);
        assert!(matches!(
            editing.begin_authoring_preview(&[&movement]),
            Err(AuthoringPreviewError::UnsupportedTrack)
        ));
        assert_eq!(editing.scene().encode_authoring_file().unwrap(), baseline);

        redo_creation.reverse(editing.scene_mut()).unwrap();
        redo_endpoint.reverse(editing.scene_mut()).unwrap();
        assert_eq!(
            editing.scene().planar_tracks(&circle).unwrap()[0].node_id(),
            movement.node_id()
        );
        assert_eq!(editing.begin_drawing_preview().unwrap(), Some(1.0));
        assert_eq!(
            editing.seek_authoring_preview(0.5).unwrap().objects[0]
                .transform
                .translation,
            Vec2::new(2.0, 0.0)
        );
        editing.show_authoring_layout().unwrap();

        let removal = editing
            .scene_mut()
            .detach_planar_track(&movement)
            .unwrap()
            .unwrap();
        assert!(removal
            .release_detached_animation(editing.scene_mut())
            .unwrap());
        assert!(matches!(
            removal.reverse(editing.scene_mut()),
            Err(crate::SceneEditError::Stale)
        ));
        assert_eq!(editing.scene().encode_authoring_file().unwrap(), baseline);
    }

    #[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
    #[test]
    fn plain_text_reopens_from_its_font_and_source_without_serializing_glyphs() {
        let mut scene = Scene::new();
        let label = scene
            .text(
                crate::Text::new("Draft")
                    .with_font_size(26.0)
                    .with_line_spacing(1.15),
            )
            .unwrap();
        scene.set_translation(&label, -2.0, 1.0).unwrap();
        scene.add(&label).unwrap();
        let mut editing = scene.into_execution().unwrap();
        editing
            .scene_mut()
            .edit_text_source(&label, "Request \n日本")
            .unwrap()
            .unwrap();
        assert_eq!(label.text_source().unwrap().as_ref(), "Request \n日本");
        let encoded = editing.scene().encode_authoring_file().unwrap();
        let reopened = Scene::decode_authoring_file(&encoded).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), encoded);
        let node = reopened.scene().root_member_ids().unwrap()[0];
        let restored =
            Mobject::from_node(reopened.scene().integration_store().clone(), node).unwrap();
        assert_eq!(restored.text_source().unwrap().as_ref(), "Request \n日本");
        let store = reopened.scene().integration_store().borrow();
        let original = store.semantic_object_state_checked(node).unwrap();
        let cloned = store.clone();
        let cloned = cloned.semantic_object_state_checked(node).unwrap();
        assert!(cloned.authored_text().is_some());
        assert_eq!(cloned.authored_text(), original.authored_text());
        assert_ne!(cloned.content.text(), original.content.text());
        assert_eq!(
            restored.layout_bounds().unwrap(),
            label.layout_bounds().unwrap()
        );
        let python = reopened.scene().to_authoring_python().unwrap();
        let literal = serde_json::to_string("Request \n日本").unwrap();
        assert!(python.contains(&format!("Text({literal}, font=")));
        assert!(python.contains("font_size=26, line_spacing=1.15"));
    }

    #[cfg(all(feature = "typst", feature = "bundled-fonts"))]
    #[test]
    fn typst_math_reopens_at_its_authored_font_size() {
        let mut scene = Scene::new();
        let formula = "sum_(i=1)^n i = n(n+1)/2";
        let math = scene
            .math_typst(crate::MathTypst::new("n^2").with_font_size(36.0))
            .unwrap();
        scene.set_translation(&math, 1.0, -1.5).unwrap();
        scene.add(&math).unwrap();
        let mut editing = scene.into_execution().unwrap();
        let revision = editing.scene().revision();
        assert!(matches!(
            editing.scene_mut().edit_text_source(&math, r#"""#),
            Err(crate::SceneEditError::Text(_))
        ));
        assert_eq!(editing.scene().revision(), revision);
        assert_eq!(math.text_source().unwrap().as_ref(), "n^2");
        let edit = editing
            .scene_mut()
            .edit_text_source(&math, formula)
            .unwrap()
            .unwrap();
        let redo = edit.reverse(editing.scene_mut()).unwrap();
        assert_eq!(math.text_source().unwrap().as_ref(), "n^2");
        redo.reverse(editing.scene_mut()).unwrap();
        assert_eq!(math.text_source().unwrap().as_ref(), formula);

        let file = editing.scene().encode_authoring_file().unwrap();
        let reopened = Scene::decode_authoring_file(&file).unwrap();
        assert_eq!(reopened.scene().encode_authoring_file().unwrap(), file);
        let node = reopened.scene().root_member_ids().unwrap()[0];
        let restored =
            Mobject::from_node(reopened.scene().integration_store().clone(), node).unwrap();
        assert_eq!(restored.text_source().unwrap().as_ref(), formula);
        assert_eq!(
            restored.layout_bounds().unwrap(),
            math.layout_bounds().unwrap()
        );
        assert!(reopened
            .scene()
            .to_authoring_python()
            .unwrap()
            .contains(&format!("MathTypst({formula:?}, font_size=36,")));
    }

    #[test]
    fn file_rejects_unknown_version_and_does_not_drop_unhandled_animation() {
        assert!(matches!(
            Scene::decode_authoring_file(br#"{"version":2,"future_format":true}"#),
            Err(SceneFileError::Version(2)),
        ));
        let mut scene = Scene::new();
        let circle = scene.circle(1.0).unwrap();
        scene.add(&circle).unwrap();
        scene
            .declare_animation(
                noon_core::SemanticAnimationIntent::Create {
                    target: circle.node_id(),
                },
                AnimationOptions::new(),
            )
            .unwrap();
        assert!(matches!(
            scene.encode_authoring_file(),
            Err(SceneFileError::Unsupported(_))
        ));
        assert!(matches!(
            scene.to_authoring_python(),
            Err(SceneFileError::Unsupported(_))
        ));
        let mut execution = scene.into_execution().unwrap();
        let before = execution.session().publication_context();
        assert!(matches!(
            execution.begin_drawing_preview(),
            Err(AuthoringPreviewError::UnsupportedTrack)
        ));
        assert_eq!(execution.session().publication_context(), before);
    }
}
