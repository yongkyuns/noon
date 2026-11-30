//! Retained effective frame rows, observations and sparse frame changes.
use std::sync::Arc;

use noon_core::{
    FamilyAnimationState, GeometryRef, ObjectContentRef, ObjectId, Style, TextResourceHandle,
    Transform2D, Vec2,
};

use crate::release_render_transform;

#[derive(Clone, Debug, PartialEq)]
pub struct FrameObjectState {
    /// Effective continuous fill from the same publication as the compact style.
    pub fill_paint: Option<Arc<noon_core::SemanticPaint>>,
    /// Effective root drawing eligibility, independent from paint and presence.
    pub draw_enabled: bool,
    /// Ordered effective leaf bindings from the same coherent frame publication.
    pub effects: Option<Arc<noon_compile::CompiledEffectStack>>,
    pub z_index: f64,
    pub id: ObjectId,
    pub content: ObjectContentRef,
    pub text_bounds: Option<noon_core::Rect>,
    pub transform: Transform2D,
    /// Effective 3D pose and optional camera projection from the same runtime epoch.
    pub spatial: Option<Box<noon_compile::CompiledSpatialState>>,
    pub style: Style,
    pub appearance: f32,
}

impl FrameObjectState {
    pub fn world_transform(&self) -> Option<noon_core::SemanticWorldTransform3D> {
        self.spatial
            .as_deref()
            .filter(|spatial| {
                spatial.composition_domain
                    != noon_core::SemanticSpatialCompositionDomain::FixedFrame
            })
            .map(|spatial| spatial.world)
    }

    pub fn camera_projection(&self) -> Option<noon_core::SemanticProjection3D> {
        self.spatial
            .as_deref()
            .and_then(|spatial| spatial.camera_projection)
    }

    /// Effective unwrapped camera profile and clipping planes, if this row is a
    /// profiled camera. The tuple comes from the same spatial epoch as its pose.
    pub fn camera_profile(&self) -> Option<(noon_core::ManimCamera3DProfile, f64, f64)> {
        let spatial = self.spatial.as_deref()?;
        let profile = spatial.camera_profile?;
        let projection = spatial.camera_projection?;
        let (near, far) = match projection {
            noon_core::SemanticProjection3D::Perspective { near, far, .. }
            | noon_core::SemanticProjection3D::Orthographic { near, far, .. } => (near, far),
        };
        Some((profile, near, far))
    }

    pub fn geometry(&self) -> Option<&GeometryRef> {
        if self
            .spatial
            .as_deref()
            .is_some_and(|spatial| !is_fixed_frame_planar(spatial))
        {
            return None;
        }
        self.content.geometry()
    }

    pub fn text(&self) -> Option<TextResourceHandle> {
        // Spatial world/fixed-orientation content belongs to the spatial
        // renderer. FixedFrame text stays on the ordinary retained 2D lane.
        if let Some(spatial) = self.spatial.as_deref() {
            if !is_fixed_frame_planar(spatial) {
                return None;
            }
        }
        self.content.text()
    }
}

#[cfg(test)]
mod spatial_render_routing_tests {
    use super::*;
    use noon_compile::{CompiledSpatialDrawKind, CompiledSpatialState};
    use noon_core::{SemanticSpatialCompositionDomain as Domain, SemanticSpatialMaterial};

    fn row(domain: Domain, draw_kind: CompiledSpatialDrawKind) -> FrameObjectState {
        FrameObjectState {
            fill_paint: None,
            draw_enabled: true,
            effects: None,
            z_index: 0.0,
            id: ObjectId::new(1),
            content: GeometryRef::circle(1.0).into(),
            text_bounds: None,
            transform: Transform2D::IDENTITY,
            spatial: Some(Box::new(CompiledSpatialState {
                world: noon_core::SemanticWorldTransform3D::IDENTITY,
                camera_projection: None,
                camera_profile: None,
                camera_motions: None,
                material: SemanticSpatialMaterial::Unlit,
                point_light: false,
                composition_domain: domain,
                draw_kind,
                spatial_anchor_family: None,
                fixed_orientation_center: None,
                cairo_path_appearance: None,
            })),
            style: Style::default(),
            appearance: 1.0,
        }
    }

    #[test]
    fn only_fixed_frame_planar_spatial_rows_enter_the_ordinary_geometry_lane() {
        let geometry = GeometryRef::circle(1.0);
        let fixed = row(Domain::FixedFrame, CompiledSpatialDrawKind::Planar);
        assert_eq!(fixed.geometry(), Some(&geometry));
        assert_eq!(fixed.world_transform(), None);

        let fixed_frame = FrameState {
            time: 0.0,
            objects: vec![fixed],
            presences: vec![true],
            reveals: vec![1.0],
            morphs: vec![0.0],
            render_geometries: vec![None],
            render_transforms: vec![None],
            family_animations: vec![None],
            family_animation_plan_indices: vec![None],
        };
        assert_eq!(fixed_frame.render_geometry(0), Some(&geometry));

        let world = row(Domain::World, CompiledSpatialDrawKind::Planar);
        assert_eq!(world.geometry(), None);
        assert!(world.world_transform().is_some());
        let mesh = row(Domain::World, CompiledSpatialDrawKind::Mesh);
        assert_eq!(mesh.geometry(), None);
        assert!(mesh.world_transform().is_some());
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameState {
    pub time: f64,
    pub objects: Vec<FrameObjectState>,
    pub presences: Vec<bool>,
    pub reveals: Vec<f32>,
    pub morphs: Vec<f32>,
    pub render_geometries: Vec<Option<Arc<GeometryRef>>>,
    /// Derived geometry coordinate frame; absent means semantic object transform.
    pub render_transforms: Vec<Option<Transform2D>>,
    pub family_animations: Vec<Option<FamilyAnimationState>>,
    pub family_animation_plan_indices: Vec<Option<u32>>,
}

impl FrameState {
    pub fn is_present(&self, object_index: usize) -> bool {
        self.presences[object_index]
    }

    /// Renderer eligibility leaves semantic/runtime presence and bounds intact.
    pub fn is_drawable(&self, object_index: usize) -> bool {
        self.is_present(object_index)
            && self.objects[object_index].draw_enabled
            && !matches!(
                self.render_geometries[object_index].as_deref(),
                Some(GeometryRef::MeshMorph(pair)) if pair.is_surface_reveal() && self.morph(object_index) == 0.0
            )
    }

    pub fn appearance(&self, object_index: usize) -> f32 {
        self.objects[object_index].appearance
    }

    pub fn reveal(&self, object_index: usize) -> f32 {
        self.reveals[object_index]
    }

    pub fn morph(&self, object_index: usize) -> f32 {
        self.morphs[object_index]
    }

    pub fn render_transform(&self, object_index: usize) -> Transform2D {
        self.render_transforms[object_index].unwrap_or(self.objects[object_index].transform)
    }

    pub(crate) fn release_render_transform(&mut self, object_index: usize) -> bool {
        release_render_transform(
            &mut self.render_geometries[object_index],
            &mut self.render_transforms[object_index],
            self.objects[object_index].transform,
        )
    }

    pub fn render_geometry(&self, object_index: usize) -> Option<&GeometryRef> {
        if self.objects[object_index]
            .spatial
            .as_deref()
            .is_some_and(|spatial| !is_fixed_frame_planar(spatial))
        {
            return None;
        }
        self.render_geometries[object_index]
            .as_deref()
            .or_else(|| self.objects[object_index].geometry())
    }

    pub fn text(&self, object_index: usize) -> Option<TextResourceHandle> {
        self.objects[object_index].text()
    }
}

fn is_fixed_frame_planar(spatial: &noon_compile::CompiledSpatialState) -> bool {
    matches!(
        spatial.draw_kind,
        noon_compile::CompiledSpatialDrawKind::Planar
    ) && matches!(
        spatial.composition_domain,
        noon_core::SemanticSpatialCompositionDomain::FixedFrame
    ) && spatial.camera_projection.is_none()
        && !spatial.point_light
}

/// Copyable effective properties exposed to required host callbacks without
/// copying immutable geometry or text payloads out of the retained frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectiveObjectProperties {
    pub z_index: f64,
    pub transform: Transform2D,
    pub style: Style,
    pub appearance: f32,
    pub presence: bool,
    pub reveal: f32,
    pub morph: f32,
    /// Geometry layout without stroke/filter expansion. Visibility and picking
    /// retain their separate conservative spatial-index bounds.
    pub bounds: Option<noon_core::Rect>,
    pub(super) bounds_basis: Option<EffectiveBoundsBasis>,
}

impl EffectiveObjectProperties {
    pub(super) fn from_frame(
        frame: &FrameState,
        object_index: usize,
        bounds: Option<noon_core::Rect>,
    ) -> Self {
        Self {
            z_index: frame.objects[object_index].z_index,
            transform: frame.objects[object_index].transform,
            style: frame.objects[object_index].style,
            appearance: frame.objects[object_index].appearance,
            presence: frame.presences[object_index],
            reveal: frame.reveals[object_index],
            morph: frame.morphs[object_index],
            bounds,
            bounds_basis: EffectiveBoundsBasis::from_frame(frame, object_index),
        }
    }

    pub fn set_transform(&mut self, transform: Transform2D) {
        let previous = self.transform;
        self.transform = transform;
        if self.bounds_basis.is_some() {
            self.refresh_bounds();
        } else if previous.rotation == transform.rotation && previous.scale == transform.scale {
            let delta = transform.translation - previous.translation;
            self.bounds = self
                .bounds
                .map(|bounds| noon_core::Rect::new(bounds.min + delta, bounds.max + delta));
        } else {
            self.bounds = None;
        }
    }

    /// Set a callback-prepared transform and its authoritative projected bounds
    /// together. This is used when Rust has already resolved geometry from the
    /// exact sparse callback overlay and must preserve that result for immediate
    /// reads in the same callback phase.
    pub fn set_transform_and_bounds(
        &mut self,
        transform: Transform2D,
        bounds: Option<noon_core::Rect>,
    ) {
        self.transform = transform;
        self.bounds = bounds;
        self.bounds_basis = None;
    }

    pub fn set_style(&mut self, style: Style) {
        self.style = style;
    }

    fn refresh_bounds(&mut self) {
        self.bounds = self
            .bounds_basis
            .and_then(|basis| basis.world_bounds(self.transform));
    }
}

#[cfg(test)]
mod effective_object_properties_tests {
    use noon_core::Rect;

    use super::*;

    fn cached_path_properties() -> EffectiveObjectProperties {
        EffectiveObjectProperties {
            z_index: 0.0,
            transform: Transform2D::IDENTITY,
            style: Style::default(),
            appearance: 1.0,
            presence: true,
            reveal: 1.0,
            morph: 0.0,
            bounds: Some(Rect::new(Vec2::new(-1.0, -2.0), Vec2::new(3.0, 4.0))),
            bounds_basis: None,
        }
    }

    #[test]
    fn cached_path_bounds_follow_translation_and_survive_opacity_only_style() {
        let mut properties = cached_path_properties();
        properties.set_transform(Transform2D {
            translation: Vec2::new(5.0, -1.0),
            ..Transform2D::IDENTITY
        });
        assert_eq!(
            properties.bounds,
            Some(Rect::new(Vec2::new(4.0, -3.0), Vec2::new(8.0, 3.0)))
        );

        properties.set_style(Style {
            opacity: 0.25,
            ..properties.style
        });
        assert_eq!(
            properties.bounds,
            Some(Rect::new(Vec2::new(4.0, -3.0), Vec2::new(8.0, 3.0)))
        );
    }

    #[test]
    fn cached_path_layout_bounds_ignore_style_but_reject_unknown_affine_changes() {
        let mut properties = cached_path_properties();
        properties.set_transform(Transform2D {
            rotation: 0.25,
            ..Transform2D::IDENTITY
        });
        assert_eq!(properties.bounds, None);

        let mut properties = cached_path_properties();
        let layout = properties.bounds;
        properties.set_style(Style {
            stroke_width: properties.style.stroke_width + 1.0,
            ..properties.style
        });
        assert_eq!(properties.bounds, layout);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum EffectiveBoundsBasis {
    Circle(f32),
    Rect(noon_core::Rect),
}

impl EffectiveBoundsBasis {
    pub(super) fn from_frame(frame: &FrameState, object_index: usize) -> Option<Self> {
        let object = &frame.objects[object_index];
        Self::from_content(
            frame.render_geometry(object_index),
            object
                .text_bounds
                .or_else(|| object.content.image().map(|image| image.local_bounds())),
        )
    }

    pub(super) fn from_content(
        geometry: Option<&GeometryRef>,
        text_bounds: Option<noon_core::Rect>,
    ) -> Option<Self> {
        match geometry {
            Some(GeometryRef::Circle { radius }) => Some(Self::Circle(*radius)),
            Some(GeometryRef::Rectangle { size }) => {
                let half = *size * 0.5;
                Some(Self::Rect(noon_core::Rect::new(-half, half)))
            }
            Some(GeometryRef::Line { start, end }) => {
                noon_core::Rect::from_points([*start, *end]).map(Self::Rect)
            }
            Some(
                GeometryRef::VectorPath(_) | GeometryRef::External(_) | GeometryRef::MeshMorph(_),
            ) => None,
            None => text_bounds.map(Self::Rect),
        }
    }

    pub(super) fn world_bounds(self, transform: Transform2D) -> Option<noon_core::Rect> {
        let bounds = match self {
            Self::Circle(radius) => GeometryRef::circle(radius).world_bounds(transform)?,
            Self::Rect(local) => {
                let corners = [
                    local.min,
                    Vec2::new(local.min.x, local.max.y),
                    Vec2::new(local.max.x, local.min.y),
                    local.max,
                ];
                noon_core::Rect::from_points(corners.map(|point| transform.transform_point(point)))?
            }
        };
        (bounds.min.x.is_finite()
            && bounds.min.y.is_finite()
            && bounds.max.x.is_finite()
            && bounds.max.y.is_finite())
        .then_some(bounds)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameRowState {
    pub(super) fill_paint: Option<Arc<noon_core::SemanticPaint>>,
    pub(super) effects: Option<Arc<noon_compile::CompiledEffectStack>>,
    pub(super) z_index: f64,
    pub(super) transform: Transform2D,
    pub(super) spatial: Option<noon_compile::CompiledSpatialState>,
    pub(super) style: Style,
    pub(super) appearance: f32,
    pub(super) presence: bool,
    pub(super) reveal: f32,
    pub(super) morph: f32,
    pub(super) content_override: Option<ObjectContentRef>,
    pub(super) render_geometry: Option<Arc<GeometryRef>>,
    pub(super) render_transform: Option<Transform2D>,
}

impl FrameRowState {
    pub(crate) fn from_frame(frame: &FrameState, object_index: usize) -> Self {
        Self {
            effects: frame.objects[object_index].effects.clone(),
            fill_paint: frame.objects[object_index].fill_paint.clone(),
            z_index: frame.objects[object_index].z_index,
            transform: frame.objects[object_index].transform,
            spatial: frame.objects[object_index].spatial.as_deref().cloned(),
            style: frame.objects[object_index].style,
            appearance: frame.objects[object_index].appearance,
            presence: frame.presences[object_index],
            reveal: frame.reveals[object_index],
            morph: frame.morphs[object_index],
            content_override: None,
            render_geometry: frame.render_geometries[object_index].clone(),
            render_transform: frame.render_transforms[object_index],
        }
    }

    pub(super) fn write_to_frame(self, frame: &mut FrameState, object_index: usize) {
        let object = &mut frame.objects[object_index];
        object.fill_paint = self.fill_paint;
        object.effects = self.effects;
        object.z_index = self.z_index;
        object.transform = self.transform;
        match (&mut object.spatial, self.spatial) {
            (Some(target), Some(value)) => **target = value,
            (target, value) => *target = value.map(Box::new),
        }
        object.style = self.style;
        object.appearance = self.appearance;
        if let Some(content) = self.content_override {
            object.content = content;
        }
        frame.presences[object_index] = self.presence;
        frame.reveals[object_index] = self.reveal;
        frame.morphs[object_index] = self.morph;
        frame.render_geometries[object_index] = self.render_geometry;
        frame.render_transforms[object_index] = self.render_transform;
    }

    pub(crate) fn differs_from_frame(&self, frame: &FrameState, object_index: usize) -> bool {
        let object = &frame.objects[object_index];
        self.fill_paint != object.fill_paint
            || self.effects != object.effects
            || self.z_index != object.z_index
            || self.transform != object.transform
            || self.spatial.as_ref() != object.spatial.as_deref()
            || self.style != object.style
            || self.appearance != object.appearance
            || self.presence != frame.presences[object_index]
            || self.reveal != frame.reveals[object_index]
            || self.morph != frame.morphs[object_index]
            || self
                .content_override
                .as_ref()
                .is_some_and(|content| content != &object.content)
            || self.render_geometry != frame.render_geometries[object_index]
            || self.render_transform != frame.render_transforms[object_index]
    }

    pub(super) fn properties(
        &self,
        bounds: Option<noon_core::Rect>,
        bounds_basis: Option<EffectiveBoundsBasis>,
    ) -> EffectiveObjectProperties {
        EffectiveObjectProperties {
            z_index: self.z_index,
            transform: self.transform,
            style: self.style,
            appearance: self.appearance,
            presence: self.presence,
            reveal: self.reveal,
            morph: self.morph,
            bounds,
            bounds_basis,
        }
    }

    pub(super) fn spatially_differs_from_frame(
        &self,
        frame: &FrameState,
        object_index: usize,
    ) -> bool {
        let object = &frame.objects[object_index];
        self.transform != object.transform
            || self.spatial.as_ref() != object.spatial.as_deref()
            || self.style.stroke != object.style.stroke
            || self.style.stroke_width != object.style.stroke_width
            || self.content_override.is_some()
            || self.render_geometry != frame.render_geometries[object_index]
            || self.render_transform != frame.render_transforms[object_index]
    }

    pub(super) fn as_mut<'a>(&'a mut self, base_content: &'a ObjectContentRef) -> FrameRowMut<'a> {
        FrameRowMut {
            fill_paint: &mut self.fill_paint,
            effects: &mut self.effects,
            content: FrameContentMut::Staged {
                base: base_content,
                content_override: &mut self.content_override,
            },
            z_index: &mut self.z_index,
            transform: &mut self.transform,
            spatial: FrameSpatialMut::Inline(&mut self.spatial),
            style: &mut self.style,
            appearance: &mut self.appearance,
            presence: &mut self.presence,
            reveal: &mut self.reveal,
            morph: &mut self.morph,
            render_geometry: &mut self.render_geometry,
            render_transform: &mut self.render_transform,
        }
    }
}

pub(super) enum FrameContentMut<'a> {
    Direct(&'a mut ObjectContentRef),
    Staged {
        base: &'a ObjectContentRef,
        content_override: &'a mut Option<ObjectContentRef>,
    },
}

impl FrameContentMut<'_> {
    pub(super) fn geometry_mut(&mut self) -> Option<&mut GeometryRef> {
        let content: &mut ObjectContentRef = match self {
            Self::Direct(content) => content,
            Self::Staged {
                base,
                content_override,
            } => (*content_override).get_or_insert_with(|| (**base).clone()),
        };
        let ObjectContentRef::Geometry(geometry) = content else {
            return None;
        };
        Some(geometry)
    }
}

pub(super) struct FrameRowMut<'a> {
    pub(super) fill_paint: &'a mut Option<Arc<noon_core::SemanticPaint>>,
    pub(super) effects: &'a mut Option<Arc<noon_compile::CompiledEffectStack>>,
    pub(super) z_index: &'a mut f64,
    pub(super) content: FrameContentMut<'a>,
    pub(super) transform: &'a mut Transform2D,
    pub(super) spatial: FrameSpatialMut<'a>,
    pub(super) style: &'a mut Style,
    pub(super) appearance: &'a mut f32,
    pub(super) presence: &'a mut bool,
    pub(super) reveal: &'a mut f32,
    pub(super) morph: &'a mut f32,
    pub(super) render_geometry: &'a mut Option<Arc<GeometryRef>>,
    pub(super) render_transform: &'a mut Option<Transform2D>,
}

pub(super) fn frame_row_mut(frame: &mut FrameState, object_index: usize) -> FrameRowMut<'_> {
    let object = &mut frame.objects[object_index];
    FrameRowMut {
        fill_paint: &mut object.fill_paint,
        effects: &mut object.effects,
        content: FrameContentMut::Direct(&mut object.content),
        z_index: &mut object.z_index,
        transform: &mut object.transform,
        spatial: FrameSpatialMut::Retained(&mut object.spatial),
        style: &mut object.style,
        appearance: &mut object.appearance,
        presence: &mut frame.presences[object_index],
        reveal: &mut frame.reveals[object_index],
        morph: &mut frame.morphs[object_index],
        render_geometry: &mut frame.render_geometries[object_index],
        render_transform: &mut frame.render_transforms[object_index],
    }
}

/// Borrow either retained spatial storage or a transaction-local value without
/// allocating/copying a Box for every animated row on every frame.
pub(super) enum FrameSpatialMut<'a> {
    Retained(&'a mut Option<Box<noon_compile::CompiledSpatialState>>),
    Inline(&'a mut Option<noon_compile::CompiledSpatialState>),
}

impl FrameSpatialMut<'_> {
    pub(super) fn as_ref(&self) -> Option<&noon_compile::CompiledSpatialState> {
        match self {
            Self::Retained(value) => value.as_deref(),
            Self::Inline(value) => value.as_ref(),
        }
    }

    pub(super) fn as_mut(&mut self) -> Option<&mut noon_compile::CompiledSpatialState> {
        match self {
            Self::Retained(value) => value.as_deref_mut(),
            Self::Inline(value) => value.as_mut(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameChanges {
    pub(super) all: bool,
    pub(super) presentation_redraw: bool,
    pub(super) object_indices: Vec<usize>,
    pub(super) added_indices: Vec<usize>,
    pub(super) removed_indices: Vec<usize>,
    pub(super) painter_order_range: Option<std::ops::Range<usize>>,
}

impl FrameChanges {
    pub fn all() -> Self {
        Self {
            all: true,
            presentation_redraw: false,
            object_indices: Vec::new(),
            added_indices: Vec::new(),
            removed_indices: Vec::new(),
            painter_order_range: None,
        }
    }

    /// Request one renderer/presentation redraw without claiming any stable frame
    /// object, structure, painter order, or spatial state changed.
    ///
    /// This is intended for removing or replacing identity-free transient
    /// presentation occurrences after their stable anchor state is already resident.
    pub fn presentation_redraw() -> Self {
        Self {
            all: false,
            presentation_redraw: true,
            object_indices: Vec::new(),
            added_indices: Vec::new(),
            removed_indices: Vec::new(),
            painter_order_range: None,
        }
    }

    pub fn objects(mut object_indices: Vec<usize>) -> Self {
        sort_dedup(&mut object_indices);
        Self {
            all: false,
            presentation_redraw: false,
            object_indices,
            added_indices: Vec::new(),
            removed_indices: Vec::new(),
            painter_order_range: None,
        }
    }

    pub fn structural(mut added_indices: Vec<usize>, mut removed_indices: Vec<usize>) -> Self {
        sort_dedup(&mut added_indices);
        sort_dedup(&mut removed_indices);
        let mut object_indices = added_indices.clone();
        object_indices.extend_from_slice(&removed_indices);
        sort_dedup(&mut object_indices);
        Self {
            all: false,
            presentation_redraw: false,
            object_indices,
            added_indices,
            removed_indices,
            painter_order_range: None,
        }
    }

    pub fn painter_order(range: std::ops::Range<usize>) -> Self {
        let mut changes = Self::default();
        changes.insert_painter_order_range(range);
        changes
    }

    /// Attach a locally bounded painter-order update to an existing object or
    /// structural change set.
    pub fn with_painter_order(mut self, range: std::ops::Range<usize>) -> Self {
        self.insert_painter_order_range(range);
        self
    }

    /// Preserve dirty coverage across accepted publications until presentation.
    /// Indices must belong to the same stable frame; a full snapshot replaces
    /// that domain and dominates all earlier partial changes.
    pub fn accumulate(&mut self, mut next: Self) {
        if self.all || next.is_empty() {
            return;
        }
        if next.all || self.is_empty() {
            *self = next;
            return;
        }
        self.presentation_redraw |= next.presentation_redraw;
        for (current, incoming) in [
            (&mut self.object_indices, &mut next.object_indices),
            (&mut self.added_indices, &mut next.added_indices),
            (&mut self.removed_indices, &mut next.removed_indices),
        ] {
            current.append(incoming);
            sort_dedup(current);
        }
        if let Some(range) = next.painter_order_range {
            self.insert_painter_order_range(range);
        }
    }

    pub fn with_structure(
        mut object_indices: Vec<usize>,
        mut added_indices: Vec<usize>,
        mut removed_indices: Vec<usize>,
    ) -> Self {
        sort_dedup(&mut added_indices);
        sort_dedup(&mut removed_indices);
        object_indices.extend_from_slice(&added_indices);
        object_indices.extend_from_slice(&removed_indices);
        sort_dedup(&mut object_indices);
        Self {
            all: false,
            presentation_redraw: false,
            object_indices,
            added_indices,
            removed_indices,
            painter_order_range: None,
        }
    }

    pub(crate) fn contains_object(&self, object_index: usize) -> bool {
        self.all || self.object_indices.binary_search(&object_index).is_ok()
    }

    pub(crate) fn remove_unchanged_object(&mut self, object_index: usize) {
        if self.all
            || self.added_indices.binary_search(&object_index).is_ok()
            || self.removed_indices.binary_search(&object_index).is_ok()
        {
            return;
        }
        if let Ok(position) = self.object_indices.binary_search(&object_index) {
            self.object_indices.remove(position);
        }
    }

    pub const fn is_all(&self) -> bool {
        self.all
    }

    pub const fn requires_presentation_redraw(&self) -> bool {
        self.presentation_redraw
    }

    /// Whether this change set carries any stable retained-frame dirtiness.
    ///
    /// Presentation-only redraw requests deliberately do not count: they wake one
    /// draw without claiming that resident frame, structure, or painter state changed.
    pub const fn has_stable_changes(&self) -> bool {
        self.all
            || !self.object_indices.is_empty()
            || !self.added_indices.is_empty()
            || !self.removed_indices.is_empty()
            || self.painter_order_range.is_some()
    }

    pub fn object_indices(&self) -> &[usize] {
        &self.object_indices
    }

    pub fn added_indices(&self) -> &[usize] {
        &self.added_indices
    }

    pub fn removed_indices(&self) -> &[usize] {
        &self.removed_indices
    }

    pub const fn is_structural(&self) -> bool {
        !self.added_indices.is_empty() || !self.removed_indices.is_empty()
    }

    pub const fn has_painter_order_change(&self) -> bool {
        self.painter_order_range.is_some()
    }

    pub const fn is_empty(&self) -> bool {
        !self.presentation_redraw && !self.has_stable_changes()
    }

    pub fn painter_order_range(&self) -> Option<std::ops::Range<usize>> {
        self.painter_order_range.clone()
    }

    pub(super) fn invalidate_all(&mut self) {
        self.all = true;
        self.presentation_redraw = false;
        self.object_indices.clear();
        self.added_indices.clear();
        self.removed_indices.clear();
        self.painter_order_range = None;
    }

    pub(crate) fn insert(&mut self, object_index: usize) {
        insert_sorted_unique(&mut self.object_indices, object_index);
    }

    pub(super) fn insert_added(&mut self, object_index: usize) {
        if self.all {
            return;
        }
        insert_sorted_unique(&mut self.object_indices, object_index);
        insert_sorted_unique(&mut self.added_indices, object_index);
    }

    pub(super) fn insert_removed(&mut self, object_index: usize) {
        if self.all {
            return;
        }
        insert_sorted_unique(&mut self.object_indices, object_index);
        insert_sorted_unique(&mut self.removed_indices, object_index);
    }

    pub(super) fn insert_painter_order_range(&mut self, range: std::ops::Range<usize>) {
        if self.all || range.is_empty() {
            return;
        }
        self.painter_order_range = Some(match self.painter_order_range.take() {
            Some(existing) => existing.start.min(range.start)..existing.end.max(range.end),
            None => range,
        });
    }
}

#[cfg(test)]
mod frame_changes_tests {
    use super::FrameChanges;

    #[test]
    fn unpresented_publications_keep_sparse_structural_and_painter_dirtiness() {
        let mut pending = FrameChanges::objects(vec![2]).with_painter_order(1..3);
        pending.accumulate(FrameChanges::structural(vec![4], vec![2]).with_painter_order(3..5));
        pending.accumulate(FrameChanges::objects(vec![1, 4]));
        pending.accumulate(FrameChanges::presentation_redraw());
        assert_eq!(pending.object_indices(), &[1, 2, 4]);
        assert_eq!(pending.added_indices(), &[4]);
        assert_eq!(pending.removed_indices(), &[2]);
        assert_eq!(pending.painter_order_range(), Some(1..5));
        assert!(pending.requires_presentation_redraw());
        pending.accumulate(FrameChanges::default());
        assert_eq!(pending.object_indices(), &[1, 2, 4]);
        pending.accumulate(FrameChanges::structural(vec![2], vec![4]));
        assert_eq!(pending.added_indices(), &[2, 4]);
        assert_eq!(pending.removed_indices(), &[2, 4]);
    }

    #[test]
    fn unpresented_full_snapshot_dominates_partial_changes_in_either_order() {
        for (mut pending, next) in [
            (FrameChanges::all(), FrameChanges::objects(vec![1])),
            (FrameChanges::objects(vec![1]), FrameChanges::all()),
        ] {
            pending.accumulate(next);
            assert!(pending.is_all());
            assert!(pending.object_indices().is_empty());
        }
    }

    #[test]
    fn presentation_redraw_is_non_full_non_structural_and_has_no_stable_rows() {
        let changes = FrameChanges::presentation_redraw();

        assert!(!changes.is_all());
        assert!(!changes.is_structural());
        assert!(!changes.has_painter_order_change());
        assert!(changes.requires_presentation_redraw());
        assert!(!changes.has_stable_changes());
        assert!(!changes.is_empty());
        assert!(changes.object_indices().is_empty());
        assert!(changes.added_indices().is_empty());
        assert!(changes.removed_indices().is_empty());
    }

    #[test]
    fn presentation_redraw_keeps_later_stable_dirtiness_visible() {
        let mut changes = FrameChanges::presentation_redraw();
        changes.insert(7);
        changes.insert_painter_order_range(2..4);

        assert!(changes.requires_presentation_redraw());
        assert!(changes.has_stable_changes());
        assert!(!changes.is_empty());
        assert_eq!(changes.object_indices(), &[7]);
        assert_eq!(changes.painter_order_range(), Some(2..4));
    }

    #[test]
    fn full_invalidation_supersedes_presentation_redraw() {
        let mut changes = FrameChanges::presentation_redraw();
        changes.invalidate_all();

        assert!(changes.is_all());
        assert!(changes.has_stable_changes());
        assert!(!changes.requires_presentation_redraw());
    }
}

fn sort_dedup(values: &mut Vec<usize>) {
    values.sort_unstable();
    values.dedup();
}

fn insert_sorted_unique(values: &mut Vec<usize>, value: usize) {
    match values.binary_search(&value) {
        Ok(_) => {}
        Err(position) => values.insert(position, value),
    }
}
