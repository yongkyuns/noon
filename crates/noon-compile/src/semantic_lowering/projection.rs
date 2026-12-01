use std::collections::{HashMap, HashSet};

use noon_core::{
    Color, GraphEdgeId, ObjectId, SemanticGraphEdgeDependency, SemanticMutationImpact,
    SemanticMutationTransactionResult, SemanticNodeId, SemanticObjectContent, SemanticObjectRole,
    SemanticObjectState, SemanticPaint, SemanticPresentation, SemanticSignalBinding, SemanticStore,
    SemanticStoreError, Style, Transform2D,
};

use crate::CompiledGraphArrowPolicy;

/// Compiler-owned identity bridge from authoritative semantic nodes to the existing
/// object-key domain consumed by `CompiledScene` and runtime execution slots.
///
/// Semantic identity remains authoritative. The `ObjectId` values stored here are
/// derived compatibility keys only; they are not written back into `SemanticStore`
/// and must not become frontend/authoring identity. #959/A4 owns deletion of this
/// bridge once the compiled/runtime path accepts semantic identities directly.
///
/// The index deliberately does not allocate a second slot domain. A compatibility
/// key is a one-to-one encoding of the semantic node's generational identity, while
/// the existing compiler/runtime remains responsible for dense/stable execution
/// slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SemanticExecutionIndex {
    object_ids: HashMap<SemanticNodeId, ObjectId>,
    /// Reverse family dependencies for composed spatial appearance groups. These
    /// contain only family nodes below an anchor, so one membership impact
    /// refreshes only affected group subtrees.
    spatial_anchor_owner_families: HashMap<SemanticNodeId, SemanticNodeId>,
    spatial_anchor_family_owners: HashMap<SemanticNodeId, HashSet<SemanticNodeId>>,
    spatial_anchor_family_descendants: HashMap<SemanticNodeId, Vec<SemanticNodeId>>,
    spatial_anchor_family_groups: HashMap<SemanticNodeId, HashSet<SemanticNodeId>>,
}

impl SemanticExecutionIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.object_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.object_ids.is_empty()
    }

    /// Return the stable execution compatibility key for one previously indexed
    /// semantic object. Never-lowered nodes are absent; detachment retains the key so
    /// a later admission can reactivate the same compiled/runtime row. Current scene
    /// membership remains authoritative in [`SemanticExecutionReachability`].
    pub fn execution_object_id(&self, semantic_id: SemanticNodeId) -> Option<ObjectId> {
        self.object_ids.get(&semantic_id).copied()
    }

    /// Resolve a derived compatibility key back to its indexed semantic identity.
    ///
    /// Decode the existing one-to-one encoding, then check membership in this
    /// compiler-owned bridge. No reverse map, scan, or second identity allocator
    /// is needed. Detachment preserves identity; node removal invalidates it.
    pub fn semantic_object_id(&self, object: ObjectId) -> Option<SemanticNodeId> {
        let node = SemanticNodeId::new(object.get() as u32, (object.get() >> 32) as u32);
        (self.execution_object_id(node) == Some(object)).then_some(node)
    }

    /// Install execution identities for objects reaching execution for the first time.
    pub fn apply_reachability_update(
        &mut self,
        update: &super::SemanticExecutionReachabilityUpdate,
    ) {
        for node in update.entered_objects() {
            self.ensure_object(*node);
        }
    }

    /// Apply committed A1.5 mutation impacts to the identity index without scanning
    /// unrelated semantic nodes.
    ///
    /// Detached object creation does not install an execution identity. A transaction
    /// that also admits the object installs it through [`Self::apply_reachability_update`]
    /// after commit. Later detachment retains that derived identity so re-entry can
    /// reactivate the same stable execution row. Structural removal deletes exactly
    /// the identities reported by the semantic transaction's reverse-reference
    /// cleanup. Property/content/subscription and family-order impacts do not change
    /// identity and therefore require no index mutation.
    pub fn apply_transaction_result(
        &mut self,
        store: &SemanticStore,
        result: &SemanticMutationTransactionResult,
    ) {
        self.apply_impacts(store, result.impacts());
    }

    pub fn apply_impacts(&mut self, store: &SemanticStore, impacts: &[SemanticMutationImpact]) {
        for impact in impacts {
            match *impact {
                SemanticMutationImpact::NodeAdded { node } => {
                    self.update_spatial_anchor_owner(store, node);
                }
                SemanticMutationImpact::NodeRemoved { node } => {
                    self.object_ids.remove(&node);
                    self.update_spatial_anchor_owner(store, node);
                }
                SemanticMutationImpact::EffectAttachment { .. }
                | SemanticMutationImpact::AudioClip { .. }
                | SemanticMutationImpact::EffectParameter { .. }
                | SemanticMutationImpact::SignalValue { .. }
                | SemanticMutationImpact::SignalTimeline { .. }
                | SemanticMutationImpact::ObjectProperty { .. }
                | SemanticMutationImpact::ObjectTransform { .. }
                | SemanticMutationImpact::CameraProfile { .. }
                | SemanticMutationImpact::CameraMotions { .. }
                | SemanticMutationImpact::ObjectContent { .. }
                | SemanticMutationImpact::BarMetadata { .. }
                | SemanticMutationImpact::ObjectRole { .. }
                | SemanticMutationImpact::ViewerDraggable { .. }
                | SemanticMutationImpact::ClickAction { .. }
                | SemanticMutationImpact::DecimalNumber { .. }
                | SemanticMutationImpact::TextPresentationBaseline { .. }
                | SemanticMutationImpact::ObjectStyle { .. }
                | SemanticMutationImpact::FamilyColor { .. }
                | SemanticMutationImpact::FamilyStyle { .. }
                | SemanticMutationImpact::FamilyAppearanceScope { .. }
                | SemanticMutationImpact::UpdaterSuspension { .. }
                | SemanticMutationImpact::ZIndex { .. }
                | SemanticMutationImpact::DrawEnabled { .. }
                | SemanticMutationImpact::Subscription { .. }
                | SemanticMutationImpact::UpdaterRegistrations { .. }
                | SemanticMutationImpact::SignalScoped { .. }
                | SemanticMutationImpact::ForegroundMembers { .. }
                | SemanticMutationImpact::GraphDeclaration { .. }
                | SemanticMutationImpact::AnimationAdded { .. } => {}
                SemanticMutationImpact::SpatialCompositionDomain { object }
                | SemanticMutationImpact::SpatialAnchorChanged { object } => {
                    self.update_spatial_anchor_owner(store, object);
                }
                SemanticMutationImpact::FamilyMemberAdded { family, .. }
                | SemanticMutationImpact::FamilyMemberRemoved { family, .. }
                | SemanticMutationImpact::FamilyMemberReordered { family, .. } => {
                    if let Some(anchors) = self.spatial_anchor_family_groups.get(&family).cloned() {
                        for anchor in anchors {
                            self.refresh_spatial_anchor_family(store, anchor);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn spatial_anchors_for_family(&self, family: SemanticNodeId) -> Vec<SemanticNodeId> {
        let mut anchors = self
            .spatial_anchor_family_groups
            .get(&family)
            .into_iter()
            .flat_map(|anchors| anchors.iter().copied())
            .collect::<Vec<_>>();
        anchors.sort_unstable();
        anchors
    }

    fn update_spatial_anchor_owner(&mut self, store: &SemanticStore, owner: SemanticNodeId) {
        if let Some(previous) = self.spatial_anchor_owner_families.remove(&owner) {
            let empty = if let Some(owners) = self.spatial_anchor_family_owners.get_mut(&previous) {
                owners.remove(&owner);
                owners.is_empty()
            } else {
                false
            };
            if empty {
                self.spatial_anchor_family_owners.remove(&previous);
                self.remove_spatial_anchor_family(previous);
            }
        }
        let next = store
            .node(owner)
            .and_then(|node| node.semantic_object_state())
            .filter(|state| {
                state.spatial_composition_domain()
                    == noon_core::SemanticSpatialCompositionDomain::FixedOrientation
                    || (state.spatial_material() == noon_core::SemanticSpatialMaterial::CairoPath
                        && state
                            .cairo_path_appearance()
                            .is_some_and(|a| a.gradient_direction.is_some()))
            })
            .and_then(|state| state.spatial_anchor_family());
        if let Some(anchor) = next {
            self.spatial_anchor_owner_families.insert(owner, anchor);
            self.spatial_anchor_family_owners
                .entry(anchor)
                .or_default()
                .insert(owner);
            self.refresh_spatial_anchor_family(store, anchor);
        }
    }

    fn refresh_spatial_anchor_family(&mut self, store: &SemanticStore, anchor: SemanticNodeId) {
        self.remove_spatial_anchor_family(anchor);
        if !self.spatial_anchor_family_owners.contains_key(&anchor) {
            return;
        }
        let Ok(nodes) = store.ordered_authoring_nodes(anchor) else {
            return;
        };
        let descendants = nodes
            .into_iter()
            .filter(|node| store.node(*node).is_some_and(|node| node.can_own_members()))
            .collect::<Vec<_>>();
        for descendant in &descendants {
            self.spatial_anchor_family_groups
                .entry(*descendant)
                .or_default()
                .insert(anchor);
        }
        self.spatial_anchor_family_descendants
            .insert(anchor, descendants);
    }

    fn remove_spatial_anchor_family(&mut self, anchor: SemanticNodeId) {
        if let Some(descendants) = self.spatial_anchor_family_descendants.remove(&anchor) {
            for descendant in descendants {
                let remove = self
                    .spatial_anchor_family_groups
                    .get_mut(&descendant)
                    .is_some_and(|anchors| {
                        anchors.remove(&anchor);
                        anchors.is_empty()
                    });
                if remove {
                    self.spatial_anchor_family_groups.remove(&descendant);
                }
            }
        }
    }

    /// Lower the authoritative semantic scene to the compiler/runtime value domain.
    ///
    /// Top-level scene order and family depth-first order come from `SemanticStore`.
    /// Shared/aliased leaves are emitted once at their first visible occurrence.
    /// Mixed content remains in the target `SemanticObjectContent` handle domain;
    /// spatial transforms retain f64 world values, while planar transforms and
    /// styles are explicitly compacted to their execution representation.
    /// Authored native-reactive property bindings remain
    /// semantic-identity declarations for the later execution-slot lowering step.
    /// No migration-era retained-content or dense retained scene mirror participates
    /// in this boundary.
    ///
    /// Every visible object is validated and value-lowered before the identity index
    /// is mutated, so one late lowering failure cannot leave a partially updated
    /// semantic-to-execution mapping.
    pub fn lower_scene(
        &mut self,
        store: &SemanticStore,
    ) -> Result<SemanticExecutionProjection, SemanticLoweringError> {
        self.lower_roots(store, store.scene_roots())
    }

    /// Lower one semantic object or family as an isolated initial scene root.
    ///
    /// The family may be detached. Membership and ordering are read from the same
    /// store without attaching/detaching roots, cloning the store, or visiting other
    /// scene families. The caller must retain the originating store with `root`:
    /// a bare semantic ID is store-local, not a cross-store identity token.
    pub fn lower_root(
        &mut self,
        store: &SemanticStore,
        root: SemanticNodeId,
    ) -> Result<SemanticExecutionProjection, SemanticLoweringError> {
        let node = store
            .node(root)
            .ok_or(SemanticStoreError::UnknownNode(root))?;
        if !node.can_own_members() {
            return Err(SemanticStoreError::NotFamily(root).into());
        }
        self.lower_roots(store, std::iter::once(root))
    }

    fn lower_roots(
        &mut self,
        store: &SemanticStore,
        roots: impl IntoIterator<Item = SemanticNodeId>,
    ) -> Result<SemanticExecutionProjection, SemanticLoweringError> {
        // Static attachment values lower with their owners. The orchestrated
        // Scene entrypoint retains its admission guard until effect animation,
        // live publication and every host consumer support this column (#1897).
        let roots = roots.into_iter().collect::<Vec<_>>();
        // Audio shares the semantic attachment identity and initial projection.
        // Resource capture occurs before the canonical handoff commits its index.
        // Empty families are scopes too; overlapping roots must not duplicate clips.
        let mut audio_clips = Vec::new();
        if store.has_audio_clips() {
            let mut seen_scopes = HashSet::new();
            for &root in &roots {
                for scope in store.ordered_authoring_nodes(root)? {
                    if !seen_scopes.insert(scope) {
                        continue;
                    }
                    for clip in store
                        .node(scope)
                        .expect("validated authoring traversal")
                        .scoped_audio_clips()
                    {
                        let state = store.semantic_audio_clip_state(clip)?;
                        audio_clips.push(crate::CompiledAudioClip {
                            clip,
                            scope,
                            definition: *state.definition(),
                        });
                    }
                }
            }
        }
        let mut pending = Vec::new();
        let mut inset_2d_views = std::collections::BTreeMap::new();
        let mut seen = HashSet::new();

        for &root in &roots {
            for semantic_id in store.ordered_leaf_nodes(root)? {
                if !seen.insert(semantic_id) {
                    continue;
                }
                let state = store
                    .node(semantic_id)
                    .and_then(|node| node.semantic_object_state())
                    .ok_or(SemanticLoweringError::MissingSemanticObjectState(
                        semantic_id,
                    ))?;
                let mut lowered = lower_object_state(semantic_id, state, store)?;
                if let SemanticObjectRole::Inset2DView(view) = state.role() {
                    inset_2d_views.insert(
                        compatibility_object_id(semantic_id),
                        crate::CompiledInset2DView {
                            camera_frame: compatibility_object_id(view.camera_frame),
                            capture_own_display: view.capture_own_display,
                        },
                    );
                }
                // Attachment topology belongs to this committed scene projection,
                // not the shared value-lowering helper. Prepared transactions also
                // lower provisional IDs which intentionally do not exist in the
                // committed store yet.
                lowered.effects = lower_effect_stack(semantic_id, state, store)?;
                pending.push((semantic_id, lowered));
            }
        }

        // Validate and value-lower graph dependency metadata before installing
        // any compatibility identity. A bad late graph declaration therefore
        // cannot partially mutate the execution index.
        let graph_roots = reachable_graph_roots(store, &roots)?;
        let pending_graph_edges = lower_graph_dependencies(store, &graph_roots, &seen)?;

        let composed = super::composed::prepare_initial(
            store,
            &roots,
            pending
                .iter()
                .map(|(id, state)| (*id, state.presentation.z_index)),
        )?;
        for (semantic_id, _) in &pending {
            self.update_spatial_anchor_owner(store, *semantic_id);
        }

        let mut objects = pending
            .into_iter()
            .map(|(semantic_id, state)| SemanticExecutionObject {
                view_color_profile: state.view_color_profile,
                fill_paint: state.fill_paint,
                semantic_id,
                effects: state.effects,
                click_indicate: state.click_indicate,
                viewer_draggable: state.viewer_draggable,
                viewer_group: super::viewer_groups::committed(store, semantic_id, |node| {
                    roots.contains(&node)
                }),
                execution_id: self.ensure_object(semantic_id),
                content: SemanticExecutionContent::Object(state.content),
                base_transform: state.base_transform,
                base_style: state.base_style,
                spatial: state.spatial,
                presentation: state.presentation,
                signal_bindings: state.signal_bindings,
                decimal_number: state.decimal_number,
            })
            .collect::<Vec<_>>();
        for source in composed {
            let execution_id = self.ensure_object(source.owner);
            objects.push(source.into_execution_object(execution_id));
        }
        let execution_ids = objects
            .iter()
            .map(|object| (object.semantic_id, object.execution_id))
            .collect::<HashMap<_, _>>();
        let graph_edges = pending_graph_edges
            .into_iter()
            .map(|edge| edge.resolve(&execution_ids))
            .collect();

        Ok(SemanticExecutionProjection {
            audio_clips,
            inset_2d_views,
            objects,
            graph_edges,
        })
    }

    fn ensure_object(&mut self, semantic_id: SemanticNodeId) -> ObjectId {
        *self
            .object_ids
            .entry(semantic_id)
            .or_insert_with(|| compatibility_object_id(semantic_id))
    }
}

/// Typed compiler handoff produced at the authoritative semantic -> execution
/// boundary.
///
/// This is not another runtime slot model. Objects own compact execution-facing
/// values, while stable/tombstoned slot allocation remains the responsibility of
/// the existing `CompiledScene` / `ExecutionSlotTable` path.
#[derive(Clone, Debug, PartialEq)]
pub struct SemanticExecutionProjection {
    pub(super) audio_clips: Vec<crate::CompiledAudioClip>,
    objects: Vec<SemanticExecutionObject>,
    graph_edges: Vec<SemanticExecutionGraphEdgeDependency>,
    pub(super) inset_2d_views: std::collections::BTreeMap<ObjectId, crate::CompiledInset2DView>,
}

impl SemanticExecutionProjection {
    pub fn audio_clips(&self) -> &[crate::CompiledAudioClip] {
        &self.audio_clips
    }

    pub fn objects(&self) -> &[SemanticExecutionObject] {
        &self.objects
    }

    pub fn graph_edges(&self) -> &[SemanticExecutionGraphEdgeDependency] {
        &self.graph_edges
    }

    /// Number of executable object and audio declarations in this projection.
    pub fn len(&self) -> usize {
        self.objects.len() + self.audio_clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.audio_clips.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SemanticExecutionGraphEdgeKind {
    Line,
    AnchoredLine([noon_core::Vec2; 2]),
    Arrow {
        end_tip: ObjectId,
        start_tip: Option<ObjectId>,
        policy: CompiledGraphArrowPolicy,
    },
}

/// Graph endpoint relation after semantic IDs have been validated and mapped to
/// execution compatibility identities. Dense compiled rows are assigned later.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticExecutionGraphEdgeDependency {
    pub owner: ObjectId,
    pub edge: GraphEdgeId,
    pub start_vertex: ObjectId,
    pub end_vertex: ObjectId,
    pub line: ObjectId,
    pub kind: SemanticExecutionGraphEdgeKind,
}

/// One execution-facing object lowered from authoritative semantic state.
#[derive(Clone, Debug, PartialEq)]
pub struct SemanticExecutionObject {
    pub view_color_profile: Option<noon_core::ViewColorProfile>,
    pub fill_paint: Option<std::sync::Arc<noon_core::SemanticPaint>>,
    /// Same immutable definition and generational attachment as the compiled row.
    pub effects: Option<std::sync::Arc<crate::CompiledEffectStack>>,
    /// Authored eligibility for presentation-only drag.
    pub viewer_draggable: bool,
    pub viewer_group: Option<SemanticNodeId>,
    /// Authored native action lowered with the object's time-qualified values.
    pub click_indicate: Option<std::sync::Arc<noon_core::SemanticClickIndicate>>,
    /// Authoritative scene-global semantic identity.
    pub semantic_id: SemanticNodeId,
    /// Temporary key accepted by the existing compiled/runtime object domain.
    pub execution_id: ObjectId,
    /// Target mixed content/resource handle, without a retained compatibility copy.
    pub content: SemanticExecutionContent,
    /// Current compact 2D/f32 execution transform.
    pub base_transform: Transform2D,
    /// Current compact solid-paint execution style.
    pub base_style: Style,
    /// Optional high precision 3D pose/camera declaration.
    pub spatial: Option<crate::CompiledSpatialState>,
    /// Stable painter-order metadata remains independent from transform/style.
    pub presentation: SemanticPresentation,
    /// Ordered authored signal drivers. Signal identity remains semantic here; the
    /// runtime consumer maps it to native reactive slots and dirty closure later.
    pub signal_bindings: Vec<SemanticSignalBinding>,
    /// Optional numeric source/format declaration used to lower effective text drivers.
    pub decimal_number: Option<noon_core::SemanticDecimalNumber>,
}

/// Renderer-independent execution content; a scope has no fabricated geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum SemanticExecutionContent {
    Object(SemanticObjectContent),
    Composed(std::sync::Arc<noon_core::ComposedSource>),
}

impl SemanticExecutionContent {
    pub fn geometry(&self) -> Option<noon_core::StoredGeometry> {
        if let Self::Object(content) = self {
            content.geometry()
        } else {
            None
        }
    }
    pub fn image(&self) -> Option<noon_core::SemanticImageContent> {
        if let Self::Object(content) = self {
            content.image()
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticExecutionField {
    Translation,
    Scale,
    RotationZ,
    FillPaint,
    FillOpacity,
    StrokePaint,
    StrokeOpacity,
    StrokeWidth,
    BackgroundStrokePaint,
    BackgroundStrokeOpacity,
    BackgroundStrokeWidth,
    ObjectOpacity,
    GraphLineAnchor,
    GraphArrowBuff,
    GraphArrowTipLength,
    GraphArrowTipLengthRatio,
    GraphArrowInitialStrokeWidth,
    GraphArrowStrokeWidthRatio,
}

impl std::fmt::Display for SemanticExecutionField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Translation => "translation",
            Self::Scale => "scale",
            Self::RotationZ => "rotation_z",
            Self::FillPaint => "fill_paint",
            Self::FillOpacity => "fill_opacity",
            Self::StrokePaint => "stroke_paint",
            Self::StrokeOpacity => "stroke_opacity",
            Self::StrokeWidth => "stroke_width",
            Self::BackgroundStrokePaint => "background_stroke_paint",
            Self::BackgroundStrokeOpacity => "background_stroke_opacity",
            Self::BackgroundStrokeWidth => "background_stroke_width",
            Self::ObjectOpacity => "object_opacity",
            Self::GraphLineAnchor => "graph_line_anchor",
            Self::GraphArrowBuff => "graph_arrow_buff",
            Self::GraphArrowTipLength => "graph_arrow_tip_length",
            Self::GraphArrowTipLengthRatio => "graph_arrow_tip_length_ratio",
            Self::GraphArrowInitialStrokeWidth => "graph_arrow_initial_stroke_width",
            Self::GraphArrowStrokeWidthRatio => "graph_arrow_stroke_width_ratio",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticLoweringError {
    /// An authored clip cannot be omitted by a visual-only execution backend.
    AudioOutputUnavailable {
        clip: SemanticNodeId,
    },
    UnsupportedEffectProfile {
        owner: SemanticNodeId,
    },
    InvalidEffectIsolation {
        owner: SemanticNodeId,
        reason: &'static str,
    },
    UnsupportedPaintProfile {
        node: SemanticNodeId,
        field: SemanticExecutionField,
    },
    Store(SemanticStoreError),
    SceneOperation(noon_core::SemanticSceneOperationError),
    /// A visible object leaf came from a migration-only legacy/state-less path
    /// instead of carrying target `SemanticObjectState` directly.
    MissingSemanticObjectState(SemanticNodeId),
    NonFiniteValue {
        node: SemanticNodeId,
        field: SemanticExecutionField,
    },
    ValueOutOfRange {
        node: SemanticNodeId,
        field: SemanticExecutionField,
    },
    UnsupportedSpatialOrientation {
        node: SemanticNodeId,
    },
    UnsupportedCameraScale {
        node: SemanticNodeId,
    },
    UnsupportedPointLightScale {
        node: SemanticNodeId,
    },
    UnsupportedSpatialMaterial {
        node: SemanticNodeId,
    },
    UnsupportedWorldPathStyle {
        node: SemanticNodeId,
    },
    UnsupportedSpatialCompositionDomain {
        node: SemanticNodeId,
    },
    InvalidSemanticTransform {
        node: SemanticNodeId,
    },
    InvalidGraphDependency {
        root: SemanticNodeId,
        edge: GraphEdgeId,
        reason: &'static str,
    },
}

impl From<SemanticStoreError> for SemanticLoweringError {
    fn from(value: SemanticStoreError) -> Self {
        Self::Store(value)
    }
}

impl From<noon_core::SemanticSceneOperationError> for SemanticLoweringError {
    fn from(value: noon_core::SemanticSceneOperationError) -> Self {
        Self::SceneOperation(value)
    }
}

impl std::fmt::Display for SemanticLoweringError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AudioOutputUnavailable { clip } => write!(
                formatter,
                "audio clip {}:{} cannot be attached during execution; declare audio before execution starts (#2263)",
                clip.slot(),
                clip.generation()
            ),
            Self::UnsupportedEffectProfile { owner } => write!(
                formatter,
                "effect on {}:{} requires the finite effect stack profile on ordinary planar 2D content",
                owner.slot(),
                owner.generation()
            ),
            Self::InvalidEffectIsolation { owner, reason } => write!(formatter,"composed effect scope {}:{} cannot be isolated: {reason}",owner.slot(),owner.generation()),
            Self::UnsupportedPaintProfile { node, field } => write!(
                formatter,
                "semantic object {}:{} has unsupported {field}; linear paint requires a finite planar geometry fill with at most 16 GPU-representable stops",
                node.slot(), node.generation(),
            ),
            Self::Store(error) => error.fmt(formatter),
            Self::SceneOperation(error) => error.fmt(formatter),
            Self::MissingSemanticObjectState(id) => write!(
                formatter,
                "semantic execution lowering requires target object state for visible node {}:{}",
                id.slot(),
                id.generation()
            ),
            Self::NonFiniteValue { node, field } => write!(
                formatter,
                "semantic object {}:{} contains non-finite {field} state",
                node.slot(),
                node.generation()
            ),
            Self::ValueOutOfRange { node, field } => write!(
                formatter,
                "semantic object {}:{} {field} cannot lower to the current f32 execution domain",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedSpatialOrientation { node } => write!(
                formatter,
                "semantic object {}:{} has a spatial orientation that cannot be projected into the 2D execution transform",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedCameraScale { node } => write!(
                formatter,
                "Camera3D object {}:{} must use unit scale",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedPointLightScale { node } => write!(
                formatter,
                "PointLight3D object {}:{} must use unit scale",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedSpatialMaterial { node } => write!(
                formatter,
                "semantic object {}:{} uses a spatial material without mesh content",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedSpatialCompositionDomain { node } => write!(
                formatter,
                "semantic object {}:{} uses a spatial composition domain that is unsupported for its geometry",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedWorldPathStyle { node } => write!(
                formatter,
                "World path {}:{} requires opaque or disabled fill/stroke paint",
                node.slot(),
                node.generation()
            ),
            Self::InvalidSemanticTransform { node } => write!(
                formatter,
                "semantic object {}:{} has an invalid world transform",
                node.slot(),
                node.generation()
            ),
            Self::InvalidGraphDependency { root, edge, reason } => write!(
                formatter,
                "semantic graph root {}:{} edge {} has invalid endpoint dependency: {reason}",
                root.slot(),
                root.generation(),
                edge.get()
            ),
        }
    }
}

impl std::error::Error for SemanticLoweringError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::SceneOperation(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PendingGraphEdgeKind {
    Line,
    AnchoredLine([noon_core::Vec2; 2]),
    Arrow {
        end_tip: SemanticNodeId,
        start_tip: Option<SemanticNodeId>,
        policy: CompiledGraphArrowPolicy,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PendingGraphEdgeDependency {
    owner: SemanticNodeId,
    edge: GraphEdgeId,
    start_vertex: SemanticNodeId,
    end_vertex: SemanticNodeId,
    line: SemanticNodeId,
    kind: PendingGraphEdgeKind,
}

impl PendingGraphEdgeDependency {
    fn resolve(
        self,
        execution_ids: &HashMap<SemanticNodeId, ObjectId>,
    ) -> SemanticExecutionGraphEdgeDependency {
        let resolve = |node| {
            *execution_ids
                .get(&node)
                .expect("validated visible graph dependency has an execution identity")
        };
        SemanticExecutionGraphEdgeDependency {
            owner: compatibility_object_id(self.owner),
            edge: self.edge,
            start_vertex: resolve(self.start_vertex),
            end_vertex: resolve(self.end_vertex),
            line: resolve(self.line),
            kind: match self.kind {
                PendingGraphEdgeKind::Line => SemanticExecutionGraphEdgeKind::Line,
                PendingGraphEdgeKind::AnchoredLine(anchors) => {
                    SemanticExecutionGraphEdgeKind::AnchoredLine(anchors)
                }
                PendingGraphEdgeKind::Arrow {
                    end_tip,
                    start_tip,
                    policy,
                } => SemanticExecutionGraphEdgeKind::Arrow {
                    end_tip: resolve(end_tip),
                    start_tip: start_tip.map(resolve),
                    policy,
                },
            },
        }
    }
}

fn reachable_graph_roots(
    store: &SemanticStore,
    roots: &[SemanticNodeId],
) -> Result<Vec<SemanticNodeId>, SemanticLoweringError> {
    let mut stack = roots.to_vec();
    let mut seen_families = HashSet::new();
    let mut graph_roots = Vec::new();
    while let Some(node_id) = stack.pop() {
        let node = store
            .node(node_id)
            .ok_or(SemanticStoreError::UnknownNode(node_id))?;
        if !node.can_own_members() {
            continue;
        }
        if !seen_families.insert(node_id) {
            continue;
        }
        if node.graph_declaration().is_some() {
            graph_roots.push(node_id);
        }
        stack.extend(node.members_iter());
    }
    graph_roots.sort_unstable();
    Ok(graph_roots)
}

pub(super) fn lower_graph_line_anchors(
    anchors: noon_core::SemanticGraphLineAnchors,
) -> Result<[noon_core::Vec2; 2], SemanticExecutionValueError> {
    let [start, end] = anchors.points();
    let lower = |(x, y)| -> Result<_, SemanticExecutionValueError> {
        let field = SemanticExecutionField::GraphLineAnchor;
        Ok(noon_core::Vec2::new(
            lower_scalar_f32(field, x)?,
            lower_scalar_f32(field, y)?,
        ))
    };
    Ok([lower(start)?, lower(end)?])
}

fn lower_graph_dependencies(
    store: &SemanticStore,
    graph_roots: &[SemanticNodeId],
    visible: &HashSet<SemanticNodeId>,
) -> Result<Vec<PendingGraphEdgeDependency>, SemanticLoweringError> {
    let mut dependencies = Vec::new();
    for &root in graph_roots {
        let graph = store.semantic_graph_declaration(root)?.ok_or(
            SemanticLoweringError::InvalidGraphDependency {
                root,
                edge: GraphEdgeId::new(0),
                reason: "reachable graph family lost its declaration",
            },
        )?;
        for edge in graph.topology().edges() {
            let invalid = |reason| SemanticLoweringError::InvalidGraphDependency {
                root,
                edge: edge.id,
                reason,
            };
            let start_vertex = graph
                .vertex_node(edge.start)
                .ok_or_else(|| invalid("missing start vertex semantic binding"))?;
            let end_vertex = graph
                .vertex_node(edge.end)
                .ok_or_else(|| invalid("missing end vertex semantic binding"))?;
            let binding = graph
                .edge_binding(edge.id)
                .ok_or_else(|| invalid("missing edge semantic binding"))?;
            for node in [start_vertex, end_vertex, binding.line()] {
                if !visible.contains(&node) {
                    return Err(invalid(
                        "endpoint dependency is not visible with its graph root",
                    ));
                }
            }

            let kind = match binding.dependency() {
                SemanticGraphEdgeDependency::Line => PendingGraphEdgeKind::Line,
                SemanticGraphEdgeDependency::AnchoredLine(anchors) => {
                    PendingGraphEdgeKind::AnchoredLine(
                        lower_graph_line_anchors(anchors)
                            .map_err(|error| error.with_node(binding.line()))?,
                    )
                }
                SemanticGraphEdgeDependency::Arrow {
                    end_tip,
                    start_tip,
                    policy,
                } => {
                    if !visible.contains(&end_tip)
                        || start_tip.is_some_and(|tip| !visible.contains(&tip))
                    {
                        return Err(invalid(
                            "Arrow tip dependency is not visible with its graph root",
                        ));
                    }
                    let shaft = store
                        .semantic_object_state_checked(binding.line())
                        .map_err(|_| invalid("Arrow shaft binding is not an ordinary object"))?;
                    let SemanticObjectRole::ArrowShaft(shaft_policy) = shaft.role() else {
                        return Err(invalid("Arrow shaft lost its authored shaft role"));
                    };
                    let lower = |field, value| {
                        lower_scalar_f32(field, value)
                            .map_err(|error| error.with_node(binding.line()))
                    };
                    let policy = CompiledGraphArrowPolicy::new(
                        lower(SemanticExecutionField::GraphArrowBuff, policy.buff())?,
                        lower(
                            SemanticExecutionField::GraphArrowTipLength,
                            policy.tip_length(),
                        )?,
                        lower(
                            SemanticExecutionField::GraphArrowTipLengthRatio,
                            policy.max_tip_length_to_length_ratio(),
                        )?,
                        lower(
                            SemanticExecutionField::GraphArrowInitialStrokeWidth,
                            shaft_policy.initial_stroke_width(),
                        )?,
                        lower(
                            SemanticExecutionField::GraphArrowStrokeWidthRatio,
                            shaft_policy.max_stroke_width_to_length_ratio(),
                        )?,
                    );
                    PendingGraphEdgeKind::Arrow {
                        end_tip,
                        start_tip,
                        policy,
                    }
                }
            };
            dependencies.push(PendingGraphEdgeDependency {
                owner: root,
                edge: edge.id,
                start_vertex,
                end_vertex,
                line: binding.line(),
                kind,
            });
        }
    }
    Ok(dependencies)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LoweredObjectState {
    pub view_color_profile: Option<noon_core::ViewColorProfile>,
    pub(super) fill_paint: Option<std::sync::Arc<noon_core::SemanticPaint>>,
    pub(super) effects: Option<std::sync::Arc<crate::CompiledEffectStack>>,
    pub(super) viewer_draggable: bool,
    pub(super) click_indicate: Option<std::sync::Arc<noon_core::SemanticClickIndicate>>,
    content: SemanticObjectContent,
    pub(super) base_transform: Transform2D,
    pub(super) base_style: Style,
    presentation: SemanticPresentation,
    signal_bindings: Vec<SemanticSignalBinding>,
    decimal_number: Option<noon_core::SemanticDecimalNumber>,
    pub(super) spatial: Option<crate::CompiledSpatialState>,
}

pub(super) fn object_has_mesh_content(state: &SemanticObjectState, store: &SemanticStore) -> bool {
    mesh_content(state, store).is_some()
}

pub(super) fn mesh_content<'a>(
    state: &SemanticObjectState,
    store: &'a SemanticStore,
) -> Option<&'a noon_core::MeshResource> {
    let noon_core::StoredGeometry::Resource(handle) = state.content.geometry()? else {
        return None;
    };
    match store.geometry_resources().get(handle)? {
        noon_core::GeometryResource::Mesh(mesh) => Some(mesh),
        _ => None,
    }
}

pub(super) fn object_requires_spatial_lowering(
    state: &SemanticObjectState,
    store: &SemanticStore,
) -> bool {
    state.role() == noon_core::SemanticObjectRole::Camera3D
        || state.role() == noon_core::SemanticObjectRole::PointLight3D
        || object_has_mesh_content(state, store)
        || state.spatial_composition_domain() != noon_core::SemanticSpatialCompositionDomain::World
        || state.spatial_material() == noon_core::SemanticSpatialMaterial::CairoPath
        || state.spatial_material().is_sketch_silhouette()
        || matches!(
            state.transform.orientation,
            noon_core::SemanticOrientation::Spatial(_)
        )
}

fn lower_effect_stack(
    owner: SemanticNodeId,
    state: &SemanticObjectState,
    store: &SemanticStore,
) -> Result<Option<std::sync::Arc<crate::CompiledEffectStack>>, SemanticLoweringError> {
    let effects = store
        .node(owner)
        .ok_or(SemanticStoreError::UnknownNode(owner))?
        .effect_ids();
    if effects.is_empty() {
        return Ok(None);
    }
    let unsupported = || SemanticLoweringError::UnsupportedEffectProfile { owner };
    if effects.len() > noon_core::MAX_EFFECT_STACK_LEN {
        return Err(unsupported());
    }
    let view_effect = effects.iter().any(|&id| {
        store.semantic_effect_state(id).is_ok_and(|effect| {
            effect.definition().input_role() == noon_core::EffectInputRole::AuthoredView
        })
    });
    if view_effect {
        if state.role() != SemanticObjectRole::Camera2D
            || state.view_color_profile() != noon_core::ViewColorProfile::LinearHdr
        {
            return Err(unsupported());
        }
    } else {
        validate_effect_source_profile(owner, state, store)?;
    }
    let mut lowered = Vec::with_capacity(effects.len());
    let mut visibility = None;
    for &attachment in effects {
        let effect = store.semantic_effect_state(attachment)?;
        if effect.owner() != owner {
            return Err(unsupported());
        }
        if effect.attachment_name().is_visibility() {
            visibility = Some(attachment);
        }
        lowered.push(crate::CompiledEffect {
            attachment,
            definition: effect.definition(),
        });
    }
    let stack = crate::CompiledEffectStack::new_with_visibility(lowered, visibility)
        .map_err(|_| unsupported())?;
    Ok(Some(std::sync::Arc::new(stack)))
}

pub(super) fn validate_effect_source_profile(
    owner: SemanticNodeId,
    state: &SemanticObjectState,
    store: &SemanticStore,
) -> Result<(), SemanticLoweringError> {
    let unsupported = || SemanticLoweringError::UnsupportedEffectProfile { owner };
    let geometry_supported = match state.content {
        SemanticObjectContent::Geometry(noon_core::StoredGeometry::Circle { radius }) => {
            radius.is_finite() && radius > 0.0
        }
        SemanticObjectContent::Geometry(noon_core::StoredGeometry::Rectangle { size }) => {
            size.x.is_finite() && size.y.is_finite() && size.x > 0.0 && size.y > 0.0
        }
        SemanticObjectContent::Geometry(noon_core::StoredGeometry::Line { start, end }) => {
            start.x.is_finite()
                && start.y.is_finite()
                && end.x.is_finite()
                && end.y.is_finite()
                && (start.x != end.x || start.y != end.y)
        }
        SemanticObjectContent::Geometry(noon_core::StoredGeometry::Resource(handle)) => {
            matches!(
                store.geometry_resources().get(handle),
                Some(noon_core::GeometryResource::VectorPath(path))
                    if path.is_finite() && path.has_drawable_segments()
            )
        }
        SemanticObjectContent::Text(handle) => {
            store.text_resources().get(handle).is_some_and(|resource| {
                resource.bounds.min.x.is_finite()
                    && resource.bounds.min.y.is_finite()
                    && resource.bounds.max.x.is_finite()
                    && resource.bounds.max.y.is_finite()
                    && resource.bounds.max.x > resource.bounds.min.x
                    && resource.bounds.max.y > resource.bounds.min.y
            })
        }
        SemanticObjectContent::Image(image) => {
            noon_core::SemanticImageContent::supports_style(&state.style)
                && store
                    .raster_image_resources()
                    .get(image.resource())
                    .is_some_and(|resource| resource.width() > 0 && resource.height() > 0)
        }
    };
    lower_semantic_style(owner, state)?;
    if !geometry_supported
        || object_requires_spatial_lowering(state, store)
        || !matches!(
            state.role(),
            SemanticObjectRole::Ordinary | SemanticObjectRole::NumberPlaneGridLine { .. }
        )
        || !state.transform.is_valid()
        || state.transform.planar_rotation().is_none()
        || state.transform.scale.x == 0.0
        || state.transform.scale.y == 0.0
    {
        return Err(unsupported());
    }
    super::paint::lower_fill(owner, state, store)?;
    Ok(())
}

pub(super) fn lower_object_state(
    semantic_id: SemanticNodeId,
    state: &SemanticObjectState,
    store: &SemanticStore,
) -> Result<LoweredObjectState, SemanticLoweringError> {
    let mesh = mesh_content(state, store);
    let mesh_content = mesh.is_some();
    if !state.world_path_style_is_supported(store.geometry_resources()) {
        return Err(SemanticLoweringError::UnsupportedWorldPathStyle { node: semantic_id });
    }
    let is_camera_3d = state.role() == noon_core::SemanticObjectRole::Camera3D;
    let is_point_light = state.role() == noon_core::SemanticObjectRole::PointLight3D;
    let domain = state.spatial_composition_domain();
    if mesh_content && domain != noon_core::SemanticSpatialCompositionDomain::World {
        return Err(SemanticLoweringError::UnsupportedSpatialCompositionDomain {
            node: semantic_id,
        });
    }
    if domain == noon_core::SemanticSpatialCompositionDomain::FixedFrame
        && state.transform.planar_rotation().is_none()
    {
        return Err(SemanticLoweringError::UnsupportedSpatialOrientation { node: semantic_id });
    }
    if state.spatial_material() == noon_core::SemanticSpatialMaterial::PointLit && !mesh_content {
        return Err(SemanticLoweringError::UnsupportedSpatialMaterial { node: semantic_id });
    }
    if state.spatial_material() == noon_core::SemanticSpatialMaterial::CairoSurface && !mesh_content
    {
        return Err(SemanticLoweringError::UnsupportedSpatialMaterial { node: semantic_id });
    }
    if mesh_content
        && (state.spatial_material() == noon_core::SemanticSpatialMaterial::CairoPath
            || state.spatial_material().is_sketch_silhouette())
    {
        return Err(SemanticLoweringError::UnsupportedSpatialMaterial { node: semantic_id });
    }
    if is_camera_3d && state.transform.scale != noon_core::SemanticVec3::new(1.0, 1.0, 1.0) {
        return Err(SemanticLoweringError::UnsupportedCameraScale { node: semantic_id });
    }
    if is_point_light && state.transform.scale != noon_core::SemanticVec3::new(1.0, 1.0, 1.0) {
        return Err(SemanticLoweringError::UnsupportedPointLightScale { node: semantic_id });
    }
    if !state.transform.is_valid() {
        return Err(SemanticLoweringError::InvalidSemanticTransform { node: semantic_id });
    }
    let has_spatial = object_requires_spatial_lowering(state, store);
    let spatial = if has_spatial {
        let world = state
            .transform
            .world_transform()
            .ok_or(SemanticLoweringError::InvalidSemanticTransform { node: semantic_id })?;
        Some(crate::CompiledSpatialState {
            world,
            camera_projection: state.camera_projection(),
            camera_profile: state.camera_profile(),
            camera_motions: (!state.camera_motions().is_empty())
                .then(|| std::sync::Arc::from(state.camera_motions())),
            material: state.spatial_material(),
            point_light: is_point_light,
            composition_domain: domain,
            draw_kind: mesh.map_or(
                crate::CompiledSpatialDrawKind::Planar,
                crate::CompiledSpatialDrawKind::for_mesh,
            ),
            spatial_anchor_family: state.spatial_anchor_family(),
            fixed_orientation_center: None,
            cairo_path_appearance: state.cairo_path_appearance().map(|appearance| {
                Box::new(crate::CompiledCairoPathAppearance {
                    sheen_factor: appearance.sheen_factor,
                    gradient_direction: appearance.gradient_direction,
                    world_family_bounds: None,
                })
            }),
        })
    } else {
        None
    };
    let base_transform = if is_camera_3d
        || is_point_light
        || mesh_content
        || (has_spatial && domain != noon_core::SemanticSpatialCompositionDomain::FixedFrame)
    {
        Transform2D::IDENTITY
    } else if state.transform.planar_rotation().is_some() {
        lower_semantic_transform(semantic_id, state)?
    } else {
        return Err(SemanticLoweringError::UnsupportedSpatialOrientation { node: semantic_id });
    };
    Ok(LoweredObjectState {
        view_color_profile: (state.role() == SemanticObjectRole::Camera2D)
            .then_some(state.view_color_profile()),
        fill_paint: super::paint::lower_fill(semantic_id, state, store)?,
        effects: None,
        viewer_draggable: state.viewer_draggable(),
        click_indicate: click_indicate_binding(state).map(std::sync::Arc::new),
        content: state.content,
        base_transform,
        base_style: lower_semantic_style(semantic_id, state)?,
        presentation: if state.role() == SemanticObjectRole::Camera2D {
            noon_core::SemanticPresentation {
                draw_enabled: false,
                ..state.presentation()
            }
        } else {
            state.presentation()
        },
        signal_bindings: state.signal_bindings().to_vec(),
        decimal_number: state.decimal_number().cloned(),
        spatial,
    })
}

pub(super) fn click_indicate_binding(
    state: &SemanticObjectState,
) -> Option<noon_core::SemanticClickIndicate> {
    match state.click_action() {
        Some(noon_core::SemanticClickAction::Indicate(binding)) => Some(binding),
        _ => None,
    }
}

pub(super) fn lower_semantic_transform(
    node: SemanticNodeId,
    state: &SemanticObjectState,
) -> Result<Transform2D, SemanticLoweringError> {
    lower_semantic_transform_value(state).map_err(|error| error.with_node(node))
}

/// Value-lowering failure before a transaction-local node has a permanent semantic ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SemanticExecutionValueError {
    UnsupportedPaintProfile { field: SemanticExecutionField },
    NonFiniteValue { field: SemanticExecutionField },
    ValueOutOfRange { field: SemanticExecutionField },
    SpatialOrientationUnsupported,
}

impl std::fmt::Display for SemanticExecutionValueError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedPaintProfile { field } => {
                write!(formatter, "unsupported {field} paint profile")
            }
            Self::NonFiniteValue { field } => write!(formatter, "non-finite {field} state"),
            Self::ValueOutOfRange { field } => {
                write!(
                    formatter,
                    "{field} state is outside the f32 execution domain"
                )
            }
            Self::SpatialOrientationUnsupported => {
                formatter.write_str("spatial orientation cannot be lowered to a 2D transform")
            }
        }
    }
}

impl std::error::Error for SemanticExecutionValueError {}

impl SemanticExecutionValueError {
    pub(super) fn with_node(self, node: SemanticNodeId) -> SemanticLoweringError {
        match self {
            Self::UnsupportedPaintProfile { field } => {
                SemanticLoweringError::UnsupportedPaintProfile { node, field }
            }
            Self::NonFiniteValue { field } => SemanticLoweringError::NonFiniteValue { node, field },
            Self::ValueOutOfRange { field } => {
                SemanticLoweringError::ValueOutOfRange { node, field }
            }
            Self::SpatialOrientationUnsupported => {
                SemanticLoweringError::UnsupportedSpatialOrientation { node }
            }
        }
    }
}

pub(crate) fn lower_semantic_transform_value(
    state: &SemanticObjectState,
) -> Result<Transform2D, SemanticExecutionValueError> {
    let rotation = state
        .transform
        .planar_rotation()
        .ok_or(SemanticExecutionValueError::SpatialOrientationUnsupported)?;
    Ok(Transform2D {
        translation: lower_vector_xy(
            SemanticExecutionField::Translation,
            state.transform.translation,
        )?,
        scale: lower_vector_xy(SemanticExecutionField::Scale, state.transform.scale)?,
        rotation: lower_scalar_f32(SemanticExecutionField::RotationZ, rotation)?,
    })
}

/// Lower one callback-produced visual snapshot through the same value rules as
/// authored semantic publication. A producer has no durable semantic node ID,
/// so callers retain the node-free error until they choose its existing target.
pub fn lower_semantic_visual_values(
    state: &SemanticObjectState,
) -> Result<(Transform2D, Style), SemanticExecutionValueError> {
    Ok((
        lower_semantic_transform_value(state)?,
        lower_semantic_style_value(state)?,
    ))
}

fn lower_vector_xy(
    field: SemanticExecutionField,
    value: noon_core::SemanticVec3,
) -> Result<noon_core::Vec2, SemanticExecutionValueError> {
    value.lower_xy_f32().map_err(|error| match error {
        noon_core::SemanticLoweringError::NonFiniteVector(_) => {
            SemanticExecutionValueError::NonFiniteValue { field }
        }
        noon_core::SemanticLoweringError::CoordinateOutOfRange(_) => {
            SemanticExecutionValueError::ValueOutOfRange { field }
        }
    })
}

pub(super) fn lower_scalar_f32(
    field: SemanticExecutionField,
    value: f64,
) -> Result<f32, SemanticExecutionValueError> {
    if !value.is_finite() {
        return Err(SemanticExecutionValueError::NonFiniteValue { field });
    }
    if value.abs() > f32::MAX as f64 {
        return Err(SemanticExecutionValueError::ValueOutOfRange { field });
    }
    Ok(value as f32)
}

pub(super) fn lower_semantic_style(
    node: SemanticNodeId,
    state: &SemanticObjectState,
) -> Result<Style, SemanticLoweringError> {
    lower_semantic_style_value(state).map_err(|error| error.with_node(node))
}

pub(crate) fn lower_semantic_style_value(
    state: &SemanticObjectState,
) -> Result<Style, SemanticExecutionValueError> {
    let fill = lower_paint(
        SemanticExecutionField::FillPaint,
        SemanticExecutionField::FillOpacity,
        state.style.fill.as_ref(),
        state.style.fill_opacity,
    )?;
    let stroke = lower_paint(
        SemanticExecutionField::StrokePaint,
        SemanticExecutionField::StrokeOpacity,
        state.style.stroke.as_ref(),
        state.style.stroke_opacity,
    )?;
    let background_stroke = lower_paint(
        SemanticExecutionField::BackgroundStrokePaint,
        SemanticExecutionField::BackgroundStrokeOpacity,
        state.style.background_stroke.as_ref(),
        state.style.background_stroke_opacity,
    )?;
    let stroke_width = lower_scalar_f32(
        SemanticExecutionField::StrokeWidth,
        state.style.stroke_width,
    )?;
    let opacity = lower_scalar_f32(
        SemanticExecutionField::ObjectOpacity,
        state.style.object_opacity,
    )?;

    Ok(Style {
        fill,
        stroke,
        stroke_width,
        background_stroke,
        background_stroke_width: lower_scalar_f32(
            SemanticExecutionField::BackgroundStrokeWidth,
            state.style.background_stroke_width,
        )?,
        stroke_width_mode: state.style.stroke_width_mode,
        stroke_join: state.style.stroke_join,
        stroke_cap: state.style.stroke_cap,
        sketch_stroke: state.style.sketch_stroke,
        opacity,
        emission: state.style.emission,
    })
}

fn lower_paint(
    paint_field: SemanticExecutionField,
    opacity_field: SemanticExecutionField,
    paint: Option<&SemanticPaint>,
    opacity: f64,
) -> Result<Option<Color>, SemanticExecutionValueError> {
    // Opacity is authored state even when paint is absent; validate it so lowering
    // never hides invalid semantic values behind a currently disabled paint.
    let opacity = lower_scalar_f32(opacity_field, opacity)? as f64;
    let Some(paint) = paint else {
        return Ok(None);
    };

    match paint {
        SemanticPaint::LinearGradient(_)
        | SemanticPaint::RadialGradient(_)
        | SemanticPaint::Noise(_)
        | SemanticPaint::Hatch(_)
        | SemanticPaint::Image(_) => {
            if paint_field != SemanticExecutionField::FillPaint {
                return Err(SemanticExecutionValueError::UnsupportedPaintProfile {
                    field: paint_field,
                });
            }
            super::paint::validate_definition(paint)?;
            Ok(Some(Color::rgba(1.0, 1.0, 1.0, opacity as f32)))
        }
        SemanticPaint::Solid(color) => {
            if !color.red.is_finite()
                || !color.green.is_finite()
                || !color.blue.is_finite()
                || !color.alpha.is_finite()
            {
                return Err(SemanticExecutionValueError::NonFiniteValue { field: paint_field });
            }
            let mut color = *color;
            color.alpha = lower_scalar_f32(opacity_field, f64::from(color.alpha) * opacity)?;
            Ok(Some(color))
        }
    }
}

/// One-to-one compatibility encoding for the target semantic object domain.
///
/// `SemanticNodeId` already owns generation-safe identity. Packing its two u32
/// components into the legacy u64 wrapper avoids introducing an allocator or a
/// second lifetime while the existing compiler/runtime still accepts `ObjectId`.
fn compatibility_object_id(id: SemanticNodeId) -> ObjectId {
    let raw = (u64::from(id.generation()) << 32) | u64::from(id.slot());
    ObjectId::new(raw)
}

#[cfg(test)]
mod tests {
    use noon_core::{
        Color, GeometryRef, GraphTopology, SemanticMutationImpact, SemanticMutationTransaction,
        SemanticNodeCreation, SemanticObjectContent, SemanticObjectProperty, SemanticObjectState,
        SemanticPaint, SemanticStore, SemanticTransactionGraphDeclaration,
        SemanticTransactionGraphEdgeBinding, SemanticVec3, StoredGeometry, TextResourceHandle,
        TextResourceId, Vec2,
    };

    use super::*;

    fn circle(radius: f32) -> SemanticObjectState {
        SemanticObjectState::new(StoredGeometry::Circle { radius })
    }

    fn text(id: u64) -> SemanticObjectState {
        SemanticObjectState::new(TextResourceHandle {
            arena: 0,
            id: TextResourceId::new(id),
            version: 0,
        })
    }

    fn attach(store: &mut SemanticStore, state: SemanticObjectState) -> SemanticNodeId {
        let id = store.insert_semantic_object(state);
        store.attach_to_scene(id).unwrap();
        id
    }

    #[test]
    fn reverse_compatibility_lookup_validates_membership_and_generation() {
        let mut index = SemanticExecutionIndex::new();
        let node = SemanticNodeId::new(17, 9);
        let key = index.ensure_object(node);
        assert_eq!(index.semantic_object_id(key), Some(node));
        assert_eq!(
            index.semantic_object_id(compatibility_object_id(SemanticNodeId::new(17, 8))),
            None
        );
        assert_eq!(
            index.semantic_object_id(compatibility_object_id(SemanticNodeId::new(18, 9))),
            None
        );
        index.object_ids.remove(&node);
        assert_eq!(index.semantic_object_id(key), None);
    }

    #[test]
    fn lower_scene_preserves_mixed_content_and_family_order() {
        let mut store = SemanticStore::new();
        let geometry = store.insert_semantic_object(circle(2.0));
        let text = store.insert_semantic_object(text(7));
        let family = store.insert_family();
        store.add_member(family, geometry).unwrap();
        store.add_member(family, text).unwrap();
        store.attach_to_scene(family).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_scene(&store).unwrap();

        assert_eq!(
            lowered
                .objects()
                .iter()
                .map(|object| object.semantic_id)
                .collect::<Vec<_>>(),
            vec![geometry, text]
        );
        assert!(matches!(
            lowered.objects()[0].content.geometry(),
            Some(StoredGeometry::Circle { radius: 2.0 })
        ));
        assert!(matches!(
            lowered.objects()[1].content,
            SemanticExecutionContent::Object(SemanticObjectContent::Text(_))
        ));
        assert_eq!(index.len(), 2);
    }

    #[test]
    fn lower_scene_compacts_transform_style_and_preserves_presentation() {
        let mut store = SemanticStore::new();
        let mut state = circle(2.0);
        state.transform.translation = SemanticVec3::new(4.5, -3.25, 12.0);
        state.transform.scale = SemanticVec3::new(2.0, 0.5, 7.0);
        state.transform.orientation = noon_core::SemanticOrientation::Planar(0.75);
        state.style.fill = Some(SemanticPaint::Solid(Color::rgba(0.2, 0.4, 0.6, 0.8)));
        state.style.fill_opacity = 0.25;
        state.style.stroke_width = 3.5;
        state.style.stroke_join = noon_core::StrokeJoin::Bevel;
        state.style.stroke_cap = noon_core::StrokeCap::Square;
        state.style.object_opacity = 0.6;
        state.set_z_index(9);
        let object = attach(&mut store, state);

        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_scene(&store).unwrap();
        let object_state = &lowered.objects()[0];

        assert_eq!(object_state.semantic_id, object);
        assert_eq!(
            object_state.base_transform.translation,
            Vec2::new(4.5, -3.25)
        );
        assert_eq!(object_state.base_transform.scale, Vec2::new(2.0, 0.5));
        assert_eq!(object_state.base_transform.rotation, 0.75);
        let fill = object_state.base_style.fill.unwrap();
        assert_eq!((fill.red, fill.green, fill.blue), (0.2, 0.4, 0.6));
        assert!((fill.alpha - 0.2).abs() < 1e-6);
        assert_eq!(object_state.base_style.stroke_width, 3.5);
        assert_eq!(
            object_state.base_style.stroke_join,
            noon_core::StrokeJoin::Bevel
        );
        assert_eq!(
            object_state.base_style.stroke_cap,
            noon_core::StrokeCap::Square
        );
        assert_eq!(object_state.base_style.opacity, 0.6);
        assert_eq!(object_state.presentation.z_index, 9.0);
        assert_eq!(object_state.presentation.insertion_order, 0);
    }

    #[test]
    fn glow_profile_admits_path_and_text_with_strokes_and_unfilled_paint() {
        use noon_core::{
            FontResourceArena, GeometryResourceArena, Rect, TextResource, TextSourceKind,
            VectorPath,
        };
        use std::sync::Arc;

        let mut store = SemanticStore::new();
        let path = store
            .insert_geometry_path(
                VectorPath::new()
                    .move_to(Vec2::ZERO)
                    .line_to(Vec2::new(1.0, 1.0)),
            )
            .unwrap();
        let mut path_state = SemanticObjectState::new(StoredGeometry::Resource(path));
        path_state.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
        path_state.style.fill = None;
        let path_id = store.insert_semantic_object(path_state.clone());
        validate_effect_source_profile(path_id, &path_state, &store).unwrap();

        // Grid membership is retained metadata; these same ordinary lines
        // supported glow before the membership marker was introduced.
        for horizontal in [true, false] {
            let mut grid = SemanticObjectState::new(StoredGeometry::Line {
                start: Vec2::ZERO,
                end: Vec2::new(1.0, 0.0),
            });
            grid.style = path_state.style.clone();
            grid.set_role(SemanticObjectRole::NumberPlaneGridLine { horizontal });
            let id = store.insert_semantic_object(grid.clone());
            validate_effect_source_profile(id, &grid, &store).unwrap();
        }

        let text = store
            .import_text_resource(
                TextResource {
                    source: Arc::from("text"),
                    kind: TextSourceKind::MathTypst,
                    runs: Arc::from([]),
                    vector_items: Arc::from([]),
                    render_items: Arc::from([]),
                    parts: Arc::from([]),
                    bounds: Rect::new(Vec2::ZERO, Vec2::new(2.0, 1.0)).into(),
                    baseline: 0.0,
                    layout_artifact: None,
                },
                &FontResourceArena::new(),
                &GeometryResourceArena::new(),
            )
            .unwrap();
        let mut text_state = SemanticObjectState::new(text);
        text_state.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
        text_state.style.fill = None;
        let text_id = store.insert_semantic_object(text_state.clone());
        validate_effect_source_profile(text_id, &text_state, &store).unwrap();
    }

    #[test]
    fn image_glow_lowers_shared_resource_and_preserves_source_and_sampling() {
        use noon_core::{
            EffectUpdate, Glow, GlowSource, RasterImageResourceError, RasterImageSampling,
            SemanticImageContent, SemanticMutationTransaction,
        };

        for sampling in [
            RasterImageSampling::Nearest,
            RasterImageSampling::Linear,
            RasterImageSampling::Bicubic,
        ] {
            for source in [GlowSource::Painted, GlowSource::Silhouette] {
                let mut store = SemanticStore::new();
                let owner = store
                    .with_raster_image_rgba8(
                        2,
                        1,
                        [255_u8, 0, 0, 255, 0, 0, 255, 64],
                        |store, resource| {
                            let mut state = SemanticObjectState::new(
                                SemanticImageContent::with_sampling(resource, sampling),
                            );
                            state.style.fill = Some(SemanticPaint::Solid(Color::WHITE));
                            state.style.fill_opacity = 0.4;
                            state.style.object_opacity = 0.7;
                            let owner = attach(store, state);
                            let mut transaction = SemanticMutationTransaction::new();
                            transaction.create_effect(
                                owner,
                                "glow",
                                Glow::new(EffectUpdate::default().source(source)).unwrap(),
                            );
                            transaction.apply(store).unwrap();
                            Ok::<_, RasterImageResourceError>(owner)
                        },
                    )
                    .unwrap();
                let mut index = SemanticExecutionIndex::new();
                let lowered = index.lower_scene(&store).unwrap();
                let [row] = lowered.objects() else {
                    panic!("one image source must remain one execution object");
                };
                assert_eq!(row.semantic_id, owner);
                let image = row.content.image().unwrap();
                assert_eq!(image.sampling(), sampling);
                assert!(store
                    .raster_image_resources()
                    .get(image.resource())
                    .is_some());
                assert_eq!(
                    row.effects.as_ref().unwrap().definitions()[0]
                        .as_glow()
                        .unwrap()
                        .source(),
                    source
                );
                assert!((row.base_style.fill.unwrap().alpha - 0.4).abs() < 1e-6);
                assert!((row.base_style.opacity - 0.7).abs() < 1e-6);
                assert_eq!(store.raster_image_resources().len(), 1);
            }
        }
    }

    #[test]
    fn image_glow_profile_rejects_missing_pixels_recolor_stroke_and_spatial_pose() {
        use noon_core::{RasterImageResourceError, SemanticImageContent};

        let mut store = SemanticStore::new();
        let owner = store
            .with_raster_image_rgba8(1, 1, [255_u8; 4], |store, resource| {
                let mut state = SemanticObjectState::new(SemanticImageContent::new(resource));
                state.style.fill = Some(SemanticPaint::Solid(Color::WHITE));
                Ok::<_, RasterImageResourceError>(attach(store, state))
            })
            .unwrap();
        let original = store.semantic_object_state_checked(owner).unwrap().clone();
        validate_effect_source_profile(owner, &original, &store).unwrap();
        let mut missing = original.clone();
        let mut handle = missing.content.image().unwrap().resource();
        handle.version += 1;
        missing.content = SemanticImageContent::new(handle).into();
        let mut recolored = original.clone();
        recolored.style.fill = Some(SemanticPaint::Solid(Color::RED));
        let mut stroked = original.clone();
        stroked.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
        let mut spatial = original.clone();
        spatial.transform = noon_core::SemanticWorldTransform3D::IDENTITY.into();
        for unsupported in [missing, recolored, stroked, spatial] {
            assert!(matches!(
                validate_effect_source_profile(owner, &unsupported, &store),
                Err(SemanticLoweringError::UnsupportedEffectProfile { owner: rejected })
                    if rejected == owner
            ));
        }
        assert_eq!(
            store.semantic_object_state_checked(owner).unwrap(),
            &original
        );
    }

    #[test]
    fn offline_world_path_partial_paint_rejects_before_installing_execution_ids() {
        let mut store = SemanticStore::new();
        attach(&mut store, circle(1.0));
        let mut state = circle(1.0);
        state.transform = noon_core::SemanticWorldTransform3D::IDENTITY.into();
        state.style.fill_opacity = 0.5;
        let invalid = attach(&mut store, state);
        let mut index = SemanticExecutionIndex::new();
        assert!(matches!(
            index.lower_scene(&store),
            Err(SemanticLoweringError::UnsupportedWorldPathStyle { node }) if node == invalid
        ));
        assert_eq!(index.len(), 0);
    }

    #[test]
    fn spatial_domains_lower_world_pose_and_keep_fixed_frame_on_planar_transform() {
        use noon_core::{SemanticRotation3D, SemanticSpatialCompositionDomain as Domain};

        let mut store = SemanticStore::new();
        let ordinary = attach(&mut store, circle(1.0));
        let ordinary_state = store.semantic_object_state_checked(ordinary).unwrap();
        let lowered_ordinary = lower_object_state(ordinary, ordinary_state, &store).unwrap();
        assert!(lowered_ordinary.spatial.is_none());

        let mut fixed_state = circle(1.0);
        fixed_state.transform.translation = SemanticVec3::new(5.0, -2.0, 0.0);
        fixed_state.transform.orientation = noon_core::SemanticOrientation::Planar(0.375);
        fixed_state
            .set_spatial_composition_domain(Domain::FixedFrame)
            .unwrap();
        let fixed = attach(&mut store, fixed_state);
        let fixed_state = store.semantic_object_state_checked(fixed).unwrap();
        let lowered_fixed = lower_object_state(fixed, fixed_state, &store).unwrap();
        assert_eq!(
            lowered_fixed.base_transform.translation,
            Vec2::new(5.0, -2.0)
        );
        assert_eq!(lowered_fixed.base_transform.rotation, 0.375);
        let fixed_spatial = lowered_fixed.spatial.unwrap();
        assert_eq!(fixed_spatial.composition_domain, Domain::FixedFrame);
        assert_eq!(
            fixed_spatial.world.translation,
            SemanticVec3::new(5.0, -2.0, 0.0)
        );

        let mut billboard_state = circle(1.0);
        billboard_state.transform.translation = SemanticVec3::new(4.0, 3.0, -2.0);
        billboard_state.transform.scale = SemanticVec3::new(2.0, 0.5, 1.0);
        billboard_state.transform.orientation = noon_core::SemanticOrientation::Planar(0.625);
        billboard_state
            .set_spatial_composition_domain(Domain::FixedOrientation)
            .unwrap();
        let billboard = attach(&mut store, billboard_state);
        let billboard_state = store.semantic_object_state_checked(billboard).unwrap();
        let lowered_billboard = lower_object_state(billboard, billboard_state, &store).unwrap();
        assert_eq!(lowered_billboard.base_transform, Transform2D::IDENTITY);
        let billboard_spatial = lowered_billboard.spatial.unwrap();
        assert_eq!(
            billboard_spatial.world.translation,
            SemanticVec3::new(4.0, 3.0, -2.0)
        );
        assert_eq!(
            billboard_spatial.world.scale,
            SemanticVec3::new(2.0, 0.5, 1.0)
        );
        assert_eq!(
            billboard_spatial.composition_domain,
            Domain::FixedOrientation
        );

        let world = noon_core::SemanticWorldTransform3D::new(
            SemanticVec3::new(1.0e12, -3.0e11, 17.0),
            SemanticRotation3D::from_axis_angle(SemanticVec3::new(0.0, 1.0, 0.0), 0.7).unwrap(),
            SemanticVec3::new(1.0, 1.0, 1.0),
        )
        .unwrap();
        let mut world_state = circle(1.0);
        world_state.transform = world.into();
        let world_id = attach(&mut store, world_state);
        let world_state = store.semantic_object_state_checked(world_id).unwrap();
        let lowered_world = lower_object_state(world_id, world_state, &store).unwrap();
        assert_eq!(lowered_world.base_transform, Transform2D::IDENTITY);
        let spatial = lowered_world.spatial.unwrap();
        assert_eq!(spatial.world, world);
        assert_eq!(spatial.composition_domain, Domain::World);
        assert_eq!(spatial.draw_kind, crate::CompiledSpatialDrawKind::Planar);

        let mut mesh_store = SemanticStore::new();
        let mesh_resource = noon_core::MeshResource::new(
            vec![
                SemanticVec3::ZERO,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::new(0.0, 1.0, 0.0),
            ],
            None,
            vec![0, 1, 2],
        )
        .unwrap();
        let handle = mesh_store.insert_geometry_mesh(mesh_resource);
        let mesh_id = attach(
            &mut mesh_store,
            SemanticObjectState::new(StoredGeometry::Resource(handle)),
        );
        let mesh_state = mesh_store.semantic_object_state_checked(mesh_id).unwrap();
        let lowered_mesh = lower_object_state(mesh_id, mesh_state, &mesh_store).unwrap();
        assert_eq!(
            lowered_mesh.spatial.unwrap().draw_kind,
            crate::CompiledSpatialDrawKind::Mesh
        );
    }

    #[test]
    fn lower_scene_preserves_ordered_native_reactive_bindings() {
        let mut store = SemanticStore::new();
        let opacity_signal = store.insert_semantic_input_signal(0.4_f64).unwrap();
        let translation_signal = store
            .insert_semantic_input_signal(SemanticVec3::new(3.0, 4.0, 5.0))
            .unwrap();
        let object = attach(&mut store, circle(1.0));
        store
            .bind_semantic_signal(
                opacity_signal,
                object,
                SemanticObjectProperty::ObjectOpacity,
            )
            .unwrap();
        store
            .bind_semantic_signal(
                translation_signal,
                object,
                SemanticObjectProperty::Translation,
            )
            .unwrap();

        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_scene(&store).unwrap();
        let bindings = &lowered.objects()[0].signal_bindings;

        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0].signal(), opacity_signal);
        assert_eq!(
            bindings[0].property(),
            SemanticObjectProperty::ObjectOpacity
        );
        assert_eq!(bindings[1].signal(), translation_signal);
        assert_eq!(bindings[1].property(), SemanticObjectProperty::Translation);
    }

    #[test]
    fn isolated_object_root_lowers_own_content_and_aliased_children_without_attachment() {
        let mut store = SemanticStore::new();
        let root = store.insert_semantic_object(circle(2.0));
        let child = store.insert_semantic_object(circle(1.0));
        let nested = store.insert_family();
        store.add_member(nested, child).unwrap();
        store.add_member(root, nested).unwrap();
        store.add_member(root, child).unwrap();
        let revision = store.scene_revision();
        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_root(&store, root).unwrap();
        assert_eq!(
            lowered
                .objects()
                .iter()
                .map(|row| row.semantic_id)
                .collect::<Vec<_>>(),
            [root, child]
        );
        assert_eq!(store.scene_revision(), revision);
        assert_eq!(store.scene_roots().count(), 0);
        assert_eq!(index.len(), 2);
    }

    #[test]
    fn aliases_across_scene_roots_emit_one_execution_object() {
        let mut store = SemanticStore::new();
        let shared = store.insert_semantic_object(circle(1.0));
        let first = store.insert_family();
        let second = store.insert_family();
        store.add_member(first, shared).unwrap();
        store.add_member(second, shared).unwrap();
        store.attach_to_scene(first).unwrap();
        store.attach_to_scene(second).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_scene(&store).unwrap();

        assert_eq!(lowered.len(), 1);
        assert_eq!(lowered.objects()[0].semantic_id, shared);
    }

    #[test]
    fn object_mutation_impacts_preserve_execution_identity() {
        let mut store = SemanticStore::new();
        let object = attach(&mut store, circle(1.0));
        let mut index = SemanticExecutionIndex::new();
        let before = index.lower_scene(&store).unwrap().objects()[0].execution_id;

        let mut transaction = SemanticMutationTransaction::new();
        transaction
            .set_property(object, SemanticObjectProperty::RotationZ, 0.5_f64)
            .replace_content(object, StoredGeometry::Circle { radius: 3.0 });
        let result = transaction.apply(&mut store).unwrap();
        index.apply_transaction_result(&store, &result);

        let lowered = index.lower_scene(&store).unwrap();
        let after = lowered.objects()[0].execution_id;
        assert_eq!(after, before);
        assert!(matches!(
            lowered.objects()[0].content.geometry(),
            Some(StoredGeometry::Circle { radius: 3.0 })
        ));
        assert_eq!(lowered.objects()[0].base_transform.rotation, 0.5);
        assert_eq!(index.execution_object_id(object), Some(before));
    }

    #[test]
    fn family_reorder_changes_projection_order_without_identity_churn() {
        let mut store = SemanticStore::new();
        let first = store.insert_semantic_object(circle(1.0));
        let second = store.insert_semantic_object(circle(2.0));
        let third = store.insert_semantic_object(circle(3.0));
        let family = store.insert_family();
        for member in [first, second, third] {
            store.add_member(family, member).unwrap();
        }
        store.attach_to_scene(family).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let initial = index
            .lower_scene(&store)
            .unwrap()
            .objects()
            .iter()
            .map(|object| (object.semantic_id, object.execution_id))
            .collect::<Vec<_>>();

        let mut transaction = SemanticMutationTransaction::new();
        transaction.reorder_member(family, third, Some(first));
        let result = transaction.apply(&mut store).unwrap();
        index.apply_transaction_result(&store, &result);

        let reordered = index
            .lower_scene(&store)
            .unwrap()
            .objects()
            .iter()
            .map(|object| (object.semantic_id, object.execution_id))
            .collect::<Vec<_>>();
        assert_eq!(
            reordered.iter().map(|entry| entry.0).collect::<Vec<_>>(),
            vec![third, first, second]
        );
        for (semantic_id, execution_id) in initial {
            assert_eq!(index.execution_object_id(semantic_id), Some(execution_id));
        }
    }

    #[test]
    fn detached_node_addition_does_not_allocate_an_execution_identity() {
        let mut store = SemanticStore::new();
        let mut index = SemanticExecutionIndex::new();

        let mut add = SemanticMutationTransaction::new();
        add.add_node(SemanticNodeCreation::object(circle(1.0)));
        let result = add.apply(&mut store).unwrap();
        let [SemanticMutationImpact::NodeAdded { node }] = result.impacts() else {
            panic!("expected one node-added impact");
        };
        index.apply_transaction_result(&store, &result);
        assert_eq!(index.execution_object_id(*node), None);
        assert!(index.is_empty());

        let old_node = *node;
        let mut remove = SemanticMutationTransaction::new();
        remove.remove_node(old_node);
        let result = remove.apply(&mut store).unwrap();
        index.apply_transaction_result(&store, &result);
        assert_eq!(index.execution_object_id(old_node), None);
        assert!(index.is_empty());

        let replacement = store.insert_semantic_object(circle(2.0));
        assert_eq!(replacement.slot(), old_node.slot());
        assert_ne!(replacement.generation(), old_node.generation());
        store.attach_to_scene(replacement).unwrap();
        let new_id = index.lower_scene(&store).unwrap().objects()[0].execution_id;
        assert_eq!(index.execution_object_id(replacement), Some(new_id));
    }

    #[test]
    fn missing_image_paint_fails_without_partial_identity_update() {
        let mut store = SemanticStore::new();
        attach(&mut store, circle(1.0));
        let mut invalid = circle(2.0);
        invalid.style.fill = Some(SemanticPaint::Image(std::sync::Arc::new(
            noon_core::ImagePaint::new(
                noon_core::RasterImageResourceHandle {
                    arena: u64::MAX,
                    id: noon_core::RasterImageResourceId::new(42),
                    version: 0,
                },
                noon_core::ImageMapping::default(),
                noon_core::RasterImageSampling::Linear,
            ),
        )));
        let invalid = attach(&mut store, invalid);

        let mut index = SemanticExecutionIndex::new();
        assert_eq!(
            index.lower_scene(&store).unwrap_err(),
            SemanticLoweringError::UnsupportedPaintProfile {
                node: invalid,
                field: SemanticExecutionField::FillPaint,
            }
        );
        assert!(index.is_empty());
    }

    #[test]
    fn out_of_range_transform_fails_without_partial_identity_update() {
        let mut store = SemanticStore::new();
        let mut invalid = circle(1.0);
        invalid.transform.translation = SemanticVec3::new(f64::MAX, 0.0, 0.0);
        let invalid = attach(&mut store, invalid);

        let mut index = SemanticExecutionIndex::new();
        assert_eq!(
            index.lower_scene(&store).unwrap_err(),
            SemanticLoweringError::ValueOutOfRange {
                node: invalid,
                field: SemanticExecutionField::Translation,
            }
        );
        assert!(index.is_empty());
    }

    #[test]
    fn lowering_failure_does_not_partially_update_identity_index() {
        let mut store = SemanticStore::new();
        attach(&mut store, circle(1.0));
        let state_less = store.insert_authoring_object();
        store.attach_to_scene(state_less).unwrap();

        let mut index = SemanticExecutionIndex::new();
        assert_eq!(
            index.lower_scene(&store).unwrap_err(),
            SemanticLoweringError::MissingSemanticObjectState(state_less)
        );
        assert!(index.is_empty());
    }

    #[test]
    fn reachable_nested_graph_lowers_one_sparse_endpoint_dependency() {
        let mut store = SemanticStore::new();
        let mut topology = GraphTopology::new();
        let a_id = topology.add_vertex();
        let b_id = topology.add_vertex();
        let edge_id = topology.add_edge(a_id, b_id, false).unwrap();

        let mut tx = SemanticMutationTransaction::new();
        let graph = tx.create_node(SemanticNodeCreation::family());
        let edge_family = tx.create_node(SemanticNodeCreation::family());
        let line = tx.create_node(SemanticNodeCreation::object(SemanticObjectState::new(
            StoredGeometry::Line {
                start: Vec2::new(-1.0, 0.0),
                end: Vec2::new(1.0, 0.0),
            },
        )));
        let mut a_state = circle(0.2);
        a_state.transform.translation = SemanticVec3::new(-1.0, 0.0, 0.0);
        let mut b_state = circle(0.2);
        b_state.transform.translation = SemanticVec3::new(1.0, 0.0, 0.0);
        let a = tx.create_node(SemanticNodeCreation::object(a_state));
        let b = tx.create_node(SemanticNodeCreation::object(b_state));
        tx.add_member(edge_family, line)
            .add_member(graph, edge_family)
            .add_member(graph, a)
            .add_member(graph, b)
            .set_graph_declaration(
                graph,
                SemanticTransactionGraphDeclaration::new(
                    topology,
                    [(a_id, a), (b_id, b)],
                    [SemanticTransactionGraphEdgeBinding::new(
                        edge_id,
                        edge_family.into(),
                        line.into(),
                    )],
                ),
            );
        let result = tx.apply(&mut store).unwrap();
        let graph = result.resolve(graph).unwrap();
        let a = result.resolve(a).unwrap();
        let b = result.resolve(b).unwrap();
        let line = result.resolve(line).unwrap();

        // Reach the graph only through one ordinary outer family. A second
        // detached graph declaration must not enter the execution projection.
        let outer = store.insert_family();
        store.add_member(outer, graph).unwrap();
        store.attach_to_scene(outer).unwrap();

        let detached_vertex = store.insert_semantic_object(circle(0.1));
        let detached = store.insert_family();
        store.add_member(detached, detached_vertex).unwrap();

        let mut index = SemanticExecutionIndex::new();
        let lowered = index.lower_scene(&store).unwrap();
        assert_eq!(lowered.graph_edges().len(), 1);
        let dependency = lowered.graph_edges()[0];
        assert_eq!(dependency.edge, edge_id);
        assert_eq!(
            dependency.start_vertex,
            index.execution_object_id(a).unwrap()
        );
        assert_eq!(dependency.end_vertex, index.execution_object_id(b).unwrap());
        assert_eq!(dependency.line, index.execution_object_id(line).unwrap());
        assert_eq!(dependency.kind, SemanticExecutionGraphEdgeKind::Line);
        assert_eq!(index.execution_object_id(detached_vertex), None);
        let semantic_line = lowered
            .objects()
            .iter()
            .find(|object| object.semantic_id == line)
            .unwrap();
        assert!(matches!(
            semantic_line.content.geometry(),
            Some(StoredGeometry::Line { start, end })
                if start == Vec2::new(-1.0, 0.0) && end == Vec2::new(1.0, 0.0)
        ));

        let mut compiled = crate::CompiledScene::from_semantic_projection(&lowered).unwrap();
        let a_index = compiled.object_index(dependency.start_vertex).unwrap();
        let b_index = compiled.object_index(dependency.end_vertex).unwrap();
        let line_index = compiled.object_index(dependency.line).unwrap();
        assert_eq!(compiled.graph_edge_dependencies().len(), 1);
        assert_eq!(compiled.incident_graph_dependencies(a_index), &[0]);
        assert_eq!(compiled.incident_graph_dependencies(b_index), &[0]);
        assert_eq!(
            compiled.graph_dependencies_for_changed_row(line_index),
            &[0]
        );
        let Some(GeometryRef::VectorPath(compiled_line)) =
            compiled.objects()[line_index as usize].geometry()
        else {
            panic!("compiled Graph line uses the retained path resource lane");
        };
        assert_eq!(
            compiled_line.commands(),
            &[
                noon_core::PathCommand::MoveTo { to: Vec2::ZERO },
                noon_core::PathCommand::LineTo {
                    to: Vec2::new(1.0, 0.0),
                },
            ],
            "compiled Graph rows use a recoverable local basis without replacing semantic truth"
        );
        compiled
            .apply_execution_patch(&crate::ExecutionPatch::SetGraphDependencies {
                owner: dependency.owner,
                dependencies: Vec::new(),
            })
            .unwrap();
        assert_eq!(
            compiled.objects()[line_index as usize].geometry(),
            Some(&GeometryRef::line(
                Vec2::new(-1.0, 0.0),
                Vec2::new(1.0, 0.0),
            )),
            "releasing the graph dependency restores initially authored line content"
        );
    }
}
