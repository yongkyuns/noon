//! Source edits reuse allocated rows, syntax highlighting, and text publication.

use super::*;
use admission::{prepare_number, PreparedLine, Publisher};
use noon_core::{
    SemanticCodeSourceRecipe, SemanticMutationTransaction, SemanticNodeCreation, SemanticNodeId,
    SemanticObjectState, SemanticTransform2_5D, SemanticVec3, TextResource,
};
use std::ops::Range;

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
        let count = self.layout()?.metrics().line_count;
        if index >= count {
            return Err(CodeAuthoringError::LineOutOfRange { index, count });
        }
        let mut edit = self.publish_line_splice(scene, index..index + 1, &[source])?;
        Ok(CodeLineReplacement {
            previous: edit.removed.pop().expect("one removed row"),
            current: edit.inserted.pop().expect("one inserted row"),
        })
    }

    /// Replace a half-open range of rows within the reserved panel layout.
    ///
    /// Use an empty range to insert and an empty replacement to delete.
    /// Surviving text keeps its identity and moves to its new row slot.
    pub fn splice_lines(
        &self,
        range: Range<usize>,
        replacement: &[&str],
    ) -> Result<CodeLineSplice, CodeAuthoringError> {
        self.publish_line_splice(None, range, replacement)
    }

    fn publish_line_splice(
        &self,
        scene: Option<&mut Scene>,
        range: Range<usize>,
        replacement: &[&str],
    ) -> Result<CodeLineSplice, CodeAuthoringError> {
        let layout = self.layout()?;
        let metrics = layout.metrics();
        let count = metrics.line_count;
        if range.start > range.end || range.end > count {
            return Err(CodeAuthoringError::InvalidLineRange {
                start: range.start,
                end: range.end,
                count,
            });
        }
        if range.is_empty() && replacement.is_empty() {
            return Ok(CodeLineSplice {
                removed: Vec::new(),
                inserted: Vec::new(),
            });
        }
        let new_count = (count - range.len()).saturating_add(replacement.len());
        if new_count > metrics.line_capacity {
            return Err(CodeAuthoringError::LineCapacityExceeded {
                count: new_count,
                capacity: metrics.line_capacity,
            });
        }
        let recipe = layout
            .source_recipe()
            .ok_or(CodeAuthoringError::UnsupportedSourceUpdate(
                "the listing has no retained source recipe",
            ))?;
        let replacement = replacement
            .iter()
            .map(|source| {
                let row = normalize_source(source, recipe.tab_width)?;
                if row.contains('\n') {
                    return Err(invalid(
                        "replacement source",
                        "expected exactly one row per entry",
                    ));
                }
                Ok(row)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let panel = self.panel_state(&layout, scene.as_deref())?;
        let frame = planar_for_edit(&panel)?;
        let store = Rc::clone(self.family.integration_store());
        let originals = self.source_resources()?;
        let capture = |node| {
            let object = Mobject::from_node(Rc::clone(&store), node)?;
            match scene.as_deref() {
                Some(scene) => scene.capture_mobject_state(&object),
                None => object.state(),
            }
        };
        let removed = originals[range.clone()]
            .iter()
            .map(|(node, _)| {
                let state = capture(*node)?;
                planar_for_edit(&state)?;
                Ok((*node, state))
            })
            .collect::<Result<Vec<_>, CodeAuthoringError>>()?;

        let source = originals[..range.start]
            .iter()
            .map(|(_, resource)| resource.source.as_ref())
            .chain(replacement.iter().map(String::as_str))
            .chain(
                originals[range.end..]
                    .iter()
                    .map(|(_, resource)| resource.source.as_ref()),
            )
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
        let baseline = |index: usize| metrics.first_baseline - index as f64 * metrics.baseline_step;
        let paragraph = paragraph_from_recipe(recipe)?;
        let source_family = self.code_lines.node_id();
        let inserted_end = range.start + replacement.len();
        let after_range = originals.get(range.end);
        let before = after_range.map(|(node, _)| *node);
        let extra_row_style = if replacement.len() > range.len() {
            after_range
                .or_else(|| originals.last())
                .map(|(node, _)| capture(*node))
                .transpose()?
        } else {
            None
        };

        let mut dependencies = Vec::new();
        let mut additions = Vec::new();
        let mut shifts = Vec::new();
        let mut recolors = Vec::new();
        let distance = (range.len() as f64 - replacement.len() as f64) * metrics.baseline_step;
        let displacement = SemanticTransform2_5D {
            translation: SemanticVec3::ZERO,
            ..frame
        }
        .transform_xyz(SemanticVec3::new(0.0, distance, 0.0));
        let tolerance = 1e-9
            * metrics
                .body_left
                .abs()
                .max(metrics.body_right.abs())
                .max(1.0);

        for (index, row) in highlighted.lines.into_iter().take(new_count).enumerate() {
            if (range.start..inserted_end).contains(&index) {
                let mut line =
                    PreparedLine::new(row.source, row.fills, highlighted.foreground, &paragraph)?;
                let (left, right) = line.ink_horizontal_bounds();
                let (bottom, top) = line.vertical_bounds();
                // Both measures use the same frame; allow cancellation from
                // evaluating their translated horizontal bounds.
                if recipe.logical_source_x + left < metrics.body_left - tolerance
                    || recipe.logical_source_x + right > metrics.body_right + tolerance
                    || bottom < metrics.row_bottom - tolerance
                    || top > metrics.row_top + tolerance
                {
                    return Err(CodeAuthoringError::SourceDoesNotFit { index });
                }
                line.position(recipe.logical_source_x, baseline(index));
                let transform = compose_frame(frame, line.transform)?;
                let template = removed
                    .get(index - range.start)
                    .map(|(_, state)| state)
                    .or(extra_row_style.as_ref());
                let z = template.map_or(panel.z_index(), SemanticObjectState::z_index);
                let style = template.map_or(line.style, |state| state.style.clone());
                dependencies.push(line.dependency);
                additions.push((source_family, transform, z, style));
                continue;
            }

            let old_index = if index < range.start {
                index
            } else {
                range.end + index - inserted_end
            };
            let (node, resource) = &originals[old_index];
            let styled = resource
                .with_source_fills(&row.fills)
                .map_err(TextAuthoringError::TextSourceStyle)?;
            if old_index != index {
                let mut transform = planar_for_edit(&capture(*node)?)?;
                let checked = crate::semantic_mobject::authoring_render_f64;
                transform.translation.x =
                    checked("Code source x", transform.translation.x + displacement.x)?;
                transform.translation.y =
                    checked("Code source y", transform.translation.y + displacement.y)?;
                shifts.push((*node, transform));
            } else if styled != *resource {
                let state = capture(*node)?;
                if scene.is_none() {
                    planar_for_edit(&state)?;
                }
            }
            if styled != *resource {
                recolors.push((*node, styled));
            }
        }

        let mut removed_numbers = Vec::new();
        if let (Some(numbers), Some(gutter)) = (layout.nodes().line_numbers, recipe.gutter) {
            if new_count < count {
                removed_numbers.extend(
                    store
                        .borrow()
                        .semantic_family_checked(numbers)
                        .map_err(AuthoringError::from)?
                        .members_iter()
                        .skip(new_count)
                        .map(|node| (numbers, node)),
                );
            } else if new_count > count {
                let number_config = CodeParagraphConfig {
                    font_size: gutter.font_size,
                    ..paragraph
                };
                for index in count..new_count {
                    let mut line = prepare_number(
                        index,
                        gutter.first_number,
                        gutter.min_digits,
                        gutter.color,
                        &number_config,
                    )?;
                    line.position(gutter.right_x - line.width(), baseline(index));
                    let transform = compose_frame(frame, line.transform)?;
                    dependencies.push(line.dependency);
                    additions.push((numbers, transform, panel.z_index(), line.style));
                }
            }
        }

        let publisher = scene.map_or_else(|| Publisher::Store(Rc::clone(&store)), Publisher::Scene);
        let inserted = publisher.publish_text(|store, publish| {
            let (affected, styled): (Vec<_>, Vec<_>) = recolors.into_iter().unzip();
            store.with_compiled_text_dependency_batch::<TextAuthoringError, _>(
                dependencies,
                |store, handles| {
                    let mut resources = handles
                        .iter()
                        .map(|handle| {
                            store
                                .text_resources()
                                .get(*handle)
                                .cloned()
                                .ok_or(TextAuthoringError::MissingGeometryResource)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    resources.extend(styled);
                    Ok(resources)
                },
                |store, handles| {
                    let mut transaction = SemanticMutationTransaction::new();
                    for (node, state) in &removed {
                        // Displaced rows remain ordinary exit animation targets.
                        transaction.set_object_transform(*node, state.transform);
                        transaction.replace_style(*node, state.style.clone());
                        transaction.set_z_index(*node, state.z_index());
                        transaction.remove_member(source_family, *node);
                    }
                    for (family, node) in removed_numbers {
                        transaction.remove_member(family, node);
                    }
                    for (node, transform) in shifts {
                        transaction.set_object_transform(node, transform.into());
                    }
                    let (new_handles, recolored_handles) = handles.split_at(additions.len());
                    let mut inserted = Vec::with_capacity(replacement.len());
                    for ((family, transform, z, style), handle) in
                        additions.into_iter().zip(new_handles)
                    {
                        let mut state = SemanticObjectState::new(*handle);
                        state.transform = transform.into();
                        state.set_z_index(z);
                        state.style = style;
                        let row = transaction.create_node(SemanticNodeCreation::object(state));
                        transaction.add_member(family, row);
                        if family == source_family {
                            transaction.reorder_member(family, row, before);
                            inserted.push(row);
                        }
                    }
                    for (node, handle) in affected.into_iter().zip(recolored_handles) {
                        transaction.replace_content(node, *handle);
                    }
                    if new_count != count {
                        transaction.set_code_layout(
                            self.family.node_id(),
                            layout.with_line_count(new_count),
                        );
                    }
                    let published =
                        publish(store, transaction).map_err(TextAuthoringError::Semantic)?;
                    inserted
                        .into_iter()
                        .map(|row| {
                            published.resolve(row).ok_or(TextAuthoringError::Semantic(
                                AuthoringError::UnresolvedCreatedNode(row),
                            ))
                        })
                        .collect::<Result<Vec<_>, _>>()
                },
            )
        })?;
        let wrap = |node| Mobject::from_node(Rc::clone(&store), node);
        Ok(CodeLineSplice {
            removed: removed
                .into_iter()
                .map(|(node, _)| wrap(node))
                .collect::<Result<Vec<_>, _>>()?,
            inserted: inserted
                .into_iter()
                .map(wrap)
                .collect::<Result<Vec<_>, _>>()?,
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

    /// Publish a bounded row splice through this Scene's current owner.
    pub fn splice_code_lines(
        &mut self,
        code: &Code,
        range: Range<usize>,
        replacement: &[&str],
    ) -> Result<CodeLineSplice, CodeAuthoringError> {
        if !Rc::ptr_eq(self.integration_store(), code.family.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        code.publish_line_splice(Some(self), range, replacement)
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
