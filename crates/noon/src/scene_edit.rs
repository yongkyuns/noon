//! Reciprocal receipts for local authored edits. History order belongs to the caller.

mod timing_drag;
pub use timing_drag::{PlanarTimingDrag, PlanarTimingDragMode};

use crate::{
    semantic_mobject::edit_fill, AuthoringError, Color, DeclaredAnimation, Mobject, MobjectFamily,
    MobjectTarget, Scene,
};
use noon_core::{
    SemanticGraphAnchors, SemanticGraphDeclaration, SemanticGraphEdgeBinding,
    SemanticMutationTransaction, SemanticNodeCreation, SemanticNodeId, SemanticObjectProperty,
    SemanticPaint, SemanticStore, SemanticStoreIdentity, SemanticTransactionGraphDeclaration,
    SemanticTransactionGraphEdgeBinding, SemanticVec3, TrackTiming,
};

/// One coherent authored/effective observation for the supported drawing edits.
#[derive(Debug)]
pub struct MobjectEditingState {
    pub target: SemanticNodeId,
    pub name: Option<std::sync::Arc<str>>,
    pub authored: crate::SemanticObjectState,
    pub effective: crate::EffectiveMobjectState,
    pub layout: crate::EffectiveMobjectLayout,
    pub can_translate: bool,
    pub can_set_fill: bool,
    pub can_edit_path: bool,
    pub can_edit_text: bool,
    pub animations: Vec<DeclaredAnimation>,
}

impl crate::SceneExecution {
    pub fn inspect_editable_object(
        &self,
        object: &Mobject,
    ) -> Result<MobjectEditingState, AuthoringError> {
        let scene = self.scene();
        let session = self.session();
        let target = object.node_id();
        let authored = scene.authored(object)?;
        let name = scene.authored_name(object.into())?;
        let effective = scene.effective(object)?;
        let layout = scene.effective_layout(object)?;
        let animations = scene.planar_tracks(object)?;
        let owns = |property| {
            authored
                .signal_bindings()
                .iter()
                .any(|binding| binding.property() == property)
        };
        let base_editable = session.base_editable();
        let can_translate = base_editable
            && !owns(SemanticObjectProperty::Translation)
            && !session.translation_edit_conflicts(target);
        let can_set_fill = base_editable
            && !owns(SemanticObjectProperty::FillOpacity)
            && !session.fill_edit_conflicts(target)
            && !matches!(authored.style.fill, Some(SemanticPaint::Image(_)));
        let resource_editable = scene.require_resource_admission().is_ok();
        let can_edit_path =
            resource_editable && authored_path(&scene.integration_store().borrow(), target).is_ok();
        let can_edit_text = resource_editable
            && cfg!(any(feature = "native-text", feature = "typst"))
            && authored.authored_text().is_some();
        Ok(MobjectEditingState {
            target,
            name,
            authored,
            effective,
            layout,
            can_translate,
            can_set_fill,
            can_edit_path,
            can_edit_text,
            animations,
        })
    }
}

/// Failure to apply an authored edit or its inverse.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SceneEditError {
    Authoring(AuthoringError),
    #[cfg(any(feature = "native-text", feature = "typst"))]
    Text(crate::TextAuthoringError),
    /// The target generation or the edited authored value has changed.
    Stale,
    /// Another driver owns the edited channel.
    DriverConflict,
    /// The edit is outside the supported authoring profile.
    Unsupported(&'static str),
}

impl std::fmt::Display for SceneEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Authoring(error) => error.fmt(f),
            #[cfg(any(feature = "native-text", feature = "typst"))]
            Self::Text(error) => error.fmt(f),
            Self::Stale => f.write_str("edit no longer matches the authored scene"),
            Self::DriverConflict => f.write_str("edit conflicts with a property driver"),
            Self::Unsupported(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for SceneEditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Authoring(error) => Some(error),
            #[cfg(any(feature = "native-text", feature = "typst"))]
            Self::Text(error) => Some(error),
            _ => None,
        }
    }
}

impl From<AuthoringError> for SceneEditError {
    fn from(error: AuthoringError) -> Self {
        Self::Authoring(error)
    }
}

/// Animation actions admitted by the drawing workflow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlanarAnimation {
    Reveal,
    Move { from: (f64, f64), to: (f64, f64) },
}

/// Inverse of one authored edit, scoped to the originating scene.
///
/// Applying an inverse checks the affected authored values or edges. Intervening
/// frame publication and newer edits that have already been undone do not
/// invalidate it. The caller retains the returned inverse for redo.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneEditReceipt {
    store: SemanticStoreIdentity,
    root: SemanticNodeId,
    node: SemanticNodeId,
    before: EditValue,
    after: EditValue,
}

#[derive(Clone, Debug, PartialEq)]
enum EditValue {
    Translation(SemanticVec3),
    Fill(Option<SemanticPaint>, f64),
    Member(MemberPosition),
    Animation(TrackTiming, Option<SemanticVec3>),
    AnimationPresence(TrackPresence),
    Group(std::sync::Arc<GroupMembers>, bool),
    Path(std::sync::Arc<crate::VectorPath>),
    Anchors(ConnectionAnchors),
    #[cfg(any(feature = "native-text", feature = "typst"))]
    Text(TextSourceEdit),
    Name(Option<std::sync::Arc<str>>),
    Section {
        entry: Option<(usize, crate::SceneSection)>,
        count: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TrackPresence {
    included: bool,
    timing: TrackTiming,
    endpoint: Option<SemanticVec3>,
}

impl TrackPresence {
    fn read(state: &noon_core::SemanticAnimationState) -> Option<Self> {
        let (timing, endpoint) = state.planar_edit_values()?;
        Some(Self {
            included: state.in_drawing(),
            timing,
            endpoint,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberPosition {
    Detached,
    Before(Option<SemanticNodeId>),
}

#[derive(Debug, PartialEq)]
struct GroupMembers {
    members: Vec<SemanticNodeId>,
    before: Option<SemanticNodeId>,
}

impl GroupMembers {
    fn stage(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        group: SemanticNodeId,
        grouped: bool,
        tx: &mut SemanticMutationTransaction,
    ) -> Result<(), SceneEditError> {
        let family = store.node(group).ok_or(SceneEditError::Stale)?;
        let parent = store.node(root).ok_or(SceneEditError::Stale)?;
        let member_parent = if grouped { group } else { root };
        if self.members.iter().any(|member| {
            store
                .node(*member)
                .is_none_or(|node| node.parents() != [member_parent])
        }) {
            return Err(SceneEditError::Stale);
        }
        if grouped {
            if root_member_position(store, root, group)? != MemberPosition::Before(self.before)
                || !family.members_iter().eq(self.members.iter().copied())
            {
                return Err(SceneEditError::Stale);
            }
            tx.remove_member(root, group);
            for &member in &self.members {
                tx.remove_member(group, member);
                tx.add_member(root, member);
                tx.reorder_member(root, member, self.before);
            }
        } else {
            if root_member_position(store, root, group)? != MemberPosition::Detached
                || family.member_count() != 0
                || contiguous_successor(parent, &self.members) != Some(self.before)
            {
                return Err(SceneEditError::Stale);
            }
            for &member in &self.members {
                tx.remove_member(root, member);
                tx.add_member(group, member);
            }
            tx.add_member(root, group);
            tx.reorder_member(root, group, self.before);
        }
        Ok(())
    }
}

/// Outer absence means the supplied IDs are not consecutive direct members.
fn contiguous_successor(
    parent: &noon_core::SemanticNode,
    members: &[SemanticNodeId],
) -> Option<Option<SemanticNodeId>> {
    let last = *members.last()?;
    if !parent.contains_member(last)
        || members
            .windows(2)
            .any(|pair| parent.next_member(pair[0]) != Some(pair[1]))
    {
        return None;
    }
    Some(parent.next_member(last))
}

impl SceneEditReceipt {
    pub(crate) fn translation(
        scene: &Scene,
        node: SemanticNodeId,
        before: SemanticVec3,
        after: SemanticVec3,
    ) -> Option<Self> {
        Self::new(
            scene,
            node,
            EditValue::Translation(before),
            EditValue::Translation(after),
        )
    }

    pub(crate) fn appended_root_member(scene: &Scene, node: SemanticNodeId) -> Self {
        Self::new(
            scene,
            node,
            EditValue::Member(MemberPosition::Detached),
            EditValue::Member(MemberPosition::Before(None)),
        )
        .expect("inserting a root member is an edit")
    }

    fn new(
        scene: &Scene,
        node: SemanticNodeId,
        before: EditValue,
        after: EditValue,
    ) -> Option<Self> {
        (before != after).then(|| Self {
            store: scene.integration_store().borrow().identity(),
            root: scene.root(),
            node,
            before,
            after,
        })
    }

    /// Member this edit left detached and eligible for release once its history is pruned.
    /// Use [`Scene::release_detached_member`] to validate its current ownership.
    pub fn detached_member(&self) -> Option<SemanticNodeId> {
        match &self.after {
            EditValue::Member(MemberPosition::Detached) | EditValue::Group(_, false) => {
                Some(self.node)
            }
            _ => None,
        }
    }

    fn require_scene(&self, scene: &Scene) -> Result<(), SceneEditError> {
        if scene.root() != self.root || scene.integration_store().borrow().identity() != self.store
        {
            return Err(AuthoringError::ForeignStore.into());
        }
        Ok(())
    }

    /// Release a detached animation after the application prunes its history.
    /// Returns whether this receipt left an animation detached.
    pub fn release_detached_animation(&self, scene: &mut Scene) -> Result<bool, SceneEditError> {
        let EditValue::AnimationPresence(expected) = self.after else {
            return Ok(false);
        };
        if expected.included {
            return Ok(false);
        }
        self.require_scene(scene)?;
        {
            let store = scene.integration_store().borrow();
            let state = store
                .semantic_animation_state(self.node)
                .ok()
                .and_then(TrackPresence::read)
                .ok_or(SceneEditError::Stale)?;
            if state != expected || store.semantic_referring_nodes(self.node).next().is_some() {
                return Err(SceneEditError::Stale);
            }
        }
        let mut transaction = SemanticMutationTransaction::new();
        transaction.remove_animation(self.node);
        scene.apply_semantic_transaction(transaction)?;
        Ok(true)
    }

    /// Apply this receipt's inverse through the ordinary scene transaction.
    /// A failed inverse leaves the receipt reusable.
    pub fn reverse(&self, scene: &mut Scene) -> Result<Self, SceneEditError> {
        self.require_scene(scene)?;
        self.publish(scene, &self.after, &self.before)?;
        Ok(Self {
            before: self.after.clone(),
            after: self.before.clone(),
            store: self.store.clone(),
            root: self.root,
            node: self.node,
        })
    }

    fn commit(self, scene: &mut Scene) -> Result<Self, SceneEditError> {
        self.publish(scene, &self.before, &self.after)?;
        Ok(self)
    }

    fn publish(
        &self,
        scene: &mut Scene,
        expected: &EditValue,
        replacement: &EditValue,
    ) -> Result<(), SceneEditError> {
        if let (
            EditValue::Section {
                entry: previous,
                count,
            },
            EditValue::Section {
                entry: replacement, ..
            },
        ) = (expected, replacement)
        {
            if scene.sections().len() != *count {
                return Err(SceneEditError::Stale);
            }
            return scene.replace_section(
                previous.as_ref().map(|(index, section)| (*index, section)),
                replacement
                    .as_ref()
                    .map(|(index, section)| (*index, section)),
            );
        }
        #[cfg(any(feature = "native-text", feature = "typst"))]
        if let (EditValue::Text(expected), EditValue::Text(replacement)) = (expected, replacement) {
            if authored_text(&scene.integration_store().borrow(), self.node).as_ref()
                != Some(expected)
            {
                return Err(SceneEditError::Stale);
            }
            scene.require_resource_admission()?;
            return scene.publish_text_source_edit(
                self.node,
                replacement.kind,
                replacement.input.clone(),
                replacement.source.clone(),
            );
        }
        if let (EditValue::Path(expected), EditValue::Path(path)) = (expected, replacement) {
            scene.require_resource_admission()?;
            let prepared = {
                let store = scene.integration_store().borrow();
                let (state, current) = authored_path(&store, self.node)?;
                if current != expected {
                    return Err(SceneEditError::Stale);
                }
                crate::path_editing::PreparedPathEdits::prepare_preserving_transform(
                    &store,
                    [(self.node, state.clone(), path.as_ref().clone())],
                )?
            };
            scene.publish_path_edits(prepared)?;
            return Ok(());
        }
        let mut transaction = SemanticMutationTransaction::new();
        {
            let store = scene.integration_store().borrow();
            let node = self.node;
            match (expected, replacement) {
                (EditValue::Translation(expected), EditValue::Translation(translation)) => {
                    let state = store
                        .semantic_object_state_checked(node)
                        .map_err(|_| SceneEditError::Stale)?;
                    if state.transform.translation != *expected {
                        return Err(SceneEditError::Stale);
                    }
                    if state
                        .signal_bindings()
                        .iter()
                        .any(|binding| binding.property() == SemanticObjectProperty::Translation)
                        || scene
                            .running_execution()
                            .is_some_and(|session| session.translation_edit_conflicts(node))
                    {
                        return Err(SceneEditError::DriverConflict);
                    }
                    transaction.set_property(
                        node,
                        SemanticObjectProperty::Translation,
                        *translation,
                    );
                }
                (EditValue::Fill(expected, expected_opacity), EditValue::Fill(paint, opacity)) => {
                    let state = store
                        .semantic_object_state_checked(node)
                        .map_err(|_| SceneEditError::Stale)?;
                    if state.style.fill != *expected
                        || state.style.fill_opacity != *expected_opacity
                    {
                        return Err(SceneEditError::Stale);
                    }
                    if state
                        .signal_bindings()
                        .iter()
                        .any(|binding| binding.property() == SemanticObjectProperty::FillOpacity)
                        || scene
                            .running_execution()
                            .is_some_and(|session| session.fill_edit_conflicts(node))
                    {
                        return Err(SceneEditError::DriverConflict);
                    }
                    let mut style = state.style.clone();
                    style.fill = paint.clone();
                    style.fill_opacity = *opacity;
                    transaction.replace_style(node, style);
                }
                (
                    EditValue::Animation(expected_timing, expected_endpoint),
                    EditValue::Animation(timing, endpoint),
                ) => {
                    let current = store
                        .semantic_animation_state(node)
                        .ok()
                        .filter(|state| state.in_drawing())
                        .and_then(|state| state.planar_edit_values())
                        .ok_or(SceneEditError::Stale)?;
                    if current != (*expected_timing, *expected_endpoint) {
                        return Err(SceneEditError::Stale);
                    }
                    transaction.edit_planar_track(node, *timing, *endpoint);
                }
                (
                    EditValue::AnimationPresence(expected),
                    EditValue::AnimationPresence(replacement),
                ) => {
                    let state = store
                        .semantic_animation_state(node)
                        .map_err(|_| SceneEditError::Stale)?;
                    if TrackPresence::read(state) != Some(*expected) {
                        return Err(SceneEditError::Stale);
                    }
                    if replacement.included {
                        let target = state
                            .intent()
                            .target()
                            .expect("planar tracks have a target");
                        check_drawing_track_target(
                            &store,
                            self.root,
                            target,
                            Some(node),
                            replacement.endpoint.is_some(),
                        )?;
                    }
                    transaction.set_planar_track_presence(node, replacement.included);
                }
                (EditValue::Anchors(expected), EditValue::Anchors(anchors)) => {
                    let (declaration, binding, current) =
                        anchored_connection(&store, node).ok_or(SceneEditError::Stale)?;
                    if current != *expected {
                        return Err(SceneEditError::Stale);
                    }
                    transaction.set_graph_declaration(
                        node,
                        SemanticTransactionGraphDeclaration::new(
                            declaration.topology().clone(),
                            declaration.vertices(),
                            [SemanticTransactionGraphEdgeBinding::map_existing(
                                binding,
                                Into::into,
                            )
                            .with_anchors(Some(anchors.value))],
                        )
                        .with_external_vertices(declaration.has_external_vertices()),
                    );
                }
                (EditValue::Group(group, grouped), EditValue::Group(_, _)) => {
                    group.stage(&store, self.root, node, *grouped, &mut transaction)?;
                }
                (EditValue::Name(expected), EditValue::Name(name)) => {
                    if store.node(node).is_none() || store.authored_name(node) != expected.as_ref()
                    {
                        return Err(SceneEditError::Stale);
                    }
                    transaction.set_authored_name(node, name.clone());
                }
                (EditValue::Member(expected), EditValue::Member(position)) => {
                    if root_member_position(&store, self.root, node)? != *expected {
                        return Err(SceneEditError::Stale);
                    }
                    match position {
                        MemberPosition::Detached => {
                            transaction.remove_member(self.root, node);
                        }
                        MemberPosition::Before(before) => {
                            if before.is_some_and(|anchor| {
                                anchor == node
                                    || !store
                                        .node(self.root)
                                        .expect("validated root")
                                        .contains_member(anchor)
                            }) {
                                return Err(SceneEditError::Stale);
                            }
                            if *expected == MemberPosition::Detached {
                                transaction.add_member(self.root, node);
                            }
                            transaction.reorder_member(self.root, node, *before);
                        }
                    };
                }
                _ => unreachable!("receipts always edit one authored domain"),
            }
        }
        if let EditValue::Animation(timing, endpoint) = replacement {
            scene.publish_planar_track_edit(self.node, *timing, *endpoint, transaction)?;
        } else {
            scene.apply_semantic_transaction(transaction)?;
        }
        Ok(())
    }
}

impl Scene {
    /// Set a planar authored position and return a reciprocal history receipt.
    pub fn edit_translation(
        &mut self,
        object: &Mobject,
        x: f64,
        y: f64,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let before = self.authored(object)?.transform.translation;
        SceneEditReceipt::translation(
            self,
            object.node_id(),
            before,
            SemanticVec3::new(x, y, before.z),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Set a solid fill through the shared style rules with history support.
    pub fn edit_fill(
        &mut self,
        object: &Mobject,
        color: Color,
        opacity: f64,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let mut style = self.authored(object)?.style;
        if matches!(style.fill, Some(SemanticPaint::Image(_))) {
            return Err(SceneEditError::Unsupported(
                "image fill requires retaining its resource",
            ));
        }
        let before = EditValue::Fill(style.fill.clone(), style.fill_opacity);
        edit_fill(
            &mut style,
            color.red.into(),
            color.green.into(),
            color.blue.into(),
            opacity,
        )?;
        let after = EditValue::Fill(style.fill, style.fill_opacity);
        SceneEditReceipt::new(self, object.node_id(), before, after)
            .map(|receipt| receipt.commit(self))
            .transpose()
    }

    /// Add one exact Reveal or Move and return its reciprocal creation receipt.
    pub fn add_planar_track(
        &mut self,
        target: &Mobject,
        action: PlanarAnimation,
        timing: TrackTiming,
    ) -> Result<(DeclaredAnimation, SceneEditReceipt), SceneEditError> {
        self.require_object(target)?;
        if !crate::execution_session::authoring_preview::supported_timing(timing) {
            return Err(SceneEditError::Unsupported(
                "drawing tracks require finite timing and a supported rate",
            ));
        }
        {
            let store = self.integration_store().borrow();
            check_drawing_track_target(
                &store,
                self.root(),
                target.node_id(),
                None,
                matches!(action, PlanarAnimation::Move { .. }),
            )?;
        }
        let animation = match action {
            PlanarAnimation::Reveal => self.declare_reveal(target, timing)?,
            PlanarAnimation::Move { from, to } => self.declare_move(target, from, to, timing)?,
        };
        let (_, endpoint) = animation.planar_track().expect("new exact drawing track");
        let present = TrackPresence {
            included: true,
            timing,
            endpoint,
        };
        let receipt = SceneEditReceipt::new(
            self,
            animation.node_id(),
            EditValue::AnimationPresence(TrackPresence {
                included: false,
                ..present
            }),
            EditValue::AnimationPresence(present),
        )
        .expect("creation includes the drawing track");
        Ok((animation, receipt))
    }

    /// Detach an independent planar track from the drawing and retain its identity for undo.
    pub fn detach_planar_track(
        &mut self,
        animation: &DeclaredAnimation,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        if !std::rc::Rc::ptr_eq(animation.integration_store(), self.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        let node = animation.node_id();
        let before = {
            let store = self.integration_store().borrow();
            let state = store
                .semantic_animation_state(node)
                .map_err(|_| SceneEditError::Stale)?;
            TrackPresence::read(state).ok_or(SceneEditError::Unsupported(
                "expected an independent planar drawing track",
            ))?
        };
        SceneEditReceipt::new(
            self,
            node,
            EditValue::AnimationPresence(before),
            EditValue::AnimationPresence(TrackPresence {
                included: false,
                ..before
            }),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Edit the timing and optional absolute Move endpoint of a declared
    /// planar track, retaining the same target, channel, and track identity.
    /// A reveal accepts timing only. A selected preview track updates at the current playhead.
    pub fn edit_planar_track(
        &mut self,
        animation: &DeclaredAnimation,
        timing: TrackTiming,
        endpoint: Option<(f64, f64)>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        if !std::rc::Rc::ptr_eq(animation.integration_store(), self.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        let (previous_timing, previous_endpoint) = self
            .integration_store()
            .borrow()
            .semantic_animation_state(animation.node_id())
            .map_err(|_| SceneEditError::Stale)
            .and_then(|state| {
                if !state.in_drawing() {
                    return Err(SceneEditError::Stale);
                }
                state
                    .planar_edit_values()
                    .ok_or(SceneEditError::Unsupported(
                        "edit requires a planar Move or Reveal declaration",
                    ))
            })?;
        let updated_endpoint = match (endpoint, previous_endpoint) {
            (None, previous) => previous,
            (Some((x, y)), Some(previous)) => Some(SemanticVec3::new(x, y, previous.z)),
            (Some(_), None) => {
                return Err(SceneEditError::Unsupported(
                    "a Reveal has no position endpoint",
                ))
            }
        };
        SceneEditReceipt::new(
            self,
            animation.node_id(),
            EditValue::Animation(previous_timing, previous_endpoint),
            EditValue::Animation(timing, updated_endpoint),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Insert, replace, or remove one non-rendering timeline section.
    /// An absent index inserts; an absent value removes an existing section.
    /// Editing metadata never advances the cursor or changes the sampled frame.
    pub fn edit_section(
        &mut self,
        index: Option<usize>,
        section: Option<crate::SceneSection>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let previous = index
            .map(|index| {
                self.sections()
                    .get(index)
                    .cloned()
                    .map(|section| (index, section))
                    .ok_or(SceneEditError::Stale)
            })
            .transpose()?;
        let replacement = section
            .map(|section| {
                section.validate().map_err(SceneEditError::Unsupported)?;
                let index = match &previous {
                    Some((index, old)) if old.time == section.time => *index,
                    previous => {
                        let insertion = self.section_insertion_index(section.time);
                        insertion
                            - usize::from(
                                previous.as_ref().is_some_and(|(old, _)| *old < insertion),
                            )
                    }
                };
                Ok::<_, SceneEditError>((index, section))
            })
            .transpose()?;
        let count = self.sections().len();
        let next_count =
            count - usize::from(previous.is_some()) + usize::from(replacement.is_some());
        SceneEditReceipt::new(
            self,
            self.root(),
            EditValue::Section {
                entry: previous,
                count,
            },
            EditValue::Section {
                entry: replacement,
                count: next_count,
            },
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Read the user-facing authored name of this object or family.
    pub fn authored_name(
        &self,
        target: MobjectTarget<'_>,
    ) -> Result<Option<std::sync::Arc<str>>, AuthoringError> {
        let node = target.require_store(self.integration_store())?;
        Ok(self
            .integration_store()
            .borrow()
            .authored_name(node)
            .cloned())
    }

    /// Rename one object or family while preserving its semantic identity and references.
    pub fn rename(
        &mut self,
        target: MobjectTarget<'_>,
        name: Option<&str>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let node = target.require_store(self.integration_store())?;
        let before = self
            .integration_store()
            .borrow()
            .authored_name(node)
            .cloned();
        SceneEditReceipt::new(
            self,
            node,
            EditValue::Name(before),
            EditValue::Name(name.map(std::sync::Arc::from)),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Replace an ordinary retained vector path in its local coordinates.
    /// The object pose, identity, and other authored properties are retained.
    pub fn replace_authored_path(
        &mut self,
        object: &Mobject,
        path: crate::VectorPath,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        self.require_object(object)?;
        let before = authored_path(&self.integration_store().borrow(), object.node_id())?
            .1
            .clone();
        SceneEditReceipt::new(
            self,
            object.node_id(),
            EditValue::Path(before),
            EditValue::Path(std::sync::Arc::new(path)),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Edit plain text or bundled-font Typst source in Layout, retaining pose, style and font inputs.
    #[cfg(any(feature = "native-text", feature = "typst"))]
    pub fn edit_text_source(
        &mut self,
        object: &Mobject,
        source: impl Into<std::sync::Arc<str>>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        self.require_object(object)?;
        let before = authored_text(&self.integration_store().borrow(), object.node_id()).ok_or(
            SceneEditError::Unsupported("this object has no editable text source"),
        )?;
        let after = TextSourceEdit {
            source: source.into(),
            ..before.clone()
        };
        SceneEditReceipt::new(
            self,
            object.node_id(),
            EditValue::Text(before),
            EditValue::Text(after),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Read the local anchor points of a supported authored connection.
    pub fn connection_anchors(
        &self,
        connection: &MobjectFamily,
    ) -> Result<Option<[(f64, f64); 2]>, AuthoringError> {
        let family = MobjectTarget::from(connection).require_store(self.integration_store())?;
        Ok(
            anchored_connection(&self.integration_store().borrow(), family)
                .map(|(_, _, anchors)| anchors.value.points()),
        )
    }

    /// In Layout, change the local anchors without replacing the endpoints or edge.
    pub fn edit_connection_anchors(
        &mut self,
        connection: &MobjectFamily,
        points: [(f64, f64); 2],
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let family = MobjectTarget::from(connection).require_store(self.integration_store())?;
        for (x, y) in points {
            crate::semantic_mobject::authoring_render_f64("anchor x", x)?;
            crate::semantic_mobject::authoring_render_f64("anchor y", y)?;
        }
        let before = anchored_connection(&self.integration_store().borrow(), family)
            .map(|(_, _, anchors)| anchors)
            .ok_or(SceneEditError::Unsupported(
                "anchor edits require a single authored connection",
            ))?;
        let value = SemanticGraphAnchors::new(points[0], points[1]);
        SceneEditReceipt::new(
            self,
            family,
            EditValue::Anchors(before),
            EditValue::Anchors(ConnectionAnchors { value, ..before }),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }

    /// Duplicate one direct member and insert the copy immediately after it.
    /// The existing copy planner remaps internal references.
    pub fn duplicate_root_member(
        &mut self,
        source: MobjectTarget<'_>,
    ) -> Result<(SemanticNodeId, SceneEditReceipt), SceneEditError> {
        let node = source.require_store(self.integration_store())?;
        let root = self.root();
        let MemberPosition::Before(before) =
            root_member_position(&self.integration_store().borrow(), root, node)?
        else {
            return Err(SceneEditError::Unsupported(
                "duplication requires a direct root member",
            ));
        };
        let (mut tx, copied) = self.prepare_target_copy(source, &[], |_, _| Ok(()))?;
        let pending = copied.root_token();
        tx.add_member(root, pending)
            .reorder_member(root, pending, before);
        let node = self
            .apply_semantic_transaction(tx)?
            .resolve(pending)
            .ok_or(AuthoringError::UnresolvedCreatedNode(pending))?;
        let edit = SceneEditReceipt::new(
            self,
            node,
            EditValue::Member(MemberPosition::Detached),
            EditValue::Member(MemberPosition::Before(before)),
        )
        .expect("duplication inserts the new member");
        Ok((node, edit))
    }

    /// Group consecutive direct members in their existing painter order.
    /// The group and each member retain their identities through undo and redo.
    pub fn group_root_members(
        &mut self,
        targets: &[MobjectTarget<'_>],
    ) -> Result<(MobjectFamily, SceneEditReceipt), SceneEditError> {
        let members = targets
            .iter()
            .map(|target| target.require_store(self.integration_store()))
            .collect::<Result<Vec<_>, _>>()?;
        let root = self.root();
        let before = {
            let store = self.integration_store().borrow();
            let parent = store.node(root).expect("scene owns its root");
            if members.len() < 2
                || !parent.foreground_members().is_empty()
                || members.iter().any(|member| {
                    store
                        .node(*member)
                        .is_none_or(|node| node.parents() != [root])
                })
            {
                return Err(SceneEditError::Unsupported(
                    "grouping requires consecutive unaliased members in the ordinary painter layer",
                ));
            }
            contiguous_successor(parent, &members).ok_or(SceneEditError::Unsupported(
                "grouping requires consecutive painter order",
            ))?
        };
        let mut tx = SemanticMutationTransaction::new();
        let pending = tx.create_node(SemanticNodeCreation::family());
        for &member in &members {
            tx.remove_member(root, member).add_member(pending, member);
        }
        tx.add_member(root, pending)
            .reorder_member(root, pending, before);
        let group = self
            .apply_semantic_transaction(tx)?
            .resolve(pending)
            .ok_or(AuthoringError::UnresolvedCreatedNode(pending))?;
        let data = std::sync::Arc::new(GroupMembers { members, before });
        let receipt = SceneEditReceipt::new(
            self,
            group,
            EditValue::Group(data.clone(), false),
            EditValue::Group(data, true),
        )
        .expect("grouping changes membership");
        Ok((
            MobjectFamily::from_node(self.integration_store().clone(), group)?,
            receipt,
        ))
    }

    /// Insert a detached member or move a direct member before another direct
    /// member. Without an anchor the member is placed at the end.
    pub fn place_root_member(
        &mut self,
        target: MobjectTarget<'_>,
        before: Option<MobjectTarget<'_>>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let anchor = before
            .map(|anchor| anchor.require_store(self.integration_store()))
            .transpose()?;
        self.edit_root_member(target, MemberPosition::Before(anchor))
    }

    /// Detach a direct member while retaining its semantic identity and children.
    pub fn detach_root_member(
        &mut self,
        target: MobjectTarget<'_>,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        self.edit_root_member(target, MemberPosition::Detached)
    }

    /// Release a detached member after history releases all references to it.
    /// Exclusive descendants and their planar tracks are released together.
    pub fn release_detached_member(
        &mut self,
        target: MobjectTarget<'_>,
    ) -> Result<(), SceneEditError> {
        let root = target.require_store(self.integration_store())?;
        let nodes = {
            let store = self.integration_store().borrow();
            let unsupported = || {
                SceneEditError::Unsupported(
                    "history can only release a detached member with exclusive ownership",
                )
            };
            if root == self.root()
                || root_member_position(&store, self.root(), root)? != MemberPosition::Detached
            {
                return Err(unsupported());
            }

            let mut pending = vec![root];
            let mut released = std::collections::HashSet::new();
            let mut nodes = Vec::new();
            while let Some(id) = pending.pop() {
                if released.insert(id) {
                    let node = store.node(id).ok_or(SceneEditError::Stale)?;
                    pending.extend(node.members_iter());
                    nodes.push(id);
                }
            }
            for &id in &nodes {
                let node = store.node(id).ok_or(SceneEditError::Stale)?;
                if node.is_scene_owned()
                    || node
                        .parents()
                        .iter()
                        .any(|parent| !released.contains(parent))
                {
                    return Err(unsupported());
                }
            }

            for &id in &nodes {
                for animation in store.object_animation_declarations(id) {
                    let state = store
                        .semantic_animation_state(animation)
                        .map_err(|_| SceneEditError::Stale)?;
                    if state.planar_edit_values().is_none() {
                        return Err(unsupported());
                    }
                    released.insert(animation);
                }
            }
            if released.iter().any(|node| {
                store
                    .semantic_referring_nodes(*node)
                    .any(|owner| !released.contains(&owner))
            }) {
                return Err(unsupported());
            }
            nodes
        };
        let mut transaction = SemanticMutationTransaction::new();
        for node in nodes {
            transaction.remove_node(node);
        }
        self.apply_semantic_transaction(transaction)?;
        Ok(())
    }

    fn edit_root_member(
        &mut self,
        target: MobjectTarget<'_>,
        after: MemberPosition,
    ) -> Result<Option<SceneEditReceipt>, SceneEditError> {
        let node = target.require_store(self.integration_store())?;
        let before = root_member_position(&self.integration_store().borrow(), self.root(), node)?;
        SceneEditReceipt::new(
            self,
            node,
            EditValue::Member(before),
            EditValue::Member(after),
        )
        .map(|receipt| receipt.commit(self))
        .transpose()
    }
}

#[cfg(any(feature = "native-text", feature = "typst"))]
#[derive(Clone, Debug, PartialEq)]
struct TextSourceEdit {
    source: std::sync::Arc<str>,
    kind: noon_core::TextSourceKind,
    input: noon_core::SemanticAuthoredText,
}

#[cfg(any(feature = "native-text", feature = "typst"))]
fn authored_text(store: &SemanticStore, node: SemanticNodeId) -> Option<TextSourceEdit> {
    let state = store.semantic_object_state_checked(node).ok()?;
    let input = state.authored_text()?.clone();
    let text = store.text_resources().get(state.content.text()?)?;
    Some(TextSourceEdit {
        source: text.source.clone(),
        kind: text.kind,
        input,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ConnectionAnchors {
    endpoints: [SemanticNodeId; 2],
    line: SemanticNodeId,
    value: SemanticGraphAnchors,
}

fn anchored_connection(
    store: &SemanticStore,
    node: SemanticNodeId,
) -> Option<(
    &SemanticGraphDeclaration,
    SemanticGraphEdgeBinding,
    ConnectionAnchors,
)> {
    let family = store.node(node)?;
    let declaration = family.graph_declaration()?;
    let mut edges = declaration.edges();
    let (edge, binding) = edges.next()?;
    let start = declaration.vertex_node(edge.start)?;
    let end = declaration.vertex_node(edge.end)?;
    let expected = [binding.family(), start, end];
    let member_count = if declaration.has_external_vertices() {
        1
    } else {
        3
    };
    if edges.next().is_some()
        || !family
            .members_iter()
            .eq(expected[..member_count].iter().copied())
    {
        return None;
    }
    Some((
        declaration,
        binding,
        ConnectionAnchors {
            endpoints: [start, end],
            line: binding.line(),
            value: binding.anchors()?,
        },
    ))
}

fn authored_path(
    store: &SemanticStore,
    node: SemanticNodeId,
) -> Result<
    (
        &crate::SemanticObjectState,
        &std::sync::Arc<crate::VectorPath>,
    ),
    SceneEditError,
> {
    let state = store
        .semantic_object_state_checked(node)
        .map_err(|_| SceneEditError::Stale)?;
    let path = state
        .content
        .geometry()
        .and_then(noon_core::StoredGeometry::resource_handle)
        .and_then(|handle| store.geometry_resources().get(handle));
    match path {
        Some(noon_core::GeometryResource::VectorPath(path))
            if state.role() == noon_core::SemanticObjectRole::Ordinary =>
        {
            Ok((state, path))
        }
        _ => Err(SceneEditError::Unsupported(
            "path edit requires an ordinary retained vector path",
        )),
    }
}

pub(crate) fn drawing_contains_member(
    store: &SemanticStore,
    root: SemanticNodeId,
    target: SemanticNodeId,
) -> bool {
    let mut pending = vec![target];
    let mut seen = std::collections::HashSet::new();
    while let Some(node) = pending.pop() {
        if node == root {
            return true;
        }
        if seen.insert(node) {
            if let Some(node) = store.node(node) {
                pending.extend_from_slice(node.parents());
            }
        }
    }
    false
}

fn check_drawing_track_target(
    store: &SemanticStore,
    root: SemanticNodeId,
    target: SemanticNodeId,
    except: Option<SemanticNodeId>,
    is_move: bool,
) -> Result<(), SceneEditError> {
    let state = store
        .semantic_object_state_checked(target)
        .map_err(|_| SceneEditError::Stale)?;
    let channel = if is_move {
        SemanticObjectProperty::Translation
    } else {
        SemanticObjectProperty::Reveal
    };
    if !drawing_contains_member(store, root, target)
        || state.transform.as_planar().is_none()
        || state.spatial_properties().is_some()
    {
        return Err(SceneEditError::Unsupported(
            "a planar drawing track requires an attached planar target",
        ));
    }
    if state
        .signal_bindings()
        .iter()
        .any(|binding| binding.property() == channel)
        || store
            .object_animation_declarations(target)
            .filter(|id| Some(*id) != except)
            .any(|id| {
                store
                    .semantic_animation_state(id)
                    .ok()
                    .and_then(TrackPresence::read)
                    .is_some_and(|track| track.included && track.endpoint.is_some() == is_move)
            })
    {
        return Err(SceneEditError::DriverConflict);
    }
    Ok(())
}

fn root_member_position(
    store: &SemanticStore,
    root: SemanticNodeId,
    node: SemanticNodeId,
) -> Result<MemberPosition, SceneEditError> {
    let member = store.node(node).ok_or(SceneEditError::Stale)?;
    let family = store.node(root).ok_or(SceneEditError::Stale)?;
    if !family.foreground_members().is_empty()
        || member.parents().iter().any(|parent| *parent != root)
    {
        return Err(SceneEditError::Unsupported(
            "edit requires an unaliased direct root member in the ordinary painter layer",
        ));
    }
    if family.contains_member(node) {
        Ok(MemberPosition::Before(family.next_member(node)))
    } else {
        Ok(MemberPosition::Detached)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec2;

    #[test]
    fn chronological_receipts_restore_membership_and_only_the_edited_authored_values() {
        let mut scene = Scene::new();
        let card = scene.rectangle(2.0, 1.0).unwrap();
        let neighbor = scene.circle(1.0).unwrap();
        let card_id = card.node_id();
        scene.add(&card).unwrap();
        scene.add(&neighbor).unwrap();
        let mut execution = scene.into_execution().unwrap();

        let position = execution
            .scene_mut()
            .edit_translation(&card, 3.0, 0.0)
            .unwrap()
            .unwrap();
        let paint = execution
            .scene_mut()
            .edit_fill(&card, Color::TEAL, 0.5)
            .unwrap()
            .unwrap();
        let removal = execution
            .scene_mut()
            .detach_root_member((&card).into())
            .unwrap()
            .unwrap();
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [neighbor.node_id()]
        );
        let revision = execution.scene().revision();
        execution.session_mut().advance_to(0.5).unwrap();
        assert_eq!(execution.scene().revision(), revision);

        let restore_removal = removal.reverse(execution.scene_mut()).unwrap();
        let restore_paint = paint.reverse(execution.scene_mut()).unwrap();
        let restore_position = position.reverse(execution.scene_mut()).unwrap();
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [card_id, neighbor.node_id()]
        );
        assert_eq!(
            execution
                .scene()
                .effective(&card)
                .unwrap()
                .transform
                .translation,
            Vec2::ZERO
        );

        restore_position.reverse(execution.scene_mut()).unwrap();
        restore_paint.reverse(execution.scene_mut()).unwrap();
        restore_removal.reverse(execution.scene_mut()).unwrap();
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [neighbor.node_id()]
        );
        assert_eq!(
            execution
                .scene()
                .authored(&card)
                .unwrap()
                .style
                .fill_opacity,
            0.5
        );
        assert_eq!(
            execution
                .scene()
                .authored(&card)
                .unwrap()
                .transform
                .translation
                .x,
            3.0
        );
    }

    #[test]
    fn grouping_and_undo_keep_root_order_and_semantic_identities() {
        let mut scene = Scene::new();
        let first = scene.rectangle(2.0, 1.0).unwrap();
        let second = scene.circle(1.0).unwrap();
        let third = scene.circle(2.0).unwrap();
        scene
            .add_many(&[(&first).into(), (&second).into(), (&third).into()])
            .unwrap();
        let mut execution = scene.into_execution().unwrap();
        let (family, edit) = execution
            .scene_mut()
            .group_root_members(&[(&first).into(), (&second).into()])
            .unwrap();
        let family_id = execution.scene().root_member_ids().unwrap()[0];
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [family_id, third.node_id()]
        );
        assert_eq!(family.layout().unwrap().width(), 2.0);
        let redo = edit.reverse(execution.scene_mut()).unwrap();
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [first.node_id(), second.node_id(), third.node_id()]
        );
        redo.reverse(execution.scene_mut()).unwrap();
        assert_eq!(
            execution.scene().root_member_ids().unwrap(),
            [family_id, third.node_id()]
        );
    }

    #[test]
    fn rename_and_duplicate_preserve_names_and_independent_identities() {
        let mut scene = Scene::new();
        let source = scene.rectangle(2.0, 1.0).unwrap();
        scene.add(&source).unwrap();
        let mut execution = scene.into_execution().unwrap();
        execution.session_mut().take_frame_changes();
        let rename = execution
            .scene_mut()
            .rename((&source).into(), Some("Request"))
            .unwrap()
            .unwrap();
        assert!(execution
            .session_mut()
            .take_frame_changes()
            .object_indices()
            .is_empty());
        let (copy, duplicate) = execution
            .scene_mut()
            .duplicate_root_member((&source).into())
            .unwrap();
        let copy = Mobject::from_node(execution.scene().integration_store().clone(), copy).unwrap();
        assert_ne!(copy.node_id(), source.node_id());
        assert_eq!(
            execution
                .scene()
                .authored_name((&copy).into())
                .unwrap()
                .as_deref(),
            Some("Request")
        );

        let redo_copy = duplicate.reverse(execution.scene_mut()).unwrap();
        rename.reverse(execution.scene_mut()).unwrap();
        assert!(execution
            .scene()
            .authored_name((&source).into())
            .unwrap()
            .is_none());
        redo_copy.reverse(execution.scene_mut()).unwrap();
        assert_eq!(
            execution
                .scene()
                .authored_name((&copy).into())
                .unwrap()
                .as_deref(),
            Some("Request")
        );
    }

    #[test]
    fn anchor_history_keeps_the_same_edge_when_editing_and_replaying() {
        let mut scene = Scene::new();
        let start = scene.rectangle(1.0, 1.0).unwrap();
        let end = scene.rectangle(1.0, 1.0).unwrap();
        scene.set_translation(&end, 3.0, 0.0).unwrap();
        let connection = scene
            .connect(
                &start,
                &end,
                (0.0, 0.0),
                (0.0, 0.0),
                crate::ConnectionKind::Line,
            )
            .unwrap();
        scene.add_many(&[(&connection).into()]).unwrap();
        let shaft = {
            let store = scene.integration_store();
            let line = anchored_connection(&store.borrow(), connection.node_id())
                .unwrap()
                .2
                .line;
            Mobject::from_node(store.clone(), line).unwrap()
        };
        let movement = scene
            .declare_move(
                &end,
                (3.0, 0.0),
                (3.0, 2.0),
                TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
            )
            .unwrap();
        let mut execution = scene.into_execution().unwrap();
        execution.begin_authoring_preview(&[&movement]).unwrap();
        execution.seek_authoring_preview(0.5).unwrap();
        let original = execution.scene().effective_line_endpoints(&shaft).unwrap();
        assert_eq!(original.end, (3.0, 1.0));
        let revision = execution.scene().revision();
        assert!(execution
            .scene_mut()
            .edit_connection_anchors(&connection, [(0.0, f64::NAN), (0.5, 0.5)],)
            .is_err());
        assert_eq!(execution.scene().revision(), revision);
        execution.show_authoring_layout().unwrap();

        let edit = execution
            .scene_mut()
            .edit_connection_anchors(&connection, [(0.0, 0.0), (0.5, 0.5)])
            .unwrap()
            .unwrap();
        execution.begin_authoring_preview(&[&movement]).unwrap();
        execution.seek_authoring_preview(0.5).unwrap();
        assert_eq!(
            execution
                .scene()
                .effective_line_endpoints(&shaft)
                .unwrap()
                .end,
            (3.5, 1.5)
        );
        execution.show_authoring_layout().unwrap();
        let redo = edit.reverse(execution.scene_mut()).unwrap();
        execution.begin_authoring_preview(&[&movement]).unwrap();
        execution.seek_authoring_preview(0.5).unwrap();
        assert_eq!(
            execution.scene().effective_line_endpoints(&shaft).unwrap(),
            original
        );
        execution.show_authoring_layout().unwrap();
        redo.reverse(execution.scene_mut()).unwrap();
        let end = execution
            .scene()
            .effective_line_endpoints(&shaft)
            .unwrap()
            .end;
        assert_eq!(end.0, 3.5);
        assert!((end.1 - 0.5).abs() < 1e-6);
    }

    #[test]
    fn path_history_reuses_single_live_resource_and_preserves_pose() {
        let path = |x| {
            crate::VectorPath::default()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(x, 1.0))
        };
        let mut scene = Scene::new();
        let curve = scene
            .path(path(1.0), crate::SemanticStyle::default())
            .unwrap();
        scene.set_translation(&curve, 3.0, 2.0).unwrap();
        scene.add(&curve).unwrap();
        let mut execution = scene.into_execution().unwrap();
        for _ in 0..8 {
            let edit = execution
                .scene_mut()
                .replace_authored_path(&curve, path(2.0))
                .unwrap()
                .unwrap();
            edit.reverse(execution.scene_mut()).unwrap();
            assert_eq!(
                execution
                    .scene()
                    .integration_store()
                    .borrow()
                    .geometry_resources()
                    .stats()
                    .live_resources,
                1
            );
        }
        let observed = execution.inspect_editable_object(&curve).unwrap();
        assert_eq!(
            observed.effective.transform.translation,
            Vec2::new(3.0, 2.0)
        );
        assert_eq!(observed.layout.width, 1.0);
        assert!(observed.can_translate);
        assert!(observed.can_edit_path);
        assert!(!observed.can_edit_text);
    }

    #[test]
    fn history_release_preserves_a_descendant_owned_elsewhere() {
        let mut scene = Scene::new();
        let shared = scene.rectangle(1.0, 1.0).unwrap();
        let retired = scene.family(&[(&shared).into()]).unwrap();
        scene.add(&shared).unwrap();
        let revision = scene.revision();

        assert!(matches!(
            scene.release_detached_member((&retired).into()),
            Err(SceneEditError::Unsupported(_))
        ));
        assert_eq!(scene.revision(), revision);
        assert_eq!(scene.root_member_ids().unwrap(), [shared.node_id()]);
    }

    #[test]
    fn released_history_reclaims_detached_geometry_and_its_motion() {
        let scene = Scene::new();
        let mut execution = scene.into_execution().unwrap();
        for index in 1..=8 {
            let scene = execution.scene_mut();
            let path = crate::VectorPath::default()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(index as f32, 1.0));
            let curve = scene.path(path, crate::SemanticStyle::default()).unwrap();
            scene.add(&curve).unwrap();
            let track = scene
                .declare_move(
                    &curve,
                    (0.0, 0.0),
                    (1.0, 2.0),
                    TrackTiming::new(0.0, 1.0, crate::RateFunction::Linear),
                )
                .unwrap();
            assert!(scene.release_detached_member((&curve).into()).is_err());
            let undo = scene.detach_root_member((&curve).into()).unwrap().unwrap();
            assert_eq!(undo.detached_member(), Some(curve.node_id()));
            let redo = undo.reverse(scene).unwrap();
            assert_eq!(redo.detached_member(), None);
            let undo = redo.reverse(scene).unwrap();
            scene.release_detached_member((&curve).into()).unwrap();
            assert_eq!(undo.reverse(scene), Err(SceneEditError::Stale));
            let store = scene.integration_store().borrow();
            assert!(store.node(track.node_id()).is_none());
            assert_eq!(store.geometry_resources().stats().live_resources, 0);
        }
    }

    #[test]
    fn stale_and_invalid_edits_leave_the_published_frame_untouched() {
        let mut scene = Scene::new();
        let card = scene.rectangle(2.0, 1.0).unwrap();
        scene.add(&card).unwrap();
        let mut execution = scene.into_execution().unwrap();
        let receipt = execution
            .scene_mut()
            .edit_translation(&card, 3.0, 0.0)
            .unwrap()
            .unwrap();
        execution
            .scene_mut()
            .set_translation(&card, 4.0, -1.0)
            .unwrap();
        let context = execution.session().publication_context();

        assert_eq!(
            receipt.reverse(execution.scene_mut()),
            Err(SceneEditError::Stale)
        );
        assert!(execution
            .scene_mut()
            .edit_fill(&card, Color::BLUE, f64::NAN)
            .is_err());
        assert_eq!(
            execution
                .scene_mut()
                .place_root_member((&card).into(), Some((&card).into())),
            Err(SceneEditError::Stale),
        );
        assert_eq!(execution.session().publication_context(), context);
        assert_eq!(
            execution
                .scene()
                .effective(&card)
                .unwrap()
                .transform
                .translation,
            Vec2::new(4.0, -1.0)
        );
    }
}
