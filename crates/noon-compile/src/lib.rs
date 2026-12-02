//! Compiler from Noon's semantic scene to specialized execution data.

#![forbid(unsafe_code)]

pub mod order_index;
use order_index::{move_order_row, reposition_order_row};

mod audio;
pub use audio::CompiledAudioClip;
mod compaction;
mod composed_dependencies;
pub use composed_dependencies::{
    unsupported_prefix_input, validate_composed_sources, CompiledComposedSourceError,
    CompiledComposedSourceErrorKind, ComposedDependencies, ComposedDependencyChanges,
    ComposedSourceGraphView, ComposedValidationStats, PrefixAdmission, PrefixAdmissionChanges,
    PrefixAdmissionView,
};
mod effect_attachment;
pub use effect_attachment::{CompiledEffectStack, CompiledEffectStackError};
mod execution_patch;
mod graph_dependencies;
pub use compaction::{CompiledSceneCompactionError, CompiledSceneCompactionStats};
mod replay_revision;
mod spatial_composition;
pub use replay_revision::CompiledReplayRevision;
pub use spatial_composition::{
    CompiledCairoPathAppearance, CompiledLocalBounds2D64, CompiledWorldBounds3D64,
};
mod semantic_lowering;
use spatial_composition::{CairoPathPointResourceCache, CompiledSpatialAnchorGroup};
mod transaction_preflight;
mod transform;

use std::cmp::Ordering;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use noon_core::{
    continuous_time_map_interval, resolve_track_timing, RasterImageContentRef, RasterImageResource,
    RasterImageResourceArena, RasterImageResourceHandle, RasterImageResourceLookup,
    SemanticClickIndicate, SemanticImageContent, TextResourceArena,
};
use noon_core::{
    validate_geometry, validate_style, validate_track_definition, validate_transform,
    CompositionTimeMap, GeometryRef, GraphEdgeId, ObjectId, ObjectStateField, Property, Style,
    TimelineError, TrackDefinition, TrackId, TrackTiming, TrackValues, Transform2D, Vec2,
    VectorPath,
};
use noon_core::{
    FontFaceIdentity, FontResource, FontResourceArena, FontResourceHandle, FontResourceKey,
    FontResourceLookup, GeometryId, GeometryResource, GeometryResourceArena,
    GeometryResourceHandle, GeometryResourceLookup, ObjectContentRef, Rect,
    RetainedFamilyAnimationPlan, SemanticNodeId, SemanticOrientation, SemanticStore,
    SemanticTransform, SemanticVec3, TextResource, TextResourceHandle, TextResourceLookup,
};
use transform::{compile_transform_geometry_plan, TransformCompileFailure};

pub use execution_patch::{
    validate_fill_paint, CompiledGraphDependencyDefinition, CompiledGraphDependencyKind,
    CompiledInset2DView, ExecutionMutationTransaction, ExecutionPatch,
};
pub use semantic_lowering::*;
pub use transform::TransformGeometryPlan;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DynamicProperties {
    pub effect: bool,
    pub presence: bool,
    pub z_index: bool,
    pub transform: bool,
    pub world_transform: bool,
    pub camera_profile: bool,
    pub position: bool,
    pub rotation: bool,
    pub scale: bool,
    pub fill: bool,
    pub stroke: bool,
    pub stroke_width: bool,
    pub emission: bool,
    pub stroke_flow: bool,
    pub opacity: bool,
    pub appearance: bool,
    pub reveal: bool,
    pub morph: bool,
}

impl DynamicProperties {
    fn mark(&mut self, property: Property) {
        match property {
            Property::EffectColor
            | Property::EffectRadius
            | Property::EffectIntensity
            | Property::EffectThreshold
            | Property::EffectOffset
            | Property::EffectProgress
            | Property::EffectSoftness
            | Property::EffectSize
            | Property::EffectShader(_)
            | Property::EffectSeed => self.effect = true,
            Property::Presence => self.presence = true,
            Property::ZIndex => self.z_index = true,
            Property::Transform => self.transform = true,
            Property::WorldTransform => self.world_transform = true,
            Property::CameraProfile => self.camera_profile = true,
            Property::Position => self.position = true,
            Property::Rotation => self.rotation = true,
            Property::Scale => self.scale = true,
            Property::Fill => self.fill = true,
            Property::Stroke => self.stroke = true,
            Property::StrokeWidth => self.stroke_width = true,
            Property::Emission => self.emission = true,
            Property::StrokeFlow => self.stroke_flow = true,
            Property::Opacity => self.opacity = true,
            Property::Appearance => self.appearance = true,
            Property::Reveal => self.reveal = true,
            Property::Morph => self.morph = true,
        }
    }

    pub const fn any(self) -> bool {
        self.effect
            || self.presence
            || self.z_index
            || self.transform
            || self.world_transform
            || self.camera_profile
            || self.position
            || self.rotation
            || self.scale
            || self.fill
            || self.stroke
            || self.stroke_width
            || self.emission
            || self.stroke_flow
            || self.opacity
            || self.appearance
            || self.reveal
            || self.morph
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledObject {
    /// Derived authored 2D camera color contract; ordinary rows carry None.
    pub view_color_profile: Option<noon_core::ViewColorProfile>,
    /// Derived continuous fill definition; solid fills retain the compact style.
    pub fill_paint: Option<Arc<noon_core::SemanticPaint>>,
    /// Whether this object can draw; its query geometry remains available.
    pub draw_enabled: bool,
    /// Authored native click action, retained with this time-qualified execution row.
    /// Ordinary rows allocate no binding payload.
    pub click_indicate: Option<Arc<SemanticClickIndicate>>,
    pub viewer_draggable: bool,
    /// The unambiguous outer authored family in this execution projection.
    pub viewer_group: Option<SemanticNodeId>,
    /// Persistent leaf glow in the execution projection; ordinary objects allocate none.
    pub effects: Option<Arc<CompiledEffectStack>>,
    pub id: ObjectId,
    pub content: ObjectContentRef,
    /// Immutable local bounds for resource-backed text; geometry bounds remain derived.
    pub text_bounds: Option<Rect>,
    pub base_transform: Transform2D,
    /// Optional renderer-independent spatial pose and camera declaration.
    pub spatial: Option<Box<CompiledSpatialState>>,
    pub base_style: Style,
    /// Derived finite painter priority; family traversal breaks equal-priority ties.
    pub base_z_index: f64,
    pub dynamic: DynamicProperties,
    /// Whether this stable compiled slot currently contains a live scene object.
    /// Removed objects leave tombstones so unrelated slot numbers never change.
    pub live: bool,
}

/// One static attachment lowered from the existing generational semantic node.
/// This is execution data, not a second attachment allocator or mutable scene.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledEffect {
    pub attachment: noon_core::SemanticNodeId,
    pub definition: noon_core::EffectDefinition,
}

impl CompiledEffect {
    /// Ordinary timeline channels owned by one lowered appearance attachment.
    const BUILTIN_PARAMETER_PROPERTIES: [Property; 9] = [
        Property::EffectColor,
        Property::EffectRadius,
        Property::EffectIntensity,
        Property::EffectThreshold,
        Property::EffectOffset,
        Property::EffectProgress,
        Property::EffectSoftness,
        Property::EffectSeed,
        Property::EffectSize,
    ];

    /// Bounded attachment-local fields, borrowed from the immutable schema.
    pub fn parameter_properties(&self) -> impl Iterator<Item = Property> + '_ {
        Self::BUILTIN_PARAMETER_PROPERTIES.into_iter().chain(
            (0..self.definition.as_shader().map_or(0, |v| v.values().len()))
                .map(|index| Property::EffectShader(index as u8)),
        )
    }

    /// Lower a captured parameter request to ordinary independent timeline values.
    /// The caller assigns existing TrackIds, timing and composition maps. Capture
    /// this value from the runtime row at activation, not an earlier authored copy.
    pub fn parameter_channels(
        &self,
        update: &noon_core::EffectUpdate,
    ) -> Result<Vec<(Property, TrackValues)>, noon_core::EffectParameterError> {
        let target = update.apply_to(self.definition.clone())?;
        noon_core::EffectValue::validate_effect_transition(&self.definition, &target)?;
        let count = usize::from(update.color.is_some())
            + usize::from(update.radius.is_some())
            + usize::from(update.intensity.is_some())
            + usize::from(update.threshold.is_some())
            + usize::from(update.offset.is_some())
            + usize::from(update.progress.is_some())
            + usize::from(update.softness.is_some())
            + usize::from(update.size.is_some())
            + update.shader_parameters().len();
        let mut channels = Vec::with_capacity(count);
        for (requested, property) in [
            (update.color.is_some(), Property::EffectColor),
            (update.radius.is_some(), Property::EffectRadius),
            (update.intensity.is_some(), Property::EffectIntensity),
            (update.threshold.is_some(), Property::EffectThreshold),
            (update.offset.is_some(), Property::EffectOffset),
            (update.progress.is_some(), Property::EffectProgress),
            (update.softness.is_some(), Property::EffectSoftness),
            (update.size.is_some(), Property::EffectSize),
        ]
        .into_iter()
        .chain(
            update
                .shader_parameters()
                .iter()
                .filter(|w| w.key.definition().kind.is_continuous())
                .map(|w| (true, Property::EffectShader(w.key.index() as u8))),
        ) {
            if requested {
                channels.push((
                    property,
                    TrackValues::Effect {
                        attachment: self.attachment,
                        from: noon_core::EffectTrackValue::from_definition(
                            property,
                            &self.definition,
                        )
                        .expect("checked appearance parameter"),
                        to: noon_core::EffectTrackValue::from_definition(property, &target)
                            .expect("checked appearance parameter"),
                        end_behavior: noon_core::EffectTrackEndBehavior::Sample,
                    },
                ));
            }
        }
        Ok(channels)
    }
}

/// Compact optional 3D state shared by semantic lowering and runtime publication.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledSpatialState {
    pub world: noon_core::SemanticWorldTransform3D,
    pub camera_projection: Option<noon_core::SemanticProjection3D>,
    pub camera_profile: Option<noon_core::ManimCamera3DProfile>,
    pub camera_motions: Option<std::sync::Arc<[noon_core::CameraAngularMotion]>>,
    pub material: noon_core::SemanticSpatialMaterial,
    pub point_light: bool,
    pub composition_domain: noon_core::SemanticSpatialCompositionDomain,
    pub draw_kind: CompiledSpatialDrawKind,
    /// Authoritative semantic family used by FixedOrientation composition or
    /// CairoPath gradient bounds. Compiler/runtime only; worker payloads carry
    /// the resolved center/bounds values.
    pub spatial_anchor_family: Option<noon_core::SemanticNodeId>,
    /// Effective world-bounds center shared by every row in the anchor family.
    pub fixed_orientation_center: Option<SemanticVec3>,
    /// Cold-prepared Cairo path appearance and its current world family bounds.
    /// Ordinary spatial rows pay only for this optional pointer.
    pub cairo_path_appearance: Option<Box<CompiledCairoPathAppearance>>,
}

impl CompiledSpatialState {
    pub fn supports_mesh_morph(&self) -> bool {
        self.draw_kind.is_mesh()
            && self.composition_domain == noon_core::SemanticSpatialCompositionDomain::World
            && self.camera_projection.is_none()
            && !self.point_light
    }

    pub fn supports_reveal(&self) -> bool {
        self.supports_path_reveal()
            || (self.draw_kind == CompiledSpatialDrawKind::SurfaceGrid
                && self.supports_mesh_morph()
                && matches!(
                    self.material,
                    noon_core::SemanticSpatialMaterial::Unlit
                        | noon_core::SemanticSpatialMaterial::PointLit
                ))
    }

    fn update_mesh_kind(&mut self, geometry: Option<CompiledSpatialDrawKind>) {
        if let Some(kind) = geometry.filter(|kind| self.draw_kind.is_mesh() && kind.is_mesh()) {
            self.draw_kind = kind;
        }
    }

    fn loses_reveal_on_replacement(&self, geometry: Option<CompiledSpatialDrawKind>) -> bool {
        (self.supports_path_reveal() && geometry.is_none())
            || (self.draw_kind == CompiledSpatialDrawKind::SurfaceGrid
                && geometry != Some(self.draw_kind))
    }

    pub fn supports_path_reveal(&self) -> bool {
        self.draw_kind == CompiledSpatialDrawKind::Planar
            && self.composition_domain == noon_core::SemanticSpatialCompositionDomain::World
            && self.material == noon_core::SemanticSpatialMaterial::Unlit
            && self.camera_projection.is_none()
            && !self.point_light
    }
}

/// Source geometry class used to route spatial objects without inferring role
/// from authored metadata. Mesh identity comes from the captured resource type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompiledSpatialDrawKind {
    Mesh,
    Planar,
    /// Triangles in the validated U-major lattice of a sampled parametric surface.
    SurfaceGrid,
}

impl CompiledSpatialDrawKind {
    pub fn is_mesh(self) -> bool {
        matches!(self, Self::Mesh | Self::SurfaceGrid)
    }

    fn for_mesh(mesh: &noon_core::MeshResource) -> Self {
        if mesh.grid_cells().is_some() {
            Self::SurfaceGrid
        } else {
            Self::Mesh
        }
    }

    fn for_geometry(
        content: &ObjectContentRef,
        resources: &CompiledResources,
        additions: Option<&CompiledResources>,
    ) -> Option<Self> {
        if let GeometryRef::External(id) = content.geometry()? {
            for table in additions.into_iter().chain([resources]) {
                if let Some(GeometryResource::Mesh(mesh)) = table
                    .current_handle(*id)
                    .and_then(|h| GeometryResourceLookup::get(table, h))
                {
                    return Some(Self::for_mesh(mesh));
                }
            }
        }
        Some(Self::Planar)
    }
}

/// One sparse tracker-to-effective-text execution declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledNumericTextDriver {
    pub signal: noon_core::SignalId,
    pub object_index: u32,
    pub format: noon_core::DecimalFormat,
    pub font_size: f32,
    pub point_to_scene_scale: f64,
    pub anchor_left: f64,
    pub token_resources: Arc<[(Arc<str>, noon_core::TextResourceHandle)]>,
}

impl CompiledObject {
    pub fn new(
        id: ObjectId,
        content: impl Into<ObjectContentRef>,
        base_transform: Transform2D,
        base_style: Style,
    ) -> Self {
        Self {
            view_color_profile: None,
            fill_paint: None,
            draw_enabled: true,
            click_indicate: None,
            viewer_draggable: false,
            viewer_group: None,
            id,
            content: content.into(),
            text_bounds: None,
            base_transform,
            effects: None,
            spatial: None,
            base_style,
            base_z_index: 0.0,
            dynamic: DynamicProperties::default(),
            live: true,
        }
    }

    pub fn geometry(&self) -> Option<&GeometryRef> {
        self.content.geometry()
    }

    pub const fn text(&self) -> Option<TextResourceHandle> {
        self.content.text()
    }
}

/// Dependency-closed immutable resources retained by one compiled execution plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompiledResources {
    audio: BTreeMap<noon_core::AudioResourceHandle, Arc<noon_core::AudioResource>>,
    images: BTreeMap<RasterImageResourceHandle, Arc<RasterImageResource>>,
    texts: BTreeMap<TextResourceHandle, Arc<TextResource>>,
    fonts: BTreeMap<FontResourceHandle, Arc<FontResource>>,
    font_handles: BTreeMap<FontResourceKey, FontResourceHandle>,
    geometries: BTreeMap<GeometryResourceHandle, GeometryResource>,
    geometry_handles: BTreeMap<GeometryId, GeometryResourceHandle>,
}

impl RasterImageResourceLookup for CompiledResources {
    fn get(&self, handle: RasterImageResourceHandle) -> Option<&RasterImageResource> {
        self.images.get(&handle).map(Arc::as_ref)
    }
}

impl TextResourceLookup for CompiledResources {
    fn get(&self, handle: TextResourceHandle) -> Option<&TextResource> {
        self.texts.get(&handle).map(Arc::as_ref)
    }
}

impl FontResourceLookup for CompiledResources {
    fn handle_for_face(&self, face: &FontFaceIdentity) -> Option<FontResourceHandle> {
        self.font_handles
            .get(&FontResourceKey::from_face(face))
            .copied()
    }

    fn get(&self, handle: FontResourceHandle) -> Option<&FontResource> {
        self.fonts.get(&handle).map(Arc::as_ref)
    }
}

impl GeometryResourceLookup for CompiledResources {
    fn current_handle(&self, id: GeometryId) -> Option<GeometryResourceHandle> {
        self.geometry_handles.get(&id).copied()
    }

    fn get(&self, handle: GeometryResourceHandle) -> Option<&GeometryResource> {
        self.geometries.get(&handle)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompiledResourceError {
    MissingAudio(noon_core::AudioResourceHandle),
    AudioDefinitionMismatch(noon_core::AudioResourceHandle),
    ConflictingAudio(noon_core::AudioResourceHandle),
    MissingImage(RasterImageResourceHandle),
    ImageDimensionsMismatch(RasterImageResourceHandle),
    ConflictingImage(RasterImageResourceHandle),
    MissingText(TextResourceHandle),
    UnrepresentableTextBounds(TextResourceHandle),
    MissingFont(FontResourceKey),
    MissingGeometry(GeometryResourceHandle),
    ConflictingText(TextResourceHandle),
    ConflictingFont(FontResourceHandle),
    ConflictingGeometry(GeometryResourceHandle),
    ConflictingGeometryId(GeometryId),
}

impl std::fmt::Display for CompiledResourceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingAudio(handle) => write!(formatter, "missing audio resource {handle:?}"),
            Self::AudioDefinitionMismatch(handle) => write!(
                formatter,
                "audio definition differs from resource {handle:?}"
            ),
            Self::ConflictingAudio(handle) => {
                write!(formatter, "conflicting audio payload for {handle:?}")
            }
            Self::MissingImage(handle) => {
                write!(formatter, "missing raster image resource {handle:?}")
            }
            Self::ImageDimensionsMismatch(handle) => write!(
                formatter,
                "raster image dimensions differ from resource {handle:?}"
            ),
            Self::ConflictingImage(handle) => {
                write!(formatter, "conflicting image payload for {handle:?}")
            }
            Self::MissingText(handle) => write!(
                formatter,
                "missing text resource {}@{}",
                handle.id.get(),
                handle.version
            ),
            Self::UnrepresentableTextBounds(handle) => write!(
                formatter,
                "text resource {}@{} bounds cannot be lowered to compact execution coordinates",
                handle.id.get(),
                handle.version
            ),
            Self::MissingFont(key) => write!(
                formatter,
                "missing font resource {}#{}",
                key.face_key, key.face_index
            ),
            Self::MissingGeometry(handle) => write!(
                formatter,
                "missing geometry resource {}@{}",
                handle.id.get(),
                handle.version
            ),
            Self::ConflictingText(handle) => {
                write!(formatter, "conflicting text payload for {handle:?}")
            }
            Self::ConflictingFont(handle) => {
                write!(formatter, "conflicting font payload for {handle:?}")
            }
            Self::ConflictingGeometry(handle) => {
                write!(formatter, "conflicting geometry payload for {handle:?}")
            }
            Self::ConflictingGeometryId(id) => {
                write!(formatter, "conflicting geometry owner for ID {}", id.get())
            }
        }
    }
}

impl std::error::Error for CompiledResourceError {}

/// Canonical resource bounds remain f64; execution rows carry checked compact data.
fn compact_text_bounds(
    handle: TextResourceHandle,
    resource: &TextResource,
) -> Result<Rect, CompiledResourceError> {
    resource
        .bounds
        .lower_f32()
        .map_err(|_| CompiledResourceError::UnrepresentableTextBounds(handle))
}

fn geometry_resources_equal(left: &GeometryResource, right: &GeometryResource) -> bool {
    match (left, right) {
        (GeometryResource::VectorPath(left), GeometryResource::VectorPath(right)) => {
            Arc::ptr_eq(left, right) || left == right
        }
        (GeometryResource::Mesh(left), GeometryResource::Mesh(right)) => {
            Arc::ptr_eq(left, right) || left == right
        }
        (GeometryResource::VectorPath(_), GeometryResource::Mesh(_))
        | (GeometryResource::Mesh(_), GeometryResource::VectorPath(_)) => false,
    }
}

impl CompiledResources {
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    pub(crate) fn capture_image(
        &mut self,
        store: &SemanticStore,
        content: SemanticImageContent,
    ) -> Result<RasterImageContentRef, CompiledResourceError> {
        self.capture_image_from_arena(store.raster_image_resources(), content)
    }

    /// Prepare one immutable image dependency without changing compiled state.
    /// A producer may drop its source arena after the prepared result owns the
    /// captured pixels.
    pub fn capture_image_from_arena(
        &mut self,
        source: &RasterImageResourceArena,
        content: SemanticImageContent,
    ) -> Result<RasterImageContentRef, CompiledResourceError> {
        let resource = self.capture_image_resource(source, content.resource())?;
        Ok(RasterImageContentRef::from_resource(content, resource))
    }

    pub fn capture_paint_from_arena(
        &mut self,
        source: &RasterImageResourceArena,
        paint: &noon_core::SemanticPaint,
    ) -> Result<(), CompiledResourceError> {
        if let Some(image) = paint.as_image() {
            self.capture_image_resource(source, image.resource())?;
        }
        Ok(())
    }

    pub fn capture_paint_track_from_arena(
        &mut self,
        source: &RasterImageResourceArena,
        values: &TrackValues,
    ) -> Result<(), CompiledResourceError> {
        if let TrackValues::Paint { transition } = values {
            for (paint, _) in transition.endpoints() {
                if let Some(paint) = paint {
                    self.capture_paint_from_arena(source, paint)?;
                }
            }
        }
        Ok(())
    }

    fn capture_image_resource(
        &mut self,
        source: &RasterImageResourceArena,
        handle: RasterImageResourceHandle,
    ) -> Result<&Arc<RasterImageResource>, CompiledResourceError> {
        Ok(match self.images.entry(handle) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                source
                    .get_shared(handle)
                    .ok_or(CompiledResourceError::MissingImage(handle))?,
            ),
        })
    }

    /// Capture one producer-owned immutable text resource and its font/path
    /// dependency closure. The prepared set owns the payloads after the source
    /// arenas are dropped; callers decide when to merge it into a compiled plan.
    pub fn capture_text_from_arenas(
        &mut self,
        texts: &TextResourceArena,
        fonts: &FontResourceArena,
        geometries: &GeometryResourceArena,
        handle: TextResourceHandle,
    ) -> Result<Rect, CompiledResourceError> {
        let resource = texts
            .get_shared(handle)
            .ok_or(CompiledResourceError::MissingText(handle))?;
        self.capture_text_payload(
            handle,
            resource,
            |face| {
                let key = FontResourceKey::from_face(face);
                let font_handle = fonts
                    .handle_for_face(face)
                    .ok_or_else(|| CompiledResourceError::MissingFont(key.clone()))?;
                let font = fonts
                    .get_shared(font_handle)
                    .ok_or(CompiledResourceError::MissingFont(key))?;
                Ok((font_handle, font))
            },
            |geometry| {
                geometries
                    .get(geometry)
                    .cloned()
                    .ok_or(CompiledResourceError::MissingGeometry(geometry))
            },
        )
    }

    /// Reject a prepared resource closure that would retarget an immutable
    /// handle already visible through this compiled projection.
    pub fn preflight_merge(&self, additions: &Self) -> Result<(), CompiledResourceError> {
        for (handle, resource) in &additions.audio {
            if self.audio.get(handle).is_some_and(|existing| {
                !Arc::ptr_eq(existing, resource) && existing.as_ref() != resource.as_ref()
            }) {
                return Err(CompiledResourceError::ConflictingAudio(*handle));
            }
        }
        for (handle, resource) in &additions.images {
            if self.images.get(handle).is_some_and(|existing| {
                !Arc::ptr_eq(existing, resource) && existing.as_ref() != resource.as_ref()
            }) {
                return Err(CompiledResourceError::ConflictingImage(*handle));
            }
        }
        for (handle, resource) in &additions.texts {
            if self.texts.get(handle).is_some_and(|existing| {
                !Arc::ptr_eq(existing, resource) && existing.as_ref() != resource.as_ref()
            }) {
                return Err(CompiledResourceError::ConflictingText(*handle));
            }
        }
        for (handle, resource) in &additions.fonts {
            if self.fonts.get(handle).is_some_and(|existing| {
                !Arc::ptr_eq(existing, resource) && existing.as_ref() != resource.as_ref()
            }) {
                return Err(CompiledResourceError::ConflictingFont(*handle));
            }
        }
        for (handle, resource) in &additions.geometries {
            if self
                .geometries
                .get(handle)
                .is_some_and(|existing| !geometry_resources_equal(existing, resource))
            {
                return Err(CompiledResourceError::ConflictingGeometry(*handle));
            }
        }
        for (face, incoming_handle) in &additions.font_handles {
            if let Some(existing_handle) = self.font_handles.get(face) {
                if existing_handle != incoming_handle {
                    let existing = self.fonts.get(existing_handle);
                    let incoming = additions.fonts.get(incoming_handle);
                    if existing
                        .zip(incoming)
                        .is_none_or(|(a, b)| !Arc::ptr_eq(a, b) && a.data != b.data)
                    {
                        return Err(CompiledResourceError::ConflictingFont(*incoming_handle));
                    }
                }
            }
        }
        for (id, incoming_handle) in &additions.geometry_handles {
            if self
                .geometry_handles
                .get(id)
                .is_some_and(|existing| existing != incoming_handle)
            {
                return Err(CompiledResourceError::ConflictingGeometryId(*id));
            }
        }
        Ok(())
    }

    /// Whether merging `additions` would change this dependency projection.
    /// Call only after `preflight_merge` has ruled out handle conflicts.
    pub fn contains_all(&self, additions: &Self) -> bool {
        additions
            .audio
            .keys()
            .all(|handle| self.audio.contains_key(handle))
            && additions
                .texts
                .iter()
                .all(|(handle, _)| self.texts.contains_key(handle))
            && additions
                .fonts
                .iter()
                .all(|(handle, _)| self.fonts.contains_key(handle))
            && additions
                .font_handles
                .iter()
                .all(|(face, handle)| self.font_handles.get(face) == Some(handle))
            && additions
                .geometries
                .iter()
                .all(|(handle, _)| self.geometries.contains_key(handle))
            && additions
                .geometry_handles
                .iter()
                .all(|(id, handle)| self.geometry_handles.get(id) == Some(handle))
            && additions
                .images
                .iter()
                .all(|(handle, _)| self.images.contains_key(handle))
    }

    /// Prepare one immutable geometry dependency from its producer-owned arena.
    /// The resource remains sparse until this set is admitted to a compiled or
    /// runtime-owned resource projection.
    pub fn capture_geometry_from_arena(
        &mut self,
        source: &GeometryResourceArena,
        handle: GeometryResourceHandle,
    ) -> Result<(), CompiledResourceError> {
        let resource = source
            .get(handle)
            .cloned()
            .ok_or(CompiledResourceError::MissingGeometry(handle))?;
        self.geometry_handles.insert(handle.id, handle);
        self.geometries.insert(handle, resource);
        Ok(())
    }

    pub fn text_count(&self) -> usize {
        self.texts.len()
    }

    pub fn font_count(&self) -> usize {
        self.fonts.len()
    }

    pub fn geometry_count(&self) -> usize {
        self.geometries.len()
    }

    /// Install an already-validated sparse dependency closure.
    ///
    /// Handles are immutable resource identities, so insertion is infallible after
    /// preparation has resolved every dependency against the owning semantic store.
    pub(crate) fn merge(&mut self, additions: Self) {
        self.audio.extend(additions.audio);
        self.images.extend(additions.images);
        self.texts.extend(additions.texts);
        self.fonts.extend(additions.fonts);
        self.font_handles.extend(additions.font_handles);
        self.geometries.extend(additions.geometries);
        self.geometry_handles.extend(additions.geometry_handles);
    }

    pub(crate) fn capture_text(
        &mut self,
        store: &SemanticStore,
        handle: TextResourceHandle,
    ) -> Result<Rect, CompiledResourceError> {
        if let Some(resource) = self.texts.get(&handle) {
            return compact_text_bounds(handle, resource);
        }
        let resource = store
            .text_resources()
            .get_shared(handle)
            .ok_or(CompiledResourceError::MissingText(handle))?;
        self.capture_text_payload(
            handle,
            resource,
            |face| {
                let key = FontResourceKey::from_face(face);
                let font_handle = store
                    .font_resources()
                    .handle_for_face(face)
                    .ok_or_else(|| CompiledResourceError::MissingFont(key.clone()))?;
                let font = store
                    .font_resources()
                    .get_shared(font_handle)
                    .ok_or(CompiledResourceError::MissingFont(key))?;
                Ok((font_handle, font))
            },
            |geometry| {
                store
                    .geometry_resources()
                    .get(geometry)
                    .cloned()
                    .ok_or(CompiledResourceError::MissingGeometry(geometry))
            },
        )
    }

    fn capture_text_payload(
        &mut self,
        handle: TextResourceHandle,
        resource: Arc<TextResource>,
        mut font: impl FnMut(
            &FontFaceIdentity,
        )
            -> Result<(FontResourceHandle, Arc<FontResource>), CompiledResourceError>,
        mut geometry: impl FnMut(
            GeometryResourceHandle,
        ) -> Result<GeometryResource, CompiledResourceError>,
    ) -> Result<Rect, CompiledResourceError> {
        if let Some(existing) = self.texts.get(&handle) {
            if !Arc::ptr_eq(existing, &resource) && existing.as_ref() != resource.as_ref() {
                return Err(CompiledResourceError::ConflictingText(handle));
            }
            return compact_text_bounds(handle, existing);
        }

        let mut additions = Self::default();
        for run in resource.runs.iter() {
            let key = FontResourceKey::from_face(&run.font);
            let (font_handle, font_resource) = font(&run.font)?;
            additions.font_handles.insert(key, font_handle);
            additions.fonts.insert(font_handle, font_resource);
        }
        for item in resource.vector_items.iter() {
            let geometry_resource = geometry(item.geometry)?;
            if additions
                .geometry_handles
                .get(&item.geometry.id)
                .is_some_and(|existing| *existing != item.geometry)
            {
                return Err(CompiledResourceError::ConflictingGeometryId(
                    item.geometry.id,
                ));
            }
            additions
                .geometry_handles
                .insert(item.geometry.id, item.geometry);
            additions
                .geometries
                .insert(item.geometry, geometry_resource);
        }
        let bounds = compact_text_bounds(handle, &resource)?;
        additions.texts.insert(handle, resource);
        self.preflight_merge(&additions)?;
        self.merge(additions);
        Ok(bounds)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledTrack {
    pub id: TrackId,
    pub object_index: u32,
    pub property: Property,
    pub values: TrackValues,
    pub timing: TrackTiming,
    pub time_map: CompositionTimeMap,
    pub transform_geometry_plan: Option<TransformGeometryPlan>,
    /// Completion reconciled this driver's endpoint into authored base state.
    /// Its payload remains available for deterministic evaluation before the end.
    pub reconciled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompiledChannelKey {
    pub object_index: u32,
    pub property: Property,
    attachment: Option<noon_core::SemanticNodeId>,
}

impl CompiledChannelKey {
    pub const fn new(object_index: u32, property: Property) -> Self {
        Self {
            object_index,
            property,
            attachment: None,
        }
    }

    /// An effect parameter belongs to an exact semantic attachment generation.
    /// An ordinary object/property key never aliases an attachment channel.
    pub const fn effect(
        object_index: u32,
        property: Property,
        attachment: noon_core::SemanticNodeId,
    ) -> Self {
        Self {
            object_index,
            property,
            attachment: Some(attachment),
        }
    }

    pub const fn attachment(self) -> Option<noon_core::SemanticNodeId> {
        self.attachment
    }

    /// Derive the address from the validated payload; never resolve a name or
    /// substitute the current attachment for a track's captured generation.
    pub fn for_values(object_index: u32, property: Property, values: &TrackValues) -> Self {
        match values {
            TrackValues::Effect { attachment, .. } => {
                Self::effect(object_index, property, *attachment)
            }
            _ => Self::new(object_index, property),
        }
    }
}

impl CompiledTrack {
    pub fn channel(&self) -> CompiledChannelKey {
        CompiledChannelKey::for_values(self.object_index, self.property, &self.values)
    }
}

impl PartialOrd for CompiledChannelKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CompiledChannelKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.object_index
            .cmp(&other.object_index)
            .then_with(|| property_rank(self.property).cmp(&property_rank(other.property)))
            .then_with(|| self.attachment.cmp(&other.attachment))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CompiledTrackLocator {
    object_index: u32,
    property: Property,
    attachment: Option<noon_core::SemanticNodeId>,
    start_time: f64,
    id: TrackId,
}

impl CompiledTrackLocator {
    fn from_track(track: &CompiledTrack) -> Self {
        Self {
            object_index: track.object_index,
            property: track.property,
            attachment: track.channel().attachment(),
            start_time: track.timing.start_time,
            id: track.id,
        }
    }

    fn channel(self) -> CompiledChannelKey {
        CompiledChannelKey {
            object_index: self.object_index,
            property: self.property,
            attachment: self.attachment,
        }
    }
}

/// Instrumentation for one compiled-scene patch.
///
/// Timeline edits intentionally report dense-vector shifts separately from semantic work:
/// this slice removes full track payload clones and global dynamic sweeps, while the
/// remaining dense storage migration is tracked by #58.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompiledPatchStats {
    pub track_vector_clones: usize,
    pub presence_tracks_inspected: usize,
    pub dynamic_objects_recomputed: usize,
    pub dynamic_tracks_inspected: usize,
    /// Entries shifted inside an affected object/property channel only.
    pub dense_track_slots_shifted: usize,
    /// Global/unrelated track payload movement. This must remain zero for local edits.
    pub unrelated_track_slots_shifted: usize,
    pub object_slots_appended: usize,
    pub object_slots_reactivated: usize,
    pub object_slots_retired: usize,
    pub object_indices_rewritten: usize,
    pub track_object_indices_rewritten: usize,
    pub track_locators_removed: usize,
    pub tracks_reconciled: usize,
}

/// Lightweight validation accounting for an atomic compiled-scene transaction.
/// Existing geometry/track payloads are never cloned for staging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompiledTransactionPreflightStats {
    pub composed: ComposedValidationStats,
    /// Existing object identities resolved through the sparse transaction overlay.
    pub objects_indexed: usize,
    /// Existing track identities resolved through the sparse transaction overlay.
    pub tracks_indexed: usize,
    /// Track lookup/iteration work, including repeated visits to affected channels.
    pub track_metadata_visits: usize,
    pub mutations_preflighted: usize,
    pub staged_compiled_scene_clones: usize,
}

/// Renderer-neutral endpoint policy for one graph-owned Arrow dependency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompiledGraphArrowPolicy {
    buff: f32,
    tip_length: f32,
    max_tip_length_to_length_ratio: f32,
    initial_stroke_width: f32,
    max_stroke_width_to_length_ratio: f32,
}

impl CompiledGraphArrowPolicy {
    pub const fn new(
        buff: f32,
        tip_length: f32,
        max_tip_length_to_length_ratio: f32,
        initial_stroke_width: f32,
        max_stroke_width_to_length_ratio: f32,
    ) -> Self {
        Self {
            buff,
            tip_length,
            max_tip_length_to_length_ratio,
            initial_stroke_width,
            max_stroke_width_to_length_ratio,
        }
    }

    pub const fn buff(self) -> f32 {
        self.buff
    }

    pub const fn tip_length(self) -> f32 {
        self.tip_length
    }

    pub const fn max_tip_length_to_length_ratio(self) -> f32 {
        self.max_tip_length_to_length_ratio
    }

    pub const fn initial_stroke_width(self) -> f32 {
        self.initial_stroke_width
    }

    pub const fn max_stroke_width_to_length_ratio(self) -> f32 {
        self.max_stroke_width_to_length_ratio
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CompiledGraphEdgeKind {
    Line,
    Arrow {
        end_tip_index: u32,
        start_tip_index: Option<u32>,
        policy: CompiledGraphArrowPolicy,
    },
}

/// One graph endpoint dependency lowered into stable compiled object rows.
///
/// The rows still contain ordinary geometry/style. This declaration only tells
/// runtime which effective rows must be recomputed when either vertex moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompiledGraphEdgeDependency {
    owner: ObjectId,
    edge: GraphEdgeId,
    start_vertex_index: u32,
    end_vertex_index: u32,
    line_index: u32,
    kind: CompiledGraphEdgeKind,
    live: bool,
}

impl CompiledGraphEdgeDependency {
    pub const fn new(
        owner: ObjectId,
        edge: GraphEdgeId,
        start_vertex_index: u32,
        end_vertex_index: u32,
        line_index: u32,
        kind: CompiledGraphEdgeKind,
    ) -> Self {
        Self {
            owner,
            edge,
            start_vertex_index,
            end_vertex_index,
            line_index,
            kind,
            live: true,
        }
    }

    pub const fn owner(self) -> ObjectId {
        self.owner
    }

    pub const fn edge(self) -> GraphEdgeId {
        self.edge
    }

    pub const fn is_live(self) -> bool {
        self.live
    }

    pub const fn start_vertex_index(self) -> u32 {
        self.start_vertex_index
    }

    pub const fn end_vertex_index(self) -> u32 {
        self.end_vertex_index
    }

    pub const fn line_index(self) -> u32 {
        self.line_index
    }

    pub const fn kind(self) -> CompiledGraphEdgeKind {
        self.kind
    }
}

/// Stable nondegenerate local geometry used by Graph endpoint dependencies.
///
/// Semantic rows keep their authored world-space content. The execution plan is
/// free to specialize those rows, and a fixed local basis lets runtime publish
/// endpoint motion as transforms even when the authored edge was initially
/// collapsed. Worker transport consequently retains the ordinary object resource
/// instead of minting a new effective geometry resource on every frame.
pub(crate) fn graph_line_execution_content() -> ObjectContentRef {
    GeometryRef::path(
        VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(1.0, 0.0)),
    )
    .into()
}

pub(crate) fn graph_tip_execution_content() -> ObjectContentRef {
    let [apex, first, second] = noon_geometry::arrow_tip_vertices((1.0, 0.0), (1.0, 0.0), 1.0)
        .map(|(x, y)| Vec2::new(x as f32, y as f32));
    GeometryRef::path(
        VectorPath::new()
            .move_to(apex)
            .line_to(first)
            .line_to(second)
            .close(),
    )
    .into()
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledScene {
    audio_clips: Vec<CompiledAudioClip>,
    audio_end_time: Option<f64>,
    // Stable slot storage. Removal tombstones a slot instead of shifting it; re-entry
    // of the same execution identity revives that row in place. A future compaction
    // generation may reclaim other retired capacity off the live-edit path.
    objects: Vec<CompiledObject>,
    live_object_count: usize,
    /// Derived interest aggregate; the binding itself belongs to its compiled row.
    click_indicate_count: usize,
    viewer_drag_target_count: usize,
    viewer_groups: BTreeMap<SemanticNodeId, BTreeSet<ObjectId>>,
    /// Tracks are segmented by stable execution channel. Mutating one channel never
    /// relocates payloads belonging to another channel. Each channel vector remains
    /// sorted by start time and TrackId for deterministic evaluation.
    tracks: BTreeMap<CompiledChannelKey, Vec<CompiledTrack>>,
    track_count: usize,
    object_indices: BTreeMap<ObjectId, u32>,
    retired_object_indices: BTreeMap<ObjectId, u32>,
    // Keyed by stable identity, so compaction needs no row remapping. Ordinary
    // scenes allocate no entries and ordinary frame rows carry no view payload.
    inset_2d_views: BTreeMap<ObjectId, CompiledInset2DView>,
    composed_dependencies: composed_dependencies::ComposedDependencies,
    /// Derived live family traversal; local reorders retain this equal-z tie-breaker.
    family_order: Vec<u32>,
    family_ranks: Vec<Option<u32>>,
    /// Stable row indices sorted by priority, then family traversal.
    painter_order: Vec<u32>,
    painter_ranks: Vec<Option<u32>>,
    track_locators: BTreeMap<TrackId, CompiledTrackLocator>,
    family_animation_plans: Vec<RetainedFamilyAnimationPlan>,
    family_animations: Vec<CompiledFamilyAnimationChannel>,
    /// Sparse graph endpoint dependencies; ordinary scenes allocate no entries.
    graph_edge_dependencies: Vec<CompiledGraphEdgeDependency>,
    graph_dependency_indices: HashMap<(ObjectId, GraphEdgeId), u32>,
    free_graph_dependency_indices: Vec<u32>,
    graph_owner_dependencies: HashMap<ObjectId, Vec<u32>>,
    /// Vertex compiled row -> dependency indices. Lookup/iteration is O(degree).
    graph_incident_dependencies: HashMap<u32, Vec<u32>>,
    /// Any graph-owned row -> dependency indices that must be re-derived when
    /// that effective row changes. Includes vertices, designated Lines and tips.
    graph_dirty_dependencies: HashMap<u32, Vec<u32>>,
    /// Authored content for only the rows whose executable content is graph-derived.
    /// Restored when the last graph owner releases a still-live row.
    graph_authored_content: HashMap<u32, ObjectContentRef>,
    /// Sparse effective numeric-content drivers. Ordinary scenes allocate none.
    numeric_text_drivers: Vec<CompiledNumericTextDriver>,
    /// Sparse shared family-center dependencies. Ordinary scenes allocate none.
    spatial_anchor_groups: Vec<CompiledSpatialAnchorGroup>,
    spatial_anchor_group_indices: HashMap<noon_core::SemanticNodeId, u32>,
    spatial_anchor_row_groups: HashMap<u32, u32>,
    spatial_anchor_bounds_row_groups: HashMap<u32, Vec<u32>>,
    spatial_anchor_local_bounds: HashMap<u32, Option<CompiledLocalBounds2D64>>,
    cairo_path_control_points: HashMap<u32, Arc<Vec<SemanticVec3>>>,
    cairo_path_points_by_resource: CairoPathPointResourceCache,
    resources: CompiledResources,
}

#[derive(Clone, Copy, Debug)]
pub struct CompiledTracks<'a> {
    channels: &'a BTreeMap<CompiledChannelKey, Vec<CompiledTrack>>,
}

impl<'a> CompiledTracks<'a> {
    pub fn iter(self) -> impl Iterator<Item = &'a CompiledTrack> + 'a {
        self.channels.values().flat_map(|tracks| tracks.iter())
    }

    pub fn len(self) -> usize {
        self.channels.values().map(Vec::len).sum()
    }

    pub fn is_empty(self) -> bool {
        self.channels.is_empty()
    }

    pub fn to_vec(self) -> Vec<CompiledTrack> {
        self.iter().cloned().collect()
    }
}

impl std::ops::Index<usize> for CompiledTracks<'_> {
    type Output = CompiledTrack;

    fn index(&self, index: usize) -> &Self::Output {
        self.channels
            .values()
            .flat_map(|tracks| tracks.iter())
            .nth(index)
            .expect("compiled track index out of bounds")
    }
}

impl PartialEq<Vec<CompiledTrack>> for CompiledTracks<'_> {
    fn eq(&self, other: &Vec<CompiledTrack>) -> bool {
        self.channels
            .values()
            .flat_map(|tracks| tracks.iter())
            .eq(other.iter())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CompileError {
    InvalidComposedSource(CompiledComposedSourceError),
    InvalidZIndex(ObjectId),
    InvalidClickIndicate(ObjectId),
    TooManyObjects(usize),
    DuplicateObject(ObjectId),
    UnknownObject(ObjectId),
    InvalidTrack(TimelineError),
    GeometryTrackTargetsText { track: TrackId, property: Property },
    DiscontinuousPresence { previous: TrackId, next: TrackId },
    UnsupportedTransformGeometry(TrackId),
    PathTransformRequiresRetessellation(TrackId),
    UnsafeFilledPathTransform(TrackId),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidComposedSource(error) => error.fmt(formatter),
            Self::InvalidZIndex(id) => {
                write!(formatter, "object {} has non-finite z-index", id.get())
            }
            Self::InvalidClickIndicate(id) => write!(
                formatter,
                "object {} requires a valid click Indicate binding on analytic circle or rectangle content",
                id.get()
            ),
            Self::TooManyObjects(count) => {
                write!(formatter, "scene contains too many objects: {count}")
            }
            Self::UnknownObject(id) => {
                write!(formatter, "track references unknown object {}", id.get())
            }
            Self::DuplicateObject(id) => write!(formatter, "duplicate object id {}", id.get()),
            Self::InvalidTrack(error) => write!(formatter, "invalid track: {error}"),
            Self::GeometryTrackTargetsText { track, property } => write!(
                formatter,
                "geometry-only {property:?} track {} cannot target text content",
                track.get()
            ),
            Self::DiscontinuousPresence { previous, next } => write!(
                formatter,
                "presence track {} does not hand off continuously to track {}",
                previous.get(),
                next.get()
            ),
            Self::UnsupportedTransformGeometry(id) => write!(
                formatter,
                "transform track {} uses unsupported geometry interpolation",
                id.get()
            ),
            Self::PathTransformRequiresRetessellation(id) => write!(
                formatter,
                "transform track {} changes path fill presence, stroke topology, or stroke width",
                id.get()
            ),
            Self::UnsafeFilledPathTransform(id) => write!(
                formatter,
                "transform track {} uses filled path geometry without a stable fixed triangulation",
                id.get()
            ),
        }
    }
}

impl std::error::Error for CompileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidTrack(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CompilePatchError {
    InvalidComposedSource(CompiledComposedSourceError),
    InvalidClickIndicate(ObjectId),
    InvalidEffectAttachmentChange {
        object: ObjectId,
    },
    InvalidEffectUpdate {
        object: ObjectId,
    },
    InvalidInset2DView(ObjectId),
    ReplaySealed,
    TooManyObjects(usize),
    TooManyFamilyAnimations,
    TooManyGraphDependencies(usize),
    DuplicateGraphDependency {
        owner: ObjectId,
        edge: GraphEdgeId,
    },
    InvalidFamilyAnimation,
    DuplicateObject(ObjectId),
    UnknownObject(ObjectId),
    DuplicateTrack(TrackId),
    UnknownTrack(TrackId),
    TrackAlreadyReconciled(TrackId),
    TrackReconciliationMismatch(TrackId),
    UnsupportedTrackReconciliation(TrackId),
    OverlappingTrackReconciliation {
        track: TrackId,
        other: TrackId,
    },
    InvalidObjectState {
        object: ObjectId,
        field: ObjectStateField,
    },
    InvalidTrack(TimelineError),
    GeometryTrackTargetsText {
        track: TrackId,
        property: Property,
    },
    ContentReplacementHasGeometryDriver {
        object: ObjectId,
        track: TrackId,
        property: Property,
    },
    TextBoundsMismatch {
        object: ObjectId,
        resource: TextResourceHandle,
    },
    InvalidContentBounds(ObjectId),
    InvalidZIndex(ObjectId),
    Resource(CompiledResourceError),
    DiscontinuousPresence {
        previous: TrackId,
        next: TrackId,
    },
    UnsupportedTransformGeometry(TrackId),
    PathTransformRequiresRetessellation(TrackId),
    UnsafeFilledPathTransform(TrackId),
}

impl std::fmt::Display for CompilePatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidComposedSource(error) => error.fmt(formatter),
            Self::InvalidClickIndicate(id) => write!(
                formatter,
                "object {} requires a valid click Indicate binding on analytic circle or rectangle content",
                id.get()
            ),
            Self::InvalidInset2DView(object) => write!(formatter, "inset display {} cannot capture itself as its camera", object.get()),
            Self::ReplaySealed => formatter
                .write_str("sealed replay is read-only; discard its retention before editing"),
            Self::TooManyObjects(count) => {
                write!(formatter, "scene contains too many objects: {count}")
            }
            Self::TooManyFamilyAnimations => {
                formatter.write_str("scene contains too many family animation plans")
            }
            Self::TooManyGraphDependencies(count) => write!(
                formatter,
                "scene contains too many graph endpoint dependencies: {count}"
            ),
            Self::DuplicateGraphDependency { owner, edge } => write!(
                formatter,
                "graph dependency owner {} repeats edge {}",
                owner.get(),
                edge.get()
            ),
            Self::InvalidZIndex(id) => {
                write!(formatter, "object {} has non-finite z-index", id.get())
            }
            Self::InvalidFamilyAnimation => {
                formatter.write_str("invalid family animation plan, timing, or mapping")
            }
            Self::DuplicateObject(id) => write!(formatter, "duplicate object id {}", id.get()),
            Self::UnknownObject(id) => write!(formatter, "unknown object id {}", id.get()),
            Self::DuplicateTrack(id) => write!(formatter, "duplicate track id {}", id.get()),
            Self::UnknownTrack(id) => write!(formatter, "unknown track id {}", id.get()),
            Self::TrackAlreadyReconciled(id) => {
                write!(formatter, "track {} was already reconciled", id.get())
            }
            Self::TrackReconciliationMismatch(id) => write!(
                formatter,
                "track {} does not match its completion reconciliation metadata",
                id.get()
            ),
            Self::UnsupportedTrackReconciliation(id) => write!(
                formatter,
                "track {} cannot use affine completion reconciliation",
                id.get()
            ),
            Self::OverlappingTrackReconciliation { track, other } => write!(
                formatter,
                "track {} overlaps track {} on its completion channel",
                track.get(),
                other.get()
            ),
            Self::InvalidEffectAttachmentChange { object } => write!(
                formatter,
                "effect attachment change must match the installed generation and replace or remove it for object {}",
                object.get()
            ),
            Self::InvalidEffectUpdate { object } => write!(
                formatter, "effect value update must preserve the attachment identity, source mode and radius units for object {}", object.get()
            ),
            Self::InvalidObjectState { object, field } => write!(
                formatter,
                "object {} contains non-finite {field} state",
                object.get()
            ),
            Self::InvalidTrack(error) => write!(formatter, "invalid track: {error}"),
            Self::GeometryTrackTargetsText { track, property } => write!(
                formatter,
                "geometry-only {property:?} track {} cannot target text content",
                track.get()
            ),
            Self::ContentReplacementHasGeometryDriver {
                object,
                track,
                property,
            } => write!(
                formatter,
                "content replacement for object {} is unsupported while geometry-only {property:?} track {} is installed",
                object.get(),
                track.get()
            ),
            Self::TextBoundsMismatch { object, resource } => write!(
                formatter,
                "content replacement for object {} carries bounds that differ from text resource {}@{}",
                object.get(),
                resource.id.get(),
                resource.version
            ),
            Self::InvalidContentBounds(object) => write!(
                formatter,
                "object {} content carries invalid or mismatched text bounds",
                object.get()
            ),
            Self::Resource(error) => {
                write!(formatter, "content replacement resource failed: {error}")
            }
            Self::DiscontinuousPresence { previous, next } => write!(
                formatter,
                "presence track {} does not hand off continuously to track {}",
                previous.get(),
                next.get()
            ),
            Self::UnsupportedTransformGeometry(id) => write!(
                formatter,
                "transform track {} uses unsupported geometry interpolation",
                id.get()
            ),
            Self::PathTransformRequiresRetessellation(id) => write!(
                formatter,
                "transform track {} changes path fill presence, stroke topology, or stroke width",
                id.get()
            ),
            Self::UnsafeFilledPathTransform(id) => write!(
                formatter,
                "transform track {} uses filled path geometry without a stable fixed triangulation",
                id.get()
            ),
        }
    }
}

impl std::error::Error for CompilePatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidTrack(error) => Some(error),
            Self::Resource(error) => Some(error),
            _ => None,
        }
    }
}

impl CompiledScene {
    fn graph_execution_content_for_row(&self, object_index: u32) -> Option<ObjectContentRef> {
        for &dependency_index in self.graph_dependencies_for_changed_row(object_index) {
            let dependency = self.graph_edge_dependencies[dependency_index as usize];
            if dependency.line_index() == object_index {
                return Some(graph_line_execution_content());
            }
            if let CompiledGraphEdgeKind::Arrow {
                end_tip_index,
                start_tip_index,
                ..
            } = dependency.kind()
            {
                if end_tip_index == object_index || start_tip_index == Some(object_index) {
                    return Some(graph_tip_execution_content());
                }
            }
        }
        None
    }

    /// Validate the bounded affine completion policy for newly activated tracks.
    /// Existing and candidate tracks are inspected only in affected channels.
    /// Mapped composition leaves retain the root interval for completion, while
    /// overlap checks use their mapped active intervals. Completion still reconciles
    /// at the root endpoint, where runtime finish semantics settle every leaf to its
    /// authored target independently of the map's ordinary alpha-at-one sample.
    pub fn preflight_reconcilable_track_additions(
        &self,
        tracks: &[TrackDefinition],
    ) -> Result<(), CompilePatchError> {
        self.preflight_reconcilable_track_additions_with_staged_effects(tracks, &BTreeMap::new())
    }

    /// Validate completion/overlap admission when the *same prepared semantic
    /// transaction* installs a fresh attachment immediately before its tracks.
    /// This is not an alternate publication path: the complete patch sequence
    /// still requires strict compiler/runtime preflight before semantic commit.
    pub fn preflight_reconcilable_track_additions_with_staged_effects(
        &self,
        tracks: &[TrackDefinition],
        staged_effects: &BTreeMap<ObjectId, CompiledEffectStack>,
    ) -> Result<(), CompilePatchError> {
        let mut candidates = BTreeMap::<CompiledChannelKey, Vec<&TrackDefinition>>::new();
        for track in tracks {
            validate_track_definition(track).map_err(CompilePatchError::InvalidTrack)?;
            if (track.timing.duration <= 0.0 && track.property != Property::ZIndex)
                || !matches!(
                    track.property,
                    Property::Position
                        | Property::Rotation
                        | Property::Scale
                        | Property::Fill
                        | Property::Stroke
                        | Property::StrokeWidth
                        | Property::Emission
                        | Property::StrokeFlow
                        | Property::Opacity
                        | Property::Appearance
                        | Property::Reveal
                        | Property::Morph
                        | Property::WorldTransform
                        | Property::CameraProfile
                        | Property::ZIndex
                        | Property::EffectColor
                        | Property::EffectRadius
                        | Property::EffectIntensity
                        | Property::EffectThreshold
                        | Property::EffectOffset
                        | Property::EffectProgress
                        | Property::EffectSoftness
                        | Property::EffectSize
                        | Property::EffectShader(_)
                        | Property::EffectSeed
                )
            {
                return Err(CompilePatchError::UnsupportedTrackReconciliation(track.id));
            }
            let object_index = self
                .object_index(track.object)
                .ok_or(CompilePatchError::UnknownObject(track.object))?;
            let resident_effects = self.objects[object_index as usize].effects.as_deref();
            let staged = staged_effects.get(&track.object);
            if staged.is_some_and(|staged| {
                resident_effects.is_some_and(|stack| {
                    staged
                        .attachments()
                        .iter()
                        .any(|id| stack.get(*id).is_some())
                })
            }) {
                return Err(CompilePatchError::InvalidEffectAttachmentChange {
                    object: track.object,
                });
            }
            let effect = if let TrackValues::Effect { attachment, .. } = track.values {
                staged
                    .and_then(|stack| stack.get(attachment))
                    .or_else(|| resident_effects.and_then(|stack| stack.get(attachment)))
            } else {
                None
            };
            validate_effect_track_attachment(track, effect)
                .map_err(CompilePatchError::InvalidTrack)?;
            validate_paint_track_profile(
                track,
                continuous_fill_content_supported(&self.objects[object_index as usize].content),
                self.objects[object_index as usize].spatial.is_some(),
            )
            .map_err(CompilePatchError::InvalidTrack)?;
            candidates
                .entry(CompiledChannelKey::for_values(
                    object_index,
                    track.property,
                    &track.values,
                ))
                .or_default()
                .push(track);
        }
        for (channel, candidate_tracks) in candidates {
            for (candidate_index, candidate) in candidate_tracks.iter().enumerate() {
                let (start, end) =
                    continuous_time_map_interval(candidate.timing, &candidate.time_map)
                        .expect("validated candidate track has a valid composition time map");
                for existing in self.channel_tracks(channel) {
                    let (existing_start, existing_end) =
                        continuous_time_map_interval(existing.timing, &existing.time_map)
                            .expect("compiled track has a valid composition time map");
                    if start < existing_end && existing_start < end {
                        return Err(CompilePatchError::OverlappingTrackReconciliation {
                            track: candidate.id,
                            other: existing.id,
                        });
                    }
                }
                for other in &candidate_tracks[..candidate_index] {
                    let (other_start, other_end) =
                        continuous_time_map_interval(other.timing, &other.time_map)
                            .expect("validated candidate track has a valid composition time map");
                    if start < other_end && other_start < end {
                        return Err(CompilePatchError::OverlappingTrackReconciliation {
                            track: candidate.id,
                            other: other.id,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    /// Compile geometry and text into the same stable execution-slot domain.
    pub fn compile_objects(
        source_objects: Vec<CompiledObject>,
        source_tracks: &[TrackDefinition],
    ) -> Result<Self, CompileError> {
        let mut object_indices = BTreeMap::new();
        let object_count = source_objects.len();
        let mut objects = Vec::with_capacity(object_count);

        for (index, mut object) in source_objects.into_iter().enumerate() {
            validate_click_indicate_binding(
                object.id,
                is_click_indicate_target(&object.content),
                object.click_indicate.as_deref(),
            )
            .map_err(|_| CompileError::InvalidClickIndicate(object.id))?;
            if let Some(gradient) = &object.fill_paint {
                if FillProfile::required(Some(gradient))
                    > FillProfile::supported(
                        continuous_fill_content_supported(&object.content),
                        object.spatial.as_deref(),
                    )
                    || semantic_lowering::paint::validate_definition(gradient).is_err()
                {
                    return Err(CompileError::InvalidTrack(
                        TimelineError::InvalidPaintValues,
                    ));
                }
            }
            if !object.base_z_index.is_finite() {
                return Err(CompileError::InvalidZIndex(object.id));
            }
            if !valid_compiled_spatial(object.spatial.as_deref()) {
                return Err(CompileError::InvalidTrack(
                    noon_core::TimelineError::InvalidWorldTransformValues,
                ));
            }
            let index =
                u32::try_from(index).map_err(|_| CompileError::TooManyObjects(object_count))?;
            if object_indices.insert(object.id, index).is_some() {
                return Err(CompileError::DuplicateObject(object.id));
            }
            object.dynamic = DynamicProperties::default();
            object.live = true;
            objects.push(object);
        }

        let mut tracks = Vec::with_capacity(source_tracks.len());
        for track in source_tracks {
            let object_index = *object_indices
                .get(&track.object)
                .ok_or(CompileError::UnknownObject(track.object))?;
            validate_track_definition(track).map_err(CompileError::InvalidTrack)?;
            validate_effect_track(track, &objects[object_index as usize])
                .map_err(CompileError::InvalidTrack)?;
            validate_paint_track(track, &objects[object_index as usize])
                .map_err(CompileError::InvalidTrack)?;
            let object = &objects[object_index as usize];
            if !valid_track_for_spatial(
                track,
                object.spatial.as_deref(),
                object.content.geometry().is_some(),
            ) {
                return Err(CompileError::InvalidTrack(
                    noon_core::TimelineError::InvalidWorldTransformValues,
                ));
            }
            reject_geometry_track_on_text(&objects[object_index as usize], track).map_err(
                |(track, property)| CompileError::GeometryTrackTargetsText { track, property },
            )?;
            objects[object_index as usize].dynamic.mark(track.property);
            tracks.push(
                compile_track(track, object_index)
                    .map_err(|error| compile_error(track.id, error))?,
            );
        }
        sort_tracks(&mut tracks);
        if camera_world_track_conflict(&tracks).is_some() {
            return Err(CompileError::InvalidTrack(
                noon_core::TimelineError::InvalidCameraProfileValues,
            ));
        }
        if camera_motion_track_overlap(&tracks, &objects) {
            return Err(CompileError::InvalidTrack(
                noon_core::TimelineError::InvalidCameraProfileValues,
            ));
        }
        validate_presence_chains(&tracks)
            .map_err(|(previous, next)| CompileError::DiscontinuousPresence { previous, next })?;
        let track_locators = tracks
            .iter()
            .map(|track| (track.id, CompiledTrackLocator::from_track(track)))
            .collect();
        let track_count = tracks.len();
        let mut tracks_by_channel = BTreeMap::<CompiledChannelKey, Vec<CompiledTrack>>::new();
        for track in tracks {
            tracks_by_channel
                .entry(track.channel())
                .or_default()
                .push(track);
        }

        let live_object_count = objects.len();
        let viewer_drag_target_count = objects
            .iter()
            .filter(|object| object.live && object.viewer_draggable)
            .count();
        let click_indicate_count = objects
            .iter()
            .filter(|object| object.click_indicate.is_some())
            .count();
        let viewer_groups = Self::index_viewer_groups(&objects);
        let mut painter_order = (0..objects.len() as u32).collect::<Vec<_>>();
        painter_order.sort_by(|&a, &b| {
            objects[a as usize]
                .content
                .composed_source()
                .is_some()
                .cmp(&objects[b as usize].content.composed_source().is_some())
                .then_with(|| {
                    objects[a as usize]
                        .base_z_index
                        .partial_cmp(&objects[b as usize].base_z_index)
                        .unwrap()
                })
        });
        let mut painter_ranks = vec![None; objects.len()];
        for (rank, &index) in painter_order.iter().enumerate() {
            painter_ranks[index as usize] = Some(rank as u32);
        }
        let mut compiled = Self {
            audio_clips: Vec::new(),
            audio_end_time: None,
            family_order: (0..objects.len() as u32).collect(),
            family_ranks: (0..objects.len() as u32).map(Some).collect(),
            painter_order,
            painter_ranks,
            objects,
            live_object_count,
            click_indicate_count,
            viewer_drag_target_count,
            viewer_groups,
            tracks: tracks_by_channel,
            track_count,
            object_indices,
            retired_object_indices: BTreeMap::new(),
            inset_2d_views: BTreeMap::new(),
            composed_dependencies: Default::default(),
            track_locators,
            family_animation_plans: Vec::new(),
            family_animations: Vec::new(),
            graph_edge_dependencies: Vec::new(),
            graph_dependency_indices: HashMap::new(),
            free_graph_dependency_indices: Vec::new(),
            graph_owner_dependencies: HashMap::new(),
            graph_incident_dependencies: HashMap::new(),
            graph_dirty_dependencies: HashMap::new(),
            graph_authored_content: HashMap::new(),
            numeric_text_drivers: Vec::new(),
            spatial_anchor_groups: Vec::new(),
            spatial_anchor_group_indices: HashMap::new(),
            spatial_anchor_row_groups: HashMap::new(),
            spatial_anchor_bounds_row_groups: HashMap::new(),
            spatial_anchor_local_bounds: HashMap::new(),
            cairo_path_control_points: HashMap::new(),
            cairo_path_points_by_resource: CairoPathPointResourceCache::default(),
            resources: CompiledResources::default(),
        };
        compiled.rebuild_spatial_anchor_groups();
        compiled
            .rebuild_composed_dependencies()
            .map_err(CompileError::InvalidComposedSource)?;
        Ok(compiled)
    }

    /// Relations in the selected execution revision, ordered by display identity.
    /// A detached camera suppresses capture without discarding the authored link.
    pub fn inset_2d_views(&self) -> impl Iterator<Item = (ObjectId, CompiledInset2DView)> + '_ {
        self.inset_2d_views.iter().filter_map(|(&display, &view)| {
            (self.object_index(display).is_some() && self.object_index(view.camera_frame).is_some())
                .then_some((display, view))
        })
    }

    /// Stable compiled object slots. Retired slots remain in this slice and have `live == false`.
    pub fn objects(&self) -> &[CompiledObject] {
        &self.objects
    }

    pub const fn live_object_count(&self) -> usize {
        self.live_object_count
    }

    /// Resolve authored drag eligibility in the currently selected execution revision.
    fn index_viewer_groups(
        objects: &[CompiledObject],
    ) -> BTreeMap<SemanticNodeId, BTreeSet<ObjectId>> {
        let mut groups = BTreeMap::<_, BTreeSet<_>>::new();
        for object in objects {
            if let Some(group) = object.viewer_group.filter(|_| object.live) {
                groups.entry(group).or_default().insert(object.id);
            }
        }
        groups
    }

    pub fn viewer_group(&self, object: ObjectId) -> Option<SemanticNodeId> {
        let index = self.object_index(object)?;
        self.objects[index as usize].viewer_group
    }

    pub fn viewer_group_members(&self, group: SemanticNodeId) -> Option<&BTreeSet<ObjectId>> {
        self.viewer_groups.get(&group)
    }

    fn update_viewer_group(
        &mut self,
        object: ObjectId,
        old: Option<SemanticNodeId>,
        new: Option<SemanticNodeId>,
    ) {
        if old == new {
            return;
        }
        if let Some(group) = old {
            if let Some(members) = self.viewer_groups.get_mut(&group) {
                members.remove(&object);
                if members.is_empty() {
                    self.viewer_groups.remove(&group);
                }
            }
        }
        if let Some(group) = new {
            self.viewer_groups.entry(group).or_default().insert(object);
        }
    }

    pub fn viewer_draggable(&self, object: ObjectId) -> bool {
        self.object_index(object)
            .is_some_and(|index| self.objects[index as usize].viewer_draggable)
    }

    pub const fn has_viewer_drag_targets(&self) -> bool {
        self.viewer_drag_target_count != 0
    }

    /// Resolve the authored click action in the currently selected execution revision.
    /// Retired rows are excluded; visibility and driver admission remain runtime policy.
    pub fn click_indicate_binding(&self, object: ObjectId) -> Option<SemanticClickIndicate> {
        self.objects[self.object_index(object)? as usize]
            .click_indicate
            .as_deref()
            .copied()
    }

    /// Constant-time pointer-interest query over live compiled membership.
    pub const fn has_click_indicate_bindings(&self) -> bool {
        self.click_indicate_count != 0
    }

    /// Retired execution rows retained for same-identity re-entry or replay.
    pub fn retired_object_slot_count(&self) -> usize {
        self.retired_object_indices.len()
    }

    pub fn painter_order(&self) -> &[u32] {
        &self.painter_order
    }

    pub fn painter_position(&self, object: ObjectId) -> Option<usize> {
        let index = self.object_index(object)?;
        self.painter_rank(index).map(|rank| rank as usize)
    }

    pub fn painter_rank(&self, object_index: u32) -> Option<u32> {
        self.painter_ranks
            .get(object_index as usize)
            .copied()
            .flatten()
    }

    fn painter_reorder_changes(&self, object: ObjectId, before: Option<ObjectId>) -> bool {
        let Some(index) = self.object_index(object) else {
            return true;
        };
        let current = self.family_ranks[index as usize].expect("live family rank") as usize;
        let destination = match before {
            Some(anchor) if anchor == object => return false,
            Some(anchor) => {
                let Some(anchor) = self.object_index(anchor) else {
                    return true;
                };
                let rank = self.family_ranks[anchor as usize].expect("live family rank") as usize;
                rank - usize::from(current < rank)
            }
            None => self.family_order.len() - 1,
        };
        current != destination
    }

    /// Current semantic family traversal rank, used only as an equal-priority tie-breaker.
    pub fn family_rank(&self, index: u32) -> Option<u32> {
        self.family_ranks.get(index as usize).copied().flatten()
    }

    fn reposition_painter_row(&mut self, index: u32) {
        let range = reposition_order_row(
            &mut self.painter_order,
            &mut self.painter_ranks,
            index,
            |a, b| {
                self.objects[a as usize]
                    .content
                    .composed_source()
                    .is_some()
                    .cmp(&self.objects[b as usize].content.composed_source().is_some())
                    .then_with(|| {
                        self.objects[a as usize]
                            .base_z_index
                            .partial_cmp(&self.objects[b as usize].base_z_index)
                            .expect("validated finite priorities")
                    })
                    .then_with(|| self.family_ranks[a as usize].cmp(&self.family_ranks[b as usize]))
            },
        );
        for rank in range {
            let id = self.objects[self.painter_order[rank] as usize].id;
            self.refresh_prefix_rank(id, Some(rank));
        }
    }

    pub const fn resources(&self) -> &CompiledResources {
        &self.resources
    }

    pub fn family_animation_plans(&self) -> &[RetainedFamilyAnimationPlan] {
        &self.family_animation_plans
    }

    pub fn family_animations(&self) -> &[CompiledFamilyAnimationChannel] {
        &self.family_animations
    }

    pub fn graph_edge_dependencies(&self) -> &[CompiledGraphEdgeDependency] {
        &self.graph_edge_dependencies
    }

    pub fn graph_edge_dependency(&self, index: u32) -> Option<CompiledGraphEdgeDependency> {
        self.graph_edge_dependencies
            .get(index as usize)
            .copied()
            .filter(|dependency| dependency.is_live())
    }

    pub fn graph_dependencies_for_owner(&self, owner: ObjectId) -> &[u32] {
        self.graph_owner_dependencies
            .get(&owner)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn numeric_text_drivers(&self) -> &[CompiledNumericTextDriver] {
        &self.numeric_text_drivers
    }

    /// Return only the graph dependencies touching one compiled vertex row.
    pub fn incident_graph_dependencies(&self, vertex_index: u32) -> &[u32] {
        self.graph_incident_dependencies
            .get(&vertex_index)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Return graph dependencies invalidated by one changed effective row.
    ///
    /// Ordinary rows use the shared empty slice. Graph vertices remain O(degree);
    /// a designated Line or tip normally maps to exactly one dependency.
    pub fn graph_dependencies_for_changed_row(&self, object_index: u32) -> &[u32] {
        self.graph_dirty_dependencies
            .get(&object_index)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn raster_image_resources(&self) -> &impl RasterImageResourceLookup {
        &self.resources
    }

    pub fn video_rasters(
        &self,
    ) -> impl Iterator<Item = (RasterImageResourceHandle, &noon_core::VideoRasterResource)> {
        self.resources
            .images
            .iter()
            .filter_map(|(&handle, image)| image.video().map(|video| (handle, video)))
    }

    pub fn text_resources(&self) -> &impl TextResourceLookup {
        &self.resources
    }

    pub fn font_resources(&self) -> &impl FontResourceLookup {
        &self.resources
    }

    pub fn geometry_resources(&self) -> &impl GeometryResourceLookup {
        &self.resources
    }

    pub fn object_slot_is_live(&self, object_index: u32) -> bool {
        self.objects
            .get(object_index as usize)
            .is_some_and(|object| object.live)
    }

    /// Return the retained execution slot for a live or retired object identity.
    ///
    /// Structural publication uses this during preflight so a re-entering object
    /// can stage sparse runtime state against the slot that `CreateObject` will
    /// reactivate, without scanning or mutating the compiled scene.
    pub fn retained_object_index(&self, id: ObjectId) -> Option<u32> {
        self.object_indices
            .get(&id)
            .copied()
            .or_else(|| self.retired_object_indices.get(&id).copied())
    }

    pub fn object_id_at_slot(&self, object_index: u32) -> Option<ObjectId> {
        let object = self.objects.get(object_index as usize)?;
        object.live.then_some(object.id)
    }

    pub fn object_index_is_live(&self, object_index: u32) -> bool {
        self.objects
            .get(object_index as usize)
            .is_some_and(|object| object.live)
    }

    pub fn object_channels(&self, id: ObjectId) -> Vec<CompiledChannelKey> {
        let Some(object_index) = self.object_index(id) else {
            return Vec::new();
        };
        self.channels_for_object_index(object_index).collect()
    }

    pub fn track_object(&self, id: TrackId) -> Option<ObjectId> {
        let locator = self.track_locators.get(&id)?;
        self.object_id_at_slot(locator.object_index)
    }

    /// Snapshot tracks in deterministic runtime order. This compatibility accessor
    /// clones payloads; hot compiler/runtime paths should use `tracks_iter` or
    /// `channel_tracks` instead.
    pub fn tracks(&self) -> CompiledTracks<'_> {
        CompiledTracks {
            channels: &self.tracks,
        }
    }

    pub fn tracks_iter(&self) -> impl Iterator<Item = &CompiledTrack> {
        self.tracks.values().flat_map(|tracks| tracks.iter())
    }

    pub fn channels(&self) -> impl Iterator<Item = CompiledChannelKey> + '_ {
        self.tracks.keys().copied()
    }

    pub const fn track_count(&self) -> usize {
        self.track_count
    }

    pub fn track(&self, id: TrackId) -> Option<&CompiledTrack> {
        let locator = *self.track_locators.get(&id)?;
        let channel = locator.channel();
        let tracks = self.tracks.get(&channel)?;
        let position = tracks
            .binary_search_by(|track| compare_track_locator(track, locator))
            .ok()?;
        tracks.get(position)
    }

    pub fn object_index(&self, id: ObjectId) -> Option<u32> {
        self.object_indices.get(&id).copied()
    }

    pub fn channel_for_track(&self, id: TrackId) -> Option<CompiledChannelKey> {
        let locator = self.track_locators.get(&id)?;
        Some(locator.channel())
    }

    pub fn channel_tracks(&self, channel: CompiledChannelKey) -> &[CompiledTrack] {
        self.tracks.get(&channel).map_or(&[], Vec::as_slice)
    }

    pub fn has_channel(&self, channel: CompiledChannelKey) -> bool {
        self.tracks.contains_key(&channel)
    }

    pub fn channels_for_object_index(
        &self,
        object_index: u32,
    ) -> impl Iterator<Item = CompiledChannelKey> + '_ {
        let start = CompiledChannelKey::new(object_index, Property::Presence);
        // Enumerate the object prefix, including properties added after Morph.
        // Retirement and dynamic flags must include priority/effect channels.
        self.tracks
            .range(start..)
            .take_while(move |(channel, _)| channel.object_index == object_index)
            .map(|(channel, _)| *channel)
    }

    /// Enumerate only this object's channels for one property. The ordered
    /// prefix includes every attachment generation without scanning other rows.
    pub fn channels_for_object_property(
        &self,
        object_index: u32,
        property: Property,
    ) -> impl Iterator<Item = CompiledChannelKey> + '_ {
        self.tracks
            .range(CompiledChannelKey::new(object_index, property)..)
            .take_while(move |(channel, _)| {
                channel.object_index == object_index && channel.property == property
            })
            .map(|(channel, _)| *channel)
    }

    /// Validate a mutation transaction using only stable identity/channel metadata.
    /// Incoming track payloads are validated individually, but existing compiled
    /// scene payloads are never cloned.
    pub fn preflight_execution_transaction(
        &self,
        transaction: &ExecutionMutationTransaction,
    ) -> Result<CompiledTransactionPreflightStats, CompilePatchError> {
        transaction_preflight::preflight_transaction(self, transaction)
    }

    pub fn preflight_execution_transaction_with_resources(
        &self,
        transaction: &ExecutionMutationTransaction,
        additions: &CompiledResources,
    ) -> Result<CompiledTransactionPreflightStats, CompilePatchError> {
        transaction_preflight::preflight_transaction_with_resources(self, transaction, additions)
    }

    pub fn merge_prepared_resources(&mut self, additions: CompiledResources) {
        self.resources.merge(additions);
    }

    /// Validate append-only structural capacity before transaction-local semantic
    /// identities are promoted. Removed rows remain tombstones, so only appended
    /// objects affect this bound.
    pub fn preflight_object_appends(
        &self,
        additional_objects: usize,
    ) -> Result<(), CompilePatchError> {
        let count = self
            .objects
            .len()
            .checked_add(additional_objects)
            .ok_or(CompilePatchError::TooManyObjects(usize::MAX))?;
        if count != 0 && u32::try_from(count - 1).is_err() {
            return Err(CompilePatchError::TooManyObjects(count));
        }
        Ok(())
    }

    pub(crate) fn require_continuous_paint_source(
        &self,
        index: u32,
        supported: FillProfile,
    ) -> Result<(), CompilePatchError> {
        if FillProfile::required(self.objects[index as usize].fill_paint.as_deref()) > supported
            || (supported < FillProfile::Continuous
                && self
                    .channel_tracks(CompiledChannelKey::new(index, Property::Fill))
                    .iter()
                    .any(|track| matches!(track.values, TrackValues::Paint { .. })))
        {
            return Err(CompilePatchError::InvalidTrack(
                TimelineError::InvalidPaintValues,
            ));
        }
        Ok(())
    }

    pub fn apply_execution_patch(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<(), CompilePatchError> {
        self.apply_execution_patch_with_stats(patch).map(|_| ())
    }

    /// Whether a preflighted patch changes the current executable projection.
    ///
    /// This compares only the addressed object/track. Callers must still preflight
    /// the complete transaction, including redundant writes, before skipping work.
    pub fn patch_changes_execution(&self, patch: &ExecutionPatch) -> bool {
        match patch {
            ExecutionPatch::SetContent {
                object,
                content,
                text_bounds,
            } => self.object_index(*object).is_none_or(|index| {
                let existing = &self.objects[index as usize];
                let authored = self
                    .graph_authored_content
                    .get(&index)
                    .unwrap_or(&existing.content);
                authored != content || existing.text_bounds != *text_bounds
            }),
            ExecutionPatch::SetTransform { object, transform } => {
                self.object_index(*object).is_none_or(|index| {
                    self.objects[index as usize].spatial.is_some()
                        || self.objects[index as usize].base_transform != *transform
                })
            }
            ExecutionPatch::SetSemanticTransform { object, transform } => {
                self.object_index(*object).is_none_or(|index| {
                    lower_semantic_transform_patch(
                        *object,
                        self.objects[index as usize].spatial.as_deref(),
                        *transform,
                    )
                    .is_none_or(|(base, spatial)| {
                        self.objects[index as usize].base_transform != base
                            || self.objects[index as usize].spatial.as_deref() != spatial.as_ref()
                    })
                })
            }
            ExecutionPatch::SetSpatialState {
                object,
                base_transform,
                spatial,
            } => self.object_index(*object).is_none_or(|index| {
                self.objects[index as usize].base_transform != *base_transform
                    || self.objects[index as usize].spatial.as_deref() != spatial.as_ref()
            }),
            ExecutionPatch::SetZIndex { object, value } => self
                .object_index(*object)
                .is_none_or(|index| self.objects[index as usize].base_z_index != *value),
            ExecutionPatch::SetDrawEnabled { object, enabled } => self
                .object_index(*object)
                .is_none_or(|index| self.objects[index as usize].draw_enabled != *enabled),
            ExecutionPatch::SetViewerGroup { object, group } => self
                .object_index(*object)
                .is_none_or(|index| self.objects[index as usize].viewer_group != *group),
            ExecutionPatch::SetViewerDraggable { object, enabled } => self
                .object_index(*object)
                .is_none_or(|index| self.objects[index as usize].viewer_draggable != *enabled),
            ExecutionPatch::SetClickIndicate { object, binding } => {
                self.object_index(*object).is_none_or(|index| {
                    self.objects[index as usize]
                        .click_indicate
                        .as_deref()
                        .copied()
                        != *binding
                })
            }
            ExecutionPatch::SetViewColorProfile { object, profile } => {
                self.object_index(*object).is_none_or(|index| {
                    self.objects[index as usize].view_color_profile != Some(*profile)
                })
            }
            ExecutionPatch::SetStyle {
                object,
                style,
                fill_paint,
            } => self.object_index(*object).is_none_or(|index| {
                self.objects[index as usize].base_style != *style
                    || self.objects[index as usize].fill_paint != *fill_paint
            }),
            ExecutionPatch::SetEffects { object, effects } => {
                self.object_index(*object).is_none_or(|index| {
                    self.objects[index as usize].effects.as_deref() != Some(effects.as_ref())
                })
            }
            ExecutionPatch::SetEffectStack {
                object,
                expected,
                effects,
            } => {
                self.object_index(*object).is_none_or(|index| {
                    // Invalid redundant changes must still reach validation. Only
                    // the exact absent -> absent case is an idempotent no-op.
                    let previous = self.objects[index as usize].effects.as_deref();
                    effect_attachment::validate_change(
                        *object,
                        previous,
                        expected,
                        effects.as_deref(),
                    )
                    .is_err()
                        || previous.is_some()
                        || effects.is_some()
                })
            }
            ExecutionPatch::SetInset2DView { object, view } => {
                self.object_index(*object).is_none()
                    || self.inset_2d_views.get(object) != view.as_ref()
            }
            ExecutionPatch::ReplaceTrack(track) => self.track(track.id).is_none_or(|existing| {
                self.object_index(track.object) != Some(existing.object_index)
                    || existing.property != track.property
                    || existing.values != track.values
                    || existing.timing != track.timing
                    || existing.time_map != track.time_map
            }),
            ExecutionPatch::ReconcileTrack { track, .. } => self
                .track(*track)
                .is_none_or(|existing| !existing.reconciled),
            ExecutionPatch::ReorderObject { object, before } => {
                self.painter_reorder_changes(*object, *before)
            }
            ExecutionPatch::SetGraphDependencies {
                owner,
                dependencies,
            } => self.graph_dependencies_patch_changes(*owner, dependencies),
            ExecutionPatch::SetSpatialAnchorGroupBoundsMembers {
                anchor_family,
                members,
            } => {
                let mut next = members
                    .iter()
                    .filter_map(|member| self.object_index(*member))
                    .collect::<Vec<_>>();
                next.sort_unstable();
                self.spatial_anchor_group_for_anchor(*anchor_family)
                    .is_some_and(|group| self.spatial_anchor_group_bounds_members(group) != next)
            }
            ExecutionPatch::CreateObject(_)
            | ExecutionPatch::RemoveObject(_)
            | ExecutionPatch::AddTrack(_)
            | ExecutionPatch::AddFamilyAnimation(_)
            | ExecutionPatch::RemoveTrack(_) => true,
        }
    }

    pub fn apply_execution_patch_with_stats(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<CompiledPatchStats, CompilePatchError> {
        self.preflight_composed_mutations(std::slice::from_ref(patch))?;
        self.commit_preflighted_execution_patch_with_stats(patch)
    }

    /// Internal commit lane after the caller validated the complete transaction.
    /// In particular, composed references may name rows installed later in that
    /// same atomic publication. Ordinary per-patch payload checks still apply.
    #[doc(hidden)]
    pub fn commit_preflighted_execution_patch_with_stats(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<CompiledPatchStats, CompilePatchError> {
        let owner = match patch {
            ExecutionPatch::CreateObject(row) => Some(row.id),
            ExecutionPatch::RemoveObject(id)
            | ExecutionPatch::SetContent { object: id, .. }
            | ExecutionPatch::SetEffects { object: id, .. }
            | ExecutionPatch::SetEffectStack { object: id, .. }
            | ExecutionPatch::SetSpatialState { object: id, .. }
            | ExecutionPatch::SetSemanticTransform { object: id, .. }
            | ExecutionPatch::SetDrawEnabled { object: id, .. } => Some(*id),
            _ => None,
        };
        let previous = owner.and_then(|id| self.composed_plan(id));
        let stats = self.apply_execution_patch_inner(patch)?;
        if let Some(owner) = owner {
            self.update_composed_dependency(owner, previous);
        }
        Ok(stats)
    }

    fn apply_execution_patch_inner(
        &mut self,
        patch: &ExecutionPatch,
    ) -> Result<CompiledPatchStats, CompilePatchError> {
        let mut stats = CompiledPatchStats::default();
        match patch {
            ExecutionPatch::CreateObject(object) => {
                if self.object_indices.contains_key(&object.id) {
                    return Err(CompilePatchError::DuplicateObject(object.id));
                }
                validate_compiled_object(object)?;
                validate_execution_paint_resources(
                    &self.resources,
                    None,
                    object.fill_paint.as_deref(),
                )?;
                validate_execution_content_resource(
                    &self.resources,
                    None,
                    object.id,
                    &object.content,
                    object.text_bounds,
                )?;
                let mut object = object.clone();
                object.dynamic = DynamicProperties::default();
                object.live = true;
                if let Some(index) = self.retired_object_indices.remove(&object.id) {
                    self.click_indicate_count += usize::from(object.click_indicate.is_some());
                    self.viewer_drag_target_count += usize::from(object.viewer_draggable);
                    self.update_viewer_group(object.id, None, object.viewer_group);
                    self.objects[index as usize] = object;
                    let spatial = self.objects[index as usize].spatial.as_deref().cloned();
                    self.update_spatial_anchor_group(index, None, spatial.as_ref());
                    self.refresh_cairo_path_control_points(index);
                    self.object_indices
                        .insert(self.objects[index as usize].id, index);
                    self.live_object_count += 1;
                    self.family_order.push(index);
                    self.family_ranks[index as usize] = Some(self.family_order.len() as u32 - 1);
                    self.painter_order.push(index);
                    self.painter_ranks[index as usize] = Some(self.painter_order.len() as u32 - 1);
                    self.reposition_painter_row(index);
                    stats.object_slots_reactivated = 1;
                    return Ok(stats);
                }
                let index = u32::try_from(self.objects.len())
                    .map_err(|_| CompilePatchError::TooManyObjects(self.objects.len()))?;
                self.click_indicate_count += usize::from(object.click_indicate.is_some());
                self.viewer_drag_target_count += usize::from(object.viewer_draggable);
                self.object_indices.insert(object.id, index);
                self.update_viewer_group(object.id, None, object.viewer_group);
                self.objects.push(object);
                let spatial = self.objects[index as usize].spatial.as_deref().cloned();
                self.update_spatial_anchor_group(index, None, spatial.as_ref());
                self.refresh_cairo_path_control_points(index);
                self.live_object_count += 1;
                self.family_order.push(index);
                self.family_ranks
                    .push(Some(self.family_order.len() as u32 - 1));
                self.painter_order.push(index);
                self.painter_ranks
                    .push(Some(self.painter_order.len() as u32 - 1));
                self.reposition_painter_row(index);
                stats.object_slots_appended = 1;
            }
            ExecutionPatch::RemoveObject(id) => {
                let index = self
                    .object_index(*id)
                    .ok_or(CompilePatchError::UnknownObject(*id))?;
                let previous = self.objects[index as usize].spatial.as_deref().cloned();
                self.update_spatial_anchor_group(index, previous.as_ref(), None);
                self.graph_authored_content.remove(&index);
                self.inset_2d_views.remove(id);
                let channels: Vec<_> = self.channels_for_object_index(index).collect();
                for channel in channels {
                    if let Some(removed) = self.tracks.remove(&channel) {
                        self.track_count -= removed.len();
                        for track in removed {
                            self.track_locators.remove(&track.id);
                            stats.track_locators_removed += 1;
                        }
                    }
                }

                self.update_viewer_group(*id, self.objects[index as usize].viewer_group, None);
                let object = &mut self.objects[index as usize];
                debug_assert!(object.live);
                self.click_indicate_count -= usize::from(object.click_indicate.is_some());
                self.viewer_drag_target_count -= usize::from(object.viewer_draggable);
                object.live = false;
                object.dynamic = DynamicProperties::default();
                self.refresh_cairo_path_control_points(index);
                self.object_indices.remove(id);
                self.retired_object_indices.insert(*id, index);
                self.live_object_count -= 1;
                let painter_position = self.painter_ranks[index as usize]
                    .take()
                    .expect("live object has one painter rank")
                    as usize;
                self.painter_order.remove(painter_position);
                for rank in painter_position..self.painter_order.len() {
                    self.painter_ranks[self.painter_order[rank] as usize] = Some(rank as u32);
                    self.refresh_prefix_rank(
                        self.objects[self.painter_order[rank] as usize].id,
                        Some(rank),
                    );
                }
                let family_position = self.family_ranks[index as usize]
                    .take()
                    .expect("live family rank") as usize;
                self.family_order.remove(family_position);
                for rank in family_position..self.family_order.len() {
                    self.family_ranks[self.family_order[rank] as usize] = Some(rank as u32);
                }
                stats.object_slots_retired = 1;
                // No unrelated object or track payload changes storage location.
                stats.object_indices_rewritten = 0;
                stats.track_object_indices_rewritten = 0;
                stats.unrelated_track_slots_shifted = 0;
            }
            ExecutionPatch::ReorderObject { object, before } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                let before_index = before
                    .map(|before| {
                        self.object_index(before)
                            .ok_or(CompilePatchError::UnknownObject(before))
                    })
                    .transpose()?;
                if before_index == Some(index) {
                    return Ok(stats);
                }
                let position =
                    self.family_ranks[index as usize].expect("live family rank") as usize;
                let destination = before_index.map_or(self.family_order.len() - 1, |anchor| {
                    let rank =
                        self.family_ranks[anchor as usize].expect("live family rank") as usize;
                    rank - usize::from(position < rank)
                });
                move_order_row(
                    &mut self.family_order,
                    &mut self.family_ranks,
                    position,
                    destination,
                );
                self.reposition_painter_row(index);
            }
            ExecutionPatch::SetDrawEnabled { object, enabled } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                self.objects[index as usize].draw_enabled = *enabled;
            }
            ExecutionPatch::SetViewerGroup { object, group } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?
                    as usize;
                let previous = self.objects[index].viewer_group;
                self.update_viewer_group(*object, previous, *group);
                self.objects[index].viewer_group = *group;
            }
            ExecutionPatch::SetViewerDraggable { object, enabled } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?
                    as usize;
                let row = &mut self.objects[index];
                self.viewer_drag_target_count -= usize::from(row.viewer_draggable);
                self.viewer_drag_target_count += usize::from(*enabled);
                row.viewer_draggable = *enabled;
            }
            ExecutionPatch::SetClickIndicate { object, binding } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?
                    as usize;
                validate_click_indicate_binding(
                    *object,
                    is_click_indicate_target(&self.objects[index].content),
                    binding.as_ref(),
                )?;
                let row = &mut self.objects[index];
                self.click_indicate_count -= usize::from(row.click_indicate.is_some());
                self.click_indicate_count += usize::from(binding.is_some());
                row.click_indicate = binding.map(Arc::new);
            }
            ExecutionPatch::SetZIndex { object, value } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                validate_z_index(*object, *value)?;
                self.objects[index as usize].base_z_index = *value;
                self.reposition_painter_row(index);
            }
            ExecutionPatch::SetContent {
                object,
                content,
                text_bounds,
            } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                validate_execution_content(*object, content, *text_bounds)?;
                validate_click_indicate_binding(
                    *object,
                    is_click_indicate_target(content),
                    self.objects[index as usize].click_indicate.as_deref(),
                )?;
                validate_execution_content_resource(
                    &self.resources,
                    None,
                    *object,
                    content,
                    *text_bounds,
                )?;
                self.require_continuous_paint_source(
                    index,
                    FillProfile::supported(
                        continuous_fill_content_supported(content),
                        self.objects[index as usize].spatial.as_deref(),
                    ),
                )?;
                let geometry =
                    CompiledSpatialDrawKind::for_geometry(content, &self.resources, None);
                let spatial_reveal = self.objects[index as usize]
                    .spatial
                    .as_deref()
                    .is_some_and(|s| s.loses_reveal_on_replacement(geometry));
                for property in [Property::Transform, Property::Morph]
                    .into_iter()
                    .chain(spatial_reveal.then_some(Property::Reveal))
                {
                    let channel = CompiledChannelKey::new(index, property);
                    if let Some(track) = self
                        .channel_tracks(channel)
                        .iter()
                        .find(|track| !track.reconciled)
                    {
                        return Err(CompilePatchError::ContentReplacementHasGeometryDriver {
                            object: *object,
                            track: track.id,
                            property,
                        });
                    }
                }
                if let Some(derived) = self.graph_execution_content_for_row(index) {
                    self.graph_authored_content.insert(index, content.clone());
                    self.objects[index as usize].content = derived;
                } else {
                    self.graph_authored_content.remove(&index);
                    self.objects[index as usize].content = content.clone();
                }
                if let Some(spatial) = self.objects[index as usize].spatial.as_deref_mut() {
                    spatial.update_mesh_kind(geometry);
                }
                self.objects[index as usize].text_bounds = *text_bounds;
                self.refresh_cairo_path_control_points(index);
                let spatial = self.objects[index as usize].spatial.as_deref().cloned();
                if spatial.as_ref().is_some_and(|spatial| {
                    spatial.composition_domain
                        == noon_core::SemanticSpatialCompositionDomain::FixedOrientation
                }) || self.spatial_anchor_bounds_row_groups.contains_key(&index)
                {
                    let bounds = self.spatial_anchor_local_bounds_for(index as usize);
                    self.spatial_anchor_local_bounds.insert(index, bounds);
                }
            }
            ExecutionPatch::SetTransform { object, transform } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                if self.objects[index as usize].spatial.is_some() {
                    return Err(CompilePatchError::InvalidObjectState {
                        object: *object,
                        field: ObjectStateField::Transform,
                    });
                }
                validate_transform(*object, *transform).map_err(map_object_state_error)?;
                self.objects[index as usize].base_transform = *transform;
            }
            ExecutionPatch::SetSemanticTransform { object, transform } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                let (base_transform, spatial) = lower_semantic_transform_patch(
                    *object,
                    self.objects[index as usize].spatial.as_deref(),
                    *transform,
                )
                .ok_or(CompilePatchError::InvalidObjectState {
                    object: *object,
                    field: ObjectStateField::Transform,
                })?;
                self.require_continuous_paint_source(
                    index,
                    FillProfile::supported(
                        continuous_fill_content_supported(&self.objects[index as usize].content),
                        spatial.as_ref(),
                    ),
                )?;
                let previous = self.objects[index as usize].spatial.as_deref().cloned();
                self.update_spatial_anchor_group(index, previous.as_ref(), spatial.as_ref());
                self.objects[index as usize].base_transform = base_transform;
                self.objects[index as usize].spatial = spatial.map(Box::new);
                self.refresh_cairo_path_control_points(index);
            }
            ExecutionPatch::SetSpatialState {
                object,
                base_transform,
                spatial,
            } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                validate_transform(*object, *base_transform).map_err(map_object_state_error)?;
                if !valid_compiled_spatial(spatial.as_ref()) {
                    return Err(CompilePatchError::InvalidObjectState {
                        object: *object,
                        field: ObjectStateField::Transform,
                    });
                }
                self.require_continuous_paint_source(
                    index,
                    FillProfile::supported(
                        continuous_fill_content_supported(&self.objects[index as usize].content),
                        spatial.as_ref(),
                    ),
                )?;
                let kind = CompiledSpatialDrawKind::for_geometry(
                    &self.objects[index as usize].content,
                    &self.resources,
                    None,
                )
                .unwrap_or(CompiledSpatialDrawKind::Planar);
                if spatial
                    .as_ref()
                    .is_some_and(|spatial| spatial.draw_kind != kind)
                    || (kind.is_mesh() && spatial.is_none())
                {
                    return Err(CompilePatchError::InvalidObjectState {
                        object: *object,
                        field: ObjectStateField::Transform,
                    });
                }
                const SPATIAL_CHANNELS: [Property; 15] = [
                    Property::Presence,
                    Property::ZIndex,
                    Property::Transform,
                    Property::WorldTransform,
                    Property::CameraProfile,
                    Property::Position,
                    Property::Rotation,
                    Property::Scale,
                    Property::Fill,
                    Property::Stroke,
                    Property::StrokeWidth,
                    Property::Opacity,
                    Property::Appearance,
                    Property::Reveal,
                    Property::Morph,
                ];
                if SPATIAL_CHANNELS.into_iter().any(|property| {
                    self.channel_tracks(CompiledChannelKey::new(index, property))
                        .iter()
                        .any(|track| {
                            !valid_compiled_track_for_spatial(
                                track.property,
                                &track.values,
                                spatial.as_ref(),
                                self.objects[index as usize].content.geometry().is_some(),
                            )
                        })
                }) {
                    return Err(CompilePatchError::InvalidObjectState {
                        object: *object,
                        field: ObjectStateField::Transform,
                    });
                }
                let previous = self.objects[index as usize].spatial.as_deref().cloned();
                self.update_spatial_anchor_group(index, previous.as_ref(), spatial.as_ref());
                let compiled = &mut self.objects[index as usize];
                compiled.base_transform = *base_transform;
                match spatial {
                    Some(next) => {
                        if let Some(current) = compiled.spatial.as_deref_mut() {
                            *current = next.clone();
                        } else {
                            compiled.spatial = Some(Box::new(next.clone()));
                        }
                    }
                    None => compiled.spatial = None,
                }
                self.refresh_cairo_path_control_points(index);
            }
            ExecutionPatch::SetViewColorProfile { object, profile } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                if self.objects[index as usize].view_color_profile.is_none() {
                    return Err(CompilePatchError::InvalidObjectState {
                        object: *object,
                        field: ObjectStateField::Style,
                    });
                }
                self.objects[index as usize].view_color_profile = Some(*profile);
            }
            ExecutionPatch::SetStyle {
                object,
                style,
                fill_paint,
            } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                validate_style(*object, *style).map_err(map_object_state_error)?;
                execution_patch::validate_fill_paint(*object, fill_paint.as_deref())?;
                validate_execution_paint_resources(&self.resources, None, fill_paint.as_deref())?;
                let source = &self.objects[index as usize];
                if FillProfile::required(fill_paint.as_deref())
                    > FillProfile::supported(
                        continuous_fill_content_supported(&source.content),
                        source.spatial.as_deref(),
                    )
                {
                    return Err(CompilePatchError::InvalidTrack(
                        TimelineError::InvalidPaintValues,
                    ));
                }
                self.objects[index as usize].base_style = *style;
                self.objects[index as usize].fill_paint = fill_paint.clone();
            }
            ExecutionPatch::SetEffects { object, effects } => {
                let index = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                execution_patch::validate_effect_values(
                    *object,
                    self.objects[index as usize].effects.as_deref(),
                    effects,
                )?;
                self.objects[index as usize].effects = Some(Arc::clone(effects));
            }
            ExecutionPatch::SetEffectStack {
                object,
                expected,
                effects,
            } => {
                self.apply_effect_stack(*object, expected, effects.clone(), &mut stats)?;
            }
            ExecutionPatch::SetInset2DView { object, view } => {
                if self.object_index(*object).is_none() {
                    return Err(CompilePatchError::UnknownObject(*object));
                }
                if view.is_some_and(|view| view.camera_frame == *object) {
                    return Err(CompilePatchError::InvalidInset2DView(*object));
                }
                if let Some(view) = view {
                    self.inset_2d_views.insert(*object, *view);
                } else {
                    self.inset_2d_views.remove(object);
                }
            }
            ExecutionPatch::SetGraphDependencies {
                owner,
                dependencies,
            } => self.apply_graph_dependencies(*owner, dependencies)?,
            ExecutionPatch::SetSpatialAnchorGroupBoundsMembers {
                anchor_family,
                members,
            } => {
                let indices = members
                    .iter()
                    .filter_map(|member| self.object_index(*member))
                    .collect::<Vec<_>>();
                if self
                    .spatial_anchor_group_for_anchor(*anchor_family)
                    .is_some()
                {
                    self.set_spatial_anchor_group_bounds_members(*anchor_family, &indices);
                }
            }
            ExecutionPatch::AddTrack(track) => {
                if self.track_locators.contains_key(&track.id) {
                    return Err(CompilePatchError::DuplicateTrack(track.id));
                }
                let compiled = self.compile_patch_track(track)?;
                stats.presence_tracks_inspected +=
                    self.validate_presence_edit(None, Some(&compiled))?;
                let locator = CompiledTrackLocator::from_track(&compiled);
                let channel = locator.channel();
                let channel_tracks = self.tracks.entry(channel).or_default();
                let position = track_insertion_position(channel_tracks, &compiled);
                stats.dense_track_slots_shifted = channel_tracks.len().saturating_sub(position);
                stats.unrelated_track_slots_shifted = 0;
                channel_tracks.insert(position, compiled);
                self.track_count += 1;
                self.track_locators.insert(track.id, locator);
                self.objects[locator.object_index as usize]
                    .dynamic
                    .mark(locator.property);
            }
            ExecutionPatch::AddFamilyAnimation(animation) => {
                let object_index = self
                    .object_index(animation.target)
                    .ok_or(CompilePatchError::UnknownObject(animation.target))?;
                animation
                    .spec
                    .validate()
                    .map_err(|_| CompilePatchError::InvalidFamilyAnimation)?;
                animation
                    .time_map
                    .validate()
                    .map_err(|_| CompilePatchError::InvalidFamilyAnimation)?;
                let plan_index = u32::try_from(self.family_animation_plans.len())
                    .map_err(|_| CompilePatchError::TooManyFamilyAnimations)?;
                self.family_animation_plans.push(animation.plan.clone());
                self.family_animations.push(CompiledFamilyAnimationChannel {
                    target: animation.target,
                    object_index,
                    plan_index,
                    spec: animation.spec,
                    time_map: animation.time_map.clone(),
                });
            }
            ExecutionPatch::ReplaceTrack(track) => {
                let old_locator = self
                    .track_locators
                    .get(&track.id)
                    .copied()
                    .ok_or(CompilePatchError::UnknownTrack(track.id))?;
                let old_channel = old_locator.channel();
                let old_position = self.track_position(old_locator);
                let compiled = self.compile_patch_track(track)?;
                stats.presence_tracks_inspected +=
                    self.validate_presence_edit(Some(track.id), Some(&compiled))?;

                let remove_channel = {
                    let old_tracks = self
                        .tracks
                        .get_mut(&old_channel)
                        .expect("track locator channel must exist");
                    stats.dense_track_slots_shifted +=
                        old_tracks.len().saturating_sub(old_position + 1);
                    old_tracks.remove(old_position);
                    old_tracks.is_empty()
                };
                if remove_channel {
                    self.tracks.remove(&old_channel);
                }

                let new_locator = CompiledTrackLocator::from_track(&compiled);
                let new_channel = new_locator.channel();
                let new_tracks = self.tracks.entry(new_channel).or_default();
                let new_position = track_insertion_position(new_tracks, &compiled);
                stats.dense_track_slots_shifted += new_tracks.len().saturating_sub(new_position);
                stats.unrelated_track_slots_shifted = 0;
                new_tracks.insert(new_position, compiled);
                self.track_locators.insert(track.id, new_locator);
                self.recompute_dynamic_for_objects(
                    &[old_locator.object_index, new_locator.object_index],
                    &mut stats,
                );
            }
            ExecutionPatch::RemoveTrack(id) => {
                let old_locator = self
                    .track_locators
                    .get(id)
                    .copied()
                    .ok_or(CompilePatchError::UnknownTrack(*id))?;
                stats.presence_tracks_inspected += self.validate_presence_edit(Some(*id), None)?;
                let channel = old_locator.channel();
                let position = self.track_position(old_locator);
                let remove_channel = {
                    let tracks = self
                        .tracks
                        .get_mut(&channel)
                        .expect("track locator channel must exist");
                    stats.dense_track_slots_shifted = tracks.len().saturating_sub(position + 1);
                    tracks.remove(position);
                    tracks.is_empty()
                };
                if remove_channel {
                    self.tracks.remove(&channel);
                }
                self.track_count -= 1;
                stats.unrelated_track_slots_shifted = 0;
                self.track_locators.remove(id);
                self.recompute_dynamic_for_objects(&[old_locator.object_index], &mut stats);
            }
            ExecutionPatch::ReconcileTrack {
                track,
                object,
                property,
                end_time,
            } => {
                let locator = self
                    .track_locators
                    .get(track)
                    .copied()
                    .ok_or(CompilePatchError::UnknownTrack(*track))?;
                let position = self.track_position(locator);
                let channel = locator.channel();
                let compiled = &self.tracks[&channel][position];
                if compiled.reconciled {
                    return Err(CompilePatchError::TrackAlreadyReconciled(*track));
                }
                let actual_object = self
                    .object_index(*object)
                    .ok_or(CompilePatchError::UnknownObject(*object))?;
                let actual_end = compiled.timing.start_time + compiled.timing.duration;
                if actual_object != locator.object_index
                    || *property != locator.property
                    || actual_end.total_cmp(end_time) != std::cmp::Ordering::Equal
                {
                    return Err(CompilePatchError::TrackReconciliationMismatch(*track));
                }
                if (compiled.timing.duration <= 0.0 && compiled.property != Property::ZIndex)
                    || !matches!(
                        compiled.property,
                        Property::Position
                            | Property::Rotation
                            | Property::Scale
                            | Property::Fill
                            | Property::Stroke
                            | Property::StrokeWidth
                            | Property::Emission
                            | Property::StrokeFlow
                            | Property::Opacity
                            | Property::Appearance
                            | Property::Reveal
                            | Property::Morph
                            | Property::WorldTransform
                            | Property::CameraProfile
                            | Property::ZIndex
                            | Property::EffectColor
                            | Property::EffectRadius
                            | Property::EffectIntensity
                            | Property::EffectThreshold
                            | Property::EffectOffset
                            | Property::EffectProgress
                            | Property::EffectSoftness
                            | Property::EffectSize
                            | Property::EffectShader(_)
                            | Property::EffectSeed
                    )
                {
                    return Err(CompilePatchError::UnsupportedTrackReconciliation(*track));
                }
                for other in &self.tracks[&channel] {
                    if other.id == *track {
                        continue;
                    }
                    let (compiled_start, compiled_end) =
                        continuous_time_map_interval(compiled.timing, &compiled.time_map)
                            .expect("compiled track has a valid composition time map");
                    let (other_start, other_end) =
                        continuous_time_map_interval(other.timing, &other.time_map)
                            .expect("compiled track has a valid composition time map");
                    if compiled_start < other_end && other_start < compiled_end {
                        return Err(CompilePatchError::OverlappingTrackReconciliation {
                            track: *track,
                            other: other.id,
                        });
                    }
                }
                let compiled = &mut self
                    .tracks
                    .get_mut(&channel)
                    .expect("track locator channel must exist")[position];
                compiled.reconciled = true;
                stats.tracks_reconciled = 1;
            }
        }
        Ok(stats)
    }

    fn compile_patch_track(
        &self,
        track: &TrackDefinition,
    ) -> Result<CompiledTrack, CompilePatchError> {
        validate_execution_paint_track_resources(&self.resources, None, &track.values)?;
        let object_index = self
            .object_index(track.object)
            .ok_or(CompilePatchError::UnknownObject(track.object))?;
        validate_track_definition(track).map_err(CompilePatchError::InvalidTrack)?;
        validate_effect_track(track, &self.objects[object_index as usize])
            .map_err(CompilePatchError::InvalidTrack)?;
        validate_paint_track(track, &self.objects[object_index as usize])
            .map_err(CompilePatchError::InvalidTrack)?;
        let object = &self.objects[object_index as usize];
        if !valid_track_for_spatial(
            track,
            object.spatial.as_deref(),
            object.content.geometry().is_some(),
        ) {
            return Err(CompilePatchError::InvalidTrack(
                noon_core::TimelineError::InvalidWorldTransformValues,
            ));
        }
        reject_geometry_track_on_text(&self.objects[object_index as usize], track).map_err(
            |(track, property)| CompilePatchError::GeometryTrackTargetsText { track, property },
        )?;
        compile_track(track, object_index).map_err(|error| compile_patch_error(track.id, error))
    }

    fn track_position(&self, locator: CompiledTrackLocator) -> usize {
        let channel = locator.channel();
        self.channel_tracks(channel)
            .binary_search_by(|track| compare_track_locator(track, locator))
            .expect("track locator index must match channel-local sorted storage")
    }

    fn validate_presence_edit(
        &self,
        excluded: Option<TrackId>,
        candidate: Option<&CompiledTrack>,
    ) -> Result<usize, CompilePatchError> {
        let mut affected_objects = Vec::with_capacity(2);
        if let Some(id) = excluded {
            let locator = self
                .track_locators
                .get(&id)
                .copied()
                .expect("excluded track was resolved before presence validation");
            if locator.property == Property::Presence {
                affected_objects.push(locator.object_index);
            }
        }
        if let Some(track) = candidate {
            if track.property == Property::Presence
                && !affected_objects.contains(&track.object_index)
            {
                affected_objects.push(track.object_index);
            }
        }

        let mut inspected = 0;
        for object_index in affected_objects {
            let mut events = Vec::new();
            let presence_channel = CompiledChannelKey::new(object_index, Property::Presence);
            for track in self.channel_tracks(presence_channel) {
                if excluded == Some(track.id) {
                    continue;
                }
                let TrackValues::Bool { from, to } = track.values else {
                    unreachable!("validated Presence track must contain bool values");
                };
                events.push((track.timing.start_time, track.id, from, to));
                inspected += 1;
            }
            if let Some(track) = candidate.filter(|track| {
                track.object_index == object_index && track.property == Property::Presence
            }) {
                let TrackValues::Bool { from, to } = track.values else {
                    unreachable!("validated Presence track must contain bool values");
                };
                events.push((track.timing.start_time, track.id, from, to));
                inspected += 1;
            }
            events.sort_by(|left, right| {
                left.0
                    .total_cmp(&right.0)
                    .then_with(|| left.1.cmp(&right.1))
            });
            for pair in events.windows(2) {
                if pair[0].3 != pair[1].2 {
                    return Err(CompilePatchError::DiscontinuousPresence {
                        previous: pair[0].1,
                        next: pair[1].1,
                    });
                }
            }
        }
        Ok(inspected)
    }

    fn recompute_dynamic_for_objects(
        &mut self,
        object_indices: &[u32],
        stats: &mut CompiledPatchStats,
    ) {
        let mut unique = Vec::with_capacity(object_indices.len());
        for object_index in object_indices.iter().copied() {
            if !unique.contains(&object_index) {
                unique.push(object_index);
            }
        }
        for object_index in unique {
            let mut dynamic = DynamicProperties::default();
            let channels: Vec<_> = self.channels_for_object_index(object_index).collect();
            for channel in channels {
                for track in self.channel_tracks(channel) {
                    dynamic.mark(track.property);
                    stats.dynamic_tracks_inspected += 1;
                }
            }
            self.objects[object_index as usize].dynamic = dynamic;
            stats.dynamic_objects_recomputed += 1;
        }
    }
}

fn reject_geometry_track_on_text(
    object: &CompiledObject,
    track: &TrackDefinition,
) -> Result<(), (TrackId, Property)> {
    if object.text().is_some() && matches!(track.property, Property::Transform | Property::Morph) {
        return Err((track.id, track.property));
    }
    Ok(())
}

/// Static fill compatibility shared by full compilation and incremental patches.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FillProfile {
    Solid,
    Image,
    Continuous,
}

impl FillProfile {
    fn required(paint: Option<&noon_core::SemanticPaint>) -> Self {
        match paint {
            None | Some(noon_core::SemanticPaint::Solid(_)) => Self::Solid,
            Some(noon_core::SemanticPaint::Image(_)) => Self::Image,
            Some(_) => Self::Continuous,
        }
    }

    fn supported(has_area: bool, spatial: Option<&CompiledSpatialState>) -> Self {
        if !has_area {
            return Self::Solid;
        }
        match spatial {
            None => Self::Continuous,
            Some(s)
                if s.draw_kind.is_mesh()
                    && matches!(
                        s.material,
                        noon_core::SemanticSpatialMaterial::Unlit
                            | noon_core::SemanticSpatialMaterial::PointLit
                    ) =>
            {
                Self::Image
            }
            _ => Self::Solid,
        }
    }
}

pub(crate) fn continuous_fill_content_supported(content: &ObjectContentRef) -> bool {
    match content.geometry() {
        Some(GeometryRef::Circle { radius }) => *radius > 0.0,
        Some(GeometryRef::Rectangle { size }) => size.x > 0.0 && size.y > 0.0,
        Some(GeometryRef::VectorPath(path)) => path
            .conservative_bounds()
            .is_some_and(|bounds| bounds.max.x > bounds.min.x && bounds.max.y > bounds.min.y),
        Some(GeometryRef::External(_)) => true,
        _ => false,
    }
}

fn validate_paint_track(
    track: &TrackDefinition,
    object: &CompiledObject,
) -> Result<(), TimelineError> {
    validate_paint_track_profile(
        track,
        continuous_fill_content_supported(&object.content),
        object.spatial.is_some(),
    )
}

pub(crate) fn validate_paint_track_profile(
    track: &TrackDefinition,
    supported_content: bool,
    spatial: bool,
) -> Result<(), TimelineError> {
    if let TrackValues::Paint { transition } = &track.values {
        if !supported_content || spatial {
            return Err(TimelineError::InvalidPaintValues);
        }
        semantic_lowering::paint::validate_transition(transition)
            .map_err(|_| TimelineError::InvalidPaintValues)?;
    }
    Ok(())
}

/// Geometry deformation is outside the finite painted-pointwise source profile.
/// Check the compiled channel/stack together, including raw native execution.
pub(crate) fn validate_shader_source_track(
    property: Property,
    effects: Option<&CompiledEffectStack>,
) -> Result<(), noon_core::TimelineError> {
    if matches!(property, Property::Transform | Property::Morph)
        && effects.is_some_and(|stack| stack.definitions().iter().any(|d| d.as_shader().is_some()))
    {
        return Err(noon_core::TimelineError::UnsupportedShaderSourceTrack(
            property,
        ));
    }
    Ok(())
}

pub(crate) fn validate_effect_track(
    track: &TrackDefinition,
    object: &CompiledObject,
) -> Result<(), noon_core::TimelineError> {
    validate_shader_source_track(track.property, object.effects.as_deref())?;
    let effect = if let TrackValues::Effect { attachment, .. } = track.values {
        object
            .effects
            .as_ref()
            .and_then(|stack| stack.get(attachment))
    } else {
        None
    };
    validate_effect_track_attachment(track, effect)
}

pub(crate) fn validate_effect_track_attachment(
    track: &TrackDefinition,
    effect: Option<CompiledEffect>,
) -> Result<(), noon_core::TimelineError> {
    if let TrackValues::Effect {
        attachment,
        from,
        to,
        ..
    } = track.values
    {
        let Some(effect) = effect.filter(|effect| effect.attachment == attachment) else {
            return Err(noon_core::TimelineError::InvalidEffectAttachment {
                object: track.object,
                attachment,
            });
        };
        if let (noon_core::EffectTrackValue::Seed(a), noon_core::EffectTrackValue::Seed(b)) =
            (from, to)
        {
            return if a == b
                && noon_core::EffectTrackValue::from_definition(
                    Property::EffectSeed,
                    &effect.definition,
                )
                .is_some()
            {
                Ok(())
            } else {
                Err(noon_core::TimelineError::InvalidEffectValues(
                    track.property,
                ))
            };
        }
        if from
            .update(&effect.definition)
            .and_then(|v| v.prepare(effect.definition.clone()))
            .is_err()
            || to
                .update(&effect.definition)
                .and_then(|v| v.prepare(effect.definition.clone()))
                .is_err()
        {
            return Err(noon_core::TimelineError::InvalidEffectValues(
                track.property,
            ));
        }
    }
    Ok(())
}

fn compile_track(
    track: &TrackDefinition,
    object_index: u32,
) -> Result<CompiledTrack, TransformCompileFailure> {
    let timing = resolve_track_timing(track).expect("track was validated before compilation");
    let time_map = if track.property.is_instant() {
        CompositionTimeMap::identity()
    } else {
        track.time_map.clone()
    };
    Ok(CompiledTrack {
        id: track.id,
        object_index,
        property: track.property,
        values: track.values.clone(),
        timing,
        time_map,
        transform_geometry_plan: compile_transform_geometry_plan(track)?,
        reconciled: false,
    })
}

fn compile_error(id: TrackId, error: TransformCompileFailure) -> CompileError {
    match error {
        TransformCompileFailure::UnsupportedGeometry => {
            CompileError::UnsupportedTransformGeometry(id)
        }
        TransformCompileFailure::RequiresRetessellation => {
            CompileError::PathTransformRequiresRetessellation(id)
        }
        TransformCompileFailure::UnsafeFilledPath => CompileError::UnsafeFilledPathTransform(id),
    }
}

fn compile_patch_error(id: TrackId, error: TransformCompileFailure) -> CompilePatchError {
    match error {
        TransformCompileFailure::UnsupportedGeometry => {
            CompilePatchError::UnsupportedTransformGeometry(id)
        }
        TransformCompileFailure::RequiresRetessellation => {
            CompilePatchError::PathTransformRequiresRetessellation(id)
        }
        TransformCompileFailure::UnsafeFilledPath => {
            CompilePatchError::UnsafeFilledPathTransform(id)
        }
    }
}

fn map_object_state_error(error: noon_core::ObjectStateError) -> CompilePatchError {
    CompilePatchError::InvalidObjectState {
        object: error.object,
        field: error.field,
    }
}

fn validate_execution_content(
    object: ObjectId,
    content: &ObjectContentRef,
    text_bounds: Option<Rect>,
) -> Result<(), CompilePatchError> {
    match content {
        ObjectContentRef::Composed(source) => (text_bounds.is_none()
            && !source.members().contains(&object)
            && source.parent_scope() != Some(object))
        .then_some(())
        .ok_or(CompilePatchError::InvalidContentBounds(object)),
        ObjectContentRef::Geometry(geometry) => {
            if text_bounds.is_some() {
                return Err(CompilePatchError::InvalidContentBounds(object));
            }
            validate_geometry(object, geometry).map_err(map_object_state_error)
        }
        ObjectContentRef::Image(image) => {
            (text_bounds.is_none() && image.width() > 0 && image.height() > 0)
                .then_some(())
                .ok_or(CompilePatchError::InvalidContentBounds(object))
        }
        ObjectContentRef::Text(_) => {
            let valid = text_bounds.is_some_and(|bounds| {
                bounds.min.x.is_finite()
                    && bounds.min.y.is_finite()
                    && bounds.max.x.is_finite()
                    && bounds.max.y.is_finite()
                    && bounds.min.x <= bounds.max.x
                    && bounds.min.y <= bounds.max.y
            });
            valid
                .then_some(())
                .ok_or(CompilePatchError::InvalidContentBounds(object))
        }
    }
}

fn validate_execution_paint_resources(
    resources: &CompiledResources,
    additions: Option<&CompiledResources>,
    paint: Option<&noon_core::SemanticPaint>,
) -> Result<(), CompilePatchError> {
    if let Some(image) = paint.and_then(noon_core::SemanticPaint::as_image) {
        let handle = image.resource();
        if RasterImageResourceLookup::get(resources, handle)
            .or_else(|| {
                additions.and_then(|resources| RasterImageResourceLookup::get(resources, handle))
            })
            .is_none()
        {
            return Err(CompilePatchError::Resource(
                CompiledResourceError::MissingImage(handle),
            ));
        }
    }
    Ok(())
}

fn validate_execution_paint_track_resources(
    resources: &CompiledResources,
    additions: Option<&CompiledResources>,
    values: &TrackValues,
) -> Result<(), CompilePatchError> {
    if let TrackValues::Paint { transition } = values {
        for (paint, _) in transition.endpoints() {
            validate_execution_paint_resources(resources, additions, paint)?;
        }
    }
    Ok(())
}

fn validate_execution_content_resource(
    resources: &CompiledResources,
    additions: Option<&CompiledResources>,
    object: ObjectId,
    content: &ObjectContentRef,
    text_bounds: Option<Rect>,
) -> Result<(), CompilePatchError> {
    if let ObjectContentRef::Image(image) = content {
        let handle = image.resource();
        let resource = RasterImageResourceLookup::get(resources, handle)
            .or_else(|| {
                additions.and_then(|resources| RasterImageResourceLookup::get(resources, handle))
            })
            .ok_or(CompilePatchError::Resource(
                CompiledResourceError::MissingImage(handle),
            ))?;
        if image.width() != resource.width() || image.height() != resource.height() {
            return Err(CompilePatchError::Resource(
                CompiledResourceError::ImageDimensionsMismatch(handle),
            ));
        }
        return Ok(());
    }
    let ObjectContentRef::Text(handle) = content else {
        return Ok(());
    };
    let resource = TextResourceLookup::get(resources, *handle)
        .or_else(|| additions.and_then(|resources| TextResourceLookup::get(resources, *handle)))
        .ok_or(CompilePatchError::Resource(
            CompiledResourceError::MissingText(*handle),
        ))?;
    if text_bounds
        != Some(compact_text_bounds(*handle, resource).map_err(CompilePatchError::Resource)?)
    {
        return Err(CompilePatchError::TextBoundsMismatch {
            object,
            resource: *handle,
        });
    }
    Ok(())
}

fn validate_z_index(object: ObjectId, value: f64) -> Result<(), CompilePatchError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(CompilePatchError::InvalidZIndex(object))
    }
}

fn validate_compiled_object(object: &CompiledObject) -> Result<(), CompilePatchError> {
    validate_click_indicate_binding(
        object.id,
        is_click_indicate_target(&object.content),
        object.click_indicate.as_deref(),
    )?;
    if FillProfile::required(object.fill_paint.as_deref())
        > FillProfile::supported(
            continuous_fill_content_supported(&object.content),
            object.spatial.as_deref(),
        )
    {
        return Err(CompilePatchError::InvalidTrack(
            TimelineError::InvalidPaintValues,
        ));
    }
    validate_z_index(object.id, object.base_z_index)?;
    if !valid_compiled_spatial(object.spatial.as_deref()) {
        return Err(CompilePatchError::InvalidObjectState {
            object: object.id,
            field: ObjectStateField::Transform,
        });
    }
    validate_execution_content(object.id, &object.content, object.text_bounds)?;
    validate_transform(object.id, object.base_transform).map_err(map_object_state_error)?;
    execution_patch::validate_fill_paint(object.id, object.fill_paint.as_deref())?;
    validate_style(object.id, object.base_style).map_err(map_object_state_error)
}

fn is_click_indicate_target(content: &ObjectContentRef) -> bool {
    matches!(
        content.geometry(),
        Some(GeometryRef::Circle { .. } | GeometryRef::Rectangle { .. })
    )
}

fn validate_click_indicate_binding(
    object: ObjectId,
    analytic_target: bool,
    binding: Option<&SemanticClickIndicate>,
) -> Result<(), CompilePatchError> {
    if binding.is_some_and(|binding| !binding.is_valid() || !analytic_target) {
        return Err(CompilePatchError::InvalidClickIndicate(object));
    }
    Ok(())
}

pub(crate) fn valid_compiled_spatial(spatial: Option<&CompiledSpatialState>) -> bool {
    let Some(spatial) = spatial else {
        return true;
    };
    if spatial.material.is_sketch_silhouette()
        && (!spatial.material.silhouette_is_valid()
            || spatial.draw_kind != CompiledSpatialDrawKind::Planar
            || spatial.composition_domain != noon_core::SemanticSpatialCompositionDomain::World
            || spatial.camera_projection.is_some()
            || spatial.point_light)
    {
        return false;
    }
    let world = spatial.world;
    noon_core::SemanticWorldTransform3D::new(world.translation, world.rotation, world.scale)
        .is_some()
        && ((!spatial.point_light && spatial.camera_projection.is_none())
            || spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::World)
        && (!spatial.draw_kind.is_mesh()
            || spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::World)
        && (spatial.material != noon_core::SemanticSpatialMaterial::PointLit
            || spatial.draw_kind.is_mesh())
        && (spatial.material != noon_core::SemanticSpatialMaterial::CairoSurface
            || spatial.draw_kind.is_mesh())
        && (spatial.material != noon_core::SemanticSpatialMaterial::CairoPath
            || (spatial.draw_kind == CompiledSpatialDrawKind::Planar
                && spatial.composition_domain
                    == noon_core::SemanticSpatialCompositionDomain::World
                && spatial
                    .cairo_path_appearance
                    .as_deref()
                    .is_some_and(CompiledCairoPathAppearance::is_valid)))
        && ((spatial.material == noon_core::SemanticSpatialMaterial::CairoPath)
            == spatial.cairo_path_appearance.is_some())
        && ((spatial.composition_domain
            == noon_core::SemanticSpatialCompositionDomain::FixedOrientation)
            || (spatial.fixed_orientation_center.is_none()
                && (spatial.material == noon_core::SemanticSpatialMaterial::CairoPath
                    || spatial.spatial_anchor_family.is_none())))
        && spatial.fixed_orientation_center.is_none_or(|center| {
            center.x.is_finite() && center.y.is_finite() && center.z.is_finite()
        })
        && spatial
            .camera_projection
            .is_none_or(noon_core::SemanticProjection3D::is_valid)
        && (spatial.camera_projection.is_none() || world.scale == SemanticVec3::new(1.0, 1.0, 1.0))
        && (!spatial.point_light || world.scale == SemanticVec3::new(1.0, 1.0, 1.0))
        && spatial.camera_profile.is_none_or(|profile| {
            let Some(noon_core::SemanticProjection3D::Perspective { near, far, .. }) =
                spatial.camera_projection
            else {
                return false;
            };
            profile.camera(near, far).is_some_and(|camera| {
                world.scale == SemanticVec3::new(1.0, 1.0, 1.0)
                    && world.translation == camera.position
                    && world.rotation == camera.orientation
                    && spatial.camera_projection == Some(camera.projection)
            })
        })
        && spatial.camera_motions.as_deref().is_none_or(|motions| {
            noon_core::camera_motion_history_is_valid(motions)
                && spatial.camera_projection.is_some_and(|projection| {
                    motions.iter().all(|motion| {
                        let (near, far) = motion.clips();
                        let Some(camera) = motion.source().camera(near, far) else {
                            return false;
                        };
                        motion.end().is_some()
                            || (projection == camera.projection
                                && spatial.camera_profile == Some(motion.source()))
                    })
                })
        })
        && (spatial.material != noon_core::SemanticSpatialMaterial::PointLit
            || [world.scale.x, world.scale.y, world.scale.z]
                .into_iter()
                .all(|value| value.is_finite() && value != 0.0))
}

pub(crate) fn camera_world_track_conflict(tracks: &[CompiledTrack]) -> Option<(TrackId, TrackId)> {
    for profile in tracks
        .iter()
        .filter(|track| track.property == Property::CameraProfile)
    {
        let (profile_start, profile_end) =
            continuous_time_map_interval(profile.timing, &profile.time_map).ok()?;
        for world in tracks.iter().filter(|track| {
            track.object_index == profile.object_index && track.property == Property::WorldTransform
        }) {
            let (world_start, world_end) =
                continuous_time_map_interval(world.timing, &world.time_map).ok()?;
            if profile_start < world_end && world_start < profile_end {
                return Some((profile.id, world.id));
            }
        }
    }
    None
}

fn camera_motion_track_overlap(tracks: &[CompiledTrack], objects: &[CompiledObject]) -> bool {
    tracks
        .iter()
        .filter(|track| {
            matches!(
                track.property,
                Property::CameraProfile | Property::WorldTransform
            )
        })
        .any(|track| {
            let Some(motions) = objects
                .get(track.object_index as usize)
                .and_then(|object| object.spatial.as_deref())
                .and_then(|spatial| spatial.camera_motions.as_deref())
            else {
                return false;
            };
            let Ok((track_start, track_end)) =
                continuous_time_map_interval(track.timing, &track.time_map)
            else {
                return true;
            };
            motions.iter().any(|motion| {
                let motion_end = motion.end().unwrap_or(f64::INFINITY);
                if motion.start() == motion_end {
                    track_start <= motion.start() && motion.start() <= track_end
                } else {
                    track_start < motion_end && motion.start() < track_end
                }
            })
        })
}

fn valid_track_for_spatial(
    track: &TrackDefinition,
    spatial: Option<&CompiledSpatialState>,
    is_geometry: bool,
) -> bool {
    valid_compiled_track_for_spatial(track.property, &track.values, spatial, is_geometry)
}

pub(crate) fn valid_compiled_track_for_spatial(
    property: Property,
    values: &TrackValues,
    spatial: Option<&CompiledSpatialState>,
    is_geometry: bool,
) -> bool {
    if let TrackValues::PreparedMorph {
        geometry: GeometryRef::MeshMorph(pair),
        render_frame,
        ..
    } = values
    {
        return property == Property::Morph
            && is_geometry
            && render_frame.is_none()
            && spatial.is_some_and(|s| {
                s.supports_mesh_morph()
                    && (s.material == noon_core::SemanticSpatialMaterial::CairoSurface)
                        == pair.cairo_cells().is_some()
            });
    }
    let Some(spatial) = spatial else {
        return !matches!(property, Property::WorldTransform | Property::CameraProfile);
    };
    if spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::FixedFrame {
        return !matches!(property, Property::WorldTransform | Property::CameraProfile);
    }
    if property == Property::WorldTransform {
        return valid_world_track_for_spatial(values, Some(spatial));
    }
    if property == Property::CameraProfile {
        return spatial.camera_projection.is_some()
            && matches!(
                values,
                TrackValues::CameraProfile { from, to, near, far }
                    if from.camera(*near, *far).is_some() && to.camera(*near, *far).is_some()
            );
    }
    if spatial.camera_projection.is_some() {
        return false;
    }
    // Point lights use ordinary color and opacity as color/intensity channels.
    if spatial.point_light {
        return matches!(property, Property::Fill | Property::Opacity);
    }
    if property == Property::Reveal {
        return is_geometry && spatial.supports_reveal();
    }
    // Meshes require opaque color endpoints. Other planar style channels must
    // fail before activation rather than during drawing.
    matches!(
        (&property, values),
        (
            Property::Fill,
            TrackValues::Color { from: Some(from), to: Some(to) }
        ) if from.alpha == 1.0 && to.alpha == 1.0
    )
}

fn valid_world_track_for_spatial(
    values: &TrackValues,
    spatial: Option<&CompiledSpatialState>,
) -> bool {
    let Some(spatial) = spatial else {
        return false;
    };
    if spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::FixedFrame {
        return false;
    }
    let TrackValues::WorldTransform { from, to } = values else {
        return false;
    };
    let (Some(from), Some(to)) = (from.world(), to.world()) else {
        return false;
    };
    ((spatial.camera_projection.is_none() && !spatial.point_light)
        || (from.scale == SemanticVec3::new(1.0, 1.0, 1.0)
            && to.scale == SemanticVec3::new(1.0, 1.0, 1.0)))
        && (spatial.material != noon_core::SemanticSpatialMaterial::PointLit
            || [
                (from.scale.x, to.scale.x),
                (from.scale.y, to.scale.y),
                (from.scale.z, to.scale.z),
            ]
            .into_iter()
            .all(|(from, to)| {
                from != 0.0 && to != 0.0 && from.is_sign_positive() == to.is_sign_positive()
            }))
}

fn lower_semantic_transform_patch(
    object: ObjectId,
    spatial: Option<&CompiledSpatialState>,
    transform: SemanticTransform,
) -> Option<(Transform2D, Option<CompiledSpatialState>)> {
    if !transform.is_valid() {
        return None;
    }
    if let Some(spatial) = spatial {
        if spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::FixedFrame {
            let planar = transform.as_planar()?;
            let lowered = Transform2D {
                translation: Vec2::new(planar.translation.x as f32, planar.translation.y as f32),
                rotation: planar.rotation_z as f32,
                scale: Vec2::new(planar.scale.x as f32, planar.scale.y as f32),
            };
            validate_transform(object, lowered).ok()?;
            return Some((lowered, Some(spatial.clone())));
        }
        if (spatial.camera_projection.is_some() || spatial.point_light)
            && transform.scale != SemanticVec3::new(1.0, 1.0, 1.0)
        {
            return None;
        }
        let world = transform.world_transform()?;
        if spatial.material == noon_core::SemanticSpatialMaterial::PointLit
            && [world.scale.x, world.scale.y, world.scale.z]
                .into_iter()
                .any(|value| value == 0.0)
        {
            return None;
        }
        return Some((
            Transform2D::IDENTITY,
            Some(CompiledSpatialState {
                world,
                camera_projection: spatial.camera_projection,
                camera_profile: None,
                camera_motions: spatial.camera_motions.clone(),
                material: spatial.material,
                point_light: spatial.point_light,
                composition_domain: spatial.composition_domain,
                draw_kind: spatial.draw_kind,
                spatial_anchor_family: spatial.spatial_anchor_family,
                fixed_orientation_center: spatial.fixed_orientation_center,
                cairo_path_appearance: spatial.cairo_path_appearance.clone(),
            }),
        ));
    }
    if matches!(transform.orientation, SemanticOrientation::Spatial(_)) {
        return None;
    }
    let planar = transform.as_planar()?;
    let lowered = Transform2D {
        translation: Vec2::new(planar.translation.x as f32, planar.translation.y as f32),
        rotation: planar.rotation_z as f32,
        scale: Vec2::new(planar.scale.x as f32, planar.scale.y as f32),
    };
    validate_transform(object, lowered).ok()?;
    Some((lowered, None))
}

fn track_insertion_position(tracks: &[CompiledTrack], track: &CompiledTrack) -> usize {
    tracks
        .binary_search_by(|existing| compare_tracks(existing, track))
        .unwrap_or_else(|position| position)
}

fn compare_tracks(left: &CompiledTrack, right: &CompiledTrack) -> Ordering {
    left.channel()
        .cmp(&right.channel())
        .then_with(|| left.timing.start_time.total_cmp(&right.timing.start_time))
        .then_with(|| left.id.cmp(&right.id))
}

fn compare_track_locator(track: &CompiledTrack, locator: CompiledTrackLocator) -> Ordering {
    track
        .channel()
        .cmp(&locator.channel())
        .then_with(|| track.timing.start_time.total_cmp(&locator.start_time))
        .then_with(|| track.id.cmp(&locator.id))
}

fn sort_tracks(tracks: &mut [CompiledTrack]) {
    tracks.sort_by(compare_tracks);
}

fn validate_presence_chains(tracks: &[CompiledTrack]) -> Result<(), (TrackId, TrackId)> {
    let mut previous: Option<(u32, TrackId, bool)> = None;
    for track in tracks
        .iter()
        .filter(|track| track.property == Property::Presence)
    {
        let TrackValues::Bool { from, to } = &track.values else {
            unreachable!("validated Presence track must contain bool values");
        };
        if let Some((object_index, previous_id, previous_to)) = previous {
            if object_index == track.object_index && previous_to != *from {
                return Err((previous_id, track.id));
            }
        }
        previous = Some((track.object_index, track.id, *to));
    }
    Ok(())
}

const fn property_rank(property: Property) -> u16 {
    match property {
        Property::Presence => 0,
        Property::Transform => 1,
        Property::WorldTransform => 2,
        Property::CameraProfile => 3,
        Property::Position => 4,
        Property::Rotation => 5,
        Property::Scale => 6,
        Property::Fill => 7,
        Property::Stroke => 8,
        Property::StrokeWidth => 9,
        Property::Opacity => 10,
        Property::Appearance => 11,
        Property::Reveal => 12,
        Property::Morph => 13,
        Property::ZIndex => 14,
        Property::EffectColor => 15,
        Property::EffectRadius => 16,
        Property::EffectIntensity => 17,
        Property::EffectOffset => 18,
        Property::EffectProgress => 19,
        Property::EffectSoftness => 20,
        Property::EffectSeed => 21,
        Property::EffectSize => 22,
        Property::EffectThreshold => 23,
        Property::Emission => 24,
        Property::StrokeFlow => 281,
        Property::EffectShader(index) => 25 + index as u16,
    }
}

#[cfg(test)]
mod tests {
    use noon_core::{
        CompositionTimeMap, CompositionTimeMapStep, GeometryRef, Property, RateFunction,
        TextResourceHandle, TextResourceId, TrackTiming, TrackValues, Vec2,
    };

    use super::*;

    #[test]
    fn text_bounds_lowering_preserves_canonical_precision_and_rejects_overflow_atomically() {
        use noon_core::{DRect, DVec2, TextResourceArena, TextSourceKind};
        let mut texts = TextResourceArena::new();
        let mut compiled = CompiledResources::default();
        let resource = |max_x| TextResource {
            source: Arc::from(""),
            kind: TextSourceKind::Plain,
            runs: Arc::from([]),
            vector_items: Arc::from([]),
            render_items: Arc::from([]),
            parts: Arc::from([]),
            bounds: DRect::new(DVec2::new(1.0, 0.0), DVec2::new(max_x, 1.0)),
            baseline: 0.0,
            layout_artifact: None,
        };
        let fine = texts.insert(resource(1.0 + 1e-10)).unwrap();
        let compact = compiled
            .capture_text_from_arenas(
                &texts,
                &FontResourceArena::new(),
                &GeometryResourceArena::new(),
                fine,
            )
            .unwrap();
        assert_eq!(compact.width(), 0.0);
        assert!(compiled.texts[&fine].bounds.width() > 0.0);
        for max_x in [1e100, f64::INFINITY, f64::NAN] {
            let invalid = texts.insert(resource(max_x)).unwrap();
            assert_eq!(
                compiled.capture_text_from_arenas(
                    &texts,
                    &FontResourceArena::new(),
                    &GeometryResourceArena::new(),
                    invalid
                ),
                Err(CompiledResourceError::UnrepresentableTextBounds(invalid))
            );
            assert_eq!(compiled.texts.len(), 1);
            assert!(compiled.fonts.is_empty());
            assert!(compiled.geometries.is_empty());
        }
    }

    fn filled_loop() -> noon_core::VectorPath {
        noon_core::VectorPath::new()
            .move_to(Vec2::new(0.0, 1.5))
            .cubic_to(
                Vec2::new(1.0, 1.5),
                Vec2::new(1.5, 1.0),
                Vec2::new(1.5, 0.0),
            )
            .cubic_to(
                Vec2::new(1.5, -1.0),
                Vec2::new(1.0, -1.5),
                Vec2::new(0.0, -1.5),
            )
            .cubic_to(
                Vec2::new(-1.0, -1.5),
                Vec2::new(-1.5, -1.0),
                Vec2::new(-1.5, 0.0),
            )
            .cubic_to(
                Vec2::new(-1.5, 1.0),
                Vec2::new(-1.0, 1.5),
                Vec2::new(0.0, 1.5),
            )
            .close()
    }

    fn filled_star() -> noon_core::VectorPath {
        noon_core::VectorPath::new()
            .move_to(Vec2::new(0.0, 1.9))
            .line_to(Vec2::new(0.45, 0.62))
            .line_to(Vec2::new(1.8, 0.58))
            .line_to(Vec2::new(0.72, -0.24))
            .line_to(Vec2::new(1.12, -1.54))
            .line_to(Vec2::new(0.0, -0.78))
            .line_to(Vec2::new(-1.12, -1.54))
            .line_to(Vec2::new(-0.72, -0.24))
            .line_to(Vec2::new(-1.8, 0.58))
            .line_to(Vec2::new(-0.45, 0.62))
            .close()
    }

    #[test]
    fn safe_filled_path_transform_compiles_to_fixed_path_pair() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::path(filled_loop()),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let mut from = noon_core::TransformTrackEndpoint::new(GeometryRef::path(filled_loop()));
        let mut to = noon_core::TransformTrackEndpoint::new(GeometryRef::path(filled_star()));
        from.style.fill = Some(noon_core::Color::WHITE);
        to.style.fill = Some(noon_core::Color::BLACK);
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Transform,
            values: TrackValues::Object { from, to },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("safe filled path must compile");
        assert!(matches!(
            compiled.tracks()[0].transform_geometry_plan,
            Some(TransformGeometryPlan::Paired { .. })
        ));
    }

    #[test]
    fn filled_path_transform_rejects_fill_presence_change() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::path(filled_loop()),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let from = noon_core::TransformTrackEndpoint::new(GeometryRef::path(filled_loop()));
        let mut to = noon_core::TransformTrackEndpoint::new(GeometryRef::path(filled_star()));
        to.style.fill = None;
        let mut from = from;
        from.style.fill = Some(noon_core::Color::WHITE);
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Transform,
            values: TrackValues::Object { from, to },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        assert!(matches!(
            CompiledScene::compile_objects(source_objects, &source_tracks),
            Err(CompileError::PathTransformRequiresRetessellation(_))
        ));
    }

    #[test]
    fn object_ids_resolve_to_dense_indices() {
        let mut source_objects = Vec::new();
        let source_tracks = Vec::new();
        let circle = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            circle,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let rectangle = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            rectangle,
            GeometryRef::rectangle(2.0, 3.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert_eq!(compiled.object_index(circle), Some(0));
        assert_eq!(compiled.object_index(rectangle), Some(1));
        assert_eq!(compiled.objects()[0].id, circle);
        assert_eq!(compiled.objects()[1].id, rectangle);
    }

    #[test]
    fn tracks_are_sorted_for_runtime_access() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::new(5.0, 0.0),
                to: Vec2::new(6.0, 0.0),
            },
            timing: TrackTiming::new(5.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::ONE,
            },
            timing: TrackTiming::new(1.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        let starts: Vec<f64> = compiled
            .tracks()
            .iter()
            .map(|track| track.timing.start_time)
            .collect();
        assert_eq!(starts, vec![1.0, 5.0]);
    }

    #[test]
    fn composition_time_map_is_preserved_in_compiled_track() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let map = CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
            0.25,
            0.5,
            RateFunction::Smooth,
        )]);
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::ONE,
            },
            timing: TrackTiming::new(0.0, 2.0, RateFunction::Linear),
            time_map: map.clone(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks).unwrap();
        assert_eq!(compiled.tracks()[0].time_map, map);
    }

    #[test]
    fn mapped_presence_compiles_to_one_scheduler_event() {
        let mut store = SemanticStore::new();
        let node = store.insert_semantic_object(noon_core::SemanticObjectState::new(
            noon_core::StoredGeometry::Circle { radius: 1.0 },
        ));
        store.attach_semantic_object(node).unwrap();
        let mut index = SemanticExecutionIndex::new();
        let (mut compiled, _) = lower_semantic_execution(&store, &mut index)
            .unwrap()
            .into_parts();
        let object = index.execution_object_id(node).unwrap();
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(0),
                object,
                property: Property::Presence,
                values: TrackValues::Bool {
                    from: false,
                    to: true,
                },
                timing: TrackTiming::new(3.0, 4.0, RateFunction::Linear),
                time_map: CompositionTimeMap::from_steps(vec![CompositionTimeMapStep::new(
                    0.25,
                    0.5,
                    RateFunction::Linear,
                )]),
            }))
            .unwrap();
        let track = &compiled.tracks()[0];
        assert_eq!(track.timing, TrackTiming::instant(4.0));
        assert!(track.time_map.is_identity());
    }

    #[test]
    fn only_animated_properties_are_marked_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let animated = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            animated,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let static_object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            static_object,
            GeometryRef::rectangle(2.0, 2.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object: animated,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        let animated_index = compiled.object_index(animated).expect("known object") as usize;
        let static_index = compiled.object_index(static_object).expect("known object") as usize;
        assert_eq!(
            compiled.objects()[animated_index].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                presence: false,
                transform: false,
                position: false,
                rotation: false,
                scale: false,
                fill: false,
                stroke: false,
                stroke_width: false,
                emission: false,
                stroke_flow: false,
                opacity: true,
                appearance: false,
                reveal: false,
                morph: false,
                world_transform: false,
                camera_profile: false,
            }
        );
        assert!(!compiled.objects()[static_index].dynamic.any());
    }

    #[test]
    fn scale_tracks_mark_only_scale_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Scale,
            values: TrackValues::Vec2 {
                from: Vec2::ONE,
                to: Vec2::new(2.0, 0.5),
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert_eq!(
            compiled.objects()[0].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                scale: true,
                ..DynamicProperties::default()
            }
        );
    }

    #[test]
    fn stroke_width_tracks_mark_only_stroke_width_dynamic() {
        let object = ObjectId::new(7);
        let compiled = CompiledScene::compile_objects(
            vec![CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            )],
            &[TrackDefinition {
                id: TrackId::new(0),
                object,
                property: Property::StrokeWidth,
                values: TrackValues::Scalar { from: 1.0, to: 2.0 },
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }],
        )
        .expect("scene must compile");
        assert_eq!(
            compiled.objects()[0].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                stroke_width: true,
                ..DynamicProperties::default()
            }
        );
    }

    #[test]
    fn appearance_tracks_mark_only_appearance_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Appearance,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert_eq!(
            compiled.objects()[0].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                appearance: true,
                ..DynamicProperties::default()
            }
        );
    }

    #[test]
    fn presence_tracks_mark_only_presence_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(2.0),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert_eq!(
            compiled.objects()[0].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                presence: true,
                ..DynamicProperties::default()
            }
        );
        assert_eq!(compiled.tracks()[0].timing.duration, 0.0);
    }

    #[test]
    fn continuous_presence_chain_compiles() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: true,
                to: false,
            },
            timing: TrackTiming::instant(2.0),
            time_map: CompositionTimeMap::identity(),
        });
        CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("continuous presence chain must compile");
    }

    #[test]
    fn discontinuous_presence_chain_is_rejected() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let previous = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: previous,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        let next = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: next,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(2.0),
            time_map: CompositionTimeMap::identity(),
        });
        assert_eq!(
            CompiledScene::compile_objects(source_objects, &source_tracks),
            Err(CompileError::DiscontinuousPresence { previous, next })
        );
    }

    #[test]
    fn patch_rejects_discontinuous_presence_without_mutating_tracks() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let previous = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: previous,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        let before = compiled.tracks().to_vec();
        let next = TrackId::new(9);
        let track = TrackDefinition {
            id: next,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::new(2.0, 0.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        assert_eq!(
            compiled.apply_execution_patch(&ExecutionPatch::AddTrack(track)),
            Err(CompilePatchError::DiscontinuousPresence { previous, next })
        );
        assert_eq!(compiled.tracks(), before);
    }

    #[test]
    fn patch_rejects_removing_required_presence_handoff_without_mutating_tracks() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let first = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: first,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        let middle = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: middle,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: true,
                to: false,
            },
            timing: TrackTiming::instant(2.0),
            time_map: CompositionTimeMap::identity(),
        });
        let last = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: last,
            object,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(3.0),
            time_map: CompositionTimeMap::identity(),
        });
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        let before = compiled.tracks().to_vec();
        assert_eq!(
            compiled.apply_execution_patch(&ExecutionPatch::RemoveTrack(middle)),
            Err(CompilePatchError::DiscontinuousPresence {
                previous: first,
                next: last,
            })
        );
        assert_eq!(compiled.tracks(), before);
    }

    #[test]
    fn reveal_tracks_mark_only_reveal_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::path(
                noon_core::VectorPath::new()
                    .move_to(Vec2::ZERO)
                    .line_to(Vec2::ONE),
            ),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Reveal,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert_eq!(
            compiled.objects()[0].dynamic,
            DynamicProperties {
                effect: false,
                z_index: false,
                presence: false,
                transform: false,
                position: false,
                rotation: false,
                scale: false,
                fill: false,
                stroke: false,
                stroke_width: false,
                emission: false,
                stroke_flow: false,
                opacity: false,
                appearance: false,
                reveal: true,
                morph: false,
                world_transform: false,
                camera_profile: false,
            }
        );
    }

    #[test]
    fn morph_tracks_mark_only_morph_dynamic() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::path(
                noon_core::VectorPath::new()
                    .move_to(Vec2::ZERO)
                    .line_to(Vec2::ONE),
            ),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object,
            property: Property::Morph,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        assert!(compiled.objects()[0].dynamic.morph);
        assert!(!compiled.objects()[0].dynamic.reveal);
        assert!(!compiled.objects()[0].dynamic.appearance);
    }

    #[test]
    fn identical_input_compiles_identically() {
        fn build() -> CompiledScene {
            let mut source_objects = Vec::new();
            let mut source_tracks = Vec::new();
            let object = ObjectId::new(source_objects.len() as u64);
            source_objects.push(CompiledObject::new(
                object,
                GeometryRef::circle(2.0),
                Transform2D::IDENTITY,
                Style::default(),
            ));
            source_tracks.push(TrackDefinition {
                id: TrackId::new(source_tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: Vec2::new(3.0, 4.0),
                },
                timing: TrackTiming::new(0.5, 2.0, RateFunction::EaseInOutCubic),
                time_map: CompositionTimeMap::identity(),
            });
            CompiledScene::compile_objects(source_objects, &source_tracks).unwrap()
        }
        assert_eq!(build(), build());
    }

    #[test]
    fn compiled_patches_preserve_dense_identity_and_dynamic_flags() {
        let mut source_objects = Vec::new();
        let source_tracks = Vec::new();
        let first = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            first,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let second = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            second,
            GeometryRef::rectangle(2.0, 2.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("scene must compile");
        compiled
            .apply_execution_patch(&ExecutionPatch::CreateObject(CompiledObject::new(
                ObjectId::new(7),
                GeometryRef::circle(3.0),
                noon_core::Transform2D::IDENTITY,
                Style::default(),
            )))
            .expect("valid patch");
        assert_eq!(compiled.object_index(first), Some(0));
        assert_eq!(compiled.object_index(second), Some(1));
        assert_eq!(compiled.object_index(ObjectId::new(7)), Some(2));
        let track = TrackDefinition {
            id: TrackId::new(9),
            object: second,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        compiled
            .apply_execution_patch(&ExecutionPatch::AddTrack(track))
            .expect("valid patch");
        assert!(compiled.objects()[1].dynamic.opacity);
    }

    #[test]
    fn large_add_track_patch_avoids_global_clone_and_dynamic_sweep() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let mut objects = Vec::with_capacity(10_000);
        for index in 0..10_000u32 {
            let object = ObjectId::new(source_objects.len() as u64);
            source_objects.push(CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            ));
            objects.push(object);
            source_tracks.push(TrackDefinition {
                id: TrackId::new(source_tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: Vec2::ONE,
                },
                timing: TrackTiming::new(index as f64, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            });
        }
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks)
            .expect("large scene must compile");
        let target = objects[5_000];
        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(100_000),
                object: target,
                property: Property::Opacity,
                values: TrackValues::Scalar { from: 1.0, to: 0.0 },
                timing: TrackTiming::new(0.5, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .expect("local track add must compile");

        assert_eq!(stats.track_vector_clones, 0);
        assert_eq!(stats.presence_tracks_inspected, 0);
        assert_eq!(stats.dynamic_objects_recomputed, 0);
        assert_eq!(stats.dynamic_tracks_inspected, 0);
        assert_eq!(stats.dense_track_slots_shifted, 0);
        assert_eq!(stats.unrelated_track_slots_shifted, 0);
        let target_index = compiled.object_index(target).unwrap() as usize;
        assert!(compiled.objects()[target_index].dynamic.position);
        assert!(compiled.objects()[target_index].dynamic.opacity);
        assert!(compiled.objects()[0].dynamic.position);
    }

    #[test]
    fn unrelated_track_payload_address_survives_local_channel_edit() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let mut objects = Vec::with_capacity(10_000);
        let mut track_ids = Vec::with_capacity(10_000);
        for index in 0..10_000u32 {
            let object = ObjectId::new(source_objects.len() as u64);
            source_objects.push(CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            ));
            objects.push(object);
            let track_id = TrackId::new(source_tracks.len() as u64);
            track_ids.push(track_id);
            source_tracks.push(TrackDefinition {
                id: track_id,
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: Vec2::ONE,
                },
                timing: TrackTiming::new(index as f64, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            });
        }
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks).unwrap();
        let untouched = track_ids[9_999];
        let before = compiled.track(untouched).unwrap() as *const CompiledTrack as usize;

        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(100_001),
                object: objects[5_000],
                property: Property::Opacity,
                values: TrackValues::Scalar { from: 1.0, to: 0.5 },
                timing: TrackTiming::new(0.25, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();

        let after = compiled.track(untouched).unwrap() as *const CompiledTrack as usize;
        assert_eq!(before, after);
        assert_eq!(stats.unrelated_track_slots_shifted, 0);
        assert_eq!(compiled.track_count(), 10_001);
    }

    fn object_with_late_channels(id: u64) -> (CompiledObject, Vec<TrackDefinition>) {
        let object = ObjectId::new(id);
        let effect = CompiledEffect {
            attachment: noon_core::SemanticNodeId::new(id as u32, 1),
            definition: noon_core::Glow::default().into(),
        };
        let mut compiled = CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        compiled.effects = Some(Arc::new(
            CompiledEffectStack::new([effect.clone()]).unwrap(),
        ));
        let mut channels = vec![
            (
                Property::Position,
                TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: Vec2::ONE,
                },
            ),
            (Property::ZIndex, TrackValues::ZIndex { from: 0.0, to: 2.0 }),
        ];
        channels.extend(
            effect
                .parameter_channels(
                    &noon_core::EffectUpdate::default()
                        .color(noon_core::Color::BLUE)
                        .radius(0.3)
                        .intensity(0.8),
                )
                .unwrap(),
        );
        let tracks = channels
            .into_iter()
            .enumerate()
            .map(|(index, (property, values))| TrackDefinition {
                id: TrackId::new(id * 10 + index as u64),
                object,
                property,
                values,
                timing: if property == Property::ZIndex {
                    TrackTiming::instant(0.0)
                } else {
                    TrackTiming::new(0.0, 1.0, RateFunction::Linear)
                },
                time_map: CompositionTimeMap::identity(),
            })
            .collect();
        (compiled, tracks)
    }

    #[test]
    fn removal_retires_late_channels_without_touching_other_objects() {
        let (first, first_tracks) = object_with_late_channels(0);
        let (second, second_tracks) = object_with_late_channels(1);
        let first_id = first.id;
        let second_id = second.id;
        let tracks = [first_tracks.clone(), second_tracks.clone()].concat();
        let mut compiled = CompiledScene::compile_objects(vec![first, second], &tracks).unwrap();

        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::RemoveObject(first_id))
            .unwrap();

        assert_eq!(stats.track_locators_removed, first_tracks.len());
        assert_eq!(compiled.tracks().len(), second_tracks.len());
        for track in first_tracks {
            assert!(compiled.track(track.id).is_none());
            assert!(compiled.channel_for_track(track.id).is_none());
        }
        assert!(compiled.channels_for_object_index(0).next().is_none());
        assert_eq!(
            compiled.object_channels(second_id).len(),
            second_tracks.len()
        );
        for track in second_tracks {
            assert_eq!(compiled.track(track.id).unwrap().object_index, 1);
        }
    }

    #[test]
    fn incremental_late_channels_keep_dynamic_flags_until_their_last_track_retires() {
        let (first, tracks) = object_with_late_channels(0);
        let (second, _) = object_with_late_channels(1);
        let mut compiled = CompiledScene::compile_objects(vec![first, second], &[]).unwrap();
        for track in &tracks {
            compiled
                .apply_execution_patch(&ExecutionPatch::AddTrack(track.clone()))
                .unwrap();
        }
        assert_eq!(
            compiled.object_channels(ObjectId::new(0)).len(),
            tracks.len()
        );
        assert!(compiled.objects()[0].dynamic.z_index);
        assert!(compiled.objects()[0].dynamic.effect);
        assert!(compiled.objects()[0].dynamic.position);
        assert_eq!(compiled.objects()[1].dynamic, DynamicProperties::default());

        compiled
            .apply_execution_patch(&ExecutionPatch::RemoveTrack(tracks[1].id))
            .unwrap();
        assert!(!compiled.objects()[0].dynamic.z_index);
        for (index, track) in tracks[2..].iter().enumerate() {
            assert!(compiled.objects()[0].dynamic.effect);
            compiled
                .apply_execution_patch(&ExecutionPatch::RemoveTrack(track.id))
                .unwrap();
            assert_eq!(compiled.objects()[0].dynamic.effect, index < 2);
        }
        assert!(compiled.objects()[0].dynamic.position);
        assert_eq!(compiled.objects()[1].dynamic, DynamicProperties::default());
    }

    #[test]
    fn replace_track_recomputes_only_affected_object_channels() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let first = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            first,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let second = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            second,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object: first,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::ONE,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        source_tracks.push(TrackDefinition {
            id: TrackId::new(source_tracks.len() as u64),
            object: second,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::ONE,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let replaced = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: replaced,
            object: first,
            property: Property::Opacity,
            values: TrackValues::Scalar { from: 1.0, to: 0.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks).unwrap();
        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::ReplaceTrack(TrackDefinition {
                id: replaced,
                object: second,
                property: Property::Opacity,
                values: TrackValues::Scalar {
                    from: 0.5,
                    to: 0.25,
                },
                timing: TrackTiming::new(2.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap();

        assert_eq!(stats.track_vector_clones, 0);
        assert_eq!(stats.dynamic_objects_recomputed, 2);
        assert_eq!(stats.dynamic_tracks_inspected, 3);
        assert!(
            !compiled.objects()[compiled.object_index(first).unwrap() as usize]
                .dynamic
                .opacity
        );
        assert!(
            compiled.objects()[compiled.object_index(second).unwrap() as usize]
                .dynamic
                .opacity
        );
    }

    #[test]
    fn presence_patch_validation_inspects_only_affected_chain() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let target = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            target,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let first = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: first,
            object: target,
            property: Property::Presence,
            values: TrackValues::Bool {
                from: false,
                to: true,
            },
            timing: TrackTiming::instant(1.0),
            time_map: CompositionTimeMap::identity(),
        });
        for index in 0..5_000u32 {
            let object = ObjectId::new(source_objects.len() as u64);
            source_objects.push(CompiledObject::new(
                object,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            ));
            source_tracks.push(TrackDefinition {
                id: TrackId::new(source_tracks.len() as u64),
                object,
                property: Property::Position,
                values: TrackValues::Vec2 {
                    from: Vec2::ZERO,
                    to: Vec2::ONE,
                },
                timing: TrackTiming::new(index as f64, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            });
        }
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks).unwrap();
        let next = TrackId::new(50_000);
        let before = compiled.tracks().to_vec();
        let error = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::AddTrack(TrackDefinition {
                id: next,
                object: target,
                property: Property::Presence,
                values: TrackValues::Bool {
                    from: false,
                    to: true,
                },
                timing: TrackTiming::instant(2.0),
                time_map: CompositionTimeMap::identity(),
            }))
            .unwrap_err();
        assert_eq!(
            error,
            CompilePatchError::DiscontinuousPresence {
                previous: first,
                next,
            }
        );
        assert_eq!(compiled.tracks(), before);
    }

    #[test]
    fn removing_middle_object_keeps_compiled_slots_and_track_targets_stable() {
        let mut source_objects = Vec::new();
        let mut source_tracks = Vec::new();
        let mut objects = Vec::with_capacity(100_000);
        for _ in 0..100_000 {
            objects.push({
                let id = ObjectId::new(source_objects.len() as u64);
                source_objects.push(CompiledObject::new(
                    id,
                    GeometryRef::circle(1.0),
                    Transform2D::IDENTITY,
                    Style::default(),
                ));
                id
            });
        }
        let tracked = objects[99_999];
        let track = TrackId::new(source_tracks.len() as u64);
        source_tracks.push(TrackDefinition {
            id: track,
            object: tracked,
            property: Property::Position,
            values: TrackValues::Vec2 {
                from: Vec2::ZERO,
                to: Vec2::ONE,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        });
        let mut compiled = CompiledScene::compile_objects(source_objects, &source_tracks).unwrap();
        let later_slot = compiled.object_index(objects[50_001]).unwrap();
        let tracked_slot = compiled.object_index(tracked).unwrap();

        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::RemoveObject(objects[50_000]))
            .unwrap();

        assert_eq!(compiled.object_index(objects[50_000]), None);
        assert_eq!(compiled.object_index(objects[50_001]), Some(later_slot));
        assert_eq!(compiled.object_index(tracked), Some(tracked_slot));
        assert_eq!(
            compiled.channel_for_track(track).unwrap().object_index,
            tracked_slot
        );
        assert!(!compiled.object_slot_is_live(50_000));
        assert_eq!(compiled.objects().len(), 100_000);
        assert_eq!(compiled.live_object_count(), 99_999);
        assert_eq!(stats.object_slots_retired, 1);
        assert_eq!(stats.object_indices_rewritten, 0);
        assert_eq!(stats.track_object_indices_rewritten, 0);
        assert_eq!(stats.dynamic_objects_recomputed, 0);
        assert_eq!(stats.dynamic_tracks_inspected, 0);
    }

    #[test]
    fn transaction_preflight_rejects_late_compile_failure_without_scene_clone() {
        let mut source_objects = Vec::new();
        let source_tracks = Vec::new();
        let object = ObjectId::new(source_objects.len() as u64);
        source_objects.push(CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        ));
        let compiled =
            CompiledScene::compile_objects(source_objects, &source_tracks).expect("valid scene");
        let from = noon_core::TransformTrackEndpoint::new(GeometryRef::circle(1.0));
        let to = noon_core::TransformTrackEndpoint::new(GeometryRef::line(
            Vec2::new(-1.0, 0.0),
            Vec2::new(1.0, 0.0),
        ));
        let transaction = ExecutionMutationTransaction::from_mutations([
            ExecutionPatch::SetTransform {
                object,
                transform: Transform2D {
                    translation: Vec2::new(2.0, 0.0),
                    ..Transform2D::IDENTITY
                },
            },
            ExecutionPatch::AddTrack(TrackDefinition {
                id: TrackId::new(50),
                object,
                property: Property::Transform,
                values: TrackValues::Object { from, to },
                timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
                time_map: CompositionTimeMap::identity(),
            }),
        ]);

        assert!(matches!(
            compiled.preflight_execution_transaction(&transaction),
            Err(CompilePatchError::UnsupportedTransformGeometry(_))
        ));
        assert_eq!(compiled.objects()[0].base_transform, Transform2D::IDENTITY);

        let valid = ExecutionMutationTransaction::from_mutations([ExecutionPatch::SetStyle {
            fill_paint: None,
            object,
            style: Style::default(),
        }]);
        let stats = compiled
            .preflight_execution_transaction(&valid)
            .expect("valid transaction preflights");
        assert_eq!(stats.mutations_preflighted, 1);
        assert_eq!(stats.staged_compiled_scene_clones, 0);
    }

    #[test]
    fn geometry_only_tracks_reject_text_before_compilation_mutates_state() {
        let text_id = ObjectId::new(20);
        let text = CompiledObject::new(
            text_id,
            TextResourceHandle {
                arena: 0,
                id: TextResourceId::new(7),
                version: 3,
            },
            Transform2D::IDENTITY,
            Style::default(),
        );
        let morph = TrackDefinition {
            id: TrackId::new(8),
            object: text_id,
            property: Property::Morph,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };

        assert_eq!(
            CompiledScene::compile_objects(vec![text], &[morph]),
            Err(CompileError::GeometryTrackTargetsText {
                track: TrackId::new(8),
                property: Property::Morph,
            })
        );
    }

    #[test]
    fn text_morph_patch_fails_before_compiled_state_changes() {
        let text_id = ObjectId::new(20);
        let text = CompiledObject::new(
            text_id,
            TextResourceHandle {
                arena: 0,
                id: TextResourceId::new(7),
                version: 3,
            },
            Transform2D::IDENTITY,
            Style::default(),
        );
        let mut compiled = CompiledScene::compile_objects(vec![text], &[]).unwrap();
        let morph = TrackDefinition {
            id: TrackId::new(8),
            object: text_id,
            property: Property::Morph,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };

        assert_eq!(
            compiled.apply_execution_patch(&ExecutionPatch::AddTrack(morph)),
            Err(CompilePatchError::GeometryTrackTargetsText {
                track: TrackId::new(8),
                property: Property::Morph,
            })
        );
        assert_eq!(compiled.track_count(), 0);
        assert!(!compiled.objects()[0].dynamic.any());
    }

    #[test]
    fn content_replacement_rejects_installed_geometry_driver_before_mutation() {
        let object = ObjectId::new(20);
        let morph = TrackDefinition {
            id: TrackId::new(8),
            object,
            property: Property::Morph,
            values: TrackValues::Scalar { from: 0.0, to: 1.0 },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let compiled_object = CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let mut compiled = CompiledScene::compile_objects(vec![compiled_object], &[morph]).unwrap();
        let before = compiled.objects()[0].clone();

        let error = compiled
            .apply_execution_patch(&ExecutionPatch::SetContent {
                object,
                content: GeometryRef::circle(2.0).into(),
                text_bounds: None,
            })
            .unwrap_err();
        assert!(matches!(
            error,
            CompilePatchError::ContentReplacementHasGeometryDriver {
                object: rejected,
                track,
                property: Property::Morph,
            } if rejected == object && track == TrackId::new(8)
        ));
        assert_eq!(compiled.objects()[0], before);
    }

    #[test]
    fn typed_create_rejects_missing_text_resource_before_insertion() {
        let mut compiled = CompiledScene::compile_objects(Vec::new(), &[]).unwrap();
        let object = ObjectId::new(44);
        let resource = TextResourceHandle {
            arena: 7,
            id: TextResourceId::new(3),
            version: 2,
        };
        let mut text =
            CompiledObject::new(object, resource, Transform2D::IDENTITY, Style::default());
        text.text_bounds = Some(Rect::new(Vec2::ZERO, Vec2::ONE));
        let patch = ExecutionPatch::CreateObject(text);
        let transaction = ExecutionMutationTransaction::from_mutations([patch.clone()]);
        let expected = CompilePatchError::Resource(CompiledResourceError::MissingText(resource));

        assert_eq!(
            compiled.preflight_execution_transaction(&transaction),
            Err(expected.clone())
        );
        assert_eq!(compiled.apply_execution_patch(&patch), Err(expected));
        assert_eq!(compiled.object_index(object), None);
        assert_eq!(compiled.live_object_count(), 0);
    }

    #[test]
    fn typed_create_normalizes_runtime_derived_object_flags() {
        let mut compiled = CompiledScene::compile_objects(Vec::new(), &[]).unwrap();
        let object = ObjectId::new(45);
        let mut input = CompiledObject::new(
            object,
            GeometryRef::circle(1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        input.live = false;
        input.dynamic.morph = true;

        compiled
            .apply_execution_patch(&ExecutionPatch::CreateObject(input))
            .unwrap();

        let inserted = &compiled.objects()[compiled.object_index(object).unwrap() as usize];
        assert!(inserted.live);
        assert_eq!(inserted.dynamic, DynamicProperties::default());
        assert_eq!(compiled.live_object_count(), 1);
    }

    #[test]
    fn typed_create_reactivates_the_same_retired_row() {
        let returning = ObjectId::new(45);
        let later = ObjectId::new(46);
        let object = |id| {
            CompiledObject::new(
                id,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            )
        };
        let mut compiled =
            CompiledScene::compile_objects(vec![object(returning), object(later)], &[]).unwrap();

        compiled
            .apply_execution_patch(&ExecutionPatch::RemoveObject(returning))
            .unwrap();
        let stats = compiled
            .apply_execution_patch_with_stats(&ExecutionPatch::CreateObject(object(returning)))
            .unwrap();

        assert_eq!(compiled.object_index(returning), Some(0));
        assert_eq!(compiled.object_index(later), Some(1));
        assert_eq!(compiled.objects().len(), 2);
        assert_eq!(compiled.live_object_count(), 2);
        assert_eq!(stats.object_slots_reactivated, 1);
        assert_eq!(stats.object_slots_appended, 0);
        assert_eq!(compiled.painter_order(), &[1, 0]);

        compiled
            .apply_execution_patch(&ExecutionPatch::ReorderObject {
                object: returning,
                before: Some(later),
            })
            .unwrap();
        assert_eq!(compiled.painter_order(), &[0, 1]);
        assert_eq!(compiled.object_index(returning), Some(0));
        assert_eq!(compiled.object_index(later), Some(1));
    }
    #[test]
    fn indexed_painter_moves_preserve_ranks_and_stable_rows_in_both_directions() {
        let object = |n| {
            CompiledObject::new(
                ObjectId::new(n),
                GeometryRef::circle(1.),
                Transform2D::IDENTITY,
                Style::default(),
            )
        };
        let mut compiled =
            CompiledScene::compile_objects((1..=5).map(object).collect(), &[]).unwrap();
        for (moving, before, expected) in [
            (2, Some(5), [0, 2, 3, 1, 4]),
            (5, Some(3), [0, 4, 2, 3, 1]),
            (1, None, [4, 2, 3, 1, 0]),
            (4, Some(4), [4, 2, 3, 1, 0]),
            (1, Some(5), [0, 4, 2, 3, 1]),
        ] {
            compiled
                .apply_execution_patch(&ExecutionPatch::ReorderObject {
                    object: ObjectId::new(moving),
                    before: before.map(ObjectId::new),
                })
                .unwrap();
            assert_eq!(compiled.painter_order(), &expected);
            for (rank, index) in expected.into_iter().enumerate() {
                assert_eq!(compiled.painter_rank(index), Some(rank as u32));
                assert_eq!(
                    compiled.object_index(ObjectId::new(index as u64 + 1)),
                    Some(index)
                );
            }
        }
    }

    #[test]
    fn camera_world_track_requires_unit_scale_and_spatial_state_is_validated() {
        let id = noon_core::ObjectId::new(1);
        let camera = CompiledObject {
            spatial: Some(Box::new(CompiledSpatialState {
                world: noon_core::SemanticWorldTransform3D::IDENTITY,
                camera_projection: Some(noon_core::SemanticProjection3D::Perspective {
                    vertical_fov_radians: 1.0,
                    near: 0.1,
                    far: 100.0,
                }),
                camera_profile: None,
                camera_motions: None,
                material: noon_core::SemanticSpatialMaterial::Unlit,
                point_light: false,
                composition_domain: noon_core::SemanticSpatialCompositionDomain::World,
                draw_kind: CompiledSpatialDrawKind::Planar,
                spatial_anchor_family: None,
                fixed_orientation_center: None,
                cairo_path_appearance: None,
            })),
            ..CompiledObject::new(
                id,
                GeometryRef::circle(1.0),
                Transform2D::IDENTITY,
                Style::default(),
            )
        };
        let endpoint = |scale| {
            noon_core::WorldTransformTrackEndpoint::from_world(
                noon_core::SemanticWorldTransform3D::new(
                    noon_core::SemanticVec3::ZERO,
                    noon_core::SemanticRotation3D::IDENTITY,
                    scale,
                )
                .unwrap(),
            )
        };
        let track = TrackDefinition {
            id: TrackId::new(1),
            object: id,
            property: Property::WorldTransform,
            values: TrackValues::WorldTransform {
                from: endpoint(noon_core::SemanticVec3::new(1.0, 1.0, 1.0)),
                to: endpoint(noon_core::SemanticVec3::new(2.0, 1.0, 1.0)),
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        assert!(matches!(
            CompiledScene::compile_objects(vec![camera.clone()], std::slice::from_ref(&track)),
            Err(CompileError::InvalidTrack(
                noon_core::TimelineError::InvalidWorldTransformValues
            ))
        ));
        let mut compiled = CompiledScene::compile_objects(vec![camera.clone()], &[]).unwrap();
        assert!(matches!(
            compiled.apply_execution_patch(&ExecutionPatch::AddTrack(track)),
            Err(CompilePatchError::InvalidTrack(
                noon_core::TimelineError::InvalidWorldTransformValues
            ))
        ));

        let malformed = CompiledObject {
            spatial: Some(Box::new(CompiledSpatialState {
                world: noon_core::SemanticWorldTransform3D::IDENTITY,
                camera_projection: Some(noon_core::SemanticProjection3D::Perspective {
                    vertical_fov_radians: 1.0,
                    near: 2.0,
                    far: 1.0,
                }),
                camera_profile: None,
                camera_motions: None,
                material: noon_core::SemanticSpatialMaterial::Unlit,
                point_light: false,
                composition_domain: noon_core::SemanticSpatialCompositionDomain::World,
                draw_kind: CompiledSpatialDrawKind::Planar,
                spatial_anchor_family: None,
                fixed_orientation_center: None,
                cairo_path_appearance: None,
            })),
            ..camera
        };
        assert!(matches!(
            CompiledScene::compile_objects(vec![malformed], &[]),
            Err(CompileError::InvalidTrack(
                noon_core::TimelineError::InvalidWorldTransformValues
            ))
        ));
    }

    #[test]
    fn cairo_path_material_and_appearance_are_admitted_together() {
        let state = CompiledSpatialState {
            world: noon_core::SemanticWorldTransform3D::IDENTITY,
            camera_projection: None,
            camera_profile: None,
            camera_motions: None,
            material: noon_core::SemanticSpatialMaterial::CairoPath,
            point_light: false,
            composition_domain: noon_core::SemanticSpatialCompositionDomain::World,
            draw_kind: CompiledSpatialDrawKind::Planar,
            spatial_anchor_family: None,
            fixed_orientation_center: None,
            cairo_path_appearance: Some(Box::new(CompiledCairoPathAppearance {
                sheen_factor: 0.2,
                gradient_direction: None,
                world_family_bounds: None,
            })),
        };
        assert!(valid_compiled_spatial(Some(&state)));
        let mut orphaned = state.clone();
        orphaned.material = noon_core::SemanticSpatialMaterial::Unlit;
        assert!(!valid_compiled_spatial(Some(&orphaned)));
        let mut missing = state.clone();
        missing.cairo_path_appearance = None;
        assert!(!valid_compiled_spatial(Some(&missing)));
        let mut invalid = state.clone();
        invalid
            .cairo_path_appearance
            .as_deref_mut()
            .unwrap()
            .sheen_factor = f64::NAN;
        assert!(!valid_compiled_spatial(Some(&invalid)));
        let mut mesh = state;
        mesh.draw_kind = CompiledSpatialDrawKind::Mesh;
        assert!(!valid_compiled_spatial(Some(&mesh)));
    }

    #[test]
    fn spatial_track_capabilities_distinguish_path_reveal_mesh_color_and_light_opacity() {
        let mesh = CompiledSpatialState {
            world: noon_core::SemanticWorldTransform3D::IDENTITY,
            camera_projection: None,
            camera_profile: None,
            camera_motions: None,
            material: noon_core::SemanticSpatialMaterial::Unlit,
            point_light: false,
            composition_domain: noon_core::SemanticSpatialCompositionDomain::World,
            draw_kind: CompiledSpatialDrawKind::Mesh,
            spatial_anchor_family: None,
            fixed_orientation_center: None,
            cairo_path_appearance: None,
        };
        let light = CompiledSpatialState {
            point_light: true,
            ..mesh.clone()
        };
        let track = |property, values| TrackDefinition {
            id: TrackId::new(1),
            object: ObjectId::new(1),
            property,
            values,
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let opaque_fill = track(
            Property::Fill,
            TrackValues::Color {
                from: Some(noon_core::Color::WHITE),
                to: Some(noon_core::Color::BLUE),
            },
        );
        assert!(valid_track_for_spatial(&opaque_fill, Some(&mesh), true));
        let translucent_fill = track(
            Property::Fill,
            TrackValues::Color {
                from: Some(noon_core::Color::WHITE),
                to: Some(noon_core::Color::rgba(0.0, 0.0, 1.0, 0.99)),
            },
        );
        assert!(!valid_track_for_spatial(
            &translucent_fill,
            Some(&mesh),
            true
        ));
        let opacity = track(
            Property::Opacity,
            TrackValues::Scalar { from: 1.0, to: 0.0 },
        );
        assert!(!valid_track_for_spatial(&opacity, Some(&mesh), true));
        assert!(valid_track_for_spatial(&opacity, Some(&light), true));
        let path = CompiledSpatialState {
            draw_kind: CompiledSpatialDrawKind::Planar,
            ..mesh.clone()
        };
        let reveal = track(Property::Reveal, TrackValues::Scalar { from: 0.0, to: 1.0 });
        assert!(valid_track_for_spatial(&reveal, Some(&path), true));
        assert!(!valid_track_for_spatial(&reveal, Some(&path), false));
        assert!(!valid_track_for_spatial(&reveal, Some(&mesh), true));
        let cairo = CompiledSpatialState {
            material: noon_core::SemanticSpatialMaterial::CairoPath,
            ..path
        };
        assert!(!valid_track_for_spatial(&reveal, Some(&cairo), true));
    }
}
