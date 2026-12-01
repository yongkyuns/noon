//! Source edits reuse allocated rows, syntax highlighting, and text publication.

use super::*;
use admission::{PreparedLine, Publisher};
use noon_core::{
    SemanticCodeSourceRecipe, SemanticMutationTransaction, SemanticNodeCreation, SemanticNodeId,
    SemanticObjectState, SemanticTransform2_5D, SemanticVec3, TextResource,
};

impl Code {
    /// Replace an allocated source row and return both ordinary Text handles.
    ///
    /// Planar placement, line numbers, and other source rows stay in their
    /// original slots. The displaced row keeps any independent memberships.
    /// Use a Scene's `replace_code_line` when the listing has begun execution.
    pub fn replace_line(
        &self,
        index: usize,
        source: &str,
    ) -> Result<CodeLineReplacement, CodeAuthoringError> {
        self.publish_line_replacement(None, index, source)
    }

    fn publish_line_replacement(
        &self,
        scene: Option<&mut Scene>,
        index: usize,
        source: &str,
    ) -> Result<CodeLineReplacement, CodeAuthoringError> {
        let layout = self.layout()?;
        let metrics = layout.metrics();
        if index >= metrics.line_count {
            return Err(CodeAuthoringError::LineOutOfRange {
                index,
                count: metrics.line_count,
            });
        }
        let recipe = layout
            .source_recipe()
            .ok_or(CodeAuthoringError::UnsupportedSourceUpdate(
                "the listing has no retained source recipe",
            ))?;
        let replacement = normalize_source(source, recipe.tab_width)?;
        if replacement.contains('\n') {
            return Err(invalid("replacement source", "expected exactly one row"));
        }
        let panel = self.panel_state(&layout, scene.as_deref())?;
        let frame = planar_for_edit(&panel)?;
        let store = Rc::clone(self.family.integration_store());
        let originals = self.source_resources()?;
        let source = originals
            .iter()
            .enumerate()
            .map(|(row, (_, resource))| {
                if row == index {
                    replacement.as_str()
                } else {
                    &resource.source
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let highlighted = highlight::highlight(
            &source,
            Some(&recipe.language),
            &recipe.formatter_style,
            &recipe.syntax_colors,
            &recipe.token_colors,
        )
        .map_err(|error| CodeAuthoringError::Highlight(error.to_string()))?;

        let mut recolors = Vec::new();
        let mut line = None;
        for (row, (highlighted_row, (node, resource))) in
            highlighted.lines.into_iter().zip(&originals).enumerate()
        {
            if row == index {
                line = Some(PreparedLine::new(
                    highlighted_row.source,
                    highlighted_row.fills,
                    highlighted.foreground,
                    &paragraph_from_recipe(recipe)?,
                )?);
            } else {
                let styled = resource
                    .with_source_fills(&highlighted_row.fills)
                    .map_err(TextAuthoringError::TextSourceStyle)?;
                if styled != *resource {
                    let object = Mobject::from_node(Rc::clone(&store), *node)?;
                    if let Some(scene) = scene.as_deref() {
                        scene.capture_mobject_state(&object)?;
                    } else {
                        planar_for_edit(&object.state()?)?;
                    }
                    recolors.push((*node, styled));
                }
            }
        }
        let mut line = line.expect("the measured row exists in its normalized source");
        let (left, right) = line.ink_horizontal_bounds();
        let (bottom, top) = line.vertical_bounds();
        // The replacement and reserved variant use the same measure. Only
        // tolerate cancellation when evaluating their translated bounds.
        let tolerance = 1e-9
            * metrics
                .body_left
                .abs()
                .max(metrics.body_right.abs())
                .max(1.0);
        if recipe.logical_source_x + left < metrics.body_left - tolerance
            || recipe.logical_source_x + right > metrics.body_right + tolerance
            || bottom < metrics.row_bottom - tolerance
            || top > metrics.row_top + tolerance
        {
            return Err(CodeAuthoringError::SourceDoesNotFit { index });
        }
        line.position(
            recipe.logical_source_x,
            metrics.first_baseline - index as f64 * metrics.baseline_step,
        );

        let node = originals[index].0;
        let previous = Mobject::from_node(Rc::clone(&store), node)?;
        let state = match scene.as_deref() {
            Some(scene) => scene.capture_mobject_state(&previous)?,
            None => previous.state()?,
        };
        planar_for_edit(&state)?;
        let before = originals.get(index + 1).map(|(node, _)| *node);
        let family = self.code_lines.node_id();
        let transform = compose_frame(frame, line.transform)?;
        let publisher = scene.map_or_else(|| Publisher::Store(Rc::clone(&store)), Publisher::Scene);

        let current = publisher.publish_text(|store, publish| {
            let affected = recolors.iter().map(|(node, _)| *node).collect::<Vec<_>>();
            store.with_compiled_text_dependency_batch::<TextAuthoringError, _>(
                vec![line.dependency],
                |store, handles| {
                    let replacement = store
                        .text_resources()
                        .get(handles[0])
                        .ok_or(TextAuthoringError::MissingGeometryResource)?
                        .clone();
                    Ok(std::iter::once(replacement)
                        .chain(recolors.into_iter().map(|(_, resource)| resource))
                        .collect())
                },
                |store, handles| {
                    let mut transaction = SemanticMutationTransaction::new();
                    // Keep the displaced row usable as an ordinary exit target.
                    transaction.set_object_transform(node, state.transform);
                    transaction.replace_style(node, state.style.clone());
                    transaction.set_z_index(node, state.z_index());
                    let mut new_state = SemanticObjectState::new(handles[0]);
                    new_state.transform = transform.into();
                    new_state.set_z_index(state.z_index());
                    new_state.style = state.style;
                    let current = transaction.create_node(SemanticNodeCreation::object(new_state));
                    transaction.remove_member(family, node);
                    transaction.add_member(family, current);
                    transaction.reorder_member(family, current, before);
                    for (affected, handle) in affected.into_iter().zip(&handles[1..]) {
                        transaction.replace_content(affected, *handle);
                    }
                    publish(store, transaction)
                        .map_err(TextAuthoringError::Semantic)?
                        .resolve(current)
                        .ok_or(TextAuthoringError::Semantic(
                            AuthoringError::UnresolvedCreatedNode(current),
                        ))
                },
            )
        })?;
        Ok(CodeLineReplacement {
            previous,
            current: Mobject::from_node(store, current)?,
        })
    }

    fn source_resources(&self) -> Result<Vec<(SemanticNodeId, TextResource)>, CodeAuthoringError> {
        let store = self.family.integration_store().borrow();
        store
            .semantic_family_checked(self.code_lines.node_id())
            .map_err(AuthoringError::from)?
            .members_iter()
            .map(|node| {
                let handle = store
                    .semantic_object_state_checked(node)
                    .map_err(AuthoringError::from)?
                    .content
                    .text()
                    .ok_or(CodeAuthoringError::InvalidStructure)?;
                let resource = store
                    .text_resources()
                    .get(handle)
                    .ok_or(AuthoringError::MissingTextResource(handle))?;
                if resource.source.contains(['\r', '\n']) {
                    return Err(CodeAuthoringError::InvalidStructure);
                }
                Ok((node, resource.clone()))
            })
            .collect()
    }
}

impl Scene {
    /// Replace a row through this Scene's current publication owner.
    pub fn replace_code_line(
        &mut self,
        code: &Code,
        index: usize,
        source: &str,
    ) -> Result<CodeLineReplacement, CodeAuthoringError> {
        if !Rc::ptr_eq(self.integration_store(), code.family.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        code.publish_line_replacement(Some(self), index, source)
    }
}

fn planar_for_edit(
    state: &SemanticObjectState,
) -> Result<SemanticTransform2_5D, CodeAuthoringError> {
    state
        .transform
        .as_planar()
        .filter(|_| state.signal_bindings().is_empty())
        .ok_or(CodeAuthoringError::UnsupportedSourceUpdate(
            "the panel or source row has a reactive or spatial owner",
        ))
}

fn paragraph_from_recipe(
    recipe: &SemanticCodeSourceRecipe,
) -> Result<CodeParagraphConfig, CodeAuthoringError> {
    let font = NativeFontFace::new(
        Arc::clone(&recipe.font_family),
        Arc::clone(&recipe.font_data),
        recipe.font_face_index,
    )
    .and_then(|face| face.with_metrics_profile(recipe.font_metrics_profile))
    .map_err(TextAuthoringError::NativeText)?;
    Ok(CodeParagraphConfig {
        font: recipe.font_family.to_string(),
        font_face: Some(font),
        font_size: recipe.font_size,
        line_spacing: recipe.line_spacing,
        disable_ligatures: recipe.disable_ligatures,
    })
}

fn compose_frame(
    frame: SemanticTransform2_5D,
    local: SemanticTransform2_5D,
) -> Result<SemanticTransform2_5D, CodeAuthoringError> {
    let point = frame.transform_xyz(local.translation);
    let checked = crate::semantic_mobject::authoring_render_f64;
    Ok(SemanticTransform2_5D {
        translation: SemanticVec3::new(
            checked("Code source x", point.x)?,
            checked("Code source y", point.y)?,
            checked("Code source z", point.z)?,
        ),
        scale: SemanticVec3::new(
            checked("Code source scale.x", frame.scale.x * local.scale.x)?,
            checked("Code source scale.y", frame.scale.y * local.scale.y)?,
            checked("Code source scale.z", frame.scale.z * local.scale.z)?,
        ),
        rotation_z: checked("Code source rotation", frame.rotation_z)?,
    })
}
