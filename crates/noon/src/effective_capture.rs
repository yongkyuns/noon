//! Coherent effective-state capture shared by Scene-owned live operations.
use crate::{
    AuthoringError, ExecutionSession, ExecutionSessionCallbackError, Mobject, Scene,
    UnsupportedAuthoringOperation,
};
use noon_core::{Color, SemanticObjectState, SemanticPaint, SemanticStore, SemanticStyle, Style};
use std::{cell::RefCell, rc::Rc};

impl Scene {
    pub(crate) fn require_effective_capture(&self) -> Result<(), AuthoringError> {
        if let Some(execution) = self.running_execution() {
            require_target_capture(execution, &self.integration_store().borrow())?;
        }
        Ok(())
    }

    pub(crate) fn capture_mobject_state(
        &self,
        object: &Mobject,
    ) -> Result<SemanticObjectState, AuthoringError> {
        if let Some(execution) = self.running_execution() {
            capture_mobject_state(self.integration_store(), execution, object)
        } else {
            object.state()
        }
    }
}

pub(crate) fn require_target_capture(
    execution: &ExecutionSession,
    store: &SemanticStore,
) -> Result<(), AuthoringError> {
    execution.require_published_store(store)?;
    if let Some(token) = execution.pending_callback_token() {
        return Err(AuthoringError::ExecutionCallback(
            ExecutionSessionCallbackError::Pending(token),
        ));
    }
    if let Some(termination) = execution.callback_termination() {
        return Err(AuthoringError::ExecutionCallback(
            ExecutionSessionCallbackError::Terminated(termination),
        ));
    }
    Ok(())
}

/// Capture one object's coherent effective state when it is reachable in
/// the supplied execution, otherwise preserve its authored detached state.
/// Unsupported derived presentation remains fail-closed.
pub(crate) fn capture_mobject_state(
    store: &Rc<RefCell<SemanticStore>>,
    execution: &ExecutionSession,
    source: &Mobject,
) -> Result<SemanticObjectState, AuthoringError> {
    capture_mobject_state_with_graph_dependency(store, execution, source, false)
}

pub(crate) fn capture_mobject_state_with_graph_dependency(
    store: &Rc<RefCell<SemanticStore>>,
    execution: &ExecutionSession,
    source: &Mobject,
    graph_dependency_row: bool,
) -> Result<SemanticObjectState, AuthoringError> {
    let mut state = source.state()?;
    if !state.signal_bindings().is_empty() {
        return Err(AuthoringError::Unsupported(
            UnsupportedAuthoringOperation::CaptureReactiveBinding,
        ));
    }
    if execution.semantic_object_is_reachable(source.node_id()) {
        let store = store.borrow();
        let observed = execution.effective_semantic_object(&store, source.node_id())?;
        let graph_endpoint_override = graph_dependency_row
            && !observed.authored_content_layout_applicable()
            && observed.reveal == 1.0
            && observed.morph == 0.0
            && observed.render_transform.is_some()
            && observed.render_geometry == observed.object.content.geometry();
        if !observed.authored_content_layout_applicable() && !graph_endpoint_override {
            return Err(AuthoringError::Unsupported(
                UnsupportedAuthoringOperation::CaptureRenderOverride,
            ));
        }
        if observed.object.appearance != 1.0 {
            return Err(AuthoringError::Unsupported(
                UnsupportedAuthoringOperation::CaptureNonUnitAppearance,
            ));
        }
        // Graph dependencies derive their line/tip render transforms from the
        // copied vertices after admission. Keep the authored component transform
        // here so the endpoint derivation is applied exactly once.
        if !graph_endpoint_override {
            preserve_or_capture_f32(
                &mut state.transform.translation.x,
                observed.object.transform.translation.x,
            );
            preserve_or_capture_f32(
                &mut state.transform.translation.y,
                observed.object.transform.translation.y,
            );
            preserve_or_capture_f32(
                &mut state.transform.scale.x,
                observed.object.transform.scale.x,
            );
            preserve_or_capture_f32(
                &mut state.transform.scale.y,
                observed.object.transform.scale.y,
            );
            let mut rotation =
                state
                    .transform
                    .planar_rotation()
                    .ok_or(AuthoringError::Unsupported(
                        UnsupportedAuthoringOperation::CaptureRenderOverride,
                    ))?;
            preserve_or_capture_f32(&mut rotation, observed.object.transform.rotation);
            state.transform.orientation = noon_core::SemanticOrientation::Planar(rotation);
        }
        state.set_z_index(observed.object.z_index);
        state.style = target_style_from_effective(
            &state.style,
            observed.object.style,
            observed.object.fill_paint.as_ref(),
        )?;
    }
    Ok(state)
}

/// Reconstruct the supported authored target style directly from one
/// effective runtime row while preserving authored precision when lowering
/// did not change the value.
pub(crate) fn target_style_from_effective(
    authored: &SemanticStyle,
    effective: Style,
    fill_paint: Option<&std::sync::Arc<noon_core::SemanticPaint>>,
) -> Result<SemanticStyle, AuthoringError> {
    if matches!(
        authored.stroke.as_ref(),
        Some(
            SemanticPaint::LinearGradient(_)
                | SemanticPaint::RadialGradient(_)
                | SemanticPaint::Noise(_)
                | SemanticPaint::Hatch(_)
                | SemanticPaint::Image(_)
        )
    ) {
        return Err(AuthoringError::Unsupported(
            UnsupportedAuthoringOperation::CaptureResourcePaint,
        ));
    }
    let (fill, fill_opacity) = authored.capture_effective_fill(effective.fill, fill_paint);
    let (stroke, stroke_opacity) =
        if lowered_solid_color(authored.stroke.as_ref(), authored.stroke_opacity)
            == effective.stroke
        {
            (authored.stroke.clone(), authored.stroke_opacity)
        } else {
            (effective.stroke.map(SemanticPaint::Solid), 1.0)
        };
    let (background_stroke, background_stroke_opacity) = if lowered_solid_color(
        authored.background_stroke.as_ref(),
        authored.background_stroke_opacity,
    ) == effective.background_stroke
    {
        (
            authored.background_stroke.clone(),
            authored.background_stroke_opacity,
        )
    } else {
        (effective.background_stroke.map(SemanticPaint::Solid), 1.0)
    };
    Ok(SemanticStyle {
        emission: effective.emission,
        fill,
        fill_opacity,
        stroke,
        stroke_opacity,
        stroke_width: if authored.stroke_width as f32 == effective.stroke_width {
            authored.stroke_width
        } else {
            f64::from(effective.stroke_width)
        },
        background_stroke,
        background_stroke_opacity,
        background_stroke_width: if authored.background_stroke_width as f32
            == effective.background_stroke_width
        {
            authored.background_stroke_width
        } else {
            f64::from(effective.background_stroke_width)
        },
        stroke_width_mode: effective.stroke_width_mode,
        stroke_join: effective.stroke_join,
        stroke_cap: effective.stroke_cap,
        sketch_stroke: effective.sketch_stroke,
        stroke_flow: effective.stroke_flow,
        object_opacity: if authored.object_opacity as f32 == effective.opacity {
            authored.object_opacity
        } else {
            f64::from(effective.opacity)
        },
    })
}

fn lowered_solid_color(paint: Option<&SemanticPaint>, opacity: f64) -> Option<Color> {
    let SemanticPaint::Solid(color) = paint? else {
        return None;
    };
    Some(Color {
        alpha: (f64::from(color.alpha) * f64::from(opacity as f32)) as f32,
        ..*color
    })
}

pub(crate) fn preserve_or_capture_f32(authored: &mut f64, effective: f32) {
    if *authored as f32 != effective {
        *authored = f64::from(effective);
    }
}

/// Unrendered family roots own composite opacity independently from child
/// paints. Capture that one runtime value, preserving exact authored precision
/// when lowering has not changed it. Membership and capture scheduling stay in
/// the existing root-local semantic copy preparation.
pub(crate) fn capture_family_style(
    store: &SemanticStore,
    execution: &ExecutionSession,
    source: noon_core::SemanticNodeId,
    style: &mut SemanticStyle,
) -> Result<(), AuthoringError> {
    if execution.semantic_object_is_reachable(source) {
        preserve_or_capture_f32(
            &mut style.object_opacity,
            execution.effective_family_opacity(store, source)?,
        );
    }
    Ok(())
}

/// Stage one independent attachment copy at the same coherent publication as
/// the target's object state. Detached sources retain authored declarations;
/// resident sources copy the effective value without borrowing their identity.
/// This visits only the source owner's attachment list, never the whole scene.
pub(crate) fn stage_effect_copy(
    store: &SemanticStore,
    execution: &ExecutionSession,
    source: noon_core::SemanticNodeId,
    target: noon_core::SemanticLocalNodeToken,
    transaction: &mut noon_core::SemanticMutationTransaction,
) -> Result<(), AuthoringError> {
    for effect in capture_effects(store, execution, source)? {
        store.copy_effect_into_with_definition(
            effect.attachment,
            target,
            effect.definition,
            transaction,
        )?;
    }
    Ok(())
}

/// Read one owner's coherent attachment values without importing driver or
/// lifecycle ownership. Detached owners retain their authored declarations.
pub(crate) fn capture_effects(
    store: &SemanticStore,
    execution: &ExecutionSession,
    source: noon_core::SemanticNodeId,
) -> Result<Vec<noon_core::SemanticAnimationEffectSnapshot>, AuthoringError> {
    let mut snapshot = store.animation_effect_snapshot(source)?;
    if snapshot.is_empty() || !execution.semantic_object_is_reachable(source) {
        return Ok(snapshot);
    }
    let effects = execution
        .effective_effects(store, source)?
        .ok_or(AuthoringError::EffectCaptureMismatch { owner: source })?;
    if snapshot
        .iter()
        .map(|effect| effect.attachment)
        .ne(effects.attachments().iter().copied())
    {
        return Err(AuthoringError::EffectCaptureMismatch { owner: source });
    }
    for (captured, effective) in snapshot.iter_mut().zip(effects.iter()) {
        captured.definition = effective.definition;
    }
    Ok(snapshot)
}
