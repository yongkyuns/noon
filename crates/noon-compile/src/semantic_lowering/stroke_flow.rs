//! Shared admission for retained stroke patterns; no retained validation state.
use noon_core::{
    GeometryRef, SemanticObjectProperty, SemanticObjectState, SemanticStore, SemanticStyle,
    StrokeFlow, StrokeWidthMode,
};

const PROFILE: &str = "stroke flow requires a static planar vector stroke, scale_with_object width, no sketch, and fitted dot spacing at least its diameter";

/// Dot diameter changes use validated instantaneous edits. Ordinary rate functions
/// may overshoot, while a changed/cleared pattern keeps its source until completion.
/// Reject the coupled width animation without adding another timing evaluator.
pub(super) fn validate_stroke_flow_width_animation(
    from: Option<StrokeFlow>,
    from_width: f64,
    to: Option<StrokeFlow>,
    to_width: f64,
) -> Result<(), &'static str> {
    if (from.is_some_and(StrokeFlow::is_dotted) || to.is_some_and(StrokeFlow::is_dotted))
        && from_width as f32 != to_width as f32
    {
        return Err(
            "dotted stroke flow does not support animated stroke width; clear the pattern before animating width, or edit width after the animation completes",
        );
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static GEOMETRY_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn validate_style(style: &SemanticStyle) -> Result<(), &'static str> {
    if style.stroke_width_mode != StrokeWidthMode::ScaleWithObject
        || style.sketch_stroke.is_some()
        || !style.stroke_width.is_finite()
        || style.stroke_width < 0.0
        || !(style.stroke_width as f32).is_finite()
    {
        return Err(PROFILE);
    }
    Ok(())
}

/// Validate an inert geometry candidate before its resource or identity is published.
pub fn validate_stroke_flow_geometry_style(
    geometry: &GeometryRef,
    style: &SemanticStyle,
) -> Result<(), &'static str> {
    let Some(flow) = style.stroke_flow else {
        return Ok(());
    };
    #[cfg(test)]
    GEOMETRY_VALIDATIONS.with(|count| count.set(count.get() + 1));
    validate_style(style)?;
    let outline;
    let path = match geometry {
        GeometryRef::VectorPath(path) => path.as_ref(),
        _ => {
            outline = noon_geometry::canonical_outline_path(geometry).ok_or(PROFILE)?;
            &outline
        }
    };
    if path
        .manim_points()
        .is_some_and(|points| points.iter().any(|point| point.z != 0.0))
    {
        return Err(PROFILE);
    }
    noon_geometry::validate_stroke_flow_geometry(path, flow, style.stroke_width as f32)
        .map_err(|_| PROFILE)
}

/// Validate one changed semantic row. `previous` is its already admitted state.
/// Equal geometry identity, width and pattern dimensions make phase-only edits
/// independent of path complexity; neither path bytes nor contour metrics are read.
pub fn validate_semantic_stroke_flow(
    state: &SemanticObjectState,
    store: &SemanticStore,
    previous: Option<&SemanticObjectState>,
) -> Result<(), &'static str> {
    let Some(flow) = state.style.stroke_flow else {
        return Ok(());
    };
    validate_style(&state.style)?;
    if flow.is_dotted()
        && state
            .signal_bindings()
            .iter()
            .any(|binding| binding.property() == SemanticObjectProperty::StrokeWidth)
    {
        return Err(
            "dotted stroke flow requires an authored stroke width without a reactive width driver",
        );
    }
    if super::projection::object_requires_spatial_lowering(state, store)
        || state.transform.translation.z != 0.0
        || state.transform.scale.z != 1.0
    {
        return Err(PROFILE);
    }
    if previous.is_some_and(|previous| {
        previous.content == state.content
            && previous.style.stroke_width as f32 == state.style.stroke_width as f32
            && previous.style.stroke_flow.is_some_and(|before| {
                before.is_dotted() == flow.is_dotted()
                    && before.dash() == flow.dash()
                    && before.gap() == flow.gap()
            })
    }) {
        return Ok(());
    }
    let geometry = state.content.geometry().ok_or(PROFILE)?;
    let geometry = super::compiled_scene::lower_semantic_geometry_value(geometry, Some(store))
        .map_err(|_| PROFILE)?;
    validate_stroke_flow_geometry_style(&geometry, &state.style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::{StoredGeometry, StrokeFlow, Vec2, VectorPath};

    #[test]
    fn phase_only_admission_does_not_revisit_path_geometry() {
        let mut store = SemanticStore::new();
        let mut path = VectorPath::new().move_to(Vec2::ZERO);
        for index in 1..=1_000 {
            path = path.line_to(Vec2::new(index as f32 * 0.1, 0.0));
        }
        let handle = store.insert_geometry_path(path).unwrap();
        let mut state = SemanticObjectState::new(StoredGeometry::Resource(handle));
        state.style.stroke_width = 0.01;
        state.style.stroke_width_mode = StrokeWidthMode::ScaleWithObject;
        state.style.stroke_flow = StrokeFlow::dots(0.2, 0.0);
        validate_semantic_stroke_flow(&state, &store, None).unwrap();
        let visits = GEOMETRY_VALIDATIONS.with(std::cell::Cell::get);
        for index in 1..=1_000 {
            let mut next = state.clone();
            next.style.stroke_flow = StrokeFlow::dots(0.2, index as f32 * -0.125);
            validate_semantic_stroke_flow(&next, &store, Some(&state)).unwrap();
            state = next;
        }
        assert_eq!(GEOMETRY_VALIDATIONS.with(std::cell::Cell::get), visits);
        let mut resized = state.clone();
        resized.style.stroke_width = 0.02;
        validate_semantic_stroke_flow(&resized, &store, Some(&state)).unwrap();
        assert_eq!(GEOMETRY_VALIDATIONS.with(std::cell::Cell::get), visits + 1);
        let mut crowded = state.clone();
        crowded.style.stroke_flow = StrokeFlow::dots(0.001, 0.0);
        assert!(validate_semantic_stroke_flow(&crowded, &store, Some(&state)).is_err());
    }
}
