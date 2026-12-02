use noon_core::{
    matching_shape_correspondence, vector_path_matching_shape_key, GeometryRef, MatchingFamilyKey,
    MatchingShapeCorrespondence, MatchingShapeKeyError, ObjectId, SemanticFamilyTransformMode,
    SemanticNodeId, SemanticObjectContent, SemanticStore, Transform2D,
};

use super::super::{
    compiled_scene::lower_semantic_geometry_value,
    projection::{lower_semantic_transform_value, SemanticExecutionIndex},
};
use super::affine::EffectiveAnimationProperties;
use super::prepared_composition::PreparedSemanticAnimationTrack;
use super::scheduled_captures::{completed_content_before, completed_effective_properties_before};

/// One source leaf as it exists at a matching-shape animation's activation boundary.
///
/// Content and affine/style values are compiler-derived endpoint state. They are not
/// written back into the Semantic Scene and carry no renderer identity.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedMatchingShapeSourceMember {
    pub node: SemanticNodeId,
    pub execution_object_id: ObjectId,
    pub content: SemanticObjectContent,
    pub effective: EffectiveAnimationProperties,
    pub key: MatchingFamilyKey,
}

/// One authored target leaf used by activation-time matching.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedMatchingShapeTargetMember {
    pub node: SemanticNodeId,
    pub content: SemanticObjectContent,
    pub transform: Transform2D,
    pub key: MatchingFamilyKey,
}

/// Deterministic activation-time matching projection below any frontend adapter.
///
/// `correspondence` indexes the two member arrays. Equal-key duplicates therefore
/// remain grouped, while unmatched leaves stay explicit for the later fade/mismatch
/// lowering slice.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedMatchingShapeActivationProjection {
    source_members: Vec<PreparedMatchingShapeSourceMember>,
    target_members: Vec<PreparedMatchingShapeTargetMember>,
    correspondence: MatchingShapeCorrespondence,
    mapped_pairs: Vec<(usize, usize)>,
}

impl PreparedMatchingShapeActivationProjection {
    pub fn source_members(&self) -> &[PreparedMatchingShapeSourceMember] {
        &self.source_members
    }

    pub fn target_members(&self) -> &[PreparedMatchingShapeTargetMember] {
        &self.target_members
    }

    pub const fn correspondence(&self) -> &MatchingShapeCorrespondence {
        &self.correspondence
    }

    pub fn mapped_pairs(&self) -> &[(usize, usize)] {
        &self.mapped_pairs
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreparedMatchingShapeActivationError {
    InvalidActivationStart(f64),
    FamilyLeaves {
        root: SemanticNodeId,
    },
    EmptyFamily {
        root: SemanticNodeId,
    },
    ObjectState {
        node: SemanticNodeId,
    },
    MissingExecutionSource {
        node: SemanticNodeId,
    },
    MissingEffectiveSource {
        node: SemanticNodeId,
        execution_object_id: ObjectId,
    },
    SequentialStateUnavailable {
        node: SemanticNodeId,
        execution_object_id: ObjectId,
    },
    InvalidTargetTransform {
        node: SemanticNodeId,
    },
    UnsupportedGeometry {
        node: SemanticNodeId,
    },
    MissingSourceKey {
        node: SemanticNodeId,
    },
    InvalidKeyMap(String),
    ShapeKey {
        node: SemanticNodeId,
        error: MatchingShapeKeyError,
    },
}

impl std::fmt::Display for PreparedMatchingShapeActivationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidKeyMap(message) => formatter.write_str(message),
            Self::InvalidActivationStart(value) => {
                write!(
                    formatter,
                    "matching-shape activation start must be finite, got {value}"
                )
            }
            Self::FamilyLeaves { root } => write!(
                formatter,
                "matching-shape family {}:{} cannot derive ordered leaves",
                root.slot(),
                root.generation()
            ),
            Self::EmptyFamily { root } => write!(
                formatter,
                "matching-shape family {}:{} has no ordinary leaves",
                root.slot(),
                root.generation()
            ),
            Self::ObjectState { node } => write!(
                formatter,
                "matching-shape leaf {}:{} has no valid semantic object state",
                node.slot(),
                node.generation()
            ),
            Self::MissingExecutionSource { node } => write!(
                formatter,
                "matching-shape source {}:{} has no stable execution identity",
                node.slot(),
                node.generation()
            ),
            Self::MissingEffectiveSource {
                node,
                execution_object_id,
            } => write!(
                formatter,
                "matching-shape source {}:{} / object {} has no activation-effective state",
                node.slot(),
                node.generation(),
                execution_object_id.get()
            ),
            Self::SequentialStateUnavailable {
                node,
                execution_object_id,
            } => write!(
                formatter,
                "matching-shape source {}:{} / object {} has an overlapping or opaque prior content/affine driver",
                node.slot(),
                node.generation(),
                execution_object_id.get()
            ),
            Self::InvalidTargetTransform { node } => write!(
                formatter,
                "matching-shape target {}:{} has an invalid 2D transform",
                node.slot(),
                node.generation()
            ),
            Self::UnsupportedGeometry { node } => write!(
                formatter,
                "matching-shape leaf {}:{} is not a resolved vector path",
                node.slot(),
                node.generation()
            ),
            Self::MissingSourceKey { node } => write!(
                formatter,
                "matching-source leaf {}:{} has no single compiler-authored source key",
                node.slot(),
                node.generation()
            ),
            Self::ShapeKey { node, error } => write!(
                formatter,
                "matching-shape key failed for leaf {}:{}: {error}",
                node.slot(),
                node.generation()
            ),
        }
    }
}

impl std::error::Error for PreparedMatchingShapeActivationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ShapeKey { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// Build deterministic matching-shape correspondence from the state visible when
/// one scheduled family animation actually begins.
///
/// Source content and affine values consume completed earlier prepared tracks. A
/// prior content morph therefore contributes its semantic completion endpoint rather
/// than its request-construction geometry or a sampled renderer resource. Targets
/// remain authored detached state. Unsupported/overlapping states fail closed.
pub fn prepare_matching_shape_activation_correspondence<F>(
    store: &SemanticStore,
    index: &SemanticExecutionIndex,
    source_root: SemanticNodeId,
    target_root: SemanticNodeId,
    activation_start: f64,
    prior_tracks: &[PreparedSemanticAnimationTrack],
    effective_properties: F,
) -> Result<PreparedMatchingShapeActivationProjection, PreparedMatchingShapeActivationError>
where
    F: FnMut(ObjectId) -> Option<EffectiveAnimationProperties>,
{
    prepare_matching_family_activation_correspondence(
        store,
        index,
        (source_root, target_root),
        &SemanticFamilyTransformMode::MatchingShapes,
        activation_start,
        prior_tracks,
        effective_properties,
    )
}

pub fn prepare_matching_family_activation_correspondence<F>(
    store: &SemanticStore,
    index: &SemanticExecutionIndex,
    (source_root, target_root): (SemanticNodeId, SemanticNodeId),
    mode: &SemanticFamilyTransformMode,
    activation_start: f64,
    prior_tracks: &[PreparedSemanticAnimationTrack],
    mut effective_properties: F,
) -> Result<PreparedMatchingShapeActivationProjection, PreparedMatchingShapeActivationError>
where
    F: FnMut(ObjectId) -> Option<EffectiveAnimationProperties>,
{
    if !activation_start.is_finite() {
        return Err(PreparedMatchingShapeActivationError::InvalidActivationStart(activation_start));
    }

    let source_nodes = ordered_nonempty_leaves(store, source_root)?;
    let target_nodes = ordered_nonempty_leaves(store, target_root)?;

    let mut source_members = Vec::with_capacity(source_nodes.len());
    let mut source_keys = Vec::with_capacity(source_nodes.len());
    for node in source_nodes {
        let state = store
            .semantic_object_state_checked(node)
            .map_err(|_| PreparedMatchingShapeActivationError::ObjectState { node })?;
        let execution_object_id = index
            .execution_object_id(node)
            .ok_or(PreparedMatchingShapeActivationError::MissingExecutionSource { node })?;
        let base = effective_properties(execution_object_id).ok_or(
            PreparedMatchingShapeActivationError::MissingEffectiveSource {
                node,
                execution_object_id,
            },
        )?;
        let effective = completed_effective_properties_before(
            base,
            execution_object_id,
            activation_start,
            prior_tracks,
        )
        .ok_or(
            PreparedMatchingShapeActivationError::SequentialStateUnavailable {
                node,
                execution_object_id,
            },
        )?;
        let content = completed_content_before(
            state.content,
            execution_object_id,
            activation_start,
            prior_tracks,
        )
        .ok_or(
            PreparedMatchingShapeActivationError::SequentialStateUnavailable {
                node,
                execution_object_id,
            },
        )?;
        let key = matching_key(store, node, content, effective.transform, mode)?;
        source_keys.push(key.clone());
        source_members.push(PreparedMatchingShapeSourceMember {
            node,
            execution_object_id,
            content,
            effective,
            key,
        });
    }

    let mut target_members = Vec::with_capacity(target_nodes.len());
    let mut target_keys = Vec::with_capacity(target_nodes.len());
    for node in target_nodes {
        let state = store
            .semantic_object_state_checked(node)
            .map_err(|_| PreparedMatchingShapeActivationError::ObjectState { node })?;
        let transform = lower_semantic_transform_value(state)
            .map_err(|_| PreparedMatchingShapeActivationError::InvalidTargetTransform { node })?;
        let key = matching_key(store, node, state.content, transform, mode)?;
        target_keys.push(key.clone());
        target_members.push(PreparedMatchingShapeTargetMember {
            node,
            content: state.content,
            transform,
            key,
        });
    }

    let mut correspondence = matching_shape_correspondence(&source_keys, &target_keys);
    let mapped_pairs = if let SemanticFamilyTransformMode::MatchingMappedSourceKeys(keys) = mode {
        mapped_source_correspondence(keys, &source_keys, &target_keys, &mut correspondence)?
    } else {
        Vec::new()
    };
    Ok(PreparedMatchingShapeActivationProjection {
        source_members,
        target_members,
        correspondence,
        mapped_pairs,
    })
}

fn mapped_source_correspondence(
    keys: &[(String, String)],
    source_keys: &[MatchingFamilyKey],
    target_keys: &[MatchingFamilyKey],
    correspondence: &mut MatchingShapeCorrespondence,
) -> Result<Vec<(usize, usize)>, PreparedMatchingShapeActivationError> {
    use std::collections::{BTreeMap, BTreeSet};

    fn by_key(keys: &[MatchingFamilyKey]) -> BTreeMap<&str, Vec<usize>> {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (index, key) in keys.iter().enumerate() {
            if let MatchingFamilyKey::Source(key) = key {
                groups.entry(key.trim()).or_default().push(index);
            }
        }
        groups
    }

    let sources = by_key(source_keys);
    let targets = by_key(target_keys);
    let mut source_indices = BTreeSet::new();
    let mut target_indices = BTreeSet::new();
    let mut seen_sources = BTreeSet::new();
    let mut seen_targets = BTreeSet::new();
    let mut pairs = Vec::new();
    for (from, to) in keys {
        let (from, to) = (from.trim(), to.trim());
        let invalid = |message| PreparedMatchingShapeActivationError::InvalidKeyMap(message);
        let source = sources
            .get(from)
            .ok_or_else(|| invalid(format!("TeX key map source {from:?} is absent")))?;
        let target = targets
            .get(to)
            .ok_or_else(|| invalid(format!("TeX key map target {to:?} is absent")))?;
        if !seen_sources.insert(from) || !seen_targets.insert(to) {
            return Err(invalid(
                "TeX key map must pair each source and target key once".into(),
            ));
        }
        if from == to {
            continue;
        }
        for (&source, &target) in source.iter().zip(target) {
            source_indices.insert(source);
            target_indices.insert(target);
            pairs.push((source, target));
        }
    }

    // Explicit pairs take precedence over automatic matches involving either
    // of their endpoints. Re-pair the remaining occurrences by their own key.
    let residual = |keys: &[MatchingFamilyKey], used: &BTreeSet<usize>| {
        keys.iter()
            .enumerate()
            .filter(|(index, _)| !used.contains(index))
            .map(|(index, key)| (index, key.clone()))
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let (source_order, residual_source) = residual(source_keys, &source_indices);
    let (target_order, residual_target) = residual(target_keys, &target_indices);
    *correspondence = matching_shape_correspondence(&residual_source, &residual_target);
    let restore = |indices: &mut [usize], order: &[usize]| {
        for index in indices {
            *index = order[*index];
        }
    };
    restore(&mut correspondence.unmatched_source_indices, &source_order);
    restore(&mut correspondence.unmatched_target_indices, &target_order);
    // Unpaired repeated terms fade as individual leaves. Each paired term uses
    // its existing retained row, keeping the entire crossfade seekable.
    for group in &mut correspondence.matched_groups {
        restore(&mut group.source_indices, &source_order);
        restore(&mut group.target_indices, &target_order);
        let paired = group.source_indices.len().min(group.target_indices.len());
        correspondence
            .unmatched_source_indices
            .extend(group.source_indices.split_off(paired));
        correspondence
            .unmatched_target_indices
            .extend(group.target_indices.split_off(paired));
    }
    correspondence.unmatched_source_indices.sort_unstable();
    correspondence.unmatched_target_indices.sort_unstable();
    pairs.sort_unstable();
    Ok(pairs)
}

fn ordered_nonempty_leaves(
    store: &SemanticStore,
    root: SemanticNodeId,
) -> Result<Vec<SemanticNodeId>, PreparedMatchingShapeActivationError> {
    let leaves = store
        .ordered_leaf_nodes(root)
        .map_err(|_| PreparedMatchingShapeActivationError::FamilyLeaves { root })?;
    if leaves.is_empty() {
        return Err(PreparedMatchingShapeActivationError::EmptyFamily { root });
    }
    Ok(leaves)
}

fn matching_key(
    store: &SemanticStore,
    node: SemanticNodeId,
    content: SemanticObjectContent,
    transform: Transform2D,
    mode: &SemanticFamilyTransformMode,
) -> Result<MatchingFamilyKey, PreparedMatchingShapeActivationError> {
    if matches!(
        mode,
        SemanticFamilyTransformMode::MatchingSourceKeys
            | SemanticFamilyTransformMode::MatchingMappedSourceKeys(_)
    ) {
        let handle = content
            .text()
            .ok_or(PreparedMatchingShapeActivationError::MissingSourceKey { node })?;
        let resource = store
            .text_resources()
            .get(handle)
            .ok_or(PreparedMatchingShapeActivationError::MissingSourceKey { node })?;
        let [part] = resource.parts.as_ref() else {
            return Err(PreparedMatchingShapeActivationError::MissingSourceKey { node });
        };
        // The public TeX keys are the same source slices exposed as tex_string.
        // Standard TeX part markers provide spans without custom semantic keys.
        let source_key = || {
            let span = part.source_span;
            resource
                .source
                .get(span.start as usize..span.end as usize)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(std::sync::Arc::from)
        };
        let key = if matches!(
            mode,
            SemanticFamilyTransformMode::MatchingMappedSourceKeys(_)
        ) {
            source_key()
        } else {
            part.semantic_key.clone().or_else(source_key)
        }
        .ok_or(PreparedMatchingShapeActivationError::MissingSourceKey { node })?;
        return Ok(MatchingFamilyKey::Source(key));
    }
    let geometry = content
        .geometry()
        .ok_or(PreparedMatchingShapeActivationError::UnsupportedGeometry { node })?;
    let geometry = lower_semantic_geometry_value(geometry, Some(store))
        .map_err(|_| PreparedMatchingShapeActivationError::UnsupportedGeometry { node })?;
    let GeometryRef::VectorPath(path) = geometry else {
        return Err(PreparedMatchingShapeActivationError::UnsupportedGeometry { node });
    };
    vector_path_matching_shape_key(&path, transform)
        .map(MatchingFamilyKey::Shape)
        .map_err(|error| PreparedMatchingShapeActivationError::ShapeKey { node, error })
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::{
        CompositionTimeMap, Property, RateFunction, SemanticTransactionNodeRef, Style, TrackTiming,
        TrackValues, Vec2, VectorPath,
    };

    use super::super::affine::SemanticAnimationCompletion;

    fn triangle() -> VectorPath {
        VectorPath::new()
            .move_to(Vec2::new(-1.0, -1.0))
            .line_to(Vec2::new(1.0, -0.5))
            .line_to(Vec2::new(-0.25, 1.0))
            .close()
    }

    fn kite() -> VectorPath {
        VectorPath::new()
            .move_to(Vec2::new(0.0, -1.0))
            .line_to(Vec2::new(1.5, 0.0))
            .line_to(Vec2::new(0.0, 1.0))
            .line_to(Vec2::new(-0.5, 0.0))
            .close()
    }

    fn path_object(store: &mut SemanticStore, path: VectorPath) -> SemanticNodeId {
        path_object_with_rotation(store, path, 0.0)
    }

    fn path_object_with_rotation(
        store: &mut SemanticStore,
        path: VectorPath,
        rotation_z: f64,
    ) -> SemanticNodeId {
        let handle = store.insert_geometry_path(path).unwrap();
        let mut state =
            noon_core::SemanticObjectState::new(noon_core::StoredGeometry::Resource(handle));
        state.transform.orientation = noon_core::SemanticOrientation::Planar(rotation_z);
        store.insert_semantic_object(state)
    }

    fn family(store: &mut SemanticStore, member: SemanticNodeId) -> SemanticNodeId {
        let family = store.insert_family();
        store.add_member(family, member).unwrap();
        family
    }

    fn effective() -> EffectiveAnimationProperties {
        EffectiveAnimationProperties {
            fill_paint: None,
            effects: None,
            z_index: 0.0,
            transform: Transform2D::IDENTITY,
            style: Style::default(),
            appearance: 1.0,
            reveal: 1.0,
            world_transform: None,
            camera_profile: None,
        }
    }

    fn indexed_source(
        source_path: VectorPath,
        target_path: VectorPath,
    ) -> (
        SemanticStore,
        SemanticExecutionIndex,
        SemanticNodeId,
        SemanticNodeId,
        SemanticNodeId,
        SemanticNodeId,
    ) {
        let mut store = SemanticStore::new();
        let source_leaf = path_object(&mut store, source_path);
        let target_leaf = path_object(&mut store, target_path);
        let source = family(&mut store, source_leaf);
        let target = family(&mut store, target_leaf);
        store.attach_to_scene(source).unwrap();
        let mut index = SemanticExecutionIndex::new();
        index.lower_scene(&store).unwrap();
        (store, index, source, target, source_leaf, target_leaf)
    }

    #[test]
    fn completed_prior_morph_supplies_activation_content_key() {
        let source_path = triangle();
        let target_path = kite();
        let (store, index, source, target, source_leaf, target_leaf) =
            indexed_source(source_path.clone(), target_path.clone());
        let object = index.execution_object_id(source_leaf).unwrap();
        let target_content = store
            .semantic_object_state_checked(target_leaf)
            .unwrap()
            .content;
        let track = PreparedSemanticAnimationTrack {
            animation: SemanticTransactionNodeRef::Existing(source_leaf),
            target: SemanticTransactionNodeRef::Existing(source_leaf),
            execution_object_id: object,
            property: Property::Morph,
            completion: SemanticAnimationCompletion::ContentMorph {
                content: target_content,
            },
            values: TrackValues::PreparedMorph {
                from: 0.0,
                to: 1.0,
                geometry: GeometryRef::path(source_path.with_morph_target(target_path)),
                render_frame: None,
                anchor_bases: None,
                source_transform: Transform2D::IDENTITY,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };

        let projection = prepare_matching_shape_activation_correspondence(
            &store,
            &index,
            source,
            target,
            1.0,
            std::slice::from_ref(&track),
            |_| Some(effective()),
        )
        .unwrap();
        assert_eq!(projection.correspondence().matched_groups.len(), 1);
        assert!(projection
            .correspondence()
            .unmatched_source_indices
            .is_empty());
        assert!(projection
            .correspondence()
            .unmatched_target_indices
            .is_empty());
        assert_eq!(projection.source_members()[0].content, target_content);

        assert!(matches!(
            prepare_matching_shape_activation_correspondence(
                &store,
                &index,
                source,
                target,
                0.5,
                &[track],
                |_| Some(effective()),
            ),
            Err(PreparedMatchingShapeActivationError::SequentialStateUnavailable { .. })
        ));
    }

    #[test]
    fn completed_prior_rotation_supplies_activation_affine_key() {
        let mut store = SemanticStore::new();
        let source_leaf = path_object(&mut store, triangle());
        let target_leaf =
            path_object_with_rotation(&mut store, triangle(), std::f64::consts::FRAC_PI_2);
        let source = family(&mut store, source_leaf);
        let target = family(&mut store, target_leaf);
        store.attach_to_scene(source).unwrap();
        let mut index = SemanticExecutionIndex::new();
        index.lower_scene(&store).unwrap();
        let object = index.execution_object_id(source_leaf).unwrap();
        let track = PreparedSemanticAnimationTrack {
            animation: SemanticTransactionNodeRef::Existing(source_leaf),
            target: SemanticTransactionNodeRef::Existing(source_leaf),
            execution_object_id: object,
            property: Property::Rotation,
            completion: SemanticAnimationCompletion::Release,
            values: TrackValues::Scalar {
                from: 0.0,
                to: std::f32::consts::FRAC_PI_2,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };

        let without_prior = prepare_matching_shape_activation_correspondence(
            &store,
            &index,
            source,
            target,
            1.0,
            &[],
            |_| Some(effective()),
        )
        .unwrap();
        assert!(without_prior.correspondence().matched_groups.is_empty());

        let with_prior = prepare_matching_shape_activation_correspondence(
            &store,
            &index,
            source,
            target,
            1.0,
            &[track],
            |_| Some(effective()),
        )
        .unwrap();
        assert_eq!(with_prior.correspondence().matched_groups.len(), 1);
        assert_eq!(
            with_prior.source_members()[0].effective.transform.rotation,
            std::f32::consts::FRAC_PI_2
        );
    }
}
