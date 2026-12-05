//! Error *representation* at the optional language boundary, not semantic policy.
//!
//! Shared Rust producers remain authoritative. Match their variants here, never
//! diagnostic text. Only failure paths allocate this projection; native/direct
//! Rust engine calls do not depend on it. Unmigrated String producers explicitly
//! remain unclassified until their R2 domain supplies a typed cause.

use std::error::Error;

use crate::{
    AuthoringError, ExecutionSegmentCompletionError, ExecutionSegmentError,
    ExecutionSessionCallbackError, ExecutionSessionCallbackReadError,
    ExecutionSessionPublicationError, LiveSessionError,
};
use noon_core::{
    SemanticMutationTransactionError, SemanticSceneOperationError, SemanticStoreError,
};

/// Language-boundary diagnostics projected from shared Rust errors.
///
/// This is an optional host representation, not the Rust engine's error API.
#[derive(Debug)]
pub struct AuthoringFailure {
    pub category: &'static str,
    pub code: &'static str,
    pub message: String,
    pub cause: Option<Box<Self>>,
}

impl AuthoringFailure {
    pub fn new(category: &'static str, code: &'static str, message: impl ToString) -> Self {
        Self {
            category,
            code,
            message: message.to_string(),
            cause: None,
        }
    }

    pub fn with_message(mut self, message: impl ToString) -> Self {
        self.message = message.to_string();
        self
    }

    fn caused_by(code: &'static str, message: impl ToString, cause: Self) -> Self {
        Self {
            category: cause.category,
            code,
            message: message.to_string(),
            cause: Some(Box::new(cause)),
        }
    }

    /// Preserve diagnostics/sources for a producer outside this slice, without
    /// pretending that wording proves an input, capability or lifecycle category.
    pub fn unclassified(code: &'static str, error: &(dyn Error + 'static)) -> Self {
        Self {
            category: "unclassified",
            code,
            message: error.to_string(),
            cause: error
                .source()
                .map(|cause| Box::new(Self::unclassified("source", cause))),
        }
    }
}

impl std::fmt::Display for AuthoringFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl Error for AuthoringFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as &dyn Error)
    }
}
#[cfg(any(feature = "native-text", feature = "latex"))]
impl From<crate::TableAuthoringError> for AuthoringFailure {
    fn from(error: crate::TableAuthoringError) -> Self {
        use crate::TableAuthoringError::*;
        match error {
            EmptyTable => Self::new("invalid_input", "table.empty", error),
            RaggedRows { .. } => Self::new("invalid_input", "table.ragged_rows", error),
            DuplicateEntry => Self::new("invalid_input", "table.duplicate_entry", error),
            InvalidLabels { .. } => Self::new("invalid_input", "table.invalid_labels", error),
            InvalidLabelIndex { .. } => Self::new("index_error", "table.label_index", error),
            InsufficientColumnLabels { .. } => {
                Self::new("invalid_input", "table.short_columns", error)
            }
            TopLeftRequiresLabels => {
                Self::new("invalid_input", "table.top_left_requires_labels", error)
            }
            InvalidOption { .. } => Self::new("invalid_input", "table.invalid_option", error),
            InvalidStructure => Self::new("semantic", "table.invalid_structure", error),
            InvalidEntryIndex => Self::new("index_error", "table.entry_index", error),
            Text(error) => error.into(),
            #[cfg(feature = "latex")]
            Numeric(error) => error.into(),
            Semantic(error) => error.into(),
        }
    }
}
#[cfg(feature = "code")]
impl From<crate::CodeAuthoringError> for AuthoringFailure {
    fn from(error: crate::CodeAuthoringError) -> Self {
        use crate::CodeAuthoringError::*;
        match error {
            InvalidOption { .. } => Self::new("invalid_input", "code.invalid_option", error),
            Highlight(_) => Self::new("unsupported_operation", "code.highlight", error),
            InvalidStructure => Self::new("invalid_input", "code.invalid_structure", error),
            LineOutOfRange { .. } => Self::new("invalid_input", "code.line_out_of_range", error),
            Text(error) => error.into(),
            TextPart(error) => error.into(),
            Semantic(error) => error.into(),
            Io(error) => Self::unclassified("code.io", &error),
        }
    }
}
#[cfg(feature = "latex")]
impl From<crate::MatrixAuthoringError> for AuthoringFailure {
    fn from(error: crate::MatrixAuthoringError) -> Self {
        use crate::MatrixAuthoringError::*;
        match error {
            EmptyMatrix => Self::new("input", "matrix.empty", error),
            RaggedRows { .. } => Self::new("input", "matrix.ragged_rows", error),
            DuplicateEntry => Self::new("input", "matrix.duplicate_entry", error),
            InvalidOption { .. } => Self::new("input", "matrix.invalid_option", error),
            InvalidStructure => Self::new("semantic", "matrix.invalid_structure", error),
            Text(error) => error.into(),
            #[cfg(feature = "latex")]
            Numeric(error) => error.into(),
            Semantic(error) => error.into(),
        }
    }
}
impl From<crate::FamilyCallbackPaintError> for AuthoringFailure {
    fn from(error: crate::FamilyCallbackPaintError) -> Self {
        use crate::FamilyCallbackPaintError::*;
        match error {
            Authoring(e) => Self::from(e),
            Store(e) => Self::from(e),
            Callback(e) => Self::caused_by("callback.family.read", e.to_string(), e.into()),
            StaleRevision { .. } => {
                Self::new("stale_handle", "callback.family.stale_revision", error)
            }
            InvalidPaint(cause) => Self::caused_by(
                "callback.family.invalid_paint",
                cause.to_string(),
                cause.into(),
            ),
        }
    }
}

impl From<String> for AuthoringFailure {
    fn from(message: String) -> Self {
        Self::new("unclassified", "unclassified", message)
    }
}
impl From<&str> for AuthoringFailure {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

impl AuthoringFailure {
    /// Keep the existing host diagnostics for operations that capture effective state.
    pub fn from_scene_capture(error: AuthoringError) -> Self {
        match error {
            AuthoringError::ExecutionCallback(cause) => {
                Self::caused_by("live.callback", cause.to_string(), cause.into())
            }
            AuthoringError::ExecutionPublication(cause) => {
                LiveSessionError::Publication(cause).into()
            }
            other => LiveSessionError::from(other).into(),
        }
    }

    /// Preserve resource and compiler diagnostics for Scene text publication.
    #[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
    pub fn from_scene_text(error: crate::TextAuthoringError, running: bool) -> Self {
        use crate::TextAuthoringError;
        if !running {
            return error.into();
        }
        match error {
            TextAuthoringError::Semantic(AuthoringError::ExecutionPublication(error)) => {
                LiveSessionError::Publication(error)
            }
            other => LiveSessionError::Text(other),
        }
        .into()
    }

    /// Preserve numeric resource and formatting diagnostics across Scene phases.
    #[cfg(feature = "latex")]
    pub fn from_scene_number(error: crate::NumericAuthoringError, running: bool) -> Self {
        use crate::NumericAuthoringError;
        if !running {
            return error.into();
        }
        match error {
            NumericAuthoringError::Text(error) => Self::from_scene_text(error, true),
            NumericAuthoringError::Semantic(error) => Self::from(error),
            other => LiveSessionError::Mobject(other.to_string()).into(),
        }
    }

    /// Project vector-field preparation and Scene publication with the existing host codes.
    pub fn from_scene_vector_field(
        error: crate::ArrowVectorFieldAuthoringError,
        running: bool,
    ) -> Self {
        match error {
            crate::ArrowVectorFieldAuthoringError::Authoring(error) => {
                Self::from_scene_mutation(error, running)
            }
            error => error.into(),
        }
    }

    /// Project a Scene mutation through the host's existing running error codes.
    pub fn from_scene_mutation(error: AuthoringError, running: bool) -> Self {
        if !running {
            return error.into();
        }
        match error {
            error @ AuthoringError::ExecutionCallback(_) => return Self::from_scene_capture(error),
            AuthoringError::ExecutionPublication(error) => LiveSessionError::Publication(error),
            AuthoringError::ExecutionAnimation(error) => LiveSessionError::Activation(error),
            other => other.into(),
        }
        .into()
    }
}

impl From<crate::ArrowVectorFieldAuthoringError> for AuthoringFailure {
    fn from(error: crate::ArrowVectorFieldAuthoringError) -> Self {
        use crate::{ArrowVectorFieldAuthoringError as E, StaticVectorFieldError as Planning};
        let code = match error {
            E::Authoring(error) => return error.into(),
            E::Planning(error) => {
                let code = match error {
                    Planning::InvalidRange { .. } => "vector_field.invalid_range",
                    Planning::SampleCountOverflow => "vector_field.sample_count_overflow",
                    Planning::NonFiniteFieldOutput { .. } => "vector_field.non_finite_output",
                    Planning::NonFiniteDisplayedLength { .. } => "vector_field.non_finite_length",
                };
                return Self::new("invalid_input", code, error);
            }
            E::InvalidColorConfiguration(reason) => {
                return Self::new(
                    "invalid_input",
                    "vector_field.invalid_color_configuration",
                    reason,
                );
            }
            E::NonFiniteColorSchemeOutput { sample_index } => {
                return Self::new("invalid_input", "vector_field.non_finite_color_scheme",
                    format!("vector-field color scheme returned a non-finite value at sample {sample_index}"));
            }
            E::SampleOutOfRange(_) => "vector_field.sample_index",
            E::MissingVector(_) => "vector_field.missing_vector",
            E::MissingLength(_) => "vector_field.missing_length",
            E::MissingColorValue(_) => "vector_field.missing_color_value",
            E::DefaultLength => "vector_field.default_length",
            E::DefaultColorScheme => "vector_field.default_color_scheme",
            E::NotGradient => "vector_field.not_gradient",
            E::InvalidColor => "vector_field.invalid_color",
        };
        Self::new("invalid_input", code, error)
    }
}

impl From<AuthoringError> for AuthoringFailure {
    fn from(error: AuthoringError) -> Self {
        let message = error.to_string();
        match error {
            AuthoringError::AudioResource(_) => {
                Self::new("invalid_input", "authoring.audio_resource", message)
            }
            AuthoringError::InvalidRig2d(_) => {
                Self::new("invalid_input", "rig_2d.invalid_input", message)
            }
            AuthoringError::AudioClip(_) => {
                Self::new("invalid_input", "authoring.audio_clip", message)
            }
            AuthoringError::Narration(_) => {
                Self::new("invalid_input", "authoring.narration", message)
            }
            AuthoringError::EffectParameter(_) => {
                Self::new("invalid_input", "effect.invalid_parameter", message)
            }
            AuthoringError::GeometryClip(_) => {
                Self::new("invalid_input", "effect.invalid_geometry_clip", message)
            }
            AuthoringError::PaintTransition(_) => {
                Self::new("invalid_input", "paint.invalid_transition", message)
            }
            AuthoringError::EffectNotFound { .. } => {
                Self::new("invalid_input", "effect.not_found", message)
            }
            AuthoringError::EffectOwnerMismatch { .. } => {
                Self::new("foreign_handle", "effect.foreign_owner", message)
            }
            AuthoringError::EffectCaptureMismatch { .. } => {
                Self::new("stale_publication", "effect.capture_mismatch", message)
            }
            AuthoringError::ForeignStore => {
                Self::new("foreign_handle", "authoring.foreign_store", message)
            }
            AuthoringError::Semantic(cause) => {
                Self::caused_by("authoring.semantic", message, cause.into())
            }
            AuthoringError::Transaction(cause) => {
                Self::caused_by("authoring.transaction", message, cause.into())
            }
            AuthoringError::ExecutionCallback(cause) => {
                Self::caused_by("authoring.execution_callback", message, cause.into())
            }
            AuthoringError::ExecutionAnimation(cause) => Self::caused_by(
                "authoring.execution_animation",
                message,
                Self::unclassified("execution.animation", &cause),
            ),
            #[cfg(feature = "image-decode")]
            AuthoringError::ImageDecode(_) => {
                Self::new("invalid_input", "authoring.image_input", message)
            }
            AuthoringError::ImageResource(_) => {
                Self::new("invalid_input", "authoring.image_input", message)
            }
            AuthoringError::MissingImageResource(_) => Self::new(
                "missing_resource",
                "authoring.missing_image_resource",
                message,
            ),
            AuthoringError::MissingGeometryResource(_) => Self::new(
                "missing_resource",
                "authoring.missing_geometry_resource",
                message,
            ),
            AuthoringError::MissingTextResource(_) => Self::new(
                "missing_resource",
                "authoring.missing_text_resource",
                message,
            ),
            AuthoringError::Unsupported(cause) => Self::caused_by(
                "authoring.unsupported",
                message,
                Self::new(
                    "unsupported_operation",
                    "authoring.unsupported_operation",
                    cause,
                ),
            ),
            AuthoringError::InvalidRenderNumber { .. } => {
                Self::new("invalid_input", "authoring.invalid_render_number", message)
            }
            AuthoringError::NonPositiveNumber { .. } => {
                Self::new("invalid_input", "authoring.non_positive_number", message)
            }
            AuthoringError::InvalidOpacity { .. } => {
                Self::new("invalid_input", "authoring.invalid_opacity", message)
            }
            AuthoringError::InvalidEllipseDimensions { .. } => Self::new(
                "invalid_input",
                "authoring.invalid_ellipse_dimensions",
                message,
            ),
            AuthoringError::NonFiniteGeometry => {
                Self::new("invalid_input", "authoring.non_finite_geometry", message)
            }
            AuthoringError::ManimPointArrayLengthMismatch { .. } => Self::new(
                "invalid_input",
                "authoring.manim_point_array_length",
                message,
            ),
            AuthoringError::NonFiniteObjectState => Self::new(
                "invalid_input",
                "authoring.non_finite_object_state",
                message,
            ),
            AuthoringError::InvalidCameraMotionInput(_) => {
                Self::new("invalid_input", "camera.invalid_motion", message)
            }
            AuthoringError::InvalidAnimationDeclaration(_) => Self::new(
                "invalid_input",
                "authoring.invalid_animation_declaration",
                message,
            ),
            AuthoringError::CameraMotionAlreadyActive => {
                Self::new("lifecycle", "camera.motion_active", message)
            }
            AuthoringError::NonFiniteTransform => {
                Self::new("invalid_input", "authoring.non_finite_transform", message)
            }
            AuthoringError::NonFiniteStyle => {
                Self::new("invalid_input", "authoring.non_finite_style", message)
            }
            AuthoringError::NegativeStrokeWidth(_) => {
                Self::new("invalid_input", "authoring.negative_stroke_width", message)
            }
            AuthoringError::InvalidStrokeWidthMode(_) => Self::new(
                "invalid_input",
                "authoring.invalid_stroke_width_mode",
                message,
            ),
            AuthoringError::InvalidStrokeJoin(_) => {
                Self::new("invalid_input", "authoring.invalid_stroke_join", message)
            }
            AuthoringError::InvalidStrokeCap(_) => {
                Self::new("invalid_input", "authoring.invalid_stroke_cap", message)
            }
            AuthoringError::NonFiniteDirection => {
                Self::new("invalid_input", "authoring.non_finite_direction", message)
            }
            AuthoringError::SurfaceGeometry(_) => {
                Self::new("invalid_input", "spatial.invalid_mesh", message)
            }
            AuthoringError::InvalidSurfaceColorScale => {
                Self::new("invalid_input", "surface.invalid_color_scale", message)
            }
            AuthoringError::EmptyColorGradient => {
                Self::new("invalid_input", "authoring.empty_color_gradient", message)
            }
            AuthoringError::ZeroDirection => {
                Self::new("invalid_input", "authoring.zero_direction", message)
            }
            AuthoringError::NonFiniteLineEndpoints => Self::new(
                "invalid_input",
                "authoring.non_finite_line_endpoints",
                message,
            ),
            AuthoringError::DegenerateLine => {
                Self::new("invalid_input", "authoring.degenerate_line", message)
            }
            AuthoringError::UnorderedBounds(_) => {
                Self::new("invalid_input", "authoring.unordered_bounds", message)
            }
            AuthoringError::InvalidDimension(_) => {
                Self::new("invalid_input", "authoring.invalid_dimension", message)
            }
            AuthoringError::ZeroStretchTarget => {
                Self::new("invalid_input", "authoring.zero_stretch_target", message)
            }
            AuthoringError::ZeroMatchHeight => {
                Self::new("invalid_input", "authoring.zero_match_height", message)
            }
            AuthoringError::ZeroMatchWidth => {
                Self::new("invalid_input", "authoring.zero_match_width", message)
            }
            AuthoringError::MissingLayoutBounds(_) => {
                Self::new("invalid_input", "authoring.missing_layout_bounds", message)
            }
            AuthoringError::InvalidSubmobjectIndex { .. } => Self::new(
                "invalid_input",
                "authoring.invalid_submobject_index",
                message,
            ),
            AuthoringError::ZeroSliceStep => {
                Self::new("invalid_input", "authoring.zero_slice_step", message)
            }
            AuthoringError::InvalidGridDimensions { .. } => Self::new(
                "invalid_input",
                "authoring.invalid_grid_dimensions",
                message,
            ),
            AuthoringError::InvalidFlipAxis => {
                Self::new("invalid_input", "authoring.invalid_flip_axis", message)
            }
            AuthoringError::InvalidGridOption(_) => {
                Self::new("invalid_input", "authoring.invalid_grid_option", message)
            }
            AuthoringError::InvalidClickActionDeclaration { .. } => {
                Self::new("invalid_input", "click.invalid_declaration", message)
            }
            AuthoringError::InvalidClickActionOptions => {
                Self::new("invalid_input", "click.invalid_options", message)
            }
            AuthoringError::InvalidPolygonOptions(_) => Self::new(
                "invalid_input",
                "authoring.invalid_polygon_options",
                message,
            ),
            AuthoringError::InvalidSketchStroke(_) => {
                Self::new("invalid_input", "authoring.invalid_sketch_stroke", message)
            }
            AuthoringError::MissingAngleValue => {
                Self::new("invalid_input", "angle.value_missing", message)
            }
            AuthoringError::InvalidAngleOptions(_) => {
                Self::new("invalid_input", "authoring.invalid_angle_options", message)
            }
            AuthoringError::InsufficientGridCapacity { .. } => Self::new(
                "invalid_input",
                "authoring.insufficient_grid_capacity",
                message,
            ),
            AuthoringError::AlreadyScopedTracker(_) => {
                Self::new("invalid_input", "authoring.already_scoped_tracker", message)
            }
            AuthoringError::EmptyInputName { .. } => {
                Self::new("invalid_input", "authoring.empty_input_name", message)
            }
            AuthoringError::CameraRequiresEmptyScene(_) => Self::new(
                "invalid_input",
                "authoring.camera_requires_empty_scene",
                message,
            ),
            AuthoringError::FamilyPairing(cause) => {
                Self::caused_by("authoring.family_pairing", message, cause.into())
            }
            AuthoringError::VectorLowering(cause) => Self::caused_by(
                "authoring.vector_lowering",
                message,
                Self::new("invalid_input", "vector.invalid_coordinates", cause),
            ),
            AuthoringError::GeometryResource(cause) => {
                Self::caused_by("authoring.geometry_resource", message, cause.into())
            }
            AuthoringError::NoSubpathForClose { .. } => {
                Self::new("index_error", "path.close_without_subpath", message)
            }
            AuthoringError::PathQuery(noon_geometry::PathProportionError::UnpairedAnchors {
                ..
            }) => Self::new("invalid_input", "path.unpaired_anchors", message),
            AuthoringError::PathQuery(cause) => {
                Self::new("invalid_input", "path.invalid_query", cause)
            }
            AuthoringError::PointArrayShape(cause) => {
                Self::new("invalid_input", "point.array_shape", cause)
            }
            AuthoringError::MorphQuery(cause) => {
                Self::new("invalid_input", "path.invalid_morph_query", cause)
            }
            AuthoringError::Boolean(cause) => {
                Self::new("invalid_input", "path.invalid_boolean", cause)
            }
            AuthoringError::Arc(cause) => Self::caused_by(
                "authoring.arc",
                message,
                Self::new("invalid_input", "arc.invalid_input", cause),
            ),
            AuthoringError::Elbow(cause) => Self::caused_by(
                "authoring.elbow",
                message,
                Self::new("invalid_input", "elbow.invalid_input", cause),
            ),
            AuthoringError::RoundedRectangle(cause) => Self::caused_by(
                "authoring.rounded_rectangle",
                message,
                Self::new("invalid_input", "rounded_rectangle.invalid_input", cause),
            ),
            AuthoringError::DashedLine(cause) => Self::caused_by(
                "authoring.dashed_line",
                message,
                Self::new("invalid_input", "dashed_line.invalid_input", cause),
            ),
            AuthoringError::Signal(cause) => {
                Self::caused_by("authoring.signal", message, cause.into())
            }
            AuthoringError::SignalBinding(cause) => {
                Self::caused_by("authoring.signal_binding", message, cause.into())
            }
            AuthoringError::ScalarQuery(cause) => {
                Self::caused_by("authoring.scalar_query", message, cause.into())
            }
            // The public producer is non-exhaustive; future domains must opt in
            // with a reviewed projection, not silently acquire a guessed class.
            other => Self::unclassified("authoring.unclassified", &other),
        }
    }
}

impl From<noon_core::AnimationOptionsError> for AuthoringFailure {
    fn from(error: noon_core::AnimationOptionsError) -> Self {
        use noon_core::AnimationOptionsError as E;
        let (category, code) = match &error {
            E::UnsupportedPathArc(_) => ("unsupported_operation", "animation.unsupported_path_arc"),
            E::UnsupportedReverseRateFunction => {
                ("unsupported_operation", "animation.unsupported_reverse")
            }
            E::UnsupportedLagRatio(_) => {
                ("unsupported_operation", "animation.unsupported_lag_ratio")
            }
            E::InvalidRunTime(_) => ("invalid_input", "animation.invalid_run_time"),
            E::InvalidLagRatio(_) => ("invalid_input", "animation.invalid_lag_ratio"),
            E::InvalidPathArc(_) => ("invalid_input", "animation.invalid_path_arc"),
        };
        Self::new(category, code, error)
    }
}

impl From<noon_core::GeometryResourceError> for AuthoringFailure {
    fn from(error: noon_core::GeometryResourceError) -> Self {
        use noon_core::GeometryResourceError as E;
        match error {
            E::NonFinitePath => Self::new("invalid_input", "geometry.non_finite_path", error),
            E::UnknownResource(_) => {
                Self::new("missing_resource", "geometry.unknown_resource", error)
            }
            _ => Self::unclassified("geometry.unclassified", &error),
        }
    }
}

impl From<noon_core::SemanticFamilyPairingError> for AuthoringFailure {
    fn from(error: noon_core::SemanticFamilyPairingError) -> Self {
        use noon_core::SemanticFamilyPairingError as E;
        let (category, code) = match &error {
            E::UnknownNode(_) => ("stale_handle", "family_pairing.unknown_node"),
            E::RootIsNotFamily(_) => ("invalid_input", "family_pairing.not_family"),
            E::Empty => ("invalid_input", "family_pairing.empty"),
            E::TopologyMismatch { .. } => {
                ("unsupported_operation", "family_pairing.topology_mismatch")
            }
            E::UnsupportedLeaf(_) => ("unsupported_operation", "family_pairing.unsupported_leaf"),
            E::AliasMismatch { .. } => ("unsupported_operation", "family_pairing.alias_mismatch"),
        };
        Self::new(category, code, error)
    }
}

impl From<noon_core::SemanticSignalError> for AuthoringFailure {
    fn from(error: noon_core::SemanticSignalError) -> Self {
        use noon_core::SemanticSignalError as E;
        let (category, code) = match &error {
            E::UnknownSignal(_) => ("stale_handle", "signal.unknown_signal"),
            E::NotSignal(_) => ("invalid_input", "signal.not_signal"),
            E::NonFiniteValue => ("invalid_input", "signal.non_finite_value"),
            E::DependencyCycle(_) => ("invalid_input", "signal.dependency_cycle"),
            E::InvalidNativeInputInitialValue { .. } => {
                ("invalid_input", "signal.invalid_initial_value")
            }
            E::InvalidUnaryExpression { .. } => {
                ("invalid_input", "signal.invalid_unary_expression")
            }
            E::InvalidBinaryExpression { .. } => {
                ("invalid_input", "signal.invalid_binary_expression")
            }
            E::SourceTypeMismatch { .. } => ("invalid_input", "signal.source_type_mismatch"),
            E::NativeInputRequiresInputSignal { .. } => {
                ("invalid_input", "signal.native_input_requires_input")
            }
            E::NativeInputTypeMismatch { .. } => {
                ("invalid_input", "signal.native_input_type_mismatch")
            }
            E::TimelineOwnedSignal { .. } => ("unsupported_operation", "signal.timeline_owned"),
            E::NativeOwnedSignal { .. } => ("unsupported_operation", "signal.native_owned"),
        };
        Self::new(category, code, error)
    }
}

impl From<noon_core::SemanticSignalBindingError> for AuthoringFailure {
    fn from(error: noon_core::SemanticSignalBindingError) -> Self {
        use noon_core::SemanticSignalBindingError as E;
        let message = error.to_string();
        match error {
            E::Signal(cause) => Self::caused_by("binding.signal", message, cause.into()),
            E::Target(cause) => Self::caused_by("binding.target", message, cause.into()),
            E::TypeMismatch { .. } => Self::new("invalid_input", "binding.type_mismatch", message),
            E::PropertyAlreadyBound { .. } => {
                Self::new("invalid_input", "binding.property_already_bound", message)
            }
        }
    }
}

impl From<noon_core::SemanticScalarSignalQueryError> for AuthoringFailure {
    fn from(error: noon_core::SemanticScalarSignalQueryError) -> Self {
        use noon_core::SemanticScalarSignalQueryError as E;
        let message = error.to_string();
        match error {
            E::Signal(cause) => Self::caused_by("scalar_query.signal", message, cause.into()),
            E::NotInputSignal(_) => Self::new("invalid_input", "scalar_query.not_input", message),
            E::NonScalarSignal(_) => Self::new("invalid_input", "scalar_query.non_scalar", message),
            E::InvalidTime => Self::new("invalid_input", "scalar_query.invalid_time", message),
        }
    }
}

#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
impl From<crate::TextPartAuthoringError> for AuthoringFailure {
    fn from(error: crate::TextPartAuthoringError) -> Self {
        match error {
            crate::TextPartAuthoringError::Authoring(cause) => AuthoringFailure::from(cause),
            crate::TextPartAuthoringError::NotText(_) => {
                AuthoringFailure::new("unsupported_operation", "text_parts.not_text", error)
            }
            crate::TextPartAuthoringError::Query(crate::TextPartQueryError::MissingGeometry(_)) => {
                AuthoringFailure::new("invalid_state", "text_parts.missing_geometry", error)
            }
            crate::TextPartAuthoringError::Query(
                crate::TextPartQueryError::UnsupportedGeometry(_),
            ) => AuthoringFailure::new(
                "unsupported_operation",
                "text_parts.unsupported_geometry",
                error,
            ),
            crate::TextPartAuthoringError::Query(crate::TextPartQueryError::InvalidSourceSpan) => {
                AuthoringFailure::new("invalid_input", "text_parts.invalid_source_span", error)
            }
            crate::TextPartAuthoringError::Query(
                crate::TextPartQueryError::NonContiguousClusters,
            ) => AuthoringFailure::new(
                "unsupported_operation",
                "text_parts.non_contiguous_clusters",
                error,
            ),
            crate::TextPartAuthoringError::Query(
                crate::TextPartQueryError::NonContiguousVectors,
            ) => AuthoringFailure::new(
                "unsupported_operation",
                "text_parts.non_contiguous_vectors",
                error,
            ),
        }
    }
}

#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
impl From<crate::TextAuthoringError> for AuthoringFailure {
    fn from(error: crate::TextAuthoringError) -> Self {
        use crate::TextAuthoringError as E;
        let message = error.to_string();
        match error {
            E::InvalidFontSize(_) => Self::new("invalid_input", "text.invalid_font_size", message),
            E::InvalidOpacity(_) => Self::new("invalid_input", "text.invalid_opacity", message),
            #[cfg(feature = "native-text")]
            E::TextSourceStyle(_) => Self::new("invalid_input", "text.source_style", message),
            #[cfg(feature = "native-text")]
            E::InvalidTextColorSelector(_) => {
                Self::new("invalid_input", "text.invalid_color_selector", message)
            }
            #[cfg(feature = "native-text")]
            E::TextColorUnsupportedSourceKind(_) => {
                Self::new("unsupported_operation", "text.color_source_kind", message)
            }
            E::FontUnavailable(_) => {
                Self::new("missing_resource", "text.font_unavailable", message)
            }
            E::MissingGeometryResource => {
                Self::new("missing_resource", "text.missing_geometry", message)
            }
            E::MissingFontResource => Self::new("missing_resource", "text.missing_font", message),
            E::Semantic(cause) => Self::caused_by("text.authoring", message, cause.into()),
            E::Import(cause) => Self::caused_by("text.import", message, cause.into()),
            // Provider diagnostics remain attached, without inventing provider policy.
            other => Self::unclassified("text.provider", &other),
        }
    }
}

impl From<noon_core::SemanticTextImportError> for AuthoringFailure {
    fn from(error: noon_core::SemanticTextImportError) -> Self {
        use noon_core::SemanticTextImportError as E;
        match error {
            E::MissingFont(_) => Self::new("missing_resource", "text_import.missing_font", error),
            E::MissingGeometry(_) => {
                Self::new("missing_resource", "text_import.missing_geometry", error)
            }
            E::UnsupportedGeometry(_) => Self::new(
                "unsupported_operation",
                "text_import.unsupported_geometry",
                error,
            ),
            E::NonFiniteGeometry(_) => {
                Self::new("invalid_input", "text_import.non_finite_geometry", error)
            }
            E::Validation(ref cause) => Self::caused_by(
                "text_import.validation",
                error.to_string(),
                Self::new("invalid_input", "text.invalid_resource", cause),
            ),
            E::Font(ref cause) => Self::caused_by(
                "text_import.font",
                error.to_string(),
                Self::new("invalid_input", "text.invalid_font", cause),
            ),
        }
    }
}

impl From<SemanticSceneOperationError> for AuthoringFailure {
    fn from(error: SemanticSceneOperationError) -> Self {
        use SemanticSceneOperationError as E;
        let message = error.to_string();
        let (category, code) = match error {
            E::UnknownNode(_) => ("stale_handle", "semantic.unknown_node"),
            E::NotSemanticObject(_) => ("invalid_input", "semantic.not_object"),
            E::NotSemanticFamily(_) => ("invalid_input", "semantic.not_family"),
            E::NotSemanticAuthoringNode(_) => ("invalid_input", "semantic.not_authoring_node"),
            E::DuplicateMembershipTarget(_) => ("invalid_input", "membership.duplicate_target"),
            E::InvalidPendingAdmission(_) => {
                ("invalid_input", "membership.invalid_pending_admission")
            }
            E::MissingMembershipTarget(_) => ("invalid_input", "membership.missing_target"),
            E::AmbiguousMembershipTarget(_) => ("invalid_input", "membership.ambiguous_target"),
            E::AmbiguousCrossRootAlias(_) => {
                ("unsupported_operation", "membership.cross_root_alias")
            }
            E::GraphMutationRequiresTransaction(_) => {
                ("unsupported_operation", "graph.requires_transaction")
            }
            E::Store(cause) => return Self::caused_by("semantic.store", message, cause.into()),
        };
        Self::new(category, code, message)
    }
}

impl From<SemanticStoreError> for AuthoringFailure {
    fn from(error: SemanticStoreError) -> Self {
        use SemanticStoreError as E;
        let (category, code) = match &error {
            E::UnknownNode(_) => ("stale_handle", "store.unknown_node"),
            E::NotFamily(_) => ("invalid_input", "store.not_family"),
            E::NotEffect(_) => ("invalid_input", "store.not_effect"),
            E::EffectCannotBeMember(_) => ("invalid_input", "store.effect_not_painter_member"),
            E::NotAudioClip(_) => ("invalid_input", "store.not_audio_clip"),
            E::AudioClipCannotBeMember(_) => {
                ("invalid_input", "store.audio_clip_not_painter_member")
            }
            E::NotFamilyMember { .. } => ("invalid_input", "store.not_family_member"),
            E::FamilyCycle { .. } => ("invalid_input", "store.family_cycle"),
            E::DuplicateSourceIdentity(_) => ("invalid_input", "store.duplicate_source_identity"),
            E::FamilyMultiplicityOverflow(_) => {
                ("invalid_input", "store.family_multiplicity_overflow")
            }
        };
        Self::new(category, code, error)
    }
}

impl From<SemanticMutationTransactionError> for AuthoringFailure {
    fn from(error: SemanticMutationTransactionError) -> Self {
        use SemanticMutationTransactionError as E;
        let message = error.to_string();
        match error {
            E::Object { error, .. } => Self::caused_by("transaction.object", message, error.into()),
            E::Signal { error, .. } => Self::caused_by("transaction.signal", message, error.into()),
            E::Family { error, .. } => Self::caused_by("transaction.family", message, error.into()),
            E::AnimationTarget { error, .. } => {
                Self::caused_by("transaction.animation_target", message, error.into())
            }
            E::Node { error, .. } => Self::caused_by("transaction.node", message, error.into()),
            E::DuplicateEffectParameter { .. } => Self::new(
                "invalid_input",
                "transaction.duplicate_effect_parameter",
                message,
            ),
            E::InvalidEffectAttachment { .. } => Self::new(
                "invalid_input",
                "transaction.invalid_effect_attachment",
                message,
            ),
            E::EffectParameter { .. } => {
                Self::new("invalid_input", "effect.invalid_parameter", message)
            }
            E::NonFinitePropertyValue { .. } => Self::new(
                "invalid_input",
                "transaction.non_finite_property_value",
                message,
            ),
            E::UnsupportedPropertyWrite { .. } => Self::new(
                "unsupported_operation",
                "transaction.unsupported_property_write",
                message,
            ),
            E::DuplicateFamilyEdge { .. } => Self::new(
                "invalid_input",
                "transaction.duplicate_family_edge",
                message,
            ),
            E::DuplicateFamilyOrder { .. } => Self::new(
                "invalid_input",
                "transaction.duplicate_family_order",
                message,
            ),
            E::FamilyEdgeUsesRemovedNode { .. }
            | E::FamilyOrderUsesRemovedNode { .. }
            | E::TargetRemoved { .. } => {
                Self::new("stale_handle", "transaction.removed_node", message)
            }
            other => Self::unclassified("transaction.unclassified", &other),
        }
    }
}

// Callback transactions already have typed shared errors. Preserve their domain
// causes here; decoder/player-local String failures remain explicitly unclassified.
impl From<ExecutionSessionCallbackReadError> for AuthoringFailure {
    fn from(error: ExecutionSessionCallbackReadError) -> Self {
        use ExecutionSessionCallbackReadError as E;
        let message = error.to_string();
        match error {
            E::NoPendingPhase => Self::new(
                "stale_publication",
                "callback_read.no_pending_phase",
                message,
            ),
            E::StaleToken { expected, actual } => Self::new(
                "stale_publication",
                "callback_read.stale_token",
                format!("{message}; expected {expected:?}, actual {actual:?}"),
            ),
            E::UnknownSignal(_) => {
                Self::new("stale_handle", "callback_read.unknown_signal", message)
            }
            E::NonScalarSignal(_) => {
                Self::new("invalid_input", "callback_read.non_scalar_signal", message)
            }
            E::UnknownObject(_) => {
                Self::new("stale_handle", "callback_read.unknown_object", message)
            }
        }
    }
}

impl From<ExecutionSessionCallbackError> for AuthoringFailure {
    fn from(error: ExecutionSessionCallbackError) -> Self {
        use ExecutionSessionCallbackError as E;
        let message = error.to_string();
        match error {
            E::NoPendingPhase => {
                Self::new("stale_publication", "callback.no_pending_phase", message)
            }
            E::StaleToken { expected, actual } => Self::new(
                "stale_publication",
                "callback.stale_token",
                format!("{message}; expected {expected:?}, actual {actual:?}"),
            ),
            E::UnknownObject(_) => Self::new("stale_handle", "callback.unknown_object", message),
            E::Read(cause) => Self::caused_by("callback.read", message, cause.into()),
            E::Evaluation(cause) => Self::caused_by("callback.evaluation", message, cause.into()),
            E::Publication(cause) => Self::caused_by("callback.publication", message, cause.into()),
            E::InvalidEffectiveWrite(cause) => Self::caused_by(
                "callback.invalid_effective_write",
                message,
                Self::unclassified("runtime.effective_write", &cause),
            ),
            E::Commit(cause) => Self::caused_by(
                "callback.commit",
                message,
                Self::unclassified("runtime.frame_commit", &cause),
            ),
            // Advance/driver policy is outside this transaction-boundary slice.
            other => Self::unclassified("callback.unclassified", &other),
        }
    }
}

impl From<ExecutionSessionPublicationError> for AuthoringFailure {
    fn from(error: ExecutionSessionPublicationError) -> Self {
        use ExecutionSessionPublicationError as E;
        let message = error.to_string();
        match error {
            E::Interaction(_) => Self::unclassified("publication.interaction", &error),
            E::AudioExecutionImmutable => Self::new(
                "unsupported",
                "publication.audio_execution_immutable",
                message,
            ),
            E::PlaybackControlsExecutionImmutable => Self::new(
                "unsupported",
                "publication.playback_controls_execution_immutable",
                message,
            ),
            E::ReplaySealed => Self::new("invalid_state", "publication.replay_sealed", message),
            E::ExternalEffectPreparationRequired => Self::new(
                "pending_work",
                "publication.effect_preparation_required",
                message,
            ),
            E::RequiredCallbackPending => {
                Self::new("pending_work", "publication.callback_pending", message)
            }
            E::SegmentCompletionPending => {
                Self::new("pending_work", "publication.segment_pending", message)
            }
            E::AuthoringPreviewActive => Self::new(
                "invalid_state",
                "publication.authoring_preview_active",
                message,
            ),
            E::TranslationDragActive => Self::new(
                "pending_work",
                "publication.translation_drag_active",
                message,
            ),
            E::ForeignSemanticStore => {
                Self::new("foreign_handle", "publication.foreign_store", message)
            }
            E::StaleSceneRevision { .. } => Self::new(
                "stale_publication",
                "publication.stale_scene_revision",
                message,
            ),
            E::UnknownObject(_) => Self::new("stale_handle", "publication.unknown_object", message),
            E::Geometry(cause) => Self::caused_by("publication.geometry", message, cause.into()),
            E::Semantic(cause) => Self::caused_by("publication.semantic", message, cause.into()),
            E::Lowering(cause) => Self::caused_by("publication.lowering", message, cause.into()),
            E::Runtime(cause) => Self::caused_by(
                "publication.runtime",
                message,
                Self::unclassified("runtime.publication", &cause),
            ),
            E::NumericText(cause) => Self::caused_by(
                "publication.numeric_text",
                message,
                Self::unclassified("runtime.numeric_text", &cause),
            ),
            E::ExecutionSlot(cause) => Self::caused_by(
                "publication.execution_slot",
                message,
                Self::unclassified("runtime.execution_slot", &cause),
            ),
        }
    }
}

impl From<noon_compile::SemanticPublicationLoweringError> for AuthoringFailure {
    fn from(error: noon_compile::SemanticPublicationLoweringError) -> Self {
        use noon_compile::SemanticPublicationLoweringError as E;
        let code = match &error {
            E::PlaybackControlUnavailable { .. } => "lowering.playback_control_unavailable",
            E::UnsupportedMutation { .. } => "lowering.unsupported_mutation",
            E::UnsupportedReactiveMembership { .. } => "lowering.unsupported_reactive_membership",
            E::UnsupportedCameraMembership { .. } => "lowering.unsupported_camera_membership",
            E::UnsupportedNodeRemoval { .. } => "lowering.unsupported_node_removal",
            E::Value(noon_compile::SemanticLoweringError::UnsupportedEffectProfile { .. }) => {
                "effect.unsupported_source_profile"
            }
            // Other lowering producer domains are consumed by later R2 slices.
            _ => return Self::unclassified("lowering.unclassified", &error),
        };
        Self::new("unsupported_operation", code, error)
    }
}

impl From<ExecutionSegmentError> for AuthoringFailure {
    fn from(error: ExecutionSegmentError) -> Self {
        let code = match &error {
            ExecutionSegmentError::InvalidDuration(_) => "segment.invalid_duration",
            ExecutionSegmentError::EndTimeOverflow { .. } => "segment.end_time_overflow",
        };
        Self::new("invalid_input", code, error)
    }
}

impl From<ExecutionSegmentCompletionError> for AuthoringFailure {
    fn from(error: ExecutionSegmentCompletionError) -> Self {
        use ExecutionSegmentCompletionError as E;
        let message = error.to_string();
        match error {
            E::ForeignSegment { .. } => {
                Self::new("foreign_handle", "completion.foreign_segment", message)
            }
            E::NoPendingCompletion => Self::new(
                "stale_publication",
                "completion.no_pending_completion",
                message,
            ),
            E::StaleSegment { .. } => {
                Self::new("stale_publication", "completion.stale_segment", message)
            }
            E::NotAtBoundary { .. } => {
                Self::new("pending_work", "completion.not_at_boundary", message)
            }
            E::RequiredCallbackPending => {
                Self::new("pending_work", "completion.callback_pending", message)
            }
            E::CallbackNotCoherent => {
                Self::new("pending_work", "completion.callback_not_coherent", message)
            }
            E::CallbackTerminated(_) => Self::new(
                "callback_failure",
                "completion.callback_terminated",
                message,
            ),
            E::MissingLifecycleRoot(_) => {
                Self::new("stale_handle", "completion.missing_lifecycle_root", message)
            }
            E::UnsupportedHostDriverRelease(_) => Self::new(
                "unsupported_operation",
                "completion.unsupported_host_driver_release",
                message,
            ),
            E::Publication(cause) => {
                Self::caused_by("completion.publication", message, cause.into())
            }
            other => Self::unclassified("completion.unclassified", &other),
        }
    }
}

// Runtime advancement is already typed. Keep the category and immediate source
// at the optional host boundary; do not reinterpret or preflight the time here.
impl From<noon_runtime::EvaluationError> for AuthoringFailure {
    fn from(error: noon_runtime::EvaluationError) -> Self {
        use noon_runtime::EvaluationError as E;
        let message = error.to_string();
        match error {
            E::InvalidTime(_) => Self::new("invalid_input", "evaluation.invalid_time", message),
            E::NonMonotonicPreparedAdvance { .. } => Self::new(
                "invalid_input",
                "evaluation.non_monotonic_prepared_advance",
                message,
            ),
            E::RequiredCallbackPending => {
                Self::new("pending_work", "evaluation.callback_pending", message)
            }
            E::RequiredCallbackBarrier => Self::new(
                "unsupported_operation",
                "evaluation.callback_barrier",
                message,
            ),
            // Exhaustion and reactive producer domains have no inferred class.
            other => Self::unclassified("evaluation.unclassified", &other),
        }
    }
}

impl From<crate::ExecutionSegmentAdvanceError> for AuthoringFailure {
    fn from(error: crate::ExecutionSegmentAdvanceError) -> Self {
        use crate::ExecutionSegmentAdvanceError as E;
        let message = error.to_string();
        match error {
            E::ForeignSegment { .. } => {
                Self::new("foreign_handle", "advance.foreign_segment", message)
            }
            E::NoPendingCompletion { .. } => Self::new(
                "stale_publication",
                "advance.no_pending_completion",
                message,
            ),
            E::StaleSegment { .. } => {
                Self::new("stale_publication", "advance.stale_segment", message)
            }
            E::Evaluation(cause) => Self::caused_by("advance.evaluation", message, cause.into()),
            E::Callback(cause) => Self::caused_by("advance.callback", message, cause.into()),
        }
    }
}

impl From<LiveSessionError> for AuthoringFailure {
    fn from(error: LiveSessionError) -> Self {
        use LiveSessionError as E;
        let message = error.to_string();
        match error {
            E::Authoring(
                cause @ (AuthoringError::InvalidClickActionOptions
                | AuthoringError::InvalidClickActionDeclaration { .. }),
            ) => cause.into(),
            E::Authoring(cause) => Self::caused_by("live.authoring", message, cause.into()),
            #[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
            E::Text(cause) => Self::caused_by("live.text", message, cause.into()),
            E::ForeignMobjectStore => Self::new("foreign_handle", "live.foreign_store", message),
            E::Segment(cause) => Self::caused_by("live.segment", message, cause.into()),
            E::Advance(cause) => Self::caused_by("live.advance", message, cause.into()),
            E::Completion(cause) => Self::caused_by("live.completion", message, cause.into()),
            E::Publication(cause) => Self::caused_by("live.publication", message, cause.into()),
            E::Activation(cause) => Self::caused_by("live.activation", message, cause.into()),
            other => Self::unclassified("live.unclassified", &other),
        }
    }
}

impl From<crate::ExecutionSessionAnimationError> for AuthoringFailure {
    fn from(error: crate::ExecutionSessionAnimationError) -> Self {
        use crate::ExecutionSessionAnimationError as E;
        let message = error.to_string();
        if let E::AuthoredPublication(cause) = error {
            return Self::caused_by("animation.publication", message, cause.into());
        }
        let code = match &error {
            E::TextGlyph(noon_compile::TextGlyphLoweringError::ConflictingObjectDrivers {
                ..
            })
            | E::PreparedAnimation(
                noon_compile::PreparedSemanticAnimationLoweringError::TextGlyph(
                    noon_compile::TextGlyphLoweringError::ConflictingObjectDrivers { .. },
                ),
            ) => "animation.conflicting_object_drivers",
            E::CreateTarget {
                error: crate::ExecutionSessionCreateError::DuplicateTarget,
                ..
            } => "animation.duplicate_create_target",
            _ => return Self::unclassified("animation.unclassified", &error),
        };
        Self {
            category: "invalid_input",
            ..Self::unclassified(code, &error)
        }
    }
}

#[cfg(feature = "latex")]
impl From<crate::VariableAuthoringError> for AuthoringFailure {
    fn from(error: crate::VariableAuthoringError) -> Self {
        match error {
            crate::VariableAuthoringError::Text(error) => error.into(),
            crate::VariableAuthoringError::Numeric(error) => error.into(),
            crate::VariableAuthoringError::Authoring(error) => error.into(),
        }
    }
}

#[cfg(feature = "latex")]
impl From<crate::NumericAuthoringError> for AuthoringFailure {
    fn from(error: crate::NumericAuthoringError) -> Self {
        match error {
            crate::NumericAuthoringError::Text(error) => error.into(),
            crate::NumericAuthoringError::Semantic(error) => error.into(),
            other => Self::new("invalid_input", "numeric.input", other),
        }
    }
}

impl From<crate::SpatialCompositionError> for AuthoringFailure {
    fn from(error: crate::SpatialCompositionError) -> Self {
        use crate::SpatialCompositionError::*;
        match error {
            Authoring(error) => error.into(),
            FixedFrameRequiresPlanarOrientation => Self::new(
                "unsupported_operation",
                "spatial.fixed_frame_orientation",
                error,
            ),
            CameraOrLightMustRemainWorld => Self::new(
                "unsupported_operation",
                "spatial.camera_light_domain",
                error,
            ),
            MeshMustRemainWorld => Self::new("unsupported_operation", "spatial.mesh_domain", error),
        }
    }
}

impl From<crate::SvgAuthoringError> for AuthoringFailure {
    fn from(error: crate::SvgAuthoringError) -> Self {
        use crate::SvgAuthoringError as E;
        let message = error.to_string();
        match error {
            E::Xml(_) => Self::new("invalid_input", "svg.invalid_xml", message),
            E::Parse(_) => Self::new("invalid_input", "svg.parse", message),
            E::Unsupported(_) => Self::new("unsupported_operation", "svg.unsupported", message),
            E::InvalidTargetDimension { .. } => {
                Self::new("invalid_input", "svg.invalid_target_dimension", message)
            }
            E::Authoring(cause) => {
                let nested = AuthoringFailure::from(cause);
                Self {
                    category: nested.category,
                    code: "svg.authoring",
                    message,
                    cause: Some(Box::new(nested)),
                }
            }
            _ => Self::new("invalid_input", "svg.authoring", message),
        }
    }
}

impl From<crate::integration::playback_clock::ClockError> for AuthoringFailure {
    fn from(error: crate::integration::playback_clock::ClockError) -> Self {
        // Keep the language-facing codes for playback clock errors.
        match error {
            crate::integration::playback_clock::ClockError::InvalidSceneTime(_) => {
                Self::new("invalid_input", "clock.invalid_scene_time", error)
            }
            crate::integration::playback_clock::ClockError::SceneTimeOutsideLoop { .. } => {
                Self::new("invalid_input", "clock.time_outside_loop", error)
            }
            other => Self::unclassified("clock.unclassified", &other),
        }
    }
}
