use super::*;
use noon_core::{
    SemanticCodeGutter, SemanticCodeLayoutMetrics, SemanticCodeLayoutNodes,
    SemanticCodeSourceRecipe, SemanticMutationTransaction, SemanticNodeCreation,
    SemanticObjectRole, SemanticObjectState, SemanticPaint, SemanticStyle,
    SemanticTransactionCodeLayout, SemanticTransform2_5D, StoredGeometry, StrokeCap, StrokeJoin,
    StrokeWidthMode, TextResource, TextSourceFill, VectorPath,
};

type TextDependency = (
    noon_core::TextCompilationIdentity,
    TextResource,
    noon_core::FontResourceArena,
    noon_core::GeometryResourceArena,
);

pub(super) enum Publisher<'a> {
    Store(Rc<RefCell<SemanticStore>>),
    Scene(&'a mut Scene),
}
impl Publisher<'_> {
    fn store(&self) -> Rc<RefCell<SemanticStore>> {
        match self {
            Self::Store(store) => Rc::clone(store),
            Self::Scene(scene) => Rc::clone(scene.integration_store()),
        }
    }

    pub(super) fn publish_transaction(
        self,
        transaction: SemanticMutationTransaction,
    ) -> Result<noon_core::SemanticMutationTransactionResult, CodeAuthoringError> {
        match self {
            Self::Store(store) => transaction
                .apply(&mut store.borrow_mut())
                .map_err(AuthoringError::from)
                .map_err(Into::into),
            Self::Scene(scene) => scene
                .apply_semantic_transaction(transaction)
                .map_err(Into::into),
        }
    }

    pub(super) fn publish_text<T>(
        self,
        prepare: impl FnOnce(
            &mut SemanticStore,
            &mut dyn FnMut(
                &mut SemanticStore,
                SemanticMutationTransaction,
            )
                -> Result<noon_core::SemanticMutationTransactionResult, AuthoringError>,
        ) -> Result<T, TextAuthoringError>,
    ) -> Result<T, CodeAuthoringError> {
        match self {
            Self::Store(store) => prepare(&mut store.borrow_mut(), &mut |store, tx| {
                tx.apply(store).map_err(AuthoringError::from)
            }),
            Self::Scene(scene) => scene.with_semantic_publication(prepare),
        }
        .map_err(Into::into)
    }
}

pub(super) fn publish(
    publisher: Publisher<'_>,
    source: &str,
    options: CodeOptions,
) -> Result<Code, CodeAuthoringError> {
    // All source processing, font resolution, shaping and geometry construction
    // finish before any retained resource or semantic node is published.
    let prepared = PreparedCode::new(source, options)?;
    let store = publisher.store();
    let root = publisher.publish_text(|store, publish| prepared.publish(store, publish))?;
    Code::from_family(MobjectFamily::from_node(store, root)?)
}

pub(super) struct PreparedLine {
    pub(super) dependency: TextDependency,
    pub(super) transform: SemanticTransform2_5D,
    pub(super) style: SemanticStyle,
}
impl PreparedLine {
    pub(super) fn new(
        source: String,
        fills: Vec<TextSourceFill>,
        color: Color,
        config: &CodeParagraphConfig,
    ) -> Result<Self, CodeAuthoringError> {
        let font = if config.font.eq_ignore_ascii_case("monospace") {
            DEFAULT_NATIVE_TEXT_FONT_FAMILY
        } else {
            &config.font
        };
        let mut text = crate::Text::new(source)
            .with_font(font)
            .with_font_size(config.font_size)
            .with_disable_ligatures(config.disable_ligatures)
            .with_source_fills(fills)
            .color(color);
        if let Some(face) = &config.font_face {
            text = text.with_font_face(face.clone());
        }
        let (identity, resource, fonts, geometry, transform, style) =
            crate::text_authoring::prepare_native_text(text)?
                .into_compiled_resource_parts_with_presentation();
        Ok(Self {
            dependency: (identity, resource, fonts, geometry),
            transform,
            style,
        })
    }

    fn resource(&self) -> &TextResource {
        &self.dependency.1
    }

    pub(super) fn width(&self) -> f64 {
        self.resource()
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .map(|glyph| glyph.advance.x)
            .sum::<f64>()
            * self.transform.scale.x
    }

    fn recenter_x(&self) -> f64 {
        self.resource()
            .runs
            .first()
            .map_or(0.0, |run| run.transform.tx)
    }

    pub(super) fn ink_horizontal_bounds(&self) -> (f64, f64) {
        let resource = self.resource();
        let scale = self.transform.scale.x;
        let recenter = self.recenter_x();
        (
            0.0f64.min((resource.bounds.min.x - recenter) * scale),
            self.width().max((resource.bounds.max.x - recenter) * scale),
        )
    }

    pub(super) fn vertical_bounds(&self) -> (f64, f64) {
        let resource = self.resource();
        let scale = self.transform.scale.y;
        (
            (resource.bounds.min.y - resource.baseline) * scale,
            (resource.bounds.max.y - resource.baseline) * scale,
        )
    }

    pub(super) fn position(&mut self, logical_x: f64, baseline_y: f64) {
        // Native Text is centered on ink at compilation. Undo that presentation
        // centering using the retained run origin; never left-align each line's
        // visible ink, which would erase indentation and leading spaces.
        self.transform.translation.x = logical_x - self.recenter_x() * self.transform.scale.x;
        self.transform.translation.y =
            baseline_y - self.resource().baseline * self.transform.scale.y;
    }
}

struct PreparedCode {
    lines: Vec<PreparedLine>,
    numbers: Option<Vec<PreparedLine>>,
    panel: VectorPath,
    panel_style: SemanticStyle,
    buttons: Vec<SemanticObjectState>,
    layout_metrics: SemanticCodeLayoutMetrics,
    recipe: Arc<SemanticCodeSourceRecipe>,
}
impl PreparedCode {
    fn new(source: &str, options: CodeOptions) -> Result<Self, CodeAuthoringError> {
        options.validate()?;
        let source = normalize_source(source, options.tab_width)?;
        let file_language = options
            .source_path
            .as_deref()
            .and_then(highlight::language_for_file_name);
        let language = options.language.as_deref().or(file_language.as_deref());
        let highlighted = highlight::highlight(
            &source,
            language,
            &options.formatter_style,
            &options.syntax_colors,
            &options.token_colors,
        )
        .map_err(|error| CodeAuthoringError::Highlight(error.to_string()))?;
        debug_assert_eq!(highlighted.source, source);
        let mut config = options.paragraph_config;
        let face = match config.font_face.take() {
            Some(face) => face,
            None => {
                crate::bundled_native_font_face(if config.font.eq_ignore_ascii_case("monospace") {
                    DEFAULT_NATIVE_TEXT_FONT_FAMILY
                } else {
                    &config.font
                })?
            }
        };
        config.font_face = Some(face.clone());
        let config = &config;
        let mut lines = highlighted
            .lines
            .into_iter()
            .map(|line| PreparedLine::new(line.source, line.fills, highlighted.foreground, config))
            .collect::<Result<Vec<_>, _>>()?;
        let line_capacity = options.line_capacity.unwrap_or(lines.len());
        if line_capacity < lines.len() || line_capacity - lines.len() > 1024 {
            return Err(invalid(
                "line_capacity",
                "must cover the source and reserve at most 1024 extra rows",
            ));
        }
        let reserved = options
            .reserved_source
            .as_deref()
            .map(|variant| {
                let variant = normalize_source(variant, options.tab_width)?;
                let count = variant.split('\n').count();
                if options.line_capacity.is_none() && count != lines.len() {
                    return Err(invalid(
                        "reserved_source",
                        "must have the same row count as source",
                    ));
                }
                if count > line_capacity {
                    return Err(invalid("reserved_source", "exceeds line_capacity"));
                }
                variant
                    .split('\n')
                    .zip(source.split('\n').map(Some).chain(std::iter::repeat(None)))
                    .filter(|(candidate, original)| Some(*candidate) != *original)
                    .map(|(candidate, _)| {
                        PreparedLine::new(
                            candidate.to_owned(),
                            Vec::new(),
                            highlighted.foreground,
                            config,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default();
        let number_config = CodeParagraphConfig {
            font_size: options
                .line_number_config
                .font_size
                .unwrap_or(config.font_size),
            ..config.clone()
        };
        let number_color = options
            .line_number_config
            .color
            .unwrap_or(highlighted.line_number);
        let mut numbers = options
            .add_line_numbers
            .then(|| {
                (0..line_capacity)
                    .map(|index| {
                        prepare_number(
                            index,
                            options.line_numbers_from,
                            options.line_number_config.min_digits,
                            number_color,
                            &number_config,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;

        // A separately shaped reference fixes first/last empty-line bounds and
        // cap/descender extents. It is never admitted as a fake visible glyph.
        let reference = PreparedLine::new(
            format!("pA{}", options.line_numbers_from),
            Vec::new(),
            highlighted.foreground,
            config,
        )?;
        let (mut row_bottom, mut row_top) = reference.vertical_bounds();
        for line in lines
            .iter()
            .chain(&reserved)
            .chain(numbers.iter().flatten())
        {
            let (bottom, top) = line.vertical_bounds();
            row_bottom = row_bottom.min(bottom);
            row_top = row_top.max(top);
        }
        // Manim Paragraph's line-spacing convention at the native points/scene
        // conversion (72 points per unit). -1 selects its default .3 spacing.
        let spacing = if config.line_spacing == -1.0 {
            0.3
        } else {
            f64::from(config.line_spacing)
        };
        let step = 0.75 * f64::from(config.font_size) * (1.0 + spacing) / 72.0;
        let number_width = numbers
            .iter()
            .flatten()
            .map(PreparedLine::width)
            .fold(0.0f64, f64::max);
        let gutter = if numbers.is_some() {
            number_width + 0.25
        } else {
            0.0
        };
        let body_width = gutter
            + lines
                .iter()
                .chain(&reserved)
                .map(PreparedLine::width)
                .fold(0.0f64, f64::max);
        let window = options.background == CodeBackground::Window;
        let mut min_x: f64 = if window { -0.1 } else { 0.0 };
        let mut max_x = body_width.max(if window { 0.7 } else { 0.0 });
        let mut body_left = 0.0f64;
        let mut body_right = 0.0f64;
        for line in lines.iter().chain(&reserved) {
            let (left, right) = line.ink_horizontal_bounds();
            body_left = body_left.min(left);
            body_right = body_right.max(right);
            min_x = min_x.min(gutter + left);
            max_x = max_x.max(gutter + right);
        }
        let mut gutter_left = 0.0f64;
        for number in numbers.iter().flatten() {
            let x = number_width - number.width();
            let (left, right) = number.ink_horizontal_bounds();
            gutter_left = gutter_left.min(x + left);
            min_x = min_x.min(x + left);
            max_x = max_x.max(x + right);
        }
        let min_y = row_bottom - (line_capacity.saturating_sub(1) as f64) * step;
        let max_y = row_top + if window { 0.3 } else { 0.0 };
        let center_x = (min_x + max_x) * 0.5;
        let center_y = (min_y + max_y) * 0.5;
        let layout_metrics = SemanticCodeLayoutMetrics {
            line_count: lines.len(),
            line_capacity,
            first_baseline: -center_y,
            baseline_step: step,
            row_bottom,
            row_top,
            body_left: gutter + body_left - center_x,
            body_right: gutter + body_right - center_x,
            gutter_left: if numbers.is_some() {
                gutter_left.min(gutter + body_left) - center_x
            } else {
                body_left - center_x
            },
        };
        let recipe = Arc::new(SemanticCodeSourceRecipe {
            language: highlighted.resolved_language.into(),
            formatter_style: options.formatter_style.into(),
            tab_width: options.tab_width,
            font_family: Arc::clone(&face.family),
            font_data: Arc::clone(&face.data),
            font_face_index: face.face_index,
            font_metrics_profile: face.metrics_profile(),
            font_size: config.font_size,
            line_spacing: config.line_spacing,
            disable_ligatures: config.disable_ligatures,
            logical_source_x: gutter - center_x,
            gutter: options.add_line_numbers.then_some(SemanticCodeGutter {
                first_number: options.line_numbers_from,
                min_digits: options.line_number_config.min_digits,
                font_size: number_config.font_size,
                color: number_color,
                right_x: number_width - center_x,
            }),
            syntax_colors: options.syntax_colors,
            token_colors: options.token_colors,
        });
        for (index, line) in lines.iter_mut().enumerate() {
            line.position(gutter - center_x, -(index as f64) * step - center_y);
        }
        if let Some(numbers) = numbers.as_mut() {
            numbers.truncate(lines.len());
        }
        for (index, number) in numbers.iter_mut().flatten().enumerate() {
            number.position(
                number_width - number.width() - center_x,
                -(index as f64) * step - center_y,
            );
        }
        let background = &options.background_config;
        let width = panel_dimension("width", max_x - min_x + 2.0 * background.buff)?;
        let height = panel_dimension("height", max_y - min_y + 2.0 * background.buff)?;
        let panel = crate::rounded_rectangle_authoring::manim_rounded_rectangle_path(
            width,
            height,
            [background.corner_radius as f32; 4],
        )
        .map_err(|error| invalid("background", error))?;
        let panel_style = SemanticStyle {
            fill: Some(SemanticPaint::Solid(
                background.fill_color.unwrap_or(highlighted.background),
            )),
            fill_opacity: background.fill_opacity,
            stroke: Some(SemanticPaint::Solid(background.stroke_color)),
            stroke_opacity: background.stroke_opacity,
            stroke_width: background.stroke_width,
            stroke_width_mode: StrokeWidthMode::ScreenSpace,
            stroke_join: StrokeJoin::Miter,
            stroke_cap: StrokeCap::Butt,
            object_opacity: 1.0,
            ..SemanticStyle::default()
        };
        let buttons = if window {
            [0xff5f56, 0xffbd2e, 0x27c93f]
                .into_iter()
                .enumerate()
                .map(|(index, color)| {
                    let mut state =
                        SemanticObjectState::new(StoredGeometry::Circle { radius: 0.1 });
                    state.transform.translation.x = index as f64 * 0.3 - center_x;
                    state.transform.translation.y = row_top + 0.2 - center_y;
                    state.style.fill = Some(SemanticPaint::Solid(Color::from_hex(color)));
                    state
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            lines,
            numbers,
            panel,
            panel_style,
            buttons,
            layout_metrics,
            recipe,
        })
    }

    fn publish(
        self,
        semantic: &mut SemanticStore,
        publish: &mut dyn FnMut(
            &mut SemanticStore,
            SemanticMutationTransaction,
        ) -> Result<
            noon_core::SemanticMutationTransactionResult,
            AuthoringError,
        >,
    ) -> Result<noon_core::SemanticNodeId, TextAuthoringError> {
        let dependencies = self
            .lines
            .iter()
            .chain(self.numbers.iter().flatten())
            .map(|line| line.dependency.clone())
            .collect();
        semantic.with_compiled_text_dependency_batch::<TextAuthoringError, _>(
            dependencies,
            |store, handles| {
                handles
                    .iter()
                    .map(|handle| {
                        store
                            .text_resources()
                            .get(*handle)
                            .cloned()
                            .ok_or(TextAuthoringError::MissingGeometryResource)
                    })
                    .collect()
            },
            |store, handles| {
                let mut tx = SemanticMutationTransaction::new();
                let background = tx.create_node(SemanticNodeCreation::family());
                let panel_geometry = tx
                    .stage_geometry_path(self.panel)
                    .map_err(|error| TextAuthoringError::Semantic(error.into()))?;
                let panel = tx.create_node(SemanticNodeCreation::pending_path_object(
                    panel_geometry,
                    SemanticTransform2_5D::default(),
                    self.panel_style,
                    0.0,
                    SemanticObjectRole::default(),
                ));
                tx.add_member(background, panel);
                for button in self.buttons {
                    let button = tx.create_node(SemanticNodeCreation::object(button));
                    tx.add_member(background, button);
                }
                let highlights = tx.create_node(SemanticNodeCreation::family());
                let code_lines = stage_lines(&mut tx, &self.lines, &handles[..self.lines.len()]);
                let line_numbers = self
                    .numbers
                    .as_ref()
                    .map(|numbers| stage_lines(&mut tx, numbers, &handles[self.lines.len()..]));
                let root = tx.create_node(SemanticNodeCreation::family());
                tx.add_member(root, background);
                tx.add_member(root, highlights);
                if let Some(numbers) = line_numbers {
                    tx.add_member(root, numbers);
                }
                tx.add_member(root, code_lines);
                tx.set_code_layout(
                    root,
                    SemanticTransactionCodeLayout::new(
                        SemanticCodeLayoutNodes {
                            panel: panel.into(),
                            background: background.into(),
                            highlights: highlights.into(),
                            code_lines: code_lines.into(),
                            line_numbers: line_numbers.map(Into::into),
                        },
                        self.layout_metrics,
                        panel_geometry,
                    )
                    .with_source_recipe(self.recipe),
                );
                let result = publish(store, tx).map_err(TextAuthoringError::Semantic)?;
                result.resolve(root).ok_or(TextAuthoringError::Semantic(
                    AuthoringError::UnresolvedCreatedNode(root),
                ))
            },
        )
    }
}

fn stage_lines(
    tx: &mut SemanticMutationTransaction,
    lines: &[PreparedLine],
    handles: &[noon_core::TextResourceHandle],
) -> noon_core::SemanticLocalNodeToken {
    let family = tx.create_node(SemanticNodeCreation::family());
    for (line, handle) in lines.iter().zip(handles) {
        let mut state = SemanticObjectState::new(*handle);
        state.transform = line.transform.into();
        state.style = line.style.clone();
        let object = tx.create_node(SemanticNodeCreation::object(state));
        tx.add_member(family, object);
    }
    family
}

fn panel_dimension(name: &'static str, value: f64) -> Result<f32, CodeAuthoringError> {
    if !value.is_finite() || value < 0.0 || value > f64::from(f32::MAX) {
        return Err(invalid(name, value));
    }
    // Empty, unpadded listings still have a real background path and empty Text
    // line. Avoid injecting a visible placeholder character for this edge case.
    Ok((value as f32).max(f32::EPSILON))
}

pub(super) fn prepare_number(
    index: usize,
    first: i32,
    min_digits: usize,
    color: Color,
    config: &CodeParagraphConfig,
) -> Result<PreparedLine, CodeAuthoringError> {
    let number = i64::try_from(index)
        .ok()
        .and_then(|index| i64::from(first).checked_add(index))
        .ok_or_else(|| invalid("source", "too many lines"))?;
    PreparedLine::new(
        format!(
            "{number:0width$}",
            width = min_digits + usize::from(number < 0)
        ),
        Vec::new(),
        color,
        config,
    )
}
