//! One generational semantic identity space and its authored scene state.
//!
//! Declarations, membership, object/family operations and atomic transactions
//! live with the store they mutate. Immutable resources are shared contracts in
//! the sibling resources module; execution and rendering remain downstream.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

/// Opaque in-process provenance for one semantic store. This is neither a node
/// identity nor a publication revision, and is never an interchange value.
#[derive(Clone, Debug, Default)]
pub struct SemanticStoreIdentity(std::sync::Arc<()>);

impl PartialEq for SemanticStoreIdentity {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for SemanticStoreIdentity {}

impl std::hash::Hash for SemanticStoreIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&std::sync::Arc::as_ptr(&self.0), state);
    }
}

mod family_member_view;
pub use family_member_view::{SemanticMemberView, SemanticMemberViewError};

mod family_member_order;
use family_member_order::MemberOrderLink;

mod semantic_scene_operations;
pub use semantic_scene_operations::*;

mod semantic_scene_restructure;
pub use semantic_scene_restructure::{
    plan_prepared_semantic_scene_membership, plan_semantic_scene_membership,
    semantic_scene_root_contains, stage_prepared_semantic_scene_admission,
    stage_prepared_semantic_scene_membership, stage_semantic_foreground_removal,
    stage_semantic_scene_admission, stage_semantic_scene_lifecycle_membership,
    PreparedSemanticMembershipError, PreparedSemanticMembershipErrorKind,
    SemanticSceneMembershipRequest,
};

mod effects;
mod semantic_declarations;
pub use effects::*;

mod audio;
pub use audio::SemanticAudioClipState;

mod semantic_signals;
pub use semantic_signals::*;

mod semantic_bindings;
pub use semantic_bindings::*;

mod semantic_graph;
pub use semantic_graph::*;
mod semantic_table_layout;
pub use semantic_table_layout::*;
mod semantic_code_layout;
pub use semantic_code_layout::*;
mod semantic_code_colors;
pub use semantic_code_colors::*;

mod semantic_animations;
pub use semantic_animations::*;

mod semantic_transaction;
pub use semantic_transaction::*;

mod semantic_family;
pub use semantic_family::*;

mod semantic_model;
pub use semantic_model::*;

mod image_content;
pub use image_content::*;
mod semantic_image_resources;

mod object_content;
pub use object_content::*;

mod lifecycle;
pub use lifecycle::*;

mod host_callbacks;
pub use host_callbacks::*;

mod camera;
pub use camera::ViewColorProfile;

mod semantic_references;
mod semantic_text_resources;
use semantic_references::SemanticIncomingReference;
pub(crate) use semantic_references::{SemanticRemoveNodeEffect, SemanticRemoveNodeOutcome};
pub use semantic_text_resources::SemanticTextImportError;

mod resource_reclamation;
use resource_reclamation::{SemanticResourceReferences, SemanticResourceRetirementCandidates};

/// Stable semantic identity independent of execution/render dense indices.
///
/// Reusing a vacant slot increments its generation, so stale handles never
/// silently refer to a different semantic object after deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SemanticNodeId {
    slot: u32,
    generation: u32,
}

impl SemanticNodeId {
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    pub const fn slot(self) -> u32 {
        self.slot
    }

    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// Identity used to reconcile a node across source re-execution.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceIdentity {
    ExplicitKey(String),
    SourcePath {
        file: String,
        line: u32,
        column: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lexical_path: Vec<String>,
    },
}

/// An optional authoring location. Several objects may originate at one call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceSite {
    pub line: std::num::NonZeroU32,
    pub caller_line: Option<std::num::NonZeroU32>,
}

/// Whether a semantic node currently participates in authored top-level scene membership.
///
/// This is the semantic view only. Intrusive ordering links remain private storage
/// detail so they cannot become an accidental frontend or serialization contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticNodeResidency {
    #[default]
    Detached,
    SceneOwned,
}

/// Authoritative storage for top-level scene membership and order.
///
/// Membership and ordering are one representation: an attached node carries its
/// previous/next links; a detached node carries no scene-order state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SemanticSceneMembership {
    #[default]
    Detached,
    Attached {
        previous: Option<SemanticNodeId>,
        next: Option<SemanticNodeId>,
    },
}

#[derive(Clone, Copy, Debug)]
struct FamilyMemberLink {
    previous: Option<SemanticNodeId>,
    next: Option<SemanticNodeId>,
    order: MemberOrderLink,
}

/// Ordered family membership with O(1) identity/neighbor lookup and O(log n) edits.
/// Balanced rank metadata supports local order comparison without sibling scans.
///
/// The hash map is identity lookup only; deterministic semantic order follows
/// the private previous/next links from `head` to `tail`.
#[derive(Clone, Debug, Default)]
struct OrderedFamilyMembers {
    head: Option<SemanticNodeId>,
    tail: Option<SemanticNodeId>,
    links: HashMap<SemanticNodeId, FamilyMemberLink>,
    order_root: Option<SemanticNodeId>,
    observation: Option<std::sync::Arc<family_member_view::MemberContainer>>,
}

impl PartialEq for OrderedFamilyMembers {
    fn eq(&self, other: &Self) -> bool {
        self.head == other.head
            && self.tail == other.tail
            && self.links.len() == other.links.len()
            && self.links.iter().all(|(id, link)| {
                other
                    .links
                    .get(id)
                    .is_some_and(|other| link.previous == other.previous && link.next == other.next)
            })
    }
}
impl Eq for OrderedFamilyMembers {}

impl OrderedFamilyMembers {
    fn contains(&self, member: SemanticNodeId) -> bool {
        self.links.contains_key(&member)
    }

    fn push(&mut self, member: SemanticNodeId) -> bool {
        if self.contains(member) {
            return false;
        }
        let previous = self.tail;
        if let Some(previous_id) = previous {
            self.links
                .get_mut(&previous_id)
                .expect("family tail must have a membership link")
                .next = Some(member);
        } else {
            debug_assert!(self.head.is_none());
            self.head = Some(member);
        }
        self.links.insert(
            member,
            FamilyMemberLink {
                previous,
                next: None,
                order: MemberOrderLink::default(),
            },
        );
        self.order_insert(member, None);
        self.tail = Some(member);
        true
    }

    fn remove(&mut self, member: SemanticNodeId) -> bool {
        let Some(link) = self.links.get(&member).copied() else {
            return false;
        };
        self.order_remove(member);
        self.links.remove(&member);
        if let Some(previous_id) = link.previous {
            self.links
                .get_mut(&previous_id)
                .expect("family previous link must exist")
                .next = link.next;
        } else {
            debug_assert_eq!(self.head, Some(member));
            self.head = link.next;
        }
        if let Some(next_id) = link.next {
            self.links
                .get_mut(&next_id)
                .expect("family next link must exist")
                .previous = link.previous;
        } else {
            debug_assert_eq!(self.tail, Some(member));
            self.tail = link.previous;
        }
        if self.is_empty() {
            debug_assert!(self.head.is_none());
            debug_assert!(self.tail.is_none());
        }
        true
    }

    /// Move an existing member immediately before `before`, or to the tail when
    /// `before` is `None`. Neighbor rewiring is O(1); rank maintenance is O(log n).
    fn move_before(&mut self, member: SemanticNodeId, before: Option<SemanticNodeId>) -> bool {
        let link = *self
            .links
            .get(&member)
            .expect("family reorder member must have a membership link");
        if before == Some(member)
            || before.is_some_and(|before| link.next == Some(before))
            || (before.is_none() && self.tail == Some(member))
        {
            return false;
        }

        self.order_remove(member);
        // Detach the member without changing membership identity.
        if let Some(previous_id) = link.previous {
            self.links
                .get_mut(&previous_id)
                .expect("family previous link must exist")
                .next = link.next;
        } else {
            debug_assert_eq!(self.head, Some(member));
            self.head = link.next;
        }
        if let Some(next_id) = link.next {
            self.links
                .get_mut(&next_id)
                .expect("family next link must exist")
                .previous = link.previous;
        } else {
            debug_assert_eq!(self.tail, Some(member));
            self.tail = link.previous;
        }

        let (previous, next) = if let Some(before_id) = before {
            let before_link = *self
                .links
                .get(&before_id)
                .expect("family reorder anchor must have a membership link");
            (before_link.previous, Some(before_id))
        } else {
            (self.tail, None)
        };

        if let Some(previous_id) = previous {
            self.links
                .get_mut(&previous_id)
                .expect("family reorder previous link must exist")
                .next = Some(member);
        } else {
            self.head = Some(member);
        }
        if let Some(next_id) = next {
            self.links
                .get_mut(&next_id)
                .expect("family reorder next link must exist")
                .previous = Some(member);
        } else {
            self.tail = Some(member);
        }
        *self
            .links
            .get_mut(&member)
            .expect("family reorder member link must remain present") = FamilyMemberLink {
            previous,
            next,
            order: MemberOrderLink::default(),
        };
        self.order_insert(member, before);
        true
    }

    fn iter(&self) -> impl Iterator<Item = SemanticNodeId> + '_ {
        std::iter::successors(self.head, move |id| {
            self.links.get(id).and_then(|link| link.next)
        })
    }

    fn len(&self) -> usize {
        self.links.len()
    }

    fn is_empty(&self) -> bool {
        self.links.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SemanticNodeKind {
    /// Semantic object identity. Target objects carry `SemanticObjectState`
    /// directly on the node. State-less instances exist only for the temporary
    /// frontend identity seam and are owned for migration by #61/#959.
    AuthoringObject,
    /// A semantic family/collection with no implied transform ownership.
    Family(SemanticFamilyState),
    /// Authored native-reactive signal using the same scene-global generational
    /// identity allocator as objects and families.
    Signal(SemanticSignalState),
    /// Authored animation declaration using the same scene-global generational
    /// identity allocator as every other semantic entity.
    Animation(SemanticAnimationState),
    /// Non-renderable appearance attachment in this same generational arena.
    Effect(SemanticEffectState),
    /// Scope-owned audio declaration in this same generational arena.
    AudioClip(SemanticAudioClipState),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SemanticNode {
    id: SemanticNodeId,
    kind: SemanticNodeKind,
    /// Authoritative authored object payload for target semantic objects.
    ///
    /// `None` is valid for unrendered families, signals, animations, and the
    /// temporary state-less frontend identity seam only.
    object_state: Option<SemanticObjectState>,
    source_identity: Option<SourceIdentity>,
    source_site: Option<SourceSite>,
    scene_membership: SemanticSceneMembership,
    /// Families containing this node. Multiple parents are intentional and
    /// preserve Manim-style aliasing/reference semantics. This list contains only
    /// direct relationships, so scans are proportional to this node's own degree.
    parents: Vec<SemanticNodeId>,
    /// Ordered direct family membership with O(1) identity removal and append.
    members: OrderedFamilyMembers,
    /// Ordered authored host-updater registrations for this semantic node.
    ///
    /// `HostCallbackId` identifies host-owned callable code; the registration itself
    /// belongs to the Semantic Scene and therefore follows this node across
    /// detach/re-attach. Lowering decides how these declarations become runtime
    /// callback slots.
    host_updaters: Vec<SemanticUpdaterRegistration>,
    /// Signals explicitly authored in this family-root scope.
    ///
    /// This is separate from painter membership: scoped signals participate in
    /// reactive lowering without becoming renderable family children. Scope has
    /// no painter ordering, so one ordered identity set provides deterministic
    /// traversal and local membership insertion/removal without a mirror index.
    scoped_signals: BTreeSet<SemanticNodeId>,
    /// Ordered foreground declarations for this family-root scope. These are
    /// soft references, not display membership, parent edges or painter order.
    foreground_members: Vec<SemanticNodeId>,
    /// Optional authored Graph/DiGraph topology carried by this family root.
    ///
    /// The declaration references ordinary semantic vertex objects and edge
    /// families/Line components. It is Semantic Scene state, not wrapper or
    /// renderer state.
    graph_declaration: Option<SemanticGraphDeclaration>,
    /// Manim's per-object updater suspension flag. This is semantic authoring
    /// state because detached `Mobject.update()` and live callback lowering must
    /// observe the same value through their shared node identity.
    updating_suspended: bool,
    /// Ordered attachment identities; absent effects allocate no collection.
    /// Boxing the Vec header keeps every effect-free node to one pointer of
    /// overhead rather than three words. The first attachment pays the extra
    /// header allocation; structural edits then reuse the Vec capacity.
    #[allow(clippy::box_collection)]
    effects: Option<Box<Vec<SemanticNodeId>>>,
    /// Audio declarations have scope membership without painter membership.
    /// Scopes without clips allocate no collection.
    #[allow(clippy::box_collection)]
    scoped_audio_clips: Option<Box<BTreeSet<SemanticNodeId>>>,
}

impl SemanticNode {
    pub const fn id(&self) -> SemanticNodeId {
        self.id
    }

    pub fn kind(&self) -> &SemanticNodeKind {
        &self.kind
    }

    pub fn has_scoped_audio_clips(&self) -> bool {
        self.scoped_audio_clips
            .as_ref()
            .is_some_and(|clips| !clips.is_empty())
    }

    pub(crate) fn semantic_signal_state_mut(&mut self) -> Option<&mut SemanticSignalState> {
        match &mut self.kind {
            SemanticNodeKind::Signal(state) => Some(state),
            _ => None,
        }
    }

    pub fn semantic_object_state(&self) -> Option<&SemanticObjectState> {
        self.object_state.as_ref()
    }

    pub fn semantic_object_state_mut(&mut self) -> Option<&mut SemanticObjectState> {
        self.object_state.as_mut()
    }

    /// Authored painter metadata, shared by unrendered and point-owning roots.
    pub fn presentation(&self) -> Option<SemanticPresentation> {
        if let Some(state) = &self.object_state {
            return Some(state.presentation());
        }
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(state.presentation)
            }
            _ => None,
        }
    }

    pub(crate) fn initial_family_object_state(
        &self,
        content: SemanticObjectContent,
    ) -> Option<SemanticObjectState> {
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(state.with_content(content))
            }
            _ => None,
        }
    }

    pub(crate) fn materialize_family_content(&mut self, content: SemanticObjectContent) {
        let state = self
            .initial_family_object_state(content)
            .expect("preflighted unrendered family");
        let fallback_color = self.family_color().expect("family color");
        self.kind = SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color });
        self.object_state = Some(state);
    }

    pub(crate) fn set_draw_enabled(&mut self, enabled: bool) {
        if let Some(state) = &mut self.object_state {
            state.set_draw_enabled(enabled);
        } else if let SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) =
            &mut self.kind
        {
            state.presentation.draw_enabled = enabled;
        } else {
            unreachable!("validated authoring node");
        }
    }

    pub(crate) fn set_z_index(&mut self, value: f64) {
        if let Some(state) = &mut self.object_state {
            state.set_z_index(value);
        } else if let SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) =
            &mut self.kind
        {
            state.presentation.z_index = value;
        } else {
            unreachable!("validated authoring node");
        }
    }

    /// Stored family fallback, independent from the root's currently selected paint.
    pub fn family_fallback_color(&self) -> Option<crate::Color> {
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(state.own_color)
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color }) => {
                Some(*fallback_color)
            }
            _ => None,
        }
    }

    pub fn family_color(&self) -> Option<crate::Color> {
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(state.own_color)
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color }) => {
                Some(
                    self.object_state
                        .as_ref()
                        .expect("content-owning family state")
                        .style
                        .family_color()
                        .unwrap_or(*fallback_color),
                )
            }
            _ => None,
        }
    }
    pub fn family_style(&self) -> Option<&SemanticStyle> {
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(&state.own_style)
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { .. }) => Some(
                &self
                    .object_state
                    .as_ref()
                    .expect("content-owning family state")
                    .style,
            ),
            _ => None,
        }
    }

    pub(crate) fn has_partial_family_opacity(&self) -> bool {
        matches!(&self.kind, SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state))
            if state.own_style.object_opacity != 1.0)
    }

    pub fn family_opacity_copy_provenance(&self) -> Option<SemanticFamilyOpacityCopyProvenance> {
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => state.opacity_copy,
            _ => None,
        }
    }

    pub(crate) fn set_family_opacity_copy_provenance(
        &mut self,
        copy: Option<SemanticFamilyOpacityCopyProvenance>,
    ) {
        if let SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) = &mut self.kind {
            state.opacity_copy = copy;
        }
    }

    pub(crate) fn has_explicit_family_opacity_target(&self) -> bool {
        self.family_opacity_copy_provenance()
            .is_some_and(|copy| copy.writes_object_opacity())
    }
    pub fn family_background_stroke_opacity(&self) -> Option<f64> {
        self.family_style()
            .map(|style| style.background_stroke_opacity)
    }
    pub fn family_background_stroke_color(&self) -> Option<crate::Color> {
        self.family_style()
            .map(|style| match style.background_stroke {
                Some(SemanticPaint::Solid(color)) => color,
                _ => crate::Color::BLACK,
            })
    }
    pub fn family_background_stroke_width(&self) -> Option<f64> {
        self.family_style()
            .map(|style| style.background_stroke_width)
    }
    pub fn sheen_direction(&self) -> Option<crate::SemanticSheenDirection> {
        if let Some(state) = &self.object_state {
            return Some(state.sheen_direction);
        }
        match &self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                Some(state.own_sheen_direction)
            }
            _ => None,
        }
    }
    pub const fn updating_suspended(&self) -> bool {
        self.updating_suspended
    }

    pub(crate) fn set_updating_suspended(&mut self, suspended: bool) {
        self.updating_suspended = suspended;
    }
    pub(crate) fn set_family_color(&mut self, color: crate::Color) {
        match &mut self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                state.own_color = color;
                state.own_style.set_family_color(color);
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color }) => {
                *fallback_color = color;
                self.object_state
                    .as_mut()
                    .expect("content-owning family state")
                    .style
                    .set_family_color(color);
            }
            _ => unreachable!("preflighted family color"),
        }
    }
    pub(crate) fn set_family_style(&mut self, style: SemanticStyle) {
        match &mut self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                if let Some(color) = style.family_color() {
                    state.own_color = color;
                }
                state.own_style = style;
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color }) => {
                if let Some(color) = style.family_color() {
                    *fallback_color = color;
                }
                self.object_state
                    .as_mut()
                    .expect("content-owning family state")
                    .style = style;
            }
            _ => unreachable!("preflighted family style"),
        }
    }
    pub(crate) fn set_family_background_stroke_style(
        &mut self,
        color: Option<crate::Color>,
        width: Option<f64>,
        opacity: Option<f64>,
    ) {
        let style = match &mut self.kind {
            SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) => {
                &mut state.own_style
            }
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { .. }) => {
                &mut self
                    .object_state
                    .as_mut()
                    .expect("content-owning family state")
                    .style
            }
            _ => unreachable!("preflighted family background stroke style"),
        };
        if let Some(color) = color {
            style.background_stroke = Some(SemanticPaint::Solid(color));
        }
        if let Some(width) = width {
            style.background_stroke_width = width;
        }
        if let Some(opacity) = opacity {
            style.background_stroke_opacity = opacity;
        }
    }

    pub(crate) fn set_sheen_direction(&mut self, direction: crate::SemanticSheenDirection) {
        if let Some(state) = &mut self.object_state {
            state.sheen_direction = direction;
        } else if let SemanticNodeKind::Family(SemanticFamilyState::Unrendered(state)) =
            &mut self.kind
        {
            state.own_sheen_direction = direction;
        } else {
            unreachable!("preflighted authoring node");
        }
    }

    pub fn source_identity(&self) -> Option<&SourceIdentity> {
        self.source_identity.as_ref()
    }

    pub const fn residency(&self) -> SemanticNodeResidency {
        match self.scene_membership {
            SemanticSceneMembership::Detached => SemanticNodeResidency::Detached,
            SemanticSceneMembership::Attached { .. } => SemanticNodeResidency::SceneOwned,
        }
    }

    pub const fn is_scene_owned(&self) -> bool {
        matches!(
            self.scene_membership,
            SemanticSceneMembership::Attached { .. }
        )
    }

    const fn scene_next(&self) -> Option<SemanticNodeId> {
        match self.scene_membership {
            SemanticSceneMembership::Detached => None,
            SemanticSceneMembership::Attached { next, .. } => next,
        }
    }

    pub fn parents(&self) -> &[SemanticNodeId] {
        &self.parents
    }

    /// Whether this node can own ordered Mobject membership edges.
    /// Point-owning objects retain their own payload alongside their children.
    pub fn can_own_members(&self) -> bool {
        matches!(
            self.kind,
            SemanticNodeKind::AuthoringObject | SemanticNodeKind::Family(_)
        )
    }

    /// Snapshot direct members in deterministic family order.
    ///
    /// The allocation is query-only; mutation storage remains linked and local.
    pub fn members(&self) -> Vec<SemanticNodeId> {
        self.members.iter().collect()
    }

    pub fn members_iter(&self) -> impl Iterator<Item = SemanticNodeId> + '_ {
        self.members.iter()
    }

    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    /// First direct family member in authoritative order.
    pub fn first_member(&self) -> Option<SemanticNodeId> {
        self.members.head
    }

    /// Return the last member without traversing or allocating sibling order.
    pub fn last_member(&self) -> Option<SemanticNodeId> {
        self.members.tail
    }

    /// Direct successor of `member`, resolved without scanning siblings.
    pub fn next_member(&self, member: SemanticNodeId) -> Option<SemanticNodeId> {
        self.members.links.get(&member).and_then(|link| link.next)
    }

    /// Direct predecessor of `member`, resolved without scanning siblings.
    pub fn previous_member(&self, member: SemanticNodeId) -> Option<SemanticNodeId> {
        self.members
            .links
            .get(&member)
            .and_then(|link| link.previous)
    }

    /// Compare two direct members in authored order in O(log member_count).
    /// Returns `None` when either identity is not a current direct member.
    /// Neighbor links remain the order authority; balanced rank metadata avoids
    /// traversing unrelated siblings during compiler alias preparation.
    pub fn compare_members(
        &self,
        left: SemanticNodeId,
        right: SemanticNodeId,
    ) -> Option<std::cmp::Ordering> {
        Some(
            self.members
                .order_rank(left)?
                .cmp(&self.members.order_rank(right)?),
        )
    }

    /// Whether `member` is a direct member of this family.
    pub fn contains_member(&self, member: SemanticNodeId) -> bool {
        self.members.contains(member)
    }

    pub fn host_updaters(&self) -> &[SemanticUpdaterRegistration] {
        &self.host_updaters
    }

    pub(crate) fn host_updaters_mut(&mut self) -> &mut Vec<SemanticUpdaterRegistration> {
        &mut self.host_updaters
    }

    /// Ordered foreground declarations, independent of current display membership.
    ///
    /// Only family roots can own this metadata. Mutate it through
    /// [`SemanticMutationTransaction::set_foreground_members`]; changing this list
    /// alone neither adds renderable objects nor changes their painter order.
    pub fn foreground_members(&self) -> &[SemanticNodeId] {
        &self.foreground_members
    }

    pub(crate) fn foreground_members_mut(&mut self) -> &mut Vec<SemanticNodeId> {
        &mut self.foreground_members
    }

    pub fn graph_declaration(&self) -> Option<&SemanticGraphDeclaration> {
        self.graph_declaration.as_ref()
    }

    pub(crate) fn replace_graph_declaration(
        &mut self,
        graph: Option<SemanticGraphDeclaration>,
    ) -> Option<SemanticGraphDeclaration> {
        std::mem::replace(&mut self.graph_declaration, graph)
    }

    pub fn scoped_signals(&self) -> &BTreeSet<SemanticNodeId> {
        &self.scoped_signals
    }

    pub(crate) fn scoped_signals_mut(&mut self) -> &mut BTreeSet<SemanticNodeId> {
        &mut self.scoped_signals
    }
}

#[derive(Clone, Debug)]
struct SemanticSlot {
    generation: u32,
    node: Option<SemanticNode>,
    next_free: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticMutationStats {
    /// Direct semantic slots changed by the most recent operation. This excludes
    /// store-level head/tail/count metadata and nodes visited only for validation.
    pub slots_written: usize,
    /// Nodes inspected while validating a family cycle.
    pub cycle_nodes_visited: usize,
}

#[derive(Debug, Default)]
pub struct SemanticStore {
    identity: SemanticStoreIdentity,
    geometry_resources: crate::GeometryResourceArena,
    text_resources: crate::TextResourceArena,
    raster_image_resources: crate::RasterImageResourceArena,
    audio_resources: crate::AudioResourceArena,
    font_resources: crate::FontResourceArena,
    // Bounded compiler registries supply deterministic complete identities. This
    // store-local index maps those identities to one immutable retained resource;
    // semantic nodes still retain independent identity and presentation state.
    compiled_text_resources: HashMap<crate::TextCompilationIdentity, crate::TextResourceHandle>,
    compiled_text_resource_order: VecDeque<crate::TextCompilationIdentity>,
    compiled_text_resource_retained_bytes: usize,
    resource_references: SemanticResourceReferences,
    resource_retirement_candidates: SemanticResourceRetirementCandidates,
    resource_reclamation_defer_depth: usize,
    slots: Vec<SemanticSlot>,
    free_head: Option<u32>,
    live_nodes: usize,
    // Derived cardinality, maintained at allocator insertion/retirement. It lets
    // the declaration-only effect profile reject execution without scene scans.
    effect_nodes: usize,
    partial_opacity_families: usize,
    explicit_family_opacity_targets: usize,
    appearance_target_animations: usize,
    audio_clip_nodes: usize,
    scene_head: Option<SemanticNodeId>,
    scene_tail: Option<SemanticNodeId>,
    scene_nodes: usize,
    next_insertion_order: u64,
    source_nodes: HashMap<SourceIdentity, SemanticNodeId>,
    incoming_references: HashMap<SemanticNodeId, Vec<SemanticIncomingReference>>,
    table_layouts: HashMap<SemanticNodeId, SemanticTableLayout>,
    code_layouts: HashMap<SemanticNodeId, SemanticCodeLayout>,
    /// Derived index of authored inset display roles. The role on each ordinary
    /// display object remains authoritative; this bounds view discovery by active
    /// inset count rather than total semantic slots.
    inset_2d_displays: BTreeSet<SemanticNodeId>,
    last_mutation: SemanticMutationStats,
    scene_revision: crate::SceneRevision,
}

// A cloned scene is an independent authoring store. Re-namespace its resource
// references while sharing immutable payload allocations through the arena's Arc values.
impl Clone for SemanticStore {
    fn clone(&self) -> Self {
        let mut geometry_resources = self.geometry_resources.clone();
        let namespace = geometry_resources.fork_namespace();
        let mut text_resources = self.text_resources.clone();
        let text_namespace = text_resources.fork_namespace();
        text_resources.remap_geometry_handles(|handle| {
            if self.geometry_resources.get(*handle).is_some() {
                handle.arena = namespace;
            }
        });
        let mut font_resources = self.font_resources.clone();
        font_resources.fork_namespace();
        let raster_image_resources = self.raster_image_resources.clone();
        let image_namespace = raster_image_resources.namespace();
        let audio_resources = self.audio_resources.clone();
        let audio_namespace = audio_resources.namespace();
        let mut slots = self.slots.clone();
        for slot in &mut slots {
            if let Some(node) = slot.node.as_mut() {
                // A cloned store has independent member-container lifetimes.
                node.members.observation = None;
                if let SemanticNodeKind::AudioClip(state) = &mut node.kind {
                    let mut handle = state.definition().resource();
                    if self.audio_resources.get(handle).is_some() {
                        handle.arena = audio_namespace;
                        state.remap_resource(handle);
                    }
                }
                if let SemanticNodeKind::Animation(state) = &mut node.kind {
                    state.remap_image_resources(|mut handle| {
                        if self.raster_image_resources.get(handle).is_some() {
                            handle.arena = image_namespace;
                        }
                        handle
                    });
                }
                if let Some(state) = node.object_state.as_mut() {
                    state.style.remap_image_resources(|mut handle| {
                        if self.raster_image_resources.get(handle).is_some() {
                            handle.arena = image_namespace;
                        }
                        handle
                    });
                    match &mut state.content {
                        crate::SemanticObjectContent::Geometry(
                            crate::StoredGeometry::Resource(handle),
                        ) if self.geometry_resources.get(*handle).is_some() => {
                            handle.arena = namespace;
                        }
                        crate::SemanticObjectContent::Text(handle)
                            if self.text_resources.get(*handle).is_some() =>
                        {
                            handle.arena = text_namespace;
                        }
                        crate::SemanticObjectContent::Image(content)
                            if self
                                .raster_image_resources
                                .get(content.resource())
                                .is_some() =>
                        {
                            let mut handle = content.resource();
                            handle.arena = image_namespace;
                            content.remap_resource(handle);
                        }
                        _ => {}
                    }
                } else if let Some(mut style) = node.family_style().cloned() {
                    style.remap_image_resources(|mut handle| {
                        if self.raster_image_resources.get(handle).is_some() {
                            handle.arena = image_namespace;
                        }
                        handle
                    });
                    node.set_family_style(style);
                }
            }
        }
        let compiled_text_resources: HashMap<_, _> = self
            .compiled_text_resources
            .iter()
            .filter_map(|(key, handle)| {
                self.text_resources.get(*handle)?;
                let mut handle = *handle;
                handle.arena = text_namespace;
                Some((key.clone(), handle))
            })
            .collect();
        let compiled_text_resource_order = self
            .compiled_text_resource_order
            .iter()
            .filter(|key| compiled_text_resources.contains_key(*key))
            .cloned()
            .collect::<VecDeque<_>>();
        let compiled_text_resource_retained_bytes = compiled_text_resource_order
            .iter()
            .map(|identity| {
                identity.descriptor.len()
                    + identity
                        .font_contents
                        .iter()
                        .map(|font| font.len())
                        .sum::<usize>()
            })
            .sum();
        let mut cloned = Self {
            identity: SemanticStoreIdentity::default(),
            geometry_resources,
            text_resources,
            raster_image_resources,
            audio_resources,
            font_resources,
            compiled_text_resources,
            compiled_text_resource_order,
            compiled_text_resource_retained_bytes,
            resource_references: SemanticResourceReferences::default(),
            resource_retirement_candidates: SemanticResourceRetirementCandidates::default(),
            resource_reclamation_defer_depth: 0,
            slots,
            free_head: self.free_head,
            live_nodes: self.live_nodes,
            effect_nodes: self.effect_nodes,
            partial_opacity_families: self.partial_opacity_families,
            explicit_family_opacity_targets: self.explicit_family_opacity_targets,
            appearance_target_animations: self.appearance_target_animations,
            audio_clip_nodes: self.audio_clip_nodes,
            scene_head: self.scene_head,
            scene_tail: self.scene_tail,
            scene_nodes: self.scene_nodes,
            next_insertion_order: self.next_insertion_order,
            source_nodes: self.source_nodes.clone(),
            incoming_references: self.incoming_references.clone(),
            table_layouts: self.table_layouts.clone(),
            code_layouts: self
                .code_layouts
                .iter()
                .map(|(&node, layout)| {
                    let mut layout = layout.clone();
                    layout.remap_resource_namespace(namespace);
                    (node, layout)
                })
                .collect(),
            inset_2d_displays: self.inset_2d_displays.clone(),
            last_mutation: self.last_mutation,
            scene_revision: self.scene_revision,
        };
        cloned.rebuild_semantic_resource_references();
        cloned
    }
}

impl SemanticStore {
    pub fn inset_2d_views(
        &self,
    ) -> impl Iterator<Item = (SemanticNodeId, crate::SemanticInset2DViewRole)> + '_ {
        self.inset_2d_displays.iter().filter_map(|display| {
            let state = self.node(*display)?.semantic_object_state()?;
            let crate::SemanticObjectRole::Inset2DView(role) = state.role() else {
                return None;
            };
            Some((*display, role))
        })
    }

    pub(crate) fn replace_semantic_object_role(
        &mut self,
        object: SemanticNodeId,
        role: crate::SemanticObjectRole,
    ) {
        self.unregister_semantic_references_for_owner(object);
        self.inset_2d_displays.remove(&object);
        self.node_mut(object)
            .expect("validated semantic object")
            .semantic_object_state_mut()
            .expect("validated semantic object state")
            .set_role(role);
        if matches!(
            self.node(object)
                .and_then(SemanticNode::semantic_object_state)
                .map(|state| state.role()),
            Some(crate::SemanticObjectRole::Inset2DView(_))
        ) {
            self.inset_2d_displays.insert(object);
        }
        self.register_semantic_references_for_owner(object);
    }

    pub(crate) const fn next_insertion_order(&self) -> u64 {
        self.next_insertion_order
    }

    #[cfg(test)]
    pub(crate) fn set_next_insertion_order_for_test(&mut self, next: u64) {
        self.next_insertion_order = next;
    }

    /// A cloneable provenance token; cloning a store itself creates a new owner.
    pub fn identity(&self) -> SemanticStoreIdentity {
        self.identity.clone()
    }

    pub fn geometry_resources(&self) -> &crate::GeometryResourceArena {
        &self.geometry_resources
    }

    /// Intern immutable path content in this store's resource namespace.
    pub fn insert_geometry_path(
        &mut self,
        path: impl Into<std::sync::Arc<crate::VectorPath>>,
    ) -> Result<crate::GeometryResourceHandle, crate::GeometryResourceError> {
        let path = path.into();
        if !path.is_finite() {
            return Err(crate::GeometryResourceError::NonFinitePath);
        }
        Ok(self.geometry_resources.insert_path(path))
    }

    /// Admit a validated immutable mesh into this store's resource namespace.
    pub fn insert_geometry_mesh(
        &mut self,
        mesh: crate::MeshResource,
    ) -> crate::GeometryResourceHandle {
        self.geometry_resources.insert_mesh(mesh)
    }

    /// Admit a path whose finiteness was proven by the owning prepared
    /// transaction. This is crate-private so ordinary callers retain the
    /// fallible validation boundary above.
    pub(crate) fn insert_preflighted_geometry_path(
        &mut self,
        path: std::sync::Arc<crate::VectorPath>,
    ) -> crate::GeometryResourceHandle {
        self.geometry_resources.insert_path(path)
    }

    /// Make a new immutable path available to one atomic semantic publication.
    /// The callback must use a preflighted/atomic transaction: on error this
    /// discards only the unpublished resource, preserving existing handles.
    pub fn with_geometry_path<T, E>(
        &mut self,
        path: impl Into<std::sync::Arc<crate::VectorPath>>,
        publish: impl FnOnce(&mut Self, crate::GeometryResourceHandle) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<crate::GeometryResourceError>,
    {
        self.with_geometry_resources(
            [crate::GeometryResource::VectorPath(path.into())],
            |store, handles| publish(store, handles[0]),
        )
    }

    /// Admit one validated mesh for an atomic semantic publication. If the
    /// publication fails, the unpublished resource is retired with the same
    /// arena lifecycle used by path batches.
    pub fn with_geometry_mesh<T, E>(
        &mut self,
        mesh: crate::MeshResource,
        publish: impl FnOnce(&mut Self, crate::GeometryResourceHandle) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<crate::GeometryResourceError>,
    {
        self.with_geometry_resources(
            [crate::GeometryResource::Mesh(std::sync::Arc::new(mesh))],
            |store, handles| publish(store, handles[0]),
        )
    }

    /// Admit a local batch of immutable paths for one atomic transaction.
    pub fn with_geometry_paths<T, E>(
        &mut self,
        paths: impl IntoIterator<Item = crate::VectorPath>,
        publish: impl FnOnce(&mut Self, &[crate::GeometryResourceHandle]) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<crate::GeometryResourceError>,
    {
        self.with_geometry_resources(
            paths
                .into_iter()
                .map(|path| crate::GeometryResource::VectorPath(std::sync::Arc::new(path))),
            publish,
        )
    }

    /// Admit immutable path/mesh resources inside one semantic publication.
    /// Any validation or publication error releases only this unpublished batch.
    /// Mesh payloads have already passed their checked resource constructor.
    pub fn with_geometry_resources<T, E>(
        &mut self,
        resources: impl IntoIterator<Item = crate::GeometryResource>,
        publish: impl FnOnce(&mut Self, &[crate::GeometryResourceHandle]) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<crate::GeometryResourceError>,
    {
        let mut handles = Vec::new();
        let result = (|| {
            for resource in resources {
                if let crate::GeometryResource::VectorPath(path) = &resource {
                    if !path.is_finite() {
                        return Err(E::from(crate::GeometryResourceError::NonFinitePath));
                    }
                }
                handles.push(self.geometry_resources.insert(resource));
            }
            publish(self, &handles)
        })();
        if result.is_err() {
            for handle in handles {
                self.geometry_resources
                    .remove(handle.id)
                    .expect("an unpublished fresh resource remains removable");
            }
        }
        result
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a target semantic object whose authored payload is owned directly by
    /// the authoritative node. Stable painter insertion order is assigned here so
    /// frontends cannot manufacture conflicting tie-break values.
    pub fn insert_semantic_object(&mut self, mut state: SemanticObjectState) -> SemanticNodeId {
        let insertion_order = self.next_insertion_order;
        self.next_insertion_order = self
            .next_insertion_order
            .checked_add(1)
            .expect("Noon semantic insertion-order space exhausted");
        state.assign_insertion_order(insertion_order);
        let id = self.insert_kind(SemanticNodeKind::AuthoringObject);
        self.node_mut(id)
            .expect("newly inserted semantic node exists")
            .object_state = Some(state);
        if matches!(
            self.node(id)
                .and_then(SemanticNode::semantic_object_state)
                .map(|state| state.role()),
            Some(crate::SemanticObjectRole::Inset2DView(_))
        ) {
            self.inset_2d_displays.insert(id);
        }
        self.register_semantic_references_for_owner(id);
        let resource_state = self
            .node(id)
            .and_then(SemanticNode::semantic_object_state)
            .expect("newly inserted semantic object has state")
            .clone();
        self.retain_semantic_object_resources(&resource_state);
        id
    }

    /// Temporary identity-only frontend seam. New target object authoring should
    /// use `insert_semantic_object`; #61/#959 own migration/removal of this path.
    pub fn insert_authoring_object(&mut self) -> SemanticNodeId {
        self.insert_kind(SemanticNodeKind::AuthoringObject)
    }

    pub fn insert_family(&mut self) -> SemanticNodeId {
        self.insert_kind(SemanticNodeKind::Family(SemanticFamilyState::default()))
    }

    /// Allocate one content-owning family through the same object resource and
    /// insertion-order machinery, without allocating a separate geometry child.
    pub fn insert_family_with_content(&mut self, state: SemanticObjectState) -> SemanticNodeId {
        let fallback_color = state.style.family_color().unwrap_or(crate::Color::WHITE);
        self.insert_family_with_content_and_fallback(state, fallback_color)
    }

    pub(crate) fn insert_family_with_content_and_fallback(
        &mut self,
        state: SemanticObjectState,
        fallback_color: crate::Color,
    ) -> SemanticNodeId {
        let id = self.insert_semantic_object(state);
        self.node_mut(id).expect("new family node exists").kind =
            SemanticNodeKind::Family(SemanticFamilyState::ContentOwning { fallback_color });
        id
    }

    pub(crate) fn insert_semantic_signal_state(
        &mut self,
        state: SemanticSignalState,
    ) -> SemanticNodeId {
        let id = self.insert_kind(SemanticNodeKind::Signal(state));
        self.register_semantic_references_for_owner(id);
        id
    }

    pub(crate) fn insert_semantic_animation_state(
        &mut self,
        state: SemanticAnimationState,
    ) -> SemanticNodeId {
        for handle in state.image_resources() {
            self.retain_semantic_image_resource(handle);
        }
        let id = self.insert_kind(SemanticNodeKind::Animation(state));
        self.register_semantic_references_for_owner(id);
        id
    }

    /// Read the next identities from this store's allocator without consuming slots.
    /// Only a prepared transaction holding exclusive store access may rely on these.
    pub(crate) fn preview_node_allocations(&self) -> impl Iterator<Item = SemanticNodeId> + '_ {
        let mut free = self.free_head;
        let mut appended = self.slots.len();
        std::iter::from_fn(move || {
            Some(if let Some(index) = free {
                let slot = &self.slots[index as usize];
                free = slot.next_free;
                SemanticNodeId::new(index, slot.generation)
            } else {
                let index =
                    u32::try_from(appended).expect("Noon semantic node slot space exhausted");
                appended += 1;
                SemanticNodeId::new(index, 0)
            })
        })
    }

    fn insert_kind(&mut self, kind: SemanticNodeKind) -> SemanticNodeId {
        self.appearance_target_animations += usize::from(matches!(&kind,
            SemanticNodeKind::Animation(state) if matches!(state.intent(), SemanticAnimationIntent::EffectTargetTo { .. })));
        self.effect_nodes += usize::from(matches!(kind, SemanticNodeKind::Effect(_)));
        self.audio_clip_nodes += usize::from(matches!(kind, SemanticNodeKind::AudioClip(_)));
        let id = self
            .preview_node_allocations()
            .next()
            .expect("allocator has a next identity");
        let slot_index = id.slot();
        if let Some(index) = self.free_head {
            self.free_head = self.slots[index as usize].next_free.take();
        } else {
            self.slots.push(SemanticSlot {
                generation: 0,
                node: None,
                next_free: None,
            });
        }
        self.slots[slot_index as usize].node = Some(SemanticNode {
            id,
            kind,
            object_state: None,
            source_identity: None,
            source_site: None,
            scene_membership: SemanticSceneMembership::Detached,
            parents: Vec::new(),
            members: OrderedFamilyMembers::default(),
            host_updaters: Vec::new(),
            scoped_signals: BTreeSet::new(),
            foreground_members: Vec::new(),
            graph_declaration: None,
            updating_suspended: false,
            effects: None,
            scoped_audio_clips: None,
        });
        self.partial_opacity_families += usize::from(
            self.slots[slot_index as usize]
                .node
                .as_ref()
                .expect("inserted node")
                .has_partial_family_opacity(),
        );
        self.explicit_family_opacity_targets += usize::from(
            self.slots[slot_index as usize]
                .node
                .as_ref()
                .expect("inserted node")
                .has_explicit_family_opacity_target(),
        );
        self.live_nodes += 1;
        self.last_mutation = SemanticMutationStats {
            slots_written: 1,
            cycle_nodes_visited: 0,
        };
        id
    }

    pub fn node(&self, id: SemanticNodeId) -> Option<&SemanticNode> {
        let slot = self.slots.get(id.slot as usize)?;
        (slot.generation == id.generation)
            .then_some(slot.node.as_ref())
            .flatten()
    }

    pub fn node_mut(&mut self, id: SemanticNodeId) -> Option<&mut SemanticNode> {
        let slot = self.slots.get_mut(id.slot as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        slot.node.as_mut()
    }

    pub fn node_for_source(&self, source: &SourceIdentity) -> Option<SemanticNodeId> {
        self.source_nodes
            .get(source)
            .copied()
            .filter(|id| self.node(*id).is_some())
    }

    /// Return the authored Graph/DiGraph declaration attached to one family root.
    pub fn semantic_graph_declaration(
        &self,
        scope: SemanticNodeId,
    ) -> Result<Option<&SemanticGraphDeclaration>, SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        Ok(node.graph_declaration())
    }
    pub fn semantic_table_layout(
        &self,
        scope: SemanticNodeId,
    ) -> Result<Option<SemanticTableLayout>, SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        Ok(self.table_layouts.get(&scope).cloned())
    }
    pub(crate) fn replace_semantic_table_layout(
        &mut self,
        scope: SemanticNodeId,
        layout: SemanticTableLayout,
    ) -> Result<(), SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        self.unregister_semantic_references_for_owner(scope);
        self.table_layouts.insert(scope, layout);
        self.register_semantic_references_for_owner(scope);
        Ok(())
    }

    pub fn semantic_code_layout(
        &self,
        scope: SemanticNodeId,
    ) -> Result<Option<SemanticCodeLayout>, SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        Ok(self.code_layouts.get(&scope).cloned())
    }

    pub(crate) fn replace_semantic_code_layout(
        &mut self,
        scope: SemanticNodeId,
        layout: SemanticCodeLayout,
    ) -> Result<(), SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        self.unregister_semantic_references_for_owner(scope);
        self.code_layouts.insert(scope, layout);
        self.register_semantic_references_for_owner(scope);
        Ok(())
    }

    pub(crate) fn replace_semantic_graph_declaration(
        &mut self,
        scope: SemanticNodeId,
        graph: Option<SemanticGraphDeclaration>,
    ) -> Result<Option<SemanticGraphDeclaration>, SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        self.unregister_semantic_references_for_owner(scope);
        let previous = self
            .node_mut(scope)
            .expect("validated graph scope remains live")
            .replace_graph_declaration(graph);
        self.register_semantic_references_for_owner(scope);
        Ok(previous)
    }

    /// Signals explicitly included in one family-root execution scope, ordered
    /// by stable semantic identity rather than painter position.
    pub fn semantic_scoped_signals(
        &self,
        scope: SemanticNodeId,
    ) -> Result<&BTreeSet<SemanticNodeId>, SemanticStoreError> {
        let node = self
            .node(scope)
            .ok_or(SemanticStoreError::UnknownNode(scope))?;
        if !matches!(node.kind(), SemanticNodeKind::Family(_)) {
            return Err(SemanticStoreError::NotFamily(scope));
        }
        Ok(node.scoped_signals())
    }

    pub(crate) fn scope_semantic_signal(
        &mut self,
        scope: SemanticNodeId,
        signal: SemanticNodeId,
    ) -> Result<bool, SemanticStoreError> {
        if !matches!(
            self.node(scope).map(SemanticNode::kind),
            Some(SemanticNodeKind::Family(_))
        ) {
            return Err(match self.node(scope) {
                None => SemanticStoreError::UnknownNode(scope),
                Some(_) => SemanticStoreError::NotFamily(scope),
            });
        }
        if !matches!(
            self.node(signal).map(SemanticNode::kind),
            Some(SemanticNodeKind::Signal(_))
        ) {
            return Err(SemanticStoreError::UnknownNode(signal));
        }
        if self.is_semantic_signal_scoped(scope, signal) {
            return Ok(false);
        }
        let inserted = self
            .node_mut(scope)
            .expect("validated scope remains live")
            .scoped_signals_mut()
            .insert(signal);
        debug_assert!(inserted);
        self.register_semantic_scoped_signal_reference(scope, signal);
        Ok(true)
    }

    /// Record creation provenance without changing authored or effective scene state.
    pub fn record_source_site(
        &mut self,
        id: SemanticNodeId,
        line: u32,
        caller_line: u32,
    ) -> Result<(), SemanticStoreError> {
        let node = self
            .node_mut(id)
            .ok_or(SemanticStoreError::UnknownNode(id))?;
        if let Some(line) = std::num::NonZeroU32::new(line) {
            node.source_site.get_or_insert(SourceSite {
                line,
                caller_line: std::num::NonZeroU32::new(caller_line),
            });
        }
        Ok(())
    }

    pub fn source_site(&self, id: SemanticNodeId) -> Option<SourceSite> {
        self.node(id)?.source_site
    }

    pub fn set_source_identity(
        &mut self,
        id: SemanticNodeId,
        source: Option<SourceIdentity>,
    ) -> Result<(), SemanticStoreError> {
        let previous = self
            .node(id)
            .ok_or(SemanticStoreError::UnknownNode(id))?
            .source_identity
            .clone();
        if let Some(source) = &source {
            if let Some(existing) = self.node_for_source(source) {
                if existing != id {
                    return Err(SemanticStoreError::DuplicateSourceIdentity(source.clone()));
                }
            }
        }
        if let Some(previous) = previous {
            self.source_nodes.remove(&previous);
        }
        if let Some(source) = &source {
            self.source_nodes.insert(source.clone(), id);
        }
        self.node_mut(id)
            .expect("node existence validated above")
            .source_identity = source;
        self.last_mutation = SemanticMutationStats {
            slots_written: 1,
            cycle_nodes_visited: 0,
        };
        Ok(())
    }

    /// Attach an existing semantic node as the last authored top-level scene root.
    ///
    /// Identity, source identity and family relationships are preserved. The
    /// operation writes only this node and the former tail node, if any.
    pub fn attach_to_scene(&mut self, id: SemanticNodeId) -> Result<bool, SemanticStoreError> {
        if matches!(
            self.node(id).map(SemanticNode::kind),
            Some(SemanticNodeKind::AudioClip(_))
        ) {
            return Err(SemanticStoreError::AudioClipCannotBeMember(id));
        }
        if matches!(
            self.node(id).map(SemanticNode::kind),
            Some(SemanticNodeKind::Effect(_))
        ) {
            return Err(SemanticStoreError::EffectCannotBeMember(id));
        }
        let membership = self
            .node(id)
            .ok_or(SemanticStoreError::UnknownNode(id))?
            .scene_membership;
        if !matches!(membership, SemanticSceneMembership::Detached) {
            self.last_mutation = SemanticMutationStats::default();
            return Ok(false);
        }

        let previous = self.scene_tail;
        if let Some(previous_id) = previous {
            let previous_node = self
                .node_mut(previous_id)
                .expect("scene tail must reference a live semantic node");
            match &mut previous_node.scene_membership {
                SemanticSceneMembership::Attached { next, .. } => {
                    debug_assert!(next.is_none());
                    *next = Some(id);
                }
                SemanticSceneMembership::Detached => {
                    unreachable!("scene tail cannot reference a detached semantic node")
                }
            }
        } else {
            debug_assert!(self.scene_head.is_none());
            self.scene_head = Some(id);
        }

        self.node_mut(id)
            .expect("node existence validated above")
            .scene_membership = SemanticSceneMembership::Attached {
            previous,
            next: None,
        };
        self.scene_tail = Some(id);
        self.scene_nodes += 1;
        self.last_mutation = SemanticMutationStats {
            slots_written: 1 + (previous.is_some() as usize),
            cycle_nodes_visited: 0,
        };
        Ok(true)
    }

    /// Detach an existing semantic node from authored top-level scene membership.
    ///
    /// The handle remains valid and can later be re-attached. Only the node and
    /// its immediate root-order neighbors are written.
    pub fn detach_from_scene(&mut self, id: SemanticNodeId) -> Result<bool, SemanticStoreError> {
        let membership = self
            .node(id)
            .ok_or(SemanticStoreError::UnknownNode(id))?
            .scene_membership;
        let SemanticSceneMembership::Attached { previous, next } = membership else {
            self.last_mutation = SemanticMutationStats::default();
            return Ok(false);
        };

        if let Some(previous_id) = previous {
            let previous_node = self
                .node_mut(previous_id)
                .expect("scene previous link must reference a live semantic node");
            match &mut previous_node.scene_membership {
                SemanticSceneMembership::Attached {
                    next: previous_next,
                    ..
                } => {
                    debug_assert_eq!(*previous_next, Some(id));
                    *previous_next = next;
                }
                SemanticSceneMembership::Detached => {
                    unreachable!("attached node cannot have a detached previous root")
                }
            }
        } else {
            debug_assert_eq!(self.scene_head, Some(id));
            self.scene_head = next;
        }

        if let Some(next_id) = next {
            let next_node = self
                .node_mut(next_id)
                .expect("scene next link must reference a live semantic node");
            match &mut next_node.scene_membership {
                SemanticSceneMembership::Attached {
                    previous: next_previous,
                    ..
                } => {
                    debug_assert_eq!(*next_previous, Some(id));
                    *next_previous = previous;
                }
                SemanticSceneMembership::Detached => {
                    unreachable!("attached node cannot have a detached next root")
                }
            }
        } else {
            debug_assert_eq!(self.scene_tail, Some(id));
            self.scene_tail = previous;
        }

        self.node_mut(id)
            .expect("node existence validated above")
            .scene_membership = SemanticSceneMembership::Detached;
        self.scene_nodes -= 1;
        if self.scene_nodes == 0 {
            debug_assert!(self.scene_head.is_none());
            debug_assert!(self.scene_tail.is_none());
        }
        self.last_mutation = SemanticMutationStats {
            slots_written: 1 + (previous.is_some() as usize) + (next.is_some() as usize),
            cycle_nodes_visited: 0,
        };
        Ok(true)
    }

    /// Replace one attached scene root with detached semantic nodes in place.
    ///
    /// This is a crate-private storage primitive for shared scene operations. It
    /// preserves the old root's exact position and writes only that root, the
    /// replacement nodes, and its immediate outside neighbors. Family links,
    /// source identity, node identity, and authored object state are unchanged.
    pub(crate) fn replace_scene_root_with_detached(
        &mut self,
        root: SemanticNodeId,
        replacements: &[SemanticNodeId],
    ) -> usize {
        let membership = self
            .node(root)
            .expect("scene-root splice requires a live root")
            .scene_membership;
        let SemanticSceneMembership::Attached { previous, next } = membership else {
            panic!("scene-root splice requires an attached root");
        };

        let mut seen = HashSet::with_capacity(replacements.len());
        for replacement in replacements.iter().copied() {
            assert_ne!(
                replacement, root,
                "scene-root splice cannot reinsert its root"
            );
            let node = self
                .node(replacement)
                .expect("scene-root splice replacement must be live");
            assert!(
                matches!(node.scene_membership, SemanticSceneMembership::Detached),
                "scene-root splice replacement must be detached"
            );
            assert!(
                seen.insert(replacement),
                "scene-root splice replacements must be unique"
            );
        }

        let first = replacements.first().copied();
        let last = replacements.last().copied();

        if let Some(previous_id) = previous {
            let previous_node = self
                .node_mut(previous_id)
                .expect("scene previous link must reference a live semantic node");
            match &mut previous_node.scene_membership {
                SemanticSceneMembership::Attached {
                    next: previous_next,
                    ..
                } => {
                    *previous_next = first.or(next);
                }
                SemanticSceneMembership::Detached => {
                    unreachable!("attached root cannot have a detached previous root")
                }
            }
        } else {
            debug_assert_eq!(self.scene_head, Some(root));
            self.scene_head = first.or(next);
        }

        if let Some(next_id) = next {
            let next_node = self
                .node_mut(next_id)
                .expect("scene next link must reference a live semantic node");
            match &mut next_node.scene_membership {
                SemanticSceneMembership::Attached {
                    previous: next_previous,
                    ..
                } => {
                    *next_previous = last.or(previous);
                }
                SemanticSceneMembership::Detached => {
                    unreachable!("attached root cannot have a detached next root")
                }
            }
        } else {
            debug_assert_eq!(self.scene_tail, Some(root));
            self.scene_tail = last.or(previous);
        }

        for (index, replacement) in replacements.iter().copied().enumerate() {
            let replacement_previous = if index == 0 {
                previous
            } else {
                Some(replacements[index - 1])
            };
            let replacement_next = if index + 1 == replacements.len() {
                next
            } else {
                Some(replacements[index + 1])
            };
            self.node_mut(replacement)
                .expect("scene-root splice replacement validated above")
                .scene_membership = SemanticSceneMembership::Attached {
                previous: replacement_previous,
                next: replacement_next,
            };
        }

        self.node_mut(root)
            .expect("scene-root splice root validated above")
            .scene_membership = SemanticSceneMembership::Detached;
        self.scene_nodes = self.scene_nodes - 1 + replacements.len();
        if self.scene_nodes == 0 {
            debug_assert!(self.scene_head.is_none());
            debug_assert!(self.scene_tail.is_none());
        }

        let slots_written =
            1 + replacements.len() + (previous.is_some() as usize) + (next.is_some() as usize);
        self.last_mutation = SemanticMutationStats {
            slots_written,
            cycle_nodes_visited: 0,
        };
        slots_written
    }

    /// Iterate current top-level authored scene roots in deterministic authored order.
    pub fn scene_roots(&self) -> impl Iterator<Item = SemanticNodeId> + '_ {
        std::iter::successors(self.scene_head, move |id| {
            self.node(*id).and_then(SemanticNode::scene_next)
        })
    }

    pub const fn scene_root_count(&self) -> usize {
        self.scene_nodes
    }

    /// Check one direct family edge without materializing or scanning its ordered members.
    pub fn is_direct_member(
        &self,
        family: SemanticNodeId,
        member: SemanticNodeId,
    ) -> Result<bool, SemanticStoreError> {
        let family_id = family;
        let family = self
            .node(family_id)
            .ok_or(SemanticStoreError::UnknownNode(family_id))?;
        if !family.can_own_members() {
            return Err(SemanticStoreError::NotFamily(family_id));
        }
        if self.node(member).is_none() {
            return Err(SemanticStoreError::UnknownNode(member));
        }
        Ok(family.members.contains(member))
    }

    /// Add an ordered family edge. A member may belong to multiple families.
    ///
    /// Direct duplicate lookup and ordered append are O(1); cycle validation is
    /// proportional to the affected reachable family subgraph.
    pub fn add_member(
        &mut self,
        family: SemanticNodeId,
        member: SemanticNodeId,
    ) -> Result<(), SemanticStoreError> {
        if !self.node(family).is_some_and(SemanticNode::can_own_members) {
            return Err(SemanticStoreError::NotFamily(family));
        }
        if self.node(member).is_none() {
            return Err(SemanticStoreError::UnknownNode(member));
        }
        if matches!(
            self.node(member).map(SemanticNode::kind),
            Some(SemanticNodeKind::AudioClip(_))
        ) {
            return Err(SemanticStoreError::AudioClipCannotBeMember(member));
        }
        if matches!(
            self.node(member).map(SemanticNode::kind),
            Some(SemanticNodeKind::Effect(_))
        ) {
            return Err(SemanticStoreError::EffectCannotBeMember(member));
        }
        if family == member {
            return Err(SemanticStoreError::FamilyCycle { family, member });
        }
        if self
            .node(family)
            .expect("family validated above")
            .members
            .contains(member)
        {
            self.last_mutation = SemanticMutationStats::default();
            return Ok(());
        }

        let (creates_cycle, visited) = self.reaches(member, family);
        if creates_cycle {
            self.last_mutation = SemanticMutationStats {
                slots_written: 0,
                cycle_nodes_visited: visited,
            };
            return Err(SemanticStoreError::FamilyCycle { family, member });
        }

        let inserted = self
            .node_mut(family)
            .expect("family validated above")
            .members
            .push(member);
        debug_assert!(inserted);
        self.node_mut(member)
            .expect("member validated above")
            .parents
            .push(family);
        self.last_mutation = SemanticMutationStats {
            slots_written: 2,
            cycle_nodes_visited: visited,
        };
        Ok(())
    }

    /// Remove one direct family edge without scanning unrelated siblings.
    pub fn remove_member(
        &mut self,
        family: SemanticNodeId,
        member: SemanticNodeId,
    ) -> Result<bool, SemanticStoreError> {
        if !self.node(family).is_some_and(SemanticNode::can_own_members) {
            return Err(SemanticStoreError::NotFamily(family));
        }
        if self.node(member).is_none() {
            return Err(SemanticStoreError::UnknownNode(member));
        }
        let removed = self
            .node_mut(family)
            .expect("family validated above")
            .members
            .remove(member);
        if !removed {
            self.last_mutation = SemanticMutationStats::default();
            return Ok(false);
        }
        let parents = &mut self
            .node_mut(member)
            .expect("member validated above")
            .parents;
        if let Some(position) = parents.iter().position(|id| *id == family) {
            parents.remove(position);
        }
        self.last_mutation = SemanticMutationStats {
            slots_written: 2,
            cycle_nodes_visited: 0,
        };
        Ok(true)
    }

    /// Reorder one direct family member without changing membership or parent edges.
    ///
    /// `Some(anchor)` moves `member` immediately before the anchor. `None` moves
    /// the member to the tail. Identity validation and link rewiring are O(1) and
    /// only the family's authoritative order is mutated.
    pub fn reorder_member(
        &mut self,
        family: SemanticNodeId,
        member: SemanticNodeId,
        before: Option<SemanticNodeId>,
    ) -> Result<bool, SemanticStoreError> {
        if !self.node(family).is_some_and(SemanticNode::can_own_members) {
            return Err(SemanticStoreError::NotFamily(family));
        }
        if self.node(member).is_none() {
            return Err(SemanticStoreError::UnknownNode(member));
        }
        let members = &self.node(family).expect("family validated above").members;
        if !members.contains(member) {
            return Err(SemanticStoreError::NotFamilyMember { family, member });
        }
        if let Some(anchor) = before {
            if self.node(anchor).is_none() {
                return Err(SemanticStoreError::UnknownNode(anchor));
            }
            if !members.contains(anchor) {
                return Err(SemanticStoreError::NotFamilyMember {
                    family,
                    member: anchor,
                });
            }
        }

        let changed = self
            .node_mut(family)
            .expect("family validated above")
            .members
            .move_before(member, before);
        self.last_mutation = if changed {
            SemanticMutationStats {
                slots_written: 1,
                cycle_nodes_visited: 0,
            }
        } else {
            SemanticMutationStats::default()
        };
        Ok(changed)
    }

    /// Remove a node without renumbering any unrelated semantic identity.
    ///
    /// Attached root membership is removed locally first. Remaining work is
    /// proportional to this node's direct parent/member relationships plus free-list
    /// bookkeeping; family sibling lists are never scanned for this removal.
    pub fn remove_node(&mut self, id: SemanticNodeId) -> Result<SemanticNode, SemanticStoreError> {
        let node = self
            .node(id)
            .ok_or(SemanticStoreError::UnknownNode(id))?
            .clone();
        let mut writes = 0;
        for clip in node.scoped_audio_clips() {
            if self.node(clip).is_some() {
                self.remove_node(clip)?;
                writes += self.last_mutation.slots_written;
            }
        }
        if let Some(clip) = node.semantic_audio_clip_state() {
            self.unlink_audio_clip(id, clip.scope());
            writes += usize::from(self.node(clip.scope()).is_some());
            self.release_semantic_audio_resource(clip.definition().resource());
        }
        for &effect in node.effect_ids() {
            if self.node(effect).is_some() {
                self.remove_node(effect)?;
                writes += self.last_mutation.slots_written;
            }
        }
        if let Some(effect) = node.semantic_effect_state() {
            self.unlink_effect(id, effect.owner());
            writes += usize::from(self.node(effect.owner()).is_some());
        }
        self.unregister_semantic_references_for_owner(id);

        if node.is_scene_owned() {
            self.detach_from_scene(id)?;
            writes += self.last_mutation.slots_written;
        }

        for parent in node.parents.iter().copied() {
            if let Some(parent_node) = self.node_mut(parent) {
                let removed = parent_node.members.remove(id);
                debug_assert!(removed);
                writes += 1;
            }
        }
        for member in node.members.iter() {
            if let Some(member_node) = self.node_mut(member) {
                member_node.parents.retain(|parent| *parent != id);
                writes += 1;
            }
        }
        if let Some(source) = &node.source_identity {
            self.source_nodes.remove(source);
        }
        self.inset_2d_displays.remove(&id);
        self.incoming_references.remove(&id);
        self.table_layouts.remove(&id);
        self.code_layouts.remove(&id);

        if let SemanticNodeKind::Animation(state) = node.kind() {
            for handle in state.image_resources() {
                self.release_semantic_image_resource(handle);
            }
        }
        if let Some(state) = node.semantic_object_state() {
            self.release_semantic_object_resources(state);
        } else if let Some(style) = node.family_style() {
            self.release_semantic_style_resources(style);
        }

        let slot = &mut self.slots[id.slot as usize];
        let removed = slot.node.take().expect("node existence validated above");
        self.partial_opacity_families -= usize::from(removed.has_partial_family_opacity());
        self.explicit_family_opacity_targets -=
            usize::from(removed.has_explicit_family_opacity_target());
        self.appearance_target_animations -= usize::from(matches!(&removed.kind,
            SemanticNodeKind::Animation(state) if matches!(state.intent(), SemanticAnimationIntent::EffectTargetTo { .. })));
        self.effect_nodes -= usize::from(matches!(removed.kind, SemanticNodeKind::Effect(_)));
        self.audio_clip_nodes -=
            usize::from(matches!(removed.kind, SemanticNodeKind::AudioClip(_)));
        slot.generation = slot
            .generation
            .checked_add(1)
            .expect("Noon semantic node generation space exhausted");
        slot.next_free = self.free_head;
        self.free_head = Some(id.slot);
        self.live_nodes -= 1;
        writes += 1;
        self.last_mutation = SemanticMutationStats {
            slots_written: writes,
            cycle_nodes_visited: 0,
        };
        self.reclaim_semantic_resource_candidates();
        Ok(removed)
    }

    fn reaches(&self, start: SemanticNodeId, target: SemanticNodeId) -> (bool, usize) {
        let mut stack = vec![start];
        let mut seen = HashSet::new();
        let mut visited = 0;
        while let Some(current) = stack.pop() {
            if !seen.insert(current) {
                continue;
            }
            visited += 1;
            if current == target {
                return (true, visited);
            }
            if let Some(node) = self.node(current) {
                stack.extend(node.members.iter());
            }
        }
        (false, visited)
    }

    pub fn len(&self) -> usize {
        self.live_nodes
    }

    pub fn is_empty(&self) -> bool {
        self.live_nodes == 0
    }

    pub fn slot_capacity(&self) -> usize {
        self.slots.len()
    }

    /// Revision of the last coherently published authoritative semantic transaction.
    ///
    /// Direct storage-building helpers intentionally do not advance this clock;
    /// `SemanticMutationTransaction::apply` is the publication boundary and calls
    /// publishes once after complete preflight/commit. Mutation work counters are
    /// independent of publication and may be updated by nested storage helpers.
    pub const fn scene_revision(&self) -> crate::SceneRevision {
        self.scene_revision
    }

    pub const fn last_mutation_stats(&self) -> SemanticMutationStats {
        self.last_mutation
    }

    pub(crate) fn set_last_mutation_writes(&mut self, slots_written: usize) {
        self.last_mutation = SemanticMutationStats {
            slots_written,
            cycle_nodes_visited: 0,
        };
    }

    pub(crate) fn publish_scene_revision(&mut self, revision: crate::SceneRevision) {
        self.scene_revision = revision;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticStoreError {
    UnknownNode(SemanticNodeId),
    NotFamily(SemanticNodeId),
    NotEffect(SemanticNodeId),
    EffectCannotBeMember(SemanticNodeId),
    NotAudioClip(SemanticNodeId),
    AudioClipCannotBeMember(SemanticNodeId),
    NotFamilyMember {
        family: SemanticNodeId,
        member: SemanticNodeId,
    },
    FamilyCycle {
        family: SemanticNodeId,
        member: SemanticNodeId,
    },
    FamilyMultiplicityOverflow(SemanticNodeId),
    DuplicateSourceIdentity(SourceIdentity),
}

impl std::fmt::Display for SemanticStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownNode(id) => write!(
                formatter,
                "unknown semantic node {}:{}",
                id.slot(),
                id.generation()
            ),
            Self::NotEffect(id) => write!(formatter, "semantic node {id:?} is not an effect"),
            Self::NotAudioClip(id) => {
                write!(formatter, "semantic node {id:?} is not an audio clip")
            }
            Self::AudioClipCannotBeMember(id) => {
                write!(formatter, "audio clip {id:?} is not painter membership")
            }
            Self::EffectCannotBeMember(id) => {
                write!(formatter, "effect {id:?} is not painter membership")
            }
            Self::NotFamily(id) => write!(
                formatter,
                "semantic node {}:{} is not a family",
                id.slot(),
                id.generation()
            ),
            Self::NotFamilyMember { family, member } => write!(
                formatter,
                "semantic node {}:{} is not a direct member of family {}:{}",
                member.slot(),
                member.generation(),
                family.slot(),
                family.generation()
            ),
            Self::FamilyCycle { family, member } => write!(
                formatter,
                "adding semantic node {}:{} to family {}:{} would create a cycle",
                member.slot(),
                member.generation(),
                family.slot(),
                family.generation()
            ),
            Self::DuplicateSourceIdentity(source) => {
                write!(formatter, "duplicate semantic source identity {source:?}")
            }
            Self::FamilyMultiplicityOverflow(root) => {
                write!(
                    formatter,
                    "family {root:?} has more than u64::MAX paths to a member"
                )
            }
        }
    }
}

impl std::error::Error for SemanticStoreError {}

#[cfg(test)]
mod tests {
    use crate::StoredGeometry;

    use super::*;

    fn triangle_mesh() -> crate::MeshResource {
        crate::MeshResource::new(
            vec![
                crate::SemanticVec3::ZERO,
                crate::SemanticVec3::new(1.0, 0.0, 0.0),
                crate::SemanticVec3::new(0.0, 1.0, 0.0),
            ],
            None,
            vec![0, 1, 2],
        )
        .unwrap()
    }

    #[test]
    fn failed_mesh_object_publication_retires_the_unpublished_resource() {
        let mut store = SemanticStore::new();
        let before_resources = store.geometry_resources().len();
        let before_nodes = store.len();
        let result = store.with_geometry_mesh(triangle_mesh(), |store, handle| {
            let mut transaction = crate::SemanticMutationTransaction::new();
            transaction
                .add_node(crate::SemanticNodeCreation::object(
                    SemanticObjectState::new(StoredGeometry::Resource(handle)),
                ))
                .add_node(crate::SemanticNodeCreation::object(
                    SemanticObjectState::new(StoredGeometry::Circle { radius: f32::NAN }),
                ));
            transaction
                .apply(store)
                .map(|_| ())
                .map_err(|_| crate::GeometryResourceError::UnknownResource(handle.id))
        });

        assert!(result.is_err());
        assert_eq!(store.geometry_resources().len(), before_resources);
        assert_eq!(store.len(), before_nodes);
    }

    #[test]
    fn mesh_admission_rejects_invalid_data_before_consuming_resources() {
        let before = 0;
        assert_eq!(
            crate::MeshResource::new(
                vec![crate::SemanticVec3::new(f64::INFINITY, 0.0, 0.0)],
                None,
                vec![0, 0, 0],
            ),
            Err(crate::MeshResourceError::NonFinitePosition)
        );
        let store = SemanticStore::new();
        assert_eq!(store.geometry_resources().len(), before);
    }

    #[test]
    fn cloned_mesh_resource_refs_are_remapped_and_share_the_immutable_arc() {
        let mut store = SemanticStore::new();
        let handle = store.insert_geometry_mesh(triangle_mesh());
        let node = store
            .insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(handle)));
        let cloned = store.clone();
        let Some(StoredGeometry::Resource(cloned_handle)) = cloned
            .semantic_object_state_checked(node)
            .unwrap()
            .content
            .geometry()
        else {
            panic!("mesh resource object content")
        };
        assert_ne!(handle.arena, cloned_handle.arena);
        assert!(cloned.geometry_resources().get(handle).is_none());
        let crate::GeometryResource::Mesh(original) =
            store.geometry_resources().get(handle).unwrap()
        else {
            panic!("expected mesh")
        };
        let crate::GeometryResource::Mesh(copy) =
            cloned.geometry_resources().get(cloned_handle).unwrap()
        else {
            panic!("expected mesh")
        };
        assert!(std::sync::Arc::ptr_eq(original, copy));
    }

    #[test]
    fn stale_and_foreign_mesh_handles_are_rejected_for_object_publication() {
        let mut store = SemanticStore::new();
        let live = store.insert_geometry_mesh(triangle_mesh());
        let stale = crate::GeometryResourceHandle {
            version: live.version + 1,
            ..live
        };
        let mut foreign_store = SemanticStore::new();
        let foreign = foreign_store.insert_geometry_mesh(triangle_mesh());
        assert_eq!((live.id, live.version), (foreign.id, foreign.version));
        assert_ne!(live.arena, foreign.arena);

        for handle in [stale, foreign] {
            let mut transaction = crate::SemanticMutationTransaction::new();
            transaction.add_node(crate::SemanticNodeCreation::object(
                SemanticObjectState::new(StoredGeometry::Resource(handle)),
            ));
            assert!(transaction.apply(&mut store).is_err());
        }
        assert!(store.geometry_resources().get(live).is_some());
    }

    #[test]
    fn mesh_resources_are_reclaimed_after_object_replacement_or_deletion() {
        let mut store = SemanticStore::new();
        let replaced = store.insert_geometry_mesh(triangle_mesh());
        let mut add = crate::SemanticMutationTransaction::new();
        add.add_node(crate::SemanticNodeCreation::object(
            SemanticObjectState::new(StoredGeometry::Resource(replaced)),
        ));
        let added = add.apply(&mut store).unwrap();
        let crate::SemanticMutationImpact::NodeAdded { node: first } = added.impacts()[0] else {
            panic!("expected node")
        };

        let mut replace = crate::SemanticMutationTransaction::new();
        replace.replace_content(first, StoredGeometry::Circle { radius: 1.0 });
        replace.apply(&mut store).unwrap();
        assert!(store.geometry_resources().get(replaced).is_none());

        let deleted = store.insert_geometry_mesh(triangle_mesh());
        let mut add = crate::SemanticMutationTransaction::new();
        add.add_node(crate::SemanticNodeCreation::object(
            SemanticObjectState::new(StoredGeometry::Resource(deleted)),
        ));
        let added = add.apply(&mut store).unwrap();
        let crate::SemanticMutationImpact::NodeAdded { node: second } = added.impacts()[0] else {
            panic!("expected node")
        };
        store.remove_node(second).unwrap();
        assert!(store.geometry_resources().get(deleted).is_none());
    }

    #[test]
    fn resources_are_store_scoped_and_clones_share_only_immutable_payloads() {
        use crate::{
            FontFaceIdentity, GeometryResource, Rect, SemanticObjectContent, StoredGeometry,
            TextResource, TextSourceKind, Vec2, VectorPath,
        };
        use std::sync::Arc;
        let mut first = SemanticStore::new();
        let mut second = SemanticStore::new();
        let a = first.insert_geometry_path(VectorPath::new()).unwrap();
        let b = second.insert_geometry_path(VectorPath::new()).unwrap();
        assert_eq!((a.id, a.version), (b.id, b.version));
        assert_ne!(a.arena, b.arena);
        assert!(first.geometry_resources().get(b).is_none());
        assert!(second.geometry_resources().get(a).is_none());
        let node =
            first.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(a)));
        // The low-level store fixture can contain invalid state; cloning must not legitimize it.
        let foreign =
            first.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Resource(b)));
        let text = first
            .text_resources
            .insert(TextResource {
                source: Arc::from(""),
                kind: TextSourceKind::Plain,
                runs: Arc::from([]),
                vector_items: Arc::from([]),
                render_items: Arc::from([]),
                parts: Arc::from([]),
                bounds: Rect::new(Vec2::ZERO, Vec2::ZERO).into(),
                baseline: 0.0,
                layout_artifact: None,
            })
            .unwrap();
        let text_node = first.insert_semantic_object(SemanticObjectState::new(text));
        let face = FontFaceIdentity {
            family: Arc::from("Test Sans"),
            face_key: Arc::from("test-sans"),
            face_index: 0,
            variation_key: Arc::from(""),
        };
        let font = first
            .font_resources
            .intern_face(&face, Arc::<[u8]>::from([1, 2, 3]))
            .unwrap();
        let cloned = first.clone();
        let Some(StoredGeometry::Resource(c)) = cloned
            .semantic_object_state_checked(node)
            .unwrap()
            .content
            .geometry()
        else {
            panic!("resource content")
        };
        assert_ne!(a.arena, c.arena);
        assert!(cloned.geometry_resources().get(a).is_none());
        let GeometryResource::VectorPath(original) = first.geometry_resources().get(a).unwrap()
        else {
            panic!("expected path")
        };
        let GeometryResource::VectorPath(copied) = cloned.geometry_resources().get(c).unwrap()
        else {
            panic!("expected path")
        };
        assert!(Arc::ptr_eq(original, copied));
        assert_eq!(
            cloned
                .semantic_object_state_checked(foreign)
                .unwrap()
                .content,
            SemanticObjectContent::from(StoredGeometry::Resource(b))
        );
        assert!(cloned.geometry_resources().get(b).is_none());
        let SemanticObjectContent::Text(cloned_text) = cloned
            .semantic_object_state_checked(text_node)
            .unwrap()
            .content
        else {
            panic!("text resource content")
        };
        assert_ne!(text.arena, cloned_text.arena);
        assert!(first.text_resources().get(cloned_text).is_none());
        assert!(cloned.text_resources().get(text).is_none());
        assert!(Arc::ptr_eq(
            &first.text_resources().get_shared(text).unwrap(),
            &cloned.text_resources().get_shared(cloned_text).unwrap(),
        ));
        let cloned_font = cloned.font_resources().handle_for_face(&face).unwrap();
        assert_ne!(font.arena, cloned_font.arena);
        assert!(first.font_resources().get(cloned_font).is_none());
        assert!(cloned.font_resources().get(font).is_none());
        assert!(Arc::ptr_eq(
            &first.font_resources().get_shared(font).unwrap(),
            &cloned.font_resources().get_shared(cloned_font).unwrap(),
        ));
    }

    fn object() -> SemanticObjectState {
        SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 })
    }

    #[test]
    fn authoring_objects_have_stable_shared_family_identity() {
        let mut store = SemanticStore::new();
        let first = store.insert_authoring_object();
        let second = store.insert_authoring_object();
        let family = store.insert_family();
        let alias = store.insert_family();

        store.add_member(family, first).unwrap();
        store.add_member(family, second).unwrap();
        store.add_member(alias, first).unwrap();
        assert_eq!(store.node(family).unwrap().members(), vec![first, second]);
        assert_eq!(store.node(first).unwrap().parents(), &[family, alias]);

        store.add_member(family, first).unwrap();
        assert_eq!(store.node(family).unwrap().members(), vec![first, second]);
        assert_eq!(store.node(first).unwrap().parents(), &[family, alias]);

        assert!(store.remove_member(family, first).unwrap());
        assert_eq!(store.node(family).unwrap().members(), vec![second]);
        assert_eq!(store.node(first).unwrap().parents(), &[alias]);
        assert!(!store.remove_member(family, first).unwrap());
    }

    #[test]
    fn scene_membership_order_is_authoritative_and_local() {
        let mut store = SemanticStore::new();
        let a = store.insert_authoring_object();
        let b = store.insert_authoring_object();
        let c = store.insert_authoring_object();

        assert_eq!(store.scene_root_count(), 0);
        assert!(store.scene_roots().next().is_none());

        assert!(store.attach_to_scene(a).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 1);
        assert!(store.attach_to_scene(b).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        assert!(store.attach_to_scene(c).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        assert_eq!(store.scene_roots().collect::<Vec<_>>(), vec![a, b, c]);

        assert!(store.detach_from_scene(b).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 3);
        assert_eq!(store.scene_roots().collect::<Vec<_>>(), vec![a, c]);

        assert!(store.attach_to_scene(b).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        assert_eq!(store.scene_roots().collect::<Vec<_>>(), vec![a, c, b]);
        assert_eq!(store.node(b).unwrap().id(), b);

        assert!(!store.attach_to_scene(b).unwrap());
        assert_eq!(
            store.last_mutation_stats(),
            SemanticMutationStats::default()
        );
        let detached = store.insert_authoring_object();
        assert!(!store.detach_from_scene(detached).unwrap());
        assert_eq!(
            store.last_mutation_stats(),
            SemanticMutationStats::default()
        );
    }

    #[test]
    fn detached_scene_lifecycle_preserves_semantic_identity_and_family_links() {
        let mut store = SemanticStore::new();
        let family = store.insert_family();
        let child = store.insert_authoring_object();
        let source = SourceIdentity::ExplicitKey("child".into());
        store
            .set_source_identity(child, Some(source.clone()))
            .unwrap();
        store.add_member(family, child).unwrap();

        assert_eq!(
            store.node(child).unwrap().residency(),
            SemanticNodeResidency::Detached
        );
        assert!(store.attach_to_scene(child).unwrap());
        assert_eq!(
            store.node(child).unwrap().residency(),
            SemanticNodeResidency::SceneOwned
        );

        assert!(store.detach_from_scene(child).unwrap());
        assert_eq!(store.node(child).unwrap().id(), child);
        assert_eq!(store.node(child).unwrap().parents(), &[family]);
        assert_eq!(store.node(family).unwrap().members(), vec![child]);
        assert_eq!(store.node_for_source(&source), Some(child));

        assert!(store.attach_to_scene(child).unwrap());
        assert_eq!(store.node(child).unwrap().id(), child);
        assert_eq!(store.scene_roots().collect::<Vec<_>>(), vec![child]);
    }

    #[test]
    fn deletion_does_not_renumber_unrelated_semantic_handles() {
        let mut store = SemanticStore::new();
        let ids = (0..100_000)
            .map(|_| store.insert_semantic_object(object()))
            .collect::<Vec<_>>();
        let tail = ids[99_999];
        store.remove_node(ids[10]).unwrap();
        assert_eq!(store.node(tail).unwrap().id(), tail);
        assert_eq!(store.last_mutation_stats().slots_written, 1);
        assert_eq!(store.len(), 99_999);
    }

    #[test]
    fn attach_detach_cost_does_not_scale_with_unrelated_nodes() {
        let mut store = SemanticStore::new();
        let roots = (0..10_000)
            .map(|_| store.insert_authoring_object())
            .collect::<Vec<_>>();
        let target = roots[5_000];

        store.attach_to_scene(roots[0]).unwrap();
        store.attach_to_scene(target).unwrap();
        store.attach_to_scene(roots[9_999]).unwrap();

        assert!(store.detach_from_scene(target).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 3);
        assert!(store.attach_to_scene(target).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 2);
    }

    #[test]
    fn family_member_removal_does_not_scan_unrelated_siblings() {
        let mut store = SemanticStore::new();
        let family = store.insert_family();
        let members = (0..10_000)
            .map(|_| store.insert_authoring_object())
            .collect::<Vec<_>>();
        for member in members.iter().copied() {
            store.add_member(family, member).unwrap();
        }
        let target = members[5_000];

        assert!(store.remove_member(family, target).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        assert_eq!(store.node(family).unwrap().member_count(), 9_999);
        assert!(!store.node(family).unwrap().members().contains(&target));

        store.add_member(family, target).unwrap();
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        let ordered = store.node(family).unwrap().members();
        assert_eq!(ordered.last(), Some(&target));
    }

    #[test]
    fn family_member_reorder_is_one_slot_local() {
        let mut store = SemanticStore::new();
        let family = store.insert_family();
        let members = (0..10_000)
            .map(|_| store.insert_authoring_object())
            .collect::<Vec<_>>();
        for member in members.iter().copied() {
            store.add_member(family, member).unwrap();
        }
        let target = members[5_000];
        let anchor = members[10];
        let parents_before = store.node(target).unwrap().parents().to_vec();

        assert!(store.reorder_member(family, target, Some(anchor)).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 1);
        assert_eq!(store.node(target).unwrap().parents(), parents_before);
        let ordered = store.node(family).unwrap().members();
        let anchor_index = ordered.iter().position(|id| *id == anchor).unwrap();
        assert_eq!(ordered[anchor_index - 1], target);

        assert!(!store.reorder_member(family, target, Some(anchor)).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 0);
        assert!(store.reorder_member(family, target, None).unwrap());
        assert_eq!(store.last_mutation_stats().slots_written, 1);
        assert_eq!(store.node(family).unwrap().members().last(), Some(&target));
    }

    #[test]
    fn deleting_member_from_large_family_is_local() {
        let mut store = SemanticStore::new();
        let family = store.insert_family();
        let members = (0..10_000)
            .map(|_| store.insert_authoring_object())
            .collect::<Vec<_>>();
        for member in members.iter().copied() {
            store.add_member(family, member).unwrap();
        }
        let target = members[5_000];

        store.remove_node(target).unwrap();
        assert_eq!(store.last_mutation_stats().slots_written, 2);
        assert_eq!(store.node(family).unwrap().member_count(), 9_999);
        assert!(store.node(target).is_none());
        assert!(!store.node(family).unwrap().members().contains(&target));
    }

    #[test]
    fn reused_slot_invalidates_stale_generation_for_all_lifecycle_operations() {
        let mut store = SemanticStore::new();
        let first = store.insert_semantic_object(object());
        store.attach_to_scene(first).unwrap();
        store.remove_node(first).unwrap();
        let second = store.insert_semantic_object(object());

        assert_eq!(first.slot(), second.slot());
        assert_ne!(first.generation(), second.generation());
        assert!(store.node(first).is_none());
        assert!(store.node(second).is_some());
        assert!(matches!(
            store.attach_to_scene(first),
            Err(SemanticStoreError::UnknownNode(id)) if id == first
        ));
        assert!(matches!(
            store.detach_from_scene(first),
            Err(SemanticStoreError::UnknownNode(id)) if id == first
        ));
        assert!(matches!(
            store.remove_node(first),
            Err(SemanticStoreError::UnknownNode(id)) if id == first
        ));
    }

    #[test]
    fn deleting_attached_root_repairs_order_without_touching_unrelated_roots() {
        let mut store = SemanticStore::new();
        let a = store.insert_authoring_object();
        let b = store.insert_authoring_object();
        let c = store.insert_authoring_object();
        store.attach_to_scene(a).unwrap();
        store.attach_to_scene(b).unwrap();
        store.attach_to_scene(c).unwrap();

        store.remove_node(b).unwrap();
        assert_eq!(store.scene_roots().collect::<Vec<_>>(), vec![a, c]);
        assert_eq!(store.scene_root_count(), 2);
        assert_eq!(store.node(a).unwrap().id(), a);
        assert_eq!(store.node(c).unwrap().id(), c);
    }

    #[test]
    fn family_membership_allows_aliasing_without_transform_ownership() {
        let mut store = SemanticStore::new();
        let first_family = store.insert_family();
        let second_family = store.insert_family();
        let child = store.insert_semantic_object(object());
        store.add_member(first_family, child).unwrap();
        store.add_member(second_family, child).unwrap();
        assert_eq!(
            store.node(child).unwrap().parents(),
            &[first_family, second_family]
        );
        assert_eq!(store.node(first_family).unwrap().members(), vec![child]);
        assert_eq!(store.node(second_family).unwrap().members(), vec![child]);

        store.attach_to_scene(child).unwrap();
        store.detach_from_scene(child).unwrap();
        assert_eq!(
            store.node(child).unwrap().parents(),
            &[first_family, second_family]
        );
    }

    #[test]
    fn deleting_node_cleans_direct_family_edges() {
        let mut store = SemanticStore::new();
        let first_family = store.insert_family();
        let second_family = store.insert_family();
        let child = store.insert_authoring_object();
        store.add_member(first_family, child).unwrap();
        store.add_member(second_family, child).unwrap();

        store.remove_node(child).unwrap();
        assert!(store.node(first_family).unwrap().members().is_empty());
        assert!(store.node(second_family).unwrap().members().is_empty());
        assert_eq!(store.last_mutation_stats().slots_written, 3);
    }

    #[test]
    fn deleting_family_cleans_member_parent_edges_in_order() {
        let mut store = SemanticStore::new();
        let family = store.insert_family();
        let first = store.insert_authoring_object();
        let second = store.insert_authoring_object();
        store.add_member(family, first).unwrap();
        store.add_member(family, second).unwrap();

        store.remove_node(family).unwrap();
        assert!(store.node(first).unwrap().parents().is_empty());
        assert!(store.node(second).unwrap().parents().is_empty());
        assert_eq!(store.last_mutation_stats().slots_written, 3);
    }

    #[test]
    fn family_cycles_are_rejected() {
        let mut store = SemanticStore::new();
        let outer = store.insert_family();
        let inner = store.insert_family();
        store.add_member(outer, inner).unwrap();
        assert!(matches!(
            store.add_member(inner, outer),
            Err(SemanticStoreError::FamilyCycle { .. })
        ));
    }

    #[test]
    fn source_identity_is_unique_stable_and_released_on_delete() {
        let mut store = SemanticStore::new();
        let first = store.insert_semantic_object(object());
        let second = store.insert_semantic_object(object());
        let source = SourceIdentity::ExplicitKey("hero".into());

        store
            .set_source_identity(first, Some(source.clone()))
            .unwrap();
        store.attach_to_scene(first).unwrap();
        store.detach_from_scene(first).unwrap();
        assert_eq!(store.node_for_source(&source), Some(first));
        assert!(matches!(
            store.set_source_identity(second, Some(source.clone())),
            Err(SemanticStoreError::DuplicateSourceIdentity(_))
        ));

        store.remove_node(first).unwrap();
        assert_eq!(store.node_for_source(&source), None);
        store
            .set_source_identity(second, Some(source.clone()))
            .unwrap();
        assert_eq!(store.node_for_source(&source), Some(second));
    }
}
