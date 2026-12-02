use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

static NEXT_SEMANTIC_TRANSACTION_ID: AtomicU32 = AtomicU32::new(1);

pub(super) fn next_transaction_id() -> u32 {
    NEXT_SEMANTIC_TRANSACTION_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("Noon semantic transaction token space exhausted")
}

/// A transaction-scoped name for a semantic node that will be allocated at commit.
///
/// This token is not a semantic identity. Its transaction provenance prevents a
/// token from accidentally naming an equally-positioned creation in another batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SemanticLocalNodeToken {
    transaction: u32,
    ordinal: u32,
}

/// A transaction-scoped name for one immutable resource payload that has not
/// entered a store arena. It is valid only while the owning transaction remains
/// unpublished; materialization replaces it with the store-owned resource handle
/// inside the final resource/publication scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SemanticLocalResourceToken {
    transaction: u32,
    ordinal: u32,
}

impl SemanticLocalResourceToken {
    pub(super) const fn new(transaction: u32, ordinal: u32) -> Self {
        Self {
            transaction,
            ordinal,
        }
    }

    pub(super) const fn belongs_to(self, transaction: u32) -> bool {
        self.transaction == transaction
    }
}

impl SemanticLocalNodeToken {
    pub(super) const fn new(transaction: u32, ordinal: u32) -> Self {
        Self {
            transaction,
            ordinal,
        }
    }

    pub(super) const fn belongs_to(self, transaction: u32) -> bool {
        self.transaction == transaction
    }
}

/// A node reference accepted by staged semantic mutations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticTransactionNodeRef {
    Existing(SemanticNodeId),
    Pending(SemanticLocalNodeToken),
}

impl SemanticTransactionNodeRef {
    pub const fn existing(self) -> Option<SemanticNodeId> {
        match self {
            Self::Existing(node) => Some(node),
            Self::Pending(_) => None,
        }
    }
}

impl From<SemanticNodeId> for SemanticTransactionNodeRef {
    fn from(node: SemanticNodeId) -> Self {
        Self::Existing(node)
    }
}

impl From<SemanticLocalNodeToken> for SemanticTransactionNodeRef {
    fn from(token: SemanticLocalNodeToken) -> Self {
        Self::Pending(token)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticPendingNodeKind {
    Object,
    Family,
    AuthoringNode,
    Animation,
    Signal,
}

#[derive(Clone, Copy)]
enum PendingSemanticNode<'a> {
    Creation(&'a SemanticNodeCreation),
    Animation(&'a SemanticTransactionAnimation),
}

pub(super) struct TransactionNodeCatalog<'a> {
    transaction_id: u32,
    store: &'a SemanticStore,
    pending: HashMap<SemanticLocalNodeToken, PendingSemanticNode<'a>>,
}

impl<'a> TransactionNodeCatalog<'a> {
    pub(super) fn is_static_vector_path(
        &self,
        node: SemanticTransactionNodeRef,
        state: &crate::SemanticObjectState,
    ) -> bool {
        if !state.signal_bindings().is_empty() {
            return false;
        }
        if let SemanticTransactionNodeRef::Pending(token) = node {
            if self.pending.get(&token).is_some_and(|pending| {
                matches!(
                    pending,
                    PendingSemanticNode::Creation(SemanticNodeCreation::PendingPathObject { .. })
                )
            }) {
                return true;
            }
        }
        state
            .content
            .geometry()
            .and_then(crate::StoredGeometry::resource_handle)
            .and_then(|handle| self.store.geometry_resources().get(handle))
            .is_some_and(|resource| {
                matches!(resource, crate::GeometryResource::VectorPath(path) if path.has_drawable_segments() && path.retained_command_count() <= crate::MAX_PATH_MOTION_COMMANDS)
            })
    }

    pub(super) fn last_member(
        &self,
        family: SemanticTransactionNodeRef,
    ) -> Option<SemanticTransactionNodeRef> {
        family
            .existing()
            .and_then(|family| self.store.node(family))
            .and_then(|node| node.last_member())
            .map(Into::into)
    }

    pub(super) fn next_member(
        &self,
        family: SemanticTransactionNodeRef,
        member: SemanticTransactionNodeRef,
    ) -> Option<SemanticTransactionNodeRef> {
        let (family, member) = (family.existing()?, member.existing()?);
        self.store
            .node(family)
            .and_then(|node| node.next_member(member))
            .map(Into::into)
    }

    pub(super) fn previous_member(
        &self,
        family: SemanticTransactionNodeRef,
        member: SemanticTransactionNodeRef,
    ) -> Option<SemanticTransactionNodeRef> {
        let (family, member) = (family.existing()?, member.existing()?);
        self.store
            .node(family)
            .and_then(|node| node.previous_member(member))
            .map(Into::into)
    }

    pub(super) fn existing_node_is_scene_owned_or_parented(
        &self,
        node: SemanticNodeId,
        parent_is_active: impl Fn(SemanticNodeId) -> bool,
    ) -> bool {
        self.store.node(node).is_some_and(|node| {
            node.is_scene_owned() || node.parents().iter().copied().any(parent_is_active)
        })
    }

    pub(super) fn ensure_text_glyph_target(
        &self,
        state: &crate::SemanticObjectState,
        mode: crate::FamilyAnimationMode,
        family_member: Option<crate::SemanticFamilyAnimationMember>,
        target: super::SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match (mode, state.content) {
            (_, crate::SemanticObjectContent::Geometry(_)) if family_member.is_some() => {}
            (_, crate::SemanticObjectContent::Text(handle)) => {
                if self.store.text_resources().get(handle).is_none() {
                    return Err(SemanticMutationTransactionError::InvalidTextWriteTarget { index });
                }
            }
            _ => {
                return Err(SemanticMutationTransactionError::InvalidTextWriteTarget { index });
            }
        }
        if let Some(member) = family_member {
            let Some(target) = target.existing() else {
                return Err(SemanticMutationTransactionError::InvalidTextWriteTarget { index });
            };
            if !matches!(
                self.store.node(member.family).map(|node| node.kind()),
                Some(crate::SemanticNodeKind::Family(_))
            ) || !crate::semantic_scene_root_contains(self.store, member.family, target)
                .map_err(|_| SemanticMutationTransactionError::InvalidTextWriteTarget { index })?
            {
                return Err(SemanticMutationTransactionError::InvalidTextWriteTarget { index });
            }
        }
        Ok(())
    }

    pub(super) fn ensure_scalar_animation_target(
        &self,
        signal: SemanticNodeId,
        target: f64,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        self.store
            .validate_semantic_scalar_animation_target(signal, target)
            .map_err(|error| SemanticMutationTransactionError::SignalTrack { index, error })
    }

    pub(super) fn new(
        transaction: &'a SemanticMutationTransaction,
        store: &'a SemanticStore,
    ) -> Self {
        let pending = transaction
            .mutations
            .iter()
            .filter_map(|mutation| match mutation {
                SemanticMutation::AddNode { token, creation } => {
                    Some((*token, PendingSemanticNode::Creation(creation)))
                }
                SemanticMutation::AddAnimation { token, animation } => {
                    Some((*token, PendingSemanticNode::Animation(animation)))
                }
                _ => None,
            })
            .collect();
        Self {
            transaction_id: transaction.id,
            store,
            pending,
        }
    }

    pub(super) fn validate_pending(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        let SemanticTransactionNodeRef::Pending(token) = node else {
            return Ok(());
        };
        if !token.belongs_to(self.transaction_id) {
            return Err(
                SemanticMutationTransactionError::PendingNodeFromDifferentTransaction {
                    index,
                    token,
                },
            );
        }
        if !self.pending.contains_key(&token) {
            return Err(SemanticMutationTransactionError::UnknownPendingNode { index, token });
        }
        Ok(())
    }

    pub(super) fn cloned_creations(&self) -> HashMap<SemanticLocalNodeToken, SemanticNodeCreation> {
        self.pending
            .iter()
            .filter_map(|(token, pending)| match pending {
                PendingSemanticNode::Creation(creation) => Some((*token, (*creation).clone())),
                PendingSemanticNode::Animation(_) => None,
            })
            .collect()
    }

    pub(super) fn cloned_animations(
        &self,
    ) -> HashMap<SemanticLocalNodeToken, SemanticTransactionAnimation> {
        self.pending
            .iter()
            .filter_map(|(token, pending)| match pending {
                PendingSemanticNode::Animation(animation) => Some((*token, (*animation).clone())),
                PendingSemanticNode::Creation(_) => None,
            })
            .collect()
    }

    /// Called only after validating an authoring node, including pending tokens.
    pub(super) fn draw_enabled(&self, node: SemanticTransactionNodeRef) -> Option<bool> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .node(node)?
                .presentation()
                .map(|p| p.draw_enabled),
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(
                    SemanticNodeCreation::Object { state, .. }
                    | SemanticNodeCreation::Family {
                        state: Some(state), ..
                    },
                ) => Some(state.draw_enabled()),
                PendingSemanticNode::Creation(
                    SemanticNodeCreation::Family { state: None, .. }
                    | SemanticNodeCreation::PendingPathObject { .. },
                ) => Some(true),
                _ => None,
            },
        }
    }

    pub(super) fn family_z_index(&self, node: SemanticTransactionNodeRef) -> Option<f64> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                match self.store.node(node).expect("validated node").kind() {
                    SemanticNodeKind::Family(_) => self
                        .store
                        .node(node)
                        .and_then(|node| node.presentation())
                        .map(|presentation| presentation.z_index),
                    _ => None,
                }
            }
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(SemanticNodeCreation::Family { state, .. }) => {
                    Some(state.as_ref().map_or(0.0, |state| state.z_index()))
                }
                _ => None,
            },
        }
    }

    pub(super) fn family_fallback_color(
        &self,
        node: SemanticTransactionNodeRef,
    ) -> Option<crate::Color> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .node(node)
                .and_then(crate::SemanticNode::family_fallback_color),
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(SemanticNodeCreation::Family {
                    state,
                    fallback_color,
                    ..
                }) => Some(
                    fallback_color
                        .or_else(|| state.as_ref().and_then(|state| state.style.family_color()))
                        .unwrap_or(crate::Color::WHITE),
                ),
                _ => None,
            },
        }
    }

    pub(super) fn family_style(
        &self,
        node: SemanticTransactionNodeRef,
    ) -> Option<crate::SemanticStyle> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .node(node)
                .and_then(crate::SemanticNode::family_style)
                .cloned(),
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(SemanticNodeCreation::Family { state, .. }) => {
                    Some(state.as_ref().map_or_else(
                        || crate::SemanticStyle::manim_family_root(crate::Color::WHITE),
                        |state| state.style.clone(),
                    ))
                }
                _ => None,
            },
        }
    }

    pub(super) fn sheen_direction(
        &self,
        node: SemanticTransactionNodeRef,
    ) -> Option<crate::SemanticSheenDirection> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .node(node)
                .and_then(crate::SemanticNode::sheen_direction),
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(
                    SemanticNodeCreation::Object { state, .. }
                    | SemanticNodeCreation::Family {
                        state: Some(state), ..
                    },
                ) => Some(state.sheen_direction),
                PendingSemanticNode::Creation(SemanticNodeCreation::PendingPathObject {
                    ..
                })
                | PendingSemanticNode::Creation(SemanticNodeCreation::Family {
                    state: None, ..
                }) => Some(crate::SemanticSheenDirection::DEFAULT),
                _ => None,
            },
        }
    }

    pub(super) fn updating_suspended(&self, node: SemanticTransactionNodeRef) -> Option<bool> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .node(node)
                .map(crate::SemanticNode::updating_suspended),
            SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                PendingSemanticNode::Creation(_) => Some(false),
                PendingSemanticNode::Animation(_) => None,
            },
        }
    }

    pub(super) fn ensure_membership_owner(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        let owns_members = match node {
            SemanticTransactionNodeRef::Existing(id) => self
                .store
                .node(id)
                .is_some_and(crate::SemanticNode::can_own_members),
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::Family { .. }
                            | SemanticNodeCreation::Object { .. }
                            | SemanticNodeCreation::PendingPathObject { .. }
                    )
                )
            }
        };
        if owns_members {
            Ok(())
        } else {
            self.ensure_family(node, index)
        }
    }

    pub(super) fn ensure_family(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                let Some(existing) = self.store.node(node) else {
                    return Err(SemanticMutationTransactionError::Family {
                        index,
                        error: SemanticSceneOperationError::UnknownNode(node),
                    });
                };
                if !matches!(existing.kind(), SemanticNodeKind::Family(_)) {
                    return Err(SemanticMutationTransactionError::Family {
                        index,
                        error: SemanticSceneOperationError::NotSemanticFamily(node),
                    });
                }
            }
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if !matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(SemanticNodeCreation::Family { .. })
                ) {
                    return Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::Family,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn ensure_authoring_node(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                let Some(existing) = self.store.node(node) else {
                    return Err(SemanticMutationTransactionError::Family {
                        index,
                        error: SemanticSceneOperationError::UnknownNode(node),
                    });
                };
                let valid = matches!(existing.kind(), SemanticNodeKind::Family(_))
                    || matches!(existing.kind(), SemanticNodeKind::AuthoringObject)
                        && existing.semantic_object_state().is_some();
                if !valid {
                    return Err(SemanticMutationTransactionError::Family {
                        index,
                        error: SemanticSceneOperationError::NotSemanticAuthoringNode(node),
                    });
                }
            }
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if !matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::Object { .. }
                            | SemanticNodeCreation::PendingPathObject { .. }
                            | SemanticNodeCreation::Family { .. }
                    )
                ) {
                    return Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::AuthoringNode,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn ensure_object(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .semantic_object_state_checked(node)
                .map(|_| ())
                .map_err(|error| SemanticMutationTransactionError::Object { index, error }),
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::Object { .. }
                            | SemanticNodeCreation::Family { state: Some(_), .. }
                            | SemanticNodeCreation::PendingPathObject { .. }
                    )
                ) {
                    Ok(())
                } else {
                    Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::Object,
                    })
                }
            }
        }
    }

    pub(super) fn ensure_animation(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                let Some(existing) = self.store.node(node) else {
                    return Err(SemanticMutationTransactionError::UnknownAnimation {
                        index,
                        animation: node,
                    });
                };
                if !matches!(existing.kind(), SemanticNodeKind::Animation(_)) {
                    return Err(SemanticMutationTransactionError::NotAnimation {
                        index,
                        animation: node,
                    });
                }
            }
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if !matches!(self.pending[&token], PendingSemanticNode::Animation(_)) {
                    return Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::Animation,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn ensure_signal(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                self.store
                    .semantic_signal_state(node)
                    .map_err(|error| SemanticMutationTransactionError::Signal { index, error })?;
            }
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if !matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(SemanticNodeCreation::Signal { .. })
                ) {
                    return Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::Signal,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn ensure_animation_target(
        &self,
        node: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<(), SemanticMutationTransactionError> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => self
                .store
                .semantic_object_state_checked(node)
                .map(|_| ())
                .map_err(|error| SemanticMutationTransactionError::AnimationTarget {
                    index,
                    error,
                }),
            SemanticTransactionNodeRef::Pending(token) => {
                self.validate_pending(node, index)?;
                if matches!(
                    self.pending[&token],
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::Object { .. }
                            | SemanticNodeCreation::PendingPathObject { .. }
                    )
                ) {
                    Ok(())
                } else {
                    Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                        index,
                        token,
                        expected: SemanticPendingNodeKind::Object,
                    })
                }
            }
        }
    }

    pub(super) fn members(
        &self,
        family: SemanticTransactionNodeRef,
    ) -> Vec<SemanticTransactionNodeRef> {
        match family {
            SemanticTransactionNodeRef::Existing(family) => self
                .store
                .node(family)
                .map(|node| node.members().into_iter().map(Into::into).collect())
                .unwrap_or_default(),
            SemanticTransactionNodeRef::Pending(_) => Vec::new(),
        }
    }

    pub(super) fn contains(
        &self,
        family: SemanticTransactionNodeRef,
        member: SemanticTransactionNodeRef,
    ) -> bool {
        match (family, member) {
            (
                SemanticTransactionNodeRef::Existing(family),
                SemanticTransactionNodeRef::Existing(member),
            ) => self
                .store
                .node(member)
                .is_some_and(|node| node.parents().contains(&family)),
            _ => false,
        }
    }

    pub(super) fn updater_registrations(
        &self,
        target: SemanticTransactionNodeRef,
    ) -> Vec<SemanticUpdaterRegistration> {
        match target {
            SemanticTransactionNodeRef::Existing(target) => self
                .store
                .node(target)
                .map(|node| node.host_updaters().to_vec())
                .unwrap_or_default(),
            SemanticTransactionNodeRef::Pending(_) => Vec::new(),
        }
    }

    pub(super) fn stage_owned_object_state(
        &self,
        staged: &mut HashMap<SemanticTransactionNodeRef, SemanticObjectState>,
        order: &mut Vec<SemanticTransactionNodeRef>,
        node: SemanticTransactionNodeRef,
    ) {
        if let std::collections::hash_map::Entry::Vacant(entry) = staged.entry(node) {
            if let SemanticTransactionNodeRef::Existing(id) = node {
                if let Ok(state) = self.store.semantic_object_state_checked(id) {
                    entry.insert(state.clone());
                    order.push(node);
                }
            }
        }
    }

    pub(super) fn initial_family_content_state(
        &self,
        node: SemanticTransactionNodeRef,
        content: crate::SemanticObjectContent,
    ) -> Option<SemanticObjectState> {
        match node {
            SemanticTransactionNodeRef::Existing(node) => {
                self.store.node(node)?.initial_family_object_state(content)
            }
            SemanticTransactionNodeRef::Pending(token) => match self.pending.get(&token)? {
                PendingSemanticNode::Creation(SemanticNodeCreation::Family {
                    state: None, ..
                }) => Some(crate::SemanticFamilyPresentation::default().with_content(content)),
                _ => None,
            },
        }
    }

    pub(super) fn staged_object_state<'b>(
        &self,
        staged: &'b mut HashMap<SemanticTransactionNodeRef, SemanticObjectState>,
        order: &mut Vec<SemanticTransactionNodeRef>,
        object: SemanticTransactionNodeRef,
        index: usize,
    ) -> Result<&'b mut SemanticObjectState, SemanticMutationTransactionError> {
        if let std::collections::hash_map::Entry::Vacant(entry) = staged.entry(object) {
            let state = match object {
                SemanticTransactionNodeRef::Existing(object) => self
                    .store
                    .semantic_object_state_checked(object)
                    .map_err(|error| SemanticMutationTransactionError::Object { index, error })?
                    .clone(),
                SemanticTransactionNodeRef::Pending(token) => match self.pending[&token] {
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::Object { state, .. }
                        | SemanticNodeCreation::Family {
                            state: Some(state), ..
                        },
                    ) => (**state).clone(),
                    PendingSemanticNode::Creation(
                        SemanticNodeCreation::PendingPathObject { .. }
                        | SemanticNodeCreation::Family { state: None, .. }
                        | SemanticNodeCreation::Effect { .. }
                        | SemanticNodeCreation::AudioClip { .. }
                        | SemanticNodeCreation::Signal { .. },
                    )
                    | PendingSemanticNode::Animation(_) => {
                        return Err(SemanticMutationTransactionError::PendingNodeKindMismatch {
                            index,
                            token,
                            expected: SemanticPendingNodeKind::Object,
                        });
                    }
                },
            };
            entry.insert(state);
            order.push(object);
        }
        Ok(staged
            .get_mut(&object)
            .expect("staged object inserted above"))
    }
}

pub(super) fn replace_object_binding(
    state: &mut SemanticObjectState,
    property: SemanticObjectProperty,
    signal: Option<SemanticNodeId>,
) {
    let bindings = state.signal_bindings_mut();
    let position = bindings
        .iter()
        .position(|binding| binding.property() == property);
    match (position, signal) {
        (Some(position), Some(signal)) => {
            let order = bindings[position].authored_order();
            let mut binding = SemanticSignalBinding::new(signal, property);
            binding.set_authored_order(order);
            bindings[position] = binding;
        }
        (None, Some(signal)) => {
            let order = bindings
                .iter()
                .map(|entry| entry.authored_order())
                .max()
                .map_or(0, |order| order + 1);
            let mut binding = SemanticSignalBinding::new(signal, property);
            binding.set_authored_order(order);
            bindings.push(binding);
        }
        (Some(position), None) => {
            bindings.remove(position);
        }
        (None, None) => {}
    }
}

pub(super) fn conflicting_style_error(
    index: usize,
    object: SemanticTransactionNodeRef,
) -> SemanticMutationTransactionError {
    match object {
        SemanticTransactionNodeRef::Existing(object) => {
            SemanticMutationTransactionError::ConflictingStyleMutation { index, object }
        }
        SemanticTransactionNodeRef::Pending(object) => {
            SemanticMutationTransactionError::ConflictingPendingStyleMutation { index, object }
        }
    }
}

pub(super) fn duplicate_mutation_error(
    index: usize,
    key: SemanticMutationKey,
) -> SemanticMutationTransactionError {
    let pending = match key {
        SemanticMutationKey::ObjectProperty { object, .. }
        | SemanticMutationKey::ObjectTransform(object)
        | SemanticMutationKey::ObjectContent(object)
        | SemanticMutationKey::ViewerDraggable(object)
        | SemanticMutationKey::ClickAction(object)
        | SemanticMutationKey::ObjectBarMetadata(object)
        | SemanticMutationKey::ObjectRole(object)
        | SemanticMutationKey::ViewColorProfile(object)
        | SemanticMutationKey::SpatialCompositionDomain(object)
        | SemanticMutationKey::CameraMotions(object)
        | SemanticMutationKey::DecimalNumber(object)
        | SemanticMutationKey::TextPresentationBaseline(object)
        | SemanticMutationKey::ObjectStyle(object)
        | SemanticMutationKey::FamilyColor(object)
        | SemanticMutationKey::FamilyStyle(object)
        | SemanticMutationKey::SheenDirection(object)
        | SemanticMutationKey::UpdaterSuspension(object)
        | SemanticMutationKey::ZIndex(object)
        | SemanticMutationKey::DrawEnabled(object)
        | SemanticMutationKey::Subscription { object, .. }
        | SemanticMutationKey::AuthoredName(object)
        | SemanticMutationKey::NodeRemoval(object) => match object {
            SemanticTransactionNodeRef::Pending(token) => Some(token),
            SemanticTransactionNodeRef::Existing(_) => None,
        },
        SemanticMutationKey::FamilyEdge { family, member }
        | SemanticMutationKey::FamilyOrder { family, member } => {
            [family, member].into_iter().find_map(|node| match node {
                SemanticTransactionNodeRef::Pending(token) => Some(token),
                SemanticTransactionNodeRef::Existing(_) => None,
            })
        }
        SemanticMutationKey::EffectParameter { .. }
        | SemanticMutationKey::Animation(_)
        | SemanticMutationKey::AudioClip(_)
        | SemanticMutationKey::Signal(_) => None,
    };
    if let Some(node) = pending {
        return SemanticMutationTransactionError::DuplicatePendingMutation { index, node };
    }
    match key {
        SemanticMutationKey::AuthoredName(SemanticTransactionNodeRef::Existing(target))
        | SemanticMutationKey::Animation(target) => {
            SemanticMutationTransactionError::DuplicateTarget { index, target }
        }
        SemanticMutationKey::EffectParameter { effect, parameter } => {
            SemanticMutationTransactionError::DuplicateEffectParameter {
                index,
                effect,
                parameter,
            }
        }
        SemanticMutationKey::AudioClip(target) | SemanticMutationKey::Signal(target) => {
            SemanticMutationTransactionError::DuplicateTarget { index, target }
        }
        SemanticMutationKey::ObjectProperty {
            object: SemanticTransactionNodeRef::Existing(object),
            property,
        } => SemanticMutationTransactionError::DuplicateProperty {
            index,
            object,
            property,
        },
        SemanticMutationKey::ObjectContent(SemanticTransactionNodeRef::Existing(object)) => {
            SemanticMutationTransactionError::DuplicateContent { index, object }
        }
        SemanticMutationKey::ClickAction(SemanticTransactionNodeRef::Existing(object)) => {
            SemanticMutationTransactionError::DuplicateClickAction { index, object }
        }
        SemanticMutationKey::ObjectBarMetadata(SemanticTransactionNodeRef::Existing(object)) => {
            SemanticMutationTransactionError::DuplicateBarMetadata { index, object }
        }
        SemanticMutationKey::DrawEnabled(SemanticTransactionNodeRef::Existing(target))
        | SemanticMutationKey::ObjectTransform(SemanticTransactionNodeRef::Existing(target))
        | SemanticMutationKey::ObjectRole(SemanticTransactionNodeRef::Existing(target))
        | SemanticMutationKey::SpatialCompositionDomain(SemanticTransactionNodeRef::Existing(
            target,
        ))
        | SemanticMutationKey::CameraMotions(SemanticTransactionNodeRef::Existing(target)) => {
            SemanticMutationTransactionError::DuplicateTarget { index, target }
        }
        SemanticMutationKey::DecimalNumber(SemanticTransactionNodeRef::Existing(object)) => {
            SemanticMutationTransactionError::DuplicateContent { index, object }
        }
        SemanticMutationKey::TextPresentationBaseline(SemanticTransactionNodeRef::Existing(
            object,
        )) => SemanticMutationTransactionError::DuplicateContent { index, object },
        SemanticMutationKey::FamilyColor(SemanticTransactionNodeRef::Existing(node)) => {
            SemanticMutationTransactionError::DuplicateFamilyColor { index, node }
        }
        SemanticMutationKey::FamilyStyle(SemanticTransactionNodeRef::Existing(node)) => {
            SemanticMutationTransactionError::DuplicateFamilyStyle { index, node }
        }
        SemanticMutationKey::SheenDirection(SemanticTransactionNodeRef::Existing(node)) => {
            SemanticMutationTransactionError::DuplicateSheenDirection { index, node }
        }
        SemanticMutationKey::ZIndex(SemanticTransactionNodeRef::Existing(node)) => {
            SemanticMutationTransactionError::DuplicateZIndex { index, node }
        }
        SemanticMutationKey::ObjectStyle(SemanticTransactionNodeRef::Existing(object)) => {
            SemanticMutationTransactionError::DuplicateStyle { index, object }
        }
        SemanticMutationKey::Subscription {
            object: SemanticTransactionNodeRef::Existing(object),
            property,
        } => SemanticMutationTransactionError::DuplicateSubscription {
            index,
            object,
            property,
        },
        SemanticMutationKey::FamilyEdge {
            family: SemanticTransactionNodeRef::Existing(family),
            member: SemanticTransactionNodeRef::Existing(member),
        } => SemanticMutationTransactionError::DuplicateFamilyEdge {
            index,
            family,
            member,
        },
        SemanticMutationKey::FamilyOrder {
            family: SemanticTransactionNodeRef::Existing(family),
            member: SemanticTransactionNodeRef::Existing(member),
        } => SemanticMutationTransactionError::DuplicateFamilyOrder {
            index,
            family,
            member,
        },
        SemanticMutationKey::NodeRemoval(SemanticTransactionNodeRef::Existing(node)) => {
            SemanticMutationTransactionError::DuplicateNodeRemoval { index, node }
        }
        _ => unreachable!("pending duplicate returned above"),
    }
}

pub(super) fn non_finite_property_error(
    index: usize,
    object: SemanticTransactionNodeRef,
    property: SemanticObjectProperty,
) -> SemanticMutationTransactionError {
    match object {
        SemanticTransactionNodeRef::Existing(object) => {
            SemanticMutationTransactionError::NonFinitePropertyValue {
                index,
                object,
                property,
            }
        }
        SemanticTransactionNodeRef::Pending(object) => {
            SemanticMutationTransactionError::PendingNonFinitePropertyValue {
                index,
                object,
                property,
            }
        }
    }
}

pub(super) fn property_type_error(
    index: usize,
    object: SemanticTransactionNodeRef,
    property: SemanticObjectProperty,
    expected: SemanticSignalValueKind,
    actual: SemanticSignalValueKind,
) -> SemanticMutationTransactionError {
    match object {
        SemanticTransactionNodeRef::Existing(object) => {
            SemanticMutationTransactionError::PropertyTypeMismatch {
                index,
                object,
                property,
                expected,
                actual,
            }
        }
        SemanticTransactionNodeRef::Pending(object) => {
            SemanticMutationTransactionError::PendingPropertyTypeMismatch {
                index,
                object,
                property,
                expected,
                actual,
            }
        }
    }
}

pub(super) fn invalid_style_error(
    index: usize,
    object: SemanticTransactionNodeRef,
) -> SemanticMutationTransactionError {
    match object {
        SemanticTransactionNodeRef::Existing(object) => {
            SemanticMutationTransactionError::InvalidStyle { index, object }
        }
        SemanticTransactionNodeRef::Pending(object) => {
            SemanticMutationTransactionError::InvalidPendingStyle { index, object }
        }
    }
}

pub(super) fn subscription_type_error(
    index: usize,
    object: SemanticTransactionNodeRef,
    property: SemanticObjectProperty,
    signal: SemanticNodeId,
    expected: SemanticSignalValueKind,
    actual: SemanticSignalValueKind,
) -> SemanticMutationTransactionError {
    match object {
        SemanticTransactionNodeRef::Existing(object) => {
            SemanticMutationTransactionError::SubscriptionTypeMismatch {
                index,
                object,
                property,
                signal,
                expected,
                actual,
            }
        }
        SemanticTransactionNodeRef::Pending(object) => {
            SemanticMutationTransactionError::PendingSubscriptionTypeMismatch {
                index,
                object,
                property,
                signal,
                expected,
                actual,
            }
        }
    }
}
