use noon_core::{
    resolve_transform_animation_options, AnimationDefaults, AnimationOptions,
    AnimationOptionsError, ResolvedAnimationOptions, SemanticNodeId, SemanticSceneOperationError,
    SemanticStore, MANIM_STRAIGHT_PATH_ARC_THRESHOLD,
};

/// One affine transform component that cannot enter the current 2D payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticAffineAnimationField {
    Translation,
    Scale,
    RotationZ,
}

impl std::fmt::Display for SemanticAffineAnimationField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Translation => "translation",
            Self::Scale => "scale",
            Self::RotationZ => "rotation_z",
        })
    }
}

/// Structural payload cases outside the supported ordinary 2D transform subset.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum TransformPayloadValidationIssue {
    ContentChange,
    StyleChange,
    BindingChange,
    DepthChange(SemanticAffineAnimationField),
    Lifecycle { remover: bool, introducer: bool },
    PathArcPayload,
}

/// Read-only validation failure for a TransformTo payload.
///
/// This deliberately covers only store-owned input validation. Execution capture,
/// scheduling, track allocation, and runtime publication belong to generic prepared
/// animation composition lowering.
#[derive(Clone, Debug, PartialEq)]
pub enum SemanticTransformToPayloadError {
    Options(AnimationOptionsError),
    Target {
        node: SemanticNodeId,
        error: SemanticSceneOperationError,
    },
    UnsupportedContentChange,
    UnsupportedStyleChange,
    UnsupportedBindingChange,
    UnsupportedDepthChange(SemanticAffineAnimationField),
    UnsupportedLifecycle {
        remover: bool,
        introducer: bool,
    },
    UnsupportedPathArcPayload,
}

impl std::fmt::Display for SemanticTransformToPayloadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "semantic TransformTo payload validation failed: {self:?}"
        )
    }
}

impl std::error::Error for SemanticTransformToPayloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Options(error) => Some(error),
            Self::Target { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl SemanticTransformToPayloadError {
    /// Whether the source and target are valid semantic objects but request a
    /// payload that the current ordinary 2D transform vocabulary does not support.
    pub const fn is_unsupported_payload(&self) -> bool {
        matches!(
            self,
            Self::UnsupportedContentChange
                | Self::UnsupportedStyleChange
                | Self::UnsupportedBindingChange
                | Self::UnsupportedDepthChange(_)
                | Self::UnsupportedLifecycle { .. }
                | Self::UnsupportedPathArcPayload
        )
    }
}

impl From<TransformPayloadValidationIssue> for SemanticTransformToPayloadError {
    fn from(value: TransformPayloadValidationIssue) -> Self {
        match value {
            TransformPayloadValidationIssue::ContentChange => Self::UnsupportedContentChange,
            TransformPayloadValidationIssue::StyleChange => Self::UnsupportedStyleChange,
            TransformPayloadValidationIssue::BindingChange => Self::UnsupportedBindingChange,
            TransformPayloadValidationIssue::DepthChange(field) => {
                Self::UnsupportedDepthChange(field)
            }
            TransformPayloadValidationIssue::Lifecycle {
                remover,
                introducer,
            } => Self::UnsupportedLifecycle {
                remover,
                introducer,
            },
            TransformPayloadValidationIssue::PathArcPayload => Self::UnsupportedPathArcPayload,
        }
    }
}

/// Validate an inert TransformTo payload before declaration, runtime, or execution
/// identity is created. Language facades use this shared read-only check to select
/// the canonical ordinary transform subset.
pub fn validate_semantic_transform_to_payload(
    store: &SemanticStore,
    target: SemanticNodeId,
    target_state: SemanticNodeId,
    options: AnimationOptions,
) -> Result<(), SemanticTransformToPayloadError> {
    let source = store
        .semantic_object_state_checked(target)
        .map_err(|error| SemanticTransformToPayloadError::Target {
            node: target,
            error,
        })?;
    let target_object = store
        .semantic_object_state_checked(target_state)
        .map_err(|error| SemanticTransformToPayloadError::Target {
            node: target_state,
            error,
        })?;
    let options = resolve_transform_animation_options(AnimationDefaults::MANIM, options, options)
        .map_err(SemanticTransformToPayloadError::Options)?;
    validate_transform_payload_shape(store, source, target_object, options).map_err(Into::into)
}

pub(super) fn validate_transform_payload_shape(
    store: &SemanticStore,
    source: &noon_core::SemanticObjectState,
    target: &noon_core::SemanticObjectState,
    options: ResolvedAnimationOptions,
) -> Result<(), TransformPayloadValidationIssue> {
    if source.style.stroke_flow.is_some() || target.style.stroke_flow.is_some() {
        if source.content != target.content {
            return Err(TransformPayloadValidationIssue::ContentChange);
        }
        super::super::validate_semantic_stroke_flow(target, store, Some(source))
            .map_err(|_| TransformPayloadValidationIssue::StyleChange)?;
        super::super::stroke_flow::validate_stroke_flow_width_animation(
            source.style.stroke_flow,
            source.style.stroke_width,
            target.style.stroke_flow,
            target.style.stroke_width,
        )
        .map_err(|_| TransformPayloadValidationIssue::StyleChange)?;
    }
    if options.remover || options.introducer {
        return Err(TransformPayloadValidationIssue::Lifecycle {
            remover: options.remover,
            introducer: options.introducer,
        });
    }
    if let Some([left, right]) = mesh_endpoints(store, source, target) {
        if options.path_arc.abs() >= MANIM_STRAIGHT_PATH_ARC_THRESHOLD {
            return Err(TransformPayloadValidationIssue::PathArcPayload);
        }
        if source.style != target.style
            || source.spatial_properties() != target.spatial_properties()
            || source.z_index() != target.z_index()
            || !matches!(source.style.fill, Some(noon_core::SemanticPaint::Solid(c)) if c.alpha == 1.)
            || source.style.object_opacity != 1.
            || (source.style.stroke.is_some()
                && left.cairo_appearance().is_none()
                && source.style.stroke_width > 0.)
            || source.style.fill_opacity != 1.
        {
            return Err(TransformPayloadValidationIssue::StyleChange);
        }
        if !source.signal_bindings().is_empty() || !target.signal_bindings().is_empty() {
            return Err(TransformPayloadValidationIssue::BindingChange);
        }
        if !noon_core::MeshMorph::compatible(left, right) {
            return Err(TransformPayloadValidationIssue::ContentChange);
        }
        return Ok(());
    }
    let source_rotation =
        source
            .transform
            .planar_rotation()
            .ok_or(TransformPayloadValidationIssue::DepthChange(
                SemanticAffineAnimationField::RotationZ,
            ))?;
    let target_rotation =
        target
            .transform
            .planar_rotation()
            .ok_or(TransformPayloadValidationIssue::DepthChange(
                SemanticAffineAnimationField::RotationZ,
            ))?;
    if source.content != target.content && !is_supported_content_morph(source, target) {
        return Err(TransformPayloadValidationIssue::ContentChange);
    }
    if source.style.stroke_width_mode != target.style.stroke_width_mode
        || source.style.stroke_join != target.style.stroke_join
        || source.style.stroke_cap != target.style.stroke_cap
    {
        return Err(TransformPayloadValidationIssue::StyleChange);
    }
    if source.signal_bindings() != target.signal_bindings() {
        return Err(TransformPayloadValidationIssue::BindingChange);
    }
    if source.transform.translation.z != target.transform.translation.z {
        return Err(TransformPayloadValidationIssue::DepthChange(
            SemanticAffineAnimationField::Translation,
        ));
    }
    if source.transform.scale.z != target.transform.scale.z {
        return Err(TransformPayloadValidationIssue::DepthChange(
            SemanticAffineAnimationField::Scale,
        ));
    }
    if options.path_arc.abs() >= MANIM_STRAIGHT_PATH_ARC_THRESHOLD
        && (source.content != target.content
            || source.style != target.style
            || source.transform.scale != target.transform.scale
            || source_rotation != target_rotation
            || source.z_index() != target.z_index())
    {
        return Err(TransformPayloadValidationIssue::PathArcPayload);
    }
    Ok(())
}

pub(super) fn is_supported_content_morph(
    source: &noon_core::SemanticObjectState,
    target: &noon_core::SemanticObjectState,
) -> bool {
    use noon_core::StoredGeometry;

    matches!(
        (source.content.geometry(), target.content.geometry()),
        (
            Some(StoredGeometry::Line { .. }),
            Some(StoredGeometry::Line { .. })
        ) | (
            Some(StoredGeometry::Circle { .. }),
            Some(StoredGeometry::Rectangle { .. })
        ) | (
            Some(StoredGeometry::Rectangle { .. }),
            Some(StoredGeometry::Circle { .. })
        ) | (Some(StoredGeometry::Resource(_)), Some(_))
            | (Some(_), Some(StoredGeometry::Resource(_)))
    )
}

pub(super) fn mesh_endpoints<'a>(
    store: &'a SemanticStore,
    source: &noon_core::SemanticObjectState,
    target: &noon_core::SemanticObjectState,
) -> Option<[&'a noon_core::MeshResource; 2]> {
    let mesh = |state: &noon_core::SemanticObjectState| {
        let noon_core::StoredGeometry::Resource(handle) = state.content.geometry()? else {
            return None;
        };
        match store.geometry_resources().get(handle)? {
            noon_core::GeometryResource::Mesh(mesh) => Some(mesh.as_ref()),
            _ => None,
        }
    };
    Some([mesh(source)?, mesh(target)?])
}
