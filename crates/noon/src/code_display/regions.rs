//! Allocated Code rows become ordinary retained rectangles through shared publication.
use super::*;
use noon_core::{
    SemanticCodeLayout, SemanticMutationTransaction, SemanticNodeCreation, SemanticObjectState,
    SemanticPaint, SemanticStyle, StoredGeometry,
};
use std::ops::Range;

impl CodeHighlightOptions {
    fn validate(self) -> Result<(), CodeAuthoringError> {
        if !self.padding.is_finite() || self.padding < 0.0 {
            return Err(invalid("highlight padding", self.padding));
        }
        if !self.fill_opacity.is_finite() || !(0.0..=1.0).contains(&self.fill_opacity) {
            return Err(invalid("highlight fill_opacity", self.fill_opacity));
        }
        if [
            self.color.red,
            self.color.green,
            self.color.blue,
            self.color.alpha,
        ]
        .into_iter()
        .any(|channel| !channel.is_finite() || !(0.0..=1.0).contains(&channel))
        {
            return Err(invalid("highlight color", format!("{:?}", self.color)));
        }
        Ok(())
    }
}

impl Code {
    /// Create a detached rectangle over a nonempty, zero-based half-open range.
    ///
    /// Regions describe the allocated source-row grid, including blank lines
    /// and indentation, rather than the selected glyphs' ink. Moving or editing
    /// individual text lines does not reflow these slots. The rectangle uses the
    /// panel's current pose, so rotation, reflection and representable scaling
    /// preserve its orientation. Padding is local to that pose.
    pub fn get_highlighted_lines(
        &self,
        lines: Range<usize>,
        options: CodeHighlightOptions,
    ) -> Result<Mobject, CodeAuthoringError> {
        self.publish_highlight(None, lines, options, false)
    }

    /// Create a rectangle and attach it after the panel and before the text.
    /// Later whole-Code transforms include it through ordinary family semantics.
    pub fn highlight_lines(
        &self,
        lines: Range<usize>,
        options: CodeHighlightOptions,
    ) -> Result<Mobject, CodeAuthoringError> {
        self.publish_highlight(None, lines, options, true)
    }

    /// Resolve the sparse declaration and validate its small fixed topology.
    /// Row membership remains authoritative on the ordinary code-line family.
    pub(super) fn layout(&self) -> Result<SemanticCodeLayout, CodeAuthoringError> {
        self.family.validate()?;
        let store = self.family.integration_store().borrow();
        let layout = store
            .semantic_code_layout(self.family.node_id())
            .map_err(AuthoringError::from)?
            .ok_or(CodeAuthoringError::InvalidStructure)?;
        let nodes = layout.nodes();
        if nodes.background != self.background.node_id()
            || nodes.highlights != self.highlights.node_id()
            || nodes.code_lines != self.code_lines.node_id()
            || nodes.line_numbers != self.line_numbers.as_ref().map(MobjectFamily::node_id)
        {
            return Err(CodeAuthoringError::InvalidStructure);
        }
        let expected = [nodes.background, nodes.highlights]
            .into_iter()
            .chain(nodes.line_numbers)
            .chain([nodes.code_lines]);
        let root = store
            .semantic_family_checked(self.family.node_id())
            .map_err(AuthoringError::from)?;
        if !root.members_iter().eq(expected)
            || store
                .semantic_family_member_at_checked(nodes.background, 0)
                .map_err(AuthoringError::from)?
                != Some(nodes.panel)
            || store
                .semantic_family_checked(nodes.code_lines)
                .map_err(AuthoringError::from)?
                .member_count()
                != layout.metrics().line_count
        {
            return Err(CodeAuthoringError::InvalidStructure);
        }
        if let Some(numbers) = nodes.line_numbers {
            if store
                .semantic_family_checked(numbers)
                .map_err(AuthoringError::from)?
                .member_count()
                != layout.metrics().line_count
            {
                return Err(CodeAuthoringError::InvalidStructure);
            }
        }
        Ok(layout)
    }

    pub(super) fn panel_state(
        &self,
        layout: &SemanticCodeLayout,
        scene: Option<&Scene>,
    ) -> Result<SemanticObjectState, CodeAuthoringError> {
        let store = self.family.integration_store();
        let panel = Mobject::from_node(Rc::clone(store), layout.nodes().panel)?;
        let panel_state = match scene {
            Some(scene) => {
                scene.require_effective_capture()?;
                scene.capture_mobject_state(&panel)?
            }
            None => panel.state()?,
        };
        if panel_state.content.geometry() != Some(StoredGeometry::Resource(layout.panel_geometry()))
        {
            return Err(CodeAuthoringError::UnsupportedLineRegion(
                "the original panel geometry was replaced or baked",
            ));
        }
        Ok(panel_state)
    }

    /// Prepare geometry without allocation; also used by live publication tests.
    pub(super) fn highlighted_state(
        &self,
        scene: Option<&Scene>,
        lines: Range<usize>,
        options: CodeHighlightOptions,
    ) -> Result<SemanticObjectState, CodeAuthoringError> {
        options.validate()?;
        let layout = self.layout()?;
        let metrics = layout.metrics();
        if lines.start >= lines.end || lines.end > metrics.line_count {
            return Err(CodeAuthoringError::InvalidLineRange {
                start: lines.start,
                end: lines.end,
                count: metrics.line_count,
            });
        }
        let panel_state = self.panel_state(&layout, scene)?;
        let transform =
            panel_state
                .transform
                .as_planar()
                .ok_or(CodeAuthoringError::UnsupportedLineRegion(
                    "the panel pose is not planar",
                ))?;
        let left = if options.include_line_numbers {
            metrics.gutter_left
        } else {
            metrics.body_left
        } - options.padding;
        let right = metrics.body_right + options.padding;
        let top = metrics.first_baseline - lines.start as f64 * metrics.baseline_step
            + metrics.row_top
            + options.padding;
        let bottom = metrics.first_baseline - (lines.end - 1) as f64 * metrics.baseline_step
            + metrics.row_bottom
            - options.padding;
        let width =
            crate::semantic_mobject::authoring_render_f64("Code highlight width", right - left)?;
        let height =
            crate::semantic_mobject::authoring_render_f64("Code highlight height", top - bottom)?;
        let (x, y) = transform.transform_xy((left + right) * 0.5, (bottom + top) * 0.5);
        let mut pose = transform;
        pose.translation.x = crate::semantic_mobject::authoring_render_f64("Code highlight x", x)?;
        pose.translation.y = crate::semantic_mobject::authoring_render_f64("Code highlight y", y)?;
        // Keep identical content across ranges so ordinary affine Transform
        // can animate both the position and extent without replacing geometry.
        pose.scale.x = crate::semantic_mobject::authoring_render_f64(
            "Code highlight scale.x",
            pose.scale.x * width,
        )?;
        pose.scale.y = crate::semantic_mobject::authoring_render_f64(
            "Code highlight scale.y",
            pose.scale.y * height,
        )?;
        let mut state = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: noon_core::Vec2::new(1.0, 1.0),
        });
        state.transform = pose.into();
        state.set_z_index(panel_state.z_index());
        state.style = SemanticStyle {
            fill: Some(SemanticPaint::Solid(options.color)),
            fill_opacity: options.fill_opacity,
            stroke: None,
            stroke_width: 0.0,
            ..Default::default()
        };
        Ok(state)
    }

    fn publish_highlight(
        &self,
        scene: Option<&mut Scene>,
        lines: Range<usize>,
        options: CodeHighlightOptions,
        attached: bool,
    ) -> Result<Mobject, CodeAuthoringError> {
        let state = self.highlighted_state(scene.as_deref(), lines, options)?;
        let store = Rc::clone(self.family.integration_store());
        let mut transaction = SemanticMutationTransaction::new();
        let highlight = transaction.create_node(SemanticNodeCreation::object(state));
        if attached {
            transaction.add_member(self.highlights.node_id(), highlight);
        }
        let publisher = match scene {
            Some(scene) => admission::Publisher::Scene(scene),
            None => admission::Publisher::Store(Rc::clone(&store)),
        };
        let result = publisher.publish_transaction(transaction)?;
        let node = result
            .resolve(highlight)
            .ok_or(AuthoringError::UnresolvedCreatedNode(highlight))?;
        Mobject::from_node(store, node).map_err(Into::into)
    }
}

impl Scene {
    /// Create a focus rectangle for an allocated Code row range in this Scene.
    ///
    /// An attached rectangle follows the Code family and paints below the text.
    /// A detached rectangle is suitable for ordinary callouts and transforms.
    /// In a running Scene the rectangle uses the current panel pose.
    pub fn code_line_highlight(
        &mut self,
        code: &Code,
        lines: Range<usize>,
        options: CodeHighlightOptions,
        attached: bool,
    ) -> Result<Mobject, CodeAuthoringError> {
        if !Rc::ptr_eq(self.integration_store(), code.family.integration_store()) {
            return Err(AuthoringError::ForeignStore.into());
        }
        code.publish_highlight(Some(self), lines, options, attached)
    }
}
