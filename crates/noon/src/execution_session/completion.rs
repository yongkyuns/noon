use std::collections::{BTreeMap, BTreeSet, HashMap};

use noon_compile::{
    ExecutionPatch, PreparedScalarSignalTimelineError, SemanticAnimationCompletion,
};
use noon_core::{
    stage_semantic_scene_lifecycle_membership, ReactiveValue, SemanticFadeDirection,
    SemanticMutationTransaction, SemanticNodeCreation, SemanticNodeId, SemanticObjectProperty,
    SemanticSignalValue, SemanticStore, SemanticTransform,
};
use noon_runtime::{EffectivePropertyWrite, FrameState, RuntimeIdentity};

use crate::execution_segment::ExecutionSegmentToken;
use crate::execution_session::CallbackTermination;
use crate::{ExecutionSegment, ExecutionSession, ExecutionSessionPublicationError};

use super::callback::{
    CALLBACK_EMISSION, CALLBACK_FILL, CALLBACK_OPACITY, CALLBACK_ROTATION, CALLBACK_SCALE,
    CALLBACK_STROKE, CALLBACK_STROKE_WIDTH, CALLBACK_TRANSLATION,
};

/// Failure to atomically release one completed animation segment into authored state.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionSegmentCompletionError {
    ForeignSegment {
        expected: RuntimeIdentity,
        actual: RuntimeIdentity,
    },
    NoPendingCompletion,
    StaleSegment {
        expected: ExecutionSegmentToken,
        actual: ExecutionSegmentToken,
    },
    NotAtBoundary {
        expected: f64,
        actual: f64,
    },
    RequiredCallbackPending,
    CallbackNotCoherent,
    CallbackTerminated(CallbackTermination),
    MissingLifecycleRoot(SemanticNodeId),
    MissingFamilyTransformRoot(SemanticNodeId),
    /// A host-modified domain cannot be released without guessing whether it
    /// should persist. The first reconciliation slice supports only callbacks
    /// that remain active at the endpoint.
    UnsupportedHostDriverRelease(SemanticNodeId),
    ScalarEffectiveValue {
        signal: SemanticNodeId,
        expected: f32,
        actual: Option<ReactiveValue>,
    },
    PreparedScalarTimeline(PreparedScalarSignalTimelineError),
    ScalarTimeline(super::SignalTimelineAppendError),
    InvalidFamilyReplacement,
    ForegroundMembership(noon_core::SemanticSceneOperationError),
    Publication(ExecutionSessionPublicationError),
}

impl std::fmt::Display for ExecutionSegmentCompletionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ForeignSegment { expected, actual } => write!(
                formatter,
                "execution segment belongs to runtime {actual:?}, expected {expected:?}"
            ),
            Self::NoPendingCompletion => {
                formatter.write_str("execution segment has no pending completion")
            }
            Self::StaleSegment { expected, actual } => write!(
                formatter,
                "execution segment token {actual:?} is stale; expected {expected:?}"
            ),
            Self::NotAtBoundary { expected, actual } => write!(
                formatter,
                "execution segment must complete at exact boundary {expected}, current time is {actual}"
            ),
            Self::RequiredCallbackPending => {
                formatter.write_str("a required callback publication is pending")
            }
            Self::CallbackNotCoherent => formatter
                .write_str("required callbacks have not published a coherent endpoint frame"),
            Self::CallbackTerminated(termination) => {
                write!(
                    formatter,
                    "required callback progression terminated: {termination:?}"
                )
            }
            Self::MissingLifecycleRoot(object) => write!(
                formatter,
                "fade completion for semantic object {}:{} has no execution root",
                object.slot(),
                object.generation()
            ),
            Self::MissingFamilyTransformRoot(source) => write!(
                formatter,
                "unequal family Transform completion for source {}:{} has no execution root",
                source.slot(),
                source.generation()
            ),
            Self::UnsupportedHostDriverRelease(object) => write!(
                formatter,
                "host driver release for semantic object {}:{} is ambiguous",
                object.slot(),
                object.generation()
            ),
            Self::ScalarEffectiveValue {
                signal,
                expected,
                actual,
            } => write!(
                formatter,
                "scalar signal {}:{} must equal endpoint {expected} before completion, found {actual:?}",
                signal.slot(),
                signal.generation()
            ),
            Self::PreparedScalarTimeline(error) => error.fmt(formatter),
            Self::ScalarTimeline(error) => error.fmt(formatter),
            Self::InvalidFamilyReplacement => formatter.write_str(
                "segment family replacement is not valid for the current authored topology",
            ),
            Self::ForegroundMembership(error) => error.fmt(formatter),
            Self::Publication(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ExecutionSegmentCompletionError {}

impl From<ExecutionSessionPublicationError> for ExecutionSegmentCompletionError {
    fn from(value: ExecutionSessionPublicationError) -> Self {
        Self::Publication(value)
    }
}

impl ExecutionSession {
    /// Publish one segment's exact authored endpoint, timeline release metadata,
    /// and any continuing callback-owned effective domains as one coherent frame.
    ///
    /// Callers first advance the segment to its exact endpoint through the callback
    /// barrier. Unsupported driver-release cases fail before semantic or runtime
    /// mutation, leaving the endpoint frame and authored store unchanged.
    pub fn complete_segment(
        &mut self,
        store: &mut SemanticStore,
        segment: ExecutionSegment,
    ) -> Result<&FrameState, ExecutionSegmentCompletionError> {
        let actual_time = self.frame().time;
        let callback_publication = self.publication_context();
        let token = segment.token();
        if let Some(token) = token {
            let runtime = self.runtime.runtime_identity();
            if token.runtime() != runtime {
                return Err(ExecutionSegmentCompletionError::ForeignSegment {
                    expected: runtime,
                    actual: token.runtime(),
                });
            }
        }
        if store.identity() != self.store_identity {
            return Err(ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::ForeignSemanticStore,
            ));
        }
        let expected_revision = self.publication_context().scene_revision();
        let actual_revision = store.scene_revision();
        if actual_revision != expected_revision {
            return Err(ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::StaleSceneRevision {
                    expected: expected_revision,
                    actual: actual_revision,
                },
            ));
        }
        if token.is_some_and(|token| self.segment_was_completed(token)) {
            return Ok(self.frame());
        }
        if token.is_none()
            && actual_time >= segment.end_time()
            && self.callback_progression_is_coherent_at(actual_time)
        {
            return Ok(self.frame());
        }
        if actual_time != segment.end_time() {
            return Err(ExecutionSegmentCompletionError::NotAtBoundary {
                expected: segment.end_time(),
                actual: actual_time,
            });
        }
        if let Some(termination) = self.callback_termination {
            return Err(ExecutionSegmentCompletionError::CallbackTerminated(
                termination,
            ));
        }
        if self.pending_callback.is_some() {
            return Err(ExecutionSegmentCompletionError::RequiredCallbackPending);
        }
        if !self.callback_progression_is_coherent_at(actual_time) {
            return Err(ExecutionSegmentCompletionError::CallbackNotCoherent);
        }

        let Some(token) = token else {
            return Ok(self.frame());
        };
        let pending = self
            .pending_segment_completion
            .clone()
            .ok_or(ExecutionSegmentCompletionError::NoPendingCompletion)?;
        if pending.token != token {
            return Err(ExecutionSegmentCompletionError::StaleSegment {
                expected: pending.token,
                actual: token,
            });
        }
        if store.scene_revision() != pending.activation_scene_revision {
            return Err(ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::StaleSceneRevision {
                    expected: pending.activation_scene_revision,
                    actual: store.scene_revision(),
                },
            ));
        }

        let crate::execution_segment::PendingSegmentCompletionKind {
            lifecycle_root,
            lifecycle_removals,
            family_transform,
            family_colors,
            family_styles,
            object_entries: entries,
            scalar_entries,
        } = &pending.kind;
        // Supersession records only the affected exact TrackIds during the live
        // edit. Prune their completion work at this existing segment-wide barrier,
        // preserving the declaration order of every surviving endpoint.
        let surviving_entries = (!pending.superseded_glow_pulse_tracks.is_empty()).then(|| {
            entries
                .iter()
                .filter(|entry| !pending.superseded_glow_pulse_tracks.contains(&entry.track))
                .cloned()
                .collect::<Vec<_>>()
        });
        let entries = surviving_entries.as_deref().unwrap_or(entries);

        for entry in scalar_entries {
            if entry.end_time != actual_time {
                return Err(ExecutionSegmentCompletionError::NotAtBoundary {
                    expected: entry.end_time,
                    actual: actual_time,
                });
            }
            let effective = self.effective_signal_value(entry.signal).cloned();
            if effective != Some(ReactiveValue::Scalar(entry.runtime_endpoint)) {
                return Err(ExecutionSegmentCompletionError::ScalarEffectiveValue {
                    signal: entry.signal,
                    expected: entry.runtime_endpoint,
                    actual: effective,
                });
            }
        }

        let mut semantic = SemanticMutationTransaction::new();
        let mut membership_removals = BTreeMap::<SemanticNodeId, BTreeSet<SemanticNodeId>>::new();
        for entry in scalar_entries {
            semantic.set_scalar_signal_at(entry.signal, entry.authored_endpoint, actual_time);
        }
        for &(root, target) in lifecycle_removals {
            membership_removals.entry(root).or_default().insert(target);
        }
        let visibility_endpoints = entries
            .iter()
            .filter_map(|entry| match entry.completion {
                SemanticAnimationCompletion::Visibility {
                    attachment,
                    remover,
                    ..
                } => Some((
                    attachment,
                    (entry.semantic_object, entry.execution_object, remover),
                )),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        let mut removed_visibility = BTreeSet::new();
        for (&attachment, &(owner, object, remover)) in &visibility_endpoints {
            // The enclosing composition can reverse or return through a child.
            // Release the value evaluated by the common runtime at this barrier,
            // rather than assuming the child's forward authored endpoint.
            let index = self
                .runtime
                .frame_index_for_object(object)
                .expect("pending visibility source has a resident row");
            let endpoint = self.frame().objects[index]
                .effects
                .as_ref()
                .and_then(|stack| stack.get(attachment))
                .and_then(|effect| effect.definition.as_noise_dissolve())
                .expect("pending visibility keeps its exact mask generation");
            if remover {
                let parents = store
                    .node(owner)
                    .expect("pending visibility owner remains live")
                    .parents();
                let [parent] = parents else {
                    return Err(ExecutionSegmentCompletionError::MissingLifecycleRoot(owner));
                };
                membership_removals
                    .entry(*parent)
                    .or_default()
                    .insert(owner);
            }
            if remover || endpoint.is_neutral() {
                removed_visibility.insert(attachment);
            } else {
                semantic.update_effect(
                    attachment,
                    noon_core::EffectUpdate::default()
                        .progress(endpoint.progress())
                        .softness(endpoint.softness())
                        .seed(endpoint.seed()),
                );
            }
        }
        if let Some(replacement) = segment.family_replacement() {
            super::family_transform::validate_matching_family_completion_swap(
                store,
                replacement.root,
                replacement.source,
                replacement.target,
                replacement.target_admitted,
            )
            .map_err(|_| ExecutionSegmentCompletionError::InvalidFamilyReplacement)?;
            membership_removals
                .entry(replacement.root)
                .or_default()
                .insert(replacement.source);
        }
        let family_removals = lifecycle_removals
            .iter()
            .map(|(_, target)| *target)
            .chain(
                segment
                    .family_replacement()
                    .map(|replacement| replacement.source),
            )
            .collect::<BTreeSet<_>>();
        let mut release = Vec::with_capacity(entries.len());
        for entry in entries {
            let removed_with_family =
                matches!(
                    &entry.completion,
                    SemanticAnimationCompletion::Fade {
                        direction: SemanticFadeDirection::Out
                    } | SemanticAnimationCompletion::RevealLifecycle { remove: true }
                ) && has_ancestor_in(store, entry.semantic_object, &family_removals);
            if matches!(
                &entry.completion,
                SemanticAnimationCompletion::Fade {
                    direction: SemanticFadeDirection::Out
                } | SemanticAnimationCompletion::RevealLifecycle { remove: true }
            ) && !removed_with_family
            {
                let root = lifecycle_root.ok_or(
                    ExecutionSegmentCompletionError::MissingLifecycleRoot(entry.semantic_object),
                )?;
                membership_removals
                    .entry(root)
                    .or_default()
                    .insert(entry.semantic_object);
            }
        }
        // One combined display/declaration edit per scope. Matching cleanup's
        // authored target is admitted after removals but before surviving foreground.
        // Planning separate add/remove transactions could resurrect a retired source
        // declaration or write the same membership edge twice.
        for (root, removed) in membership_removals {
            let added = segment
                .family_replacement()
                .filter(|replacement| replacement.root == root && !replacement.target_admitted)
                .map(|replacement| replacement.target);
            stage_semantic_scene_lifecycle_membership(
                store,
                root,
                &removed.into_iter().collect::<Vec<_>>(),
                added.as_slice(),
                &mut semantic,
            )
            .map_err(ExecutionSegmentCompletionError::ForegroundMembership)?;
        }

        // Paint channels carry only their exact semantic fields. Start from the
        // current authored style once per affected object, merge every completed
        // style domain, then emit one replacement so parallel paint channels cannot
        // overwrite each other or unrelated style fields.
        let mut completed_styles = family_styles
            .iter()
            .cloned()
            .map(|(family, mut style)| {
                // Rendered appearance belongs to the ordinary opacity channel.
                // A metadata handoff must not turn an omitted or returning channel
                // into an endpoint write on an unrendered family root.
                if let Some(node) = store
                    .node(family)
                    .filter(|node| node.semantic_object_state().is_none())
                {
                    style.object_opacity = node
                        .family_style()
                        .expect("family metadata owner")
                        .object_opacity;
                }
                (family, style)
            })
            .collect::<BTreeMap<_, _>>();
        for entry in entries {
            let is_style_domain = matches!(
                &entry.completion,
                SemanticAnimationCompletion::Fill { .. }
                    | SemanticAnimationCompletion::Stroke { .. }
                    | SemanticAnimationCompletion::StrokeFlow { .. }
                    | SemanticAnimationCompletion::Property {
                        property: SemanticObjectProperty::ObjectOpacity
                            | SemanticObjectProperty::StrokeWidth
                            | SemanticObjectProperty::Emission,
                        ..
                    }
            );
            if !is_style_domain {
                continue;
            }
            let style = completed_styles
                .entry(entry.semantic_object)
                .or_insert_with(|| {
                    let node = store
                        .node(entry.semantic_object)
                        .expect("pending completion owner remains live at the same scene revision");
                    node.semantic_object_state()
                        .map(|state| &state.style)
                        .or_else(|| node.family_style())
                        .expect("pending style completion has an object or family owner")
                        .clone()
                });
            match &entry.completion {
                SemanticAnimationCompletion::Fill { paint, opacity } => {
                    style.fill = paint.clone();
                    style.fill_opacity = *opacity;
                }
                SemanticAnimationCompletion::Stroke { paint, opacity } => {
                    style.stroke = paint.clone();
                    style.stroke_opacity = *opacity;
                }
                SemanticAnimationCompletion::StrokeFlow { value } => style.stroke_flow = *value,
                SemanticAnimationCompletion::Property {
                    property: SemanticObjectProperty::ObjectOpacity,
                    value: SemanticSignalValue::Scalar(value),
                } => style.object_opacity = *value,
                SemanticAnimationCompletion::Property {
                    property: SemanticObjectProperty::StrokeWidth,
                    value: SemanticSignalValue::Scalar(value),
                } => style.stroke_width = *value,
                SemanticAnimationCompletion::Property {
                    property: SemanticObjectProperty::Emission,
                    value: SemanticSignalValue::Scalar(value),
                } => {
                    style.emission =
                        noon_core::Emission::new(*value).expect("checked material endpoint")
                }
                _ => unreachable!("style-domain completion was classified above"),
            };
        }
        if let Some(completion) = family_transform {
            stage_unequal_family_transform_completion(
                store,
                &mut semantic,
                &mut completed_styles,
                *completion,
            );
        }
        for (family, color) in family_colors {
            semantic.set_family_color(*family, *color);
        }
        for (object, style) in &completed_styles {
            if store
                .node(*object)
                .is_some_and(|node| node.semantic_object_state().is_some())
            {
                semantic.replace_style(*object, style.clone());
            } else {
                semantic.set_family_style(*object, style.clone());
            }
        }

        // A sequential composition may release several tracks for one domain.
        // Reconcile every execution track, but publish only its final authored
        // endpoint once, just as completed style domains are merged above.
        let final_property_entries = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match &entry.completion {
                SemanticAnimationCompletion::Property { property, .. } => {
                    Some(((entry.semantic_object, *property), index))
                }
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let final_priority_entries = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(
                    entry.completion,
                    SemanticAnimationCompletion::Priority { .. }
                )
                .then_some((entry.semantic_object, index))
            })
            .collect::<HashMap<_, _>>();
        let final_content_entries = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(
                    entry.completion,
                    SemanticAnimationCompletion::ContentMorph { .. }
                )
                .then_some((entry.semantic_object, index))
            })
            .collect::<HashMap<_, _>>();
        let final_world_transform_entries = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(
                    entry.completion,
                    SemanticAnimationCompletion::WorldTransform { .. }
                )
                .then_some((entry.semantic_object, index))
            })
            .collect::<HashMap<_, _>>();
        let final_camera_profile_entries = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(
                    entry.completion,
                    SemanticAnimationCompletion::CameraProfile { .. }
                )
                .then_some((entry.semantic_object, index))
            })
            .collect::<HashMap<_, _>>();
        // Child endpoints restore intensity through ordinary track evaluation.
        // Keep a temporary neutral identity until this enclosing segment barrier
        // so a reversing composition can reopen its child without reallocating.
        let removed_glow = pending
            .glow_pulse_attachments
            .iter()
            .filter_map(|(attachment, ownership)| {
                ownership.remove_on_completion.then_some(*attachment)
            })
            .collect::<BTreeSet<_>>();
        stage_glow_completions(store, entries, &removed_glow, &mut semantic)
            .map_err(ExecutionSessionPublicationError::Semantic)?;
        for (index, entry) in entries.iter().enumerate() {
            match &entry.completion {
                SemanticAnimationCompletion::Priority { value } => {
                    if final_priority_entries.get(&entry.semantic_object) == Some(&index) {
                        semantic.set_z_index(entry.semantic_object, *value);
                    }
                }
                SemanticAnimationCompletion::Property { property, value } => {
                    if !matches!(
                        property,
                        SemanticObjectProperty::ObjectOpacity
                            | SemanticObjectProperty::StrokeWidth
                            | SemanticObjectProperty::Emission
                    ) && final_property_entries.get(&(entry.semantic_object, *property))
                        == Some(&index)
                    {
                        semantic.set_property(entry.semantic_object, *property, value.clone());
                    }
                }
                SemanticAnimationCompletion::ContentMorph { content } => {
                    if final_content_entries.get(&entry.semantic_object) == Some(&index) {
                        semantic.replace_content(entry.semantic_object, *content);
                    }
                }
                SemanticAnimationCompletion::WorldTransform { value } => {
                    if final_world_transform_entries.get(&entry.semantic_object) == Some(&index) {
                        semantic.set_object_transform(
                            entry.semantic_object,
                            SemanticTransform::from(*value),
                        );
                    }
                }
                SemanticAnimationCompletion::CameraProfile { profile, near, far } => {
                    if final_camera_profile_entries.get(&entry.semantic_object) == Some(&index) {
                        semantic.set_camera_profile(entry.semantic_object, *profile, *near, *far);
                    }
                }
                SemanticAnimationCompletion::Effect { .. }
                | SemanticAnimationCompletion::Visibility { .. }
                | SemanticAnimationCompletion::Fill { .. }
                | SemanticAnimationCompletion::Stroke { .. }
                | SemanticAnimationCompletion::StrokeFlow { .. }
                | SemanticAnimationCompletion::Fade { .. }
                | SemanticAnimationCompletion::RevealLifecycle { .. }
                | SemanticAnimationCompletion::Release => {}
            }
            // Priority events reconcile into authored state so later direct edits
            // can replace their completed value. Other discrete channels retain
            // their execution history. A kept reveal lifecycle likewise has no
            // semantic reveal field to receive its endpoint, so its completed
            // execution track remains the authoritative persistent reveal history.
            if should_reconcile_execution_track(
                entry.property,
                &entry.completion,
                entry.retain_effective && family_transform.is_none(),
            ) {
                release.push(ExecutionPatch::ReconcileTrack {
                    track: entry.track,
                    object: entry.execution_object,
                    property: entry.property,
                    end_time: entry.end_time,
                });
            }
        }

        let mut effective = Vec::new();
        let mut seen = BTreeSet::new();
        for entry in entries {
            if !seen.insert(entry.semantic_object) {
                continue;
            }
            let domains = self.last_callback_receipt.as_ref().and_then(|receipt| {
                receipt.domains_at(
                    entry.semantic_object,
                    actual_time,
                    self.publication_context(),
                )
            });
            if self
                .runtime
                .object_has_effective_driver(entry.execution_object)
                && domains.is_none()
            {
                return Err(
                    ExecutionSegmentCompletionError::UnsupportedHostDriverRelease(
                        entry.semantic_object,
                    ),
                );
            }
            let Some(domains) = domains else {
                continue;
            };
            if !self
                .callback_schedule
                .continues_for_target(entry.semantic_object)
            {
                return Err(
                    ExecutionSegmentCompletionError::UnsupportedHostDriverRelease(
                        entry.semantic_object,
                    ),
                );
            }
            let object = self
                .effective_semantic_object(store, entry.semantic_object)?
                .object;
            // Preserve only channels actually owned by continuing callbacks;
            // unrelated completed timeline values reconcile independently.
            if domains & CALLBACK_TRANSLATION != 0 {
                effective.push(EffectivePropertyWrite::Translation {
                    object: entry.execution_object,
                    translation: object.transform.translation,
                });
            }
            if domains & CALLBACK_ROTATION != 0 {
                effective.push(EffectivePropertyWrite::Rotation {
                    object: entry.execution_object,
                    rotation: object.transform.rotation,
                });
            }
            if domains & CALLBACK_SCALE != 0 {
                effective.push(EffectivePropertyWrite::Scale {
                    object: entry.execution_object,
                    scale: object.transform.scale,
                });
            }
            if domains & CALLBACK_FILL != 0 {
                effective.push(EffectivePropertyWrite::Fill {
                    object: entry.execution_object,
                    fill: object.style.fill,
                });
            }
            if domains & CALLBACK_STROKE != 0 {
                effective.push(EffectivePropertyWrite::Stroke {
                    object: entry.execution_object,
                    stroke: object.style.stroke,
                });
            }
            if domains & CALLBACK_STROKE_WIDTH != 0 {
                effective.push(EffectivePropertyWrite::StrokeWidth {
                    object: entry.execution_object,
                    stroke_width: object.style.stroke_width,
                });
            }
            if domains & CALLBACK_EMISSION != 0 {
                effective.push(EffectivePropertyWrite::Emission {
                    object: entry.execution_object,
                    emission: object.style.emission,
                });
            }
            if domains & CALLBACK_OPACITY != 0 {
                effective.push(EffectivePropertyWrite::Opacity {
                    object: entry.execution_object,
                    opacity: object.style.opacity,
                });
            }
        }
        let effective = self
            .runtime
            .prepare_effective_property_batch(&effective)
            .map_err(|error| {
                ExecutionSegmentCompletionError::Publication(
                    ExecutionSessionPublicationError::Runtime(error.into()),
                )
            })?;

        // Node removals form the transaction's suffix. Property completion for
        // this or another source must be staged before retiring temporary IDs.
        for attachment in removed_glow {
            semantic.remove_node(attachment);
        }
        for attachment in removed_visibility {
            semantic.remove_node(attachment);
        }
        let prepared = semantic.prepare(store).map_err(|error| {
            ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::Semantic(error),
            )
        })?;
        let timeline_entries = noon_compile::lower_prepared_scalar_signal_timeline_entries(
            &prepared,
            &self.reactive_projection,
        )
        .map_err(ExecutionSegmentCompletionError::PreparedScalarTimeline)?;
        let handled_scalar_signals = timeline_entries
            .iter()
            .map(noon_compile::CompiledScalarSignalTimelineEntry::semantic_signal)
            .collect::<std::collections::HashSet<_>>();
        let timeline = self
            .signal_timeline
            .prepare_append_batch(timeline_entries, actual_time)
            .map_err(ExecutionSegmentCompletionError::ScalarTimeline)?;
        // Completion can restructure display membership even without an unequal
        // Transform. Carry the declaration's validated root through the existing
        // publication boundary; explicit family replacement also supplies its root.
        // The publication layer still rejects unrooted or foreign-root reorders.
        let order_root = match family_transform {
            Some(completion) => Some((*lifecycle_root).ok_or(
                ExecutionSegmentCompletionError::MissingFamilyTransformRoot(completion.source),
            )?),
            None => (*lifecycle_root).or_else(|| {
                segment
                    .family_replacement()
                    .map(|replacement| replacement.root)
            }),
        };
        if let Some(root) = order_root {
            self.apply_prepared_scalar_timeline_transaction_with_execution_at_root(
                prepared,
                release,
                Some(effective),
                super::publication::SemanticPublicationPurpose::SegmentCompletion,
                handled_scalar_signals,
                root,
            )?;
        } else {
            self.apply_prepared_scalar_timeline_transaction_with_execution(
                prepared,
                release,
                Some(effective),
                super::publication::SemanticPublicationPurpose::SegmentCompletion,
                handled_scalar_signals,
            )?;
        }
        self.commit_scalar_timeline_append(timeline);
        self.pending_segment_completion = None;
        self.completed_segment_sequence = Some(token.sequence());
        if (family_transform.is_some() || segment.family_replacement().is_some())
            && self.derived_display_plan.is_some()
        {
            // Stable source topology is now authoritative in the same completion
            // publication, so the identity-free interpolation occurrence must not
            // survive for one extra frame and double-render its endpoint.
            self.derived_display_plan = None;
            self.derived_display_objects.clear();
            self.derived_display_expire_after_publication = false;
        } else if self.derived_display_plan.is_some() {
            self.derived_display_expire_after_publication = true;
        }
        let publication = self.publication_context();
        // Completion preserves continuing callback domains in this exact-time
        // frame. Carry their ownership receipt through the same publication so
        // a subsequent updater removal can retain the endpoint without calling
        // the host again. Stale receipts remain invalid.
        self.carry_callback_ownership_through_completion(actual_time, callback_publication);
        self.callback_schedule
            .carry_completed_publication(actual_time, publication);
        Ok(self.frame())
    }
}

fn stage_unequal_family_transform_completion(
    store: &SemanticStore,
    semantic: &mut SemanticMutationTransaction,
    completed_styles: &mut BTreeMap<SemanticNodeId, noon_core::SemanticStyle>,
    completion: crate::execution_segment::UnequalFamilyTransformCompletion,
) {
    let source_members = store
        .semantic_family_members_checked(completion.source)
        .expect("pending unequal family Transform source remains a family at one scene revision")
        .to_vec();
    let target_members = store
        .semantic_family_members_checked(completion.target_state)
        .expect("pending unequal family Transform target remains a family at one scene revision")
        .to_vec();
    debug_assert!(!source_members.is_empty());
    debug_assert!(!target_members.is_empty());
    debug_assert_ne!(source_members.len(), target_members.len());

    if source_members.len() < target_members.len() {
        // Match Manim's repeat-index alignment. The first occurrence keeps the
        // original source identity; only repeated source occurrences become new
        // semantic children. They copy source-only metadata/bindings, then receive
        // the same authored endpoint domains as the corresponding target child.
        let mut seen_source_indices = BTreeSet::new();
        for (position, &target_member) in target_members.iter().enumerate() {
            let source_index =
                aligned_repeat_index(position, source_members.len(), target_members.len());
            if seen_source_indices.insert(source_index) {
                continue;
            }
            let mut state = store
                .semantic_object_state_checked(source_members[source_index])
                .expect("aligned source member remains an ordinary semantic object")
                .clone();
            let target_state = store
                .semantic_object_state_checked(target_member)
                .expect("aligned target member remains an ordinary semantic object");
            state.content = target_state.content;
            state.transform = target_state.transform;
            state.style = target_state.style.clone();
            // Ordinary Transform preserves source priority. This persistent child
            // is a legitimate copy of the repeated source occurrence, so it keeps
            // source-owned z/role/bindings while receiving target visual domains.

            let copy = semantic.create_node(SemanticNodeCreation::object(state));
            semantic.add_member(completion.source, copy);
            semantic.reorder_member(
                completion.source,
                copy,
                source_members.get(source_index + 1).copied(),
            );
        }
        return;
    }

    // When the target is shorter, Manim pads its copy and fades the repeated
    // target occurrence to zero. Persist that visibility in authored source style
    // so copy/save-state/future sessions observe the same completed topology, then
    // release the execution-only Appearance driver normally.
    let mut seen_target_indices = BTreeSet::new();
    for (position, &source_member) in source_members.iter().enumerate() {
        let target_index =
            aligned_repeat_index(position, target_members.len(), source_members.len());
        if seen_target_indices.insert(target_index) {
            continue;
        }
        let style = completed_styles.entry(source_member).or_insert_with(|| {
            store
                .semantic_object_state_checked(source_member)
                .expect("aligned source member remains live through completion")
                .style
                .clone()
        });
        style.object_opacity = 0.0;
    }
}

fn aligned_repeat_index(position: usize, original_count: usize, aligned_count: usize) -> usize {
    debug_assert!(original_count > 0);
    debug_assert!(aligned_count >= original_count);
    position * original_count / aligned_count
}

fn has_ancestor_in(
    store: &SemanticStore,
    target: SemanticNodeId,
    ancestors: &BTreeSet<SemanticNodeId>,
) -> bool {
    if ancestors.is_empty() {
        return false;
    }
    let mut visited = BTreeSet::new();
    let mut pending = vec![target];
    while let Some(node) = pending.pop() {
        if !visited.insert(node) {
            continue;
        }
        let Some(node) = store.node(node) else {
            return false;
        };
        for &parent in node.parents() {
            if ancestors.contains(&parent) {
                return true;
            }
            pending.push(parent);
        }
    }
    false
}

fn stage_glow_completions(
    store: &SemanticStore,
    entries: &[crate::execution_segment::SegmentCompletionEntry],
    removed: &BTreeSet<SemanticNodeId>,
    semantic: &mut SemanticMutationTransaction,
) -> Result<(), noon_core::SemanticMutationTransactionError> {
    let final_entries = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            if let SemanticAnimationCompletion::Effect { attachment, value } = &entry.completion {
                Some(((*attachment, value.property()), index))
            } else {
                None
            }
        })
        .collect::<HashMap<_, _>>();
    for (index, entry) in entries.iter().enumerate() {
        if let SemanticAnimationCompletion::Effect { attachment, value } = &entry.completion {
            if !removed.contains(attachment)
                && final_entries.get(&(*attachment, value.property())) == Some(&index)
            {
                let index = semantic.mutations().len();
                let definition = store
                    .semantic_effect_state(*attachment)
                    .map_err(|error| noon_core::SemanticMutationTransactionError::Node {
                        index,
                        error,
                    })?
                    .definition();
                let update = value.update(&definition).map_err(|error| {
                    noon_core::SemanticMutationTransactionError::EffectParameter {
                        index,
                        effect: *attachment,
                        error,
                    }
                })?;
                semantic.update_effect(*attachment, update);
            }
        }
    }
    Ok(())
}

fn should_reconcile_execution_track(
    property: noon_core::Property,
    completion: &SemanticAnimationCompletion,
    retain_effective: bool,
) -> bool {
    !retain_effective
        && (!property.is_instant() || property == noon_core::Property::ZIndex)
        && !matches!(
            completion,
            SemanticAnimationCompletion::RevealLifecycle { remove: false }
        )
}

#[cfg(test)]
mod retain_effective_completion_tests {
    use super::*;

    #[test]
    fn retained_presentation_endpoint_skips_only_execution_reconciliation() {
        assert!(should_reconcile_execution_track(
            noon_core::Property::Appearance,
            &SemanticAnimationCompletion::Release,
            false,
        ));
        assert!(!should_reconcile_execution_track(
            noon_core::Property::Appearance,
            &SemanticAnimationCompletion::Release,
            true,
        ));
        assert!(!should_reconcile_execution_track(
            noon_core::Property::Reveal,
            &SemanticAnimationCompletion::RevealLifecycle { remove: false },
            false,
        ));
        assert!(should_reconcile_execution_track(
            noon_core::Property::ZIndex,
            &SemanticAnimationCompletion::Priority { value: 3.0 },
            false,
        ));
    }
}

#[cfg(test)]
mod tests {
    use noon_core::{
        AnimationOptions, Color, HostCallbackId, RateFunction, SemanticMutationTransaction,
        SemanticObjectProperty, SemanticObjectState, SemanticPaint, SemanticStore, SemanticStyle,
        SemanticVec3, StoredGeometry, TrackTiming, Transform2D, Vec2,
    };

    use super::*;

    #[test]
    fn completion_publishes_endpoint_and_releases_history_for_later_authored_writes() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        session.advance_segment_to(segment, 1.0).unwrap();
        assert!(!session.segment_state(segment).is_complete());
        session.complete_segment(&mut store, segment).unwrap();
        assert!(session.segment_state(segment).is_complete());
        assert_eq!(
            store
                .semantic_object_state_checked(object)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(4.0, 0.0, 0.0)
        );

        let mut set_after_play = SemanticMutationTransaction::new();
        set_after_play.set_property(
            object,
            SemanticObjectProperty::Translation,
            SemanticVec3::new(9.0, 0.0, 0.0),
        );
        session
            .apply_semantic_transaction(&mut store, set_after_play)
            .unwrap();
        session.advance_to(2.0).unwrap();
        assert_eq!(session.frame().objects[0].transform.translation.x, 9.0);
        let repeated_publication = session.publication_context();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(session.frame().time, 2.0);
        assert_eq!(session.publication_context(), repeated_publication);

        session.seek(0.5).unwrap();
        assert_eq!(session.frame().objects[0].transform.translation.x, 2.0);
        assert!(session.segment_state(segment).is_complete());
        session.seek(2.0).unwrap();
        assert_eq!(session.frame().objects[0].transform.translation.x, 9.0);
    }

    #[test]
    fn analytic_content_morph_replaces_authored_endpoint_and_releases_render_pair() {
        for returning in [false, true] {
            let mut store = SemanticStore::new();
            let object =
                store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                    radius: 1.0,
                }));
            store.attach_to_scene(object).unwrap();
            let mut target_state = SemanticObjectState::new(StoredGeometry::Rectangle {
                size: Vec2::new(2.0, 2.0),
            });
            target_state.transform.translation = SemanticVec3::new(3.0, -1.0, 0.0);
            target_state.style.fill = Some(SemanticPaint::Solid(Color::RED));
            target_state.style.fill_opacity = 0.5;
            let expected = if returning {
                store.semantic_object_state_checked(object).unwrap().clone()
            } else {
                target_state.clone()
            };
            let target = store.insert_semantic_object(target_state);
            let animation = store
                .insert_semantic_transform_animation(object, target, AnimationOptions::new())
                .unwrap();
            let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
            let segment = session
                .activate_animation_segment(
                    &mut store,
                    animation,
                    AnimationOptions::new()
                        .run_time(2.0)
                        .rate_func(if returning {
                            RateFunction::ThereAndBack
                        } else {
                            RateFunction::Linear
                        }),
                )
                .unwrap();

            session.advance_segment_to(segment, 1.0).unwrap();
            assert!((session.frame().morph(0) - if returning { 1.0 } else { 0.5 }).abs() < 1e-6);
            assert!(matches!(
                session.frame().render_geometry(0),
                Some(noon_core::GeometryRef::VectorPath(path)) if path.morph_target().is_some()
            ));
            assert!(matches!(
                store
                    .semantic_object_state_checked(object)
                    .unwrap()
                    .content
                    .geometry(),
                Some(StoredGeometry::Circle { .. })
            ));

            session.advance_segment_to(segment, 2.0).unwrap();
            session.complete_segment(&mut store, segment).unwrap();
            let authored = store.semantic_object_state_checked(object).unwrap();
            assert_eq!(authored.content, expected.content);
            assert_eq!(authored.transform, expected.transform);
            assert_eq!(authored.style, expected.style);
            assert_eq!(session.frame().morph(0), 0.0);
            assert!(session.frame().render_geometries[0].is_none());
            assert!(session.frame().render_transforms[0].is_none());
            if returning {
                assert!(matches!(
                    session.frame().render_geometry(0),
                    Some(noon_core::GeometryRef::Circle { .. })
                ));
            } else {
                assert!(matches!(
                    session.frame().render_geometry(0),
                    Some(noon_core::GeometryRef::Rectangle { .. })
                ));
            }
        }
    }

    #[test]
    fn paint_completion_coalesces_exact_fields_and_releases_all_channels() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.style.fill = Some(SemanticPaint::Solid(Color::RED));
        target_state.style.fill_opacity = 0.4;
        target_state.style.stroke = Some(SemanticPaint::Solid(Color::GREEN));
        target_state.style.stroke_opacity = 0.25;
        target_state.style.object_opacity = 0.5;
        let expected = target_state.style.clone();
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        session.advance_segment_to(segment, 1.0).unwrap();
        let style = session.frame().objects[0].style;
        let fill = style.fill.unwrap();
        let stroke = style.stroke.unwrap();
        assert!((fill.alpha - 0.7).abs() < 1e-6);
        assert_eq!(
            stroke,
            Color {
                alpha: 0.125,
                ..Color::GREEN
            }
        );
        assert!((style.opacity - 0.75).abs() < 1e-6);

        session.advance_segment_to(segment, 2.0).unwrap();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(
            store.semantic_object_state_checked(object).unwrap().style,
            expected
        );

        let mut after = expected.clone();
        after.fill = Some(SemanticPaint::Solid(Color::BLUE));
        let mut authored = SemanticMutationTransaction::new();
        authored.replace_style(object, after);
        session
            .apply_semantic_transaction(&mut store, authored)
            .unwrap();
        assert_eq!(
            session.frame().objects[0].style.fill,
            Some(Color {
                alpha: 0.4,
                ..Color::BLUE
            })
        );
        assert_eq!(session.frame().objects[0].style.opacity, 0.5);
        assert_eq!(
            session.frame().objects[0].style.stroke,
            Some(Color {
                alpha: 0.25,
                ..Color::GREEN
            })
        );
    }

    #[test]
    fn fill_completion_preserves_bound_opacity_and_stroke_siblings() {
        let mut store = SemanticStore::new();
        let mut source = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        source.style.stroke = Some(SemanticPaint::Solid(Color::WHITE));
        source.style.stroke_opacity = 1.0;
        let object = store.insert_semantic_object(source);
        store.attach_to_scene(object).unwrap();
        let object_opacity = store.insert_semantic_input_signal(0.65_f64).unwrap();
        store
            .bind_semantic_signal(
                object_opacity,
                object,
                SemanticObjectProperty::ObjectOpacity,
            )
            .unwrap();

        let mut target = store.semantic_object_state_checked(object).unwrap().clone();
        target.style.fill = Some(SemanticPaint::Solid(Color::RED));
        target.style.fill_opacity = 0.4;
        let target = store.insert_semantic_object(target);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        session.advance_segment_to(segment, 2.0).unwrap();
        session.complete_segment(&mut store, segment).unwrap();

        let authored = &store.semantic_object_state_checked(object).unwrap().style;
        assert_eq!(authored.fill, Some(SemanticPaint::Solid(Color::RED)));
        assert_eq!(authored.fill_opacity, 0.4);
        assert_eq!(authored.stroke, Some(SemanticPaint::Solid(Color::WHITE)));
        assert_eq!(authored.stroke_opacity, 1.0);
        let effective = session.frame().objects[0].style;
        assert_eq!(
            effective.fill,
            Some(Color {
                alpha: 0.4,
                ..Color::RED
            })
        );
        assert_eq!(authored.object_opacity, 1.0);
        assert_eq!(effective.opacity, 0.65);
        assert_eq!(effective.stroke, Some(Color::WHITE));
    }

    #[test]
    fn sequence_completion_uses_mapped_finish_and_releases_disjoint_style_channels() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();

        let mut fill_target = store.semantic_object_state_checked(object).unwrap().clone();
        fill_target.style.fill = Some(SemanticPaint::Solid(Color::RED));
        fill_target.style.fill_opacity = 0.4;
        let fill_target = store.insert_semantic_object(fill_target);
        let fill = store
            .insert_semantic_transform_animation(
                object,
                fill_target,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        // A full Transform names an absolute destination. Preserve the first
        // child's complete fill state so this second target owns only opacity.
        let mut opacity_target = store
            .semantic_object_state_checked(fill_target)
            .unwrap()
            .clone();
        opacity_target.style.object_opacity = 0.5;
        let opacity_target = store.insert_semantic_object(opacity_target);
        let opacity = store
            .insert_semantic_transform_animation(
                object,
                opacity_target,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        let sequence = store
            .insert_semantic_sequence_animation(
                &[fill, opacity],
                AnimationOptions::new().rate_func(RateFunction::Linear),
            )
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let authored = store
            .semantic_object_state_checked(object)
            .unwrap()
            .style
            .clone();
        let segment = session
            .activate_animation_segment(
                &mut store,
                sequence,
                AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        assert_eq!(segment.end_time(), 2.0);

        session.advance_segment_to(segment, 1.0).unwrap();
        let first_boundary = session.frame().objects[0].style;
        assert_eq!(
            first_boundary.fill,
            Some(Color {
                alpha: 0.4,
                ..Color::RED
            })
        );
        assert_eq!(first_boundary.opacity, 1.0);
        let before_early_completion = session.publication_context();
        assert!(matches!(
            session.complete_segment(&mut store, segment),
            Err(ExecutionSegmentCompletionError::NotAtBoundary {
                expected: 2.0,
                actual: 1.0,
            })
        ));
        assert_eq!(session.publication_context(), before_early_completion);
        assert_eq!(
            store.semantic_object_state_checked(object).unwrap().style,
            authored
        );

        session.seek(0.5).unwrap();
        let half_first = session.frame().objects[0].style;
        assert!((half_first.fill.unwrap().alpha - 0.7).abs() < 1e-6);
        assert_eq!(half_first.opacity, 1.0);
        session.advance_to(1.0).unwrap();
        assert_eq!(session.frame().objects[0].style, first_boundary);

        session.advance_segment_to(segment, 2.0).unwrap();
        let endpoint = session.frame().objects[0].style;
        assert_eq!(
            endpoint.fill,
            Some(Color {
                alpha: 0.4,
                ..Color::RED
            })
        );
        assert_eq!(endpoint.opacity, 0.5);
        let endpoint_publication = session.publication_context();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(session.frame().objects[0].style, endpoint);
        assert_eq!(
            store.semantic_object_state_checked(object).unwrap().style,
            SemanticStyle {
                fill: Some(SemanticPaint::Solid(Color::RED)),
                fill_opacity: 0.4,
                object_opacity: 0.5,
                ..authored
            }
        );
        assert_eq!(
            session.publication_context().scene_revision(),
            endpoint_publication
                .scene_revision()
                .checked_next()
                .unwrap()
        );
        assert_eq!(
            session.publication_context().execution_revision(),
            endpoint_publication
                .execution_revision()
                .checked_next()
                .unwrap()
        );
        assert_eq!(
            session.publication_context().frame_epoch(),
            endpoint_publication.frame_epoch().checked_next().unwrap()
        );
    }

    #[test]
    fn parallel_mapped_leaves_seek_deterministically_and_release_atomically() {
        let mut store = SemanticStore::new();
        let left = store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
            radius: 0.5,
        }));
        let right =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 0.5,
            }));
        store.attach_to_scene(left).unwrap();
        store.attach_to_scene(right).unwrap();

        let mut left_target = store.semantic_object_state_checked(left).unwrap().clone();
        left_target.transform.translation = SemanticVec3::new(-2.0, 1.0, 0.0);
        let left_target = store.insert_semantic_object(left_target);
        let mut right_target = store.semantic_object_state_checked(right).unwrap().clone();
        right_target.transform.translation = SemanticVec3::new(2.0, -1.0, 0.0);
        let right_target = store.insert_semantic_object(right_target);
        let leaf_options = AnimationOptions::new()
            .run_time(1.0)
            .rate_func(RateFunction::Linear);
        let left_animation = store
            .insert_semantic_transform_animation(left, left_target, leaf_options)
            .unwrap();
        let right_animation = store
            .insert_semantic_transform_animation(right, right_target, leaf_options)
            .unwrap();
        let parallel = store
            .insert_semantic_parallel_animation(
                &[left_animation, right_animation],
                AnimationOptions::new().rate_func(RateFunction::ThereAndBack),
            )
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                parallel,
                // Keep the root's authored ThereAndBack rate function; a play
                // rate override would intentionally replace that mapping.
                AnimationOptions::new().run_time(2.0),
            )
            .unwrap();
        session.advance_segment_to(segment, 0.5).unwrap();
        let forward = [
            session.frame().objects[0].transform,
            session.frame().objects[1].transform,
        ];
        assert_eq!(forward[0].translation, Vec2::new(-1.0, 0.5));
        assert_eq!(forward[1].translation, Vec2::new(1.0, -0.5));

        session.seek(0.25).unwrap();
        session.advance_to(0.5).unwrap();
        assert_eq!(session.frame().objects[0].transform, forward[0]);
        assert_eq!(session.frame().objects[1].transform, forward[1]);

        session.advance_segment_to(segment, 1.0).unwrap();
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(-2.0, 1.0)
        );
        assert_eq!(
            session.frame().objects[1].transform.translation,
            Vec2::new(2.0, -1.0)
        );
        session.advance_segment_to(segment, 1.5).unwrap();
        assert_eq!(session.frame().objects[0].transform, forward[0]);
        assert_eq!(session.frame().objects[1].transform, forward[1]);

        // ThereAndBack ordinarily maps alpha one back to zero. The execution
        // endpoint follows the runtime finish contract and settles both leaves
        // to their exact targets before reconciliation releases the drivers.
        session.advance_segment_to(segment, 2.0).unwrap();
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(-2.0, 1.0)
        );
        assert_eq!(
            session.frame().objects[1].transform.translation,
            Vec2::new(2.0, -1.0)
        );
        let endpoint_publication = session.publication_context();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(-2.0, 1.0)
        );
        assert_eq!(
            session.frame().objects[1].transform.translation,
            Vec2::new(2.0, -1.0)
        );
        assert_eq!(
            store
                .semantic_object_state_checked(left)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(-2.0, 1.0, 0.0)
        );
        assert_eq!(
            store
                .semantic_object_state_checked(right)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(2.0, -1.0, 0.0)
        );
        let completed = session.publication_context();
        assert_eq!(
            completed.scene_revision(),
            endpoint_publication
                .scene_revision()
                .checked_next()
                .unwrap()
        );
        assert_eq!(
            completed.execution_revision(),
            endpoint_publication
                .execution_revision()
                .checked_next()
                .unwrap()
        );
        assert_eq!(
            completed.frame_epoch(),
            endpoint_publication.frame_epoch().checked_next().unwrap()
        );
    }

    #[test]
    fn scalar_timeline_preserves_forward_seek_after_released_affine_history() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let tracker = store.insert_semantic_input_signal(0.0_f64).unwrap();
        store
            .bind_semantic_signal(tracker, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        let mut scalar_track = SemanticMutationTransaction::new();
        scalar_track.add_scalar_signal_track(
            tracker,
            0.0,
            2.0,
            TrackTiming::new(0.0, 2.0, RateFunction::Linear),
        );
        scalar_track.apply(&mut store).unwrap();

        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        session.advance_segment_to(segment, 1.0).unwrap();
        session.complete_segment(&mut store, segment).unwrap();

        let mut set_after_play = SemanticMutationTransaction::new();
        set_after_play.set_property(
            object,
            SemanticObjectProperty::Translation,
            SemanticVec3::new(9.0, 0.0, 0.0),
        );
        session
            .apply_semantic_transaction(&mut store, set_after_play)
            .unwrap();
        session.advance_to(2.0).unwrap();

        session.seek(0.5).unwrap();
        assert_eq!(session.frame().objects[0].transform.translation.x, 2.0);
        assert_eq!(session.frame().objects[0].transform.rotation, 0.5);
        session.seek(2.0).unwrap();
        let explicit_seek = session.frame().objects[0].clone();
        assert_eq!(explicit_seek.transform.translation.x, 9.0);
        assert_eq!(explicit_seek.transform.rotation, 2.0);

        session.seek(0.5).unwrap();
        session.advance_to(2.0).unwrap();
        assert_eq!(session.frame().objects[0], explicit_seek);
    }

    #[test]
    fn completed_segment_rejects_an_out_of_band_store_revision() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        session
            .advance_segment_to(segment, segment.end_time())
            .unwrap();
        session.complete_segment(&mut store, segment).unwrap();

        let expected = session.publication_context().scene_revision();
        let mut out_of_band = SemanticMutationTransaction::new();
        out_of_band.set_property(
            object,
            SemanticObjectProperty::Translation,
            SemanticVec3::new(8.0, 0.0, 0.0),
        );
        out_of_band.apply(&mut store).unwrap();
        let actual = store.scene_revision();
        let publication = session.publication_context();
        let frame = session.frame().clone();

        assert_eq!(
            session.complete_segment(&mut store, segment),
            Err(ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::StaleSceneRevision { expected, actual }
            ))
        );
        assert_eq!(session.publication_context(), publication);
        assert_eq!(session.frame(), &frame);
    }

    #[test]
    fn wait_completion_rejects_an_out_of_band_store_revision() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let wait = session.wait_segment(1.0).unwrap();
        session.advance_segment_to(wait, wait.end_time()).unwrap();

        let expected = session.publication_context().scene_revision();
        let mut out_of_band = SemanticMutationTransaction::new();
        out_of_band.set_property(
            object,
            SemanticObjectProperty::Translation,
            SemanticVec3::new(2.0, 0.0, 0.0),
        );
        out_of_band.apply(&mut store).unwrap();
        let actual = store.scene_revision();
        let publication = session.publication_context();
        let frame = session.frame().clone();

        assert_eq!(
            session.complete_segment(&mut store, wait),
            Err(ExecutionSegmentCompletionError::Publication(
                ExecutionSessionPublicationError::StaleSceneRevision { expected, actual }
            ))
        );
        assert_eq!(session.publication_context(), publication);
        assert_eq!(session.frame(), &frame);
    }

    #[test]
    fn cloned_session_rejects_an_original_segment_without_mutation() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(1.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new().rate_func(RateFunction::Linear),
            )
            .unwrap();
        session
            .advance_segment_to(segment, segment.end_time())
            .unwrap();
        let mut clone = session.clone();
        let before = clone.frame().clone();

        assert!(matches!(
            clone.complete_segment(&mut store, segment),
            Err(ExecutionSegmentCompletionError::ForeignSegment { .. })
        ));
        assert_eq!(clone.frame(), &before);
    }

    #[test]
    fn zero_length_wait_cannot_complete_before_its_required_callback() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut updater = SemanticMutationTransaction::new();
        updater.add_updater(object, HostCallbackId::new(1), 0.0, None);
        updater.apply(&mut store).unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let wait = session.wait_segment(0.0).unwrap();

        assert_eq!(
            session.complete_segment(&mut store, wait).unwrap_err(),
            ExecutionSegmentCompletionError::CallbackNotCoherent,
        );
        let overlay = match session.advance_to_callback_barrier(0.0).unwrap() {
            crate::execution_session::CallbackAdvance::HostRequired { overlay, .. } => overlay,
            crate::execution_session::CallbackAdvance::Ready(_) => {
                panic!("time-zero callback phase is required")
            }
        };
        assert_eq!(
            session.complete_segment(&mut store, wait).unwrap_err(),
            ExecutionSegmentCompletionError::RequiredCallbackPending,
        );
        session
            .commit_required_callback_phase(overlay.finish())
            .unwrap();
        session.complete_segment(&mut store, wait).unwrap();
        assert!(session.segment_state(wait).is_complete());
    }

    #[test]
    fn active_callback_endpoint_is_carried_with_authored_timeline_completion() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut updater = SemanticMutationTransaction::new();
        updater.add_updater(object, HostCallbackId::new(1), 0.0, None);
        updater.apply(&mut store).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        target_state.transform.orientation = noon_core::SemanticOrientation::Planar(0.75);
        target_state.style.emission = noon_core::Emission::new(63.0).unwrap();
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        let initial = match session.advance_to_callback_barrier(1.0).unwrap() {
            crate::execution_session::CallbackAdvance::HostRequired { overlay, .. } => overlay,
            crate::execution_session::CallbackAdvance::Ready(_) => {
                panic!("time-zero callback phase is required")
            }
        };
        session
            .commit_required_callback_phase(initial.finish())
            .unwrap();
        let mut endpoint = match session.advance_to_callback_barrier(1.0).unwrap() {
            crate::execution_session::CallbackAdvance::HostRequired { overlay, .. } => overlay,
            crate::execution_session::CallbackAdvance::Ready(_) => {
                panic!("endpoint callback phase is required")
            }
        };
        endpoint
            .write(
                crate::integration::EffectiveSemanticPropertyWrite::Translation {
                    object,
                    translation: Vec2::new(5.0, 1.0),
                },
            )
            .unwrap();
        let emission = noon_core::Emission::new(7.000000000000001).unwrap();
        endpoint
            .write(
                crate::integration::EffectiveSemanticPropertyWrite::Emission { object, emission },
            )
            .unwrap();
        session
            .commit_required_callback_phase(endpoint.finish())
            .unwrap();

        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(
            store
                .semantic_object_state_checked(object)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(4.0, 0.0, 0.0)
        );
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(5.0, 1.0)
        );
        assert_eq!(session.frame().objects[0].transform.rotation, 0.75);
        assert_eq!(session.frame().objects[0].style.emission, emission);
        assert_eq!(
            store
                .semantic_object_state_checked(object)
                .unwrap()
                .style
                .emission
                .strength(),
            63.0
        );
        assert!(session.segment_state(segment).is_complete());
        assert!(matches!(
            session.advance_to_callback_barrier(1.0).unwrap(),
            crate::execution_session::CallbackAdvance::Ready(_)
        ));
        let mut remove = SemanticMutationTransaction::new();
        remove.remove_updater(object, HostCallbackId::new(1), 1.0);
        session
            .apply_semantic_transaction(&mut store, remove)
            .unwrap();
        assert_eq!(
            store
                .semantic_object_state_checked(object)
                .unwrap()
                .transform
                .translation,
            SemanticVec3::new(5.0, 1.0, 0.0),
            "removal after segment completion retains the last callback endpoint"
        );
        assert!(matches!(
            session.advance_to_callback_barrier(1.5).unwrap(),
            crate::execution_session::CallbackAdvance::Ready(_)
        ));
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(5.0, 1.0)
        );
        assert_eq!(session.frame().objects[0].transform.rotation, 0.75);
    }

    #[test]
    fn unreceipted_effective_driver_rejects_completion_atomically() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        session
            .advance_segment_to(segment, segment.end_time())
            .unwrap();
        let mut overlay = session
            .begin_required_callback_phase(segment.end_time(), [object])
            .unwrap();
        overlay
            .set_transform(
                object,
                Transform2D {
                    translation: Vec2::new(5.0, 1.0),
                    ..Transform2D::IDENTITY
                },
            )
            .unwrap();
        session
            .commit_required_callback_phase(overlay.finish())
            .unwrap();
        session.last_callback_receipt = None;
        let revision = store.scene_revision();
        let publication = session.publication_context();
        let frame = session.frame().clone();

        assert_eq!(
            session.complete_segment(&mut store, segment),
            Err(ExecutionSegmentCompletionError::UnsupportedHostDriverRelease(object))
        );
        assert_eq!(store.scene_revision(), revision);
        assert_eq!(session.publication_context(), publication);
        assert_eq!(session.frame(), &frame);
        assert!(!session.segment_state(segment).is_complete());
    }

    #[test]
    fn family_replacement_is_atomic_at_exact_segment_completion() {
        let mut store = SemanticStore::new();
        let source_leaf =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        let source_family = store.insert_family();
        store.add_member(source_family, source_leaf).unwrap();

        let mut target_state = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        target_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        let target_leaf = store.insert_semantic_object(target_state);
        let target_family = store.insert_family();
        store.add_member(target_family, target_leaf).unwrap();

        let root = store.insert_family();
        store.add_member(root, source_family).unwrap();
        let animation = store
            .insert_semantic_transform_animation(source_leaf, target_leaf, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_root(&store, root).unwrap();
        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap()
            .with_family_replacement(root, source_family, target_family, false);

        let source_execution = session
            .execution_index
            .execution_object_id(source_leaf)
            .unwrap();
        assert!(session
            .execution_index
            .execution_object_id(target_leaf)
            .is_none());
        assert_eq!(
            store.semantic_family_members_checked(root).unwrap(),
            &[source_family]
        );

        session.advance_segment_to(segment, 0.5).unwrap();
        let before = session.publication_context();
        assert!(matches!(
            session.complete_segment(&mut store, segment),
            Err(ExecutionSegmentCompletionError::NotAtBoundary {
                expected: 1.0,
                actual: 0.5,
            })
        ));
        assert_eq!(session.publication_context(), before);
        assert_eq!(
            store.semantic_family_members_checked(root).unwrap(),
            &[source_family]
        );

        session.advance_segment_to(segment, 1.0).unwrap();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(
            store.semantic_family_members_checked(root).unwrap(),
            &[target_family]
        );
        assert_eq!(
            session.execution_index.execution_object_id(source_leaf),
            Some(source_execution)
        );
        assert!(session
            .runtime
            .frame_index_for_object(source_execution)
            .is_none());
        assert!(session
            .execution_index
            .execution_object_id(target_leaf)
            .is_some());
        let target_execution = session
            .execution_index
            .execution_object_id(target_leaf)
            .unwrap();
        let target_index = session
            .runtime
            .frame_index_for_object(target_execution)
            .expect("replacement target must be live");
        assert_eq!(
            (0..session.frame().objects.len())
                .filter(|&index| session.runtime.object_slot_is_live(index))
                .count(),
            1
        );
        assert_eq!(
            session.frame().objects[target_index]
                .transform
                .translation
                .x,
            4.0
        );

        let completed = session.publication_context();
        session.complete_segment(&mut store, segment).unwrap();
        assert_eq!(session.publication_context(), completed);
        assert_eq!(
            store.semantic_family_members_checked(root).unwrap(),
            &[target_family]
        );
    }
}

#[cfg(test)]
mod glow_completion_tests {
    use super::*;
    use crate::execution_segment::SegmentCompletionEntry;
    use crate::{Mobject, Scene};
    use noon_core::{Color, EffectTrackValue, EffectUpdate, Glow, ObjectId, TrackId};

    fn fixture() -> (Scene, Mobject, SemanticNodeId) {
        let mut scene = Scene::new();
        let source = scene.circle(0.4).unwrap();
        scene
            .set_glow(
                &source,
                EffectUpdate::default().intensity(0.4).color(Color::RED),
            )
            .unwrap();
        let id = source.get_effect("glow").unwrap().node_id();
        (scene, source, id)
    }
    fn entry(
        source: &Mobject,
        attachment: SemanticNodeId,
        value: EffectTrackValue,
        sequence: u64,
    ) -> SegmentCompletionEntry {
        SegmentCompletionEntry {
            semantic_object: source.node_id(),
            completion: SemanticAnimationCompletion::Effect { attachment, value },
            execution_object: ObjectId::new(1),
            property: value.property(),
            track: TrackId::new(sequence),
            end_time: sequence as f64,
            retain_effective: false,
        }
    }
    fn definition(store: &SemanticStore, attachment: SemanticNodeId) -> Glow {
        let effect = (store
            .semantic_effect_state(attachment)
            .unwrap()
            .definition())
        .as_glow()
        .unwrap();
        effect
    }
    #[test]
    fn final_glow_completion_owns_only_its_parameter_and_coalesces_sequential_endpoints() {
        let (mut scene, source, attachment) = fixture();
        // Later persistent color edit must survive intensity completion.
        scene
            .set_glow(&source, EffectUpdate::default().color(Color::BLUE))
            .unwrap();
        let entries = [
            entry(&source, attachment, EffectTrackValue::Intensity(1.4), 1),
            entry(&source, attachment, EffectTrackValue::Intensity(0.7), 2),
        ];
        let mut tx = SemanticMutationTransaction::new();
        stage_glow_completions(
            &scene.integration_store().borrow(),
            &entries,
            &BTreeSet::new(),
            &mut tx,
        )
        .unwrap();
        assert_eq!(tx.mutations().len(), 1);
        let mut store = scene.integration_store().borrow_mut();
        let revision = store.scene_revision();
        let prepared = tx.prepare(&mut store).unwrap();
        assert_eq!(definition(prepared.store(), attachment).intensity(), 0.4);
        assert_eq!(prepared.store().scene_revision(), revision);
        prepared.commit();
        assert_eq!(definition(&store, attachment).intensity(), 0.7);
        assert_eq!(definition(&store, attachment).color(), Color::BLUE);
        for entry in &entries {
            assert!(should_reconcile_execution_track(
                entry.property,
                &entry.completion,
                false
            ));
        }
    }
    #[test]
    fn stale_completion_does_not_mutate_new_generation_or_other_pending_channels() {
        let (mut scene, source, old) = fixture();
        scene.remove_glow(&source).unwrap();
        scene
            .set_glow(&source, EffectUpdate::default().intensity(0.6))
            .unwrap();
        let new = source.get_effect("glow").unwrap().node_id();
        assert_ne!(old, new);
        let entries = [
            entry(&source, new, EffectTrackValue::Color(Color::BLUE), 1),
            entry(&source, old, EffectTrackValue::Intensity(7.0), 2),
        ];
        let revision = scene.revision();
        let before = definition(&scene.integration_store().borrow(), new);
        let mut tx = SemanticMutationTransaction::new();
        assert!(stage_glow_completions(
            &scene.integration_store().borrow(),
            &entries,
            &BTreeSet::new(),
            &mut tx
        )
        .is_err());
        let store = scene.integration_store().borrow();
        assert_eq!(store.scene_revision(), revision);
        assert_eq!(definition(&store, new), before);
    }
}
