//! Shared geometry authoring over store-owned semantic object state.
//!
//! Handles retain only their originating store and generational identity. All
//! durable edits use the canonical transaction vocabulary. Captured state is
//! transient input to shared preparation and coherent publication.
use crate::{state_replacement::prepare_become, AuthoringError, ManimBecomeOptions};
use noon_core::{
    Bounds2D64, Color, GeometryRef, GeometryResource, PathCommand, SemanticLocalNodeToken,
    SemanticMutationImpact, SemanticMutationTransaction, SemanticNodeCreation, SemanticNodeId,
    SemanticObjectContent, SemanticObjectState, SemanticPaint, SemanticSheenDirection,
    SemanticStore, SemanticStyle, SemanticTransform2_5D, SemanticVec3, StoredGeometry, StrokeCap,
    StrokeJoin, StrokeWidthMode, Transform2D, Vec2, VectorPath,
};
use std::{cell::RefCell, rc::Rc};
mod bounds;
mod layout;
mod manim_geometry;
mod style;
use bounds::transform_layout_xy;
#[cfg(feature = "latex")]
pub(crate) use bounds::transformed_rect_layout_bounds;
pub(crate) use bounds::{
    boundary_center, boundary_depth_for_leaves, boundary_for_content, depth_for_content,
    layout_for_content, transformed_path_layout_bounds,
};
pub(crate) use style::{
    edit_background_stroke_color, edit_background_stroke_opacity, edit_background_stroke_width,
    edit_color, edit_disable_fill, edit_disable_stroke, edit_fade, edit_fade_occurrences,
    edit_fade_to, edit_fade_to_occurrences, edit_fill, edit_fill_color, edit_fill_opacity,
    edit_manim_opacity, edit_object_opacity, edit_stroke, edit_stroke_color, edit_stroke_opacity,
    edit_stroke_width, fade_factor, manim_color_from_effective, opaque_paint_color,
    parse_stroke_cap, prepare_fill_paint_value, validate_fade_to_inputs, PaintStyleEdit,
};
use style::{parse_stroke_join, parse_stroke_width_mode};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ManimNextToArgs {
    pub direction: (f64, f64),
    pub buff: f64,
    pub aligned_edge: (f64, f64),
    pub mask: (f64, f64),
}

/// World-space endpoints of one analytic Manim Line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ManimLineEndpoints {
    pub start: (f64, f64),
    pub end: (f64, f64),
}

/// Inert, fully typed input for one ordinary Manim geometry object.
///
/// This owns no semantic identity, store, execution state, or clock. A Scene or
/// borrowed live session consumes it in one semantic transaction after every requested
/// constructor option has been validated against the shared semantic state.
#[derive(Clone, Debug)]
pub struct ManimGeometryOptions {
    geometry: GeometryRef,
    transform: SemanticTransform2_5D,
    style: SemanticStyle,
    sheen_direction: SemanticSheenDirection,
    z_index: f64,
    draw_enabled: bool,
    role: noon_core::SemanticObjectRole,
    explicit_angle_radius: Option<f64>,
    resolved_start_angle: Option<f64>,
}

impl ManimGeometryOptions {
    /// Select root drawing eligibility before the constructor publishes anything.
    pub fn set_draw_enabled(&mut self, enabled: bool) {
        self.draw_enabled = enabled;
    }

    /// Attach shared semantic query metadata before this inert request is published.
    pub fn set_semantic_role(&mut self, role: noon_core::SemanticObjectRole) {
        self.role = role;
    }

    /// Return an explicitly supplied radius retained by an intersecting Angle.
    ///
    /// Parallel-line angles are empty in ManimCE and do not retain `radius`.
    pub fn explicit_angle_radius(&self) -> Option<f64> {
        self.explicit_angle_radius
    }

    pub(crate) fn set_explicit_angle_radius(&mut self, radius: Option<f64>) {
        self.explicit_angle_radius = radius;
    }

    /// Return the resolved Manim start angle for regular polygon constructors.
    ///
    /// This is constructor metadata only; the retained Rust path remains the
    /// authoritative geometry representation.
    pub fn resolved_start_angle(&self) -> Option<f64> {
        self.resolved_start_angle
    }

    pub fn circle(radius: f64) -> Result<Self, AuthoringError> {
        Ok(Self::new(
            GeometryRef::circle(positive_f32("radius", radius)?),
            manim_style(Color::RED),
        ))
    }

    pub fn ellipse(width: f64, height: f64) -> Result<Self, AuthoringError> {
        let width = authoring_render_f64("width", width)?;
        let height = authoring_render_f64("height", height)?;
        if width <= 0.0 || height <= 0.0 {
            return Err(AuthoringError::InvalidEllipseDimensions { width, height });
        }
        let mut options = Self::new(GeometryRef::circle(1.0), manim_style(Color::RED));
        options.set_scale(width * 0.5, height * 0.5)?;
        Ok(options)
    }

    pub fn square(side: f64) -> Result<Self, AuthoringError> {
        Self::rectangle(side, side)
    }

    pub fn rectangle(width: f64, height: f64) -> Result<Self, AuthoringError> {
        Ok(Self::new(
            GeometryRef::rectangle(
                positive_f32("width", width)?,
                positive_f32("height", height)?,
            ),
            manim_style(Color::WHITE),
        ))
    }

    pub fn line(x1: f64, y1: f64, x2: f64, y2: f64) -> Result<Self, AuthoringError> {
        Ok(Self::new(
            GeometryRef::line(semantic_xy(x1, y1)?, semantic_xy(x2, y2)?),
            manim_style(Color::WHITE),
        ))
    }

    pub fn path(path: VectorPath) -> Result<Self, AuthoringError> {
        if !path.is_finite() {
            return Err(AuthoringError::NonFiniteGeometry);
        }
        Ok(Self::new(
            GeometryRef::path(path),
            manim_style(Color::WHITE),
        ))
    }

    /// Prepare one path with an explicit authored style for Scene-owned publication.
    ///
    /// This preserves the ordinary `Scene::path` defaults exactly: an identity
    /// transform and priority zero, with the caller's complete semantic style.
    pub(crate) fn path_with_style(path: VectorPath, style: SemanticStyle) -> Self {
        Self::new(GeometryRef::path(path), style)
    }

    pub fn surrounding_rectangle(
        bounds: Bounds2D64,
        buff_x: f64,
        buff_y: f64,
        corner_radius: f64,
    ) -> Result<Self, AuthoringError> {
        let mut options = Self::matcher_rectangle(bounds, buff_x, buff_y, corner_radius)?;
        options.style = manim_style(Color::from_hex(0xFFFF00));
        options.set_translation(
            (bounds.min_x + bounds.max_x) * 0.5,
            (bounds.min_y + bounds.max_y) * 0.5,
        )?;
        Ok(options)
    }

    pub fn background_rectangle(
        bounds: Bounds2D64,
        buff_x: f64,
        buff_y: f64,
        corner_radius: f64,
        fill_opacity: f64,
    ) -> Result<Self, AuthoringError> {
        let mut options = Self::matcher_rectangle(bounds, buff_x, buff_y, corner_radius)?;
        options.style = manim_style(Color::BLACK);
        edit_fill(&mut options.style, 0.0, 0.0, 0.0, fill_opacity)?;
        options.style.stroke_width = 0.0;
        options.style.stroke_opacity = 0.0;
        options.set_translation(
            (bounds.min_x + bounds.max_x) * 0.5,
            (bounds.min_y + bounds.max_y) * 0.5,
        )?;
        Ok(options)
    }

    /// Prepare the two ordinary Line leaves that make up ManimCE v0.21 Cross.
    ///
    /// The public Cross wrapper is a VGroup of these two independent semantic
    /// objects. Rust owns target-bound observation and endpoint geometry; language
    /// adapters only wrap the returned inert options and create the semantic family.
    pub fn cross_lines(
        bounds: Option<Bounds2D64>,
        scale_factor: f64,
    ) -> Result<[Self; 2], AuthoringError> {
        let scale_factor = authoring_render_f64("cross scale_factor", scale_factor)?;
        let (center_x, center_y, half_width, half_height) = match bounds {
            Some(bounds) => {
                for (name, value) in [
                    ("bounds.min_x", bounds.min_x),
                    ("bounds.min_y", bounds.min_y),
                    ("bounds.max_x", bounds.max_x),
                    ("bounds.max_y", bounds.max_y),
                ] {
                    authoring_render_f64(name, value)?;
                }
                if bounds.max_x < bounds.min_x || bounds.max_y < bounds.min_y {
                    return Err(AuthoringError::UnorderedBounds(bounds));
                }
                (
                    (bounds.min_x + bounds.max_x) * 0.5,
                    (bounds.min_y + bounds.max_y) * 0.5,
                    bounds.width() * 0.5 * scale_factor,
                    bounds.height() * 0.5 * scale_factor,
                )
            }
            None => (0.0, 0.0, scale_factor, scale_factor),
        };
        Ok([
            Self::line(
                center_x - half_width,
                center_y + half_height,
                center_x + half_width,
                center_y - half_height,
            )?,
            Self::line(
                center_x + half_width,
                center_y + half_height,
                center_x - half_width,
                center_y - half_height,
            )?,
        ])
    }

    fn new(geometry: GeometryRef, style: SemanticStyle) -> Self {
        Self {
            geometry,
            transform: SemanticTransform2_5D::default(),
            style,
            sheen_direction: SemanticSheenDirection::DEFAULT,
            z_index: 0.0,
            draw_enabled: true,
            role: noon_core::SemanticObjectRole::Ordinary,
            explicit_angle_radius: None,
            resolved_start_angle: None,
        }
    }

    fn matcher_rectangle(
        bounds: Bounds2D64,
        buff_x: f64,
        buff_y: f64,
        corner_radius: f64,
    ) -> Result<Self, AuthoringError> {
        for (name, value) in [
            ("bounds.min_x", bounds.min_x),
            ("bounds.min_y", bounds.min_y),
            ("bounds.max_x", bounds.max_x),
            ("bounds.max_y", bounds.max_y),
            ("buff_x", buff_x),
            ("buff_y", buff_y),
        ] {
            authoring_render_f64(name, value)?;
        }
        if bounds.max_x < bounds.min_x || bounds.max_y < bounds.min_y {
            return Err(AuthoringError::UnorderedBounds(bounds));
        }
        let path = crate::rounded_rectangle_authoring::manim_rounded_rectangle_path(
            positive_f32("width", bounds.width() + 2.0 * buff_x)?,
            positive_f32("height", bounds.height() + 2.0 * buff_y)?,
            [finite_f32("corner_radius", corner_radius)?; 4],
        )
        .map_err(AuthoringError::from)?;
        Ok(Self::new(
            GeometryRef::path(path),
            manim_style(Color::WHITE),
        ))
    }

    /// Set inert constructor priority without allocating a semantic identity.
    pub fn set_z_index(&mut self, value: f64) -> Result<(), AuthoringError> {
        if !value.is_finite() {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        self.z_index = value;
        Ok(())
    }

    pub fn set_translation(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        let value = authoring_xy_f64(x, y)?;
        self.transform.translation.x = value.x;
        self.transform.translation.y = value.y;
        Ok(())
    }

    pub fn set_scale(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        let value = authoring_xy_f64(x, y)?;
        self.transform.scale.x = value.x;
        self.transform.scale.y = value.y;
        Ok(())
    }

    pub fn scale_by(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        let value = authoring_xy_f64(x, y)?;
        let next_x = self.transform.scale.x * value.x;
        let next_y = self.transform.scale.y * value.y;
        SemanticVec3::new(next_x, next_y, self.transform.scale.z)
            .lower_xy_f32()
            .map_err(AuthoringError::from)?;
        self.transform.scale.x = next_x;
        self.transform.scale.y = next_y;
        Ok(())
    }

    pub fn set_rotation(&mut self, angle: f64) -> Result<(), AuthoringError> {
        self.transform.rotation_z = authoring_render_f64("rotation", angle)?;
        Ok(())
    }

    pub fn set_color(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> Result<(), AuthoringError> {
        edit_color(&mut self.style, red, green, blue, alpha)
    }

    pub fn disable_fill(&mut self) {
        edit_disable_fill(&mut self.style);
    }

    pub fn set_fill(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        opacity: f64,
    ) -> Result<(), AuthoringError> {
        edit_fill(&mut self.style, red, green, blue, opacity)
    }

    pub fn set_fill_color(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> Result<(), AuthoringError> {
        edit_fill_color(&mut self.style, red, green, blue, alpha)
    }

    pub fn set_fill_opacity(&mut self, opacity: f64) -> Result<(), AuthoringError> {
        edit_fill_opacity(&mut self.style, opacity)
    }

    pub fn disable_stroke(&mut self) {
        edit_disable_stroke(&mut self.style);
    }

    pub fn set_stroke(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        opacity: f64,
    ) -> Result<(), AuthoringError> {
        edit_stroke(&mut self.style, red, green, blue, opacity)
    }

    pub fn set_stroke_color(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> Result<(), AuthoringError> {
        edit_stroke_color(&mut self.style, red, green, blue, alpha)
    }

    pub fn set_stroke_opacity(&mut self, opacity: f64) -> Result<(), AuthoringError> {
        edit_stroke_opacity(&mut self.style, opacity)
    }

    pub fn set_stroke_width(&mut self, width: f64) -> Result<(), AuthoringError> {
        edit_stroke_width(&mut self.style, width)
    }

    pub fn set_stroke_width_mode(&mut self, mode: &str) -> Result<(), AuthoringError> {
        self.style.stroke_width_mode = parse_stroke_width_mode(mode)?;
        Ok(())
    }

    pub fn set_stroke_join(&mut self, join: &str) -> Result<(), AuthoringError> {
        self.style.stroke_join = parse_stroke_join(join)?;
        Ok(())
    }

    /// Set or clear a retained foreground dash pattern in local path-distance units.
    /// This does not change the existing paint, rail, width, or geometry.
    pub fn set_stroke_flow(&mut self, flow: Option<noon_core::StrokeFlow>) {
        self.style.stroke_flow = flow;
    }

    /// Configure the foreground stroke on this constructor without changing its shape.
    pub fn set_sketch_stroke(
        &mut self,
        color: Color,
        roughness: f64,
        seed: u32,
    ) -> Result<(), AuthoringError> {
        if !matches!(
            self.geometry,
            GeometryRef::Circle { .. }
                | GeometryRef::Rectangle { .. }
                | GeometryRef::Line { .. }
                | GeometryRef::VectorPath(_)
        ) {
            return Err(AuthoringError::InvalidSketchStroke(
                "a sketch stroke requires 2D vector geometry",
            ));
        }
        let stroke = noon_core::SketchStroke::new(roughness, seed).ok_or(
            AuthoringError::InvalidSketchStroke("sketch roughness must be between 0 and 2"),
        )?;
        self.set_stroke_color(
            color.red.into(),
            color.green.into(),
            color.blue.into(),
            color.alpha.into(),
        )?;
        self.set_stroke_opacity(color.alpha.into())?;
        self.style.sketch_stroke = (stroke.roughness() > 0.0).then_some(stroke);
        Ok(())
    }

    pub fn set_stroke_cap(&mut self, cap: &str) -> Result<(), AuthoringError> {
        self.style.stroke_cap = parse_stroke_cap(cap)?;
        Ok(())
    }

    /// Set authored sheen-direction metadata before geometry publication.
    pub fn set_sheen_direction(
        &mut self,
        x: f64,
        y: f64,
        z: f64,
        dimensions: u8,
    ) -> Result<(), AuthoringError> {
        let direction = SemanticSheenDirection::new(SemanticVec3::new(x, y, z), dimensions);
        if !direction.value.is_finite() {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        if !matches!(dimensions, 2 | 3) || (dimensions == 2 && z != 0.0) {
            return Err(AuthoringError::InvalidDimension(u32::from(dimensions)));
        }
        self.sheen_direction = direction;
        Ok(())
    }

    pub fn set_object_opacity(&mut self, opacity: f64) -> Result<(), AuthoringError> {
        edit_object_opacity(&mut self.style, opacity)
    }

    /// Build one semantic object state while scoping any newly interned path to
    /// the publication that consumes it. If the publication rejects, the store
    /// removes the unpublished path before returning the same error.
    pub(crate) fn with_state<T>(
        self,
        store: &mut SemanticStore,
        publish: impl FnOnce(&mut SemanticStore, SemanticObjectState) -> Result<T, AuthoringError>,
    ) -> Result<T, AuthoringError> {
        if let Some(state) = self.inline_state()? {
            return publish(store, state);
        }
        let Self {
            geometry,
            transform,
            style,
            sheen_direction,
            z_index,
            draw_enabled,
            role,
            explicit_angle_radius: _,
            resolved_start_angle: _,
        } = self;
        match geometry {
            GeometryRef::Circle { .. }
            | GeometryRef::Rectangle { .. }
            | GeometryRef::Line { .. } => {
                unreachable!("inline geometry returned from inline_state")
            }
            GeometryRef::VectorPath(path) => store.with_geometry_path(path, |store, handle| {
                let mut state = manim_geometry_state(
                    StoredGeometry::Resource(handle),
                    transform,
                    style,
                    z_index,
                    role,
                );
                state.sheen_direction = sheen_direction;
                state.set_draw_enabled(draw_enabled);
                publish(store, state)
            }),
            GeometryRef::MeshMorph(_) | GeometryRef::External(_) => Err(
                AuthoringError::Unsupported(crate::UnsupportedAuthoringOperation::ExternalGeometry),
            ),
        }
    }

    /// Stage a retained vector-path declaration in one unpublished semantic
    /// transaction. The path payload remains transaction-owned until the
    /// prepared transaction's final scoped resource publication; the returned
    /// local node token is never a durable semantic identity.
    pub fn stage_pending_path_object(
        self,
        transaction: &mut SemanticMutationTransaction,
    ) -> Result<SemanticLocalNodeToken, AuthoringError> {
        self.validate_stroke_flow()?;
        if !self.geometry.is_finite()
            || !self.transform.translation.is_finite()
            || !self.transform.scale.is_finite()
            || !self.transform.rotation_z.is_finite()
            || !self.style.is_finite()
            || !self.sheen_direction.is_valid()
            || !self.z_index.is_finite()
        {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        let Self {
            geometry,
            transform,
            style,
            sheen_direction,
            z_index,
            draw_enabled,
            role,
            explicit_angle_radius: _,
            resolved_start_angle: _,
        } = self;
        let GeometryRef::VectorPath(path) = geometry else {
            return Err(AuthoringError::Unsupported(
                crate::UnsupportedAuthoringOperation::PathQueryContent,
            ));
        };
        let resource = transaction.stage_geometry_path(path)?;
        // This transaction-only creation declaration is resolved by the shared
        // prepared resource suffix. It cannot enter durable object content with
        // a local token in place of a store-owned resource handle.
        let node = transaction.create_node(SemanticNodeCreation::pending_path_object(
            resource, transform, style, z_index, role,
        ));
        if !draw_enabled {
            transaction.set_draw_enabled(node, false);
        }
        if sheen_direction != SemanticSheenDirection::DEFAULT {
            transaction.set_sheen_direction(node, sheen_direction);
        }
        Ok(node)
    }

    /// Materialize analytic geometry without admitting an arena resource.
    ///
    /// The callback collector uses this narrow split for provisional Circle,
    /// Rectangle, and Line nodes: their state can be prepared and inspected
    /// before the callback publishes. Vector paths deliberately return `None`
    /// so their payload remains owned by the later scoped resource-admission
    /// boundary rather than entering the store before the whole callback can
    /// commit.
    pub fn inline_state(&self) -> Result<Option<SemanticObjectState>, AuthoringError> {
        self.validate_stroke_flow()?;
        if !self.geometry.is_finite()
            || !self.transform.translation.is_finite()
            || !self.transform.scale.is_finite()
            || !self.transform.rotation_z.is_finite()
            || !self.style.is_finite()
            || !self.sheen_direction.is_valid()
            || !self.z_index.is_finite()
        {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        let geometry = match &self.geometry {
            GeometryRef::Circle { radius } => StoredGeometry::Circle { radius: *radius },
            GeometryRef::Rectangle { size } => StoredGeometry::Rectangle { size: *size },
            GeometryRef::Line { start, end } => StoredGeometry::Line {
                start: *start,
                end: *end,
            },
            GeometryRef::VectorPath(_) => return Ok(None),
            GeometryRef::MeshMorph(_) | GeometryRef::External(_) => {
                return Err(AuthoringError::Unsupported(
                    crate::UnsupportedAuthoringOperation::ExternalGeometry,
                ));
            }
        };
        let mut state = manim_geometry_state(
            geometry,
            self.transform,
            self.style.clone(),
            self.z_index,
            self.role,
        );
        state.sheen_direction = self.sheen_direction;
        state.set_draw_enabled(self.draw_enabled);
        Ok(Some(state))
    }

    fn validate_stroke_flow(&self) -> Result<(), AuthoringError> {
        if self.style.stroke_flow.is_some()
            && (self.transform.translation.z != 0.0 || self.transform.scale.z != 1.0)
        {
            return Err(AuthoringError::Unsupported(
                crate::UnsupportedAuthoringOperation::StrokeFlowContent,
            ));
        }
        noon_compile::validate_stroke_flow_geometry_style(&self.geometry, &self.style).map_err(
            |_| {
                AuthoringError::Unsupported(crate::UnsupportedAuthoringOperation::StrokeFlowContent)
            },
        )
    }

    /// State-only materialization for remaining callers tracked by #1603.
    /// Geometry constructors must use `with_state` so path admission stays
    /// inside their fallible publication boundary.
    pub(crate) fn into_state(
        self,
        store: &mut SemanticStore,
    ) -> Result<SemanticObjectState, AuthoringError> {
        self.with_state(store, |_store, state| Ok(state))
    }
}

fn manim_geometry_state(
    geometry: StoredGeometry,
    transform: SemanticTransform2_5D,
    style: SemanticStyle,
    z_index: f64,
    role: noon_core::SemanticObjectRole,
) -> SemanticObjectState {
    let mut state = SemanticObjectState::new(geometry);
    state.transform = transform.into();
    state.style = style;
    state.set_z_index(z_index);
    state.set_role(role);
    state
}

/// Build the ordinary state used by `ManimGeometryOptions::path` after the
/// caller has admitted its immutable path in a shared batch scope.
///
/// Composite authoring uses this to keep several paths and their containing
/// family in one semantic transaction; individual callers should keep using
/// `ManimGeometryOptions::with_state`.
pub(crate) fn manim_path_resource_state(
    handle: noon_core::GeometryResourceHandle,
) -> SemanticObjectState {
    manim_geometry_state(
        StoredGeometry::Resource(handle),
        SemanticTransform2_5D::default(),
        manim_style(Color::WHITE),
        0.0,
        noon_core::SemanticObjectRole::Ordinary,
    )
}

/// An aliasing handle to one node. Use `copy_handle` for an independent object.
#[derive(Clone, Debug)]
pub struct Mobject {
    store: Rc<RefCell<SemanticStore>>,
    id: SemanticNodeId,
}

impl PartialEq for Mobject {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.store, &other.store) && self.id == other.id
    }
}

impl Mobject {
    pub fn new(
        store: Rc<RefCell<SemanticStore>>,
        state: SemanticObjectState,
    ) -> Result<Self, AuthoringError> {
        validate_content(&store.borrow(), state.content)?;
        let mut transaction = SemanticMutationTransaction::new();
        transaction.add_node(SemanticNodeCreation::object(state));
        let result = transaction
            .apply(&mut store.borrow_mut())
            .map_err(AuthoringError::from)?;
        let [SemanticMutationImpact::NodeAdded { node: id }] = result.impacts() else {
            unreachable!("one object creation produces one identity")
        };
        Ok(Self { store, id: *id })
    }

    pub fn from_node(
        store: Rc<RefCell<SemanticStore>>,
        id: SemanticNodeId,
    ) -> Result<Self, AuthoringError> {
        let handle = Self { store, id };
        handle.validate()?;
        Ok(handle)
    }

    /// Raw shared arena access for explicit integration, not live mutation.
    ///
    /// External edits can invalidate generational handles and leave an existing
    /// execution session on a stale scene revision. Use the owning Scene for
    /// persistent edits after lowering. See [`crate::integration`].
    pub fn integration_store(&self) -> &Rc<RefCell<SemanticStore>> {
        &self.store
    }
    pub fn node_id(&self) -> SemanticNodeId {
        self.id
    }
    pub fn state(&self) -> Result<SemanticObjectState, AuthoringError> {
        self.validate()?;
        self.store
            .borrow()
            .semantic_object_state_checked(self.id)
            .cloned()
            .map_err(AuthoringError::from)
    }
    /// Validate this handle without mutation, preserving typed identity/resource errors.
    pub fn validate(&self) -> Result<(), AuthoringError> {
        let store = self.store.borrow();
        let state = store.semantic_object_state_checked(self.id)?;
        validate_content(&store, state.content)?;
        Ok(())
    }
    pub fn require_same_store(&self, other: &Self) -> Result<(), AuthoringError> {
        if !Rc::ptr_eq(&self.store, &other.store) {
            return Err(AuthoringError::ForeignStore);
        }
        self.validate()?;
        other.validate()
    }

    /// Set or clear retained foreground dashes or dots on one static planar vector leaf.
    /// Animate signed, unwrapped phase using ordinary authored transform targets;
    /// the pattern follows local path distance and scales with the object.
    /// Dot diameter is the local stroke width; validated instantaneous edits are supported,
    /// but width animation and dotted flow cannot run together. Clear dots before
    /// animating width, or apply them after that animation completes.
    pub fn set_stroke_flow(
        &mut self,
        flow: Option<noon_core::StrokeFlow>,
    ) -> Result<(), AuthoringError> {
        let mut state = self.state()?;
        state.style.stroke_flow = flow;
        self.commit_state(state)
    }

    /// The currently authored pattern, not a sampled animation value.
    pub fn stroke_flow(&self) -> Result<Option<noon_core::StrokeFlow>, AuthoringError> {
        Ok(self.state()?.style.stroke_flow)
    }

    /// Commit presentation changes atomically while retaining node-owned identity,
    /// source/painter metadata, role, bindings, and family membership.
    pub fn commit_state(&mut self, state: SemanticObjectState) -> Result<(), AuthoringError> {
        validate_content(&self.store.borrow(), state.content)?;
        let previous = self.state()?;
        validate_stroke_flow_state(&state, &self.store.borrow(), Some(&previous))?;
        let mut transaction = SemanticMutationTransaction::new();
        stage_state_changes(&mut transaction, self.id, &previous, &state);
        transaction
            .apply(&mut self.store.borrow_mut())
            .map(|_| ())
            .map_err(AuthoringError::from)
    }

    pub fn copy_handle(&self) -> Result<Self, AuthoringError> {
        Ok(self.copy_with_references(&[])?.root().clone())
    }
    pub fn target_editor(&self) -> Result<Self, AuthoringError> {
        self.copy_handle()
    }

    pub fn from_geometry(
        store: Rc<RefCell<SemanticStore>>,
        geometry: GeometryRef,
        style: SemanticStyle,
    ) -> Result<Self, AuthoringError> {
        Self::from_geometry_state(store, geometry, SemanticTransform2_5D::default(), style)
    }
    pub fn from_manim_geometry(
        store: Rc<RefCell<SemanticStore>>,
        options: ManimGeometryOptions,
    ) -> Result<Self, AuthoringError> {
        let id = {
            let mut store_ref = store.borrow_mut();
            options.with_state(&mut store_ref, |store, state| {
                validate_content(store, state.content)?;
                let mut transaction = SemanticMutationTransaction::new();
                transaction.add_node(SemanticNodeCreation::object(state));
                let result = transaction.apply(store).map_err(AuthoringError::from)?;
                let [SemanticMutationImpact::NodeAdded { node: id }] = result.impacts() else {
                    unreachable!("one object creation produces one identity")
                };
                Ok(*id)
            })?
        };
        Ok(Self { store, id })
    }

    fn from_geometry_state(
        store: Rc<RefCell<SemanticStore>>,
        geometry: GeometryRef,
        transform: SemanticTransform2_5D,
        style: SemanticStyle,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(
            store,
            ManimGeometryOptions {
                geometry,
                transform,
                style,
                sheen_direction: SemanticSheenDirection::DEFAULT,
                z_index: 0.0,
                draw_enabled: true,
                role: noon_core::SemanticObjectRole::Ordinary,
                explicit_angle_radius: None,
                resolved_start_angle: None,
            },
        )
    }
    pub fn manim_circle(
        store: Rc<RefCell<SemanticStore>>,
        radius: f64,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(store, ManimGeometryOptions::circle(radius)?)
    }
    pub fn manim_ellipse(
        store: Rc<RefCell<SemanticStore>>,
        width: f64,
        height: f64,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(store, ManimGeometryOptions::ellipse(width, height)?)
    }
    pub fn manim_square(
        store: Rc<RefCell<SemanticStore>>,
        side: f64,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(store, ManimGeometryOptions::square(side)?)
    }
    pub fn manim_rectangle(
        store: Rc<RefCell<SemanticStore>>,
        width: f64,
        height: f64,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(store, ManimGeometryOptions::rectangle(width, height)?)
    }
    pub fn manim_line(
        store: Rc<RefCell<SemanticStore>>,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    ) -> Result<Self, AuthoringError> {
        Self::from_manim_geometry(store, ManimGeometryOptions::line(x1, y1, x2, y2)?)
    }

    pub fn wire_translation(&self) -> Result<(f64, f64), AuthoringError> {
        let t = self
            .state()?
            .transform
            .translation
            .lower_xy_f32()
            .map_err(AuthoringError::from)?;
        Ok((t.x as f64, t.y as f64))
    }
    pub fn wire_scale(&self) -> Result<(f64, f64), AuthoringError> {
        let t = self
            .state()?
            .transform
            .scale
            .lower_xy_f32()
            .map_err(AuthoringError::from)?;
        Ok((t.x as f64, t.y as f64))
    }
    pub fn wire_rotation(&self) -> Result<f64, AuthoringError> {
        Ok(finite_f32(
            "rotation",
            self.state()?
                .transform
                .planar_rotation()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
        )? as f64)
    }
    pub fn wire_fill(&self) -> Result<Option<(f64, f64, f64, f64)>, AuthoringError> {
        let s = self.state()?.style;
        Ok(solid_color_with_opacity(s.fill.as_ref(), s.fill_opacity).map(color_tuple))
    }
    pub fn wire_stroke(&self) -> Result<Option<(f64, f64, f64, f64)>, AuthoringError> {
        let s = self.state()?.style;
        Ok(solid_color_with_opacity(s.stroke.as_ref(), s.stroke_opacity).map(color_tuple))
    }
    pub fn wire_stroke_width(&self) -> Result<f64, AuthoringError> {
        Ok(finite_f32("stroke width", self.state()?.style.stroke_width)? as f64)
    }
    pub fn stroke_cap(&self) -> Result<StrokeCap, AuthoringError> {
        Ok(self.state()?.style.stroke_cap)
    }
    pub fn wire_object_opacity(&self) -> Result<f64, AuthoringError> {
        Ok(self.state()?.style.object_opacity as f32 as f64)
    }

    /// Return world-space endpoints, including geometry replaced by point matching.
    pub fn manim_line_endpoints(&self) -> Result<ManimLineEndpoints, AuthoringError> {
        let state = self.state()?;
        line_endpoints_for_state(
            &self.store.borrow(),
            &state,
            state
                .transform
                .as_planar()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
        )
    }

    /// Return visible fill RGB, falling back to stroke RGB, independently of opacity.
    pub fn manim_color(&self) -> Result<Color, AuthoringError> {
        style::manim_color_from_semantic(&self.state()?.style)
    }

    /// Interpolate the Manim VMobject color channels and sheen direction from
    /// two source states, publishing the complete result through this object's
    /// shared semantic store.
    pub fn interpolate_manim_style(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        alpha: f64,
    ) -> Result<(), AuthoringError> {
        self.require_same_store(start)?;
        self.require_same_store(end)?;

        let mut result = self.state()?;
        let start_state = start.state()?;
        let end_state = end.state()?;
        let (style, sheen_direction) =
            interpolate_manim_vmobject_style(&result.style, &start_state, &end_state, alpha)?;
        result.style = style;
        result.sheen_direction = sheen_direction;
        self.commit_state(result)
    }

    /// Interpolate one Manim VMobject's world-space point array and supported
    /// style fields, publishing the geometry and style through one transaction.
    pub fn interpolate_manim(
        &mut self,
        start: &Mobject,
        end: &Mobject,
        alpha: f64,
    ) -> Result<(), AuthoringError> {
        self.require_same_store(start)?;
        self.require_same_store(end)?;

        let receiver_state = self.state()?;
        let start_state = start.state()?;
        let end_state = end.state()?;
        let (start_points, end_points) = {
            let store = self.store.borrow();
            let points = |state: &SemanticObjectState| {
                let path = crate::path_editing::world_path(&store, state)?;
                crate::path_editing::manim_points_f64_for_path(&path)
            };
            (points(&start_state)?, points(&end_state)?)
        };
        let prepared = prepare_manim_interpolation(
            &self.store.borrow(),
            self.id,
            receiver_state,
            ManimInterpolationInput {
                start_state: &start_state,
                end_state: &end_state,
                start_points: &start_points,
                end_points: &end_points,
                alpha,
            },
        )?;
        prepared.publish(&mut self.store.borrow_mut(), |store, transaction| {
            transaction
                .apply(store)
                .map(|_| ())
                .map_err(AuthoringError::from)
        })
    }

    pub(crate) fn manim_line_endpoints_at(
        &self,
        transform: Transform2D,
    ) -> Result<ManimLineEndpoints, AuthoringError> {
        let state = self.state()?;
        line_endpoints_for_state(
            &self.store.borrow(),
            &state,
            semantic_transform_with_effective_affine(
                state
                    .transform
                    .as_planar()
                    .ok_or(AuthoringError::NonFiniteObjectState)?,
                transform,
            ),
        )
    }

    pub(crate) fn boundary_bounds(&self) -> Result<Option<Bounds2D64>, AuthoringError> {
        if self.has_members()? {
            return Ok(crate::LayoutAnchor::from(self).layout()?.boundary_bounds());
        }
        self.content_boundary_bounds()
    }

    pub(crate) fn content_boundary_bounds(&self) -> Result<Option<Bounds2D64>, AuthoringError> {
        let store = self.store.borrow();
        let state = store
            .semantic_object_state_checked(self.id)
            .map_err(AuthoringError::from)?;
        boundary_for_content(
            &store,
            state.content,
            state
                .transform
                .as_planar()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
        )
    }

    pub(crate) fn boundary_bounds_at(
        &self,
        transform: Transform2D,
    ) -> Result<Option<Bounds2D64>, AuthoringError> {
        let store = self.store.borrow();
        let state = store
            .semantic_object_state_checked(self.id)
            .map_err(AuthoringError::from)?;
        boundary_for_content(
            &store,
            state.content,
            semantic_transform_with_effective_affine(
                state
                    .transform
                    .as_planar()
                    .ok_or(AuthoringError::NonFiniteObjectState)?,
                transform,
            ),
        )
    }

    /// Bounds used for authored dimensions. Paths include their equivalent cubic
    /// handles; centers and critical points use path anchors instead.
    pub fn layout_bounds(&self) -> Result<Option<Bounds2D64>, AuthoringError> {
        if self.has_members()? {
            return Ok(crate::LayoutAnchor::from(self).layout()?.bounds());
        }
        self.content_layout_bounds()
    }

    pub(crate) fn content_layout_bounds(&self) -> Result<Option<Bounds2D64>, AuthoringError> {
        let store = self.store.borrow();
        let state = store
            .semantic_object_state_checked(self.id)
            .map_err(AuthoringError::from)?;
        layout_for_content(
            &store,
            state.content,
            state
                .transform
                .as_planar()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
        )
    }

    /// Resolve authored content through an effective renderer-independent
    /// transform. Live layout queries use this one-object semantic calculation
    /// rather than renderer visibility bounds, which include stroke expansion.
    pub(crate) fn layout_bounds_at(
        &self,
        transform: Transform2D,
    ) -> Result<Option<Bounds2D64>, AuthoringError> {
        let store = self.store.borrow();
        let state = store
            .semantic_object_state_checked(self.id)
            .map_err(AuthoringError::from)?;
        let semantic_transform = semantic_transform_with_effective_affine(
            state
                .transform
                .as_planar()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
            transform,
        );
        layout_for_content(&store, state.content, semantic_transform)
    }

    pub(crate) fn has_members(&self) -> Result<bool, AuthoringError> {
        self.validate()?;
        Ok(self
            .store
            .borrow()
            .node(self.id)
            .expect("validated object")
            .members_iter()
            .next()
            .is_some())
    }

    pub fn center(&self) -> Result<(f64, f64), AuthoringError> {
        if self.has_members()? {
            return Ok(crate::LayoutAnchor::from(self).layout()?.center());
        }
        self.content_center()
    }

    pub(crate) fn content_center(&self) -> Result<(f64, f64), AuthoringError> {
        let store = self.store.borrow();
        let state = store
            .semantic_object_state_checked(self.id)
            .map_err(AuthoringError::from)?;
        let mut transform = state
            .transform
            .as_planar()
            .ok_or(AuthoringError::NonFiniteObjectState)?;
        let translation = transform.translation;
        // Measure around the origin, then translate the center once. Translating
        // both extrema before averaging can lose a small authored translation or
        // introduce platform-dependent rounding even for centrally symmetric content.
        transform.translation.x = 0.0;
        transform.translation.y = 0.0;
        Ok(boundary_center(
            boundary_for_content(&store, state.content, transform)?,
            (translation.x, translation.y),
        ))
    }
    pub fn width(&self) -> Result<f64, AuthoringError> {
        Ok(self.layout_bounds()?.map_or(0.0, Bounds2D64::width))
    }
    pub fn height(&self) -> Result<f64, AuthoringError> {
        Ok(self.layout_bounds()?.map_or(0.0, Bounds2D64::height))
    }

    pub fn become_handle(
        &mut self,
        other: &Self,
        options: ManimBecomeOptions,
    ) -> Result<(), AuthoringError> {
        self.require_same_store(other)?;
        let source = self.state()?;
        let target = other.state()?;
        let prepared = prepare_become(
            &self.store.borrow(),
            self.id,
            other.id,
            &source,
            target,
            options,
            None,
        )?;
        prepared.publish(&mut self.store.borrow_mut(), |store, transaction| {
            transaction
                .apply(store)
                .map(|_| ())
                .map_err(AuthoringError::from)
        })
    }

    /// Derive the effective transform that maps this analytic Line's immutable
    /// local endpoints onto two requested world endpoints. This is pure: callback
    /// hosts can validate first, then stage the returned transform in their phase
    /// overlay without editing authored state.
    pub fn line_match_transform(
        &self,
        target_start: Vec2,
        target_end: Vec2,
    ) -> Result<Transform2D, AuthoringError> {
        let state = self.state()?;
        let StoredGeometry::Line { start, end } =
            state.content.geometry().ok_or(AuthoringError::Unsupported(
                crate::UnsupportedAuthoringOperation::LineMatchSourceContent,
            ))?
        else {
            return Err(AuthoringError::Unsupported(
                crate::UnsupportedAuthoringOperation::LineMatchSourceContent,
            ));
        };
        line_match_transform(start, end, target_start, target_end)
    }
    pub fn manim_scale(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        crate::LayoutAnchor::from(&*self).scale(x, y, crate::ManimRotationPivot::Center)
    }
    pub fn replace_handle(
        &mut self,
        other: &Self,
        dim_to_match: u32,
        stretch: bool,
    ) -> Result<(), AuthoringError> {
        crate::LayoutAnchor::from(&*self).replace_layout(
            &crate::LayoutAnchor::from(other),
            dim_to_match.try_into()?,
            stretch,
        )
    }

    pub fn move_to(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        self.validate()?;
        semantic_xy(x, y)?;
        let center = self.center()?;
        self.shift(x - center.0, y - center.1)
    }

    pub fn critical_point(
        &self,
        direction_x: f64,
        direction_y: f64,
    ) -> Result<(f64, f64), AuthoringError> {
        let Some(bounds) = self.boundary_bounds()? else {
            return self.center();
        };
        let center = self.center()?;
        Ok((
            if direction_x < 0.0 {
                bounds.min_x
            } else if direction_x > 0.0 {
                bounds.max_x
            } else {
                center.0
            },
            if direction_y < 0.0 {
                bounds.min_y
            } else if direction_y > 0.0 {
                bounds.max_y
            } else {
                center.1
            },
        ))
    }

    /// Shift own content and every unique descendant in one validated transaction.
    pub fn shift(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        self.shift_3d(SemanticVec3::new(x, y, 0.0))
    }

    /// Translate all three semantic coordinates without changing planar orientation.
    pub fn shift_3d(&mut self, delta: SemanticVec3) -> Result<(), AuthoringError> {
        self.validate()?;
        let translation = crate::family_authoring::FamilyTranslation::begin_3d(
            &self.store.borrow(),
            self.id,
            delta,
        )?;
        translation.apply(&mut self.store.borrow_mut())
    }

    pub fn set_translation(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        self.validate()?;
        let mut state = self.state()?;
        let value = authoring_xy_f64(x, y)?;
        state.transform.translation.x = value.x;
        state.transform.translation.y = value.y;
        self.commit_state(state)
    }

    pub fn set_scale(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        self.validate()?;
        let mut state = self.state()?;
        let value = authoring_xy_f64(x, y)?;
        state.transform.scale.x = value.x;
        state.transform.scale.y = value.y;
        self.commit_state(state)
    }

    pub fn set_rotation(&mut self, angle: f64) -> Result<(), AuthoringError> {
        self.validate()?;
        let mut state = self.state()?;
        if state.transform.planar_rotation().is_none() {
            return Err(AuthoringError::NonFiniteObjectState);
        }
        state.transform.orientation =
            noon_core::SemanticOrientation::Planar(authoring_render_f64("rotation", angle)?);
        self.commit_state(state)
    }

    pub fn scale(&mut self, x: f64, y: f64) -> Result<(), AuthoringError> {
        self.validate()?;
        let mut state = self.state()?;
        let x = authoring_render_f64("scale.x", x)?;
        let y = authoring_render_f64("scale.y", y)?;
        let scale = SemanticVec3::new(
            state.transform.scale.x * x,
            state.transform.scale.y * y,
            state.transform.scale.z,
        );
        scale.lower_xy_f32().map_err(AuthoringError::from)?;
        state.transform.scale = scale;
        self.commit_state(state)
    }

    /// Rotate about the current semantic geometry center, as in ordinary Manim authoring.
    pub fn rotate(&mut self, angle: f64) -> Result<(), AuthoringError> {
        self.rotate_with_pivot(angle, crate::ManimRotationPivot::Center)
    }

    pub fn rotate_about_point(
        &mut self,
        angle: f64,
        point_x: f64,
        point_y: f64,
    ) -> Result<(), AuthoringError> {
        self.validate()?;
        let mut state = self.state()?;
        let ((translation_x, translation_y), rotation) = rotate_affine_about_point(
            (state.transform.translation.x, state.transform.translation.y),
            state
                .transform
                .planar_rotation()
                .ok_or(AuthoringError::NonFiniteObjectState)?,
            angle,
            (point_x, point_y),
        )?;
        state.transform.translation.x = translation_x;
        state.transform.translation.y = translation_y;
        state.transform.orientation = noon_core::SemanticOrientation::Planar(rotation);
        self.commit_state(state)
    }
}

pub(crate) fn validate_stroke_flow_state(
    state: &SemanticObjectState,
    store: &SemanticStore,
    previous: Option<&SemanticObjectState>,
) -> Result<(), AuthoringError> {
    noon_compile::validate_semantic_stroke_flow(state, store, previous).map_err(|_| {
        AuthoringError::Unsupported(crate::UnsupportedAuthoringOperation::StrokeFlowContent)
    })
}

fn line_endpoints_for_state(
    store: &SemanticStore,
    state: &SemanticObjectState,
    transform: SemanticTransform2_5D,
) -> Result<ManimLineEndpoints, AuthoringError> {
    let Some(StoredGeometry::Line { start, end }) = state.content.geometry() else {
        let query = crate::path_queries::prepare_content(store, state.content, transform)?;
        return Ok(ManimLineEndpoints {
            start: query.start()?,
            end: query.end()?,
        });
    };
    Ok(ManimLineEndpoints {
        start: transform_layout_xy(transform, f64::from(start.x), f64::from(start.y)),
        end: transform_layout_xy(transform, f64::from(end.x), f64::from(end.y)),
    })
}

pub(crate) fn semantic_transform_with_effective_affine(
    mut authored: SemanticTransform2_5D,
    effective: Transform2D,
) -> SemanticTransform2_5D {
    for (authored, effective) in [
        (&mut authored.translation.x, effective.translation.x),
        (&mut authored.translation.y, effective.translation.y),
        (&mut authored.scale.x, effective.scale.x),
        (&mut authored.scale.y, effective.scale.y),
        (&mut authored.rotation_z, effective.rotation),
    ] {
        crate::effective_capture::preserve_or_capture_f32(authored, effective);
    }
    authored
}

pub(crate) fn stage_state_changes(
    transaction: &mut SemanticMutationTransaction,
    target: SemanticNodeId,
    previous: &SemanticObjectState,
    next: &SemanticObjectState,
) {
    if previous.content != next.content {
        transaction.replace_content(target, next.content);
    }
    if previous.draw_enabled() != next.draw_enabled() {
        transaction.set_draw_enabled(target, next.draw_enabled());
    }
    if previous.transform != next.transform {
        transaction.set_object_transform(target, next.transform);
    }
    if previous.style != next.style {
        transaction.replace_style(target, next.style.clone());
    }
    if previous.sheen_direction != next.sheen_direction {
        transaction.set_sheen_direction(target, next.sheen_direction);
    }
}

pub(crate) fn state_center(
    store: &SemanticStore,
    state: &SemanticObjectState,
) -> Result<(f64, f64), AuthoringError> {
    Ok(boundary_for_content(
        store,
        state.content,
        state
            .transform
            .as_planar()
            .ok_or(AuthoringError::NonFiniteObjectState)?,
    )?
    .map(|bounds| {
        (
            (bounds.min_x + bounds.max_x) * 0.5,
            (bounds.min_y + bounds.max_y) * 0.5,
        )
    })
    .unwrap_or((state.transform.translation.x, state.transform.translation.y)))
}

pub(crate) fn scale_state_about_center(
    store: &SemanticStore,
    state: &mut SemanticObjectState,
    x: f64,
    y: f64,
    center: (f64, f64),
) -> Result<(), AuthoringError> {
    state.transform.scale.x *= authoring_render_f64("scale.x", x)?;
    state.transform.scale.y *= authoring_render_f64("scale.y", y)?;
    state
        .transform
        .scale
        .lower_xy_f32()
        .map_err(AuthoringError::from)?;
    let scaled_center = state_center(store, state)?;
    state.transform.translation.x += center.0 - scaled_center.0;
    state.transform.translation.y += center.1 - scaled_center.1;
    state
        .transform
        .translation
        .lower_xy_f32()
        .map_err(AuthoringError::from)?;
    Ok(())
}

pub(crate) fn rotate_affine_about_point(
    translation: (f64, f64),
    rotation: f64,
    angle: f64,
    pivot: (f64, f64),
) -> Result<((f64, f64), f64), AuthoringError> {
    let angle = authoring_render_f64("rotation", angle)?;
    let pivot_x = authoring_render_f64("rotation pivot.x", pivot.0)?;
    let pivot_y = authoring_render_f64("rotation pivot.y", pivot.1)?;
    let translation_x = authoring_render_f64("translation.x", translation.0)?;
    let translation_y = authoring_render_f64("translation.y", translation.1)?;
    let rotation = authoring_render_f64("rotation", rotation)?;
    let relative_x = translation_x - pivot_x;
    let relative_y = translation_y - pivot_y;
    let cosine = angle.cos();
    let sine = angle.sin();
    Ok((
        (
            authoring_render_f64(
                "rotation result translation.x",
                pivot_x + relative_x * cosine - relative_y * sine,
            )?,
            authoring_render_f64(
                "rotation result translation.y",
                pivot_y + relative_x * sine + relative_y * cosine,
            )?,
        ),
        authoring_render_f64("rotation result", rotation + angle)?,
    ))
}

/// Shared analytic Line endpoint matching for effective callback transforms.
pub fn line_match_transform(
    source_start: Vec2,
    source_end: Vec2,
    target_start: Vec2,
    target_end: Vec2,
) -> Result<Transform2D, AuthoringError> {
    let finite = |point: Vec2| point.x.is_finite() && point.y.is_finite();
    if !finite(source_start) || !finite(source_end) || !finite(target_start) || !finite(target_end)
    {
        return Err(AuthoringError::NonFiniteLineEndpoints);
    }
    let source_x = f64::from(source_end.x - source_start.x);
    let source_y = f64::from(source_end.y - source_start.y);
    let target_x = f64::from(target_end.x - target_start.x);
    let target_y = f64::from(target_end.y - target_start.y);
    let source_length = source_x.hypot(source_y);
    let target_length = target_x.hypot(target_y);
    if source_length == 0.0 || target_length == 0.0 {
        return Err(AuthoringError::DegenerateLine);
    }
    let scale = target_length / source_length;
    let rotation = target_y.atan2(target_x) - source_y.atan2(source_x);
    let (sine, cosine) = rotation.sin_cos();
    let local_x = f64::from(source_start.x) * scale;
    let local_y = f64::from(source_start.y) * scale;
    let translation_x = f64::from(target_start.x) - (local_x * cosine - local_y * sine);
    let translation_y = f64::from(target_start.y) - (local_x * sine + local_y * cosine);
    Ok(Transform2D {
        translation: Vec2::new(
            finite_f32("Line.match_points translation.x", translation_x)?,
            finite_f32("Line.match_points translation.y", translation_y)?,
        ),
        rotation: finite_f32("Line.match_points rotation", rotation)?,
        scale: {
            let scale = finite_f32("Line.match_points uniform scale", scale)?;
            Vec2::new(scale, scale)
        },
    })
}

fn finite_f32(name: &str, value: f64) -> Result<f32, AuthoringError> {
    authoring_render_f64(name, value).map(|value| value as f32)
}

pub fn authoring_render_f64(name: &str, value: f64) -> Result<f64, AuthoringError> {
    if !value.is_finite() || value.abs() > f64::from(f32::MAX) {
        return Err(AuthoringError::InvalidRenderNumber {
            name: name.to_owned(),
            value,
        });
    }
    Ok(value)
}

fn unit_opacity(name: &str, value: f64) -> Result<f64, AuthoringError> {
    let value = authoring_render_f64(name, value)?;
    if !(0.0..=1.0).contains(&value) {
        return Err(AuthoringError::InvalidOpacity {
            name: name.to_owned(),
            value,
        });
    }
    Ok(value)
}

fn opaque_color(name: &str, red: f64, green: f64, blue: f64) -> Result<Color, AuthoringError> {
    Ok(Color::rgba(
        finite_f32(&format!("{name}.red"), red)?,
        finite_f32(&format!("{name}.green"), green)?,
        finite_f32(&format!("{name}.blue"), blue)?,
        1.0,
    ))
}

pub(crate) fn solid_color_with_opacity(
    paint: Option<&SemanticPaint>,
    opacity: f64,
) -> Option<Color> {
    let SemanticPaint::Solid(color) = paint? else {
        return None;
    };
    Some(Color {
        alpha: (f64::from(color.alpha) * opacity) as f32,
        ..*color
    })
}

fn semantic_xy(x: f64, y: f64) -> Result<Vec2, AuthoringError> {
    authoring_xy_f64(x, y)?
        .lower_xy_f32()
        .map_err(AuthoringError::from)
}

pub fn authoring_xy_f64(x: f64, y: f64) -> Result<SemanticVec3, AuthoringError> {
    let value = SemanticVec3::new(x, y, 0.0);
    value.lower_xy_f32().map_err(AuthoringError::from)?;
    Ok(value)
}

fn normalized_direction(x: f64, y: f64) -> Result<(f64, f64), AuthoringError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(AuthoringError::NonFiniteDirection);
    }
    let length = x.hypot(y);
    if length == 0.0 {
        return Err(AuthoringError::ZeroDirection);
    }
    Ok((x / length, y / length))
}

fn positive_f32(name: &str, value: f64) -> Result<f32, AuthoringError> {
    let lowered = finite_f32(name, value)?;
    if lowered <= 0.0 {
        return Err(AuthoringError::NonPositiveNumber {
            name: name.to_owned(),
            value,
        });
    }
    Ok(lowered)
}
fn manim_style(color: Color) -> SemanticStyle {
    SemanticStyle {
        fill: Some(SemanticPaint::Solid(color)),
        fill_opacity: 0.0,
        stroke: Some(SemanticPaint::Solid(color)),
        stroke_opacity: 1.0,
        stroke_width: 0.04,
        background_stroke: Some(SemanticPaint::Solid(Color::BLACK)),
        background_stroke_opacity: 1.0,
        background_stroke_width: 0.0,
        stroke_width_mode: StrokeWidthMode::ScreenSpace,
        stroke_join: StrokeJoin::Miter,
        // Preserve Manim's public AUTO value; Cairo resolves its untouched default to butt.
        stroke_cap: StrokeCap::Auto,
        sketch_stroke: None,
        stroke_flow: None,
        object_opacity: 1.0,
        emission: noon_core::Emission::NONE,
    }
}

/// Derive Manim VMobject's interpolated paint profile without mutating either
/// endpoint. Discrete style metadata remains owned by the receiver; Manim only
/// interpolates its RGBA rows, stroke width, and sheen direction here.
pub(crate) fn interpolate_manim_vmobject_style(
    receiver: &SemanticStyle,
    start: &SemanticObjectState,
    end: &SemanticObjectState,
    alpha: f64,
) -> Result<(SemanticStyle, SemanticSheenDirection), AuthoringError> {
    interpolate_manim_vmobject_style_values(
        receiver,
        &start.style,
        &end.style,
        start.sheen_direction,
        end.sheen_direction,
        alpha,
    )
}

pub(crate) fn interpolate_manim_vmobject_style_values(
    receiver: &SemanticStyle,
    start: &SemanticStyle,
    end: &SemanticStyle,
    start_direction: SemanticSheenDirection,
    end_direction: SemanticSheenDirection,
    alpha: f64,
) -> Result<(SemanticStyle, SemanticSheenDirection), AuthoringError> {
    if !alpha.is_finite() {
        return Err(AuthoringError::NonFiniteObjectState);
    }

    let mut style = receiver.clone();
    style.fill = interpolate_manim_paint(start.fill.as_ref(), end.fill.as_ref(), alpha)?;
    style.fill_opacity = interpolate_manim_scalar(start.fill_opacity, end.fill_opacity, alpha)?;
    style.stroke = interpolate_manim_paint(start.stroke.as_ref(), end.stroke.as_ref(), alpha)?;
    style.stroke_opacity =
        interpolate_manim_scalar(start.stroke_opacity, end.stroke_opacity, alpha)?;
    style.stroke_width = interpolate_manim_scalar(start.stroke_width, end.stroke_width, alpha)?;
    style.background_stroke = interpolate_manim_paint(
        start.background_stroke.as_ref(),
        end.background_stroke.as_ref(),
        alpha,
    )?;
    style.background_stroke_opacity = interpolate_manim_scalar(
        start.background_stroke_opacity,
        end.background_stroke_opacity,
        alpha,
    )?;
    style.background_stroke_width = interpolate_manim_scalar(
        start.background_stroke_width,
        end.background_stroke_width,
        alpha,
    )?;

    if start_direction.dimensions != end_direction.dimensions {
        return Err(AuthoringError::Unsupported(
            crate::UnsupportedAuthoringOperation::ManimStyleInterpolation,
        ));
    }
    let direction = SemanticSheenDirection::new(
        SemanticVec3::new(
            interpolate_manim_scalar(start_direction.value.x, end_direction.value.x, alpha)?,
            interpolate_manim_scalar(start_direction.value.y, end_direction.value.y, alpha)?,
            interpolate_manim_scalar(start_direction.value.z, end_direction.value.z, alpha)?,
        ),
        start_direction.dimensions,
    );
    if !style.is_finite() || !direction.is_valid() {
        return Err(AuthoringError::NonFiniteObjectState);
    }
    Ok((style, direction))
}

pub(crate) fn interpolate_manim_color(
    start: Color,
    end: Color,
    alpha: f64,
) -> Result<Color, AuthoringError> {
    match interpolate_manim_paint(
        Some(&SemanticPaint::Solid(start)),
        Some(&SemanticPaint::Solid(end)),
        alpha,
    )? {
        Some(SemanticPaint::Solid(color)) => Ok(color),
        _ => unreachable!("solid color interpolation returns solid paint"),
    }
}

pub(crate) fn interpolate_manim_scalar(
    start: f64,
    end: f64,
    alpha: f64,
) -> Result<f64, AuthoringError> {
    let value = start * (1.0 - alpha) + end * alpha;
    value
        .is_finite()
        .then_some(value)
        .ok_or(AuthoringError::NonFiniteObjectState)
}

pub(crate) struct ManimInterpolationInput<'a> {
    pub start_state: &'a SemanticObjectState,
    pub end_state: &'a SemanticObjectState,
    pub start_points: &'a [(f64, f64)],
    pub end_points: &'a [(f64, f64)],
    pub alpha: f64,
}

pub(crate) fn prepare_manim_interpolation(
    store: &SemanticStore,
    receiver: SemanticNodeId,
    mut receiver_state: SemanticObjectState,
    input: ManimInterpolationInput<'_>,
) -> Result<crate::path_editing::PreparedPathEdits, AuthoringError> {
    let path = interpolate_manim_point_arrays(input.start_points, input.end_points, input.alpha)?;
    let (style, sheen_direction) = interpolate_manim_vmobject_style(
        &receiver_state.style,
        input.start_state,
        input.end_state,
        input.alpha,
    )?;
    receiver_state.style = style;
    receiver_state.sheen_direction = sheen_direction;
    crate::path_editing::PreparedPathEdits::prepare(store, [(receiver, receiver_state, path)])
}

pub(crate) fn interpolate_manim_point_arrays(
    start: &[(f64, f64)],
    end: &[(f64, f64)],
    alpha: f64,
) -> Result<VectorPath, AuthoringError> {
    if !alpha.is_finite() {
        return Err(AuthoringError::NonFiniteObjectState);
    }
    if start.len() != end.len() {
        return Err(AuthoringError::ManimPointArrayLengthMismatch {
            start: start.len(),
            end: end.len(),
        });
    }
    let points = start
        .iter()
        .zip(end)
        .map(|(&(start_x, start_y), &(end_x, end_y))| {
            let x = interpolate_manim_scalar(start_x, end_x, alpha)?;
            let y = interpolate_manim_scalar(start_y, end_y, alpha)?;
            (x.is_finite() && y.is_finite() && (x as f32).is_finite() && (y as f32).is_finite())
                .then_some((x, y))
                .ok_or(AuthoringError::NonFiniteGeometry)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(VectorPath::from_manim_points_f64(points))
}

fn interpolate_manim_paint(
    start: Option<&SemanticPaint>,
    end: Option<&SemanticPaint>,
    alpha: f64,
) -> Result<Option<SemanticPaint>, AuthoringError> {
    if alpha == 0.0 {
        return Ok(start.cloned());
    }
    if alpha == 1.0 {
        return Ok(end.cloned());
    }
    if matches!(
        start,
        Some(
            SemanticPaint::LinearGradient(_)
                | SemanticPaint::RadialGradient(_)
                | SemanticPaint::Noise(_)
                | SemanticPaint::Hatch(_)
                | SemanticPaint::Image(_)
        )
    ) || matches!(
        end,
        Some(
            SemanticPaint::LinearGradient(_)
                | SemanticPaint::RadialGradient(_)
                | SemanticPaint::Noise(_)
                | SemanticPaint::Hatch(_)
                | SemanticPaint::Image(_)
        )
    ) {
        return noon_core::PaintTransition::new(start.cloned(), 1.0, end.cloned(), 1.0)?
            .sample(alpha)
            .map(|(paint, _)| paint)
            .map_err(Into::into);
    }
    match (start, end) {
        (None, None) => Ok(None),
        (Some(SemanticPaint::Solid(start)), Some(SemanticPaint::Solid(end))) => {
            let component = |start: f32, end: f32| {
                interpolate_manim_scalar(f64::from(start), f64::from(end), alpha)
                    .map(|value| value as f32)
            };
            let color = Color {
                red: component(start.red, end.red)?,
                green: component(start.green, end.green)?,
                blue: component(start.blue, end.blue)?,
                alpha: component(start.alpha, end.alpha)?,
            };
            Ok(Some(SemanticPaint::Solid(color)))
        }
        _ => Err(AuthoringError::Unsupported(
            crate::UnsupportedAuthoringOperation::ManimStyleInterpolation,
        )),
    }
}

fn color_tuple(color: Color) -> (f64, f64, f64, f64) {
    (
        color.red as f64,
        color.green as f64,
        color.blue as f64,
        color.alpha as f64,
    )
}

pub(crate) fn import_geometry(
    store: &mut SemanticStore,
    geometry: GeometryRef,
) -> Result<StoredGeometry, AuthoringError> {
    if !geometry.is_finite() {
        return Err(AuthoringError::NonFiniteGeometry);
    }
    match geometry {
        GeometryRef::Circle { radius } => Ok(StoredGeometry::Circle { radius }),
        GeometryRef::Rectangle { size } => Ok(StoredGeometry::Rectangle { size }),
        GeometryRef::Line { start, end } => Ok(StoredGeometry::Line { start, end }),
        GeometryRef::VectorPath(path) => {
            Ok(StoredGeometry::Resource(store.insert_geometry_path(path)?))
        }
        GeometryRef::MeshMorph(_) | GeometryRef::External(_) => Err(AuthoringError::Unsupported(
            crate::UnsupportedAuthoringOperation::ExternalGeometry,
        )),
    }
}

#[cfg(test)]
mod publication_atomicity_tests;
#[cfg(test)]
mod tests;

pub(crate) fn validate_content(
    store: &SemanticStore,
    content: SemanticObjectContent,
) -> Result<(), AuthoringError> {
    match content {
        SemanticObjectContent::Geometry(content) => {
            if let StoredGeometry::Resource(handle) = content {
                store
                    .geometry_resources()
                    .get(handle)
                    .ok_or(AuthoringError::MissingGeometryResource(handle))?;
            }
        }
        SemanticObjectContent::Image(image) => {
            let handle = image.resource();
            store
                .raster_image_resources()
                .get(handle)
                .ok_or(AuthoringError::MissingImageResource(handle))?;
        }
        SemanticObjectContent::Text(handle) => {
            store
                .text_resources()
                .get(handle)
                .ok_or(AuthoringError::MissingTextResource(handle))?;
        }
    }
    Ok(())
}
