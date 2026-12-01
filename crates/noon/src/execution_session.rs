mod callback;
mod completion;
mod dissolve;
mod effective_content;
mod family_effect_target;
mod family_transform;
#[cfg(test)]
mod family_transform_tests;
mod glow_pulse;
mod input;
mod inspection;
#[cfg(test)]
mod matching_foreground_tests;
mod translation_drag;
#[cfg(test)]
mod translation_drag_tests;
#[cfg(any(feature = "prepared-prefix", test))]
mod viewer_drag;
pub use input::{
    ExecutionSessionInputError, NativePointerInputPublication, NativePointerInputToken,
    PointerFrameError, PointerFrameSnapshot, PointerFrameView,
};
pub use inspection::{
    InspectionNavigationError, PlanarPickCache, PlanarPickFrame, PlanarViewerPointer,
    SpatialPickCache, SpatialPickFrame, SpatialPointerInput, SpatialPointerPhase, ViewerIndication,
};
pub use translation_drag::{TranslationDragError, TranslationDragReceipt, TranslationDragUndo};
mod hover;
pub use hover::PointerHoverTransition;
mod feedback;
mod picking;
pub use feedback::{FeedbackTarget, FeedbackTargets};
pub use picking::{PointerFillOutcome, PointerFillQuery, PointerFillUnsupported};
mod interactions;
mod mesh_sample;
pub(crate) use mesh_sample::MeshSample;
mod maintenance;
#[cfg(test)]
mod maintenance_tests;
mod selection;
pub use maintenance::ExecutionSessionMaintenanceError;
pub use selection::{
    pointer_selection_overlay_color, PointerSelectionClick, PointerSelectionHighlight,
    PointerSelectionPresentation,
};
mod publication;
mod replay;
pub use callback::{
    CallbackAdvance, CallbackPhaseOverlay, CallbackPhaseToken, CallbackReadRequest,
    CallbackReadValue, CallbackRegionAdvance, CallbackRendererDirtyClassification,
    CallbackRendererObservationOutcome, CallbackSequence, CallbackTermination,
    CallbackTerminationKind, CommittedCallbackRendererObservation, EffectivePropertyBatch,
    EffectiveSemanticPropertyWrite, ExecutionSessionCallbackError,
    ExecutionSessionCallbackReadError, RequiredCallbackInvocation,
};
pub use completion::ExecutionSegmentCompletionError;
pub use effective_content::ExecutionSessionContentError;
pub use noon_runtime::SignalTimelineAppendError;
pub(crate) use publication::EffectiveSemanticObject;
pub use publication::{
    ExecutionSessionPublicationError, StagedEffectPublication, StructuralPublicationStats,
};
#[cfg(feature = "prepared-prefix")]
pub use replay::PrefixReader;
pub use replay::SourceExecutionRequirement;

use callback::{CallbackPublicationReceipt, CallbackSchedule, PendingCallbackPhase};
use noon_runtime::SignalTimelineSchedule;

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::animation_request::MethodFamilyAppearance;
use crate::execution_segment::{
    ExecutionSegment, ExecutionSegmentError, ExecutionSegmentSequence, ExecutionSegmentToken,
    PendingSegmentCompletion, PendingSegmentCompletionKind, ScalarSegmentCompletionEntry,
    SegmentCompletionEntry, UnequalFamilyTransformCompletion,
};
use crate::live_session::{DrawBorderThenFillOptions, IndicateOptions, SubsetDisplayMode};
use noon_compile::{
    derive_prepared_scalar_animation_tracks, lower_prepared_animation_activation,
    lower_prepared_family_transform_channels, lower_prepared_matching_family_transform_payload,
    lower_prepared_path_motion_tracks, lower_prepared_scalar_signal_timeline_entries_with_resolver,
    lower_prepared_scalar_signal_timeline_entry, lower_prepared_semantic_animation_schedule,
    lower_semantic_execution, lower_semantic_execution_root,
    lower_semantic_execution_root_with_animation_root_at, prepare_family_transform_activations,
    prepare_matching_family_transform_activation, CompilePatchError, EffectiveAnimationProperties,
    ExecutionPatch, PreparedScalarAnimationTrackError, PreparedScalarSignalTimelineError,
    PreparedSemanticAnimationLoweringError, PreparedSemanticAnimationScheduleError,
    PreparedSemanticScheduledAnimationPayload, SemanticAffineAnimationTrackError,
    SemanticAnimationScheduleError, SemanticExecutionIndex, SemanticExecutionLoweringError,
    SemanticExecutionLoweringOutput, SemanticExecutionReachability, SemanticReactiveProjection,
};
use noon_core::{
    AnimationOptions, Camera2DState, ObjectId, RateFunction, ReactiveError, ReactiveValue, Rect,
    SemanticAffineLifecycleDirection, SemanticAffineLifecycleEndpoint,
    SemanticAnimationCompositionKind, SemanticFadeDirection, SemanticFamilyTransformMode,
    SemanticMutationTransaction, SemanticMutationTransactionResult, SemanticNodeCreation,
    SemanticNodeId, SemanticScalarSignalQueryError, SemanticSceneOperationError, SemanticStore,
    SemanticTransactionNodeRef, TimelineError, TrackDefinition, TrackId,
};
use noon_runtime::{
    DerivedDisplayAnimationPlan, DerivedDisplayObject, EvaluationError, ExecutionSpatialIndex,
    FrameChanges, FrameState, RendererPublication, RuntimeWakeState, SceneInstance,
    SpatialIndexUpdateStats, SpatialQueryStats,
};

fn resolve_committed_node(
    node: SemanticTransactionNodeRef,
    result: &SemanticMutationTransactionResult,
) -> SemanticNodeId {
    match node {
        SemanticTransactionNodeRef::Existing(node) => node,
        SemanticTransactionNodeRef::Pending(token) => result
            .resolve(token)
            .expect("prepared animation reference must resolve through its semantic commit"),
    }
}

/// Request-local order and duplicate detection; the core planner owns membership.
#[derive(Default)]
struct AnimationAdmissions {
    ordered: Vec<SemanticTransactionNodeRef>,
    seen: HashSet<SemanticTransactionNodeRef>,
}

impl AnimationAdmissions {
    fn insert(&mut self, target: SemanticTransactionNodeRef) -> bool {
        if !self.seen.insert(target) {
            return false;
        }
        self.ordered.push(target);
        true
    }

    fn is_empty(&self) -> bool {
        self.ordered.is_empty()
    }
}

/// Mutable transaction state shared while recursively staging a composition.
struct CompositionStaging<'a> {
    family_colors: &'a mut std::collections::BTreeMap<SemanticNodeId, noon_core::Color>,
    family_styles: &'a mut std::collections::BTreeMap<SemanticNodeId, noon_core::SemanticStyle>,
    declaration: &'a mut SemanticMutationTransaction,
    admitted: &'a mut AnimationAdmissions,
    removals: &'a mut Vec<(SemanticNodeId, SemanticTransactionNodeRef)>,
    callback_intervals: &'a mut Vec<(
        noon_core::SemanticLocalNodeToken,
        SemanticNodeId,
        noon_core::HostCallbackId,
    )>,
}

fn stage_animation_admissions(
    store: &SemanticStore,
    root: SemanticNodeId,
    targets: &[SemanticTransactionNodeRef],
    declaration: &mut SemanticMutationTransaction,
) -> Result<(), ExecutionSessionAnimationError> {
    noon_core::stage_semantic_scene_admission(store, root, targets, declaration)
        .map_err(|error| ExecutionSessionAnimationError::InvalidComposition(error.to_string()))
}

enum ShaderPublicationPreparation<'a> {
    Collect(&'a mut Vec<noon_core::WgslEffectProgram>),
    Publish(&'a [noon_core::WgslEffectProgram]),
}

#[derive(Clone)]
enum PreparedAnimationLifecycle {
    Introduce(SemanticNodeId),
    FadeOut(SemanticNodeId),
    AffineRemove {
        root: SemanticNodeId,
        target: SemanticNodeId,
        admitted: bool,
    },
    Composition {
        root: SemanticNodeId,
        admits: bool,
        family_colors: Vec<(SemanticNodeId, noon_core::Color)>,
        family_styles: Vec<(SemanticNodeId, noon_core::SemanticStyle)>,
        removals: Vec<(SemanticNodeId, SemanticTransactionNodeRef)>,
        callback_intervals: Vec<(
            noon_core::SemanticLocalNodeToken,
            SemanticNodeId,
            noon_core::HostCallbackId,
        )>,
    },
}

/// Inert recursive declaration input for one atomic live composition.
///
/// The tree borrows no execution state and owns only its child topology. All semantic
/// identity, schedule lowering, admission, and runtime publication remain transaction-local
/// until `declare_and_activate_composition` succeeds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SemanticCompositionRequest {
    FocusOn {
        focus: crate::FocusOnOptions,
        options: AnimationOptions,
    },
    TransformTo {
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        interpolation: noon_core::SemanticTransformInterpolation,
        complete_priority: bool,
        options: AnimationOptions,
    },
    /// Candidate-local method target captured by direct Rust authoring. Its
    /// target identity and effect copies are allocated only by the same atomic
    /// declaration transaction that admits and activates the animation.
    MethodTarget {
        source: SemanticNodeId,
        target_state: Box<noon_core::SemanticObjectState>,
        interpolation: noon_core::SemanticTransformInterpolation,
        options: AnimationOptions,
    },
    /// An owned fixed-membership family endpoint staged in the admission transaction.
    FamilyMethodTarget {
        source: SemanticNodeId,
        target: Box<crate::animation_request::FamilyMethodTarget>,
        options: AnimationOptions,
    },
    FamilyObjectOpacity {
        source: SemanticNodeId,
        opacity: f64,
        motion: Option<Box<crate::animation_request::FamilyMethodTarget>>,
        options: AnimationOptions,
    },
    MoveAlongPath {
        target: SemanticNodeId,
        path: SemanticNodeId,
        options: AnimationOptions,
    },
    CallbackInterval {
        target: SemanticNodeId,
        callback: noon_core::HostCallbackId,
        options: AnimationOptions,
    },
    LayoutReplaceInterval {
        target: SemanticNodeId,
        layout_target: SemanticNodeId,
        fallback: noon_core::HostCallbackId,
        options: AnimationOptions,
    },
    /// Candidate-local result of shared pure-expression specialization.
    ResolvedLayoutReplace {
        target: SemanticNodeId,
        endpoints: Box<(
            noon_core::SemanticTransform2_5D,
            noon_core::SemanticObjectState,
        )>,
        options: AnimationOptions,
    },
    WorldTransform {
        target: SemanticNodeId,
        transform: noon_core::SemanticWorldTransform3D,
        options: AnimationOptions,
    },
    CameraProfile {
        target: SemanticNodeId,
        profile: noon_core::ManimCamera3DProfile,
        options: AnimationOptions,
    },
    FamilyTransformTo {
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        options: AnimationOptions,
    },
    FamilyMethodTargetTo {
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        options: AnimationOptions,
    },
    MatchingFamilyTransformTo {
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        options: AnimationOptions,
    },
    MatchingSourceFamilyTransformTo {
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        key_map: std::sync::Arc<[(String, String)]>,
        options: AnimationOptions,
    },
    Indicate {
        target: SemanticNodeId,
        indication: IndicateOptions,
        scale_center: noon_core::SemanticVec3,
        options: AnimationOptions,
    },
    GlowPulse {
        target: SemanticNodeId,
        intensity: f64,
        options: AnimationOptions,
    },
    Dissolve {
        target: SemanticNodeId,
        direction: noon_core::DissolveDirection,
        style: noon_core::DissolveStyle,
        options: AnimationOptions,
    },
    FamilyIndicate {
        target: SemanticNodeId,
        indication: IndicateOptions,
        scale_center: noon_core::SemanticVec3,
        options: AnimationOptions,
    },
    DrawBorderThenFill {
        target: SemanticNodeId,
        outline: DrawBorderThenFillOptions,
        options: AnimationOptions,
    },
    FamilyDrawBorderThenFill {
        target: SemanticNodeId,
        outline: DrawBorderThenFillOptions,
        options: AnimationOptions,
    },
    FamilySubsetDisplay {
        target: SemanticNodeId,
        mode: SubsetDisplayMode,
        options: AnimationOptions,
    },
    FamilyFade {
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
        options: AnimationOptions,
    },
    FamilyArrowGrow {
        target: SemanticNodeId,
        endpoint: noon_core::SemanticAffineLifecycleEndpoint,
        options: AnimationOptions,
    },
    TextWrite {
        target: SemanticNodeId,
        reverse_member_order: bool,
        options: AnimationOptions,
    },
    FamilyTextWrite {
        target: SemanticNodeId,
        reverse_member_order: bool,
        options: AnimationOptions,
    },
    TextReveal {
        target: SemanticNodeId,
        reverse: bool,
        options: AnimationOptions,
    },
    FamilyReveal {
        target: SemanticNodeId,
        reverse: bool,
        options: AnimationOptions,
    },
    PassingFlash {
        target: SemanticNodeId,
        time_width: f64,
        options: AnimationOptions,
    },
    Rotate {
        target: SemanticNodeId,
        angle: f64,
        hold_origin: bool,
        options: AnimationOptions,
    },
    ValueTracker {
        signal: SemanticNodeId,
        target: f64,
        options: AnimationOptions,
    },
    Wait {
        duration: f64,
    },
    Add {
        target: SemanticNodeId,
        options: AnimationOptions,
    },
    Fade {
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
        endpoint: noon_core::SemanticFadeEndpoint,
        options: AnimationOptions,
    },
    Create {
        target: SemanticNodeId,
        options: AnimationOptions,
    },
    Uncreate {
        target: SemanticNodeId,
        options: AnimationOptions,
    },
    AffineLifecycle {
        target: SemanticNodeId,
        direction: SemanticAffineLifecycleDirection,
        endpoint: SemanticAffineLifecycleEndpoint,
        options: AnimationOptions,
    },
    Composition {
        kind: SemanticAnimationCompositionKind,
        children: Vec<SemanticCompositionRequest>,
        options: AnimationOptions,
    },
}

impl SemanticCompositionRequest {
    /// Direct leaf target used to reject competing parallel introductions.
    /// Compound requests are validated while staging their children.
    const fn direct_leaf_target(&self) -> Option<SemanticNodeId> {
        match self {
            Self::TransformTo { source, .. }
            | Self::MethodTarget { source, .. }
            | Self::FamilyMethodTarget { source, .. }
            | Self::FamilyObjectOpacity { source, .. }
            | Self::WorldTransform { target: source, .. }
            | Self::CameraProfile { target: source, .. }
            | Self::FamilyTransformTo { source, .. }
            | Self::FamilyMethodTargetTo { source, .. }
            | Self::MatchingFamilyTransformTo { source, .. }
            | Self::MatchingSourceFamilyTransformTo { source, .. } => Some(*source),
            Self::CallbackInterval { target, .. }
            | Self::LayoutReplaceInterval { target, .. }
            | Self::ResolvedLayoutReplace { target, .. } => Some(*target),
            Self::MoveAlongPath { target, .. } => Some(*target),
            Self::Indicate { target, .. }
            | Self::GlowPulse { target, .. }
            | Self::Dissolve { target, .. }
            | Self::FamilyIndicate { target, .. }
            | Self::DrawBorderThenFill { target, .. }
            | Self::FamilyDrawBorderThenFill { target, .. }
            | Self::FamilySubsetDisplay { target, .. }
            | Self::FamilyFade { target, .. }
            | Self::FamilyArrowGrow { target, .. }
            | Self::TextWrite { target, .. }
            | Self::FamilyTextWrite { target, .. }
            | Self::TextReveal { target, .. }
            | Self::FamilyReveal { target, .. }
            | Self::PassingFlash { target, .. }
            | Self::Rotate { target, .. }
            | Self::Add { target, .. }
            | Self::Fade { target, .. }
            | Self::Create { target, .. }
            | Self::Uncreate { target, .. }
            | Self::AffineLifecycle { target, .. } => Some(*target),
            Self::FocusOn { .. }
            | Self::ValueTracker { .. }
            | Self::Wait { .. }
            | Self::Composition { .. } => None,
        }
    }
}

impl PreparedAnimationLifecycle {
    const fn root(&self) -> SemanticNodeId {
        match self {
            Self::Introduce(root) | Self::FadeOut(root) | Self::AffineRemove { root, .. } => *root,
            Self::Composition { root, .. } => *root,
        }
    }

    const fn removal(&self) -> Option<(SemanticNodeId, SemanticNodeId)> {
        match self {
            Self::AffineRemove { root, target, .. } => Some((*root, *target)),
            Self::Introduce(_) | Self::FadeOut(_) | Self::Composition { .. } => None,
        }
    }

    const fn admits(&self) -> bool {
        match self {
            Self::Introduce(_) => true,
            Self::AffineRemove { admitted, .. } => *admitted,
            Self::FadeOut(_) => false,
            Self::Composition { admits, .. } => *admits,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExecutionEvaluationMode {
    Evaluate,
    Seek,
    Advance,
}

#[derive(Clone, Copy)]
enum FamilyGlyphOperation {
    Write { reverse_member_order: bool },
    Reveal { reverse: bool },
}

impl ExecutionEvaluationMode {
    const fn requires_seek(self, current: f64, requested: f64) -> bool {
        matches!(self, Self::Seek) || requested < current
    }
}

/// Candidate-sized viewport result in canonical frame painter order.
///
/// Execution slots remain the index identity; frame indices are a transient
/// projection for the renderer's currently published dense compatibility view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionViewportQuery {
    runtime: noon_runtime::RuntimeIdentity,
    publication: noon_core::PublicationContext,
    object_indices: Vec<usize>,
    spatial_stats: SpatialQueryStats,
}

/// A viewport result belongs to another runtime incarnation or publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaleViewportQuery;

impl std::fmt::Display for StaleViewportQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("viewport query does not match the current runtime publication")
    }
}
impl std::error::Error for StaleViewportQuery {}

impl ExecutionViewportQuery {
    /// Exact publication whose retained rows these candidate indices address.
    pub const fn publication(&self) -> noon_core::PublicationContext {
        self.publication
    }

    /// Reject cached candidates after a publication or runtime incarnation changes.
    pub fn is_current_for(&self, session: &ExecutionSession) -> bool {
        self.runtime == session.runtime.runtime_identity()
            && self.publication == session.publication_context()
    }

    pub fn object_indices(&self) -> &[usize] {
        &self.object_indices
    }

    pub const fn spatial_stats(&self) -> SpatialQueryStats {
        self.spatial_stats
    }
}

/// Error produced when the canonical semantic camera cannot be derived from the
/// current effective runtime frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionSessionCameraError {
    object: ObjectId,
}

impl ExecutionSessionCameraError {
    pub const fn object(self) -> ObjectId {
        self.object
    }
}

impl std::fmt::Display for ExecutionSessionCameraError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "execution camera object {} is missing or not a valid 2D frame",
            self.object.get()
        )
    }
}

impl std::error::Error for ExecutionSessionCameraError {}

/// Error produced when an authored inset cannot be derived from one coherent
/// effective runtime frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionSessionInset2DError {
    MissingCameraFrame { object: ObjectId },
    InvalidCameraFrame { object: ObjectId },
    MissingDisplay { object: ObjectId },
    InvalidDisplay { object: ObjectId },
}

impl std::fmt::Display for ExecutionSessionInset2DError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, object) = match *self {
            Self::MissingCameraFrame { object } => ("camera frame is missing", object),
            Self::InvalidCameraFrame { object } => ("camera frame is invalid", object),
            Self::MissingDisplay { object } => ("display is missing", object),
            Self::InvalidDisplay { object } => {
                ("display must be a positive unrotated rectangle", object)
            }
        };
        write!(
            formatter,
            "inset 2D view {kind} for object {}",
            object.get()
        )
    }
}

impl std::error::Error for ExecutionSessionInset2DError {}

/// Unsupported lifecycle shape for the bounded canonical leaf-fade operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionSessionFadeError {
    RootIsNotInExecutionDomain,
    TargetIsNotDetached,
    TargetIsNotDirectRootMember,
    TargetIsAliased,
    ReactiveBindingsUnsupported,
    RequiredCallbacksUnsupported,
}

impl std::fmt::Display for ExecutionSessionFadeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RootIsNotInExecutionDomain => {
                formatter.write_str("fade root does not belong to this execution session")
            }
            Self::TargetIsNotDetached => formatter.write_str("FadeIn target must be detached"),
            Self::TargetIsNotDirectRootMember => {
                formatter.write_str("FadeOut target must be a direct member of this scene root")
            }
            Self::TargetIsAliased => {
                formatter.write_str("single-leaf fade does not support aliased family membership")
            }
            Self::ReactiveBindingsUnsupported => formatter
                .write_str("single-leaf fade does not yet support reactive object bindings"),
            Self::RequiredCallbacksUnsupported => {
                formatter.write_str("lifecycle target has active or future host updaters; updater suspension is not supported")
            }
        }
    }
}

impl std::error::Error for ExecutionSessionFadeError {}

/// Unsupported lifecycle shape for the bounded canonical Create operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionSessionCreateError {
    RootIsNotInExecutionDomain,
    EmptyParallel,
    DuplicateTarget,
    TargetIsNotDetached,
    ReactiveBindingsUnsupported,
    RequiredCallbacksUnsupported,
}

impl std::fmt::Display for ExecutionSessionCreateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RootIsNotInExecutionDomain => {
                formatter.write_str("Create root does not belong to this execution session")
            }
            Self::EmptyParallel => {
                formatter.write_str("parallel Create requires at least one target")
            }
            Self::DuplicateTarget => {
                formatter.write_str("parallel Create targets must be distinct")
            }
            Self::TargetIsNotDetached => formatter.write_str("Create target must be detached"),
            Self::ReactiveBindingsUnsupported => {
                formatter.write_str("Create does not yet support reactive object bindings")
            }
            Self::RequiredCallbacksUnsupported => {
                formatter.write_str("Create target has active or future host updaters; updater suspension is not supported")
            }
        }
    }
}

impl std::error::Error for ExecutionSessionCreateError {}

/// Error produced while activating one authoritative semantic animation declaration.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionSessionAnimationError {
    RequiredCallbackPending,
    SegmentCompletionPending,
    ForeignSemanticStore,
    StaleSceneRevision {
        expected: noon_core::SceneRevision,
        actual: noon_core::SceneRevision,
    },
    Schedule(SemanticAnimationScheduleError),
    Segment(ExecutionSegmentError),
    Payload(SemanticAffineAnimationTrackError),
    TextGlyph(noon_compile::TextGlyphLoweringError),
    PreparedAnimation(PreparedSemanticAnimationLoweringError),
    PreparedSchedule(PreparedSemanticAnimationScheduleError),
    PreparedScalarAnimation(PreparedScalarAnimationTrackError),
    PreparedScalarTimeline(PreparedScalarSignalTimelineError),
    ScalarTimeline(SignalTimelineAppendError),
    ScalarQuery(SemanticScalarSignalQueryError),
    ReactiveEnrollment(ReactiveError),
    ScalarEffectiveValue {
        signal: SemanticNodeId,
        authored: f32,
        effective: Option<ReactiveValue>,
    },
    TimelineOwnedSignal {
        signal: SemanticNodeId,
    },
    TargetState {
        target: SemanticNodeId,
        error: SemanticSceneOperationError,
    },
    FadeTarget {
        target: SemanticNodeId,
        error: ExecutionSessionFadeError,
    },
    CreateTarget {
        target: SemanticNodeId,
        error: ExecutionSessionCreateError,
    },
    InvalidComposition(String),
    PreparedTrack(TimelineError),
    Publication(CompilePatchError),
    AuthoredPublication(ExecutionSessionPublicationError),
    TrackIdExhausted,
    SegmentSequenceExhausted,
}

impl std::fmt::Display for ExecutionSessionAnimationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequiredCallbackPending => {
                formatter.write_str("a required callback publication is pending")
            }
            Self::SegmentCompletionPending => formatter.write_str(
                "the previous animation segment still requires completion reconciliation",
            ),
            Self::ForeignSemanticStore => {
                formatter.write_str("semantic store does not own this execution session")
            }
            Self::StaleSceneRevision { expected, actual } => write!(
                formatter,
                "semantic scene revision {} does not match execution scene revision {}",
                actual.get(),
                expected.get()
            ),
            Self::Schedule(error) => {
                write!(formatter, "semantic animation scheduling failed: {error}")
            }
            Self::Segment(error) => write!(
                formatter,
                "semantic animation continuation segment failed: {error}"
            ),
            Self::Payload(error) => write!(
                formatter,
                "semantic animation payload lowering failed: {error}"
            ),
            Self::PreparedAnimation(error) => error.fmt(formatter),
            Self::PreparedSchedule(error) => error.fmt(formatter),
            Self::PreparedScalarAnimation(error) => error.fmt(formatter),
            Self::PreparedScalarTimeline(error) => error.fmt(formatter),
            Self::ScalarTimeline(error) => error.fmt(formatter),
            Self::ScalarQuery(error) => error.fmt(formatter),
            Self::ReactiveEnrollment(error) => error.fmt(formatter),
            Self::ScalarEffectiveValue {
                signal,
                authored,
                effective,
            } => write!(
                formatter,
                "semantic scalar signal {}:{} authored value {authored} does not match current effective value {effective:?}",
                signal.slot(),
                signal.generation()
            ),
            Self::TimelineOwnedSignal { signal } => write!(
                formatter,
                "semantic scalar signal {}:{} still has an active timeline owner",
                signal.slot(),
                signal.generation()
            ),
            Self::TargetState { target, error } => write!(
                formatter,
                "animation target-state node {}:{} is invalid: {error}",
                target.slot(),
                target.generation()
            ),
            Self::FadeTarget { target, error } => write!(
                formatter,
                "fade target {}:{} is invalid: {error}",
                target.slot(),
                target.generation()
            ),
            Self::CreateTarget { target, error } => write!(
                formatter,
                "Create target {}:{} is invalid: {error}",
                target.slot(),
                target.generation()
            ),
            Self::InvalidComposition(error) => formatter.write_str(error),
            Self::TextGlyph(error) => error.fmt(formatter),
            Self::PreparedTrack(error) => {
                write!(formatter, "prepared animation track failed: {error}")
            }
            Self::Publication(error) => {
                write!(formatter, "semantic animation publication failed: {error}")
            }
            Self::AuthoredPublication(error) => {
                write!(formatter, "semantic animation declaration failed: {error}")
            }
            Self::TrackIdExhausted => {
                formatter.write_str("execution animation track ID space exhausted")
            }
            Self::SegmentSequenceExhausted => {
                formatter.write_str("execution segment sequence space exhausted")
            }
        }
    }
}

impl std::error::Error for ExecutionSessionAnimationError {}

impl From<SemanticAnimationScheduleError> for ExecutionSessionAnimationError {
    fn from(value: SemanticAnimationScheduleError) -> Self {
        Self::Schedule(value)
    }
}

impl From<ExecutionSegmentError> for ExecutionSessionAnimationError {
    fn from(value: ExecutionSegmentError) -> Self {
        Self::Segment(value)
    }
}

impl From<SemanticAffineAnimationTrackError> for ExecutionSessionAnimationError {
    fn from(value: SemanticAffineAnimationTrackError) -> Self {
        Self::Payload(value)
    }
}

impl From<PreparedSemanticAnimationLoweringError> for ExecutionSessionAnimationError {
    fn from(value: PreparedSemanticAnimationLoweringError) -> Self {
        Self::PreparedAnimation(value)
    }
}

impl From<PreparedSemanticAnimationScheduleError> for ExecutionSessionAnimationError {
    fn from(value: PreparedSemanticAnimationScheduleError) -> Self {
        Self::PreparedSchedule(value)
    }
}

impl From<PreparedScalarAnimationTrackError> for ExecutionSessionAnimationError {
    fn from(value: PreparedScalarAnimationTrackError) -> Self {
        Self::PreparedScalarAnimation(value)
    }
}

impl From<PreparedScalarSignalTimelineError> for ExecutionSessionAnimationError {
    fn from(value: PreparedScalarSignalTimelineError) -> Self {
        Self::PreparedScalarTimeline(value)
    }
}

impl From<SignalTimelineAppendError> for ExecutionSessionAnimationError {
    fn from(value: SignalTimelineAppendError) -> Self {
        Self::ScalarTimeline(value)
    }
}

impl From<SemanticScalarSignalQueryError> for ExecutionSessionAnimationError {
    fn from(value: SemanticScalarSignalQueryError) -> Self {
        Self::ScalarQuery(value)
    }
}

impl From<ReactiveError> for ExecutionSessionAnimationError {
    fn from(value: ReactiveError) -> Self {
        Self::ReactiveEnrollment(value)
    }
}

impl From<CompilePatchError> for ExecutionSessionAnimationError {
    fn from(value: CompilePatchError) -> Self {
        Self::Publication(value)
    }
}

/// Thin typed orchestration from authoritative semantic state into Noon's existing runtime.
///
/// The session does not own or mirror the [`SemanticStore`]. It retains only the
/// compiler-owned semantic/execution identity mappings needed by hosts plus the
/// existing [`SceneInstance`] runtime. Renderer and platform lifecycle remain outside
/// this type. The canonical camera is retained only as the execution identity of its
/// ordinary semantic frame object; its value is always derived from the effective
/// runtime frame.
///
/// Runtime mutation is intentionally not exposed as a mutable escape hatch here:
/// authored/live structural mutation remains owned by semantic transactions and
/// incremental lowering rather than the migration-era runtime patch surface.
#[derive(Debug)]
pub struct ExecutionSession {
    store_identity: noon_core::SemanticStoreIdentity,
    require_effect_preparation: bool,
    execution_index: SemanticExecutionIndex,
    reachability: SemanticExecutionReachability,
    slots: noon_runtime::ExecutionSlotTable,
    replay_pinned_exits: Option<HashSet<ObjectId>>,
    spatial_index: ExecutionSpatialIndex,
    last_spatial_update: SpatialIndexUpdateStats,
    pointer_frame_damage: input::PointerFrameDamage,
    pointer_frame_had_family_animation: bool,
    reactive_projection: SemanticReactiveProjection,
    signal_timeline: SignalTimelineSchedule,
    runtime: SceneInstance,
    camera_object: Option<ObjectId>,
    playback_motion_blur: f32,
    next_activation_track_id: Option<u64>,
    last_native_event_sequence: Option<u64>,
    pointer_input: input::PointerInputState,
    pointer_selection: selection::PointerSelectionState,
    translation_drag: translation_drag::TranslationDragState,
    interaction_bindings: interactions::InteractionBindings,
    inspection: inspection::SessionInspectionView,
    last_structural_publication: StructuralPublicationStats,
    callback_schedule: CallbackSchedule,
    next_callback_sequence: Option<u64>,
    pending_callback: Option<PendingCallbackPhase>,
    /// Exact runtime leases acquired by callback-produced effective content.
    /// An unrelated producer cannot be adopted by a later callback result.
    callback_content_leases: BTreeMap<SemanticNodeId, noon_runtime::EffectiveContentLease>,
    callback_termination: Option<CallbackTermination>,
    next_segment_sequence: Option<u64>,
    pending_segment_completion: Option<PendingSegmentCompletion>,
    completed_segment_sequence: Option<ExecutionSegmentSequence>,
    derived_display_plan: Option<DerivedDisplayAnimationPlan>,
    derived_display_objects: Vec<DerivedDisplayObject>,
    derived_display_expire_after_publication: bool,
    last_callback_receipt: Option<CallbackPublicationReceipt>,
}

impl Clone for ExecutionSession {
    fn clone(&self) -> Self {
        let runtime = self.runtime.clone();
        let callback_content_leases = self
            .callback_content_leases
            .iter()
            .filter_map(|(&target, &known)| {
                let object = self.execution_index.execution_object_id(target)?;
                if self.runtime.effective_content_lease(object) != Some(known) {
                    return None;
                }
                Some((target, runtime.effective_content_lease(object)?))
            })
            .collect();
        let callback_termination = self.callback_termination.or_else(|| {
            self.pending_callback
                .as_ref()
                .map(|pending| pending.interrupted_clone(runtime.runtime_identity()))
        });
        Self {
            store_identity: self.store_identity.clone(),
            require_effect_preparation: self.require_effect_preparation,
            execution_index: self.execution_index.clone(),
            reachability: self.reachability.clone(),
            slots: self.slots.clone(),
            replay_pinned_exits: self.replay_pinned_exits.clone(),
            spatial_index: self.spatial_index.clone(),
            last_spatial_update: self.last_spatial_update,
            pointer_frame_damage: input::PointerFrameDamage::default(),
            pointer_frame_had_family_animation: !self
                .runtime
                .active_family_animation_indices()
                .is_empty(),
            reactive_projection: self.reactive_projection.clone(),
            signal_timeline: self
                .signal_timeline
                .clone_for_runtime(runtime.runtime_identity()),
            runtime,
            camera_object: self.camera_object,
            playback_motion_blur: self.playback_motion_blur,
            next_activation_track_id: self.next_activation_track_id,
            last_native_event_sequence: self.last_native_event_sequence,
            pointer_input: self.pointer_input.clone(),
            pointer_selection: self.pointer_selection.fresh(),
            translation_drag: self.translation_drag.clone(),
            interaction_bindings: self.interaction_bindings.clone(),
            inspection: self.inspection.without_gestures(),
            last_structural_publication: self.last_structural_publication,
            callback_schedule: self.callback_schedule.clone(),
            next_callback_sequence: Some(0),
            pending_callback: None,
            callback_content_leases,
            callback_termination,
            next_segment_sequence: self.next_segment_sequence,
            pending_segment_completion: None,
            completed_segment_sequence: self.completed_segment_sequence,
            derived_display_plan: None,
            derived_display_objects: Vec::new(),
            derived_display_expire_after_publication: false,
            last_callback_receipt: self.last_callback_receipt.clone(),
        }
    }
}

impl ExecutionSession {
    /// Opaque identity of this session's existing mutable runtime incarnation.
    ///
    /// Integration hosts may use it to validate ownership handoffs. Moving a session
    /// or publishing a revision preserves this identity; cloning a session creates a
    /// different runtime. It grants no authority to mutate or drive that runtime.
    pub fn runtime_identity(&self) -> noon_runtime::RuntimeIdentity {
        self.runtime.runtime_identity()
    }

    pub(crate) fn segment_completion_is_pending(
        &self,
        token: Option<ExecutionSegmentToken>,
    ) -> bool {
        token.is_some() && self.pending_segment_token() == token
    }

    pub(crate) fn pending_segment_token(&self) -> Option<ExecutionSegmentToken> {
        self.pending_segment_completion
            .as_ref()
            .map(|pending| pending.token)
    }

    pub(crate) fn segment_was_completed(&self, token: ExecutionSegmentToken) -> bool {
        token.runtime() == self.runtime_identity()
            && self
                .completed_segment_sequence
                .is_some_and(|completed| token.sequence().get() <= completed.get())
    }

    fn ensure_direct_input_ingress_available(&self) -> Result<(), ExecutionSessionInputError> {
        if !self.callback_schedule.is_empty() {
            return Err(ExecutionSessionInputError::RequiredCallbacksConfigured);
        }
        if self.pending_callback.is_some() {
            return Err(ExecutionSessionInputError::RequiredCallbackPending);
        }
        Ok(())
    }

    pub(crate) fn require_scene_owner(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
    ) -> Result<(), ExecutionSessionPublicationError> {
        self.require_published_store(store)?;
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionPublicationError::UnknownObject(root));
        }
        Ok(())
    }

    /// Lower one authoritative semantic snapshot and instantiate the existing runtime.
    pub fn from_semantic_store(
        store: &SemanticStore,
    ) -> Result<Self, SemanticExecutionLoweringError> {
        let mut execution_index = SemanticExecutionIndex::new();
        let reachability = SemanticExecutionReachability::from_store(store)?;
        let lowered = lower_semantic_execution(store, &mut execution_index)?;
        let mut session =
            Self::from_lowered(store.identity(), execution_index, reachability, lowered);
        session.initialize_interaction_bindings(store);
        Ok(session)
    }

    /// Instantiate the existing runtime for one semantic scene family.
    ///
    /// Detached families are valid initial scene roots. Other families in the
    /// shared store do not enter this execution domain. Membership remains owned
    /// by the store; this constructor neither mutates it nor establishes a live
    /// structural mutation contract. `root` must originate from `store`.
    pub fn from_semantic_root(
        store: &SemanticStore,
        root: SemanticNodeId,
    ) -> Result<Self, SemanticExecutionLoweringError> {
        let mut execution_index = SemanticExecutionIndex::new();
        let reachability = SemanticExecutionReachability::from_root(store, root)?;
        let lowered = lower_semantic_execution_root(store, root, &mut execution_index)?;
        let mut session =
            Self::from_lowered(store.identity(), execution_index, reachability, lowered);
        session.initialize_interaction_bindings(store);
        Ok(session)
    }

    /// Instantiate an initial animation graph at an explicit activation origin.
    pub(crate) fn from_semantic_root_with_animation_root_at(
        store: &SemanticStore,
        root: SemanticNodeId,
        animation_root: SemanticNodeId,
        origin: f64,
    ) -> Result<Self, SemanticExecutionLoweringError> {
        let mut execution_index = SemanticExecutionIndex::new();
        let reachability = SemanticExecutionReachability::from_root(store, root)?;
        let lowered = lower_semantic_execution_root_with_animation_root_at(
            store,
            root,
            &mut execution_index,
            animation_root,
            origin,
        )?;
        let mut session =
            Self::from_lowered(store.identity(), execution_index, reachability, lowered);
        session.initialize_interaction_bindings(store);
        Ok(session)
    }

    fn from_lowered(
        store_identity: noon_core::SemanticStoreIdentity,
        execution_index: SemanticExecutionIndex,
        reachability: SemanticExecutionReachability,
        lowered: SemanticExecutionLoweringOutput,
    ) -> Self {
        let camera_object = lowered.camera_object();
        let next_activation_track_id = lowered
            .compiled()
            .tracks_iter()
            .map(|track| track.id.get())
            .max()
            .map_or(Some(0), |id| id.checked_add(1));
        let slots = noon_runtime::ExecutionSlotTable::from_compiled(lowered.compiled());
        let reactive_projection = lowered.reactive().clone();
        let callback_schedule = CallbackSchedule::new(lowered.host_callbacks().clone());
        let runtime = SceneInstance::from_semantic_execution(lowered);
        Self::from_runtime_projection(
            store_identity,
            execution_index,
            reachability,
            slots,
            reactive_projection,
            runtime,
            camera_object,
            next_activation_track_id,
            callback_schedule,
        )
    }

    // Common initialization for authored execution and a read-only historical
    // projection. The caller moves exactly one runtime; no session is cloned.
    #[allow(clippy::too_many_arguments)]
    fn from_runtime_projection(
        store_identity: noon_core::SemanticStoreIdentity,
        execution_index: SemanticExecutionIndex,
        reachability: SemanticExecutionReachability,
        slots: noon_runtime::ExecutionSlotTable,
        mut reactive_projection: SemanticReactiveProjection,
        mut runtime: SceneInstance,
        camera_object: Option<ObjectId>,
        next_activation_track_id: Option<u64>,
        callback_schedule: CallbackSchedule,
    ) -> Self {
        let scalar_timeline = reactive_projection.take_scalar_timeline();
        let signal_timeline =
            SignalTimelineSchedule::new(runtime.runtime_identity(), scalar_timeline);
        let mut spatial_index = ExecutionSpatialIndex::default();
        let live_slots = runtime.painter_order().iter().filter_map(|&index| {
            let index = index as usize;
            let object = runtime.frame().objects.get(index)?;
            slots.slot_for_object(object.id).map(|slot| (slot, index))
        });
        let last_spatial_update =
            spatial_index.rebuild(runtime.frame(), runtime.geometry_resources(), live_slots);
        let _ = runtime.take_spatial_changes();
        let pointer_frame_had_family_animation =
            !runtime.active_family_animation_indices().is_empty();
        Self {
            store_identity,
            require_effect_preparation: false,
            execution_index,
            reachability,
            slots,
            replay_pinned_exits: None,
            spatial_index,
            last_spatial_update,
            pointer_frame_damage: input::PointerFrameDamage::default(),
            pointer_frame_had_family_animation,
            reactive_projection,
            signal_timeline,
            runtime,
            camera_object,
            playback_motion_blur: 0.0,
            next_activation_track_id,
            last_native_event_sequence: None,
            pointer_input: input::PointerInputState::default(),
            pointer_selection: selection::PointerSelectionState::default(),
            translation_drag: Default::default(),
            interaction_bindings: Default::default(),
            inspection: inspection::SessionInspectionView::default(),
            last_structural_publication: StructuralPublicationStats::default(),
            callback_schedule,
            next_callback_sequence: Some(0),
            pending_callback: None,
            callback_content_leases: BTreeMap::new(),
            callback_termination: None,
            next_segment_sequence: Some(0),
            pending_segment_completion: None,
            completed_segment_sequence: None,
            derived_display_plan: None,
            derived_display_objects: Vec::new(),
            derived_display_expire_after_publication: false,
            last_callback_receipt: None,
        }
    }

    /// Current renderer-facing runtime frame.
    pub fn frame(&self) -> &FrameState {
        self.runtime.frame()
    }

    /// Whether this execution plan contains immutable authored audio clips.
    pub fn has_audio(&self) -> bool {
        self.runtime.has_audio()
    }

    /// End of the finite authored audio range, independent of visual tracks.
    pub fn audio_end_time(&self) -> Option<f64> {
        self.runtime.audio_end_time()
    }

    /// Finite endpoint of the current immutable timeline, when the whole
    /// session admits that observation. Immutable scalar tracks participate via
    /// their existing event schedule. Source continuations and required
    /// callbacks retain their explicit completion protocol.
    ///
    /// Hosts query this at admission, not on each frame. The answer comes from
    /// the existing scheduler and does not create another duration authority.
    pub fn finite_timeline_end_time(&self) -> Option<f64> {
        if self.has_required_callbacks()
            || self.pending_segment_completion.is_some()
            || self.derived_display_plan.is_some()
        {
            return None;
        }
        Some(
            self.runtime
                .finite_timeline_end_time()?
                .max(self.signal_timeline.finite_end_time()?),
        )
    }

    /// Device-neutral output instructions at the current committed scene time.
    ///
    /// This does not start a device, advance time, or grant playback admission.
    /// A host must keep preparation silent and stop/reschedule its output on
    /// pause, seek, replacement, or failure. The initial audible host profile
    /// admits only a complete immutable plan without required callbacks.
    pub fn audio_playback(
        &self,
    ) -> Result<
        impl Iterator<Item = noon_runtime::AudioPlaybackClip<'_>>,
        noon_runtime::AudioPlaybackError,
    > {
        self.runtime.audio_playback()
    }

    /// Read-only audio projection for one accepted authored-time sample or
    /// immutable resource preparation across a real host boundary.
    pub fn audio_playback_at(
        &self,
        time: f64,
    ) -> Result<
        impl Iterator<Item = noon_runtime::AudioPlaybackClip<'_>>,
        noon_runtime::AudioPlaybackError,
    > {
        self.runtime.audio_playback_at(time)
    }

    /// Retain immutable audio dependencies and allocate reusable bounded scratch.
    ///
    /// The returned mixer shares PCM with this plan and can outlive the session.
    /// Its block queries allocate nothing and do not evaluate the scene. This
    /// does not admit playback or create a clock; hosts must keep preparation
    /// silent and retire the mixer on execution replacement.
    pub fn prepare_audio_mix(
        &self,
        format: noon_runtime::AudioMixFormat,
        max_block_frames: usize,
    ) -> Result<noon_runtime::PreparedAudioMix, noon_runtime::AudioMixError> {
        self.runtime.prepare_audio_mix(format, max_block_frames)
    }

    /// Mix a bounded block from the immutable authored PCM and clip definitions.
    ///
    /// `scene_start` is the absolute scene time at output frame zero;
    /// `first_output_frame` is an integer audio-frame offset from that origin.
    /// This does not evaluate the visual runtime, consume a publication or use
    /// viewer mute/volume. Output remains unchanged if validation or mixing fails.
    pub fn mix_audio_block(
        &self,
        scene_start: f64,
        first_output_frame: u64,
        format: noon_runtime::AudioMixFormat,
        output: &mut [f32],
    ) -> Result<(), noon_runtime::AudioMixError> {
        self.runtime
            .mix_audio_block(scene_start, first_output_frame, format, output)
    }

    /// Current renderer-facing frame with derived Text/family animation state.
    pub fn planned_family_frame(&self) -> noon_runtime::RetainedPlannedFamilyFrame<'_> {
        self.runtime.planned_family_frame()
    }

    /// Immutable derived member plans installed in this execution revision.
    pub fn family_animation_plans(&self) -> &[noon_core::RetainedFamilyAnimationPlan] {
        self.runtime.family_animation_plans()
    }

    /// Sparse runtime-owned set of object rows with active glyph animation state.
    pub fn active_family_animation_indices(&self) -> &std::collections::BTreeSet<usize> {
        self.runtime.active_family_animation_indices()
    }

    /// Work performed by the most recent incremental execution-plan patch.
    pub const fn last_patch_stats(&self) -> noon_runtime::RuntimePatchStats {
        self.runtime.last_patch_stats()
    }

    pub fn video_rasters(
        &self,
    ) -> &[(
        noon_core::RasterImageResourceHandle,
        noon_core::VideoRasterResource,
    )] {
        self.runtime.video_rasters()
    }

    /// Read-only raster-image resources projected with this execution session.
    pub fn raster_image_resources(&self) -> &dyn noon_core::RasterImageResourceLookup {
        self.runtime.raster_image_resources()
    }

    /// Read-only text resources projected with this execution session.
    pub fn text_resources(&self) -> &impl noon_core::TextResourceLookup {
        self.runtime.text_resources()
    }

    /// Bounded retained resources synthesized by effective numeric drivers.
    pub fn effective_text_resource_stats(&self) -> noon_core::TextResourceStats {
        self.runtime.effective_text_resource_stats()
    }

    pub fn effective_text_resource_slot_capacity(&self) -> usize {
        self.runtime.effective_text_resource_slot_capacity()
    }

    /// Read-only font resources projected with this execution session.
    pub fn font_resources(&self) -> &impl noon_core::FontResourceLookup {
        self.runtime.font_resources()
    }

    /// Read-only geometry resources projected with this execution session.
    pub fn geometry_resources(&self) -> &impl noon_core::GeometryResourceLookup {
        self.runtime.geometry_resources()
    }

    /// Stable runtime identity for a current frame row. Structural publication
    /// retires and allocates durable slots without renumbering unrelated identities.
    pub fn execution_slot_for_frame_index(
        &self,
        index: usize,
    ) -> Option<noon_runtime::ExecutionSlotId> {
        if !self.runtime.object_slot_is_live(index) {
            return None;
        }
        let object = self.frame().objects.get(index)?;
        self.slots.slot_for_object(object.id)
    }

    /// Query current visible rows through the session-owned execution-slot index.
    pub fn query_viewport(&mut self, bounds: Rect) -> ExecutionViewportQuery {
        self.query_viewports(&[bounds])
    }

    /// Query the union of several camera bounds in canonical painter order.
    /// Work scales with the candidate sets of the active views and never expands
    /// to a full scene scan merely because an inset is active.
    pub fn query_viewports(&mut self, bounds: &[Rect]) -> ExecutionViewportQuery {
        self.sync_spatial_index();
        let mut slots = std::collections::BTreeSet::new();
        let mut spatial_stats = SpatialQueryStats::default();
        for bounds in bounds {
            let query = self.spatial_index.query_rect(*bounds);
            slots.extend(query.slots().iter().copied());
            let stats = query.stats();
            spatial_stats.cells_visited = spatial_stats
                .cells_visited
                .saturating_add(stats.cells_visited);
            spatial_stats.candidates_tested = spatial_stats
                .candidates_tested
                .saturating_add(stats.candidates_tested);
            spatial_stats.full_scan_fallbacks = spatial_stats
                .full_scan_fallbacks
                .saturating_add(stats.full_scan_fallbacks);
        }
        let mut object_indices: Vec<_> = slots
            .into_iter()
            .filter_map(|slot| {
                let object = self.slots.object_for_slot(slot)?;
                self.runtime.frame_index_for_object(object)
            })
            .collect();
        object_indices.sort_unstable_by_key(|&index| {
            self.runtime
                .painter_rank(index)
                .expect("live spatial candidate has a painter rank")
        });
        spatial_stats.results = object_indices.len();
        ExecutionViewportQuery {
            runtime: self.runtime.runtime_identity(),
            publication: self.publication_context(),
            object_indices,
            spatial_stats,
        }
    }

    pub const fn last_spatial_update_stats(&self) -> SpatialIndexUpdateStats {
        self.last_spatial_update
    }

    /// Exact authored/executable/effective publication context of this session.
    ///
    /// Hosts can pin coherent live reads and cross-context work to this typed context
    /// without receiving mutable runtime authority or substituting identity generations
    /// for revision clocks.
    pub const fn publication_context(&self) -> noon_core::PublicationContext {
        self.runtime.publication_context()
    }

    /// Current canonical 2D camera derived from the effective runtime frame object.
    ///
    /// Scenes without an authored camera use the shared Manim-compatible default.
    /// An authored camera never falls back silently: if its effective frame becomes
    /// invalid, the host receives an error just as the transport encoder does.
    pub fn camera(&self) -> Result<Camera2DState, ExecutionSessionCameraError> {
        match self.camera_2d()? {
            Some(camera) => Ok(camera),
            None => match self.camera_object {
                Some(object) => Err(ExecutionSessionCameraError { object }),
                None => Ok(Camera2DState::default()),
            },
        }
    }

    /// Effective authored 2D camera, returning `None` when the unified camera
    /// identity declares a 3D projection. Scenes without an authored camera use
    /// the shared Manim-compatible default.
    pub fn camera_2d(&self) -> Result<Option<Camera2DState>, ExecutionSessionCameraError> {
        let Some(camera_object) = self.camera_object else {
            return Ok(Some(Camera2DState::default()));
        };
        let object =
            self.runtime
                .effective_object(camera_object)
                .ok_or(ExecutionSessionCameraError {
                    object: camera_object,
                })?;
        if object.camera_projection().is_some() {
            return Ok(None);
        }
        object
            .geometry()
            .and_then(|geometry| Camera2DState::from_frame_object(geometry, object.transform))
            .map(Some)
            .ok_or(ExecutionSessionCameraError {
                object: camera_object,
            })
    }

    /// Effective authored 3D camera derived from the unified camera identity's
    /// world pose and validated projection in the current runtime frame.
    pub fn camera_3d(
        &self,
    ) -> Result<Option<noon_core::SemanticCamera3D>, ExecutionSessionCameraError> {
        let Some(camera_object) = self.camera_object else {
            return Ok(None);
        };
        let object =
            self.runtime
                .effective_object(camera_object)
                .ok_or(ExecutionSessionCameraError {
                    object: camera_object,
                })?;
        let Some(projection) = object.camera_projection() else {
            return Ok(None);
        };
        let camera = object.world_transform().and_then(|world| {
            noon_core::SemanticCamera3D::new(world.translation, world.rotation, projection)
        });
        camera.map(Some).ok_or(ExecutionSessionCameraError {
            object: camera_object,
        })
    }

    /// Published authored-time cursor for one coherent runtime frame.
    pub fn effective_time(&self) -> f64 {
        self.runtime.frame().time
    }

    /// Effective unwrapped profile and clipping planes from the same frame epoch.
    pub(crate) fn effective_camera_profile(
        &self,
        object: SemanticNodeId,
    ) -> Option<(noon_core::ManimCamera3DProfile, f64, f64)> {
        let id = self.execution_index.execution_object_id(object)?;
        let index = self.runtime.frame_index_for_object(id)?;
        self.runtime.frame().objects.get(index)?.camera_profile()
    }

    /// Active inset views derived from ordinary objects in the current frame epoch.
    ///
    /// The relation is lowered with the execution revision, including replay.
    /// Per-frame work is therefore bounded by active views and reads the frame and
    /// display rows from the same already-evaluated runtime frame.
    pub fn inset_2d_views(
        &self,
    ) -> Result<Vec<noon_core::Inset2DViewState>, ExecutionSessionInset2DError> {
        self.runtime
            .inset_2d_views()
            .filter(|(display, _)| {
                self.runtime
                    .frame_index_for_object(*display)
                    .is_some_and(|index| self.runtime.frame().is_drawable(index))
            })
            .map(|(display_id, binding)| {
                let camera_object = self.runtime.effective_object(binding.camera_frame).ok_or(
                    ExecutionSessionInset2DError::MissingCameraFrame {
                        object: binding.camera_frame,
                    },
                )?;
                let camera = camera_object
                    .geometry()
                    .and_then(|geometry| {
                        Camera2DState::from_frame_object(geometry, camera_object.transform)
                    })
                    .ok_or(ExecutionSessionInset2DError::InvalidCameraFrame {
                        object: binding.camera_frame,
                    })?;
                let display = self
                    .runtime
                    .effective_object(display_id)
                    .ok_or(ExecutionSessionInset2DError::MissingDisplay { object: display_id })?;
                let size = match display.geometry() {
                    Some(noon_core::GeometryRef::Rectangle { size })
                        if display.transform.translation.x.is_finite()
                            && display.transform.translation.y.is_finite()
                            && display.transform.rotation.is_finite()
                            && display.transform.rotation.abs() <= 1.0e-6
                            && display.transform.scale.x.is_finite()
                            && display.transform.scale.y.is_finite() =>
                    {
                        noon_core::Vec2::new(
                            size.x * display.transform.scale.x.abs(),
                            size.y * display.transform.scale.y.abs(),
                        )
                    }
                    _ => {
                        return Err(ExecutionSessionInset2DError::InvalidDisplay {
                            object: display_id,
                        });
                    }
                };
                if !size.x.is_finite() || !size.y.is_finite() || size.x <= 0.0 || size.y <= 0.0 {
                    return Err(ExecutionSessionInset2DError::InvalidDisplay {
                        object: display_id,
                    });
                }
                Ok(noon_core::Inset2DViewState {
                    camera_frame: binding.camera_frame,
                    display: display_id,
                    camera,
                    display_center: display.transform.translation,
                    display_size: size,
                    display_stroke_width: display.style.stroke_width
                        * match display.style.stroke_width_mode {
                            noon_core::StrokeWidthMode::ScreenSpace => 1.0,
                            noon_core::StrokeWidthMode::ScaleWithObject => display
                                .transform
                                .scale
                                .x
                                .abs()
                                .max(display.transform.scale.y.abs()),
                        },
                    capture_own_display: binding.capture_own_display,
                })
            })
            .collect()
    }

    fn sync_spatial_index(&mut self) {
        let changes = self.runtime.take_spatial_changes();
        let nonspatial = self.runtime.take_nonspatial_changes();
        let family_animation = !self.runtime.active_family_animation_indices().is_empty();
        // Retained glyph/member animation can alter presentation beyond the
        // ordinary row's indexed envelope. Its activity/retirement requires a
        // fresh baseline rather than a point-local envelope proof.
        if family_animation != self.pointer_frame_had_family_animation
            || (!changes.is_empty()
                && (family_animation || self.pointer_frame_had_family_animation))
        {
            self.pointer_frame_damage.invalidate();
        }
        self.pointer_frame_had_family_animation = family_animation;
        if changes.is_empty() {
            self.last_spatial_update = SpatialIndexUpdateStats::default();
            self.record_nonspatial_pointer_damage(&nonspatial, &changes);
            return;
        }
        if changes.is_all() {
            self.pointer_frame_damage.invalidate();
            let live_slots = self.runtime.painter_order().iter().filter_map(|&index| {
                let index = index as usize;
                let object = self.runtime.frame().objects.get(index)?;
                self.slots
                    .slot_for_object(object.id)
                    .map(|slot| (slot, index))
            });
            self.last_spatial_update = self.spatial_index.rebuild(
                self.runtime.frame(),
                self.runtime.geometry_resources(),
                live_slots,
            );
            return;
        }
        let mut stats = SpatialIndexUpdateStats::default();
        for &index in changes.object_indices() {
            let Some(object) = self.runtime.frame().objects.get(index) else {
                self.pointer_frame_damage.invalidate();
                continue;
            };
            let slot = self.slots.slot_for_object(object.id);
            let before = slot.and_then(|slot| self.spatial_index.bounds_for_slot(slot));
            if self.runtime.object_slot_is_live(index) {
                if let Some(slot) = slot {
                    let painter_order = self.runtime.painter_rank(index).unwrap_or(index as u32);
                    stats.merge_from(self.spatial_index.upsert_frame_slot(
                        self.runtime.frame(),
                        self.runtime.geometry_resources(),
                        slot,
                        index,
                        painter_order as u64,
                    ));
                }
            } else {
                stats.merge_from(self.spatial_index.remove_object(object.id));
            }
            let after = slot.and_then(|slot| self.spatial_index.bounds_for_slot(slot));
            // Every dirty row matters, including unchanged bounds: fill, reveal,
            // content and other precise-picking inputs may have changed inside it.
            // Unknown geometry or membership is a conservative global barrier.
            if Some(object.id) == self.camera_object {
                self.pointer_frame_damage.invalidate();
            } else {
                match (before, after) {
                    (Some(before), Some(after)) => self.pointer_frame_damage.record(before, after),
                    _ => self.pointer_frame_damage.invalidate(),
                }
            }
        }
        if let Some(range) = changes.painter_order_range() {
            self.pointer_frame_damage.invalidate();
            for rank in range {
                let Some(&index) = self.runtime.painter_order().get(rank) else {
                    continue;
                };
                let index = index as usize;
                let Some(object) = self.runtime.frame().objects.get(index) else {
                    continue;
                };
                if let Some(slot) = self.slots.slot_for_object(object.id) {
                    stats.merge_from(self.spatial_index.upsert_frame_slot(
                        self.runtime.frame(),
                        self.runtime.geometry_resources(),
                        slot,
                        index,
                        rank as u64,
                    ));
                }
            }
        }
        self.last_spatial_update = stats;
        self.record_nonspatial_pointer_damage(&nonspatial, &changes);
    }

    fn record_nonspatial_pointer_damage(
        &mut self,
        nonspatial: &FrameChanges,
        spatial: &FrameChanges,
    ) {
        if nonspatial.is_all() {
            self.pointer_frame_damage.invalidate();
            return;
        }
        for &index in nonspatial.object_indices() {
            // Spatial changes already journaled this row's previous and new
            // envelope; do not consume another history slot for the same write.
            if spatial.is_all() || spatial.object_indices().binary_search(&index).is_ok() {
                continue;
            }
            let Some(object) = self.runtime.frame().objects.get(index) else {
                self.pointer_frame_damage.invalidate();
                continue;
            };
            if Some(object.id) == self.camera_object {
                self.pointer_frame_damage.invalidate();
                continue;
            }
            // Paint and other appearance writes can change precise picking
            // inside identical bounds. Reuse the existing indexed envelope
            // without requiring a redundant spatial update or a scene scan.
            let bounds = self
                .slots
                .slot_for_object(object.id)
                .and_then(|slot| self.spatial_index.bounds_for_slot(slot));
            if let Some(bounds) = bounds {
                self.pointer_frame_damage.record(bounds, bounds);
            } else {
                self.pointer_frame_damage.invalidate();
            }
        }
    }

    /// Read runtime-owned presentation dirtiness and timeline cadence without
    /// exposing the runtime scheduler or introducing a host-side timing model.
    pub fn wake_state(&self) -> RuntimeWakeState {
        if self.callback_termination.is_some() {
            return self.runtime.wake_state().without_timeline_wake();
        }
        let callback_timeline = if self.pending_callback.is_some() {
            noon_runtime::TimelineWakeState::Continuous
        } else {
            self.callback_schedule
                .wake_timeline(self.runtime.frame().time)
        };
        self.runtime
            .wake_state()
            .with_additional_timeline(callback_timeline)
            .with_additional_timeline(self.signal_timeline.wake_state())
    }

    /// Bound a realtime sample to the current authored continuation endpoint.
    /// Internal track boundaries do not stop a sample; explicit seek/advance calls
    /// retain their ordinary timeline semantics.
    pub fn bounded_realtime_target(&self, requested_time: f64) -> f64 {
        self.pending_segment_completion
            .as_ref()
            .map_or(requested_time, |pending| {
                requested_time.min(pending.end_time)
            })
    }

    /// Whether looping playback must revisit authored timeline history after the
    /// current runtime wake state settles.
    ///
    /// This is an O(1) query over the runtime and scalar-signal timeline indices.
    /// It does not scan tracks or create a host-side schedule. Opaque host callback
    /// history is deliberately excluded: callback sessions use non-looping playback
    /// and reject attempts to enable looping rather than replaying external effects.
    pub fn has_replay_timeline_work(&self) -> bool {
        self.runtime.has_timeline_channels() || !self.signal_timeline.is_empty()
    }

    /// Consume renderer-facing invalidation state accumulated by the runtime.
    pub fn take_frame_changes(&mut self) -> FrameChanges {
        self.runtime.take_frame_changes()
    }

    /// Stable execution row indices in authoritative semantic painter order.
    pub fn painter_order(&self) -> &[u32] {
        self.runtime.painter_order()
    }

    pub(crate) fn with_playback_motion_blur(mut self, strength: f32) -> Self {
        self.playback_motion_blur = strength;
        self
    }

    pub const fn playback_motion_blur(&self) -> f32 {
        self.playback_motion_blur
    }

    /// Borrow the stable frame/resources for fallible device preparation.
    /// Presentation changes and continuation receipts remain pending.
    pub fn resource_publication(&self) -> RendererPublication<'_> {
        self.runtime
            .resource_publication()
            .with_primary_view(self.camera_object)
            .with_playback_motion_blur(self.playback_motion_blur)
    }

    fn prepare_renderer_publication(&mut self) -> (bool, bool) {
        // Identity-free presentation rows do not participate in the picking
        // index. Their appearance or retirement cannot inherit an earlier proof.
        if self.derived_display_plan.is_some() || !self.derived_display_objects.is_empty() {
            self.pointer_frame_damage.invalidate();
        }
        let prefix_queries = self.runtime.has_painter_prefix_sources();
        if prefix_queries {
            self.sync_spatial_index();
        }
        let expiring =
            self.derived_display_plan.is_some() && self.derived_display_expire_after_publication;
        if let Some(plan) = self.derived_display_plan.as_ref() {
            self.derived_display_objects = plan
                .evaluate(self.runtime.frame().time)
                .expect("validated derived family Transform plan must evaluate at runtime time");
        } else {
            self.derived_display_objects.clear();
        }
        if expiring {
            self.derived_display_plan = None;
            self.derived_display_expire_after_publication = false;
        }
        (prefix_queries, expiring)
    }

    /// Consume one coherent renderer publication from this typed session.
    pub fn take_renderer_publication(&mut self) -> RendererPublication<'_> {
        let (prefix_queries, expiring) = self.prepare_renderer_publication();
        let publication = if expiring {
            self.runtime
                .take_renderer_publication_with_followup_presentation_redraw()
        } else {
            self.runtime.take_renderer_publication()
        };
        let publication = publication
            .with_primary_view(self.camera_object)
            .with_playback_motion_blur(self.playback_motion_blur);
        let publication = if prefix_queries {
            publication.with_spatial_index(&self.spatial_index)
        } else {
            publication
        };
        publication
            .with_transient_presentations(&self.derived_display_objects)
            .expect("compiler-owned family Transform rows retain valid painter anchors")
    }

    /// Publish the ordinary retained rows with scoped viewer presentation values.
    /// Export and analysis keep using the canonical publication.
    pub fn with_viewer_renderer_publication<T>(
        &mut self,
        samples: &[crate::ViewerIndication],
        spatial_camera: Option<(usize, noon_core::SemanticCamera3D)>,
        previous: &noon_runtime::ViewerPresentation,
        draw: impl FnOnce(RendererPublication<'_>) -> T,
    ) -> T {
        let (prefix_queries, expiring) = self.prepare_renderer_publication();
        let camera = self.camera_object;
        let motion_blur = self.playback_motion_blur;
        let spatial_index = prefix_queries.then_some(&self.spatial_index);
        let occurrences = &self.derived_display_objects;
        self.runtime.with_viewer_renderer_publication(
            samples,
            spatial_camera,
            previous,
            expiring,
            |publication| {
                let publication = publication
                    .with_primary_view(camera)
                    .with_playback_motion_blur(motion_blur);
                let publication = match spatial_index {
                    Some(index) => publication.with_spatial_index(index),
                    None => publication,
                };
                draw(
                    publication
                        .with_transient_presentations(occurrences)
                        .expect(
                            "compiler-owned family Transform rows retain valid painter anchors",
                        ),
                )
            },
        )
    }

    /// Evaluate deterministically at an absolute time.
    pub fn evaluate(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if self.pending_callback.is_some() {
            return Err(EvaluationError::RequiredCallbackPending);
        }
        if !self.callback_schedule.is_empty() {
            return Err(EvaluationError::RequiredCallbackBarrier);
        }
        self.evaluate_signal_timeline(time, ExecutionEvaluationMode::Evaluate)
    }

    /// Seek deterministically to an absolute time.
    pub fn seek(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if self.pending_callback.is_some() {
            return Err(EvaluationError::RequiredCallbackPending);
        }
        if !self.callback_schedule.is_empty() {
            return Err(EvaluationError::RequiredCallbackBarrier);
        }
        self.evaluate_signal_timeline(time, ExecutionEvaluationMode::Seek)
    }

    /// Seek with the canonical scene available for exact input-attachment cleanup.
    /// All deterministic seek admission precedes retirement; a rejected request
    /// keeps both the invocation and its semantic attachment unchanged.
    pub(crate) fn seek_with_store(
        &mut self,
        store: &mut SemanticStore,
        time: f64,
    ) -> Result<&FrameState, ExecutionSessionInputError> {
        if self.pending_callback.is_some() {
            return Err(EvaluationError::RequiredCallbackPending.into());
        }
        if !self.callback_schedule.is_empty() {
            return Err(EvaluationError::RequiredCallbackBarrier.into());
        }
        self.require_published_store(store)?;
        if self.signal_timeline.is_empty() {
            self.runtime.preflight_interaction_seek(time)?;
        } else {
            let preview = self.signal_timeline.preview_seek(time);
            self.runtime.preflight_scalar_interaction_seek(&preview)?;
        }
        if self.interactions_active() {
            self.retire_interactions(store)?;
        }
        self.evaluate_signal_timeline(time, ExecutionEvaluationMode::Seek)
            .map_err(ExecutionSessionInputError::Evaluation)
    }

    /// Advance to an absolute time, falling back to deterministic seek when time moves backward.
    pub fn advance_to(&mut self, time: f64) -> Result<&FrameState, EvaluationError> {
        if self.pending_callback.is_some() {
            return Err(EvaluationError::RequiredCallbackPending);
        }
        if !self.callback_schedule.is_empty() {
            return Err(EvaluationError::RequiredCallbackBarrier);
        }
        self.evaluate_signal_timeline(time, ExecutionEvaluationMode::Advance)
    }

    /// Activate one semantic animation and return its canonical logical continuation segment.
    ///
    /// The authoritative semantic store remains caller-owned. Scheduling reads the current
    /// declaration once; the segment is constructed directly from that resolved projection's
    /// `start_time` / `run_time`; affine payload lowering captures each target's effective
    /// runtime transform at most once; and the session attaches execution-local track identity.
    /// Required neutral effect attachments and emitted tracks are prepared together
    /// through the same semantic/execution publication as live declarations. The
    /// supplied declaration retains its identity; a failed activation publishes no
    /// partial attachment, timeline, or continuation boundary.
    #[cfg(test)]
    pub(crate) fn activate_animation_segment(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        play_options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        self.declare_and_activate_prepared_animation(
            store,
            SemanticMutationTransaction::new(),
            root,
            play_options,
            None,
        )
    }

    /// Declare and activate one supported transform/style animation against this session.
    ///
    /// Compiler projection, execution track allocation, semantic transaction preparation, and
    /// runtime publication all complete before semantic identity is committed. The final
    /// semantic/runtime commit is one synchronous publication, so every returned error leaves
    /// the store revision, runtime frame, activation counters, and segment state unchanged.
    pub(crate) fn declare_and_activate_transform_to(
        &mut self,
        store: &mut SemanticStore,
        source: SemanticNodeId,
        target_state: SemanticNodeId,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        let mut declaration = SemanticMutationTransaction::new();
        self.stage_neutral_glow_attachment(store, &mut declaration, source, target_state)?;
        let target_state =
            self.stage_animation_target_state(store, &mut declaration, target_state)?;
        let root = declaration.create_transform_animation(source, target_state, options);
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            root,
            AnimationOptions::new(),
            None,
        )
    }

    /// Atomically declare and activate one path-motion timeline leaf.
    pub(crate) fn declare_and_activate_move_along_path(
        &mut self,
        store: &mut SemanticStore,
        target: SemanticNodeId,
        path: SemanticNodeId,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        let mut declaration = SemanticMutationTransaction::new();
        let root = declaration.create_move_along_path_animation(target, path, options);
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            root,
            AnimationOptions::new(),
            None,
        )
    }

    /// Atomically create and enroll one input-only scalar in this live root.
    pub(crate) fn create_scoped_value_tracker(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        initial: f64,
    ) -> Result<SemanticNodeId, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::UnknownObject(root),
            ));
        }
        let runtime_value = lower_live_scalar_value(initial)?;
        let creation = SemanticNodeCreation::input_signal(initial).map_err(|error| {
            ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::Semantic(
                    noon_core::SemanticMutationTransactionError::Signal { index: 0, error },
                ),
            )
        })?;
        let mut transaction = SemanticMutationTransaction::new();
        let pending = transaction.create_node(creation);
        transaction.scope_signal(root, pending);
        let prepared = transaction.prepare(store).map_err(|error| {
            ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::Semantic(error),
            )
        })?;
        let runtime_enrollment = self
            .runtime
            .prepare_reactive_signal_enrollment(None, ReactiveValue::Scalar(runtime_value))?;
        let runtime_publication = self
            .runtime
            .prepare_authored_plan_change(
                self.publication_context(),
                prepared.proposed_scene_revision(),
            )
            .map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Runtime(error),
                )
            })?;
        let (result, store) = prepared.commit_with_store();
        let signal = result
            .resolve(pending)
            .expect("committed signal creation resolves its transaction-local token");
        let execution = self
            .reactive_projection
            .install_input_signal(signal, ReactiveValue::Scalar(runtime_value))
            .expect("fresh semantic signal maps to one fresh derived execution identity");
        self.runtime
            .commit_reactive_signal_enrollment(runtime_enrollment, execution);
        self.runtime
            .apply_prepared_authored_plan_change(runtime_publication)
            .expect("signal enrollment publication was preflighted under exclusive ownership");
        debug_assert_eq!(
            store.scene_revision(),
            self.publication_context().scene_revision()
        );
        Ok(signal)
    }

    /// Publish one already-prepared composite that creates and scopes a fresh
    /// scalar input. Reactive enrollment and any numeric driver referencing the
    /// transaction-local signal share the same preflight and semantic commit.
    #[cfg(feature = "latex")]
    pub(crate) fn publish_prepared_scoped_value_tracker(
        &mut self,
        prepared: noon_core::PreparedSemanticMutationTransaction<'_>,
        root: SemanticNodeId,
        signal_token: noon_core::SemanticLocalNodeToken,
        initial: f64,
    ) -> Result<SemanticMutationTransactionResult, ExecutionSessionAnimationError> {
        let semantic_signal = prepared
            .planned_node_id(signal_token)
            .expect("surviving fresh signal owns one planned semantic identity");
        let runtime_value = ReactiveValue::Scalar(lower_live_scalar_value(initial)?);
        let projection = self
            .reactive_projection
            .prepare_input_signal_enrollment(semantic_signal, runtime_value.clone())?
            .expect("fresh transaction-local signal is not already enrolled");
        let runtime_enrollment = self.runtime.prepare_reactive_signal_enrollment_batch(&[(
            projection.execution_signal(),
            runtime_value,
        )])?;
        self.apply_prepared_semantic_transaction_with_execution_contract(
            prepared,
            Vec::new(),
            None.into(),
            publication::SemanticPublicationPurpose::AuthoredMutation,
            Some(publication::PreparedScalarPublicationContract {
                handled_signals: [semantic_signal].into_iter().collect(),
                reactive_enrollment: Some(publication::PreparedReactiveEnrollmentBatch {
                    projection_enrollments: vec![projection],
                    runtime_enrollment,
                }),
            }),
            Some(root),
        )
        .map(|(result, _)| result)
        .map_err(ExecutionSessionAnimationError::AuthoredPublication)
    }

    /// Atomically associate and, when necessary, sparsely enroll one existing
    /// detached scalar signal in this execution root.
    pub(crate) fn associate_value_tracker(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        signal: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::UnknownObject(root),
            ));
        }
        let initial = match store
            .semantic_signal_state(signal)
            .map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Semantic(
                        noon_core::SemanticMutationTransactionError::Signal { index: 0, error },
                    ),
                )
            })?
            .source()
        {
            noon_core::SemanticSignalSource::Input(noon_core::SemanticSignalValue::Scalar(
                value,
            )) => lower_live_scalar_value(*value)?,
            _ => {
                return Err(ReactiveError::NotInputSignal(
                    noon_compile::semantic_execution_signal_id(signal),
                )
                .into());
            }
        };
        let mut transaction = SemanticMutationTransaction::new();
        transaction.scope_signal(root, signal);
        let prepared = transaction.prepare(store).map_err(|error| {
            ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::Semantic(error),
            )
        })?;
        if prepared.candidate_mutations().next().is_none() {
            return Ok(());
        }
        let execution = noon_compile::semantic_execution_signal_id(signal);
        let needs_enrollment = self
            .reactive_projection
            .execution_signal_id(signal)
            .is_none();
        let runtime_enrollment = needs_enrollment
            .then(|| {
                self.runtime.prepare_reactive_signal_enrollment(
                    Some(execution),
                    ReactiveValue::Scalar(initial),
                )
            })
            .transpose()?;
        let runtime_publication = self
            .runtime
            .prepare_authored_plan_change(
                self.publication_context(),
                prepared.proposed_scene_revision(),
            )
            .map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Runtime(error),
                )
            })?;
        let (_result, store) = prepared.commit_with_store();
        if let Some(runtime_enrollment) = runtime_enrollment {
            self.reactive_projection
                .install_input_signal(signal, ReactiveValue::Scalar(initial))
                .expect("preflighted detached scalar enrollment remains valid");
            self.runtime
                .commit_reactive_signal_enrollment(runtime_enrollment, execution);
        }
        self.runtime
            .apply_prepared_authored_plan_change(runtime_publication)
            .expect("signal scope publication was preflighted under exclusive ownership");
        debug_assert_eq!(
            store.scene_revision(),
            self.publication_context().scene_revision()
        );
        Ok(())
    }

    /// Persist one scalar input value at the current live authored time.
    ///
    /// This appends a semantic Hold, updates only the signal's compiled event
    /// group, evaluates its dirty reactive closure, and publishes all three
    /// layers under one revision transition. Active segment ownership and native
    /// source ownership are rejected during preflight.
    pub(crate) fn set_scalar_signal_value(
        &mut self,
        store: &mut SemanticStore,
        signal: SemanticNodeId,
        value: f64,
    ) -> Result<(), ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        if self.signal_timeline.owns(signal) {
            return Err(ExecutionSessionAnimationError::TimelineOwnedSignal { signal });
        }
        let time = self.runtime.frame().time;
        let mut transaction = SemanticMutationTransaction::new();
        transaction.set_scalar_signal_at(signal, value, time);
        let prepared = transaction.prepare(store).map_err(|error| {
            ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::Semantic(error),
            )
        })?;
        let entry =
            lower_prepared_scalar_signal_timeline_entry(&prepared, &self.reactive_projection)?;
        let noon_compile::CompiledScalarSignalTimelineEntry::Hold(_) = &entry else {
            unreachable!("persistent scalar publication prepared one Hold entry")
        };
        let schedule = self.signal_timeline.prepare_append_batch([entry], time)?;
        let runtime_publication = self
            .runtime
            .prepare_scalar_timeline_value_change(
                self.publication_context(),
                prepared.proposed_scene_revision(),
                &schedule,
            )
            .map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Runtime(error),
                )
            })?;

        let (_result, store) = prepared.commit_with_store();
        self.commit_scalar_timeline_append(schedule);
        self.runtime
            .apply_prepared_authored_reactive_plan_change(runtime_publication)
            .expect("persistent scalar publication was preflighted under exclusive ownership");
        debug_assert_eq!(
            store.scene_revision(),
            self.publication_context().scene_revision()
        );
        Ok(())
    }

    /// Atomically declare and activate one recursive semantic composition.
    ///
    /// The declaration tree is inert input: every child declaration, detached admission,
    /// target snapshot, schedule projection, and runtime publication is prepared before its
    /// single semantic commit. Nested waits intentionally contribute no tracks; their authored
    /// interval remains the returned shared execution segment.
    pub(crate) fn declare_and_activate_composition(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        request: &SemanticCompositionRequest,
        play_options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.prepare_composition_publication(
            store,
            root,
            request,
            play_options,
            ShaderPublicationPreparation::Publish(&[]),
        )
        .map(|segment| segment.expect("publishing an animation returns its segment"))
    }

    fn prepare_composition_publication(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        request: &SemanticCompositionRequest,
        play_options: AnimationOptions,
        preparation: ShaderPublicationPreparation<'_>,
    ) -> Result<Option<ExecutionSegment>, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target: root,
                error: ExecutionSessionCreateError::RootIsNotInExecutionDomain,
            });
        }
        let mut declaration = SemanticMutationTransaction::new();
        let mut admitted = AnimationAdmissions::default();
        let mut removals = Vec::new();
        let mut callback_intervals = Vec::new();
        let mut family_colors = std::collections::BTreeMap::new();
        let mut family_styles = std::collections::BTreeMap::new();
        let family_request = family_effect_target::root_options(store, request, play_options)?;
        let request = family_request.as_ref().unwrap_or(request);
        let play_options = if family_request.is_some() {
            AnimationOptions::new()
        } else {
            play_options
        };
        let specialized = self.specialize_layout_replace(store, request, play_options);
        let request = specialized.as_ref().unwrap_or(request);
        let dissolve_overrides = dissolve::lifecycle_overrides(request, play_options);
        let request = dissolve_overrides.as_ref().unwrap_or(request);
        let animation = self.stage_composition_request(
            store,
            root,
            request,
            CompositionStaging {
                family_colors: &mut family_colors,
                family_styles: &mut family_styles,
                declaration: &mut declaration,
                admitted: &mut admitted,
                removals: &mut removals,
                callback_intervals: &mut callback_intervals,
            },
            false,
        )?;
        stage_animation_admissions(store, root, &admitted.ordered, &mut declaration)?;
        self.prepare_animation_publication(
            store,
            declaration,
            animation,
            play_options,
            Some(PreparedAnimationLifecycle::Composition {
                root,
                admits: !admitted.is_empty(),
                family_colors: family_colors.into_iter().collect(),
                family_styles: family_styles.into_iter().collect(),
                removals,
                callback_intervals,
            }),
            preparation,
        )
    }

    fn stage_composition_request(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        request: &SemanticCompositionRequest,
        staging: CompositionStaging<'_>,
        reuse_compatible_admission: bool,
    ) -> Result<noon_core::SemanticLocalNodeToken, ExecutionSessionAnimationError> {
        let CompositionStaging {
            family_colors,
            family_styles,
            declaration,
            admitted,
            removals,
            callback_intervals,
        } = staging;
        let admit = |target: SemanticNodeId,
                     admitted: &mut AnimationAdmissions|
         -> Result<(), ExecutionSessionAnimationError> {
            let state = store
                .semantic_object_state_checked(target)
                .map_err(|error| ExecutionSessionAnimationError::TargetState { target, error })?;
            if !state.signal_bindings().is_empty() {
                return Err(ExecutionSessionAnimationError::CreateTarget {
                    target,
                    error: ExecutionSessionCreateError::ReactiveBindingsUnsupported,
                });
            }
            if self.reachability.is_object_reachable(target) {
                return Ok(());
            }
            let node = store
                .node(target)
                .expect("validated semantic object has a live node");
            if node.is_scene_owned()
                || node
                    .parents()
                    .iter()
                    .any(|parent| self.reachability.is_reachable(*parent))
            {
                return Err(ExecutionSessionAnimationError::CreateTarget {
                    target,
                    error: ExecutionSessionCreateError::TargetIsNotDetached,
                });
            }
            if !admitted.insert(target.into()) {
                return Err(ExecutionSessionAnimationError::CreateTarget {
                    target,
                    error: ExecutionSessionCreateError::DuplicateTarget,
                });
            }

            Ok(())
        };
        match request {
            SemanticCompositionRequest::FocusOn { focus, options } => {
                let (target, animation) = focus
                    .stage(declaration, *options)
                    .map_err(ExecutionSessionAnimationError::InvalidComposition)?;

                admitted.insert(target.into());
                removals.push((root, target.into()));
                Ok(animation)
            }
            SemanticCompositionRequest::TransformTo {
                source,
                target_state,
                interpolation,
                complete_priority,
                options,
            } => {
                if !(reuse_compatible_admission && admitted.seen.contains(&(*source).into())) {
                    admit(*source, admitted)?;
                }
                self.stage_neutral_glow_attachment(store, declaration, *source, *target_state)?;
                let target_state =
                    self.stage_animation_target_state(store, declaration, *target_state)?;
                let animation = declaration.create_transform_animation_with_interpolation(
                    *source,
                    target_state,
                    *interpolation,
                    *complete_priority,
                    *options,
                );
                Ok(animation)
            }
            SemanticCompositionRequest::MethodTarget {
                source,
                target_state,
                interpolation,
                options,
            } => {
                if !(reuse_compatible_admission && admitted.seen.contains(&(*source).into())) {
                    admit(*source, admitted)?;
                }
                self.stage_owned_method_target(
                    store,
                    declaration,
                    *source,
                    target_state,
                    *interpolation,
                    *options,
                )
            }
            SemanticCompositionRequest::FamilyMethodTarget {
                source,
                target,
                options,
            } => {
                let mode = if matches!(
                    target.appearance,
                    MethodFamilyAppearance::FixedLayout | MethodFamilyAppearance::OwnedGeometry
                ) {
                    self.stage_fixed_method_family(
                        store,
                        *source,
                        target.appearance,
                        *options,
                        admitted,
                    )?;
                    SemanticFamilyTransformMode::FixedTopology
                } else {
                    self.stage_detached_method_family(store, *source, target.appearance, admitted)?;
                    SemanticFamilyTransformMode::Structural
                };
                let copied = target.stage(store, *source, declaration).map_err(|error| {
                    ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                })?;
                for (&id, style) in &target.styles {
                    let color = style.family_color().unwrap_or_else(|| {
                        store
                            .node(id)
                            .and_then(noon_core::SemanticNode::family_fallback_color)
                            .expect("captured family fallback")
                    });
                    family_colors.insert(id, color);
                    family_styles.insert(id, style.clone());
                }
                // Keep correspondence, member lag, padding appearance and completion
                // in the canonical family channel, including local endpoints.
                Ok(declaration
                    .create_family_transform_animation_with_mode(*source, copied, mode, *options))
            }
            SemanticCompositionRequest::FamilyObjectOpacity {
                source,
                opacity,
                motion,
                options,
            } => {
                self.stage_detached_method_family(
                    store,
                    *source,
                    MethodFamilyAppearance::RootOpacity,
                    admitted,
                )?;
                let motion = motion
                    .as_ref()
                    .map(|target| target.stage(store, *source, declaration))
                    .transpose()
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?;
                let target = family_effect_target::stage_owned_opacity_target(
                    self,
                    store,
                    *source,
                    *opacity,
                    declaration,
                )?;
                family_effect_target::stage_opacity_animation(
                    *source,
                    target.into(),
                    motion.map(Into::into),
                    *options,
                    declaration,
                )
            }
            SemanticCompositionRequest::MoveAlongPath {
                target,
                path,
                options,
            } => {
                if !(reuse_compatible_admission && admitted.seen.contains(&(*target).into())) {
                    admit(*target, admitted)?;
                }
                admit(*path, admitted)?;
                Ok(declaration.create_move_along_path_animation(*target, *path, *options))
            }
            SemanticCompositionRequest::WorldTransform {
                target,
                transform,
                options,
            } => {
                if !(reuse_compatible_admission && admitted.seen.contains(&(*target).into())) {
                    admit(*target, admitted)?;
                }
                Ok(declaration.create_world_transform_animation(*target, *transform, *options))
            }
            SemanticCompositionRequest::CameraProfile {
                target,
                profile,
                options,
            } => {
                if !(reuse_compatible_admission && admitted.seen.contains(&(*target).into())) {
                    admit(*target, admitted)?;
                }
                Ok(declaration.create_camera_profile_animation(*target, *profile, *options))
            }
            SemanticCompositionRequest::CallbackInterval {
                target,
                callback,
                options,
            }
            | SemanticCompositionRequest::LayoutReplaceInterval {
                target,
                fallback: callback,
                options,
                ..
            } => {
                if !self.reachability.is_object_reachable(*target) {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "callback interval target must belong to the execution domain".into(),
                    ));
                }
                store
                    .semantic_object_state_checked(*target)
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?;
                let marker = declaration.create_wait_animation(options.run_time.unwrap_or(1.0));
                callback_intervals.push((marker, *target, *callback));
                Ok(marker)
            }
            SemanticCompositionRequest::ResolvedLayoutReplace {
                target,
                endpoints,
                options,
            } => {
                let (from, to) = endpoints.as_ref();
                admit(*target, admitted)?;
                let end = declaration.create_node(SemanticNodeCreation::object(to.clone()));
                Ok(
                    declaration
                        .create_transform_animation_with_start(*target, end, *from, *options),
                )
            }
            SemanticCompositionRequest::MatchingFamilyTransformTo {
                source,
                target_state,
                options,
            }
            | SemanticCompositionRequest::MatchingSourceFamilyTransformTo {
                source,
                target_state,
                options,
                ..
            } => {
                family_effect_target::reject_matching(store, *source, *target_state)?;
                if !self.callback_schedule.is_empty() {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "matching family Transform does not yet support required host callbacks"
                            .into(),
                    ));
                }
                // Reuse the exact-completion topology contract as activation preflight.
                // This validates only; completion stages one combined membership edit.
                family_transform::validate_matching_family_completion_swap(
                    store,
                    root,
                    *source,
                    *target_state,
                    false,
                )
                .map_err(|error| {
                    ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                })?;
                // A partial foreground declaration would split the active source
                // projection during admission. That topology is not supported by
                // matching's stable source plan; reject before any publication.
                // This restriction does not apply to generic completion replacement.
                for &foreground in store
                    .node(root)
                    .expect("validated root")
                    .foreground_members()
                {
                    if foreground != *source
                        && noon_core::semantic_scene_root_contains(store, *source, foreground)
                            .map_err(|error| {
                                ExecutionSessionAnimationError::InvalidComposition(
                                    error.to_string(),
                                )
                            })?
                    {
                        return Err(ExecutionSessionAnimationError::InvalidComposition(
                            "matching activation does not support partial foreground source declarations".into(),
                        ));
                    }
                }
                // Matching presentation uses the same foreground-aware admission
                // as ordinary targets, with stable source identity and topology.
                admitted.insert((*source).into());
                use noon_core::SemanticFamilyTransformMode;
                let mode = match request {
                    SemanticCompositionRequest::MatchingSourceFamilyTransformTo {
                        key_map, ..
                    } if !key_map.is_empty() => {
                        admitted.insert((*target_state).into());
                        SemanticFamilyTransformMode::MatchingMappedSourceKeys(key_map.clone())
                    }
                    SemanticCompositionRequest::MatchingSourceFamilyTransformTo { .. } => {
                        SemanticFamilyTransformMode::MatchingSourceKeys
                    }
                    _ => SemanticFamilyTransformMode::MatchingShapes,
                };
                Ok(declaration.create_family_transform_animation_with_mode(
                    *source,
                    *target_state,
                    mode,
                    *options,
                ))
            }
            SemanticCompositionRequest::FamilyTransformTo {
                source,
                target_state,
                options,
            }
            | SemanticCompositionRequest::FamilyMethodTargetTo {
                source,
                target_state,
                options,
            } => {
                let method_target = matches!(
                    request,
                    SemanticCompositionRequest::FamilyMethodTargetTo { .. }
                );
                if method_target
                    && !self.reachability.is_reachable(*source)
                    && family_effect_target::is_opacity_copy(store, *source, *target_state)
                {
                    self.stage_detached_method_family(
                        store,
                        *source,
                        MethodFamilyAppearance::RootOpacity,
                        admitted,
                    )?;
                    let shifts = family_effect_target::validate_entering_opacity(
                        store,
                        *source,
                        *target_state,
                    )?;
                    return family_effect_target::stage_opacity_animation(
                        *source,
                        (*target_state).into(),
                        shifts.then_some((*target_state).into()),
                        *options,
                        declaration,
                    );
                }
                if method_target {
                    let invalid = |error: crate::AuthoringError| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    };
                    let appearance = |id| {
                        crate::animation_request::fixed_family_method_appearance(store, id)
                            .map_err(invalid)
                    };
                    if let Some(appearance) = appearance(*source)?.or(appearance(*target_state)?) {
                        let layout = appearance == MethodFamilyAppearance::FixedLayout;
                        let supported = if layout {
                            crate::animation_request::supports_layout_shift_target(
                                store,
                                *source,
                                *target_state,
                            )
                        } else {
                            crate::animation_request::supports_geometry_method_target(
                                store,
                                *source,
                                *target_state,
                            )
                        }
                        .map_err(invalid)?;
                        if supported {
                            self.stage_fixed_method_family(
                                store, *source, appearance, *options, admitted,
                            )?;
                            return Ok(declaration.create_family_transform_animation_with_mode(
                                *source,
                                *target_state,
                                SemanticFamilyTransformMode::FixedTopology,
                                *options,
                            ));
                        }
                        // Mounted tables retain their existing method target path for
                        // other operations. Graph targets require fixed vertex bindings.
                        let has_graph = |root| {
                            store.ordered_authoring_nodes(root).is_ok_and(|nodes| {
                                crate::animation_request::has_graph_members(store, &nodes)
                            })
                        };
                        if !layout
                            || !self.reachability.is_reachable(*source)
                            || has_graph(*source)
                            || has_graph(*target_state)
                        {
                            let message = if layout {
                                "graph and detached table animations require planar shift with unchanged layout"
                            } else {
                                "groups with their own geometry support only shift, uniform scale, and planar rotation"
                            };
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                message.into(),
                            ));
                        }
                    }
                }
                let family_effects =
                    family_effect_target::has_effects(store, *source, *target_state)?;
                let appearance = MethodFamilyAppearance::for_motion(family_effects);
                let is_flat_family = |family: SemanticNodeId| {
                    store
                        .semantic_family_members_checked(family)
                        .is_ok_and(|members| {
                            members.iter().all(|member| {
                                store.node(*member).is_some_and(|node| {
                                    matches!(
                                        node.kind(),
                                        noon_core::SemanticNodeKind::AuthoringObject
                                    )
                                })
                            })
                        })
                };
                let path_arc = options.path_arc.unwrap_or(0.0);
                let curved = path_arc.abs() >= noon_core::MANIM_STRAIGHT_PATH_ARC_THRESHOLD;
                let flat = is_flat_family(*source) && is_flat_family(*target_state);
                let entering = method_target
                    && self.stage_detached_method_family(store, *source, appearance, admitted)?;
                if entering
                    && (curved
                        || !crate::animation_request::is_method_family(
                            store,
                            *target_state,
                            appearance,
                        ))
                {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "detached family animate requires vector shapes, plain text, or MathTex and a straight path".into(),
                    ));
                }
                if family_effects {
                    family_effect_target::validate(store, *source, *target_state, entering)?;
                }
                if curved && !flat {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "curved family Transform requires matching flat family topology".into(),
                    ));
                }

                // Manim ordinary Transform excludes non-rendered group roots.
                // Method targets finish with become-style metadata handoff instead.
                if method_target {
                    let colors = match crate::state_replacement::paired_family_colors(
                        store,
                        *source,
                        *target_state,
                    ) {
                        Ok(colors) => colors,
                        Err(error) if flat => {
                            let color = store
                                .node(*target_state)
                                .and_then(noon_core::SemanticNode::family_color)
                                .ok_or_else(|| {
                                    ExecutionSessionAnimationError::InvalidComposition(
                                        error.to_string(),
                                    )
                                })?;
                            vec![(*source, color)]
                        }
                        Err(error) => {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                error.to_string(),
                            ))
                        }
                    };
                    family_colors.extend(colors);

                    let styles = match crate::state_replacement::paired_family_styles(
                        store,
                        *source,
                        *target_state,
                    ) {
                        Ok(styles) => styles,
                        Err(error) if flat => {
                            let style = store
                                .node(*target_state)
                                .and_then(noon_core::SemanticNode::family_style)
                                .cloned()
                                .ok_or_else(|| {
                                    ExecutionSessionAnimationError::InvalidComposition(
                                        error.to_string(),
                                    )
                                })?;
                            vec![(*source, style)]
                        }
                        Err(error) => {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                error.to_string(),
                            ))
                        }
                    };
                    family_styles.extend(styles);
                }

                // Straight flat family transforms must share one correspondence/lifecycle
                // authority regardless of whether the endpoint cardinalities happen to match.
                // The canonical family channel owns padding appearance, including restoration
                // after an earlier unequal-family contraction. Curved equal-family transforms
                // keep the per-leaf path below because each leaf owns the authored path arc.
                if entering || (!family_effects && !curved && flat) {
                    if !entering && !self.reachability.is_reachable(*source) {
                        let member_count = |family| {
                            store
                                .semantic_family_members_checked(family)
                                .map(|members| members.len())
                                .map_err(|error| {
                                    ExecutionSessionAnimationError::InvalidComposition(
                                        error.to_string(),
                                    )
                                })
                        };
                        if member_count(*source)? != member_count(*target_state)? {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                "unequal family Transform requires the source family to be reachable in the execution domain".into(),
                            ));
                        }
                    }
                    let mut options = *options;
                    if options
                        .path_arc
                        .is_some_and(|arc| arc.abs() < noon_core::MANIM_STRAIGHT_PATH_ARC_THRESHOLD)
                    {
                        options.path_arc = None;
                    }
                    return Ok(declaration.create_family_transform_animation(
                        *source,
                        *target_state,
                        options,
                    ));
                }
                match store.ordered_family_leaf_pairs(*source, *target_state) {
                    Ok(mut pairs) => {
                        let mut leaf_options =
                            AnimationOptions::new().rate_func(RateFunction::Linear);
                        if let Some(path_arc) = options.path_arc {
                            leaf_options = leaf_options.path_arc(path_arc);
                        }
                        let mut composition_options = *options;
                        if family_effect_target::has_scope_effects(store, *source, *target_state)? {
                            composition_options.run_time = Some(1.0);
                        }
                        if !flat
                            && method_target
                            && !family_effects
                            && options.lag_ratio.is_some_and(|lag| lag != 0.0)
                            && [*source, *target_state].into_iter().all(|id| {
                                crate::animation_request::is_ordinary_method_family(store, id)
                            })
                        {
                            // The composition resolves the stagger before each member's
                            // easing, in Manim's last-occurrence point-bearing order.
                            let targets: HashMap<_, _> = pairs.into_iter().collect();
                            pairs = store
                                .ordered_last_occurrence_authoring_nodes(*source)
                                .map_err(|error| {
                                    ExecutionSessionAnimationError::InvalidComposition(
                                        error.to_string(),
                                    )
                                })?
                                .into_iter()
                                .filter_map(|id| targets.get(&id).map(|&target| (id, target)))
                                .collect();
                            let defaults = noon_core::AnimationDefaults::MANIM;
                            leaf_options.rate_func =
                                Some(options.rate_func.unwrap_or(defaults.rate_func));
                            composition_options.rate_func = Some(RateFunction::Linear);
                            composition_options
                                .run_time
                                .get_or_insert(defaults.run_time);
                        }
                        // `path_arc` is Transform payload meaning, not composition
                        // timing. Each aligned leaf owns the same deterministic arc.
                        composition_options.path_arc = None;

                        let expanded = SemanticCompositionRequest::Composition {
                            kind: SemanticAnimationCompositionKind::Parallel,
                            children: pairs
                                .into_iter()
                                .map(|(source, target_state)| {
                                    SemanticCompositionRequest::TransformTo {
                                        source,
                                        target_state,
                                        interpolation:
                                            noon_core::SemanticTransformInterpolation::Affine,
                                        complete_priority: false,
                                        options: leaf_options,
                                    }
                                })
                                .collect(),
                            options: composition_options,
                        };
                        let geometry = self.stage_composition_request(
                            store,
                            root,
                            &expanded,
                            CompositionStaging {
                                family_colors: &mut *family_colors,
                                family_styles: &mut *family_styles,
                                declaration,
                                admitted,
                                removals,
                                callback_intervals: &mut *callback_intervals,
                            },
                            false,
                        )?;
                        family_effect_target::compose(
                            store,
                            *source,
                            *target_state,
                            method_target,
                            geometry,
                            *options,
                            declaration,
                        )
                    }
                    Err(error) => {
                        if curved {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                format!(
                                    "curved family Transform requires matching flat family topology: {error}"
                                ),
                            ));
                        }
                        if !flat {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                error.to_string(),
                            ));
                        }
                        let mut options = *options;
                        // Manim treats sub-threshold arcs as straight. The unequal
                        // family compiler stays on its existing straight path rather
                        // than assigning arcs to synthetic padding occurrences.
                        if options.path_arc.is_some_and(|arc| {
                            arc.abs() < noon_core::MANIM_STRAIGHT_PATH_ARC_THRESHOLD
                        }) {
                            options.path_arc = None;
                        }
                        Ok(declaration.create_family_transform_animation(
                            *source,
                            *target_state,
                            options,
                        ))
                    }
                }
            }
            SemanticCompositionRequest::Indicate {
                target,
                indication,
                scale_center,
                options,
            } => {
                self.stage_indicate_leaf(*target, *indication, *scale_center, *options, declaration)
            }
            SemanticCompositionRequest::GlowPulse {
                target,
                intensity,
                options,
            } => self.stage_glow_pulse_leaf(*target, *intensity, *options, declaration),
            SemanticCompositionRequest::Dissolve {
                target,
                direction,
                style,
                options,
            } => {
                self.stage_dissolve_membership(
                    store, root, *target, *direction, *options, admitted,
                )?;
                Ok(declaration.create_dissolve_animation(*target, *direction, *style, *options))
            }
            SemanticCompositionRequest::FamilyIndicate {
                target,
                indication,
                scale_center,
                options,
            } => {
                let leaves = store
                    .ordered_family_leaf_pairs(*target, *target)
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?
                    .into_iter()
                    .map(|(leaf, _)| leaf)
                    .collect::<Vec<_>>();
                self.validate_indicate_options(*indication, *options)?;
                let children = leaves
                    .into_iter()
                    .map(|leaf| {
                        self.stage_indicate_leaf(
                            leaf,
                            *indication,
                            *scale_center,
                            AnimationOptions::new().rate_func(RateFunction::ThereAndBack),
                            declaration,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut composition_options = *options;
                composition_options.rate_func = Some(RateFunction::Linear);
                Ok(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    composition_options,
                ))
            }
            SemanticCompositionRequest::DrawBorderThenFill {
                target,
                outline,
                options,
            } => {
                let introducer = options.introducer.unwrap_or(true);
                if introducer {
                    admit(*target, admitted)?;
                } else {
                    self.require_present_draw_border_target(store, root, *target)?;
                }
                let mut leaf_options = *options;
                leaf_options.rate_func = Some(RateFunction::Linear);
                Ok(declaration.create_draw_border_then_fill_animation(
                    *target,
                    outline.stroke_width,
                    outline.stroke_color,
                    outline.phase_rate_function,
                    leaf_options,
                ))
            }
            SemanticCompositionRequest::FamilyDrawBorderThenFill {
                target,
                outline,
                options,
            } => {
                let leaves = store
                    .ordered_family_leaf_pairs(*target, *target)
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?
                    .into_iter()
                    .map(|(leaf, _)| leaf)
                    .collect::<Vec<_>>();
                let introducer = options.introducer.unwrap_or(true);
                let children = leaves
                    .into_iter()
                    .map(|leaf| {
                        self.stage_composition_request(
                            store,
                            root,
                            &SemanticCompositionRequest::DrawBorderThenFill {
                                target: leaf,
                                outline: *outline,
                                options: AnimationOptions::new()
                                    .rate_func(RateFunction::Linear)
                                    .introducer(introducer),
                            },
                            CompositionStaging {
                                family_colors: &mut *family_colors,
                                family_styles: &mut *family_styles,
                                declaration,
                                admitted,
                                removals,
                                callback_intervals: &mut *callback_intervals,
                            },
                            false,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut composition_options = *options;
                composition_options.introducer = None;
                composition_options.rate_func = Some(RateFunction::Linear);
                Ok(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    composition_options,
                ))
            }
            SemanticCompositionRequest::FamilySubsetDisplay {
                target,
                mode,
                options,
            } => {
                if options.lag_ratio.is_some_and(|value| value != 0.0)
                    || options.path_arc.is_some_and(|value| value != 0.0)
                    || options.remover == Some(true)
                    || options.reverse_rate_function == Some(true)
                    || options.introducer == Some(false)
                    || options.rate_func.is_some_and(|rate| {
                        !matches!(
                            rate,
                            RateFunction::Linear
                                | RateFunction::Smooth
                                | RateFunction::RushInto
                                | RateFunction::RushFrom
                                | RateFunction::EaseInOutCubic
                        )
                    })
                {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "subset display supports monotone rate functions and retained membership without lag, path arcs, or reversal".into(),
                    ));
                }
                let leaves = store
                    .semantic_family_members_checked(*target)
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?
                    .to_vec();
                if leaves.is_empty() {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "subset display requires at least one direct family member".into(),
                    ));
                }
                let count = leaves.len();
                let children = leaves
                    .into_iter()
                    .enumerate()
                    .map(|(index, leaf)| {
                        store.semantic_object_state_checked(leaf).map_err(|_| {
                            ExecutionSessionAnimationError::InvalidComposition(
                                "subset display supports direct object members, not nested families".into(),
                            )
                        })?;
                        admit(leaf, admitted)?;
                        Ok(declaration.create_subset_display_member_animation(
                            leaf,
                            index,
                            count,
                            *mode,
                            AnimationOptions::new()
                                .rate_func(RateFunction::Linear)
                                .introducer(true),
                        ))
                    })
                    .collect::<Result<Vec<_>, ExecutionSessionAnimationError>>()?;
                let mut composition_options = *options;
                composition_options.introducer = None;
                composition_options.rate_func =
                    Some(options.rate_func.unwrap_or(RateFunction::Smooth));
                Ok(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    composition_options,
                ))
            }
            SemanticCompositionRequest::FamilyFade {
                target,
                direction,
                options,
            } => {
                let expects_introducer = *direction == SemanticFadeDirection::In;
                let expects_remover = *direction == SemanticFadeDirection::Out;
                if options
                    .introducer
                    .is_some_and(|value| value != expects_introducer)
                    || options
                        .remover
                        .is_some_and(|value| value != expects_remover)
                    || options.path_arc.is_some_and(|value| value != 0.0)
                {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "family fade lifecycle is fixed by its direction and does not support path arcs"
                            .into(),
                    ));
                }
                let leaves = self.require_family_fade_target(store, root, *target, *direction)?;
                match direction {
                    SemanticFadeDirection::In => {
                        if !admitted.insert((*target).into()) {
                            return Err(ExecutionSessionAnimationError::CreateTarget {
                                target: *target,
                                error: ExecutionSessionCreateError::DuplicateTarget,
                            });
                        }
                    }
                    SemanticFadeDirection::Out => removals.push((root, (*target).into())),
                }
                let children: Vec<_> = leaves
                    .into_iter()
                    .map(|leaf| {
                        declaration.create_fade_animation_with_endpoint(
                            leaf,
                            *direction,
                            noon_core::SemanticFadeEndpoint::default(),
                            AnimationOptions::new().rate_func(RateFunction::Linear),
                        )
                    })
                    .collect();
                let mut composition_options = *options;
                composition_options.introducer = None;
                composition_options.remover = None;
                Ok(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    composition_options,
                ))
            }
            SemanticCompositionRequest::FamilyArrowGrow {
                target,
                endpoint,
                options,
            } => {
                if options.introducer.is_some_and(|value| !value)
                    || options.remover.is_some_and(|value| value)
                    || options.path_arc.is_some_and(|value| value != 0.0)
                {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "Arrow growth requires an introducing affine lifecycle without a path arc"
                            .into(),
                    ));
                }
                let leaves = self.require_family_fade_target(
                    store,
                    root,
                    *target,
                    SemanticFadeDirection::In,
                )?;
                if !admitted.insert((*target).into()) {
                    return Err(ExecutionSessionAnimationError::CreateTarget {
                        target: *target,
                        error: ExecutionSessionCreateError::DuplicateTarget,
                    });
                }
                let children = leaves
                    .into_iter()
                    .map(|leaf| {
                        declaration.create_affine_lifecycle_animation(
                            leaf,
                            SemanticAffineLifecycleDirection::IntroduceFrom,
                            *endpoint,
                            AnimationOptions::new().rate_func(RateFunction::Linear),
                        )
                    })
                    .collect::<Vec<_>>();
                let mut composition_options = *options;
                composition_options.introducer = None;
                composition_options.remover = None;
                Ok(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    composition_options,
                ))
            }
            SemanticCompositionRequest::TextWrite {
                target,
                reverse_member_order,
                options,
            } => {
                let introducer = options.introducer.unwrap_or(!reverse_member_order);
                let remover = options.remover.unwrap_or(*reverse_member_order);
                if introducer {
                    if !(reuse_compatible_admission && admitted.seen.contains(&(*target).into())) {
                        admit(*target, admitted)?;
                    }
                } else {
                    self.require_present_draw_border_target(store, root, *target)?;
                }
                if remover {
                    removals.push((root, (*target).into()));
                }
                Ok(declaration.create_text_write_animation(
                    *target,
                    *reverse_member_order,
                    *options,
                ))
            }
            SemanticCompositionRequest::FamilyTextWrite {
                target,
                reverse_member_order,
                options,
            } => self.stage_family_glyph_animation(
                store,
                root,
                *target,
                FamilyGlyphOperation::Write {
                    reverse_member_order: *reverse_member_order,
                },
                *options,
                declaration,
                admitted,
                removals,
            ),
            SemanticCompositionRequest::TextReveal {
                target,
                reverse,
                options,
            } => {
                if options
                    .introducer
                    .is_some_and(|introducer| introducer == *reverse)
                {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "TextReveal introducer must match Create/Uncreate direction".into(),
                    ));
                }
                let admitted_target = if *reverse {
                    self.require_uncreate_target(store, root, *target)?
                } else {
                    self.require_create_target(store, *target)?;
                    true
                };
                if admitted_target
                    && !(reuse_compatible_admission && admitted.seen.contains(&(*target).into()))
                    && !admitted.insert((*target).into())
                {
                    return Err(ExecutionSessionAnimationError::CreateTarget {
                        target: *target,
                        error: ExecutionSessionCreateError::DuplicateTarget,
                    });
                }
                if options.remover.unwrap_or(*reverse) {
                    removals.push((root, (*target).into()));
                }
                Ok(declaration.create_text_reveal_animation(*target, *reverse, *options))
            }
            SemanticCompositionRequest::FamilyReveal {
                target,
                reverse,
                options,
            } => self.stage_family_glyph_animation(
                store,
                root,
                *target,
                FamilyGlyphOperation::Reveal { reverse: *reverse },
                *options,
                declaration,
                admitted,
                removals,
            ),
            SemanticCompositionRequest::PassingFlash {
                target,
                time_width,
                options,
            } => {
                let options =
                    crate::animation_authoring::normalized_passing_flash_options(*options)
                        .map_err(|error| {
                            ExecutionSessionAnimationError::InvalidComposition(error.into())
                        })?;
                if self.require_uncreate_target(store, root, *target)? {
                    admit(*target, admitted)?;
                }
                // The final reveal phase owns this leaf's membership removal.
                Ok(declaration.create_passing_flash_animation(*target, *time_width, options))
            }
            SemanticCompositionRequest::Rotate {
                target,
                angle,
                hold_origin,
                options,
            } => {
                admit(*target, admitted)?;
                Ok(declaration.create_rotate_animation_with_origin_constraint(
                    *target,
                    *angle,
                    *hold_origin,
                    *options,
                ))
            }
            SemanticCompositionRequest::ValueTracker {
                signal,
                target,
                options,
            } => {
                if !store.is_semantic_signal_scoped(root, *signal) {
                    declaration.scope_signal(root, *signal);
                }
                Ok(declaration.create_scalar_animation(*signal, *target, *options))
            }
            SemanticCompositionRequest::Wait { duration } => {
                if !duration.is_finite() || *duration < 0.0 {
                    return Err(ExecutionSessionAnimationError::Segment(
                        ExecutionSegmentError::InvalidDuration(*duration),
                    ));
                }
                Ok(declaration.create_wait_animation(*duration))
            }
            SemanticCompositionRequest::Add { target, options } => {
                admit(*target, admitted)?;
                Ok(declaration.create_add_animation(*target, *options))
            }
            SemanticCompositionRequest::Fade {
                target,
                direction,
                endpoint,
                options,
            } => {
                self.require_fade_target(store, root, *target, *direction)?;
                if *direction == SemanticFadeDirection::In {
                    admit(*target, admitted)?;
                }
                Ok(declaration
                    .create_fade_animation_with_endpoint(*target, *direction, *endpoint, *options))
            }
            SemanticCompositionRequest::Create { target, options } => {
                self.require_create_target(store, *target)?;
                if !(reuse_compatible_admission && admitted.seen.contains(&(*target).into())) {
                    admit(*target, admitted)?;
                }
                Ok(declaration.create_create_animation(*target, *options))
            }
            SemanticCompositionRequest::Uncreate { target, options } => {
                if self.require_uncreate_target(store, root, *target)? {
                    admit(*target, admitted)?;
                }
                // The reveal track completion owns leaf removal. Explicit
                // composition removals are for families and non-track effects.
                Ok(declaration.create_create_animation(
                    *target,
                    options
                        .remover(options.remover.unwrap_or(true))
                        .reverse_rate_function(options.reverse_rate_function.unwrap_or(true)),
                ))
            }
            SemanticCompositionRequest::AffineLifecycle {
                target,
                direction,
                endpoint,
                options,
            } => {
                let needs_admission =
                    self.require_affine_lifecycle_target(store, root, *target, *direction)?;
                if needs_admission {
                    admit(*target, admitted)?;
                }
                if *direction == SemanticAffineLifecycleDirection::RemoveTo {
                    removals.push((root, (*target).into()));
                }
                Ok(declaration
                    .create_affine_lifecycle_animation(*target, *direction, *endpoint, *options))
            }
            SemanticCompositionRequest::Composition {
                kind,
                children,
                options,
            } => {
                if children.is_empty() {
                    return Err(ExecutionSessionAnimationError::CreateTarget {
                        target: root,
                        error: ExecutionSessionCreateError::EmptyParallel,
                    });
                }
                // Reveal and effect-only target edits own disjoint drivers, as
                // does the existing Create/content-morph extension. Admit one
                // detached source once while preserving each animation identity.
                // Competing introductions or other edits still reject atomically.
                let mut introductions = HashMap::<SemanticNodeId, usize>::new();
                let mut morphs = HashMap::<SemanticNodeId, usize>::new();
                let mut effect_edits = HashMap::<SemanticNodeId, usize>::new();
                let mut creates = HashSet::new();
                let mut occurrences = HashMap::<SemanticNodeId, usize>::new();
                if *kind == SemanticAnimationCompositionKind::Parallel {
                    for child in children {
                        match child {
                            SemanticCompositionRequest::Create { target, .. } => {
                                creates.insert(*target);
                                *introductions.entry(*target).or_default() += 1;
                                *occurrences.entry(*target).or_default() += 1;
                            }
                            SemanticCompositionRequest::TextReveal {
                                target,
                                reverse: false,
                                ..
                            } => {
                                *introductions.entry(*target).or_default() += 1;
                                *occurrences.entry(*target).or_default() += 1;
                            }
                            SemanticCompositionRequest::TextWrite {
                                target,
                                reverse_member_order,
                                options,
                            } if options.introducer.unwrap_or(!reverse_member_order) => {
                                *introductions.entry(*target).or_default() += 1;
                                *occurrences.entry(*target).or_default() += 1;
                            }
                            SemanticCompositionRequest::TransformTo {
                                source,
                                target_state,
                                ..
                            } => {
                                let source_state =
                                    store.semantic_object_state_checked(*source).map_err(
                                        |error| ExecutionSessionAnimationError::TargetState {
                                            target: *source,
                                            error,
                                        },
                                    )?;
                                let target_state_value =
                                    store.semantic_object_state_checked(*target_state).map_err(
                                        |error| ExecutionSessionAnimationError::TargetState {
                                            target: *target_state,
                                            error,
                                        },
                                    )?;
                                if source_state.content != target_state_value.content {
                                    *morphs.entry(*source).or_default() += 1;
                                } else if source_state.transform == target_state_value.transform
                                    && source_state.style == target_state_value.style
                                    && source_state.z_index() == target_state_value.z_index()
                                    && source_state.spatial_properties()
                                        == target_state_value.spatial_properties()
                                    && store
                                        .animation_effect_snapshot(*source)
                                        .ok()
                                        .zip(store.animation_effect_snapshot(*target_state).ok())
                                        .is_some_and(|(source_effects, target_effects)| {
                                            match (
                                                source_effects.as_slice(),
                                                target_effects.as_slice(),
                                            ) {
                                                ([], [_]) => true,
                                                ([source], [target]) => {
                                                    source.name == target.name
                                                        && source.definition != target.definition
                                                }
                                                _ => false,
                                            }
                                        })
                                {
                                    *effect_edits.entry(*source).or_default() += 1;
                                }
                                *occurrences.entry(*source).or_default() += 1;
                            }
                            _ => {
                                if let Some(target) = child.direct_leaf_target() {
                                    *occurrences.entry(target).or_default() += 1;
                                }
                            }
                        }
                    }
                }
                let mut compatible = HashSet::new();
                for (&target, &count) in &introductions {
                    let valid = count == 1
                        && (effect_edits.get(&target) == Some(&1)
                            || (creates.contains(&target) && morphs.get(&target) == Some(&1)))
                        && occurrences.get(&target) == Some(&2);
                    if valid {
                        compatible.insert(target);
                    } else if creates.contains(&target)
                        && occurrences.get(&target).copied().unwrap_or_default() > 1
                    {
                        return Err(ExecutionSessionAnimationError::CreateTarget {
                            target,
                            error: ExecutionSessionCreateError::DuplicateTarget,
                        });
                    }
                }
                let children = children
                    .iter()
                    .map(|child| {
                        let reuse_admission = child
                            .direct_leaf_target()
                            .is_some_and(|target| compatible.contains(&target));
                        self.stage_composition_request(
                            store,
                            root,
                            child,
                            CompositionStaging {
                                family_colors: &mut *family_colors,
                                family_styles: &mut *family_styles,
                                declaration,
                                admitted,
                                removals,
                                callback_intervals: &mut *callback_intervals,
                            },
                            reuse_admission,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(declaration.create_animation_composition(*kind, children, *options))
            }
        }
    }

    /// Atomically declare and activate one canonical single-leaf fade.
    ///
    /// FadeIn admits one detached existing object and its appearance-zero track in one
    /// publication. FadeOut keeps membership until exact segment completion removes it with the
    /// appearance driver. No lifecycle state is retained outside the semantic store/session.
    #[cfg(test)]
    fn declare_and_activate_fade(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.declare_and_activate_fade_with_endpoint(
            store,
            root,
            target,
            direction,
            noon_core::SemanticFadeEndpoint::default(),
            options,
        )
    }

    /// Atomically declare and activate a Fade with an activation-relative affine endpoint.
    pub(crate) fn declare_and_activate_fade_with_endpoint(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
        endpoint: noon_core::SemanticFadeEndpoint,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        self.require_fade_target(store, root, target, direction)?;
        let mut declaration = SemanticMutationTransaction::new();
        if direction == SemanticFadeDirection::In {
            stage_animation_admissions(store, root, &[target.into()], &mut declaration)?;
        }
        let animation =
            declaration.create_fade_animation_with_endpoint(target, direction, endpoint, options);
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            animation,
            AnimationOptions::new(),
            Some(match direction {
                SemanticFadeDirection::In => PreparedAnimationLifecycle::Introduce(root),
                SemanticFadeDirection::Out => PreparedAnimationLifecycle::FadeOut(root),
            }),
        )
    }

    /// Atomically activate one single-leaf affine appearance lifecycle.
    ///
    /// Introduction admits a detached object in the declaration transaction. Removal keeps the
    /// live object present through the endpoint and removes membership during segment completion.
    pub(crate) fn declare_and_activate_affine_lifecycle(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticAffineLifecycleDirection,
        endpoint: SemanticAffineLifecycleEndpoint,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        let admitted = self.require_affine_lifecycle_target(store, root, target, direction)?;
        let mut declaration = SemanticMutationTransaction::new();
        if admitted {
            stage_animation_admissions(store, root, &[target.into()], &mut declaration)?;
        }
        let animation =
            declaration.create_affine_lifecycle_animation(target, direction, endpoint, options);
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            animation,
            AnimationOptions::new(),
            Some(match direction {
                SemanticAffineLifecycleDirection::IntroduceFrom => {
                    PreparedAnimationLifecycle::Introduce(root)
                }
                SemanticAffineLifecycleDirection::RemoveTo => {
                    PreparedAnimationLifecycle::AffineRemove {
                        root,
                        target,
                        admitted,
                    }
                }
            }),
        )
    }

    /// Atomically introduce one detached leaf and activate its geometry reveal.
    pub(crate) fn declare_and_activate_create(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        self.require_create_root(root, target)?;
        self.require_create_target(store, target)?;
        let mut declaration = SemanticMutationTransaction::new();
        stage_animation_admissions(store, root, &[target.into()], &mut declaration)?;
        let animation = declaration.create_create_animation(target, options);
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            animation,
            AnimationOptions::new(),
            Some(PreparedAnimationLifecycle::Introduce(root)),
        )
    }

    /// Animate one leaf through Create's reveal channel with Uncreate defaults.
    ///
    /// A detached leaf is admitted in this declaration. A leaf already mounted directly at the
    /// execution root keeps that membership through its endpoint. Omitted options reverse the
    /// rate and remove the target; explicit `reverse_rate_function` and `remover` values are
    /// honored independently. Both forms share one transaction and one runtime activation.
    pub(crate) fn declare_and_activate_uncreate(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.declare_and_activate_composition(
            store,
            root,
            &SemanticCompositionRequest::Uncreate { target, options },
            AnimationOptions::new(),
        )
    }

    /// Atomically introduce flat parallel detached leaves with one shared reveal segment.
    ///
    /// Membership admission, all leaf declarations, the Parallel root, reveal tracks, and
    /// runtime publication are prepared together. Every target remains detached when checked;
    /// no target or wrapper-facing identity is committed if any leaf is invalid.
    pub(crate) fn declare_and_activate_create_parallel(
        &mut self,
        store: &mut SemanticStore,
        root: SemanticNodeId,
        children: &[(SemanticNodeId, AnimationOptions)],
        play_options: AnimationOptions,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.require_animation_declaration_context(store)?;
        let error_target = children.first().map(|(target, _)| *target).unwrap_or(root);
        self.require_create_root(root, error_target)?;
        if children.is_empty() {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target: error_target,
                error: ExecutionSessionCreateError::EmptyParallel,
            });
        }
        let mut targets = HashSet::with_capacity(children.len());
        for (target, _) in children {
            if !targets.insert(*target) {
                return Err(ExecutionSessionAnimationError::CreateTarget {
                    target: *target,
                    error: ExecutionSessionCreateError::DuplicateTarget,
                });
            }
            self.require_create_target(store, *target)?;
        }

        let mut declaration = SemanticMutationTransaction::new();
        let leaves = children
            .iter()
            .map(|(target, options)| declaration.create_create_animation(*target, *options))
            .collect::<Vec<_>>();
        let admissions = children
            .iter()
            .map(|(target, _)| (*target).into())
            .collect::<Vec<_>>();
        stage_animation_admissions(store, root, &admissions, &mut declaration)?;
        let animation_root = declaration.create_animation_composition(
            SemanticAnimationCompositionKind::Parallel,
            leaves,
            AnimationOptions::new(),
        );
        self.declare_and_activate_prepared_animation(
            store,
            declaration,
            animation_root,
            play_options,
            Some(PreparedAnimationLifecycle::Introduce(root)),
        )
    }

    fn require_create_root(
        &self,
        root: SemanticNodeId,
        error_target: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target: error_target,
                error: ExecutionSessionCreateError::RootIsNotInExecutionDomain,
            });
        }
        Ok(())
    }

    fn stage_fixed_method_family(
        &self,
        store: &SemanticStore,
        source: SemanticNodeId,
        appearance: MethodFamilyAppearance,
        options: AnimationOptions,
        admitted: &mut AnimationAdmissions,
    ) -> Result<(), ExecutionSessionAnimationError> {
        if options
            .path_arc
            .is_some_and(|arc| arc.abs() >= noon_core::MANIM_STRAIGHT_PATH_ARC_THRESHOLD)
        {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "table, graph, and owned-geometry method targets require a straight motion path"
                    .into(),
            ));
        }
        self.stage_detached_method_family(store, source, appearance, admitted)?;
        Ok(())
    }

    fn stage_detached_method_family(
        &self,
        store: &SemanticStore,
        source: SemanticNodeId,
        appearance: MethodFamilyAppearance,
        admitted: &mut AnimationAdmissions,
    ) -> Result<bool, ExecutionSessionAnimationError> {
        if self.reachability.is_reachable(source) {
            return Ok(false);
        }
        let invalid =
            |message: &str| ExecutionSessionAnimationError::InvalidComposition(message.into());
        let leaves = store.ordered_leaf_nodes(source).map_err(|error| {
            ExecutionSessionAnimationError::InvalidComposition(error.to_string())
        })?;
        // An unmounted group can already refer exclusively to live objects.
        // Preserve that animation's existing scope and painter order.
        if leaves
            .iter()
            .all(|&leaf| self.reachability.is_object_reachable(leaf))
        {
            if appearance != MethodFamilyAppearance::Ordinary {
                return Err(invalid(
                    "family animate requires the entire entering group to be detached",
                ));
            }
            return Ok(false);
        }
        if !crate::animation_request::is_method_family(store, source, appearance) {
            return Err(invalid(
                "detached family animate requires a group of planar vector shapes, plain text, or MathTex",
            ));
        }
        let nodes = store.ordered_authoring_nodes(source).map_err(|error| {
            ExecutionSessionAnimationError::InvalidComposition(error.to_string())
        })?;
        if self.lifecycle_targets_have_pending_updaters(store, nodes.iter().copied()) {
            return Err(invalid(
                "detached family animate does not support active updaters",
            ));
        }
        for id in nodes {
            let node = store.node(id).expect("validated family member");
            if node.is_scene_owned() || self.reachability.is_reachable(id) {
                return Err(invalid(
                    "family animate requires the entire entering group to be detached",
                ));
            }
            if node
                .semantic_object_state()
                .is_some_and(|state| !state.signal_bindings().is_empty())
            {
                return Err(invalid(
                    "detached family animate does not support reactive bindings",
                ));
            }
        }
        if !admitted.insert(source.into()) {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target: source,
                error: ExecutionSessionCreateError::DuplicateTarget,
            });
        }
        Ok(true)
    }

    /// Lifecycle admission is local to its target, not the scene's callback history.
    /// Ancestor updaters can own the same family presentation. Until target-updater
    /// suspension is supported, reject their nonempty current/future intervals too.
    /// Closed history is inert, and unrelated callback targets remain admissible.
    fn lifecycle_target_has_pending_updaters(
        &self,
        store: &SemanticStore,
        target: SemanticNodeId,
    ) -> bool {
        self.lifecycle_targets_have_pending_updaters(store, [target])
    }

    fn lifecycle_targets_have_pending_updaters(
        &self,
        store: &SemanticStore,
        targets: impl IntoIterator<Item = SemanticNodeId>,
    ) -> bool {
        let time = self.frame().time;
        let mut pending = targets.into_iter().collect::<Vec<_>>();
        let mut visited = HashSet::new();
        while let Some(target) = pending.pop() {
            if !visited.insert(target) {
                continue;
            }
            let Some(node) = store.node(target) else {
                continue;
            };
            if node.host_updaters().iter().any(|registration| {
                registration
                    .inactive_from()
                    .is_none_or(|end| end > time.max(registration.active_from()))
            }) {
                return true;
            }
            pending.extend_from_slice(node.parents());
        }
        false
    }

    fn require_create_target(
        &self,
        store: &SemanticStore,
        target: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        if self.lifecycle_target_has_pending_updaters(store, target) {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target,
                error: ExecutionSessionCreateError::RequiredCallbacksUnsupported,
            });
        }
        let state = store
            .semantic_object_state_checked(target)
            .map_err(|error| ExecutionSessionAnimationError::TargetState { target, error })?;
        if !state.signal_bindings().is_empty() {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target,
                error: ExecutionSessionCreateError::ReactiveBindingsUnsupported,
            });
        }
        let node = store
            .node(target)
            .expect("validated semantic object has a live node");
        if node.is_scene_owned()
            || node
                .parents()
                .iter()
                .any(|parent| self.reachability.is_reachable(*parent))
            || self.reachability.is_object_reachable(target)
        {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target,
                error: ExecutionSessionCreateError::TargetIsNotDetached,
            });
        }
        Ok(())
    }

    /// Return whether an Uncreate target needs admission at activation.
    ///
    /// The ordinary leaf subset deliberately accepts only the two existing lifecycle shapes:
    /// a completely detached leaf, or one live direct member of this root. In particular, an
    /// unmounted family edge is not silently treated as direct-leaf Uncreate support.
    fn require_uncreate_target(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Result<bool, ExecutionSessionAnimationError> {
        self.require_create_root(root, target)?;
        let direct_root_member = store
            .node(target)
            .is_some_and(|node| node.parents() == [root])
            && self.reachability.is_object_reachable(target);
        if direct_root_member {
            self.require_fade_target(store, root, target, SemanticFadeDirection::Out)?;
            return Ok(false);
        }
        self.require_create_target(store, target)?;
        Ok(true)
    }

    fn require_fade_target(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
    ) -> Result<(), ExecutionSessionAnimationError> {
        self.require_lifecycle_target_context(store, root, target)?;
        let node = store
            .node(target)
            .expect("validated semantic object has a live node");
        match direction {
            SemanticFadeDirection::In => {
                if node.is_scene_owned() || self.reachability.is_object_reachable(target) {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsNotDetached,
                    });
                }
            }
            SemanticFadeDirection::Out => {
                if node.parents().len() > 1 {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsAliased,
                    });
                }
                if node.parents() != [root] || !self.reachability.is_object_reachable(target) {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsNotDirectRootMember,
                    });
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_family_glyph_animation(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        operation: FamilyGlyphOperation,
        options: AnimationOptions,
        declaration: &mut SemanticMutationTransaction,
        admitted: &mut AnimationAdmissions,
        removals: &mut Vec<(SemanticNodeId, SemanticTransactionNodeRef)>,
    ) -> Result<noon_core::SemanticLocalNodeToken, ExecutionSessionAnimationError> {
        let node = store.node(target).ok_or_else(|| {
            ExecutionSessionAnimationError::InvalidComposition(
                "family glyph animation target does not exist".into(),
            )
        })?;
        let present = node.parents() == [root] && self.reachability.is_reachable(target);
        let (introducer, remover) = match operation {
            FamilyGlyphOperation::Write {
                reverse_member_order,
            } => (
                options.introducer.unwrap_or(!reverse_member_order),
                options.remover.unwrap_or(reverse_member_order),
            ),
            FamilyGlyphOperation::Reveal { reverse } => {
                if options.introducer.is_some_and(|value| value == reverse) {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "family Reveal introducer must match Create/Uncreate direction".into(),
                    ));
                }
                (!present, options.remover.unwrap_or(reverse))
            }
        };
        if matches!(operation, FamilyGlyphOperation::Reveal { reverse: false }) && present {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "family Create target must be detached".into(),
            ));
        }
        let leaves = self.require_family_fade_target(
            store,
            root,
            target,
            if introducer {
                SemanticFadeDirection::In
            } else {
                SemanticFadeDirection::Out
            },
        )?;
        let mut total = 0_u32;
        let mut surface_columns = matches!(operation, FamilyGlyphOperation::Reveal { .. })
            .then(BTreeMap::<usize, Vec<_>>::new);
        for leaf in &leaves {
            let state = store.semantic_object_state_checked(*leaf).map_err(|_| {
                ExecutionSessionAnimationError::InvalidComposition(
                    "family glyph animation requires ordinary leaves".into(),
                )
            })?;
            if let Some(columns) = &mut surface_columns {
                match state.surface_uv_cell() {
                    Some([u, _])
                        if state.spatial_material()
                            == noon_core::SemanticSpatialMaterial::CairoSurface =>
                    {
                        columns.entry(u).or_default().push(*leaf);
                    }
                    _ => surface_columns = None,
                }
            }
            let count = match state.content {
                noon_core::SemanticObjectContent::Geometry(_)
                    if matches!(operation, FamilyGlyphOperation::Reveal { .. }) =>
                {
                    1
                }
                noon_core::SemanticObjectContent::Text(handle) => {
                    let resource = store.text_resources().get(handle).ok_or_else(|| {
                        ExecutionSessionAnimationError::InvalidComposition(
                            "family glyph animation lost a Text resource".into(),
                        )
                    })?;
                    let members = noon_core::text_animation_members(resource)
                        .map(|members| members.len())
                        .map_err(|error| {
                            ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                        })?;
                    u32::try_from(members).map_err(|_| {
                        ExecutionSessionAnimationError::InvalidComposition(
                            "family glyph member count exceeds u32".into(),
                        )
                    })?
                }
                _ => {
                    return Err(ExecutionSessionAnimationError::InvalidComposition(
                        "family Write requires retained text leaves".into(),
                    ));
                }
            };
            total = total.checked_add(count).ok_or_else(|| {
                ExecutionSessionAnimationError::InvalidComposition(
                    "family glyph member count exceeds u32".into(),
                )
            })?;
        }
        if total == 0 && matches!(operation, FamilyGlyphOperation::Write { .. }) {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "family TextWrite requires at least one rendered member".into(),
            ));
        }
        if introducer && !admitted.insert(target.into()) {
            return Err(ExecutionSessionAnimationError::CreateTarget {
                target,
                error: ExecutionSessionCreateError::DuplicateTarget,
            });
        }
        if remover {
            removals.push((root, target.into()));
        }
        // A sampled Cairo surface is a lattice. All faces in one U column open
        // together, regardless of their order in the authored family.
        if let (Some(columns), FamilyGlyphOperation::Reveal { reverse }) =
            (surface_columns, operation)
        {
            let backwards = options.reverse_rate_function.unwrap_or(reverse);
            let linear = AnimationOptions::new().rate_func(RateFunction::Linear);
            let cell_options = AnimationOptions {
                lag_ratio: options.lag_ratio,
                path_arc: options.path_arc,
                ..linear.reverse_rate_function(backwards)
            };
            let mut sequence = Vec::with_capacity(columns.len());
            for cells in columns.into_values() {
                let children: Vec<_> = cells
                    .into_iter()
                    .map(|leaf| declaration.create_create_animation(leaf, cell_options))
                    .collect();
                sequence.push(declaration.create_animation_composition(
                    SemanticAnimationCompositionKind::Parallel,
                    children,
                    linear,
                ));
            }
            if backwards {
                sequence.reverse();
            }
            return Ok(declaration.create_animation_composition(
                SemanticAnimationCompositionKind::Sequence,
                sequence,
                AnimationOptions::new()
                    .run_time(options.run_time.unwrap_or(1.0))
                    .rate_func(options.rate_func.unwrap_or(noon_core::RateFunction::Smooth)),
            ));
        }
        let children = leaves
            .into_iter()
            .enumerate()
            .map(|(leaf_index, leaf)| {
                let family_member = noon_core::SemanticFamilyAnimationMember {
                    family: target,
                    leaf_index,
                };
                match operation {
                    FamilyGlyphOperation::Write {
                        reverse_member_order,
                    } => declaration.create_family_text_write_member_animation(
                        leaf,
                        reverse_member_order,
                        family_member,
                        options,
                    ),
                    FamilyGlyphOperation::Reveal { reverse } => declaration
                        .create_family_text_reveal_member_animation(
                            leaf,
                            reverse,
                            family_member,
                            options,
                        ),
                }
            })
            .collect::<Vec<_>>();
        Ok(declaration.create_animation_composition(
            SemanticAnimationCompositionKind::Parallel,
            children,
            AnimationOptions::new().rate_func(RateFunction::Linear),
        ))
    }

    fn require_family_fade_target(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticFadeDirection,
    ) -> Result<Vec<SemanticNodeId>, ExecutionSessionAnimationError> {
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::RootIsNotInExecutionDomain,
            });
        }
        if self.lifecycle_target_has_pending_updaters(store, target) {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::RequiredCallbacksUnsupported,
            });
        }
        let node = store.node(target).ok_or_else(|| {
            ExecutionSessionAnimationError::InvalidComposition(format!(
                "family fade target {target:?} does not exist"
            ))
        })?;
        if !matches!(node.kind(), noon_core::SemanticNodeKind::Family(_)) {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "family fade target must be a semantic family".into(),
            ));
        }
        match direction {
            SemanticFadeDirection::In => {
                if node.is_scene_owned() || self.reachability.is_reachable(target) {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsNotDetached,
                    });
                }
            }
            SemanticFadeDirection::Out => {
                if node.parents().len() > 1 {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsAliased,
                    });
                }
                if node.parents() != [root] || !self.reachability.is_reachable(target) {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsNotDirectRootMember,
                    });
                }
            }
        }
        let leaves = store.ordered_leaf_nodes(target).map_err(|error| {
            ExecutionSessionAnimationError::InvalidComposition(error.to_string())
        })?;
        if leaves.is_empty() {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "family fade requires at least one ordinary leaf".into(),
            ));
        }
        for leaf in &leaves {
            if self.lifecycle_target_has_pending_updaters(store, *leaf) {
                return Err(ExecutionSessionAnimationError::FadeTarget {
                    target: *leaf,
                    error: ExecutionSessionFadeError::RequiredCallbacksUnsupported,
                });
            }
            let state = store
                .semantic_object_state_checked(*leaf)
                .map_err(|error| ExecutionSessionAnimationError::TargetState {
                    target: *leaf,
                    error,
                })?;
            if !state.signal_bindings().is_empty() {
                return Err(ExecutionSessionAnimationError::FadeTarget {
                    target: *leaf,
                    error: ExecutionSessionFadeError::ReactiveBindingsUnsupported,
                });
            }
        }
        Ok(leaves)
    }

    fn require_present_draw_border_target(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        self.require_lifecycle_target_context(store, root, target)?;
        let node = store
            .node(target)
            .expect("validated DrawBorderThenFill target has a live node");
        let in_root = node.is_scene_owned()
            || node
                .parents()
                .iter()
                .any(|parent| *parent == root || self.reachability.is_reachable(*parent));
        if !in_root || !self.reachability.is_object_reachable(target) {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::TargetIsNotDirectRootMember,
            });
        }
        Ok(())
    }

    fn require_lifecycle_target_context(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        if !self.reachability.is_execution_root(root) {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::RootIsNotInExecutionDomain,
            });
        }
        if self.lifecycle_target_has_pending_updaters(store, target) {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::RequiredCallbacksUnsupported,
            });
        }
        let state = store
            .semantic_object_state_checked(target)
            .map_err(|error| ExecutionSessionAnimationError::TargetState { target, error })?;
        if !state.signal_bindings().is_empty() {
            return Err(ExecutionSessionAnimationError::FadeTarget {
                target,
                error: ExecutionSessionFadeError::ReactiveBindingsUnsupported,
            });
        }
        Ok(())
    }

    /// Return whether a lifecycle leaf needs a transaction-local root edge.
    /// An unmounted family's parent edge retains authoring identity but has no execution slot.
    fn require_affine_lifecycle_target(
        &self,
        store: &SemanticStore,
        root: SemanticNodeId,
        target: SemanticNodeId,
        direction: SemanticAffineLifecycleDirection,
    ) -> Result<bool, ExecutionSessionAnimationError> {
        self.require_lifecycle_target_context(store, root, target)?;
        let node = store
            .node(target)
            .expect("validated semantic object has a live node");
        let target_reachable = self.reachability.is_object_reachable(target);
        if !target_reachable && !node.is_scene_owned() {
            return Ok(true);
        }
        match direction {
            SemanticAffineLifecycleDirection::IntroduceFrom => {
                Err(ExecutionSessionAnimationError::FadeTarget {
                    target,
                    error: ExecutionSessionFadeError::TargetIsNotDetached,
                })
            }
            SemanticAffineLifecycleDirection::RemoveTo => {
                if node
                    .parents()
                    .iter()
                    .any(|parent| *parent != root && self.reachability.is_reachable(*parent))
                {
                    return Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsAliased,
                    });
                }
                if node.parents().contains(&root) && target_reachable {
                    Ok(false)
                } else {
                    Err(ExecutionSessionAnimationError::FadeTarget {
                        target,
                        error: ExecutionSessionFadeError::TargetIsNotDirectRootMember,
                    })
                }
            }
        }
    }

    fn require_animation_declaration_context(
        &self,
        store: &SemanticStore,
    ) -> Result<(), ExecutionSessionAnimationError> {
        if self.pending_callback.is_some() {
            return Err(ExecutionSessionAnimationError::RequiredCallbackPending);
        }
        if self.pending_segment_completion.is_some() {
            return Err(ExecutionSessionAnimationError::SegmentCompletionPending);
        }
        if self.translation_drag_active() {
            return Err(ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::TranslationDragActive,
            ));
        }
        if store.identity() != self.store_identity {
            return Err(ExecutionSessionAnimationError::ForeignSemanticStore);
        }
        let expected = self.publication_context().scene_revision();
        let actual = store.scene_revision();
        if actual != expected {
            return Err(ExecutionSessionAnimationError::StaleSceneRevision { expected, actual });
        }
        Ok(())
    }

    /// One shared activation rule for direct Transform and nested/ordinary
    /// compositions.  An absent glow exists only on the detached target until
    /// activation; the same semantic transaction reserves the real source's
    /// attachment generation at zero intensity before any execution track.
    ///
    /// Keep this in Rust staging (not the Python adapter or renderer). Failed
    /// preparation commits neither the new semantic identity nor a runtime row.
    fn stage_neutral_glow_attachment(
        &self,
        store: &SemanticStore,
        declaration: &mut SemanticMutationTransaction,
        source: SemanticNodeId,
        target_state: SemanticNodeId,
    ) -> Result<(), ExecutionSessionAnimationError> {
        let neutral = match (
            store.animation_effect_snapshot(source),
            store.animation_effect_snapshot(target_state),
        ) {
            (Ok(source_effects), Ok(target_effects)) if source_effects.is_empty() => {
                match target_effects.as_slice() {
                    [effect]
                        if effect.name.authored() == Some("glow")
                            && effect.definition.as_glow().is_some() =>
                    {
                        let destination = effect.definition.clone();
                        Some(
                            noon_core::EffectUpdate::default()
                                .intensity(0.0)
                                .apply_to(destination)
                                .map_err(|error| {
                                    ExecutionSessionAnimationError::InvalidComposition(
                                        error.to_string(),
                                    )
                                })?,
                        )
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(neutral) = neutral {
            declaration.create_effect(source, "glow", neutral);
        }
        Ok(())
    }

    fn stage_owned_method_target(
        &self,
        store: &SemanticStore,
        declaration: &mut SemanticMutationTransaction,
        source: SemanticNodeId,
        target_state: &noon_core::SemanticObjectState,
        interpolation: noon_core::SemanticTransformInterpolation,
        options: AnimationOptions,
    ) -> Result<noon_core::SemanticLocalNodeToken, ExecutionSessionAnimationError> {
        let target = declaration.create_node(SemanticNodeCreation::object(target_state.clone()));
        // These methods do not edit effects. Copy provenance marks parameters as
        // omitted, so method-target completion preserves their effective values.
        store
            .copy_effects_into(source, target, declaration)
            .map_err(|error| ExecutionSessionAnimationError::TargetState {
                target: source,
                error: error.into(),
            })?;
        Ok(declaration.create_transform_animation_with_interpolation(
            source,
            target,
            interpolation,
            true,
            options,
        ))
    }

    fn stage_animation_target_state(
        &self,
        store: &SemanticStore,
        declaration: &mut SemanticMutationTransaction,
        target: SemanticNodeId,
    ) -> Result<noon_core::SemanticLocalNodeToken, ExecutionSessionAnimationError> {
        let state = store
            .semantic_object_state_checked(target)
            .map_err(|error| ExecutionSessionAnimationError::TargetState { target, error })?
            .clone();
        let copy = declaration.create_node(SemanticNodeCreation::object(state));
        store
            .snapshot_effects_into(target, copy, declaration)
            .map_err(|error| ExecutionSessionAnimationError::TargetState {
                target,
                error: error.into(),
            })?;
        Ok(copy)
    }

    fn validate_indicate_options(
        &self,
        indication: IndicateOptions,
        options: AnimationOptions,
    ) -> Result<(), ExecutionSessionAnimationError> {
        let color = indication.color;
        if !indication.scale_factor.is_finite()
            || indication.scale_factor < 0.0
            || indication.scale_factor > f32::MAX as f64
            || !color.red.is_finite()
            || !color.green.is_finite()
            || !color.blue.is_finite()
            || !color.alpha.is_finite()
        {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "Indicate scale and color must be finite and representable".into(),
            ));
        }
        if !matches!(options.rate_func, None | Some(RateFunction::ThereAndBack))
            || options.path_arc.is_some()
            || options.reverse_rate_function == Some(true)
            || options.remover == Some(true)
            || options.introducer == Some(true)
        {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "restoring Indicate supports there-and-back timing without path or lifecycle overrides"
                    .into(),
            ));
        }
        Ok(())
    }

    fn stage_indicate_leaf(
        &self,
        target: SemanticNodeId,
        indication: IndicateOptions,
        scale_center: noon_core::SemanticVec3,
        options: AnimationOptions,
        declaration: &mut SemanticMutationTransaction,
    ) -> Result<noon_core::SemanticLocalNodeToken, ExecutionSessionAnimationError> {
        self.validate_indicate_options(indication, options)?;
        if !self.reachability.is_object_reachable(target) {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "Indicate requires an object already present in the execution domain".into(),
            ));
        }
        let mut leaf_options = options;
        leaf_options.rate_func = Some(RateFunction::ThereAndBack);
        Ok(declaration.create_indicate_animation(
            target,
            indication.scale_factor,
            indication.color,
            scale_center,
            leaf_options,
        ))
    }

    fn declare_and_activate_prepared_animation(
        &mut self,
        store: &mut SemanticStore,
        declaration: SemanticMutationTransaction,
        root: impl Into<SemanticTransactionNodeRef>,
        play_options: AnimationOptions,
        lifecycle: Option<PreparedAnimationLifecycle>,
    ) -> Result<ExecutionSegment, ExecutionSessionAnimationError> {
        self.prepare_animation_publication(
            store,
            declaration,
            root,
            play_options,
            lifecycle,
            ShaderPublicationPreparation::Publish(&[]),
        )
        .map(|segment| segment.expect("publishing an animation returns its segment"))
    }

    fn prepare_animation_publication(
        &mut self,
        store: &mut SemanticStore,
        mut declaration: SemanticMutationTransaction,
        root: impl Into<SemanticTransactionNodeRef>,
        play_options: AnimationOptions,
        lifecycle: Option<PreparedAnimationLifecycle>,
        preparation: ShaderPublicationPreparation<'_>,
    ) -> Result<Option<ExecutionSegment>, ExecutionSessionAnimationError> {
        let root = root.into();
        let callback_markers = match lifecycle.as_ref() {
            Some(PreparedAnimationLifecycle::Composition {
                callback_intervals, ..
            }) => callback_intervals.as_slice(),
            _ => &[],
        };
        // Finite host-callback children use this schedule-derived interval
        // preflight before the ordinary attachment and track preparation below.
        if !callback_markers.is_empty() {
            let (callback_timings, recovered_declaration) = {
                let preliminary = declaration.prepare(store).map_err(|error| {
                    ExecutionSessionAnimationError::AuthoredPublication(
                        ExecutionSessionPublicationError::Semantic(error),
                    )
                })?;
                let preliminary_schedule = lower_prepared_semantic_animation_schedule(
                    &preliminary,
                    &self.execution_index,
                    root,
                    self.runtime.frame().time,
                    play_options,
                )?;
                let timings = callback_markers.iter().map(|(marker, target, callback)| {
                    let marker: SemanticTransactionNodeRef = (*marker).into();
                    let wait = preliminary_schedule.waits().iter().find(|wait| wait.animation == marker)
                        .ok_or_else(|| ExecutionSessionAnimationError::InvalidComposition(
                            "callback interval marker is missing from the compiled composition schedule".into(),
                        ))?;
                    let start_alpha = wait.time_map.monotone_root_alpha(0.0).map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(format!(
                            "callback interval requires a monotone composition time map: {error}"
                        ))
                    })?;
                    let end_alpha = wait.time_map.monotone_root_alpha(1.0).map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(format!(
                            "callback interval requires a monotone composition time map: {error}"
                        ))
                    })?;
                    Ok((
                        *target,
                        *callback,
                        wait.timing.start_time + wait.timing.duration * start_alpha,
                        wait.timing.start_time + wait.timing.duration * end_alpha,
                    ))
                }).collect::<Result<Vec<_>, ExecutionSessionAnimationError>>()?;
                (timings, preliminary.into_transaction())
            };
            declaration = recovered_declaration;
            for (target, callback, active_from, inactive_from) in callback_timings {
                declaration.add_updater_interval_with_endpoint_policy(
                    target,
                    callback,
                    active_from,
                    inactive_from,
                    noon_core::SemanticUpdaterEndpointPolicy::InvokeAtEnd,
                    None,
                );
            }
        }
        let mut prepared = declaration.prepare(store).map_err(|error| {
            ExecutionSessionAnimationError::AuthoredPublication(
                ExecutionSessionPublicationError::Semantic(error),
            )
        })?;
        let mut schedule = lower_prepared_semantic_animation_schedule(
            &prepared,
            &self.execution_index,
            root,
            self.runtime.frame().time,
            play_options,
        )?;
        if lifecycle.is_none() {
            if schedule.leaves().iter().any(|leaf| {
                matches!(
                    leaf.payload,
                    PreparedSemanticScheduledAnimationPayload::Dissolve { .. }
                ) && (leaf.options.remover
                    || !leaf
                        .target
                        .existing()
                        .is_some_and(|owner| self.reachability.is_reachable(owner)))
            }) {
                return Err(ExecutionSessionAnimationError::InvalidComposition(
                    "Dissolve lifecycle requires a scene root".into(),
                ));
            }
            // The prepared payload lowerer also serves root-aware introducing
            // and removing activations. A generic existing declaration still
            // needs that lifecycle proof before it may change membership.
            if let Some(leaf) = schedule.leaves().iter().find(|leaf| {
                matches!(
                    leaf.payload,
                    PreparedSemanticScheduledAnimationPayload::Fade { .. }
                        | PreparedSemanticScheduledAnimationPayload::AffineLifecycle { .. }
                        | PreparedSemanticScheduledAnimationPayload::DrawBorderThenFill { .. }
                        | PreparedSemanticScheduledAnimationPayload::Create
                        | PreparedSemanticScheduledAnimationPayload::Add
                )
            }) {
                return Err(if let Some(animation) = leaf.animation.existing() {
                    SemanticAffineAnimationTrackError::UnsupportedLifecycle {
                        animation,
                        remover: leaf.options.remover,
                        introducer: leaf.options.introducer,
                    }
                    .into()
                } else {
                    PreparedSemanticAnimationLoweringError::UnsupportedLifecycle {
                        animation: leaf.animation,
                        remover: leaf.options.remover,
                        introducer: leaf.options.introducer,
                    }
                    .into()
                });
            }
        }
        let missing_glow = self.missing_glow_pulse_attachments(&prepared, &schedule)?;
        let mut temporary_glow = std::collections::BTreeSet::new();
        if !missing_glow.is_empty() {
            let mut declaration = prepared.into_transaction();
            let neutral = noon_core::Glow::new(noon_core::EffectUpdate::default().intensity(0.0))
                .expect("zero intensity is a valid neutral glow");
            let attachments = missing_glow
                .into_iter()
                .map(|owner| declaration.create_effect(owner, "glow", neutral))
                .collect::<Vec<_>>();
            prepared = declaration.prepare(store).map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Semantic(error),
                )
            })?;
            temporary_glow.extend(attachments.into_iter().map(|token| {
                prepared
                    .planned_node_id(token)
                    .expect("prepared temporary attachment has an allocator-proven identity")
            }));
            schedule = lower_prepared_semantic_animation_schedule(
                &prepared,
                &self.execution_index,
                root,
                self.runtime.frame().time,
                play_options,
            )?;
        }
        let missing_visibility = self.missing_dissolve_attachments(&prepared, &schedule)?;
        if !missing_visibility.is_empty() {
            let mut declaration = prepared.into_transaction();
            for (owner, mask) in missing_visibility {
                declaration.create_visibility_effect(owner, mask);
            }
            prepared = declaration.prepare(store).map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Semantic(error),
                )
            })?;
            schedule = lower_prepared_semantic_animation_schedule(
                &prepared,
                &self.execution_index,
                root,
                self.frame().time,
                play_options,
            )?;
        }
        let scalar_tracks = derive_prepared_scalar_animation_tracks(&prepared, &schedule)?;
        let prepared = prepared
            .with_scalar_signal_tracks(scalar_tracks)
            .map_err(|error| {
                ExecutionSessionAnimationError::AuthoredPublication(
                    ExecutionSessionPublicationError::Semantic(error),
                )
            })?;

        let input_temporary_glow = schedule
            .leaves()
            .iter()
            .filter_map(|leaf| {
                let (attachment, temporary) = self
                    .runtime
                    .transient_glow_attachment(leaf.execution_object_id)?;
                if !temporary {
                    return None;
                }
                let effect = prepared.store().semantic_effect_state(attachment).ok()?;
                let definition = effect.definition().as_glow()?;
                (Some(effect.owner()) == leaf.target.existing()
                    && effect.name() == Some("glow")
                    && definition.intensity() == 0.0)
                    .then_some(attachment)
            })
            .collect::<HashSet<_>>();
        let projection = lower_prepared_animation_activation(
            &prepared,
            schedule,
            &input_temporary_glow,
            |object| {
                let index = self.runtime.frame_index_for_object(object)?;
                let frame = self.runtime.frame();
                let row = frame.objects.get(index)?;
                Some(EffectiveAnimationProperties {
                    fill_paint: row.fill_paint.clone(),
                    effects: row.effects.clone(),
                    z_index: row.z_index,
                    transform: row.transform,
                    style: row.style,
                    appearance: row.appearance,
                    reveal: *frame.reveals.get(index)?,
                    world_transform: row.world_transform(),
                    camera_profile: row.camera_profile(),
                })
            },
        )?;
        let schedule = projection.schedule();

        let mut activation_tracks = projection.tracks().to_vec();
        let path_tracks =
            lower_prepared_path_motion_tracks(&prepared, schedule, &activation_tracks, |object| {
                if self.runtime.object_has_effective_driver(object) {
                    return None;
                }
                let index = self.runtime.frame_index_for_object(object)?;
                let frame = self.runtime.frame();
                let row = frame.objects.get(index)?;
                let bounds_center = self.runtime.effective_object_bounds(object)?.center();
                Some(noon_compile::PathMotionActivationProperties {
                    transform: row.transform,
                    bounds_center,
                })
            })?;
        activation_tracks.extend(path_tracks);

        let multiple_families = schedule.family_transforms().len() > 1;
        if multiple_families
            && schedule
                .family_transforms()
                .iter()
                .any(|family| !family.mode.is_structural())
        {
            return Err(ExecutionSessionAnimationError::InvalidComposition(
                "matching family Transform cannot compose with another family Transform".into(),
            ));
        }
        let (family_transform_tracks, derived_display_plan, family_replacement) = if let Some(
            family,
        ) =
            schedule.family_transforms().first()
        {
            match &family.mode {
                SemanticFamilyTransformMode::Structural
                | SemanticFamilyTransformMode::FixedTopology => {
                    let activation = prepare_family_transform_activations(
                        &prepared,
                        &self.execution_index,
                        schedule,
                        |object| {
                            let index = self.runtime.frame_index_for_object(object)?;
                            let frame = self.runtime.frame();
                            let row = frame.objects.get(index)?;
                            Some(EffectiveAnimationProperties {
                                fill_paint: row.fill_paint.clone(),
                                effects: row.effects.clone(),
                                z_index: row.z_index,
                                transform: row.transform,
                                style: row.style,
                                appearance: row.appearance,
                                reveal: *frame.reveals.get(index)?,
                                world_transform: row
                                    .spatial
                                    .as_deref()
                                    .map(|spatial| spatial.world),
                                camera_profile: row.camera_profile(),
                            })
                        },
                    )
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?;
                    // Only one family can publish a padding plan and reconcile
                    // its structure. Disjoint object and scalar tracks use the
                    // same completion without adding another structural plan.
                    if multiple_families
                        && activation.occurrences().iter().any(|occurrence| {
                            occurrence.source_padding || occurrence.target_padding
                        })
                    {
                        return Err(ExecutionSessionAnimationError::InvalidComposition(
                            "unequal-family Transform cannot share a play with another family Transform"
                                .into(),
                        ));
                    }
                    let mut members = HashSet::new();
                    for occurrence in activation.occurrences() {
                        if !members.insert(occurrence.source_execution_object_id)
                            && multiple_families
                        {
                            return Err(ExecutionSessionAnimationError::InvalidComposition(
                                "family Transforms cannot animate shared members in one activation"
                                    .into(),
                            ));
                        }
                    }
                    if schedule
                        .leaves()
                        .iter()
                        .any(|leaf| members.contains(&leaf.execution_object_id))
                    {
                        return Err(ExecutionSessionAnimationError::InvalidComposition(
                            "family Transform cannot compose with an animation of its members"
                                .into(),
                        ));
                    }
                    let channels = lower_prepared_family_transform_channels(&prepared, &activation)
                        .map_err(|error| {
                            ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                        })?;
                    let plan = family_transform::build_derived_family_transform_plan(
                        &self.runtime,
                        &channels,
                    )
                    .map_err(ExecutionSessionAnimationError::InvalidComposition)?;
                    (channels.stable_tracks().to_vec(), plan, None)
                }
                SemanticFamilyTransformMode::MatchingShapes
                | SemanticFamilyTransformMode::MatchingSourceKeys
                | SemanticFamilyTransformMode::MatchingMappedSourceKeys(_) => {
                    let mapped = matches!(
                        family.mode,
                        SemanticFamilyTransformMode::MatchingMappedSourceKeys(_)
                    );
                    if !mapped && !schedule.scalar_leaves().is_empty() {
                        return Err(ExecutionSessionAnimationError::InvalidComposition(
                            "matching family Transform does not yet compose with scalar leaves"
                                .into(),
                        ));
                    }
                    let activation = prepare_matching_family_transform_activation(
                        &prepared,
                        &self.execution_index,
                        family,
                        &activation_tracks,
                        |object| {
                            let index = self.runtime.frame_index_for_object(object)?;
                            let frame = self.runtime.frame();
                            let row = frame.objects.get(index)?;
                            Some(EffectiveAnimationProperties {
                                fill_paint: row.fill_paint.clone(),
                                effects: row.effects.clone(),
                                z_index: row.z_index,
                                transform: row.transform,
                                style: row.style,
                                appearance: row.appearance,
                                reveal: *frame.reveals.get(index)?,
                                world_transform: row
                                    .spatial
                                    .as_deref()
                                    .map(|spatial| spatial.world),
                                camera_profile: row.camera_profile(),
                            })
                        },
                    )
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?;
                    let payload = lower_prepared_matching_family_transform_payload(
                        &prepared,
                        &activation,
                        schedule.start_time(),
                    )
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })?;
                    let replacement_root = lifecycle
                            .as_ref()
                            .map(PreparedAnimationLifecycle::root)
                            .ok_or_else(|| {
                                ExecutionSessionAnimationError::InvalidComposition(
                                    "matching family Transform requires a root-aware completion boundary"
                                        .into(),
                                )
                            })?;
                    let plan = family_transform::build_matching_family_transform_plan(
                        self,
                        prepared.store(),
                        replacement_root,
                        &payload,
                        activation.matching().source_members(),
                    )
                    .map_err(ExecutionSessionAnimationError::InvalidComposition)?;
                    (
                        payload.stable_tracks().to_vec(),
                        plan,
                        Some((
                            replacement_root,
                            payload.source_root(),
                            payload.target_root(),
                            mapped,
                        )),
                    )
                }
            }
        } else {
            (Vec::new(), None, None)
        };

        let mut projection_enrollments = Vec::new();
        let mut runtime_enrollment_inputs = Vec::new();
        let mut prepared_execution_signals = HashMap::new();
        let mut seen_scalar_signals = HashSet::new();
        let mut newly_enrolled_signals = HashSet::new();
        for leaf in schedule.scalar_leaves() {
            if !seen_scalar_signals.insert(leaf.signal)
                || self
                    .reactive_projection
                    .execution_signal_id(leaf.signal)
                    .is_some()
            {
                continue;
            }
            let initial = match prepared
                .store()
                .semantic_signal_state(leaf.signal)
                .map_err(|error| {
                    ExecutionSessionAnimationError::AuthoredPublication(
                        ExecutionSessionPublicationError::Semantic(
                            noon_core::SemanticMutationTransactionError::Signal { index: 0, error },
                        ),
                    )
                })?
                .source()
            {
                noon_core::SemanticSignalSource::Input(noon_core::SemanticSignalValue::Scalar(
                    value,
                )) => lower_live_scalar_value(*value)?,
                _ => {
                    return Err(ReactiveError::NotInputSignal(
                        noon_compile::semantic_execution_signal_id(leaf.signal),
                    )
                    .into());
                }
            };
            let projection_enrollment = self
                .reactive_projection
                .prepare_input_signal_enrollment(leaf.signal, ReactiveValue::Scalar(initial))?
                .expect("fresh scalar signal produces one sparse enrollment");
            let execution = projection_enrollment.execution_signal();
            newly_enrolled_signals.insert(leaf.signal);
            prepared_execution_signals.insert(leaf.signal, execution);
            projection_enrollments.push(projection_enrollment);
            runtime_enrollment_inputs.push((execution, ReactiveValue::Scalar(initial)));
        }

        let scalar_timeline_entries =
            lower_prepared_scalar_signal_timeline_entries_with_resolver(&prepared, |signal| {
                self.reactive_projection
                    .execution_signal_id(signal)
                    .or_else(|| prepared_execution_signals.get(&signal).copied())
            })?;
        let handled_scalar_signals = scalar_timeline_entries
            .iter()
            .map(noon_compile::CompiledScalarSignalTimelineEntry::semantic_signal)
            .collect::<HashSet<_>>();
        let final_scalar_targets = schedule
            .scalar_leaves()
            .iter()
            .map(|leaf| (leaf.signal, leaf.target))
            .collect::<BTreeMap<_, _>>();
        let mut scalar_completions = BTreeMap::new();
        let mut checked_scalar_starts = HashSet::new();
        for entry in &scalar_timeline_entries {
            let noon_compile::CompiledScalarSignalTimelineEntry::Track(track) = entry else {
                continue;
            };
            if checked_scalar_starts.insert(track.semantic_signal())
                && !newly_enrolled_signals.contains(&track.semantic_signal())
            {
                let effective = self
                    .effective_signal_value(track.semantic_signal())
                    .cloned();
                if effective != Some(ReactiveValue::Scalar(track.from())) {
                    return Err(ExecutionSessionAnimationError::ScalarEffectiveValue {
                        signal: track.semantic_signal(),
                        authored: track.from(),
                        effective,
                    });
                }
            }
            scalar_completions.insert(
                track.semantic_signal(),
                ScalarSegmentCompletionEntry {
                    signal: track.semantic_signal(),
                    authored_endpoint: *final_scalar_targets
                        .get(&track.semantic_signal())
                        .expect("compiled scalar track retains one scheduled scalar leaf"),
                    runtime_endpoint: track.to(),
                    end_time: schedule.start_time() + schedule.run_time(),
                },
            );
        }
        let scalar_timeline = self
            .signal_timeline
            .prepare_append_batch(scalar_timeline_entries, schedule.start_time())?;
        let mut segment =
            ExecutionSegment::from_duration(projection.start_time(), projection.run_time())?;
        let mut next_track_id = self.next_activation_track_id;
        let track_capacity = activation_tracks
            .len()
            .saturating_add(family_transform_tracks.len());
        let mut definitions = Vec::with_capacity(track_capacity);
        let mut completions = Vec::with_capacity(track_capacity);
        let mut glow_pulse_attachments = BTreeMap::new();
        for track in &activation_tracks {
            let raw_id = next_track_id.ok_or(ExecutionSessionAnimationError::TrackIdExhausted)?;
            let track_id = TrackId::new(raw_id);
            let definition = track
                .with_track_id(track_id)
                .map_err(ExecutionSessionAnimationError::PreparedTrack)?;
            let end_time = execution_track_end_time(&definition)
                .map_err(ExecutionSessionAnimationError::PreparedTrack)?;
            glow_pulse::record_attachment_completion(
                &mut glow_pulse_attachments,
                track.target,
                &definition,
                &temporary_glow,
            );
            completions.push((
                track.target,
                track.completion.clone(),
                track.execution_object_id,
                track.property,
                track_id,
                end_time,
                false,
            ));
            definitions.push(definition);
            next_track_id = raw_id.checked_add(1);
        }
        for family_track in &family_transform_tracks {
            let track = &family_track.track;
            let raw_id = next_track_id.ok_or(ExecutionSessionAnimationError::TrackIdExhausted)?;
            let track_id = TrackId::new(raw_id);
            let definition = track
                .with_track_id(track_id)
                .map_err(ExecutionSessionAnimationError::PreparedTrack)?;
            let end_time = execution_track_end_time(&definition)
                .map_err(ExecutionSessionAnimationError::PreparedTrack)?;
            completions.push((
                track.target,
                track.completion.clone(),
                track.execution_object_id,
                track.property,
                track_id,
                end_time,
                family_track.retain_effective,
            ));
            definitions.push(definition);
            next_track_id = raw_id.checked_add(1);
        }

        glow_pulse::adopt_ordinary_parameter_tracks(&mut glow_pulse_attachments, &definitions);

        // Staged effect enrollment is not yet resident while this preflight
        // runs. Pass only the exact allocator-proven new attachment generations
        // of this prepared transaction; the combined publication still
        // validates the ordered attachments before AddTrack and commits atomically.
        let mut staged_effects = BTreeMap::new();
        let mut entering_scope_owners = std::collections::BTreeSet::new();
        entering_scope_owners.extend(
            prepared
                .family_appearance_scope_changes()
                .into_iter()
                .filter(|owner| prepared.has_family_appearance_target(*owner))
                .filter_map(|owner| owner.existing())
                .filter(|owner| {
                    prepared.store().node(*owner).is_some_and(|node| {
                        node.semantic_object_state().is_none() && node.family_style().is_some()
                    })
                }),
        );
        for mutation in prepared.candidate_mutations() {
            let noon_core::SemanticMutation::AddNode {
                token,
                creation:
                    SemanticNodeCreation::Effect {
                        owner,
                        definition,
                        name,
                        ..
                    },
            } = mutation
            else {
                continue;
            };
            if let (Some(owner), Some(attachment)) =
                (owner.existing(), prepared.planned_node_id(*token))
            {
                if let Some(object) = self
                    .execution_index
                    .execution_object_id(owner)
                    .filter(|object| self.runtime.contains_object(*object))
                {
                    let entry = staged_effects
                        .entry(object)
                        .or_insert_with(|| (Vec::new(), None));
                    entry.0.push(noon_compile::CompiledEffect {
                        attachment,
                        definition: definition.clone(),
                    });
                    if name.is_visibility() {
                        entry.1 = Some(attachment);
                    }
                } else if name.is_visibility()
                    && prepared.store().node(owner).is_some_and(|node| {
                        matches!(node.kind(), noon_core::SemanticNodeKind::Family(_))
                    })
                {
                    // The first family effect introduces its composed row in
                    // this same publication. Its tracks are checked against the
                    // prepared row by the final combined runtime transaction.
                    entering_scope_owners.insert(owner);
                }
            }
        }
        let staged_effects = staged_effects
            .into_iter()
            .map(|(object, (mut effects, visibility))| {
                // Candidate mutation order need not put private enrollment last;
                // the canonical role remains trailing in this derived column.
                if let Some(visibility) = visibility {
                    let index = effects
                        .iter()
                        .position(|effect| effect.attachment == visibility)
                        .expect("staged visibility enrollment");
                    let mask = effects.remove(index);
                    effects.push(mask);
                }
                noon_compile::CompiledEffectStack::new_with_visibility(effects, visibility)
                    .map(|effects| (object, effects))
                    .map_err(|error| {
                        ExecutionSessionAnimationError::InvalidComposition(error.to_string())
                    })
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let entering_effect_scopes = activation_tracks
            .iter()
            .filter(|track| {
                track
                    .target
                    .existing()
                    .is_some_and(|owner| entering_scope_owners.contains(&owner))
            })
            .map(|track| track.execution_object_id)
            .collect::<HashSet<_>>();
        let candidate_tracks = if !entering_effect_scopes.is_empty()
            || lifecycle
                .as_ref()
                .is_some_and(PreparedAnimationLifecycle::admits)
        {
            definitions
                .iter()
                .filter(|definition| {
                    self.runtime.contains_object(definition.object)
                        || (!entering_effect_scopes.contains(&definition.object)
                            && !lifecycle
                                .as_ref()
                                .is_some_and(PreparedAnimationLifecycle::admits))
                })
                .cloned()
                .collect::<Vec<_>>()
        } else {
            definitions.clone()
        };
        self.runtime
            .preflight_reconcilable_track_additions_with_staged_effects(
                &candidate_tracks,
                &staged_effects,
            )
            .map_err(ExecutionSessionAnimationError::Publication)?;

        // A Group method animation can change only family-owned metadata, such as
        // `set_color(..., family=False)`. That has no render track, but Manim
        // still applies the method target to the source when the animation ends.
        // Preserve a completion boundary so the staged family color is published.
        let has_family_color_completion = matches!(
            lifecycle.as_ref(),
            Some(PreparedAnimationLifecycle::Composition { family_colors, .. })
                if !family_colors.is_empty()
        );
        let has_family_style_completion = matches!(
            lifecycle.as_ref(),
            Some(PreparedAnimationLifecycle::Composition { family_styles, .. })
                if !family_styles.is_empty()
        );
        let (token, next_segment_sequence) = if definitions.is_empty()
            && projection.family_animations().is_empty()
            && scalar_completions.is_empty()
            && derived_display_plan.is_none()
            && family_replacement.is_none()
            && !has_family_color_completion
            && !has_family_style_completion
        {
            (None, self.next_segment_sequence)
        } else {
            let raw_sequence = self
                .next_segment_sequence
                .ok_or(ExecutionSessionAnimationError::SegmentSequenceExhausted)?;
            let token = ExecutionSegmentToken::new(
                self.runtime.runtime_identity(),
                ExecutionSegmentSequence::new(raw_sequence),
            );
            (Some(token), raw_sequence.checked_add(1))
        };

        let execution_prefix = definitions
            .into_iter()
            .map(ExecutionPatch::AddTrack)
            .chain(
                projection
                    .family_animations()
                    .iter()
                    .cloned()
                    .map(ExecutionPatch::AddFamilyAnimation),
            )
            .collect();
        let reactive_enrollment = if projection_enrollments.is_empty() {
            None
        } else {
            let runtime_enrollment = self
                .runtime
                .prepare_reactive_signal_enrollment_batch(&runtime_enrollment_inputs)?;
            Some(publication::PreparedReactiveEnrollmentBatch {
                projection_enrollments,
                runtime_enrollment,
            })
        };
        let prepared_effect_programs = match preparation {
            ShaderPublicationPreparation::Collect(programs) => {
                let publication = noon_compile::prepare_semantic_publication_with_scalar_timeline(
                    &prepared,
                    &self.execution_index,
                    &self.reachability,
                    &handled_scalar_signals,
                )
                .map_err(|error| {
                    ExecutionSessionAnimationError::AuthoredPublication(
                        ExecutionSessionPublicationError::Lowering(error),
                    )
                })?;
                self.validate_shader_view_profile(&prepared, &publication)
                    .map_err(ExecutionSessionAnimationError::AuthoredPublication)?;
                for program in publication.introduced_shader_programs() {
                    if !programs.contains(program) {
                        programs.push(program.clone());
                    }
                }
                return Ok(None);
            }
            ShaderPublicationPreparation::Publish(programs) => programs.to_vec(),
        };
        let result = self
            .apply_prepared_semantic_transaction_with_execution_contract(
                prepared,
                execution_prefix,
                publication::PreparedRuntimePublication {
                    prepared_effect_programs,
                    ..Default::default()
                },
                publication::SemanticPublicationPurpose::AuthoredMutation,
                Some(publication::PreparedScalarPublicationContract {
                    reactive_enrollment,
                    handled_signals: handled_scalar_signals,
                }),
                // Admissions can reorder the root even without a matching
                // family transform. Use the lifecycle's already validated scope;
                // the unrooted lowering guard remains unchanged.
                family_replacement
                    .map(|(root, _, _, _)| root)
                    .or_else(|| lifecycle.as_ref().map(PreparedAnimationLifecycle::root)),
            )
            .map_err(ExecutionSessionAnimationError::AuthoredPublication)?
            .0;
        self.commit_scalar_timeline_append(scalar_timeline);
        debug_assert!(match root {
            SemanticTransactionNodeRef::Existing(node) => store.node(node).is_some(),
            SemanticTransactionNodeRef::Pending(token) => result.resolve(token).is_some(),
        });
        let activation_scene_revision = self.publication_context().scene_revision();
        let family_transform_completion =
            schedule.family_transforms().first().and_then(|transform| {
                if transform.mode != SemanticFamilyTransformMode::Structural {
                    return None;
                }
                let source = resolve_committed_node(transform.source, &result);
                let target_state = resolve_committed_node(transform.target_state, &result);
                let source_count = store
                    .semantic_family_members_checked(source)
                    .expect("prepared family Transform source remains a family")
                    .len();
                let target_count = store
                    .semantic_family_members_checked(target_state)
                    .expect("prepared family Transform target remains a family")
                    .len();
                (source_count != target_count).then_some(UnequalFamilyTransformCompletion {
                    source,
                    target_state,
                })
            });

        // Only explicitly declared family method targets release root metadata.
        // Ordinary structural and matching Transform preserve source own color.
        let mut family_colors = std::collections::BTreeMap::new();
        if let Some(PreparedAnimationLifecycle::Composition {
            family_colors: staged,
            ..
        }) = lifecycle.as_ref()
        {
            family_colors.extend(staged.iter().copied());
        }
        let family_colors = family_colors.into_iter().collect();

        let mut family_styles = std::collections::BTreeMap::new();
        if let Some(PreparedAnimationLifecycle::Composition {
            family_styles: staged,
            ..
        }) = lifecycle.as_ref()
        {
            family_styles.extend(staged.iter().cloned());
        }
        let family_styles = family_styles.into_iter().collect();

        self.next_activation_track_id = next_track_id;
        self.derived_display_plan = derived_display_plan;
        self.derived_display_objects.clear();
        self.derived_display_expire_after_publication = false;
        if let Some(token) = token {
            let entries = completions
                .into_iter()
                .map(
                    |(
                        target,
                        completion,
                        execution_object,
                        property,
                        track,
                        end_time,
                        retain_effective,
                    )| {
                        SegmentCompletionEntry {
                            semantic_object: resolve_committed_node(target, &result),
                            completion,
                            execution_object,
                            property,
                            track,
                            end_time,
                            retain_effective,
                        }
                    },
                )
                .collect();
            segment = segment.with_completion_token(token);
            if let Some((root, source, target, target_admitted)) = family_replacement {
                segment = segment.with_family_replacement(root, source, target, target_admitted);
            }
            self.next_segment_sequence = next_segment_sequence;
            self.pending_segment_completion = Some(
                PendingSegmentCompletion::new(
                    token,
                    segment.end_time(),
                    activation_scene_revision,
                    PendingSegmentCompletionKind {
                        lifecycle_root: lifecycle.as_ref().map(|lifecycle| lifecycle.root()),
                        lifecycle_removals: match lifecycle.as_ref() {
                            Some(PreparedAnimationLifecycle::Composition { removals, .. }) => {
                                removals
                                    .iter()
                                    .map(|(root, target)| {
                                        (*root, resolve_committed_node(*target, &result))
                                    })
                                    .collect()
                            }
                            _ => lifecycle
                                .as_ref()
                                .and_then(|lifecycle| lifecycle.removal())
                                .into_iter()
                                .collect(),
                        },
                        family_transform: family_transform_completion,
                        family_colors,
                        family_styles,
                        object_entries: entries,
                        scalar_entries: scalar_completions.into_values().collect(),
                    },
                )
                .with_glow_pulse_attachments(glow_pulse_attachments),
            );
        }
        Ok(Some(segment))
    }

    /// Apply one native-reactive input using authoritative semantic signal identity.
    ///
    /// The execution VM key remains an internal lowering detail. Current native
    /// reactive values use the compact execution domain (`bool`, `f32`, `Vec2`);
    /// semantic structural/property mutation remains outside this method.
    pub fn set_reactive_input(
        &mut self,
        signal: SemanticNodeId,
        value: impl Into<ReactiveValue>,
    ) -> Result<&FrameState, ExecutionSessionInputError> {
        self.ensure_direct_input_ingress_available()?;
        if self.signal_timeline.has_history(signal) {
            return Err(ExecutionSessionInputError::TimelineOwnedSignal { signal });
        }
        if self.reactive_projection.is_native_owned(signal) {
            return Err(ExecutionSessionInputError::NativeOwnedSignal { signal });
        }
        let execution_signal = self
            .reactive_projection
            .execution_signal_id(signal)
            .ok_or(ExecutionSessionInputError::UnknownSemanticSignal(signal))?;
        self.apply_reactive_input_batch(vec![(execution_signal, value.into())])
    }

    /// Read the current effective value for one canonical semantic signal.
    pub fn effective_signal_value(&self, signal: SemanticNodeId) -> Option<&ReactiveValue> {
        let execution = self.reactive_projection.execution_signal_id(signal)?;
        self.runtime.reactive_value(execution)
    }

    pub const fn last_reactive_stats(&self) -> noon_runtime::ReactiveRuntimeStats {
        self.runtime.last_reactive_stats()
    }

    fn evaluate_signal_timeline(
        &mut self,
        time: f64,
        mode: ExecutionEvaluationMode,
    ) -> Result<&FrameState, EvaluationError> {
        let current = self.runtime.frame().time;
        let requires_seek = mode.requires_seek(current, time);
        if self.signal_timeline.is_empty() {
            match mode {
                ExecutionEvaluationMode::Evaluate => self.runtime.evaluate(time),
                ExecutionEvaluationMode::Seek => self.runtime.seek(time),
                ExecutionEvaluationMode::Advance => self.runtime.advance_to(time),
            }?;
            if requires_seek {
                self.pointer_selection.reset();
                self.pointer_frame_damage.invalidate();
                self.inspection.clear_indications();
            } else {
                self.reconcile_pointer_selection();
            }
            return Ok(self.runtime.frame());
        }
        if !requires_seek && self.signal_timeline.is_coherent_at(current, time) {
            return Ok(self.runtime.frame());
        }
        let preview = if requires_seek {
            self.signal_timeline.preview_seek(time)
        } else {
            self.signal_timeline.preview(current, time)
        };
        if requires_seek {
            self.runtime.seek_with_scalar_timeline(&preview)?;
        } else {
            self.runtime.advance_to_with_scalar_timeline(&preview)?;
        }
        self.signal_timeline.commit(preview);
        if requires_seek {
            self.pointer_selection.reset();
            self.pointer_frame_damage.invalidate();
            self.inspection.clear_indications();
        } else {
            self.reconcile_pointer_selection();
        }
        Ok(self.runtime.frame())
    }

    /// Resolve an authoritative semantic object identity to its stable execution key.
    /// The key survives detachment so the same semantic handle can reactivate its
    /// retained execution row; use scene membership APIs to query current presence.
    pub fn execution_object_id(&self, node: SemanticNodeId) -> Option<ObjectId> {
        self.execution_index.execution_object_id(node)
    }

    pub(crate) fn semantic_object_is_reachable(&self, node: SemanticNodeId) -> bool {
        self.reachability.is_object_reachable(node)
    }
}

fn lower_live_scalar_value(value: f64) -> Result<f32, ExecutionSessionAnimationError> {
    if !value.is_finite() || value.abs() > f32::MAX as f64 {
        return Err(ExecutionSessionAnimationError::ReactiveEnrollment(
            ReactiveError::NonFiniteValue(noon_core::SignalId::new(0)),
        ));
    }
    Ok(value as f32)
}

/// Match completion reconciliation to the timing installed in the compiled plan.
/// Continuous tracks retain their root interval; mapped discrete tracks collapse
/// to the one compiler-derived instant event before entering the runtime.
fn execution_track_end_time(definition: &TrackDefinition) -> Result<f64, TimelineError> {
    let timing = noon_core::resolve_track_timing(definition)?;
    Ok(timing.start_time + timing.duration)
}

#[cfg(test)]
mod tests {
    use noon_core::{
        AnimationOptions, NativeEventOccurrence, NativeEventSource, NativeInputRuntimeError,
        NativeInputValue, NativeStateSource, RateFunction, SemanticMutationTransaction,
        SemanticObjectProperty, SemanticObjectRole, SemanticObjectState, SemanticSignalExpr,
        SemanticVec3, StoredGeometry, TrackTiming, Vec2,
    };
    use noon_runtime::TimelineWakeState;

    use super::input::NATIVE_EVENT_SEQUENCE_WRAP;
    use super::*;

    fn linear_second() -> AnimationOptions {
        AnimationOptions::new()
            .run_time(1.0)
            .rate_func(RateFunction::Linear)
    }

    fn camera_state(center: Vec2, height: f32) -> SemanticObjectState {
        let mut state = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: Vec2::new(height * 16.0 / 9.0, height),
        });
        state.transform.translation = SemanticVec3::new(center.x as f64, center.y as f64, 0.0);
        state.set_role(SemanticObjectRole::Camera2D);
        state
    }

    #[test]
    fn semantic_family_sessions_isolate_camera_objects_and_reactive_state() {
        let mut store = SemanticStore::new();
        let left_root = store.insert_family();
        let right_root = store.insert_family();
        let left_camera = store.insert_semantic_object(camera_state(Vec2::new(-2.0, 0.0), 4.0));
        let right_camera = store.insert_semantic_object(camera_state(Vec2::new(3.0, 1.0), 6.0));
        let shared =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        let signal = store.insert_semantic_input_signal(0.4_f64).unwrap();
        store
            .bind_semantic_signal(signal, shared, SemanticObjectProperty::ObjectOpacity)
            .unwrap();
        for (root, camera) in [(left_root, left_camera), (right_root, right_camera)] {
            store.add_semantic_family_member(root, camera).unwrap();
            store.add_semantic_family_member(root, shared).unwrap();
        }
        let mut left = ExecutionSession::from_semantic_root(&store, left_root).unwrap();
        let right = ExecutionSession::from_semantic_root(&store, right_root).unwrap();
        assert_eq!(left.frame().objects.len(), 2);
        assert_eq!(right.frame().objects.len(), 2);
        assert_eq!(left.execution_object_id(right_camera), None);
        assert_eq!(right.execution_object_id(left_camera), None);
        assert_eq!(
            left.execution_object_id(shared),
            right.execution_object_id(shared)
        );
        assert_eq!(
            left.camera().unwrap(),
            Camera2DState {
                center: Vec2::new(-2.0, 0.0),
                height: 4.0
            }
        );
        assert_eq!(
            right.camera().unwrap(),
            Camera2DState {
                center: Vec2::new(3.0, 1.0),
                height: 6.0
            }
        );
        left.set_reactive_input(signal, 0.8_f32).unwrap();
        assert_eq!(left.frame().objects[1].style.opacity, 0.8);
        assert_eq!(right.frame().objects[1].style.opacity, 0.4);
        assert_eq!(store.scene_roots().count(), 0);
        // Existing all-roots consumers still see the store's actual attached roots.
        assert!(ExecutionSession::from_semantic_store(&store)
            .unwrap()
            .frame()
            .objects
            .is_empty());
    }

    #[test]
    fn semantic_store_runs_through_typed_session_into_renderer_facing_changes() {
        let mut store = SemanticStore::new();
        let signal = store.insert_semantic_input_signal(0.4_f64).unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 2.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(signal, object, SemanticObjectProperty::ObjectOpacity)
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let execution_object = session.execution_object_id(object).unwrap();
        let initial_publication = session.publication_context();

        assert_eq!(session.frame().objects.len(), 1);
        assert_eq!(session.frame().objects[0].id, execution_object);
        assert_eq!(session.frame().objects[0].style.opacity, 0.4);
        assert_eq!(session.camera().unwrap(), Camera2DState::default());

        session.take_frame_changes();
        session.set_reactive_input(signal, 0.7_f32).unwrap();
        let reactive_publication = session.publication_context();

        assert_eq!(session.frame().objects[0].style.opacity, 0.7);
        assert_eq!(session.take_frame_changes().object_indices(), &[0]);
        assert_eq!(
            reactive_publication.scene_revision(),
            initial_publication.scene_revision()
        );
        assert_eq!(
            reactive_publication.execution_revision(),
            initial_publication.execution_revision()
        );
        assert_eq!(
            reactive_publication.frame_epoch(),
            initial_publication.frame_epoch().checked_next().unwrap()
        );

        session.set_reactive_input(signal, 0.7_f32).unwrap();
        assert_eq!(session.publication_context(), reactive_publication);

        session.seek(1.25).unwrap();
        let timeline_publication = session.publication_context();
        assert_eq!(session.frame().time, 1.25);
        assert_eq!(session.frame().objects[0].style.opacity, 0.7);
        assert_eq!(
            timeline_publication.scene_revision(),
            reactive_publication.scene_revision()
        );
        assert_eq!(
            timeline_publication.execution_revision(),
            reactive_publication.execution_revision()
        );
        assert_eq!(
            timeline_publication.frame_epoch(),
            reactive_publication.frame_epoch().checked_next().unwrap()
        );
    }

    #[test]
    fn viewport_query_maps_slots_to_painter_order_and_refits_local_changes() {
        let mut store = SemanticStore::new();
        let moving = store
            .insert_semantic_input_signal(SemanticVec3::new(0.0, 0.0, 0.0))
            .unwrap();
        let mut left_state = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.5 });
        left_state.transform.translation = SemanticVec3::new(-10.0, 0.0, 0.0);
        let left = store.insert_semantic_object(left_state);
        let middle =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 0.5,
            }));
        let top = store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
            radius: 0.25,
        }));
        for object in [left, middle, top] {
            store.attach_to_scene(object).unwrap();
        }
        store
            .bind_semantic_signal(moving, middle, SemanticObjectProperty::Translation)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let viewport = Rect::new(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0));

        let initial = session.query_viewport(viewport);
        assert_eq!(initial.object_indices(), &[1, 2]);
        assert_eq!(initial.spatial_stats().results, 2);

        session
            .set_reactive_input(moving, Vec2::new(20.0, 0.0))
            .unwrap();
        let moved = session.query_viewport(viewport);
        assert_eq!(moved.object_indices(), &[2]);
        assert_eq!(session.last_spatial_update_stats().full_rebuilds, 0);
        assert_eq!(session.last_spatial_update_stats().leaves_upserted, 1);
    }

    #[test]
    fn wake_state_separates_one_pending_frame_from_static_completion() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();

        let wake = session.wake_state();
        assert!(wake.frame_pending());
        assert_eq!(wake.timeline(), TimelineWakeState::Quiescent);
        assert!(!wake.is_quiescent());

        session.take_frame_changes();
        assert!(session.wake_state().is_quiescent());
    }

    #[test]
    fn activated_animation_requests_continuous_frames_until_endpoint() {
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
        session.take_frame_changes();

        let segment = session
            .activate_animation_segment(&mut store, animation, linear_second())
            .unwrap();
        assert_eq!(
            session.wake_state().timeline(),
            TimelineWakeState::Continuous
        );
        assert!(session.has_replay_timeline_work());

        session.seek(1.0).unwrap();
        assert_eq!(
            session.wake_state().timeline(),
            TimelineWakeState::Quiescent
        );
        assert!(!session.segment_state(segment).is_complete());
        session.complete_segment(&mut store, segment).unwrap();
        assert!(session.segment_state(segment).is_complete());
    }

    #[test]
    fn animation_activation_returns_resolved_continuation_segment() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(6.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(
                object,
                target,
                AnimationOptions::new().run_time(4.0),
            )
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.seek(3.0).unwrap();
        session.take_frame_changes();

        let segment = session
            .activate_animation_segment(
                &mut store,
                animation,
                AnimationOptions::new()
                    .run_time(1.5)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        assert_eq!(segment.start_time(), 3.0);
        assert_eq!(segment.duration(), 1.5);
        assert_eq!(segment.end_time(), 4.5);
        assert_eq!(session.bounded_realtime_target(4.0), 4.0);
        assert_eq!(session.bounded_realtime_target(100.0), 4.5);
        assert_eq!(
            session.segment_state(segment).timeline(),
            TimelineWakeState::Continuous
        );

        session.advance_segment_to(segment, 100.0).unwrap();
        assert_eq!(session.frame().time, 4.5);
        assert!(!session.segment_state(segment).is_complete());
        session.complete_segment(&mut store, segment).unwrap();
        assert!(session.segment_state(segment).is_complete());
        assert_eq!(session.frame().objects[0].transform.translation.x, 6.0);
        assert_eq!(session.bounded_realtime_target(100.0), 100.0);
        session.advance_to(4.5441).unwrap();
        assert_eq!(session.frame().time, 4.5441);
    }

    #[test]
    fn bounded_realtime_target_crosses_internal_sequence_endpoint_but_clamps_at_continuation_end() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();

        let mut first_state = store.semantic_object_state_checked(object).unwrap().clone();
        first_state.transform.translation.x = 2.0;
        let first_target = store.insert_semantic_object(first_state);
        let first = store
            .insert_semantic_transform_animation(
                object,
                first_target,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();

        let second_object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(second_object).unwrap();
        let mut second_state = store
            .semantic_object_state_checked(second_object)
            .unwrap()
            .clone();
        second_state.transform.translation.x = 6.0;
        let second_target = store.insert_semantic_object(second_state);
        let second = store
            .insert_semantic_transform_animation(
                second_object,
                second_target,
                AnimationOptions::new()
                    .run_time(2.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        let sequence = store
            .insert_semantic_sequence_animation(&[first, second], AnimationOptions::new())
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let segment = session
            .activate_animation_segment(&mut store, sequence, AnimationOptions::new())
            .unwrap();
        assert_eq!(segment.start_time(), 0.0);
        assert_eq!(segment.end_time(), 3.0);

        // The first child's endpoint at t=1 is internal to this continuation.
        // Realtime may sample past it, but its final sample is bounded by t=3.
        assert_eq!(session.bounded_realtime_target(2.0), 2.0);
        assert_eq!(session.bounded_realtime_target(100.0), 3.0);

        // Explicit timeline operations retain their historical unbounded and
        // reverse-seek semantics; only realtime host samples use this bound.
        session.advance_to(3.25).unwrap();
        assert_eq!(session.frame().time, 3.25);
        session.seek(0.5).unwrap();
        assert_eq!(session.frame().time, 0.5);
    }

    #[test]
    fn generic_activation_rejects_predeclared_lifecycle_without_publication() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let animation = store
            .insert_semantic_fade_animation(
                object,
                SemanticFadeDirection::Out,
                AnimationOptions::new(),
            )
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.take_frame_changes();
        let before = session.publication_context();

        assert_eq!(
            session.activate_animation_segment(&mut store, animation, linear_second()),
            Err(ExecutionSessionAnimationError::Payload(
                SemanticAffineAnimationTrackError::UnsupportedLifecycle {
                    animation,
                    remover: true,
                    introducer: false,
                }
            ))
        );
        assert_eq!(session.publication_context(), before);
        assert!(session.pending_segment_token().is_none());
        assert!(session.take_frame_changes().is_empty());
    }

    #[test]
    fn prepared_fade_rejects_a_root_outside_the_execution_domain() {
        let mut store = SemanticStore::new();
        let execution_root = store.insert_family();
        let other_root = store.insert_family();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store
            .add_semantic_family_member(execution_root, object)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_root(&store, execution_root).unwrap();
        session.take_frame_changes();
        let before = session.publication_context();

        assert_eq!(
            session.declare_and_activate_fade(
                &mut store,
                other_root,
                object,
                SemanticFadeDirection::Out,
                linear_second(),
            ),
            Err(ExecutionSessionAnimationError::FadeTarget {
                target: object,
                error: ExecutionSessionFadeError::RootIsNotInExecutionDomain,
            })
        );
        assert_eq!(session.publication_context(), before);
        assert!(session.pending_segment_token().is_none());
        assert!(session.take_frame_changes().is_empty());
        assert_eq!(store.node(object).unwrap().parents(), &[execution_root]);
    }

    #[test]
    fn animation_segment_overflow_fails_before_publication() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut target_state = store.semantic_object_state_checked(object).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(2.0, 0.0, 0.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.seek(f64::MAX).unwrap();
        session.take_frame_changes();
        let before = session.frame().clone();

        assert_eq!(
            session.activate_animation_segment(&mut store, animation, linear_second()),
            Err(ExecutionSessionAnimationError::Segment(
                ExecutionSegmentError::EndTimeOverflow {
                    start_time: f64::MAX,
                    duration: 1.0,
                }
            ))
        );
        assert_eq!(session.frame(), &before);
        assert!(session.wake_state().is_quiescent());
    }

    #[test]
    fn native_sampled_source_reaches_runtime_without_exposing_signal_identity() {
        let mut store = SemanticStore::new();
        let signal = store.insert_semantic_input_signal(0.25_f64).unwrap();
        let source = NativeStateSource::Control {
            name: "opacity".to_owned(),
        };
        store
            .bind_semantic_native_state_input(signal, source.clone())
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(signal, object, SemanticObjectProperty::ObjectOpacity)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();

        let before = session.frame().clone();
        let publication = session.publication_context();
        assert_eq!(
            session.set_reactive_input(signal, 0.9_f32),
            Err(ExecutionSessionInputError::NativeOwnedSignal { signal })
        );
        assert_eq!(session.frame(), &before);
        assert_eq!(session.publication_context(), publication);

        session.take_frame_changes();
        session
            .set_native_state_input(source, NativeInputValue::Scalar(0.8))
            .unwrap();
        assert_eq!(session.frame().objects[0].style.opacity, 0.8);
        assert_eq!(session.take_frame_changes().object_indices(), &[0]);
    }

    #[test]
    fn native_sampled_source_validates_value_before_runtime_mutation() {
        let mut store = SemanticStore::new();
        let signal = store
            .insert_semantic_input_signal(SemanticVec3::new(0.0, 0.0, 0.0))
            .unwrap();
        store
            .bind_semantic_native_state_input(signal, NativeStateSource::ViewportSize)
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(signal, object, SemanticObjectProperty::Translation)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let before = session.frame().clone();

        assert!(matches!(
            session.set_native_state_input(
                NativeStateSource::ViewportSize,
                NativeInputValue::Scalar(1.0),
            ),
            Err(ExecutionSessionInputError::NativeInput(
                NativeInputRuntimeError::TypeMismatch { .. }
            ))
        ));
        assert_eq!(session.frame(), &before);
    }

    #[test]
    fn native_discrete_events_are_ordered_and_never_coalesced() {
        let mut store = SemanticStore::new();
        let signal = store.insert_semantic_input_signal(0.0_f64).unwrap();
        let source = NativeEventSource::KeyPress {
            code: "Space".to_owned(),
        };
        store
            .bind_semantic_native_event_input(signal, source.clone())
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(signal, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();

        session
            .emit_native_event(NativeEventOccurrence::new(10, source.clone()))
            .unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 1.0);
        session
            .emit_native_event(NativeEventOccurrence::new(11, source.clone()))
            .unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 2.0);

        assert_eq!(
            session.emit_native_event(NativeEventOccurrence::new(11, source)),
            Err(ExecutionSessionInputError::NativeEventOutOfOrder {
                previous: 11,
                next: 11,
            })
        );
        assert_eq!(session.frame().objects[0].transform.rotation, 2.0);
    }

    #[test]
    fn native_discrete_event_counter_matches_existing_bounded_wrap_convention() {
        let mut store = SemanticStore::new();
        let signal = store
            .insert_semantic_input_signal(NATIVE_EVENT_SEQUENCE_WRAP)
            .unwrap();
        let source = NativeEventSource::PointerDown { button: 0 };
        store
            .bind_semantic_native_event_input(signal, source.clone())
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(signal, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();

        session
            .emit_native_event(NativeEventOccurrence::new(0, source))
            .unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 0.0);
    }

    #[test]
    fn canonical_camera_is_derived_from_effective_runtime_transform() {
        let mut store = SemanticStore::new();
        let camera = store.insert_semantic_object(camera_state(Vec2::new(1.0, 2.0), 8.0));
        store.attach_to_scene(camera).unwrap();

        let mut target_state = store.semantic_object_state_checked(camera).unwrap().clone();
        target_state.transform.translation = SemanticVec3::new(5.0, -2.0, 0.0);
        target_state.transform.scale = SemanticVec3::new(1.0, 0.5, 1.0);
        let target = store.insert_semantic_object(target_state);
        let animation = store
            .insert_semantic_transform_animation(camera, target, AnimationOptions::new())
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        assert_eq!(
            session.camera().unwrap(),
            Camera2DState {
                center: Vec2::new(1.0, 2.0),
                height: 8.0,
            }
        );

        session
            .activate_animation_segment(&mut store, animation, linear_second())
            .unwrap();
        session.seek(0.5).unwrap();
        assert_eq!(
            session.camera().unwrap(),
            Camera2DState {
                center: Vec2::new(3.0, 0.0),
                height: 6.0,
            }
        );
    }

    #[test]
    fn animation_activation_rejects_an_unpublished_semantic_revision() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let target =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        let animation = store
            .insert_semantic_transform_animation(object, target, AnimationOptions::new())
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.take_frame_changes();
        let context = session.publication_context();
        let frame = session.frame().clone();
        let mut transaction = noon_core::SemanticMutationTransaction::new();
        transaction.set_property(object, SemanticObjectProperty::ObjectOpacity, 0.5_f64);
        transaction.apply(&mut store).unwrap();

        assert_eq!(
            session.activate_animation_segment(&mut store, animation, linear_second()),
            Err(ExecutionSessionAnimationError::StaleSceneRevision {
                expected: context.scene_revision(),
                actual: store.scene_revision(),
            })
        );
        assert_eq!(session.publication_context(), context);
        assert_eq!(session.frame(), &frame);
        assert!(session.take_frame_changes().is_empty());
    }

    #[test]
    fn execution_vm_signal_identity_does_not_escape_the_session_surface() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        assert_eq!(
            session.set_reactive_input(object, 1.0_f32),
            Err(ExecutionSessionInputError::UnknownSemanticSignal(object))
        );
    }

    #[test]
    fn canonical_scalar_track_drives_binding_before_publication_and_rejects_direct_input() {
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
        let mut transaction = SemanticMutationTransaction::new();
        transaction.add_scalar_signal_track(
            tracker,
            0.0,
            4.0,
            TrackTiming::new(0.0, 2.0, RateFunction::Linear),
        );
        transaction.apply(&mut store).unwrap();

        assert_eq!(
            store.semantic_input_scalar_value_at(tracker, 1.0).unwrap(),
            2.0
        );
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.evaluate(0.0).unwrap();
        assert_eq!(
            session.effective_signal_value(tracker),
            Some(&ReactiveValue::Scalar(0.0))
        );
        session.advance_to(1.0).unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 2.0);
        assert_eq!(
            session.effective_signal_value(tracker),
            Some(&ReactiveValue::Scalar(2.0))
        );
        assert_eq!(session.last_reactive_stats().bindings_invalidated, 1);

        let context = session.publication_context();
        session.advance_to(1.0).unwrap();
        assert_eq!(session.publication_context(), context);
        assert_eq!(
            session.set_reactive_input(tracker, 9.0_f32),
            Err(ExecutionSessionInputError::TimelineOwnedSignal { signal: tracker })
        );
        assert_eq!(session.publication_context(), context);

        session.advance_to(2.0).unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 4.0);
        session.seek(0.5).unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 1.0);
    }

    #[test]
    fn scalar_track_gaps_and_rewind_use_the_shared_execution_schedule() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let tracker = store.insert_semantic_input_signal(0.0_f64).unwrap();
        let external = store.insert_semantic_input_signal(0.25_f64).unwrap();
        store
            .bind_semantic_signal(tracker, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        store
            .bind_semantic_signal(external, object, SemanticObjectProperty::ObjectOpacity)
            .unwrap();
        let mut transaction = SemanticMutationTransaction::new();
        transaction.add_scalar_signal_track(
            tracker,
            0.0,
            1.0,
            TrackTiming::new(0.0, 1.0, RateFunction::Linear),
        );
        transaction.add_scalar_signal_track(
            tracker,
            1.0,
            2.0,
            TrackTiming::new(2.0, 1.0, RateFunction::Linear),
        );
        transaction.apply(&mut store).unwrap();
        let mut forward = ExecutionSession::from_semantic_store(&store).unwrap();
        let mut direct = ExecutionSession::from_semantic_store(&store).unwrap();
        forward.set_reactive_input(external, 0.75_f32).unwrap();
        direct.set_reactive_input(external, 0.75_f32).unwrap();
        for (time, value) in [
            (0.0, 0.0),
            (0.5, 0.5),
            (1.0, 1.0),
            (1.5, 1.0),
            (2.0, 1.0),
            (2.5, 1.5),
            (3.0, 2.0),
            (4.0, 2.0),
        ] {
            forward.advance_to(time).unwrap();
            direct.seek(time).unwrap();
            assert_eq!(
                forward.effective_signal_value(tracker),
                Some(&ReactiveValue::Scalar(value))
            );
            assert_eq!(
                direct.effective_signal_value(tracker),
                forward.effective_signal_value(tracker)
            );
            assert_eq!(forward.frame().objects[0].transform.rotation, value);
            assert_eq!(direct.frame().objects[0], forward.frame().objects[0]);
            assert_eq!(forward.frame().objects[0].style.opacity, 0.75);
        }
        forward.seek(1.5).unwrap();
        assert_eq!(
            forward.effective_signal_value(tracker),
            Some(&ReactiveValue::Scalar(1.0))
        );
        assert_eq!(forward.frame().objects[0].transform.rotation, 1.0);
        let before = forward.publication_context();
        assert_eq!(
            forward.set_reactive_input(tracker, 9.0_f32),
            Err(ExecutionSessionInputError::TimelineOwnedSignal { signal: tracker })
        );
        assert_eq!(forward.publication_context(), before);
        assert_eq!(forward.frame().objects[0].style.opacity, 0.75);
    }

    #[test]
    fn scalar_track_active_at_zero_is_present_in_initial_coherent_frame() {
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
        let mut transaction = SemanticMutationTransaction::new();
        transaction.add_scalar_signal_track(
            tracker,
            0.0,
            4.0,
            TrackTiming::new(-1.0, 2.0, RateFunction::Linear),
        );
        transaction.apply(&mut store).unwrap();

        let session = ExecutionSession::from_semantic_store(&store).unwrap();
        assert_eq!(session.frame().time, 0.0);
        assert_eq!(session.frame().objects[0].transform.rotation, 2.0);
        assert_eq!(
            session.effective_signal_value(tracker),
            Some(&ReactiveValue::Scalar(2.0))
        );
        assert_eq!(
            session.wake_state().timeline(),
            TimelineWakeState::Continuous
        );
    }

    #[test]
    fn live_scalar_completion_releases_ownership_and_preserves_history_locally() {
        let mut scene = crate::Scene::new();
        let driven = scene.circle(1.0).unwrap();
        let unrelated = scene.circle(2.0).unwrap();
        scene.add(&driven).unwrap();
        scene.add(&unrelated).unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::new(-2.0, 0.0, 0.0),
            )
            .unwrap();
        scene.bind_position(&driven, &position).unwrap();
        let store = scene.integration_store();
        let signal = tracker.node_id();
        let mut session = scene.execution_session().unwrap();
        session.take_frame_changes();

        let revision = store.borrow().scene_revision();
        let publication = session.publication_context();
        let segment = scene
            .live(&mut session)
            .declare_and_activate_value_tracker(&tracker, 2.0, 2.0, RateFunction::Linear)
            .unwrap();
        assert_eq!(
            store.borrow().scene_revision(),
            revision.checked_next().unwrap()
        );
        assert_eq!(
            session.publication_context().scene_revision(),
            store.borrow().scene_revision()
        );
        // A scoped scalar appends to the live schedule without relowering the scene.
        assert_eq!(
            session.publication_context().execution_revision(),
            publication.execution_revision()
        );
        assert_eq!(
            session.publication_context().frame_epoch(),
            publication.frame_epoch().checked_next().unwrap()
        );
        assert_eq!(session.signal_timeline.entry_count(), 1);
        assert_eq!(session.signal_timeline.event_count(), 2);
        assert_eq!(
            session.set_reactive_input(signal, 9.0_f32),
            Err(ExecutionSessionInputError::TimelineOwnedSignal { signal })
        );

        session.advance_segment_to(segment, 1.0).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(1.0))
        );
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(-1.0, 0.0)
        );
        session.seek(0.5).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(0.5))
        );
        session.advance_segment_to(segment, 2.0).unwrap();
        session.take_frame_changes();
        scene.live(&mut session).complete_segment(segment).unwrap();
        assert_eq!(session.signal_timeline.entry_count(), 2);
        assert_eq!(session.signal_timeline.event_count(), 3);
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 1.0),
            Ok(1.0)
        );
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 2.0),
            Ok(2.0)
        );

        let unrelated_before = session.frame().objects[1].clone();
        session
            .set_scalar_signal_value(&mut store.borrow_mut(), signal, 3.0)
            .unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(3.0))
        );
        assert_eq!(
            session.frame().objects[0].transform.translation,
            Vec2::new(1.0, 0.0)
        );
        assert_eq!(session.frame().objects[1], unrelated_before);
        assert_eq!(session.take_frame_changes().object_indices(), &[0]);

        session.seek(1.0).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(1.0))
        );
        assert_eq!(
            session.set_reactive_input(signal, 9.0_f32),
            Err(ExecutionSessionInputError::TimelineOwnedSignal { signal })
        );
        session.advance_to(2.5).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(3.0))
        );
        let second = scene
            .live(&mut session)
            .declare_and_activate_value_tracker(&tracker, 5.0, 1.0, RateFunction::Linear)
            .unwrap();
        session.advance_segment_to(second, 3.5).unwrap();
        scene.live(&mut session).complete_segment(second).unwrap();
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 1.0),
            Ok(1.0)
        );
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 2.5),
            Ok(3.0)
        );
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 3.0),
            Ok(4.0)
        );
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 3.5),
            Ok(5.0)
        );
    }

    #[test]
    fn live_scalar_lowering_failure_leaves_semantic_runtime_and_schedule_unchanged() {
        let mut scene = crate::Scene::new();
        let object = scene.circle(1.0).unwrap();
        scene.add(&object).unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        scene.bind_rotation(&object, &tracker).unwrap();
        let store = scene.integration_store();
        let signal = tracker.node_id();
        let mut session = scene.execution_session().unwrap();
        let revision = store.borrow().scene_revision();
        let publication = session.publication_context();
        let frame = session.frame().clone();

        assert!(matches!(
            scene
                .live(&mut session)
                .declare_and_activate_value_tracker(&tracker, f64::MAX, 1.0, RateFunction::Linear),
            Err(crate::LiveSessionError::Activation(
                ExecutionSessionAnimationError::PreparedScalarTimeline(
                    PreparedScalarSignalTimelineError::Lowering(
                        noon_compile::SemanticReactiveLoweringError::SignalValueOutOfRange {
                            signal: rejected,
                        },
                    ),
                ),
            )) if rejected == signal
        ));
        assert_eq!(store.borrow().scene_revision(), revision);
        assert_eq!(session.publication_context(), publication);
        assert_eq!(session.frame(), &frame);
        assert_eq!(session.signal_timeline.entry_count(), 0);
        assert_eq!(session.signal_timeline.event_count(), 0);
    }

    #[test]
    fn first_positive_time_hold_preserves_initial_history_and_same_time_track_order() {
        let mut scene = crate::Scene::new();
        let object = scene.circle(1.0).unwrap();
        scene.add(&object).unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        scene.bind_rotation(&object, &tracker).unwrap();
        let store = scene.integration_store();
        let signal = tracker.node_id();
        let mut session = scene.execution_session().unwrap();
        session.advance_to(1.0).unwrap();
        session
            .set_scalar_signal_value(&mut store.borrow_mut(), signal, 3.0)
            .unwrap();
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 0.0),
            Ok(0.0)
        );
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 1.0),
            Ok(3.0)
        );

        session.seek(0.0).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(0.0))
        );
        session.advance_to(1.0).unwrap();
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(3.0))
        );

        let fresh = scene.execution_session().unwrap();
        assert_eq!(fresh.frame().time, 0.0);
        assert_eq!(
            fresh.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(0.0))
        );

        let segment = scene
            .live(&mut session)
            .declare_and_activate_value_tracker(&tracker, 5.0, 1.0, RateFunction::Linear)
            .unwrap();
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 1.0),
            Ok(3.0)
        );
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(3.0))
        );
        session.advance_segment_to(segment, 1.5).unwrap();
        assert_eq!(
            store.borrow().semantic_input_scalar_value_at(signal, 1.5),
            Ok(4.0)
        );
        assert_eq!(
            session.effective_signal_value(signal),
            Some(&ReactiveValue::Scalar(4.0))
        );
    }

    #[test]
    fn one_native_occurrence_updates_shared_closure_atomically() {
        let mut store = SemanticStore::new();
        let source = NativeStateSource::Control {
            name: "shared".to_owned(),
        };
        let first = store.insert_semantic_input_signal(1.0_f64).unwrap();
        let second = store.insert_semantic_input_signal(1.0_f64).unwrap();
        store
            .bind_semantic_native_state_input(first, source.clone())
            .unwrap();
        store
            .bind_semantic_native_state_input(second, source.clone())
            .unwrap();
        let sum = store
            .insert_semantic_derived_signal(SemanticSignalExpr::Add(
                Box::new(SemanticSignalExpr::signal(first)),
                Box::new(SemanticSignalExpr::signal(second)),
            ))
            .unwrap();
        let square = store
            .insert_semantic_derived_signal(SemanticSignalExpr::Mul(
                Box::new(SemanticSignalExpr::signal(sum)),
                Box::new(SemanticSignalExpr::signal(sum)),
            ))
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(square, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        session.take_frame_changes();
        let context = session.publication_context();

        session
            .set_native_state_input(source.clone(), NativeInputValue::Scalar(2.0))
            .unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 16.0);
        assert_eq!(session.last_reactive_stats().derived_signals_evaluated, 2);
        assert_eq!(
            session.publication_context().frame_epoch(),
            context.frame_epoch().checked_next().unwrap()
        );

        let context = session.publication_context();
        let frame = session.frame().clone();
        assert!(matches!(
            session.set_native_state_input(source.clone(), NativeInputValue::Scalar(1.0e20)),
            Err(ExecutionSessionInputError::Evaluation(
                EvaluationError::Reactive(ReactiveError::NonFiniteValue(_))
            ))
        ));
        assert_eq!(session.publication_context(), context);
        assert_eq!(session.frame(), &frame);

        session
            .set_native_state_input(source, NativeInputValue::Scalar(3.0))
            .unwrap();
        assert_eq!(session.frame().objects[0].transform.rotation, 36.0);
    }

    #[test]
    fn chained_activation_starts_from_current_effective_affine_state() {
        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();

        let mut first_state = store.semantic_object_state_checked(object).unwrap().clone();
        first_state.transform.translation = SemanticVec3::new(4.0, 0.0, 0.0);
        first_state.transform.orientation = noon_core::SemanticOrientation::Planar(0.5);
        first_state.transform.scale = SemanticVec3::new(2.0, 2.0, 1.0);
        let first_state = store.insert_semantic_object(first_state);
        let first = store
            .insert_semantic_transform_animation(object, first_state, AnimationOptions::new())
            .unwrap();

        let mut second_state = store.semantic_object_state_checked(object).unwrap().clone();
        second_state.transform.translation = SemanticVec3::new(10.0, 0.0, 0.0);
        second_state.transform.orientation = noon_core::SemanticOrientation::Planar(1.5);
        second_state.transform.scale = SemanticVec3::new(4.0, 1.0, 1.0);
        let second_state = store.insert_semantic_object(second_state);
        let second = store
            .insert_semantic_transform_animation(object, second_state, AnimationOptions::new())
            .unwrap();

        let mut session = ExecutionSession::from_semantic_store(&store).unwrap();
        let first_segment = session
            .activate_animation_segment(&mut store, first, linear_second())
            .unwrap();
        session.seek(1.0).unwrap();
        assert_eq!(
            session.frame().objects[0].transform,
            noon_core::Transform2D {
                translation: Vec2::new(4.0, 0.0),
                rotation: 0.5,
                scale: Vec2::new(2.0, 2.0),
            }
        );
        session.complete_segment(&mut store, first_segment).unwrap();

        session
            .activate_animation_segment(&mut store, second, linear_second())
            .unwrap();
        session.seek(1.5).unwrap();

        assert_eq!(
            session.frame().objects[0].transform,
            noon_core::Transform2D {
                translation: Vec2::new(7.0, 0.0),
                rotation: 1.0,
                scale: Vec2::new(3.0, 1.5),
            }
        );
    }
}
