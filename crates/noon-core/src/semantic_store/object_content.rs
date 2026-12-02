use crate::{Color, GeometryRef, SemanticImageContent, SemanticProjection3D, TextResourceHandle};
use crate::{
    SemanticNodeId, SemanticPresentation, SemanticSignalValueKind,
    SemanticSpatialCompositionDomain, SemanticSpatialCompositionDomainError,
    SemanticSpatialMaterial, SemanticSpatialProperties, SemanticStyle, SemanticTransform,
    SemanticVec3, StoredGeometry,
};
use std::sync::Arc;

/// Receiver-owned baseline for Manim-compatible text presentation queries.
///
/// Content replacement deliberately preserves this declaration: current ink
/// bounds may change, while the receiver's initial font size and height remain
/// the scale reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextPresentationBaseline {
    pub initial_font_size: f64,
    pub initial_height: f64,
}

impl TextPresentationBaseline {
    pub fn new(initial_font_size: f64, initial_height: f64) -> Option<Self> {
        (initial_font_size.is_finite()
            && initial_font_size > 0.0
            && initial_height.is_finite()
            && initial_height >= 0.0)
            .then_some(Self {
                initial_font_size,
                initial_height,
            })
    }
}

/// Retained native text inputs that cannot be recovered from shaped glyphs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticPlainText {
    pub font: String,
    pub font_size: f32,
    pub line_spacing: f32,
}

/// Constructor inputs for text that the visual authoring codec can rebuild.
#[derive(Clone, Debug, PartialEq)]
pub enum SemanticAuthoredText {
    Plain(SemanticPlainText),
    Typst { font_size: f32 },
}

mod coordinate_role;
pub use coordinate_role::{SemanticNumberLineRole, SemanticNumberLineScale};
mod angle_role;
pub use angle_role::SemanticAngleRole;
mod function_plot_role;
pub use function_plot_role::SemanticFunctionPlotRole;
mod decimal_number;
pub use decimal_number::{SemanticDecimalNumber, SemanticNumericTextBinding};

/// Authored numeric input and constructor paint for an ordinary chart rectangle.
///
/// This is optional object metadata rather than a [`SemanticObjectRole`] variant:
/// bar values cannot be recovered from geometry after user transforms/styles, but
/// they must not enlarge the role carried by every ordinary semantic object.
#[derive(Clone, Copy, Debug)]
pub struct SemanticBarMetadata {
    pub value: f64,
    pub original_color: crate::Color,
    pub width: f64,
    pub fill_opacity: f64,
    pub stroke_width: f64,
}

impl PartialEq for SemanticBarMetadata {
    fn eq(&self, other: &Self) -> bool {
        self.bits() == other.bits()
    }
}
impl Eq for SemanticBarMetadata {}
impl std::hash::Hash for SemanticBarMetadata {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.bits().hash(state);
    }
}
impl SemanticBarMetadata {
    fn bits(&self) -> [u64; 8] {
        [
            self.value,
            self.width,
            self.fill_opacity,
            self.stroke_width,
            f64::from(self.original_color.red),
            f64::from(self.original_color.green),
            f64::from(self.original_color.blue),
            f64::from(self.original_color.alpha),
        ]
        .map(|v| if v == 0.0 { 0 } else { v.to_bits() })
    }
    pub fn is_valid(&self) -> bool {
        self.value.is_finite()
            && self.width.is_finite()
            && self.width > 0.0
            && self.fill_opacity.is_finite()
            && (0.0..=1.0).contains(&self.fill_opacity)
            && self.stroke_width.is_finite()
            && self.stroke_width >= 0.0
            && [
                self.original_color.red,
                self.original_color.green,
                self.original_color.blue,
                self.original_color.alpha,
            ]
            .into_iter()
            .all(f32::is_finite)
    }
}

/// Target authored content carried by one semantic object.
///
/// Cheap analytic geometry stays inline through [`StoredGeometry`]. Heavy geometry
/// is represented only by the existing generation/version-safe resource handle,
/// and text is represented by its existing immutable resource handle. This type
/// deliberately contains no semantic node identity, legacy `ObjectId`, execution
/// slot, frontend identity, or renderer identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SemanticObjectContent {
    Geometry(StoredGeometry),
    Text(TextResourceHandle),
    Image(SemanticImageContent),
}

impl SemanticObjectContent {
    pub const fn geometry(self) -> Option<StoredGeometry> {
        match self {
            Self::Geometry(content) => Some(content),
            Self::Text(_) | Self::Image(_) => None,
        }
    }

    pub const fn image(self) -> Option<SemanticImageContent> {
        match self {
            Self::Image(content) => Some(content),
            Self::Geometry(_) | Self::Text(_) => None,
        }
    }

    pub const fn text(self) -> Option<TextResourceHandle> {
        match self {
            Self::Geometry(_) | Self::Image(_) => None,
            Self::Text(handle) => Some(handle),
        }
    }
}

impl From<SemanticImageContent> for SemanticObjectContent {
    fn from(value: SemanticImageContent) -> Self {
        Self::Image(value)
    }
}

impl From<StoredGeometry> for SemanticObjectContent {
    fn from(value: StoredGeometry) -> Self {
        Self::Geometry(value)
    }
}

impl From<TextResourceHandle> for SemanticObjectContent {
    fn from(value: TextResourceHandle) -> Self {
        Self::Text(value)
    }
}

/// Immutable authored policy needed by one Arrow shaft dependency.
///
/// The visible shaft width may be capped by current Arrow length, so retaining
/// only `SemanticStyle::stroke_width` loses the constructor value required by a
/// later Manim-compatible resize. This payload remains Semantic Scene state; the
/// runtime and renderer continue to consume only ordinary geometry/style values.
#[derive(Clone, Copy, Debug)]
pub struct SemanticArrowShaftRole {
    initial_stroke_width: f64,
    max_stroke_width_to_length_ratio: f64,
}

impl SemanticArrowShaftRole {
    pub const fn new(initial_stroke_width: f64, max_stroke_width_to_length_ratio: f64) -> Self {
        Self {
            initial_stroke_width,
            max_stroke_width_to_length_ratio,
        }
    }

    pub const fn initial_stroke_width(self) -> f64 {
        self.initial_stroke_width
    }

    pub const fn max_stroke_width_to_length_ratio(self) -> f64 {
        self.max_stroke_width_to_length_ratio
    }

    pub fn is_valid(self) -> bool {
        self.initial_stroke_width.is_finite()
            && self.initial_stroke_width >= 0.0
            && self.max_stroke_width_to_length_ratio.is_finite()
            && self.max_stroke_width_to_length_ratio >= 0.0
    }

    fn canonical_bits(value: f64) -> u64 {
        if value == 0.0 {
            0
        } else {
            value.to_bits()
        }
    }
}

impl PartialEq for SemanticArrowShaftRole {
    fn eq(&self, other: &Self) -> bool {
        Self::canonical_bits(self.initial_stroke_width)
            == Self::canonical_bits(other.initial_stroke_width)
            && Self::canonical_bits(self.max_stroke_width_to_length_ratio)
                == Self::canonical_bits(other.max_stroke_width_to_length_ratio)
    }
}

impl Eq for SemanticArrowShaftRole {}

impl std::hash::Hash for SemanticArrowShaftRole {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Self::canonical_bits(self.initial_stroke_width).hash(state);
        Self::canonical_bits(self.max_stroke_width_to_length_ratio).hash(state);
    }
}

/// Authoritative pairing for one retained 2D inset view.
///
/// The display remains an ordinary semantic rectangle. This role only identifies
/// the ordinary frame whose effective runtime transform supplies the inset camera
/// and whether the display may recursively capture itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SemanticInset2DViewRole {
    pub camera_frame: SemanticNodeId,
    pub capture_own_display: bool,
}

impl SemanticInset2DViewRole {
    pub const fn new(camera_frame: SemanticNodeId) -> Self {
        Self {
            camera_frame,
            capture_own_display: false,
        }
    }

    pub const fn capture_own_display(mut self, capture: bool) -> Self {
        self.capture_own_display = capture;
        self
    }
}

/// Scene-level role carried by an ordinary semantic object.
///
/// Roles describe how shared semantic scene state interprets an object; they do
/// not create a second renderer/runtime object model. In particular, a 2D camera
/// remains an ordinary semantic frame object whose effective execution transform
/// determines the renderer-facing [`crate::Camera2DState`]. Arrow component roles
/// retain only the dependency information required to keep shaft/tip mutations
/// coherent; rendering still sees ordinary Line/path leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SemanticObjectRole {
    #[default]
    Ordinary,
    Camera2D,
    Camera3D,
    PointLight3D,
    Inset2DView(SemanticInset2DViewRole),
    ArrowShaft(SemanticArrowShaftRole),
    ArrowEndTip,
    ArrowStartTip,
    /// Scalar range of an ordinary coordinate shaft; no renderer specialization.
    NumberLine(SemanticNumberLineRole),
    /// An ordinary retained coordinate tip, independent of sibling order.
    CoordinateTip,
    /// Parameter interval of an ordinary sampled graph path.
    FunctionPlot(SemanticFunctionPlotRole),
    /// Nominal constructor value of an ordinary Angle arc; no renderer specialization.
    Angle(SemanticAngleRole),
    /// Identifies an ordinary retained rectangle in a Manim SampleSpace horizontal partition.
    SampleSpaceHorizontalPart,
    /// Identifies an ordinary retained rectangle in a Manim SampleSpace vertical partition.
    SampleSpaceVerticalPart,
    /// Authored axis membership of an ordinary NumberPlane grid line.
    NumberPlaneGridLine {
        horizontal: bool,
    },
}

impl SemanticObjectRole {
    pub fn is_valid(self) -> bool {
        match self {
            Self::ArrowShaft(policy) => policy.is_valid(),
            Self::NumberLine(range) => range.is_valid(),
            Self::FunctionPlot(range) => range.is_valid(),
            Self::Angle(value) => value.is_valid(),
            Self::Ordinary
            | Self::Camera2D
            | Self::Camera3D
            | Self::PointLight3D
            | Self::Inset2DView(_)
            | Self::ArrowEndTip
            | Self::ArrowStartTip
            | Self::CoordinateTip
            | Self::NumberPlaneGridLine { .. }
            | Self::SampleSpaceHorizontalPart
            | Self::SampleSpaceVerticalPart => true,
        }
    }
}

/// Stable authored object properties that may be driven by native-reactive signals.
///
/// These names describe semantic state, not execution slots or legacy timeline
/// properties. Painter priority uses the discrete semantic ordering transaction;
/// content/paint replacement also remains a separate
/// mutation class rather than being forced into the scalar/vector signal model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticObjectProperty {
    Presence,
    /// Fraction of a retained vector path revealed in drawable-curve order.
    Reveal,
    Translation,
    Scale,
    RotationZ,
    FillOpacity,
    StrokeOpacity,
    StrokeWidth,
    Emission,
    ObjectOpacity,
}

impl SemanticObjectProperty {
    pub const fn value_kind(self) -> SemanticSignalValueKind {
        match self {
            Self::Presence => SemanticSignalValueKind::Bool,
            Self::Translation | Self::Scale => SemanticSignalValueKind::Vec3,
            Self::Reveal
            | Self::RotationZ
            | Self::FillOpacity
            | Self::StrokeOpacity
            | Self::StrokeWidth
            | Self::Emission
            | Self::ObjectOpacity => SemanticSignalValueKind::Scalar,
        }
    }
}

/// One authored native-reactive binding from a semantic signal to an object property.
///
/// The target object owns this declaration. Signal identity uses the same
/// scene-global generational [`SemanticNodeId`] as every semantic entity; lowering
/// may derive execution slots later but those are not authored identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SemanticSignalBinding {
    signal: SemanticNodeId,
    property: SemanticObjectProperty,
    authored_order: u64,
}

impl SemanticSignalBinding {
    pub(crate) const fn new(signal: SemanticNodeId, property: SemanticObjectProperty) -> Self {
        Self {
            signal,
            property,
            authored_order: 0,
        }
    }

    pub const fn signal(self) -> SemanticNodeId {
        self.signal
    }

    pub const fn property(self) -> SemanticObjectProperty {
        self.property
    }

    pub const fn authored_order(self) -> u64 {
        self.authored_order
    }

    pub(crate) fn set_authored_order(&mut self, order: u64) {
        self.authored_order = order;
    }
}

/// One target authored presentation payload for a semantic object.
///
/// Identity and family/lifecycle relationships belong to `SemanticNode`; immutable
/// heavy content belongs to the existing resource arenas. This value owns the
/// mutable authored content reference, high-precision transform, semantic style,
/// painter metadata, scene role, and typed native-reactive property bindings that
/// frontends must share.
///
/// Bounds are intentionally absent. Layout-accurate and conservative bounds are
/// derived from content + transform + style (and may be cached as disposable
/// derived data), so they cannot drift into a second mutable authored truth.
#[derive(Clone, Debug, PartialEq)]
pub struct SemanticObjectState {
    pub content: SemanticObjectContent,
    pub transform: SemanticTransform,
    pub style: SemanticStyle,
    /// Current Manim sheen direction; the renderer may ignore it while
    /// `sheen_factor` remains zero, but getters and future style operations
    /// must observe the authored value.
    pub sheen_direction: crate::SemanticSheenDirection,
    presentation: SemanticPresentation,
    role: SemanticObjectRole,
    view_color_profile: crate::ViewColorProfile,
    // Numeric inputs are only present on DecimalNumber objects. Keep ordinary
    // semantic objects to one optional pointer rather than embedding the
    // metadata payload in every authored object state.
    decimal_number: Option<Arc<SemanticDecimalNumber>>,
    text_presentation_baseline: Option<TextPresentationBaseline>,
    authored_text: Option<Arc<(TextResourceHandle, SemanticAuthoredText)>>,
    /// Optional, pointer-sized BarChart source metadata. The immutable payload
    /// is allocated only for retained chart bars, so ordinary scene objects do
    /// not carry a BarChart-sized role variant.
    bar_metadata: Option<Arc<SemanticBarMetadata>>,
    signal_bindings: Vec<SemanticSignalBinding>,
    /// One authored primary-click action. The runtime owns any active
    /// invocation; this declaration is only the language-neutral trigger/action.
    /// Unbound objects pay one pointer, with allocation only for declared actions.
    click_action: Option<Arc<SemanticClickAction>>,
    viewer_draggable: bool,
    /// Camera projection, non-default material, and non-default composition
    /// domain share one optional immutable payload. Ordinary 2D objects keep no
    /// spatial metadata allocation.
    spatial_properties: Option<Arc<SemanticSpatialProperties>>,
}

/// Typed viewer transport request. The execution session emits it only after a
/// click's input transaction commits; the admitted playback owner then applies it.
/// These requests do not author timeline events, change gains, or create a clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackControl {
    /// Toggle the admitted viewer transport between playing and paused.
    TogglePlayback,
    /// Seek to the admitted beginning while preserving play/pause state.
    Restart,
    /// Seek to the strict previous section through shared section navigation.
    PreviousSection,
    /// Seek to the strict next section through shared section navigation.
    NextSection,
    /// Toggle viewer mute without editing an authored clip's gain.
    ToggleAudioMuted,
}

/// The one authored primary-click action on an analytic object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SemanticClickAction {
    Indicate(SemanticClickIndicate),
    GlowPulse(SemanticClickGlowPulse),
    Playback(PlaybackControl),
}

impl SemanticClickAction {
    pub fn is_valid(self) -> bool {
        match self {
            Self::Indicate(indication) => indication.is_valid(),
            Self::GlowPulse(pulse) => pulse.is_valid(),
            Self::Playback(_) => true,
        }
    }
}

/// Typed authored `click -> GlowPulse` declaration for one analytic object.
///
/// Registration stores only the requested peak and timing. Activation captures
/// the current glow through the shared execution session; the declaration owns
/// no attachment, captured baseline, animation clock, or runtime channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticClickGlowPulse {
    intensity: f64,
    run_time: f64,
    rate_func: crate::RateFunction,
    reverse_rate_function: bool,
}

impl SemanticClickGlowPulse {
    pub const fn new(
        intensity: f64,
        run_time: f64,
        rate_func: crate::RateFunction,
        reverse_rate_function: bool,
    ) -> Self {
        Self {
            intensity,
            run_time,
            rate_func,
            reverse_rate_function,
        }
    }

    pub const fn intensity(self) -> f64 {
        self.intensity
    }

    pub const fn run_time(self) -> f64 {
        self.run_time
    }

    pub const fn rate_func(self) -> crate::RateFunction {
        self.rate_func
    }

    pub const fn reverse_rate_function(self) -> bool {
        self.reverse_rate_function
    }

    pub fn is_valid(self) -> bool {
        crate::EffectUpdate::default()
            .intensity(self.intensity)
            .prepare(crate::Glow::default())
            .is_ok()
            && self.run_time.is_finite()
            && self.run_time > 0.0
            && self.rate_func.preserves_unit_interval()
    }
}

/// Typed authored `click -> Indicate` declaration for one analytic object.
///
/// The action is always restoring (`there_and_back`); only its scale, color,
/// and duration are authored. Keeping this value on its target makes overwrite,
/// cloning, and node retirement bounded by that object's lifetime.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticClickIndicate {
    scale_factor: f64,
    color: Color,
    run_time: f64,
}

impl SemanticClickIndicate {
    pub const fn new(scale_factor: f64, color: Color, run_time: f64) -> Self {
        Self {
            scale_factor,
            color,
            run_time,
        }
    }

    pub const fn scale_factor(self) -> f64 {
        self.scale_factor
    }
    pub const fn color(self) -> Color {
        self.color
    }
    pub const fn run_time(self) -> f64 {
        self.run_time
    }

    pub fn is_valid(self) -> bool {
        self.scale_factor.is_finite()
            && (self.scale_factor as f32) > 0.0
            && self.scale_factor <= f64::from(f32::MAX)
            && self.run_time.is_finite()
            && self.run_time > 0.0
            && [
                self.color.red,
                self.color.green,
                self.color.blue,
                self.color.alpha,
            ]
            .into_iter()
            .all(|component| component.is_finite() && (0.0..=1.0).contains(&component))
    }
}

impl SemanticObjectState {
    pub fn new(content: impl Into<SemanticObjectContent>) -> Self {
        Self {
            content: content.into(),
            transform: SemanticTransform::default(),
            style: SemanticStyle::default(),
            sheen_direction: crate::SemanticSheenDirection::DEFAULT,
            presentation: SemanticPresentation::default(),
            role: SemanticObjectRole::default(),
            view_color_profile: crate::ViewColorProfile::Compatibility,
            decimal_number: None,
            text_presentation_baseline: None,
            authored_text: None,
            bar_metadata: None,
            signal_bindings: Vec::new(),
            click_action: None,
            viewer_draggable: false,
            spatial_properties: None,
        }
    }

    /// Return receiver-owned state with target visual state.
    ///
    /// Persistent `become` keeps painter provenance, role, BarChart metadata,
    /// bindings and identity on the receiver while copying the target's content,
    /// transform and style.
    /// Keep this as an exhaustive struct literal: adding a new authored-state field
    /// must fail to compile until its ownership is explicitly classified here.
    pub fn with_visual_state_from(&self, target: &Self) -> Self {
        let mut copied = Self {
            content: target.content,
            transform: target.transform,
            style: target.style.clone(),
            sheen_direction: target.sheen_direction,
            presentation: self.presentation,
            role: self.role,
            // Camera/view meaning stays with the receiver, like its role.
            view_color_profile: self.view_color_profile,
            // Manim become replaces geometry and paint, not the receiver's
            // number or formatting inputs. Explicit set_value changes those.
            decimal_number: self.decimal_number.clone(),
            text_presentation_baseline: self.text_presentation_baseline,
            authored_text: target.authored_text.clone(),
            bar_metadata: self.bar_metadata.clone(),
            signal_bindings: self.signal_bindings.clone(),
            click_action: self.click_action.clone(),
            viewer_draggable: self.viewer_draggable,
            spatial_properties: self.spatial_properties.clone(),
        };
        // Visual copy may replace a camera pose, so retain its projection
        // declaration while dropping a profile that no longer derives it.
        if copied.camera_profile().is_some() {
            copied.set_transform(target.transform);
        }
        copied
    }

    pub const fn viewer_draggable(&self) -> bool {
        self.viewer_draggable
    }

    pub(crate) fn set_viewer_draggable(&mut self, enabled: bool) {
        self.viewer_draggable = enabled;
    }

    pub const fn presentation(&self) -> SemanticPresentation {
        self.presentation
    }

    pub const fn draw_enabled(&self) -> bool {
        self.presentation.draw_enabled
    }

    pub fn set_draw_enabled(&mut self, enabled: bool) {
        self.presentation.draw_enabled = enabled;
    }

    pub const fn z_index(&self) -> f64 {
        self.presentation.z_index
    }

    pub fn set_z_index(&mut self, z_index: impl Into<f64>) {
        self.presentation.z_index = z_index.into();
    }

    pub const fn insertion_order(&self) -> u64 {
        self.presentation.insertion_order
    }

    /// A copied animation endpoint has its own store-assigned painter tie-break.
    pub fn matches_authored_state_of(&self, source: &Self) -> bool {
        let mut candidate = self.clone();
        candidate.presentation.insertion_order = source.presentation.insertion_order;
        &candidate == source
    }

    pub const fn view_color_profile(&self) -> crate::ViewColorProfile {
        self.view_color_profile
    }

    pub(crate) fn set_view_color_profile(&mut self, profile: crate::ViewColorProfile) {
        self.view_color_profile = profile;
    }

    pub const fn role(&self) -> SemanticObjectRole {
        self.role
    }

    pub fn set_role(&mut self, role: SemanticObjectRole) {
        self.role = role;
        if role != SemanticObjectRole::Camera2D {
            self.view_color_profile = crate::ViewColorProfile::Compatibility;
        }
    }

    pub fn camera_projection(&self) -> Option<SemanticProjection3D> {
        self.spatial_properties
            .as_deref()
            .and_then(|properties| properties.camera_projection())
    }

    pub fn camera_profile(&self) -> Option<crate::ManimCamera3DProfile> {
        self.spatial_properties
            .as_deref()
            .and_then(|properties| properties.camera_profile())
    }

    pub fn camera_motions(&self) -> &[crate::CameraAngularMotion] {
        self.spatial_properties
            .as_deref()
            .map_or(&[], |properties| properties.camera_motions())
    }

    /// Replace this camera's authored native driver occurrences. No evaluation or clock is stored here.
    pub fn set_camera_motions(
        &mut self,
        motions: std::sync::Arc<[crate::CameraAngularMotion]>,
    ) -> Result<(), crate::SemanticManimCameraProfileError> {
        if self.role != SemanticObjectRole::Camera3D {
            return Err(crate::SemanticManimCameraProfileError::RequiresCamera3D);
        }
        if (self.camera_profile().is_none() && motions.iter().any(|motion| motion.end().is_none()))
            || !crate::camera_motion_history_is_valid(&motions)
        {
            return Err(crate::SemanticManimCameraProfileError::InvalidProfile);
        }
        let properties = self
            .spatial_properties()
            .expect("profile camera has spatial properties")
            .with_camera_motions((!motions.is_empty()).then_some(motions));
        self.spatial_properties = Some(Arc::new(properties));
        Ok(())
    }

    pub fn spatial_material(&self) -> SemanticSpatialMaterial {
        self.spatial_properties
            .as_deref()
            .map_or(SemanticSpatialMaterial::Unlit, |properties| {
                properties.material()
            })
    }

    pub fn spatial_composition_domain(&self) -> SemanticSpatialCompositionDomain {
        self.spatial_properties
            .as_deref()
            .map_or(SemanticSpatialCompositionDomain::World, |properties| {
                properties.composition_domain()
            })
    }

    pub fn spatial_anchor_family(&self) -> Option<SemanticNodeId> {
        self.spatial_properties
            .as_deref()
            .and_then(|properties| properties.anchor_family())
    }

    pub fn spatial_properties(&self) -> Option<SemanticSpatialProperties> {
        self.spatial_properties.as_deref().cloned()
    }

    /// Check the bounded opaque World-path paint profile against the final
    /// authored state. Meshes, text, lights and planar/overlay paths keep their
    /// own appearance rules. Resource lookup is constant work per affected row.
    pub fn world_path_style_is_supported(&self, resources: &crate::GeometryResourceArena) -> bool {
        if self.spatial_composition_domain() != SemanticSpatialCompositionDomain::World
            || matches!(
                self.role,
                SemanticObjectRole::Camera3D | SemanticObjectRole::PointLight3D
            )
            || (self.spatial_material() != SemanticSpatialMaterial::CairoPath
                && !self.spatial_material().is_sketch_silhouette()
                && !matches!(
                    self.transform.orientation,
                    crate::SemanticOrientation::Spatial(_)
                ))
        {
            return true;
        }
        let path = match self.content.geometry() {
            Some(StoredGeometry::Resource(handle)) => {
                matches!(
                    resources.get(handle),
                    Some(crate::GeometryResource::VectorPath(_))
                )
            }
            Some(_) => true,
            None => false,
        };
        if !path {
            return true;
        }
        let paint_supported = |paint: Option<&crate::SemanticPaint>, opacity: f64| {
            if !(0.0..=1.0).contains(&opacity) {
                return false;
            }
            match paint {
                None => true,
                Some(
                    crate::SemanticPaint::LinearGradient(_)
                    | crate::SemanticPaint::RadialGradient(_)
                    | crate::SemanticPaint::Noise(_)
                    | crate::SemanticPaint::Hatch(_)
                    | crate::SemanticPaint::Image(_),
                ) => false,
                Some(crate::SemanticPaint::Solid(color)) => {
                    let alpha = f64::from(color.alpha) * opacity;
                    [color.red, color.green, color.blue, color.alpha]
                        .into_iter()
                        .all(|channel| (0.0..=1.0).contains(&channel))
                        && (alpha == 0.0 || alpha * self.style.object_opacity == 1.0)
                }
            }
        };
        (0.0..=1.0).contains(&self.style.object_opacity)
            && self.style.stroke_width.is_finite()
            && (0.0..=f64::from(f32::MAX)).contains(&self.style.stroke_width)
            && self.style.background_stroke_width.is_finite()
            && (0.0..=f64::from(f32::MAX)).contains(&self.style.background_stroke_width)
            && paint_supported(self.style.fill.as_ref(), self.style.fill_opacity)
            && paint_supported(self.style.stroke.as_ref(), self.style.stroke_opacity)
            && paint_supported(
                self.style.background_stroke.as_ref(),
                self.style.background_stroke_opacity,
            )
    }

    /// Authored UV-cell identity for one leaf in a sampled Surface family.
    pub fn surface_uv_cell(&self) -> Option<[usize; 2]> {
        self.spatial_properties
            .as_deref()
            .and_then(|properties| properties.surface_uv_cell())
    }

    /// Retain the sampled cell's UV role in this object's shared semantic state.
    pub fn set_surface_uv_cell(&mut self, cell: Option<[usize; 2]>) {
        let properties = self
            .spatial_properties()
            .unwrap_or_default()
            .with_surface_uv_cell(cell);
        self.spatial_properties = (!properties.is_default()).then(|| Arc::new(properties));
    }

    fn update_spatial_properties(
        &mut self,
        camera_projection: Option<SemanticProjection3D>,
        camera_profile: Option<crate::ManimCamera3DProfile>,
        material: SemanticSpatialMaterial,
        composition_domain: SemanticSpatialCompositionDomain,
        anchor_family: Option<SemanticNodeId>,
    ) {
        let properties = SemanticSpatialProperties::new(
            camera_projection,
            camera_profile,
            material,
            composition_domain,
            anchor_family,
        )
        .with_camera_motions(
            self.spatial_properties
                .as_deref()
                .and_then(|properties| properties.camera_motions_arc()),
        )
        .with_surface_uv_cell(
            self.spatial_properties
                .as_deref()
                .and_then(|properties| properties.surface_uv_cell()),
        )
        .with_cairo_path_appearance(
            self.spatial_properties
                .as_deref()
                .and_then(|properties| properties.cairo_path_appearance()),
        );
        self.spatial_properties = (!properties.is_default()).then(|| Arc::new(properties));
    }

    pub fn set_spatial_material(&mut self, material: SemanticSpatialMaterial) {
        self.update_spatial_properties(
            self.camera_projection(),
            self.camera_profile(),
            material,
            self.spatial_composition_domain(),
            self.spatial_anchor_family(),
        );
    }

    pub fn cairo_path_appearance(&self) -> Option<crate::SemanticCairoPathAppearance> {
        self.spatial_properties
            .as_deref()
            .and_then(|properties| properties.cairo_path_appearance())
    }

    /// Configure path sheen and optional bounds-derived gradient anchors before
    /// the ordinary object transaction publishes this appearance.
    pub fn set_cairo_path_appearance(
        &mut self,
        appearance: crate::SemanticCairoPathAppearance,
    ) -> Result<(), SemanticSpatialCompositionDomainError> {
        if self.spatial_material() != SemanticSpatialMaterial::CairoPath || !appearance.is_valid() {
            return Err(SemanticSpatialCompositionDomainError::InvalidCairoPathAppearance);
        }
        let properties = self
            .spatial_properties()
            .expect("CairoPath has spatial properties")
            .with_cairo_path_appearance(Some(appearance));
        self.spatial_properties = Some(Arc::new(properties));
        Ok(())
    }

    /// Set the projection for a Camera3D declaration. The role is authored
    /// separately with `set_role`; admission checks that both agree.
    pub fn set_camera_projection(
        &mut self,
        projection: Option<SemanticProjection3D>,
    ) -> Result<(), SemanticCameraDeclarationError> {
        if projection.is_some_and(|value| !value.is_valid()) {
            return Err(SemanticCameraDeclarationError::InvalidProjection);
        }
        self.update_spatial_properties(
            projection,
            None,
            self.spatial_material(),
            self.spatial_composition_domain(),
            self.spatial_anchor_family(),
        );
        Ok(())
    }

    /// Set the canonical Manim profile and derive world pose and perspective
    /// projection together. The profile remains the sole authored camera
    /// coordinate representation for animated camera motion.
    pub fn set_camera_profile(
        &mut self,
        profile: crate::ManimCamera3DProfile,
        near: f64,
        far: f64,
    ) -> Result<(), crate::SemanticManimCameraProfileError> {
        if self.role != SemanticObjectRole::Camera3D {
            return Err(crate::SemanticManimCameraProfileError::RequiresCamera3D);
        }
        if self
            .camera_motions()
            .last()
            .is_some_and(|motion| motion.end().is_none())
        {
            return Err(crate::SemanticManimCameraProfileError::AmbientMotionOwnsCamera);
        }
        let camera = profile
            .camera(near, far)
            .ok_or(crate::SemanticManimCameraProfileError::InvalidProfile)?;
        let world = crate::SemanticWorldTransform3D::new(
            camera.position,
            camera.orientation,
            SemanticVec3::new(1.0, 1.0, 1.0),
        )
        .ok_or(crate::SemanticManimCameraProfileError::InvalidProfile)?;
        self.transform = world.into();
        self.update_spatial_properties(
            Some(camera.projection),
            Some(profile),
            self.spatial_material(),
            self.spatial_composition_domain(),
            self.spatial_anchor_family(),
        );
        Ok(())
    }

    /// Replace an authored transform and invalidate any cached canonical camera
    /// profile. Direct pose writes cannot silently leave stale Euler coordinates.
    pub fn set_transform(&mut self, transform: SemanticTransform) {
        self.transform = transform;
        if self.camera_profile().is_some() {
            self.update_spatial_properties(
                self.camera_projection(),
                None,
                self.spatial_material(),
                self.spatial_composition_domain(),
                self.spatial_anchor_family(),
            );
        }
    }

    pub fn set_spatial_composition_domain(
        &mut self,
        domain: SemanticSpatialCompositionDomain,
    ) -> Result<(), SemanticSpatialCompositionDomainError> {
        self.set_spatial_composition_domain_with_anchor(domain, None)
    }

    pub(crate) fn set_spatial_composition_domain_with_anchor(
        &mut self,
        domain: SemanticSpatialCompositionDomain,
        anchor_family: Option<SemanticNodeId>,
    ) -> Result<(), SemanticSpatialCompositionDomainError> {
        if matches!(
            self.role,
            SemanticObjectRole::Camera3D | SemanticObjectRole::PointLight3D
        ) && domain != SemanticSpatialCompositionDomain::World
        {
            return Err(SemanticSpatialCompositionDomainError::CameraOrLightMustRemainWorld);
        }
        if anchor_family.is_some()
            && domain != SemanticSpatialCompositionDomain::FixedOrientation
            && !(domain == SemanticSpatialCompositionDomain::World
                && self.spatial_material() == SemanticSpatialMaterial::CairoPath)
        {
            return Err(SemanticSpatialCompositionDomainError::AnchorRequiresFixedOrientation);
        }
        self.update_spatial_properties(
            self.camera_projection(),
            self.camera_profile(),
            self.spatial_material(),
            domain,
            anchor_family,
        );
        Ok(())
    }

    /// Whether role and optional projection metadata form a complete camera
    /// declaration suitable for semantic publication.
    pub fn camera_declaration_is_valid(&self) -> bool {
        let projection_valid = match (self.role, self.camera_projection()) {
            (SemanticObjectRole::Camera3D, Some(projection)) => {
                projection.is_valid() && self.camera_transform_is_valid(self.transform)
            }
            (SemanticObjectRole::Camera3D, None) => false,
            (_, None) => true,
            (_, Some(_)) => false,
        };
        projection_valid && self.camera_profile_cache_is_valid()
    }

    fn camera_profile_cache_is_valid(&self) -> bool {
        let Some(profile) = self.camera_profile() else {
            return true;
        };
        let Some(SemanticProjection3D::Perspective { near, far, .. }) = self.camera_projection()
        else {
            return false;
        };
        let Some(camera) = profile.camera(near, far) else {
            return false;
        };
        self.transform
            == crate::SemanticWorldTransform3D::new(
                camera.position,
                camera.orientation,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .expect("validated camera profile produces a finite unit-scale pose")
            .into()
            && self.camera_projection() == Some(camera.projection)
    }

    /// Validate all optional spatial declarations attached to this ordinary
    /// semantic object, including the effective pose constraints for a point light.
    pub fn spatial_declaration_is_valid(&self) -> bool {
        let material = self.spatial_material();
        if material.is_sketch_silhouette()
            && (!material.silhouette_is_valid()
                || self.role != SemanticObjectRole::Ordinary
                || self.spatial_composition_domain() != SemanticSpatialCompositionDomain::World)
        {
            return false;
        }
        self.camera_declaration_is_valid()
            && (self.camera_motions().is_empty()
                || (self.role == SemanticObjectRole::Camera3D
                    && (self.camera_profile().is_some()
                        || self
                            .camera_motions()
                            .iter()
                            .all(|motion| motion.end().is_some()))
                    && crate::camera_motion_history_is_valid(self.camera_motions())))
            && (!matches!(
                self.role,
                SemanticObjectRole::Camera3D | SemanticObjectRole::PointLight3D
            ) || self.spatial_composition_domain() == SemanticSpatialCompositionDomain::World)
            && (self.spatial_anchor_family().is_none()
                || self.spatial_composition_domain()
                    == SemanticSpatialCompositionDomain::FixedOrientation
                || (self.spatial_material() == SemanticSpatialMaterial::CairoPath
                    && self.spatial_composition_domain()
                        == SemanticSpatialCompositionDomain::World))
            && (self.spatial_material() != SemanticSpatialMaterial::CairoPath
                || (self.spatial_composition_domain() == SemanticSpatialCompositionDomain::World
                    && self
                        .cairo_path_appearance()
                        .is_some_and(|appearance| appearance.is_valid())))
            && (self.role != SemanticObjectRole::PointLight3D
                || (self.transform.world_transform().is_some()
                    && self.transform.scale == SemanticVec3::new(1.0, 1.0, 1.0)))
            && (self.spatial_material() != SemanticSpatialMaterial::PointLit
                || [
                    self.transform.scale.x,
                    self.transform.scale.y,
                    self.transform.scale.z,
                ]
                .into_iter()
                .all(|scale| scale != 0.0))
    }

    pub(crate) fn camera_transform_is_valid(&self, transform: SemanticTransform) -> bool {
        transform.world_transform().is_some() && transform.scale == SemanticVec3::new(1.0, 1.0, 1.0)
    }

    pub const fn text_presentation_baseline(&self) -> Option<TextPresentationBaseline> {
        self.text_presentation_baseline
    }

    pub fn with_authored_text(
        mut self,
        resource: TextResourceHandle,
        input: Option<SemanticAuthoredText>,
    ) -> Self {
        self.authored_text = input.map(|input| Arc::new((resource, input)));
        self
    }

    pub(crate) fn set_authored_text(
        &mut self,
        resource: TextResourceHandle,
        input: SemanticAuthoredText,
    ) {
        self.authored_text = Some(Arc::new((resource, input)));
    }

    pub(crate) fn remap_authored_text_resource(
        &mut self,
        previous: TextResourceHandle,
        current: TextResourceHandle,
    ) {
        if let Some(authored) = self
            .authored_text
            .as_mut()
            .filter(|entry| entry.0 == previous)
        {
            Arc::make_mut(authored).0 = current;
        }
    }

    pub fn authored_text(&self) -> Option<&SemanticAuthoredText> {
        let (handle, input) = self.authored_text.as_deref()?;
        (self.content.text() == Some(*handle)).then_some(input)
    }

    pub fn set_text_presentation_baseline(&mut self, baseline: TextPresentationBaseline) {
        self.text_presentation_baseline = Some(baseline);
    }

    pub fn clear_text_presentation_baseline(&mut self) {
        self.text_presentation_baseline = None;
    }

    /// Receiver-owned DecimalNumber inputs, retained across visual replacement.
    /// A subsequent set_value reconstructs text from these authored inputs.
    pub fn decimal_number(&self) -> Option<&SemanticDecimalNumber> {
        self.decimal_number.as_deref()
    }

    pub fn set_decimal_number(&mut self, value: Option<SemanticDecimalNumber>) {
        self.decimal_number = value.map(Arc::new);
    }

    /// Authored BarChart source values for an ordinary retained rectangle.
    pub fn bar_metadata(&self) -> Option<&SemanticBarMetadata> {
        self.bar_metadata.as_deref()
    }

    /// Assign BarChart metadata through a semantic transaction when the object
    /// is published. This setter exists for detached construction only.
    pub fn set_bar_metadata(&mut self, metadata: Option<Arc<SemanticBarMetadata>>) {
        self.bar_metadata = metadata;
    }

    pub fn signal_bindings(&self) -> &[SemanticSignalBinding] {
        &self.signal_bindings
    }

    pub fn click_action(&self) -> Option<SemanticClickAction> {
        self.click_action.as_deref().copied()
    }

    pub fn set_click_action(&mut self, binding: Option<SemanticClickAction>) {
        self.click_action = binding.map(Arc::new);
    }

    pub(crate) fn signal_bindings_mut(&mut self) -> &mut Vec<SemanticSignalBinding> {
        &mut self.signal_bindings
    }

    /// Assign the stable painter-order tie break at semantic-store insertion.
    ///
    /// Frontends may author `z_index`, but insertion order belongs to the scene
    /// authority so independent wrappers cannot manufacture conflicting order.
    pub(crate) fn assign_insertion_order(&mut self, insertion_order: u64) {
        self.presentation.insertion_order = insertion_order;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticCameraDeclarationError {
    InvalidProjection,
}

impl std::fmt::Display for SemanticCameraDeclarationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidProjection => f.write_str("camera projection is invalid"),
        }
    }
}
impl std::error::Error for SemanticCameraDeclarationError {}

/// Immutable derived inputs of one composed source. Semantic family membership
/// remains in the store; these are existing execution identities in painter order.
/// The compiler validates isolation/containment before publishing this plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposedSource {
    members: Box<[crate::ObjectId]>,
    parent_scope: Option<crate::ObjectId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposedSourceError {
    Empty,
    Duplicate(crate::ObjectId),
    ParentIsMember(crate::ObjectId),
}

impl std::fmt::Display for ComposedSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid composed source: {self:?}")
    }
}
impl std::error::Error for ComposedSourceError {}

impl ComposedSource {
    pub fn new(
        members: impl IntoIterator<Item = crate::ObjectId>,
        parent_scope: Option<crate::ObjectId>,
    ) -> Result<Self, ComposedSourceError> {
        let members = members.into_iter().collect::<Box<[_]>>();
        if members.is_empty() {
            return Err(ComposedSourceError::Empty);
        }
        let mut seen = std::collections::HashSet::with_capacity(members.len());
        for &member in &members {
            if !seen.insert(member) {
                return Err(ComposedSourceError::Duplicate(member));
            }
        }
        if let Some(parent) = parent_scope.filter(|parent| seen.contains(parent)) {
            return Err(ComposedSourceError::ParentIsMember(parent));
        }
        Ok(Self {
            members,
            parent_scope,
        })
    }
    pub fn members(&self) -> &[crate::ObjectId] {
        &self.members
    }
    pub const fn parent_scope(&self) -> Option<crate::ObjectId> {
        self.parent_scope
    }
}

/// Renderer-independent lowered content referenced by one compiled object slot.
/// Execution and runtime share this payload and immutable resource references.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjectContentRef {
    Geometry(GeometryRef),
    Text(TextResourceHandle),
    Image(crate::RasterImageContentRef),
    /// Non-drawable execution target for a composed effect scope. This is a
    /// derived capture plan, never authored geometry or a second scene graph.
    Composed(Arc<ComposedSource>),
}

impl ObjectContentRef {
    pub const fn image(&self) -> Option<crate::RasterImageContentRef> {
        match self {
            Self::Image(image) => Some(*image),
            Self::Geometry(_) | Self::Text(_) | Self::Composed(_) => None,
        }
    }

    pub fn geometry(&self) -> Option<&GeometryRef> {
        match self {
            Self::Geometry(geometry) => Some(geometry),
            Self::Text(_) | Self::Image(_) | Self::Composed(_) => None,
        }
    }

    pub const fn text(&self) -> Option<TextResourceHandle> {
        match self {
            Self::Geometry(_) | Self::Image(_) | Self::Composed(_) => None,
            Self::Text(handle) => Some(*handle),
        }
    }

    pub fn composed_source(&self) -> Option<&ComposedSource> {
        if let Self::Composed(source) = self {
            Some(source)
        } else {
            None
        }
    }
}

impl From<crate::RasterImageContentRef> for ObjectContentRef {
    fn from(value: crate::RasterImageContentRef) -> Self {
        Self::Image(value)
    }
}

impl From<GeometryRef> for ObjectContentRef {
    fn from(value: GeometryRef) -> Self {
        Self::Geometry(value)
    }
}

impl From<TextResourceHandle> for ObjectContentRef {
    fn from(value: TextResourceHandle) -> Self {
        Self::Text(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, GeometryResourceArena, SemanticVec3, TextResourceId, Vec2, VectorPath};

    #[test]
    fn composed_execution_content_has_no_fabricated_drawable_or_duplicate_input() {
        use crate::ObjectId;
        let a = ObjectId::new(7);
        let b = ObjectId::new((1_u64 << 32) | 7);
        let parent = ObjectId::new(12);
        assert_eq!(
            ComposedSource::new([], None),
            Err(ComposedSourceError::Empty)
        );
        assert_eq!(
            ComposedSource::new([a, a], None),
            Err(ComposedSourceError::Duplicate(a))
        );
        assert_eq!(
            ComposedSource::new([a, b], Some(a)),
            Err(ComposedSourceError::ParentIsMember(a))
        );
        let content = ObjectContentRef::Composed(Arc::new(
            ComposedSource::new([a, b], Some(parent)).unwrap(),
        ));
        assert!(content.geometry().is_none());
        assert!(content.text().is_none());
        assert!(content.image().is_none());
        let source = content.composed_source().unwrap();
        assert_eq!(source.members(), &[a, b]);
        assert_eq!(source.parent_scope(), Some(parent));
        let members =
            crate::RetainedAnimationMembers::resolve(&content, &crate::TextResourceArena::new())
                .unwrap();
        assert_eq!(members.member_count(), 0);
    }

    #[test]
    fn numeric_metadata_is_an_optional_shared_pointer() {
        assert_eq!(
            std::mem::size_of::<Option<Arc<SemanticDecimalNumber>>>(),
            std::mem::size_of::<Arc<SemanticDecimalNumber>>()
        );
    }

    #[test]
    fn semantic_object_state_uses_shared_high_precision_authoring_values() {
        let mut state = SemanticObjectState::new(StoredGeometry::Circle { radius: 2.0 });
        state.transform.translation = SemanticVec3::new(0.7, -0.3, 4.5);
        state.transform.scale = SemanticVec3::new(1.25, 0.5, 2.0);
        state.style.object_opacity = 0.4;
        state.set_z_index(7);

        assert_eq!(
            state.content.geometry(),
            Some(StoredGeometry::Circle { radius: 2.0 })
        );
        assert_eq!(state.transform.translation.z, 4.5);
        assert_eq!(state.transform.scale.z, 2.0);
        assert_eq!(state.style.object_opacity, 0.4);
        assert_eq!(state.z_index(), 7.0);
        assert_eq!(state.insertion_order(), 0);
        assert_eq!(state.role(), SemanticObjectRole::Ordinary);
        assert!(state.signal_bindings().is_empty());
    }

    #[test]
    fn visual_state_copy_preserves_receiver_owned_metadata() {
        let mut receiver = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: Vec2::new(1.0, 1.0),
        });
        receiver.set_z_index(7.0);
        receiver.assign_insertion_order(11);
        receiver.set_role(SemanticObjectRole::Camera2D);
        let receiver_baseline = TextPresentationBaseline::new(36.0, 1.25).unwrap();
        receiver.set_text_presentation_baseline(receiver_baseline);
        receiver.set_bar_metadata(Some(Arc::new(SemanticBarMetadata {
            value: 3.0,
            original_color: Color::RED,
            width: 0.6,
            fill_opacity: 0.7,
            stroke_width: 3.0,
        })));
        let mut target = SemanticObjectState::new(StoredGeometry::Circle { radius: 2.0 });
        target.transform.translation = SemanticVec3::new(3.0, -2.0, 0.0);
        target.style.object_opacity = 0.25;
        target.set_z_index(-4.0);
        target.assign_insertion_order(99);
        target.set_role(SemanticObjectRole::ArrowEndTip);
        target.set_text_presentation_baseline(TextPresentationBaseline::new(72.0, 3.0).unwrap());
        target.set_bar_metadata(Some(Arc::new(SemanticBarMetadata {
            value: 9.0,
            original_color: Color::BLUE,
            width: 0.4,
            fill_opacity: 0.5,
            stroke_width: 1.0,
        })));

        let copied = receiver.with_visual_state_from(&target);

        assert_eq!(copied.content, target.content);
        assert_eq!(copied.transform, target.transform);
        assert_eq!(copied.style, target.style);
        assert_eq!(copied.presentation(), receiver.presentation());
        assert_eq!(copied.role(), receiver.role());
        assert_eq!(copied.text_presentation_baseline(), Some(receiver_baseline));
        assert_eq!(copied.bar_metadata(), receiver.bar_metadata());
        assert_eq!(copied.signal_bindings(), receiver.signal_bindings());
    }

    #[test]
    fn optional_bar_metadata_is_pointer_sized_and_does_not_enlarge_object_roles() {
        use std::mem::size_of;

        assert_eq!(
            size_of::<Option<Arc<SemanticBarMetadata>>>(),
            size_of::<usize>()
        );
        // Range plus scale metadata consumes at most 40 bytes, followed by an
        // aligned role discriminant. Keep this budget explicit so later role
        // additions cannot silently enlarge every ordinary semantic object.
        assert!(
            size_of::<SemanticObjectRole>() <= 48,
            "semantic object roles exceeded their 48-byte budget"
        );
    }

    #[test]
    fn semantic_object_role_is_explicit_and_defaults_to_ordinary() {
        let mut state = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: Vec2::new(14.0, 8.0),
        });
        assert_eq!(state.role(), SemanticObjectRole::Ordinary);
        state.set_role(SemanticObjectRole::Camera2D);
        assert_eq!(state.role(), SemanticObjectRole::Camera2D);
    }

    fn valid_camera_projection() -> SemanticProjection3D {
        SemanticProjection3D::Perspective {
            vertical_fov_radians: 1.0,
            near: 0.1,
            far: 100.0,
        }
    }

    fn valid_manim_profile() -> crate::ManimCamera3DProfile {
        crate::ManimCamera3DProfile {
            phi: 0.4,
            theta: -1.2,
            gamma: 0.15,
            focal_distance: 12.0,
            zoom: 1.3,
            frame_height: 8.0,
            frame_center: SemanticVec3::new(0.25, -0.5, 0.75),
        }
    }

    #[test]
    fn camera_declaration_requires_a_valid_projection_only_for_camera3d() {
        let mut state = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        assert!(state.camera_declaration_is_valid());
        state.set_role(SemanticObjectRole::Camera3D);
        assert!(!state.camera_declaration_is_valid());

        let invalid = SemanticProjection3D::Orthographic {
            height: 1.0,
            near: 2.0,
            far: 2.0,
        };
        assert_eq!(
            state.set_camera_projection(Some(invalid)),
            Err(SemanticCameraDeclarationError::InvalidProjection)
        );
        assert_eq!(state.camera_projection(), None);
        assert!(!state.camera_declaration_is_valid());

        state
            .set_camera_projection(Some(valid_camera_projection()))
            .unwrap();
        assert!(state.camera_declaration_is_valid());
        state.transform.scale = SemanticVec3::new(1.0, 2.0, 1.0);
        assert!(!state.camera_declaration_is_valid());
        state.transform.scale = SemanticVec3::new(1.0, 1.0, 1.0);
        state.transform.translation.x = f64::NAN;
        assert!(!state.camera_declaration_is_valid());
        state.transform.translation.x = 0.0;
        assert!(state.camera_declaration_is_valid());
        state.set_role(SemanticObjectRole::Ordinary);
        assert!(!state.camera_declaration_is_valid());
    }

    #[test]
    fn camera_projection_clone_and_visual_copy_keep_receiver_declaration() {
        let mut receiver = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        receiver.set_role(SemanticObjectRole::Camera3D);
        receiver
            .set_camera_projection(Some(valid_camera_projection()))
            .unwrap();
        let cloned = receiver.clone();
        assert!(Arc::ptr_eq(
            receiver.spatial_properties.as_ref().unwrap(),
            cloned.spatial_properties.as_ref().unwrap()
        ));

        let mut target = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: Vec2::new(2.0, 3.0),
        });
        target.set_role(SemanticObjectRole::Camera2D);
        let copied = receiver.with_visual_state_from(&target);
        assert_eq!(copied.role(), SemanticObjectRole::Camera3D);
        assert_eq!(copied.camera_projection(), Some(valid_camera_projection()));
        assert!(copied.camera_declaration_is_valid());
    }

    #[test]
    fn manim_camera_profile_derives_pose_and_projection_and_pose_writes_clear_it() {
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        let profile = valid_manim_profile();
        camera.set_camera_profile(profile, 0.1, 100.0).unwrap();
        assert_eq!(camera.camera_profile(), Some(profile));
        let expected = profile.camera(0.1, 100.0).unwrap();
        assert_eq!(camera.camera_projection(), Some(expected.projection));
        assert_eq!(
            camera.transform.world_transform().unwrap().translation,
            expected.position
        );
        assert!(camera.spatial_declaration_is_valid());

        camera.set_spatial_material(SemanticSpatialMaterial::PointLit);
        assert_eq!(camera.camera_profile(), Some(profile));
        let clone = camera.clone();
        assert_eq!(clone.camera_profile(), Some(profile));
        assert_eq!(clone, camera);

        let mut visual_target = SemanticObjectState::new(StoredGeometry::Circle { radius: 2.0 });
        visual_target.transform.translation.x = 3.0;
        let copied = camera.with_visual_state_from(&visual_target);
        assert_eq!(copied.camera_profile(), None);
        assert_eq!(copied.camera_projection(), Some(expected.projection));
        assert!(copied.camera_declaration_is_valid());

        let mut stale_cache = camera.clone();
        stale_cache.transform.translation.x += 0.125;
        assert!(!stale_cache.spatial_declaration_is_valid());

        let updated = crate::SemanticWorldTransform3D::new(
            SemanticVec3::new(5.0, 4.0, 3.0),
            crate::SemanticRotation3D::IDENTITY,
            SemanticVec3::new(1.0, 1.0, 1.0),
        )
        .unwrap();
        camera.set_transform(updated.into());
        assert_eq!(camera.camera_profile(), None);
        assert_eq!(camera.camera_projection(), Some(expected.projection));
        assert!(camera.spatial_declaration_is_valid());

        camera
            .set_camera_projection(Some(expected.projection))
            .unwrap();
        assert_eq!(camera.camera_profile(), None);
        assert!(camera.spatial_declaration_is_valid());
    }

    #[test]
    fn profile_setter_rejects_non_camera_and_invalid_endpoints_atomically() {
        let profile = valid_manim_profile();
        let mut ordinary = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        let before = ordinary.clone();
        assert_eq!(
            ordinary.set_camera_profile(profile, 0.1, 100.0),
            Err(crate::SemanticManimCameraProfileError::RequiresCamera3D)
        );
        assert_eq!(ordinary, before);

        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        let before = camera.clone();
        assert_eq!(
            camera.set_camera_profile(profile, 1.0, 1.0),
            Err(crate::SemanticManimCameraProfileError::InvalidProfile)
        );
        assert_eq!(camera, before);
    }

    #[test]
    fn spatial_properties_share_optional_allocation_and_validate_point_light_pose() {
        let mut ordinary = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        assert!(ordinary.spatial_properties.is_none());
        ordinary.set_spatial_material(SemanticSpatialMaterial::PointLit);
        assert_eq!(
            ordinary.spatial_material(),
            SemanticSpatialMaterial::PointLit
        );
        assert!(ordinary.spatial_properties.is_some());

        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(valid_camera_projection()))
            .unwrap();
        camera.set_spatial_material(SemanticSpatialMaterial::PointLit);
        assert_eq!(camera.camera_projection(), Some(valid_camera_projection()));
        assert_eq!(camera.spatial_material(), SemanticSpatialMaterial::PointLit);
        assert!(camera.camera_declaration_is_valid());

        let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        light.set_role(SemanticObjectRole::PointLight3D);
        assert!(light.spatial_declaration_is_valid());
        light.transform.scale = SemanticVec3::new(1.0, 0.0, 1.0);
        assert!(!light.spatial_declaration_is_valid());
    }

    #[test]
    fn composition_domain_defaults_without_storage_and_survives_spatial_updates_and_clone() {
        let mut ordinary = SemanticObjectState::new(StoredGeometry::Rectangle {
            size: Vec2::new(2.0, 3.0),
        });
        assert_eq!(
            ordinary.spatial_composition_domain(),
            SemanticSpatialCompositionDomain::World
        );
        assert!(ordinary.spatial_properties.is_none());

        ordinary
            .set_spatial_composition_domain(SemanticSpatialCompositionDomain::FixedOrientation)
            .unwrap();
        ordinary.set_spatial_material(SemanticSpatialMaterial::PointLit);
        assert_eq!(
            ordinary.spatial_composition_domain(),
            SemanticSpatialCompositionDomain::FixedOrientation
        );
        let cloned = ordinary.clone();
        assert_eq!(cloned, ordinary);
        assert_eq!(cloned.spatial_properties(), ordinary.spatial_properties());

        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera.set_spatial_material(SemanticSpatialMaterial::PointLit);
        camera
            .set_camera_projection(Some(valid_camera_projection()))
            .unwrap();
        assert_eq!(
            camera.spatial_composition_domain(),
            SemanticSpatialCompositionDomain::World
        );
        assert!(camera.spatial_declaration_is_valid());
    }

    #[test]
    fn camera_and_point_light_reject_non_world_composition_domains() {
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(valid_camera_projection()))
            .unwrap();
        assert_eq!(
            camera.set_spatial_composition_domain(SemanticSpatialCompositionDomain::FixedFrame),
            Err(SemanticSpatialCompositionDomainError::CameraOrLightMustRemainWorld)
        );
        assert!(camera.spatial_declaration_is_valid());

        let mut light = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        light.set_role(SemanticObjectRole::PointLight3D);
        assert_eq!(
            light
                .set_spatial_composition_domain(SemanticSpatialCompositionDomain::FixedOrientation),
            Err(SemanticSpatialCompositionDomainError::CameraOrLightMustRemainWorld)
        );
        assert!(light.spatial_declaration_is_valid());
    }

    #[test]
    fn inconsistent_camera_declaration_is_rejected_atomically_on_admission() {
        let mut store = crate::SemanticStore::new();
        let before = store.len();
        let mut state = SemanticObjectState::new(StoredGeometry::Circle { radius: 1.0 });
        state.set_role(SemanticObjectRole::Camera3D);
        let mut transaction = crate::SemanticMutationTransaction::new();
        transaction.add_node(crate::SemanticNodeCreation::object(state));
        assert!(transaction.apply(&mut store).is_err());
        assert_eq!(store.len(), before);
    }

    #[test]
    fn arrow_role_retains_uncapped_stroke_policy_without_affecting_style() {
        let mut state = SemanticObjectState::new(StoredGeometry::Line {
            start: Vec2::ZERO,
            end: Vec2::new(0.2, 0.0),
        });
        state.style.stroke_width = 0.01;
        let policy = SemanticArrowShaftRole::new(0.06, 0.05);
        state.set_role(SemanticObjectRole::ArrowShaft(policy));

        assert_eq!(state.style.stroke_width, 0.01);
        assert_eq!(state.role(), SemanticObjectRole::ArrowShaft(policy));
        assert_eq!(policy.initial_stroke_width(), 0.06);
        assert_eq!(policy.max_stroke_width_to_length_ratio(), 0.05);
        assert!(state.role().is_valid());

        let invalid = SemanticArrowShaftRole::new(f64::NAN, 0.05);
        assert_eq!(invalid, invalid);
        assert!(!invalid.is_valid());
    }

    #[test]
    fn semantic_binding_properties_have_explicit_signal_value_kinds() {
        for property in [
            SemanticObjectProperty::Translation,
            SemanticObjectProperty::Scale,
        ] {
            assert_eq!(property.value_kind(), SemanticSignalValueKind::Vec3);
        }
        for property in [
            SemanticObjectProperty::RotationZ,
            SemanticObjectProperty::FillOpacity,
            SemanticObjectProperty::StrokeOpacity,
            SemanticObjectProperty::StrokeWidth,
            SemanticObjectProperty::Emission,
            SemanticObjectProperty::ObjectOpacity,
        ] {
            assert_eq!(property.value_kind(), SemanticSignalValueKind::Scalar);
        }
        assert_eq!(
            SemanticObjectProperty::Presence.value_kind(),
            SemanticSignalValueKind::Bool
        );
    }

    #[test]
    fn semantic_content_keeps_heavy_geometry_handle_backed() {
        let mut arena = GeometryResourceArena::new();
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .line_to(Vec2::new(1.0, 2.0));
        let handle = arena.insert_path(path);
        let state = SemanticObjectState::new(StoredGeometry::Resource(handle));

        assert_eq!(
            state.content.geometry(),
            Some(StoredGeometry::Resource(handle))
        );
        assert_eq!(arena.len(), 1);
        assert!(arena.get(handle).is_some());
    }

    #[test]
    fn semantic_text_content_uses_existing_versioned_resource_identity() {
        let handle = TextResourceHandle {
            arena: 0,
            id: TextResourceId::new(11),
            version: 4,
        };
        let state = SemanticObjectState::new(handle);

        assert_eq!(state.content.text(), Some(handle));
        assert_eq!(state.content.geometry(), None);
    }

    #[test]
    fn transform_and_style_edits_do_not_change_content_identity() {
        let mut arena = GeometryResourceArena::new();
        let handle = arena.insert_path(
            VectorPath::new()
                .move_to(Vec2::ZERO)
                .line_to(Vec2::new(2.0, 0.0)),
        );
        let mut state = SemanticObjectState::new(StoredGeometry::Resource(handle));
        let before = state.content;

        state.transform.translation = SemanticVec3::new(1000.25, -2000.5, 3.0);
        state.style.stroke_width = 12.5;
        state.style.object_opacity = 0.25;
        state.set_z_index(-3);

        assert_eq!(state.content, before);
        assert_eq!(
            state.content.geometry(),
            Some(StoredGeometry::Resource(handle))
        );
        assert_eq!(arena.len(), 1);
    }

    #[test]
    fn text_content_keeps_only_the_versioned_resource_handle() {
        let handle = TextResourceHandle {
            arena: 0,
            id: TextResourceId::new(11),
            version: 4,
        };
        let retained = ObjectContentRef::Text(handle);
        assert_eq!(retained.text(), Some(handle));
        assert_eq!(retained.geometry(), None);
    }
}
