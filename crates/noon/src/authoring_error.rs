//! Structured failures produced by shared Rust authoring operations.
//!
//! Existing semantic, resource and transaction causes remain intact. Scene-owned
//! running edits retain execution-publication causes explicitly; dedicated live
//! segment and activation errors remain separate and no category is inferred from
//! diagnostics.

/// A concrete unsupported payload or operation in ordinary shared authoring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnsupportedAuthoringOperation {
    /// Continuous fills currently require ordinary planar vector content.
    ContinuousPaintProfile,
    /// This operation requires immutable raster-image content.
    ImageContent,
    /// Point matching requires vector geometry on both operands.
    PointMatchContent,
    /// Persistent point editing requires retained vector geometry.
    PathEditContent,
    /// Effective family layout requires authored content without overrides.
    EffectiveFamilyLayoutRenderOverride,
    /// move_to cannot compose with an active effective affine driver.
    PlacementEffectiveAffineDriver,
    /// move_to cannot use an effective layout with render-content overrides.
    PlacementRenderOverride,
    /// effective Line endpoint queries currently support affine and style drivers only.
    EffectiveLineRenderOverride,
    /// Effective path observations require a queryable retained content version.
    EffectivePathRenderOverride,
    /// Effective observations require Scene-owned execution to be running.
    EffectiveStateUnavailable,
    /// Staging renderer resources requires an installed execution component.
    EffectPreparationRequiresExecution,
    /// The tracker has no value in the current execution projection.
    EffectiveTrackerUnavailable,
    /// Native-reactive declarations and subscriptions are lowered at bootstrap.
    SignalAuthoringRequiresSetup,
    /// Video assets and their soundtrack are declared before execution.
    VideoRequiresSetup,
    /// The execution plan fixes its camera at bootstrap.
    CameraRequiresSetup,
    /// Text and external content do not expose a vector path.
    PathQueryContent,
    /// effective layout queries currently support affine and style drivers only.
    EffectiveLayoutRenderOverride,
    /// object state capture cannot represent a non-unit effective appearance.
    CaptureNonUnitAppearance,
    /// object state capture requires effective authored content without reveal or morph overrides.
    CaptureRenderOverride,
    /// cannot capture a reactive binding into object state.
    CaptureReactiveBinding,
    /// Surface checkerboard semantics require retained mesh leaves with UV roles.
    SurfaceCellRole,
    SurfaceParameterGrid,
    /// CairoSurface material requires a Cairo-sampled cell appearance payload.
    CairoSurfaceAppearanceRequired,
    /// Spatial path caps currently support opaque or fully transparent paint only.
    SpatialPathOpacity,
    /// target editor cannot capture a runtime style backed by a paint resource.
    CaptureResourcePaint,
    /// Manim color queries do not support resource paints.
    ResourcePaintColorQuery,
    /// Manim style interpolation requires matching solid-paint channels and
    /// compatible sheen-direction dimensions.
    ManimStyleInterpolation,
    /// external geometry must resolve to an immutable semantic resource.
    ExternalGeometry,
    /// 2D layout and boundary queries do not project spatial mesh geometry.
    SpatialMeshBounds2D,
    /// World edits currently require mesh, camera, or light content.
    WorldAffineContent,
    /// Line.match_points requires an analytic Line source.
    LineMatchSourceContent,
    /// This operation cannot retain the requested world-axis deformation.
    RotatedDimensionStretch,
    /// ApplyMatrix requires retained geometric content.
    ApplyMatrixContent,
    /// ApplyMatrix accepts only 2x2 or 3x3 matrices.
    ApplyMatrixDimensions,
    /// ApplyMatrix cannot produce Z geometry in the current 2D path domain.
    ApplyMatrixNonPlanar,
    /// CyclicReplace currently requires one non-empty flat family of object members.
    CyclicReplaceFamilyTopology,
    /// Own-point promotion cannot discard structured root dependencies.
    PointPromotionStructuredRoot,
    /// Updater suspension requires the ordered host callback phase for scene-owned nodes.
    UpdaterSuspensionLive,
}

impl std::fmt::Display for UnsupportedAuthoringOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ContinuousPaintProfile => "continuous paint requires ordinary planar vector content and a representable finite gradient",
            Self::ImageContent => "this operation requires raster-image content",
            Self::EffectiveFamilyLayoutRenderOverride => "effective family layout cannot use render-content overrides",
            Self::PlacementEffectiveAffineDriver => "move_to cannot compose with an active effective affine driver",
            Self::PlacementRenderOverride => "move_to cannot use an effective layout with render-content overrides",
            Self::EffectiveLineRenderOverride => "effective Line endpoint queries currently support affine and style drivers only",
            Self::EffectiveLayoutRenderOverride => "effective layout queries currently support affine and style drivers only",
            Self::CaptureNonUnitAppearance => "object state capture cannot represent a non-unit effective appearance",
            Self::CaptureRenderOverride => "object state capture requires effective authored content without reveal or morph overrides",
            Self::CaptureReactiveBinding => "cannot capture a reactive binding into object state",
            Self::SurfaceParameterGrid => "surface mesh requires a complete, connected rectangular grid of samples",
            Self::SurfaceCellRole => "surface checkerboard requires retained mesh cells with UV roles",
            Self::CairoSurfaceAppearanceRequired => "Cairo Surface shading requires retained per-cell Cairo appearance samples",
            Self::SpatialPathOpacity => "spatial path caps require opaque or fully transparent paint",
            Self::CaptureResourcePaint => "target editor cannot capture a runtime style backed by a paint resource",
            Self::ResourcePaintColorQuery => "Manim color queries do not support resource paints",
            Self::ManimStyleInterpolation => "Manim style interpolation requires matching solid-paint channels and compatible sheen directions",
            Self::EffectivePathRenderOverride => "path queries require current retained content without active render overrides",
            Self::EffectiveStateUnavailable => "effective state requires a running Scene",
            Self::EffectPreparationRequiresExecution => "effect preparation requires a running Scene",
            Self::EffectiveTrackerUnavailable => "ValueTracker is not lowered into this execution session",
            Self::SignalAuthoringRequiresSetup => "signal declarations and bindings must be authored before execution",
            Self::VideoRequiresSetup => "video requires scene setup",
            Self::CameraRequiresSetup => "camera initialization must precede execution",
            Self::PathQueryContent => "path queries require retained geometry",
            Self::ExternalGeometry => "external geometry must resolve to an immutable semantic resource",
            Self::SpatialMeshBounds2D => "2D bounds queries do not support spatial mesh geometry",
            Self::WorldAffineContent => "world affine edits require vector, text, mesh, camera, or light content",
            Self::PathEditContent => "point editing requires retained vector geometry",
            Self::PointMatchContent => "match_points requires vector geometry on both operands",
            Self::LineMatchSourceContent => "Line.match_points requires an analytic Line source",
            Self::RotatedDimensionStretch => "this operation cannot represent the requested world-axis deformation",
            Self::ApplyMatrixContent => "ApplyMatrix requires retained geometry",
            Self::ApplyMatrixDimensions => "ApplyMatrix requires a 2x2 or 3x3 matrix",
            Self::ApplyMatrixNonPlanar => "ApplyMatrix requires a 3x3 matrix that does not map XY coordinates into Z",
            Self::CyclicReplaceFamilyTopology => "CyclicReplace requires one non-empty flat family of object members",
            Self::PointPromotionStructuredRoot => "own-point promotion requires an ordinary root without structured dependencies",
            Self::UpdaterSuspensionLive => "updater suspension on scene-owned objects requires the ordered callback phase",
        })
    }
}

impl std::error::Error for UnsupportedAuthoringOperation {}

impl From<noon_core::PointArrayShapeError> for AuthoringError {
    fn from(error: noon_core::PointArrayShapeError) -> Self {
        Self::PointArrayShape(error)
    }
}

/// Failure of a shared authored object, value, layout or membership operation.
///
/// Inspect variants or [`std::error::Error::source`], never diagnostics, for
/// control flow. String fields below retain actual input names/values, not an
/// unclassified error message. Failed validation does not publish a mutation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AuthoringError {
    Emission(noon_core::EmissionError),
    PaintTransition(noon_core::PaintTransitionError),
    /// Immutable audio PCM preparation or resource admission failed.
    AudioResource(noon_core::AudioResourceError),
    /// A finite authored clip has invalid timing, trim, gain, or fades.
    AudioClip(noon_core::AudioClipError),
    Narration(crate::NarrationError),
    VideoTiming(noon_core::VideoTimingError),
    /// Authored and published effect generations disagree for a coherent capture.
    EffectCaptureMismatch {
        owner: noon_core::SemanticNodeId,
    },
    EffectParameter(noon_core::EffectParameterError),
    GeometryClip(noon_core::ShaderProgramError),
    EffectNotFound {
        owner: noon_core::SemanticNodeId,
        name: String,
    },
    EffectOwnerMismatch {
        effect: noon_core::SemanticNodeId,
        owner: noon_core::SemanticNodeId,
    },
    #[cfg(feature = "image-decode")]
    ImageDecode(crate::ImageDecodeError),
    /// Immutable raster resource validation failed.
    ImageResource(noon_core::RasterImageResourceError),
    /// An object references a missing or stale raster image resource.
    MissingImageResource(noon_core::RasterImageResourceHandle),
    /// The camera must be initialized before ordinary root content is added.
    CameraRequiresEmptyScene(noon_core::SemanticNodeId),
    /// Camera auto-frame inputs cannot produce a finite representable viewport.
    InvalidCameraAutoFrame(&'static str),
    /// A camera-motion input or sampled endpoint is not representable.
    InvalidCameraMotionInput(&'static str),
    /// A declaration's endpoint or options violate its animation profile.
    InvalidAnimationDeclaration(&'static str),
    /// A planar skeleton, clip mapping, or deformation chain is invalid.
    InvalidRig2d(String),
    /// A second camera-motion interval cannot begin while the camera has an open owner.
    CameraMotionAlreadyActive,
    /// A committed creation did not resolve its prepared local token.
    UnresolvedCreatedNode(noon_core::SemanticLocalNodeToken),
    /// Existing shared domain cause.
    FamilyPairing(noon_core::SemanticFamilyPairingError),
    /// A handle belongs to another semantic store.
    ForeignStore,
    /// An object references a missing or stale geometry resource.
    MissingGeometryResource(noon_core::GeometryResourceHandle),
    /// An object references a missing or stale text resource.
    MissingTextResource(noon_core::TextResourceHandle),
    /// The named input is non-finite or cannot be represented as f32.
    InvalidRenderNumber {
        name: String,
        value: f64,
    },
    /// The named input must be strictly positive.
    NonPositiveNumber {
        name: String,
        value: f64,
    },
    /// The named opacity is outside the inclusive unit interval.
    InvalidOpacity {
        name: String,
        value: f64,
    },
    /// At least one validated ellipse dimension is nonpositive.
    InvalidEllipseDimensions {
        width: f64,
        height: f64,
    },
    /// Geometry contains non-finite values.
    NonFiniteGeometry,
    /// Flattened point input has an incomplete coordinate row.
    InvalidPointCoordinates(usize),
    /// Manim's elementwise point interpolation received arrays of unequal length.
    ManimPointArrayLengthMismatch {
        start: usize,
        end: usize,
    },
    /// A repeated path point array exceeds addressable allocation capacity.
    PointArrayCapacityExceeded(usize),
    /// A polygon or star constructor has invalid topology options.
    InvalidPolygonOptions(&'static str),
    /// Invalid shape or roughness for a sketch stroke.
    InvalidSketchStroke(&'static str),
    /// An Angle constructor has invalid line or geometry options.
    InvalidAngleOptions(&'static str),
    /// An elbow or non-Angle object has no nominal arc value.
    MissingAngleValue,
    /// The requested object state contains non-finite values.
    NonFiniteObjectState,
    /// An imported compact transform contains non-finite values.
    NonFiniteTransform,
    /// An imported compact style contains non-finite values.
    NonFiniteStyle,
    /// The validated stroke width is negative.
    NegativeStrokeWidth(f64),
    /// The supplied stroke-width-mode name is unsupported.
    InvalidStrokeWidthMode(String),
    /// The supplied stroke-join name is unsupported.
    InvalidStrokeJoin(String),
    /// The supplied stroke-cap name is unsupported.
    InvalidStrokeCap(String),
    /// A layout direction is non-finite.
    NonFiniteDirection,
    /// A color gradient requires at least one reference color.
    EmptyColorGradient,
    InvalidSurfaceColorScale,
    SurfaceGeometry(noon_geometry::SurfaceError),
    /// A member-indexed family operation supplied a value vector of the wrong length.
    FamilyMemberValueCount {
        expected: usize,
        actual: usize,
    },
    /// A layout direction has zero length.
    ZeroDirection,
    /// Line matching received non-finite endpoints.
    NonFiniteLineEndpoints,
    /// At least one line involved in matching has zero length.
    DegenerateLine,
    /// A requested bounds rectangle has reversed limits.
    UnorderedBounds(noon_core::Bounds2D64),
    /// An operation requested a dimension outside width, height, and planar depth.
    InvalidDimension(u32),
    /// Stretch matching would divide by a zero target extent.
    ZeroStretchTarget,
    /// Height matching would divide by a zero target height.
    ZeroMatchHeight,
    /// Width matching would divide by a zero target width.
    ZeroMatchWidth,
    /// A point-coordinate dimension is outside the supplied point width.
    InvalidPointDimension(u32),
    PointArrayShape(noon_core::PointArrayShapeError),
    /// An operation requires finite bounds for this node.
    MissingLayoutBounds(noon_core::SemanticNodeId),
    /// The requested direct family member index does not exist.
    InvalidSubmobjectIndex {
        family: noon_core::SemanticNodeId,
        index: isize,
    },
    /// A slice step must be nonzero.
    ZeroSliceStep,
    /// Explicit grid dimensions must be positive.
    InvalidGridDimensions {
        rows: Option<usize>,
        columns: Option<usize>,
    },
    /// The explicit grid cannot contain all direct members.
    InsufficientGridCapacity {
        rows: Option<usize>,
        columns: usize,
        members: usize,
    },
    /// Grid alignment, sizing or flow options are inconsistent.
    InvalidGridOption(&'static str),
    /// The declared click animation does not target this same single object or
    /// does not represent a supported click action.
    InvalidClickActionDeclaration {
        target: noon_core::SemanticNodeId,
        animation: noon_core::SemanticNodeId,
    },
    /// Click actions accept only their supported restoring timing and lifecycle
    /// options.
    InvalidClickActionOptions,
    /// A planar flip needs a nonzero XY axis or a pure Z axis.
    InvalidFlipAxis,
    /// An internal arrangement plan has not observed all required bounds.
    IncompleteArrangement,
    /// The node is not represented in this family-local copy mapping.
    MissingCopySource(noon_core::SemanticNodeId),
    /// A detached-only tracker operation was requested after association.
    AlreadyScopedTracker(noon_core::SemanticNodeId),
    /// A native input declaration received an empty name.
    EmptyInputName {
        kind: String,
    },
    /// This operation requires an unsupported payload or capability.
    Unsupported(UnsupportedAuthoringOperation),
    /// The semantic operation rejected a node, family, or membership request.
    Semantic(noon_core::SemanticSceneOperationError),
    /// Transaction preflight failed before commit.
    Transaction(noon_core::SemanticMutationTransactionError),
    /// Scene-owned running authoring failed during execution publication.
    ExecutionPublication(crate::ExecutionSessionPublicationError),
    /// Effective state capture was blocked by an ordered host callback phase.
    ExecutionCallback(crate::ExecutionSessionCallbackError),
    /// Scene-owned running authoring failed while activating an execution operation.
    ///
    /// This keeps the exact runtime cause for operations such as live tracker
    /// enrollment, whose failure set is broader than semantic publication.
    ExecutionAnimation(crate::ExecutionSessionAnimationError),
    /// A high-precision value cannot lower to renderer coordinates.
    VectorLowering(noon_core::SemanticLoweringError),
    /// Immutable geometry resource validation failed.
    GeometryResource(noon_core::GeometryResourceError),
    /// A nonempty point array has no complete subpath for a closing line.
    NoSubpathForClose {
        point_count: usize,
        stride: i32,
    },
    /// A path observation received invalid geometry or sampling parameters.
    PathQuery(noon_geometry::PathProportionError),
    /// Current path controls cannot be observed with the active correspondence.
    MorphQuery(noon_geometry::MorphError),
    /// Filled-region construction failed before publication.
    Boolean(noon_geometry::BooleanPathError),
    /// The shared arc constructor rejected its inputs.
    Arc(crate::arc_authoring::ArcAuthoringError),
    /// The shared elbow constructor rejected its inputs.
    Elbow(crate::elbow_authoring::ElbowAuthoringError),
    /// The shared rounded-rectangle constructor rejected its inputs.
    RoundedRectangle(crate::rounded_rectangle_authoring::RoundedRectangleAuthoringError),
    /// The shared dashed-line constructor rejected its inputs.
    DashedLine(crate::dashed_line_authoring::DashedLineAuthoringError),
    /// The shared signal operation rejected its inputs.
    Signal(noon_core::SemanticSignalError),
    /// The shared signal binding operation was rejected.
    SignalBinding(noon_core::SemanticSignalBindingError),
    /// The shared scalar query was rejected.
    ScalarQuery(noon_core::SemanticScalarSignalQueryError),
}

impl std::fmt::Display for AuthoringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Emission(error) => error.fmt(f),
            Self::PaintTransition(error) => error.fmt(f),
            Self::AudioResource(error) => error.fmt(f),
            Self::AudioClip(error) => error.fmt(f),
            Self::Narration(error) => error.fmt(f),
            Self::VideoTiming(error) => error.fmt(f),
            Self::EffectParameter(error) => error.fmt(f),
            Self::GeometryClip(error) => error.fmt(f),
            Self::EffectCaptureMismatch { owner } => write!(f, "effect capture for {owner:?} requires the exact published attachment generations"),
            Self::EffectNotFound { owner, name } => write!(f, "object {owner:?} has no effect named {name:?}"),
            Self::EffectOwnerMismatch { effect, owner } => write!(f, "effect {effect:?} does not belong to object {owner:?}"),
            #[cfg(feature = "image-decode")]
            Self::ImageDecode(error) => error.fmt(f),
            Self::ImageResource(error) => error.fmt(f),
            Self::MissingImageResource(handle) => {
                write!(f, "unknown or stale raster image resource {handle:?}")
            }
            Self::CameraRequiresEmptyScene(_) => {
                f.write_str("camera must be created before scene content")
            }
            Self::InvalidCameraAutoFrame(reason) => {
                write!(f, "invalid camera auto-frame: {reason}")
            }
            Self::UnresolvedCreatedNode(token) => {
                write!(f, "committed creation did not resolve {token:?}")
            }
            Self::FamilyPairing(error) => error.fmt(f),
            Self::ForeignStore => f.write_str("membership target belongs to another scene store"),
            Self::MissingGeometryResource(handle) => {
                write!(f, "unknown or stale geometry resource {handle:?}")
            }
            Self::MissingTextResource(handle) => {
                write!(f, "unknown or stale text resource {handle:?}")
            }
            Self::InvalidRenderNumber { name, .. } => {
                write!(f, "{name} must be a finite f32-compatible number")
            }
            Self::ZeroSliceStep => f.write_str("slice step cannot be zero"),
            Self::NonPositiveNumber { name, .. } => write!(f, "{name} must be positive"),
            Self::InvalidOpacity { name, .. } => write!(f, "{name} must be between 0 and 1"),
            Self::InvalidEllipseDimensions { .. } => {
                f.write_str("Ellipse width and height must be positive")
            }
            Self::InvalidPointCoordinates(count) => write!(
                f,
                "point coordinates do not form complete rows, received {count} values"
            ),
            Self::ManimPointArrayLengthMismatch { start, end } => write!(
                f,
                "operands could not be broadcast together with shapes ({start}, 3) ({end}, 3)"
            ),
            Self::PointArrayCapacityExceeded(count) => {
                write!(f, "repeated path point array exceeds capacity ({count} points)")
            }
            Self::NonFiniteGeometry => f.write_str("geometry must be finite"),
            Self::InvalidPolygonOptions(reason) | Self::InvalidSketchStroke(reason) => {
                f.write_str(reason)
            }
            Self::InvalidAngleOptions(reason) => f.write_str(reason),
            Self::MissingAngleValue => f.write_str("object has no nominal Angle arc value"),
            Self::NonFiniteObjectState => {
                f.write_str("geometry, transform, and style must be finite")
            }
            Self::InvalidCameraMotionInput(message) => f.write_str(message),
            Self::InvalidAnimationDeclaration(message) => f.write_str(message),
            Self::InvalidRig2d(message) => f.write_str(message),
            Self::CameraMotionAlreadyActive => {
                f.write_str("camera already has an open rotation; stop it before beginning another")
            }
            Self::NonFiniteTransform => f.write_str("compact transform must be finite"),
            Self::NonFiniteStyle => f.write_str("compact style must be finite"),
            Self::NegativeStrokeWidth(_) => f.write_str("stroke width must be non-negative"),
            Self::InvalidStrokeWidthMode(_) => {
                f.write_str("stroke_width_mode must be scale_with_object or screen_space")
            }
            Self::InvalidStrokeJoin(_) => f.write_str("stroke_join must be round, miter, or bevel"),
            Self::InvalidStrokeCap(_) => {
                f.write_str("stroke_cap must be auto, round, butt, or square")
            }
            Self::NonFiniteDirection => f.write_str("direction must be finite"),
            Self::SurfaceGeometry(error) => error.fmt(f),
            Self::InvalidSurfaceColorScale => f.write_str("surface colors require axis 0, 1 or 2 and one strictly increasing finite pivot per color"),
            Self::EmptyColorGradient => f.write_str("a color gradient requires at least one color"),
            Self::FamilyMemberValueCount { expected, actual } => write!(
                f,
                "family member value count {actual} does not match current leaf count {expected}"
            ),
            Self::ZeroDirection => f.write_str("direction must be non-zero"),
            Self::NonFiniteLineEndpoints => {
                f.write_str("Line.match_points endpoints must be finite")
            }
            Self::DegenerateLine => {
                f.write_str("Line.match_points requires nondegenerate source and target Lines")
            }
            Self::UnorderedBounds(_) => f.write_str("layout bounds must be ordered"),
            Self::InvalidDimension(_) => {
                f.write_str("dimension fitting requires width (0), height (1), or planar depth (2)")
            }
            Self::InvalidPointDimension(dim) => {
                write!(f, "point dimension {dim} is outside the point coordinate width")
            }
            Self::ZeroStretchTarget => {
                f.write_str("cannot stretch a zero-width or zero-height target")
            }
            Self::ZeroMatchHeight => f.write_str("cannot match height from a zero-height target"),
            Self::ZeroMatchWidth => f.write_str("cannot match width from a zero-width target"),
            Self::MissingLayoutBounds(node) => {
                write!(f, "layout target {node:?} has no finite bounds")
            }
            Self::InvalidSubmobjectIndex { family, index } => write!(
                f,
                "alignment submobject index {index} is unavailable in {family:?}"
            ),
            Self::InvalidGridDimensions { .. } => {
                f.write_str("grid rows and columns must be positive")
            }
            Self::InsufficientGridCapacity { .. } => {
                f.write_str("too few grid rows and columns to fit all members")
            }
            Self::InvalidGridOption(name) => write!(f, "invalid grid {name} option"),
            Self::InvalidClickActionDeclaration { target, animation } => write!(
                f,
                "click action {animation:?} must be an Indicate or GlowPulse declaration for the same single target {target:?}"
            ),
            Self::InvalidClickActionOptions => f.write_str(
                "click actions require supported restoring timing without lag, path arc, or lifecycle options; Indicate also requires there-and-back without reversal"
            ),
            Self::InvalidFlipAxis => {
                f.write_str("flip axis must be nonzero and lie in the XY plane or along Z")
            }
            Self::IncompleteArrangement => f.write_str("family arrangement bounds are incomplete"),
            Self::MissingCopySource(source) => {
                write!(f, "source {source:?} is not part of this family copy")
            }
            Self::AlreadyScopedTracker(_) => {
                f.write_str("ValueTracker is already associated with a Scene")
            }
            Self::EmptyInputName { kind } => write!(f, "native input {kind} must not be empty"),
            Self::Semantic(error) => error.fmt(f),
            Self::Transaction(error) => error.fmt(f),
            Self::ExecutionPublication(error) => error.fmt(f),
            Self::ExecutionCallback(error) => error.fmt(f),
            Self::ExecutionAnimation(error) => error.fmt(f),
            Self::VectorLowering(error) => error.fmt(f),
            Self::GeometryResource(error) => error.fmt(f),
            Self::NoSubpathForClose { point_count, stride } => write!(f,
                "path with {point_count} points and stride {stride} has no complete subpath to close"),
            Self::PathQuery(error) => error.fmt(f),
            Self::PointArrayShape(error) => error.fmt(f),
            Self::MorphQuery(error) => error.fmt(f),
            Self::Boolean(error) => error.fmt(f),
            Self::Arc(error) => error.fmt(f),
            Self::Elbow(error) => error.fmt(f),
            Self::RoundedRectangle(error) => error.fmt(f),
            Self::DashedLine(error) => error.fmt(f),
            Self::Signal(error) => error.fmt(f),
            Self::SignalBinding(error) => error.fmt(f),
            Self::ScalarQuery(error) => error.fmt(f),
            Self::Unsupported(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AuthoringError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Emission(error) => Some(error),
            Self::PaintTransition(error) => Some(error),
            #[cfg(feature = "image-decode")]
            Self::ImageDecode(error) => Some(error),
            Self::AudioResource(error) => Some(error),
            Self::AudioClip(error) => Some(error),
            Self::Narration(error) => Some(error),
            Self::VideoTiming(error) => Some(error),
            Self::EffectParameter(error) => Some(error),
            Self::GeometryClip(error) => Some(error),
            Self::ImageResource(error) => Some(error),
            Self::FamilyPairing(error) => Some(error),
            Self::Semantic(error) => Some(error),
            Self::Transaction(error) => Some(error),
            Self::ExecutionPublication(error) => Some(error),
            Self::ExecutionCallback(error) => Some(error),
            Self::ExecutionAnimation(error) => Some(error),
            Self::VectorLowering(error) => Some(error),
            Self::GeometryResource(error) => Some(error),
            Self::PathQuery(error) => Some(error),
            Self::PointArrayShape(error) => Some(error),
            Self::MorphQuery(error) => Some(error),
            Self::Boolean(error) => Some(error),
            Self::Arc(error) => Some(error),
            Self::Elbow(error) => Some(error),
            Self::RoundedRectangle(error) => Some(error),
            Self::DashedLine(error) => Some(error),
            Self::Signal(error) => Some(error),
            Self::SignalBinding(error) => Some(error),
            Self::ScalarQuery(error) => Some(error),
            Self::Unsupported(error) => Some(error),
            _ => None,
        }
    }
}

impl From<noon_core::SemanticSceneOperationError> for AuthoringError {
    fn from(error: noon_core::SemanticSceneOperationError) -> Self {
        Self::Semantic(error)
    }
}

impl From<noon_core::SemanticMutationTransactionError> for AuthoringError {
    fn from(error: noon_core::SemanticMutationTransactionError) -> Self {
        Self::Transaction(error)
    }
}

impl From<crate::ExecutionSessionPublicationError> for AuthoringError {
    fn from(error: crate::ExecutionSessionPublicationError) -> Self {
        Self::ExecutionPublication(error)
    }
}

impl From<crate::ExecutionSessionAnimationError> for AuthoringError {
    fn from(error: crate::ExecutionSessionAnimationError) -> Self {
        Self::ExecutionAnimation(error)
    }
}

impl From<noon_core::SemanticLoweringError> for AuthoringError {
    fn from(error: noon_core::SemanticLoweringError) -> Self {
        Self::VectorLowering(error)
    }
}

impl From<noon_core::GeometryResourceError> for AuthoringError {
    fn from(error: noon_core::GeometryResourceError) -> Self {
        Self::GeometryResource(error)
    }
}

impl From<noon_core::AudioResourceError> for AuthoringError {
    fn from(error: noon_core::AudioResourceError) -> Self {
        Self::AudioResource(error)
    }
}

impl From<crate::NarrationError> for AuthoringError {
    fn from(error: crate::NarrationError) -> Self {
        Self::Narration(error)
    }
}

impl From<noon_core::AudioClipError> for AuthoringError {
    fn from(error: noon_core::AudioClipError) -> Self {
        Self::AudioClip(error)
    }
}

impl From<noon_core::RasterImageResourceError> for AuthoringError {
    fn from(error: noon_core::RasterImageResourceError) -> Self {
        Self::ImageResource(error)
    }
}

#[cfg(feature = "image-decode")]
impl From<crate::ImageDecodeError> for AuthoringError {
    fn from(error: crate::ImageDecodeError) -> Self {
        Self::ImageDecode(error)
    }
}

impl From<crate::arc_authoring::ArcAuthoringError> for AuthoringError {
    fn from(error: crate::arc_authoring::ArcAuthoringError) -> Self {
        Self::Arc(error)
    }
}

impl From<crate::elbow_authoring::ElbowAuthoringError> for AuthoringError {
    fn from(error: crate::elbow_authoring::ElbowAuthoringError) -> Self {
        Self::Elbow(error)
    }
}

impl From<crate::rounded_rectangle_authoring::RoundedRectangleAuthoringError> for AuthoringError {
    fn from(error: crate::rounded_rectangle_authoring::RoundedRectangleAuthoringError) -> Self {
        Self::RoundedRectangle(error)
    }
}

impl From<crate::dashed_line_authoring::DashedLineAuthoringError> for AuthoringError {
    fn from(error: crate::dashed_line_authoring::DashedLineAuthoringError) -> Self {
        Self::DashedLine(error)
    }
}

impl From<noon_core::SemanticSignalError> for AuthoringError {
    fn from(error: noon_core::SemanticSignalError) -> Self {
        Self::Signal(error)
    }
}

impl From<noon_core::SemanticSignalBindingError> for AuthoringError {
    fn from(error: noon_core::SemanticSignalBindingError) -> Self {
        Self::SignalBinding(error)
    }
}

impl From<noon_core::SemanticScalarSignalQueryError> for AuthoringError {
    fn from(error: noon_core::SemanticScalarSignalQueryError) -> Self {
        Self::ScalarQuery(error)
    }
}

impl From<UnsupportedAuthoringOperation> for AuthoringError {
    fn from(error: UnsupportedAuthoringOperation) -> Self {
        Self::Unsupported(error)
    }
}

impl From<noon_core::SemanticStoreError> for AuthoringError {
    fn from(error: noon_core::SemanticStoreError) -> Self {
        Self::Semantic(error.into())
    }
}

impl From<noon_core::SemanticFamilyPairingError> for AuthoringError {
    fn from(error: noon_core::SemanticFamilyPairingError) -> Self {
        Self::FamilyPairing(error)
    }
}

impl From<noon_core::EffectParameterError> for AuthoringError {
    fn from(error: noon_core::EffectParameterError) -> Self {
        Self::EffectParameter(error)
    }
}

impl From<noon_core::PaintTransitionError> for AuthoringError {
    fn from(error: noon_core::PaintTransitionError) -> Self {
        Self::PaintTransition(error)
    }
}
