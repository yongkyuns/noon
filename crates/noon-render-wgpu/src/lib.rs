//! CPU-side preparation for Noon's wgpu renderer.
//!
//! This layer defines deterministic packed instance records and batches analytic
//! primitives before they are uploaded to wgpu. The same preparation path is
//! used by native and browser backends.

#![forbid(unsafe_code)]

mod color_profile;
pub use color_profile::{authored_clear_color, validate_color_profile, ColorProfileError};
mod gpu;
mod mega_mesh;
mod paint;
mod path_residency;
mod render_order;
mod reveal;
mod sampled_morph;
mod stroke_coverage;
mod stroke_flow;
pub mod text;

pub use gpu::*;
pub use path_residency::{PathMeshPreload, PathMeshPreloadError, PathMeshPreloadStats};
pub use render_order::*;

use bytemuck::{Pod, Zeroable};
use color_profile::WithColorProfile;
use noon_core::{
    Color, GeometryRef, ObjectId, PathCommand, StrokeCap, StrokeJoin, StrokeWidthMode, Style,
    Transform2D, Vec2, VectorPath,
};
use noon_geometry::{PathSurface, TessellatedPath};
use noon_runtime::{FrameChanges, FrameObjectState, FrameState};
use reveal::{
    analytic_outline_key, analytic_reveal_key, retains_full_analytic_outline, temporary_style_path,
    AnalyticRevealKey,
};
use std::{
    collections::{hash_map::DefaultHasher, BTreeMap, HashMap},
    hash::{Hash, Hasher},
    ops::Range,
};

// `f32` represents every integer through 2^24 exactly. Keeping the encoded
// progress in this exact domain avoids endpoint wraparound at reveal == 1.0
// while retaining far more precision than pixel-scale path clipping needs.
const PATH_PROGRESS_MAX: u32 = 16_777_215;
const PATH_BACKGROUND_STROKE_FLAG: u32 = 1 << 31;
const DEFAULT_PATH_MESH_CACHE_LIMIT: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PackedTransform {
    pub translation: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
    pub padding: f32,
}

impl From<Transform2D> for PackedTransform {
    fn from(value: Transform2D) -> Self {
        Self {
            translation: [value.translation.x, value.translation.y],
            scale: [value.scale.x, value.scale.y],
            rotation: value.rotation,
            padding: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PackedStyle {
    pub fill: [f32; 4],
    pub stroke: [f32; 4],
    pub stroke_width: f32,
    pub opacity: f32,
    pub fill_enabled: u32,
    pub stroke_enabled: u32,
}

impl PackedStyle {
    /// Exact, conservative source-over eligibility using effective packed paint.
    /// No epsilon: every nonzero alpha remains eligible, including tiny fades.
    pub(crate) fn may_contribute_color(self) -> bool {
        if !self.opacity.is_finite()
            || !self.stroke_width.is_finite()
            || !self
                .fill
                .iter()
                .chain(self.stroke.iter())
                .all(|v| v.is_finite())
        {
            return true;
        }
        self.opacity != 0.0
            && ((self.fill_enabled != 0 && self.fill[3] != 0.0)
                || (self.stroke_enabled & 1 != 0 && self.stroke[3] != 0.0))
    }
}

impl From<Style> for PackedStyle {
    fn from(value: Style) -> Self {
        let (fill, fill_enabled) = pack_optional_color(value.fill);
        let (stroke, stroke_enabled) = pack_optional_color(value.stroke);
        let stroke_width_mode = match value.stroke_width_mode {
            StrokeWidthMode::ScaleWithObject => 0,
            StrokeWidthMode::ScreenSpace => 2,
        };
        Self {
            fill,
            stroke,
            stroke_width: value.stroke_width,
            opacity: value.opacity,
            fill_enabled,
            stroke_enabled: stroke_enabled | stroke_width_mode,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct CircleInstance {
    pub transform: PackedTransform,
    pub style: PackedStyle,
    pub radius: f32,
    pub padding: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct RectangleInstance {
    pub transform: PackedTransform,
    pub style: PackedStyle,
    pub size: [f32; 2],
    pub padding: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct LineInstance {
    pub transform: PackedTransform,
    pub style: PackedStyle,
    pub start: [f32; 2],
    pub end: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PathInstance {
    pub transform: PackedTransform,
    pub style: PackedStyle,
    /// x = reveal, y = morph progress. Both are normalized and independent.
    pub path_params: [f32; 2],
    /// Solid paint used by the separately tessellated background stroke.
    pub background_stroke: [f32; 4],
    /// Dash length, authored period, physical phase, dot radius. A positive
    /// radius selects dots; zero period disables foreground flow entirely.
    pub stroke_flow: [f32; 4],
}

impl PathInstance {
    /// Background stroke is a separately packed path surface. Its alpha must
    /// participate in the same exact dirty-row eligibility as fill and stroke.
    pub(crate) fn may_contribute_color(self) -> bool {
        self.style.may_contribute_color()
            || !self.background_stroke.iter().all(|v| v.is_finite())
            || (self.style.opacity != 0.0 && self.background_stroke[3] != 0.0)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PathVertex {
    pub position: [f32; 2],
    pub target_position: [f32; 2],
    /// Low bit distinguishes fill from stroke; the next 24 bits are normalized
    /// path progress, and bit 31 marks the background stroke channel.
    pub surface: u32,
    /// Independent physical distance bits; negative for unsupported morph meshes.
    pub distance_bits: u32,
    /// Source/target pairs for polygon vertices B, C, and D. Vertex A is held
    /// in `position` and `target_position`; ordinary path vertices leave this
    /// zeroed.
    pub polygon: [[[f32; 2]; 2]; 3],
}

impl PathVertex {
    /// Recover the local source/target corner represented by this packed vertex.
    /// Covered strokes store their shared polygon in each conservative vertex;
    /// partial reveals use this same corner selection in the GPU shader.
    pub fn local_corner(&self, target: bool) -> [f32; 2] {
        let corner = (self.surface >> POLYGON_CORNER_SHIFT) & 3;
        if self.surface & POLYGON_COVERAGE_FLAG != 0
            && self.surface & STROKE_FLOW_FLAG == 0
            && corner != 0
        {
            self.polygon[corner as usize - 1][usize::from(target)]
        } else if target {
            self.target_position
        } else {
            self.position
        }
    }
}

/// Disposable GPU coverage specialization derived from a retained path mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathCoverage {
    #[default]
    Tessellated,
    ConvexFill,
    PolygonalStroke,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathBatch {
    pub index_range: Range<u32>,
    pub instance_range: Range<u32>,
    pub coverage: PathCoverage,
}

/// One ordered draw slice in the packed unique-path index stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MegaPathBatch {
    pub index_range: Range<u32>,
    pub path_count: usize,
    pub coverage: PathCoverage,
}

/// A bounded painter-order partition with independently coalesced draw metadata.
///
/// Geometry buffers and stable object slots remain global. Partitioning only the
/// disposable draw descriptors lets a local painter permutation rebuild the
/// intersecting partitions without walking or shifting the rest of the scene.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PreparedRenderChunk {
    render_batches: Vec<OrderedRenderBatch>,
    mega_path_batches: Vec<MegaPathBatch>,
}

#[derive(Clone, Copy, Debug)]
pub struct PreparedRenderChunkRef<'a> {
    pub render_batches: &'a [OrderedRenderBatch],
    pub mega_path_batches: &'a [MegaPathBatch],
}

#[derive(Clone, Copy, Debug)]
pub struct PreparedOrderedRenderBatchRef<'a> {
    pub batch: &'a OrderedRenderBatch,
    pub mega_path_batch: Option<&'a MegaPathBatch>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub batch_count: usize,
    /// Present resident primitive instances, before zero-contribution suppression.
    /// Retained packed arrays may be larger while absent rows remain resident.
    pub instance_count: usize,
    pub unsupported_count: usize,
    pub capacity_growths: usize,
    pub instances_repacked: usize,
    pub dirty_instance_count: usize,
    pub geometry_cache_misses: usize,
    pub path_vertices_repacked: usize,
    pub path_indices_repacked: usize,
    /// Unique vector paths submitted through the packed mega-mesh path.
    pub mega_path_count: usize,
    /// Ordered packed draws after painter-order coalescing.
    pub mega_path_batch_count: usize,
    /// Index entries in the packed painter-order stream.
    pub mega_path_index_count: usize,
    /// Packed mega-index entries rewritten by this preparation call.
    pub mega_path_indices_repacked: usize,
    /// Per-vertex instance records rewritten for dirty unique paths.
    pub mega_path_instance_vertices_repacked: usize,
    /// Number of free vertex chunks retained until the next compaction rebuild.
    pub path_vertex_free_range_count: usize,
    /// Total unused vertex elements represented by the free chunks.
    pub path_vertex_free_element_count: usize,
    /// Number of free index chunks retained until the next compaction rebuild.
    pub path_index_free_range_count: usize,
    /// Total unused index elements represented by the free chunks.
    pub path_index_free_element_count: usize,
    /// Unique paths temporarily detached from the immutable mega stream.
    pub mega_path_detached_count: usize,
    /// Appended or reactivated semantic/render slots handled without a full rebuild.
    pub structural_slots_added: usize,
    /// Retired semantic/render slots handled without compacting packed storage.
    pub structural_slots_retired: usize,
    /// Full preparation rebuilds performed by this preparation call.
    pub full_rebuilds: usize,
    /// Painter positions visited while rebuilding ordered draw metadata.
    pub render_order_positions_visited: usize,
    /// Fixed-size draw-metadata partitions rebuilt by this preparation call.
    pub render_order_chunks_rebuilt: usize,
}

#[derive(Debug)]
pub struct PreparedFrame<'a> {
    /// Derived working profile used to pack this geometry generation.
    pub color_profile: noon_core::ViewColorProfile,
    pub(crate) fill_paints: &'a HashMap<ObjectId, paint::PreparedPaint>,
    pub(crate) paint_changes: &'a [ObjectId],
    pub(crate) paint_indices: &'a [std::collections::BTreeSet<u32>; 3],
    pub time: f64,
    /// Resident identities aligned one-to-one with the corresponding packed
    /// instance arrays. Presence affects ordered submission, not this mapping.
    pub circle_ids: &'a [ObjectId],
    pub circles: &'a [CircleInstance],
    pub rectangle_ids: &'a [ObjectId],
    pub rectangles: &'a [RectangleInstance],
    pub line_ids: &'a [ObjectId],
    pub lines: &'a [LineInstance],
    pub path_ids: &'a [ObjectId],
    pub paths: &'a [PathInstance],
    pub path_vertices: &'a [PathVertex],
    pub path_indices: &'a [u32],
    pub path_batches: &'a [PathBatch],
    path_mesh_cache: &'a [CachedPathMesh],
    path_batch_cache_indices: &'a [usize],
    /// Painter-ordered index stream for mostly-unique path geometry.
    pub mega_path_indices: &'a [u32],
    /// Path instance attributes repeated per geometry vertex so the packed path
    /// pipeline works on both WebGPU and the WebGL2 fallback without SSBOs.
    pub mega_path_vertex_instances: &'a [PathInstance],
    // Flat batches are used by candidate/mixed projections and as the immutable
    // mega-stream construction cache. Geometry-only submission consumes
    // `render_chunks`, so a local reorder never has to rewrite this flat cache.
    pub(crate) mega_path_batches: &'a [MegaPathBatch],
    pub(crate) render_batches: &'a [OrderedRenderBatch],
    /// Canonical geometry-only draw order. Empty for candidate and mixed-content
    /// projections, which continue to use `render_batches` directly.
    pub(crate) render_chunks: &'a [PreparedRenderChunk],
    render_chunks_active: bool,
    pub unsupported: &'a [ObjectId],
    pub circle_dirty_ranges: &'a [Range<usize>],
    pub rectangle_dirty_ranges: &'a [Range<usize>],
    pub line_dirty_ranges: &'a [Range<usize>],
    pub path_dirty_ranges: &'a [Range<usize>],
    /// Dirty packed path-geometry vertex ranges. Incremental path replacement
    /// writes only these ranges instead of rewriting the full mesh arena.
    pub path_vertex_dirty_ranges: &'a [Range<usize>],
    /// Dirty packed path-geometry index ranges.
    pub path_index_dirty_ranges: &'a [Range<usize>],
    pub mega_path_instance_dirty_ranges: &'a [Range<usize>],
    /// Dirty ranges in the packed painter-order mega-index stream.
    pub mega_path_index_dirty_ranges: &'a [Range<usize>],
    pub mega_path_index_dirty: bool,
    pub path_geometry_dirty: bool,
    pub stats: RenderStats,
    slots: &'a [PreparedSlot],
    slot_presences: &'a [bool],
    complete_submission: bool,
    submitted_source_slots: Option<&'a std::collections::HashSet<usize>>,
    zero_contribution: &'a [render_order::ZeroContributionRanges; 5],
    mega_path_offsets: &'a [u32],
}

/// Packed geometry state for one exact source-frame row.
///
/// This is a disposable renderer observation. It exposes the already-prepared
/// instance selected by `FramePreparer`'s indexed slot table and never becomes
/// semantic or runtime state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparedGeometryObjectObservation {
    pub object: ObjectId,
    pub primitive: RenderPrimitive,
    pub instance_index: usize,
    /// Exact packed instance span selected for this object.
    pub instance_start: usize,
    pub instance_end: usize,
    pub transform: PackedTransform,
    pub style: PackedStyle,
    pub instance_dirty: bool,
    /// `None` means this frame uses a visibility projection whose target
    /// membership is not represented by the canonical all-live slot table.
    pub submission_membership: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedGeometryObjectOutcome {
    Absent,
    Unsupported(ObjectId),
}

impl PreparedFrame<'_> {
    pub(crate) fn source_is_submitted(&self, index: usize) -> bool {
        self.slot_presences.get(index).copied().unwrap_or(false)
            && (self.complete_submission
                || self
                    .submitted_source_slots
                    .is_some_and(|slots| slots.contains(&index)))
    }

    /// Visit the canonical painter-ordered draw metadata.
    ///
    /// Ordinary frames use bounded chunks after a local reorder; projections and
    /// unchanged frames expose their single flat partition through the same view.
    pub fn ordered_render_chunks(&self) -> impl Iterator<Item = PreparedRenderChunkRef<'_>> {
        let flat = (!self.render_chunks_active).then_some(PreparedRenderChunkRef {
            render_batches: self.render_batches,
            mega_path_batches: self.mega_path_batches,
        });
        flat.into_iter()
            .chain(
                self.render_chunks
                    .iter()
                    .map(|chunk| PreparedRenderChunkRef {
                        render_batches: &chunk.render_batches,
                        mega_path_batches: &chunk.mega_path_batches,
                    }),
            )
            .filter(|chunk| !chunk.render_batches.is_empty())
    }

    /// Visit ordered batches with their chunk-local mega-path metadata resolved.
    pub fn ordered_render_batches(
        &self,
    ) -> impl Iterator<Item = PreparedOrderedRenderBatchRef<'_>> {
        self.ordered_render_chunks().flat_map(|chunk| {
            chunk
                .render_batches
                .iter()
                .map(move |batch| PreparedOrderedRenderBatchRef {
                    batch,
                    mega_path_batch: match batch.primitive {
                        RenderPrimitive::MegaPath { batch } => chunk.mega_path_batches.get(batch),
                        _ => None,
                    },
                })
        })
    }

    /// Observe one prepared row through the existing source-index-to-instance map.
    ///
    /// The lookup is O(1). Dirty classification visits only the coalesced dirty
    /// ranges for that packed primitive.
    pub fn observe_object(
        &self,
        object_index: usize,
    ) -> Result<PreparedGeometryObjectObservation, PreparedGeometryObjectOutcome> {
        if !self
            .slot_presences
            .get(object_index)
            .copied()
            .unwrap_or(false)
        {
            return Err(PreparedGeometryObjectOutcome::Absent);
        }
        let slot = self
            .slots
            .get(object_index)
            .copied()
            .ok_or(PreparedGeometryObjectOutcome::Absent)?;
        let (object, primitive, instance_index, transform, style, dirty_ranges) = match slot {
            PreparedSlot::Absent => return Err(PreparedGeometryObjectOutcome::Absent),
            PreparedSlot::Unsupported(index) => {
                return Err(PreparedGeometryObjectOutcome::Unsupported(
                    *self
                        .unsupported
                        .get(index)
                        .ok_or(PreparedGeometryObjectOutcome::Absent)?,
                ));
            }
            PreparedSlot::Circle(index) => {
                let instance = self
                    .circles
                    .get(index)
                    .copied()
                    .ok_or(PreparedGeometryObjectOutcome::Absent)?;
                (
                    *self
                        .circle_ids
                        .get(index)
                        .ok_or(PreparedGeometryObjectOutcome::Absent)?,
                    RenderPrimitive::Circle,
                    index,
                    instance.transform,
                    instance.style,
                    self.circle_dirty_ranges,
                )
            }
            PreparedSlot::Rectangle(index) => {
                let instance = self
                    .rectangles
                    .get(index)
                    .copied()
                    .ok_or(PreparedGeometryObjectOutcome::Absent)?;
                (
                    *self
                        .rectangle_ids
                        .get(index)
                        .ok_or(PreparedGeometryObjectOutcome::Absent)?,
                    RenderPrimitive::Rectangle,
                    index,
                    instance.transform,
                    instance.style,
                    self.rectangle_dirty_ranges,
                )
            }
            PreparedSlot::Line(index) => {
                let instance = self
                    .lines
                    .get(index)
                    .copied()
                    .ok_or(PreparedGeometryObjectOutcome::Absent)?;
                (
                    *self
                        .line_ids
                        .get(index)
                        .ok_or(PreparedGeometryObjectOutcome::Absent)?,
                    RenderPrimitive::Line,
                    index,
                    instance.transform,
                    instance.style,
                    self.line_dirty_ranges,
                )
            }
            PreparedSlot::Path { index, batch, .. } => {
                let instance = self
                    .paths
                    .get(index)
                    .copied()
                    .ok_or(PreparedGeometryObjectOutcome::Absent)?;
                (
                    *self
                        .path_ids
                        .get(index)
                        .ok_or(PreparedGeometryObjectOutcome::Absent)?,
                    RenderPrimitive::Path { batch },
                    index,
                    instance.transform,
                    instance.style,
                    self.path_dirty_ranges,
                )
            }
        };
        Ok(PreparedGeometryObjectObservation {
            object,
            primitive,
            instance_index,
            instance_start: instance_index,
            instance_end: instance_index + 1,
            transform,
            style,
            instance_dirty: dirty_ranges
                .iter()
                .any(|range| range.contains(&instance_index)),
            submission_membership: self.complete_submission.then(|| {
                slot.may_contribute_color(self.circles, self.rectangles, self.lines, self.paths)
            }),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreparedSlot {
    Absent,
    Circle(usize),
    Rectangle(usize),
    Line(usize),
    Path {
        index: usize,
        batch: usize,
        analytic_reveal: Option<AnalyticRevealKey>,
        partial_reveal_bits: Option<u32>,
        reveal_head: Option<usize>,
    },
    Unsupported(usize),
}

impl PreparedSlot {
    fn may_contribute_color(
        self,
        circles: &[CircleInstance],
        rectangles: &[RectangleInstance],
        lines: &[LineInstance],
        paths: &[PathInstance],
    ) -> bool {
        match self {
            Self::Absent | Self::Unsupported(_) => false,
            Self::Circle(index) => circles[index].style.may_contribute_color(),
            Self::Rectangle(index) => rectangles[index].style.may_contribute_color(),
            Self::Line(index) => lines[index].style.may_contribute_color(),
            Self::Path {
                index, reveal_head, ..
            } => {
                paths[index].may_contribute_color()
                    || reveal_head.is_some_and(|head| lines[head].style.may_contribute_color())
            }
        }
    }
}

const fn prepared_slot_instance_count(slot: PreparedSlot) -> usize {
    match slot {
        PreparedSlot::Absent | PreparedSlot::Unsupported(_) => 0,
        PreparedSlot::Circle(_) | PreparedSlot::Rectangle(_) | PreparedSlot::Line(_) => 1,
        PreparedSlot::Path { reveal_head, .. } => 1 + reveal_head.is_some() as usize,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct PathStrokeTransformKey {
    scale_x_bits: u32,
    scale_y_bits: u32,
    rotation_bits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PathMeshKey {
    path_hash: u64,
    stroke_transform: PathStrokeTransformKey,
    stroke_width_bits: u32,
    background_stroke_width_bits: u32,
    stroke_join: StrokeJoin,
    stroke_cap: StrokeCap,
    sketch_stroke: Option<[u32; 2]>,
    fill_enabled: bool,
    stroke_flow: bool,
}

#[derive(Clone, Debug)]
struct CachedPathMesh {
    path: VectorPath,
    stroke_transform: PathStrokeTransformKey,
    stroke_width_bits: u32,
    background_stroke_width_bits: u32,
    stroke_join: StrokeJoin,
    stroke_cap: StrokeCap,
    sketch_stroke: Option<[u32; 2]>,
    fill_enabled: bool,
    stroke_flow: bool,
    mesh: TessellatedPath,
    bounds: Option<[noon_core::Rect; 2]>,
    resident: Option<path_residency::ResidentPathRanges>,
    last_used: u64,
    sampled: Option<sampled_morph::SampledPathMesh>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PathReplacementStats {
    cache_miss: bool,
    vertices_repacked: usize,
    indices_repacked: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StructuralAppendStats {
    instances_repacked: usize,
    geometry_cache_misses: usize,
    path_vertices_repacked: usize,
    path_indices_repacked: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VisibleProjectionKey {
    object_index: usize,
    present: bool,
    slot: PreparedSlot,
    mega_path_segment: Option<Range<u32>>,
    mega_path_detached: bool,
}

#[derive(Debug)]
struct PathGroup {
    cache_index: usize,
    ids: Vec<ObjectId>,
    instances: Vec<PathInstance>,
}

#[derive(Debug, Default)]
pub struct FramePreparer {
    color_profile: noon_core::ViewColorProfile,
    fill_paints: HashMap<ObjectId, paint::PreparedPaint>,
    paint_changes: Vec<ObjectId>,
    paint_order_changes: Vec<usize>,
    paint_indices: [std::collections::BTreeSet<u32>; 3],
    paint_routes: HashMap<ObjectId, (usize, u32)>,
    paint_routes_pending: Vec<ObjectId>,
    circle_ids: Vec<ObjectId>,
    circles: Vec<CircleInstance>,
    rectangle_ids: Vec<ObjectId>,
    rectangles: Vec<RectangleInstance>,
    line_ids: Vec<ObjectId>,
    lines: Vec<LineInstance>,
    path_ids: Vec<ObjectId>,
    paths: Vec<PathInstance>,
    path_vertices: Vec<PathVertex>,
    path_indices: Vec<u32>,
    path_batches: Vec<PathBatch>,
    path_batch_vertex_ranges: Vec<Range<u32>>,
    // Mixed text/geometry consumers emit their own individual path painter order;
    // they never consume the per-vertex instance stream used by packed path draws.
    individual_path_draws: bool,
    resident_vertex_count: usize,
    resident_index_count: usize,
    resident_mesh_count: usize,
    mega_path_indices: Vec<u32>,
    mega_path_vertex_instances: Vec<PathInstance>,
    mega_path_batches: Vec<MegaPathBatch>,
    // Stable slices in the immutable packed mega index stream. A live-edited
    // path is detached rather than forcing a whole-stream rewrite.
    mega_path_segments: Vec<Option<Range<u32>>>,
    mega_path_offsets: Vec<u32>,
    zero_contribution: [render_order::ZeroContributionRanges; 5],
    mega_path_detached: Vec<bool>,
    render_batches: Vec<OrderedRenderBatch>,
    render_chunks: Vec<PreparedRenderChunk>,
    render_chunks_active: bool,
    render_order_batch_count: usize,
    render_order_mega_batch_count: usize,
    render_order_mega_path_count: usize,
    render_chunk_boundary_merges: Vec<(bool, bool)>,
    render_order_boundary_merge_count: usize,
    render_order_mega_boundary_merge_count: usize,
    // Candidate-sized submission projection. Canonical packed state and painter
    // order stay resident in the fields above when the camera changes.
    visible_raw_render_batches: Vec<OrderedRenderBatch>,
    visible_render_batches: Vec<OrderedRenderBatch>,
    visible_mega_path_batches: Vec<MegaPathBatch>,
    visible_projection_ready: bool,
    visible_projection_key: Vec<VisibleProjectionKey>,
    visible_submission_slots: std::collections::HashSet<usize>,
    visible_projection_stats: VisibleRenderProjectionStats,
    // Stable execution-row indices in the runtime's derived semantic painter order.
    painter_order_indices: Vec<u32>,
    painter_order_positions: Vec<Option<usize>>,
    // Distinguishes the runtime's explicit empty scene order from the legacy dense
    // default used before any painter permutation has been installed.
    painter_order_installed: bool,
    path_batch_cache_indices: Vec<usize>,
    path_mesh_cache: Vec<CachedPathMesh>,
    path_mesh_lookup: HashMap<PathMeshKey, Vec<usize>>,
    sampled_path_mesh_lookup: HashMap<sampled_morph::SampledMeshOwner, usize>,
    path_mesh_cache_limit: Option<usize>,
    path_mesh_clock: u64,
    path_mesh_cache_generation: u64,
    path_mesh_cache_prune_baseline: usize,
    packed_path_mesh_cache_generation: u64,
    // A unique incremental replacement can relocate its mesh into the transient
    // arena. Cache identities still match after that edit, but the arena no
    // longer has the dense batch layout a later full rebuild can reuse.
    transient_path_groups_packed: bool,
    unsupported: Vec<ObjectId>,
    slots: Vec<PreparedSlot>,
    slot_presences: Vec<bool>,
    active_instance_count: usize,
    circle_dirty_ranges: Vec<Range<usize>>,
    rectangle_dirty_ranges: Vec<Range<usize>>,
    line_dirty_ranges: Vec<Range<usize>>,
    path_dirty_ranges: Vec<Range<usize>>,
    path_vertex_dirty_ranges: Vec<Range<usize>>,
    path_index_dirty_ranges: Vec<Range<usize>>,
    // Incremental geometry edits never compact the arena: released chunks are
    // first-fit reused, while full rebuilds are the explicit compaction barrier.
    path_vertex_free_ranges: Vec<Range<u32>>,
    path_index_free_ranges: Vec<Range<u32>>,
    mega_path_instance_dirty_ranges: Vec<Range<usize>>,
    mega_path_index_dirty_ranges: Vec<Range<usize>>,
    mega_path_index_dirty: bool,
    path_geometry_dirty: bool,
    render_order_positions_visited: usize,
    render_order_chunks_rebuilt: usize,
    initialized: bool,
}

impl FramePreparer {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn for_individual_path_draws() -> Self {
        Self {
            individual_path_draws: true,
            ..Self::default()
        }
    }

    /// Prepare raw raster inputs with the ordinary packing contract. Float
    /// targets may use this entry point for explicitly already-linear values.
    pub fn prepare<'a>(
        &'a mut self,
        frame: &FrameState,
    ) -> Result<PreparedFrame<'a>, ColorProfileError> {
        validate_color_profile(
            frame,
            &FrameChanges::all(),
            noon_core::ViewColorProfile::Compatibility,
            true,
        )?;
        self.color_profile = noon_core::ViewColorProfile::Compatibility;
        Ok(self.rebuild(frame))
    }

    /// Decode authored colors according to the view in this same coherent
    /// publication. A profile change invalidates all derived color records once;
    /// otherwise preparation follows the Runtime's local change set.
    pub fn prepare_publication<'a>(
        &'a mut self,
        publication: &noon_runtime::RendererPublication<'_>,
    ) -> Result<PreparedFrame<'a>, ColorProfileError> {
        validate_color_profile(
            publication.frame(),
            publication.changes(),
            publication.color_profile(),
            !self.initialized || self.color_profile != publication.color_profile(),
        )?;
        Ok(self.prepare_with_color_profile(
            publication.frame(),
            publication.changes(),
            publication.color_profile(),
        ))
    }

    /// Updates cached instance records using the runtime's consumed change set.
    ///
    /// Structural removals retire packed slots in place. Re-entered objects reactivate
    /// their original packed slot, while tail-appended objects, including new vector
    /// paths, extend packed storage and painter order locally.
    /// New path meshes append one arena chunk and one mega-index suffix; unrelated
    /// geometry and packed painter-order indices remain untouched.
    pub fn prepare_incremental<'a>(
        &'a mut self,
        frame: &FrameState,
        changes: &FrameChanges,
    ) -> Result<PreparedFrame<'a>, ColorProfileError> {
        validate_color_profile(
            frame,
            changes,
            noon_core::ViewColorProfile::Compatibility,
            !self.initialized || self.color_profile != noon_core::ViewColorProfile::Compatibility,
        )?;
        Ok(self.prepare_with_color_profile(
            frame,
            changes,
            noon_core::ViewColorProfile::Compatibility,
        ))
    }

    fn prepare_with_color_profile<'a>(
        &'a mut self,
        frame: &FrameState,
        changes: &FrameChanges,
        profile: noon_core::ViewColorProfile,
    ) -> PreparedFrame<'a> {
        let profile_changed = self.color_profile != profile;
        self.color_profile = profile;
        if profile_changed
            || !self.initialized
            || changes.is_all()
            || frame.objects.len() < self.slots.len()
        {
            return self.rebuild(frame);
        }

        let old_slot_len = self.slots.len();
        let expected_added = frame.objects.len().saturating_sub(old_slot_len);
        let appended_indices = changes
            .added_indices()
            .iter()
            .copied()
            .filter(|index| *index >= old_slot_len)
            .collect::<Vec<_>>();
        let added_are_existing_or_tail = expected_added == appended_indices.len()
            && appended_indices
                .iter()
                .copied()
                .eq(old_slot_len..frame.objects.len());
        let removed_are_existing = changes
            .removed_indices()
            .iter()
            .all(|&index| index < old_slot_len);
        let can_append = appended_indices
            .iter()
            .all(|&index| self.can_append_structural_slot(frame, index));
        if !added_are_existing_or_tail || !removed_are_existing || !can_append {
            return self.rebuild(frame);
        }

        let retirement_indices = changes
            .object_indices()
            .iter()
            .copied()
            .filter(|&index| {
                index < old_slot_len
                    && !frame.is_drawable(index)
                    && self.slot_presences[index]
                    && !matches!(self.slots[index], PreparedSlot::Absent)
            })
            .collect::<Vec<_>>();
        let reactivation_indices = changes
            .object_indices()
            .iter()
            .copied()
            .filter(|&index| {
                index < old_slot_len
                    && frame.is_drawable(index)
                    && !self.slot_presences[index]
                    && !matches!(self.slots[index], PreparedSlot::Absent)
            })
            .collect::<Vec<_>>();

        let replacement_indices = changes
            .object_indices()
            .iter()
            .copied()
            .filter(|index| *index < old_slot_len)
            .filter(|index| {
                changes.removed_indices().binary_search(index).is_err()
                    || changes.added_indices().binary_search(index).is_ok()
            })
            .filter(|&index| frame.is_drawable(index))
            .filter(|&index| !self.slot_matches(frame, index))
            .filter(|&index| !self.can_materialize_absent_slot(frame, index))
            .collect::<Vec<_>>();
        if !replacement_indices
            .iter()
            .all(|&index| self.can_replace_unique_path_geometry(frame, index))
        {
            return self.rebuild(frame);
        }

        self.clear_dirty_ranges();
        let mut geometry_cache_misses = 0;
        for &object_index in changes.object_indices() {
            self.sync_fill_paint(frame, object_index);
        }
        let mut path_vertices_repacked = 0;
        let mut path_indices_repacked = 0;
        let mut replacement_chunks = std::collections::BTreeSet::new();
        for &index in &self.paint_order_changes {
            let position = if self.painter_order_installed {
                self.painter_order_positions.get(index).copied().flatten()
            } else {
                Some(index)
            };
            if let Some(position) = position {
                replacement_chunks.insert(position / Self::RENDER_ORDER_CHUNK_SIZE);
            }
        }
        for object_index in replacement_indices {
            let previous_instance_count = prepared_slot_instance_count(self.slots[object_index]);
            let replacement = self
                .replace_unique_path_geometry(frame, object_index)
                .expect("preflighted unique path replacement must tessellate");
            let next_instance_count = prepared_slot_instance_count(self.slots[object_index]);
            self.active_instance_count = self
                .active_instance_count
                .saturating_sub(previous_instance_count)
                .saturating_add(next_instance_count);
            geometry_cache_misses += usize::from(replacement.cache_miss);
            path_vertices_repacked += replacement.vertices_repacked;
            path_indices_repacked += replacement.indices_repacked;
            let position = if self.painter_order_installed {
                self.painter_order_positions
                    .get(object_index)
                    .copied()
                    .flatten()
            } else {
                Some(object_index)
            };
            if let Some(position) = position {
                replacement_chunks.insert(position / Self::RENDER_ORDER_CHUNK_SIZE);
            }
        }

        let mut instances_repacked = 0;
        for &object_index in &retirement_indices {
            self.slot_presences[object_index] = false;
            let retired = self.retire_structural_slot(object_index);
            self.active_instance_count = self.active_instance_count.saturating_sub(retired);
            instances_repacked += retired;
            self.record_render_order_chunk(object_index, &mut replacement_chunks);
        }
        for &object_index in &reactivation_indices {
            self.slot_presences[object_index] = true;
            self.active_instance_count += prepared_slot_instance_count(self.slots[object_index]);
            self.record_render_order_chunk(object_index, &mut replacement_chunks);
        }
        for &object_index in &appended_indices {
            let appended = self.append_structural_slot(frame, object_index);
            instances_repacked += appended.instances_repacked;
            geometry_cache_misses += appended.geometry_cache_misses;
            path_vertices_repacked += appended.path_vertices_repacked;
            path_indices_repacked += appended.path_indices_repacked;
            self.active_instance_count += appended.instances_repacked;
            // Once a prior painter change has enabled chunked submission, the
            // flat append above is no longer the draw source. Rebuild only the
            // new object's painter partition so a forward structural append is
            // submitted without waiting for a seek or unrelated reorder.
            self.record_render_order_chunk(object_index, &mut replacement_chunks);
        }

        let materialized_indices = changes
            .object_indices()
            .iter()
            .copied()
            .filter(|&index| self.can_materialize_absent_slot(frame, index))
            .collect::<Vec<_>>();
        for &object_index in &materialized_indices {
            let materialized = self.append_structural_slot(frame, object_index);
            instances_repacked += materialized.instances_repacked;
            geometry_cache_misses += materialized.geometry_cache_misses;
            path_vertices_repacked += materialized.path_vertices_repacked;
            path_indices_repacked += materialized.path_indices_repacked;
            self.active_instance_count += materialized.instances_repacked;
            let position = if self.painter_order_installed {
                self.painter_order_positions
                    .get(object_index)
                    .copied()
                    .flatten()
            } else {
                Some(object_index)
            };
            if let Some(position) = position {
                replacement_chunks.insert(position / Self::RENDER_ORDER_CHUNK_SIZE);
            }
        }
        for chunk in replacement_chunks {
            let start = chunk * Self::RENDER_ORDER_CHUNK_SIZE;
            self.rebuild_render_order_chunks(Some(start..start + Self::RENDER_ORDER_CHUNK_SIZE));
        }

        for &object_index in changes.object_indices() {
            let added = changes.added_indices().binary_search(&object_index).is_ok();
            let removed = changes
                .removed_indices()
                .binary_search(&object_index)
                .is_ok();
            if object_index >= old_slot_len
                || (removed && !added)
                || retirement_indices.binary_search(&object_index).is_ok()
                || materialized_indices.binary_search(&object_index).is_ok()
            {
                continue;
            }
            let object = &frame.objects[object_index];
            match self.slots[object_index] {
                PreparedSlot::Absent => {}
                PreparedSlot::Circle(index) => {
                    let packed = pack_circle(object, frame.reveal(object_index))
                        .with_color_profile(self.color_profile, object.style.emission);
                    instances_repacked += 1;
                    if self.circles[index] != packed {
                        self.circles[index] = packed;
                        push_dirty_range(&mut self.circle_dirty_ranges, index);
                    }
                }
                PreparedSlot::Rectangle(index) => {
                    let packed = pack_rectangle(object)
                        .with_color_profile(self.color_profile, object.style.emission);
                    instances_repacked += 1;
                    if self.rectangles[index] != packed {
                        self.rectangles[index] = packed;
                        push_dirty_range(&mut self.rectangle_dirty_ranges, index);
                    }
                }
                PreparedSlot::Line(index) => {
                    let packed = pack_line(object, frame.reveal(object_index))
                        .with_color_profile(self.color_profile, object.style.emission);
                    instances_repacked += 1;
                    if self.lines[index] != packed {
                        self.lines[index] = packed;
                        push_dirty_range(&mut self.line_dirty_ranges, index);
                    }
                }
                PreparedSlot::Path {
                    index,
                    batch,
                    partial_reveal_bits,
                    reveal_head,
                    ..
                } => {
                    let reveal = frame.reveal(object_index);
                    let packed = if partial_reveal_bits.is_some() {
                        // The temporary geometry already *is* Manim's partial VMobject.
                        // Never apply the legacy path shader reveal a second time.
                        pack_path(object, frame.render_transform(object_index), 1.0, 0.0)
                            .with_color_profile(self.color_profile, object.style.emission)
                    } else {
                        pack_path(
                            object,
                            frame.render_transform(object_index),
                            reveal,
                            frame.morph(object_index),
                        )
                        .with_color_profile(self.color_profile, object.style.emission)
                    };
                    instances_repacked += 1;
                    if self.paths[index] != packed {
                        self.paths[index] = packed;
                        push_dirty_range(&mut self.path_dirty_ranges, index);
                        self.update_mega_path_instance(batch, packed);
                    }
                    if let Some(head_index) = reveal_head {
                        let cache_index = self.path_batch_cache_indices[batch];
                        let mut packed_head = pack_path_reveal_head(
                            object,
                            frame.render_transform(object_index),
                            &self.path_mesh_cache[cache_index].mesh,
                            reveal,
                            frame.morph(object_index),
                        )
                        .with_color_profile(self.color_profile, object.style.emission);
                        // Analytic partial geometry already contains its endpoint.
                        if partial_reveal_bits.is_some() {
                            packed_head.style.opacity = 0.0;
                        }
                        instances_repacked += 1;
                        if self.lines[head_index] != packed_head {
                            self.lines[head_index] = packed_head;
                            push_dirty_range(&mut self.line_dirty_ranges, head_index);
                        }
                    }
                }
                PreparedSlot::Unsupported(_) => {}
            }
        }

        if let Some(range) = changes.painter_order_range() {
            self.rebuild_render_order_chunks(Some(range));
        }

        normalize_dirty_ranges(&mut self.circle_dirty_ranges);
        normalize_dirty_ranges(&mut self.rectangle_dirty_ranges);
        normalize_dirty_ranges(&mut self.line_dirty_ranges);
        normalize_dirty_ranges(&mut self.path_dirty_ranges);
        normalize_dirty_ranges(&mut self.path_vertex_dirty_ranges);
        normalize_dirty_ranges(&mut self.path_index_dirty_ranges);
        normalize_dirty_ranges(&mut self.mega_path_instance_dirty_ranges);
        normalize_dirty_ranges(&mut self.mega_path_index_dirty_ranges);
        self.sync_zero_contribution();

        // Incremental path replacements can create one CPU tessellation per
        // content version. Compact only after crossing a high-water mark, and
        // pin meshes still referenced by current draw descriptors so pruning
        // never invalidates a dormant or active row.
        let path_mesh_prune_window = self
            .path_mesh_cache_limit()
            .max(self.path_batch_cache_indices.len())
            .max(1);
        let path_mesh_prune_threshold = self
            .path_mesh_cache_prune_baseline
            .saturating_add(path_mesh_prune_window);
        if self.path_mesh_cache.len() > path_mesh_prune_threshold {
            self.prune_path_mesh_cache(frame, true);
        }

        self.sync_paint_routes();
        self.prepared_frame(
            frame.time,
            0,
            instances_repacked,
            geometry_cache_misses,
            path_vertices_repacked,
            path_indices_repacked,
            appended_indices.len() + materialized_indices.len() + reactivation_indices.len(),
            retirement_indices.len(),
            0,
        )
    }

    fn can_materialize_absent_slot(&self, frame: &FrameState, object_index: usize) -> bool {
        if !matches!(self.slots.get(object_index), Some(PreparedSlot::Absent))
            || !frame.is_drawable(object_index)
        {
            return false;
        }
        self.can_append_structural_slot(frame, object_index)
    }

    fn record_render_order_chunk(
        &self,
        object_index: usize,
        chunks: &mut std::collections::BTreeSet<usize>,
    ) {
        let position = if self.painter_order_installed {
            self.painter_order_positions
                .get(object_index)
                .copied()
                .flatten()
        } else {
            Some(object_index)
        };
        if let Some(position) = position {
            chunks.insert(position / Self::RENDER_ORDER_CHUNK_SIZE);
        }
    }

    fn can_append_structural_slot(&self, frame: &FrameState, object_index: usize) -> bool {
        if !frame.is_drawable(object_index) {
            return false;
        }
        matches!(
            frame.render_geometry(object_index),
            Some(
                GeometryRef::Circle { .. }
                    | GeometryRef::Rectangle { .. }
                    | GeometryRef::Line { .. }
                    | GeometryRef::VectorPath(_)
                    | GeometryRef::External(_)
            )
        )
    }

    fn append_structural_slot(
        &mut self,
        frame: &FrameState,
        object_index: usize,
    ) -> StructuralAppendStats {
        debug_assert!(
            object_index == self.slots.len()
                || matches!(self.slots.get(object_index), Some(PreparedSlot::Absent))
        );
        let object = &frame.objects[object_index];
        let Some(render_geometry) = frame.render_geometry(object_index) else {
            self.install_structural_slot(object_index, PreparedSlot::Absent);
            return StructuralAppendStats::default();
        };
        let reveal = frame.reveal(object_index);
        let temporary_reveal = temporary_style_path(render_geometry, reveal, object.style);
        let path = temporary_reveal
            .as_ref()
            .map(|(_, path)| path)
            .or(match render_geometry {
                GeometryRef::VectorPath(path) => Some(path),
                _ => None,
            });
        if let Some(path) = path {
            return self.append_path_structural_slot(
                frame,
                object_index,
                path,
                temporary_reveal.as_ref().map(|(key, _)| *key),
            );
        }

        let slot = match render_geometry {
            GeometryRef::Circle { .. } => {
                let index = self.circles.len();
                self.circle_ids.push(object.id);
                self.circles.push(
                    pack_circle(object, reveal)
                        .with_color_profile(self.color_profile, object.style.emission),
                );
                push_dirty_range(&mut self.circle_dirty_ranges, index);
                PreparedSlot::Circle(index)
            }
            GeometryRef::Rectangle { .. } => {
                let index = self.rectangles.len();
                self.rectangle_ids.push(object.id);
                self.rectangles.push(
                    pack_rectangle(object)
                        .with_color_profile(self.color_profile, object.style.emission),
                );
                push_dirty_range(&mut self.rectangle_dirty_ranges, index);
                PreparedSlot::Rectangle(index)
            }
            GeometryRef::Line { .. } => {
                let index = self.lines.len();
                self.line_ids.push(object.id);
                self.lines.push(
                    pack_line(object, reveal)
                        .with_color_profile(self.color_profile, object.style.emission),
                );
                push_dirty_range(&mut self.line_dirty_ranges, index);
                PreparedSlot::Line(index)
            }
            GeometryRef::MeshMorph(_) | GeometryRef::External(_) => {
                let index = self.unsupported.len();
                self.unsupported.push(object.id);
                PreparedSlot::Unsupported(index)
            }
            GeometryRef::VectorPath(_) => unreachable!("vector path must enter append path branch"),
        };
        if self.install_structural_slot(object_index, slot) {
            self.append_ordered_render_slot(slot);
        }
        StructuralAppendStats {
            instances_repacked: usize::from(!matches!(slot, PreparedSlot::Unsupported(_))),
            ..StructuralAppendStats::default()
        }
    }

    fn append_path_structural_slot(
        &mut self,
        frame: &FrameState,
        object_index: usize,
        path: &VectorPath,
        analytic_reveal: Option<AnalyticRevealKey>,
    ) -> StructuralAppendStats {
        let object = &frame.objects[object_index];
        let reveal = frame.reveal(object_index);
        let partial_reveal_bits = analytic_reveal
            .filter(|_| !retains_full_analytic_outline(object.style))
            .map(|_| reveal.clamp(0.0, 1.0).to_bits());
        let (cache_index, cache_miss) = match self.cache_path_mesh_at_progress(
            path,
            object.style,
            frame.render_transform(object_index),
            sampled_morph::SampledMeshOwner::Stable(object.id),
            frame.morph(object_index),
        ) {
            Ok(value) => value,
            Err(_) => {
                let slot = PreparedSlot::Unsupported(self.unsupported.len());
                self.unsupported.push(object.id);
                if self.install_structural_slot(object_index, slot) {
                    self.append_ordered_render_slot(slot);
                }
                return StructuralAppendStats::default();
            }
        };

        let packed = if partial_reveal_bits.is_some() {
            pack_path(object, frame.render_transform(object_index), 1.0, 0.0)
                .with_color_profile(self.color_profile, object.style.emission)
        } else {
            pack_path(
                object,
                frame.render_transform(object_index),
                reveal,
                frame.morph(object_index),
            )
            .with_color_profile(self.color_profile, object.style.emission)
        };
        let path_index = self.paths.len();
        self.path_ids.push(object.id);
        self.paths.push(packed);
        push_dirty_range(&mut self.path_dirty_ranges, path_index);

        let reveal_head_instance =
            if partial_reveal_bits.is_none() && should_create_path_reveal_head(object, reveal) {
                Some(
                    pack_path_reveal_head(
                        object,
                        frame.render_transform(object_index),
                        &self.path_mesh_cache[cache_index].mesh,
                        reveal,
                        frame.morph(object_index),
                    )
                    .with_color_profile(self.color_profile, object.style.emission),
                )
            } else {
                None
            };
        let reveal_head = reveal_head_instance.map(|instance| {
            let line_index = self.lines.len();
            self.line_ids.push(object.id);
            self.lines.push(instance);
            push_dirty_range(&mut self.line_dirty_ranges, line_index);
            line_index
        });

        let shared_geometry = self
            .path_batch_cache_indices
            .iter()
            .position(|&existing| existing == cache_index);
        let (vertex_range, index_range, vertices_repacked, indices_repacked, mega_eligible) =
            if let Some(ranges) = &self.path_mesh_cache[cache_index].resident {
                (ranges.vertices.clone(), ranges.indices.clone(), 0, 0, false)
            } else if let Some(batch) = shared_geometry {
                (
                    self.path_batch_vertex_ranges[batch].clone(),
                    self.path_batches[batch].index_range.clone(),
                    0,
                    0,
                    false,
                )
            } else {
                let (packed_vertices, local_indices) = {
                    let mesh = &self.path_mesh_cache[cache_index].mesh;
                    pack_path_mesh(mesh)
                };
                let vertex_start = u32::try_from(self.path_vertices.len())
                    .expect("path vertex count exceeds renderer limits");
                let index_start = u32::try_from(self.path_indices.len())
                    .expect("path index count exceeds renderer limits");
                self.path_vertices.extend_from_slice(&packed_vertices);
                self.path_indices.extend(local_indices.iter().map(|index| {
                    index
                        .checked_add(vertex_start)
                        .expect("path index exceeds renderer limits")
                }));
                let vertex_end = u32::try_from(self.path_vertices.len())
                    .expect("path vertex count exceeds renderer limits");
                let index_end = u32::try_from(self.path_indices.len())
                    .expect("path index count exceeds renderer limits");
                let vertex_range = vertex_start..vertex_end;
                let index_range = index_start..index_end;
                self.path_vertex_dirty_ranges
                    .push(range_usize_u32(&vertex_range));
                self.path_index_dirty_ranges
                    .push(range_usize_u32(&index_range));
                self.path_geometry_dirty = true;
                (
                    vertex_range,
                    index_range,
                    packed_vertices.len(),
                    local_indices.len(),
                    true,
                )
            };

        let batch = self.path_batches.len();
        let instance_start = u32::try_from(path_index).expect("path instance count exceeds limits");
        self.path_batch_vertex_ranges.push(vertex_range);
        self.path_batches.push(PathBatch {
            index_range,
            instance_range: instance_start..instance_start + 1,
            coverage: path_coverage(&self.path_mesh_cache[cache_index].mesh),
        });
        self.path_batch_cache_indices.push(cache_index);
        if !self.individual_path_draws {
            self.mega_path_segments.push(None);
            self.mega_path_detached.push(false);
        }
        let slot = PreparedSlot::Path {
            index: path_index,
            batch,
            analytic_reveal,
            partial_reveal_bits,
            reveal_head,
        };
        let appended_at_tail = self.install_structural_slot(object_index, slot);

        let appended_to_mega = mega_eligible && self.append_mega_path_draw(batch, packed);
        if appended_to_mega {
            if appended_at_tail {
                if let Some(line_index) = reveal_head {
                    self.append_ordered_reveal_head(line_index);
                }
            }
        } else if appended_at_tail {
            self.append_ordered_render_slot(slot);
        }

        StructuralAppendStats {
            instances_repacked: 1 + usize::from(reveal_head.is_some()),
            geometry_cache_misses: usize::from(cache_miss),
            path_vertices_repacked: vertices_repacked,
            path_indices_repacked: indices_repacked,
        }
    }

    /// Install one renderer-derived slot. Existing absent source rows keep their
    /// semantic index while their packed primitive record is appended locally.
    /// Returns whether the source row itself was appended at the tail.
    fn install_structural_slot(&mut self, object_index: usize, slot: PreparedSlot) -> bool {
        if object_index == self.slots.len() {
            self.slots.push(slot);
            self.slot_presences.push(true);
            true
        } else {
            debug_assert!(matches!(self.slots[object_index], PreparedSlot::Absent));
            self.slots[object_index] = slot;
            self.slot_presences[object_index] = true;
            false
        }
    }

    fn retire_structural_slot(&mut self, object_index: usize) -> usize {
        match self.slots[object_index] {
            PreparedSlot::Absent => 0,
            PreparedSlot::Circle(index) => {
                if self.circles[index].style.opacity != 0.0 {
                    self.circles[index].style.opacity = 0.0;
                    push_dirty_range(&mut self.circle_dirty_ranges, index);
                }
                1
            }
            PreparedSlot::Rectangle(index) => {
                if self.rectangles[index].style.opacity != 0.0 {
                    self.rectangles[index].style.opacity = 0.0;
                    push_dirty_range(&mut self.rectangle_dirty_ranges, index);
                }
                1
            }
            PreparedSlot::Line(index) => {
                if self.lines[index].style.opacity != 0.0 {
                    self.lines[index].style.opacity = 0.0;
                    push_dirty_range(&mut self.line_dirty_ranges, index);
                }
                1
            }
            PreparedSlot::Path {
                index,
                batch,
                reveal_head,
                ..
            } => {
                let mut packed = self.paths[index];
                packed.style.opacity = 0.0;
                if self.paths[index] != packed {
                    self.paths[index] = packed;
                    push_dirty_range(&mut self.path_dirty_ranges, index);
                    self.update_mega_path_instance(batch, packed);
                }
                let mut repacked = 1;
                if let Some(head_index) = reveal_head {
                    repacked += 1;
                    if self.lines[head_index].style.opacity != 0.0 {
                        self.lines[head_index].style.opacity = 0.0;
                        push_dirty_range(&mut self.line_dirty_ranges, head_index);
                    }
                }
                repacked
            }
            PreparedSlot::Unsupported(_) => 0,
        }
    }

    fn can_replace_unique_path_geometry(&self, frame: &FrameState, object_index: usize) -> bool {
        let Some(object) = frame.objects.get(object_index) else {
            return false;
        };
        if !frame.is_drawable(object_index) {
            return false;
        }
        let Some(PreparedSlot::Path { index, batch, .. }) = self.slots.get(object_index) else {
            return false;
        };
        let Some(path_batch) = self.path_batches.get(*batch) else {
            return false;
        };
        let Some(render_geometry) = frame.render_geometry(object_index) else {
            return false;
        };
        let reveal = frame.reveal(object_index);
        let has_replacement_path = temporary_style_path(render_geometry, reveal, object.style)
            .is_some()
            || matches!(render_geometry, GeometryRef::VectorPath(_));
        path_batch.instance_range.end == path_batch.instance_range.start + 1
            && self.path_ids.get(*index) == Some(&object.id)
            && has_replacement_path
    }

    fn replace_unique_path_geometry(
        &mut self,
        frame: &FrameState,
        object_index: usize,
    ) -> Result<PathReplacementStats, noon_geometry::GeometryError> {
        let object = &frame.objects[object_index];
        let render_geometry = frame
            .render_geometry(object_index)
            .expect("unique path replacement preflight requires renderable geometry");
        let reveal = frame.reveal(object_index);
        let temporary_reveal = temporary_style_path(render_geometry, reveal, object.style);
        let path = temporary_reveal
            .as_ref()
            .map(|(_, path)| path)
            .or(match render_geometry {
                GeometryRef::VectorPath(path) => Some(path),
                _ => None,
            })
            .expect("unique path replacement preflight requires renderable path geometry");
        let PreparedSlot::Path {
            batch,
            reveal_head: previous_reveal_head,
            ..
        } = self.slots[object_index]
        else {
            unreachable!("unique path replacement preflight requires a path slot");
        };
        let (cache_index, cache_miss) = self.cache_path_mesh_at_progress(
            path,
            object.style,
            frame.render_transform(object_index),
            sampled_morph::SampledMeshOwner::Stable(object.id),
            frame.morph(object_index),
        )?;
        let resident = self.path_mesh_cache[cache_index].resident.clone();
        let (vertices_repacked, indices_repacked) = if let Some(ranges) = resident {
            let old_vertices = self.path_batch_vertex_ranges[batch].clone();
            let old_indices = self.path_batches[batch].index_range.clone();
            if old_vertices.start as usize >= self.resident_vertex_count {
                insert_free_range(&mut self.path_vertex_free_ranges, old_vertices);
            }
            if old_indices.start as usize >= self.resident_index_count {
                insert_free_range(&mut self.path_index_free_ranges, old_indices);
            }
            self.path_batch_vertex_ranges[batch] = ranges.vertices;
            self.path_batches[batch].index_range = ranges.indices;
            (0, 0)
        } else {
            let mesh = &self.path_mesh_cache[cache_index].mesh;
            let (packed_vertices, local_indices) = pack_path_mesh(mesh);

            let old_vertex_range = self.path_batch_vertex_ranges[batch].clone();
            let old_vertex_range = if old_vertex_range.start < self.resident_vertex_count as u32 {
                0..0
            } else {
                old_vertex_range
            };
            let old_index_range = self.path_batches[batch].index_range.clone();
            let old_index_range = if old_index_range.start < self.resident_index_count as u32 {
                0..0
            } else {
                old_index_range
            };
            let vertex_range = allocate_replacement_range(
                old_vertex_range,
                packed_vertices.len(),
                &mut self.path_vertex_free_ranges,
                self.path_vertices.len(),
            );
            let index_range = allocate_replacement_range(
                old_index_range,
                local_indices.len(),
                &mut self.path_index_free_ranges,
                self.path_indices.len(),
            );

            let vertex_range_usize = range_usize_u32(&vertex_range);
            if self.path_vertices.len() < vertex_range_usize.end {
                self.path_vertices
                    .resize(vertex_range_usize.end, PathVertex::zeroed());
            }
            self.path_vertices[vertex_range_usize.clone()].copy_from_slice(&packed_vertices);
            self.path_vertex_dirty_ranges.push(vertex_range_usize);

            let index_range_usize = range_usize_u32(&index_range);
            if self.path_indices.len() < index_range_usize.end {
                self.path_indices.resize(index_range_usize.end, 0);
            }
            let vertex_start = vertex_range.start;
            for (target, local) in self.path_indices[index_range_usize.clone()]
                .iter_mut()
                .zip(local_indices.iter().copied())
            {
                *target = local
                    .checked_add(vertex_start)
                    .expect("path index exceeds renderer limits");
            }
            self.path_index_dirty_ranges.push(index_range_usize);

            self.path_batch_vertex_ranges[batch] = vertex_range;
            self.path_batches[batch].index_range = index_range;
            self.path_geometry_dirty = true;
            (packed_vertices.len(), local_indices.len())
        };
        self.path_batch_cache_indices[batch] = cache_index;
        self.transient_path_groups_packed = false;
        self.path_batches[batch].coverage = path_coverage(&self.path_mesh_cache[cache_index].mesh);
        // Keep at most one endpoint slot per object across mesh replacements.
        // A full-to-partial reveal allocates it once; later invalid states
        // retain the slot but pack it with zero opacity before submission.
        let replacement_reveal_head = previous_reveal_head.or_else(|| {
            if (temporary_reveal.is_some() && !retains_full_analytic_outline(object.style))
                || !should_create_path_reveal_head(object, reveal)
            {
                return None;
            }
            let index = self.lines.len();
            self.line_ids.push(object.id);
            self.lines.push(
                pack_path_reveal_head(
                    object,
                    frame.render_transform(object_index),
                    &self.path_mesh_cache[cache_index].mesh,
                    reveal,
                    frame.morph(object_index),
                )
                .with_color_profile(self.color_profile, object.style.emission),
            );
            push_dirty_range(&mut self.line_dirty_ranges, index);
            Some(index)
        });
        if let PreparedSlot::Path {
            analytic_reveal,
            partial_reveal_bits,
            reveal_head,
            ..
        } = &mut self.slots[object_index]
        {
            *analytic_reveal = temporary_reveal.as_ref().map(|(key, _)| *key);
            *partial_reveal_bits = temporary_reveal
                .as_ref()
                .filter(|_| !retains_full_analytic_outline(object.style))
                .map(|_| reveal.clamp(0.0, 1.0).to_bits());
            *reveal_head = replacement_reveal_head;
        }
        self.detach_mega_path(batch);
        Ok(PathReplacementStats {
            cache_miss,
            vertices_repacked,
            indices_repacked,
        })
    }

    fn rebuild<'a>(&'a mut self, frame: &FrameState) -> PreparedFrame<'a> {
        self.prune_path_mesh_cache(frame, false);
        let capacities_before = self.capacities();

        self.circle_ids.clear();
        self.circles.clear();
        self.rectangle_ids.clear();
        self.rectangles.clear();
        self.line_ids.clear();
        self.lines.clear();
        self.path_ids.clear();
        self.paths.clear();
        self.path_batches.clear();
        self.path_batch_vertex_ranges.clear();
        self.path_vertex_free_ranges.clear();
        self.path_index_free_ranges.clear();
        self.render_batches.clear();
        self.render_chunks.clear();
        self.render_chunks_active = false;
        self.render_order_batch_count = 0;
        self.render_order_mega_batch_count = 0;
        self.render_order_mega_path_count = 0;
        self.render_chunk_boundary_merges.clear();
        self.render_order_boundary_merge_count = 0;
        self.render_order_mega_boundary_merge_count = 0;
        let previous_path_batch_cache_indices = std::mem::take(&mut self.path_batch_cache_indices);
        self.unsupported.clear();
        self.slots.clear();
        self.slot_presences.clear();
        self.active_instance_count = 0;
        self.zero_contribution = Default::default();
        self.clear_dirty_ranges();

        self.paint_changes.extend(self.fill_paints.keys().copied());
        self.fill_paints.clear();
        self.paint_indices = Default::default();
        self.paint_routes.clear();

        let mut path_groups = Vec::<PathGroup>::new();
        let mut path_group_lookup = HashMap::<usize, usize>::new();
        let mut geometry_cache_misses = 0;
        for (object_index, object) in frame.objects.iter().enumerate() {
            self.sync_fill_paint(frame, object_index);
            if !frame.is_drawable(object_index) {
                self.slots.push(PreparedSlot::Absent);
                self.slot_presences.push(false);
                continue;
            }
            let Some(render_geometry) = frame.render_geometry(object_index) else {
                self.slots.push(PreparedSlot::Absent);
                self.slot_presences.push(true);
                continue;
            };
            let temporary_reveal =
                temporary_style_path(render_geometry, frame.reveal(object_index), object.style);
            let path = temporary_reveal
                .as_ref()
                .map(|(_, path)| path)
                .or(match render_geometry {
                    GeometryRef::VectorPath(path) => Some(path),
                    _ => None,
                });
            if let Some(path) = path {
                let cache_index = match self.cache_path_mesh_at_progress(
                    path,
                    object.style,
                    frame.render_transform(object_index),
                    sampled_morph::SampledMeshOwner::Stable(object.id),
                    frame.morph(object_index),
                ) {
                    Ok((index, cache_miss)) => {
                        geometry_cache_misses += usize::from(cache_miss);
                        index
                    }
                    Err(_) => {
                        self.slots
                            .push(PreparedSlot::Unsupported(self.unsupported.len()));
                        self.slot_presences.push(true);
                        self.unsupported.push(object.id);
                        continue;
                    }
                };
                let batch = match path_group_lookup.get(&cache_index).copied() {
                    Some(batch) => batch,
                    None => {
                        let batch = path_groups.len();
                        path_groups.push(PathGroup {
                            cache_index,
                            ids: Vec::new(),
                            instances: Vec::new(),
                        });
                        path_group_lookup.insert(cache_index, batch);
                        batch
                    }
                };
                let reveal = frame.reveal(object_index);
                let index = path_groups[batch].instances.len();
                let partial_reveal_bits = temporary_reveal
                    .as_ref()
                    .filter(|_| !retains_full_analytic_outline(object.style))
                    .map(|_| reveal.clamp(0.0, 1.0).to_bits());
                path_groups[batch].ids.push(object.id);
                path_groups[batch]
                    .instances
                    .push(if partial_reveal_bits.is_some() {
                        pack_path(object, frame.render_transform(object_index), 1.0, 0.0)
                            .with_color_profile(self.color_profile, object.style.emission)
                    } else {
                        pack_path(
                            object,
                            frame.render_transform(object_index),
                            reveal,
                            frame.morph(object_index),
                        )
                        .with_color_profile(self.color_profile, object.style.emission)
                    });
                let reveal_head = if partial_reveal_bits.is_none()
                    && should_create_path_reveal_head(object, reveal)
                {
                    let head_index = self.lines.len();
                    self.line_ids.push(object.id);
                    self.lines.push(
                        pack_path_reveal_head(
                            object,
                            frame.render_transform(object_index),
                            &self.path_mesh_cache[cache_index].mesh,
                            reveal,
                            frame.morph(object_index),
                        )
                        .with_color_profile(self.color_profile, object.style.emission),
                    );
                    Some(head_index)
                } else {
                    None
                };
                self.slots.push(PreparedSlot::Path {
                    index,
                    batch,
                    analytic_reveal: temporary_reveal.as_ref().map(|(key, _)| *key),
                    partial_reveal_bits,
                    reveal_head,
                });
                self.slot_presences.push(true);
                continue;
            }

            match render_geometry {
                GeometryRef::Circle { .. } => {
                    self.slots.push(PreparedSlot::Circle(self.circles.len()));
                    self.slot_presences.push(true);
                    self.circle_ids.push(object.id);
                    self.circles.push(
                        pack_circle(object, frame.reveal(object_index))
                            .with_color_profile(self.color_profile, object.style.emission),
                    );
                }
                GeometryRef::Rectangle { .. } => {
                    self.slots
                        .push(PreparedSlot::Rectangle(self.rectangles.len()));
                    self.slot_presences.push(true);
                    self.rectangle_ids.push(object.id);
                    self.rectangles.push(
                        pack_rectangle(object)
                            .with_color_profile(self.color_profile, object.style.emission),
                    );
                }
                GeometryRef::Line { .. } => {
                    self.slots.push(PreparedSlot::Line(self.lines.len()));
                    self.slot_presences.push(true);
                    self.line_ids.push(object.id);
                    self.lines.push(
                        pack_line(object, frame.reveal(object_index))
                            .with_color_profile(self.color_profile, object.style.emission),
                    );
                }
                GeometryRef::VectorPath(_) => {
                    unreachable!("vector path must enter the path preparation branch")
                }
                GeometryRef::MeshMorph(_) | GeometryRef::External(_) => {
                    self.slots
                        .push(PreparedSlot::Unsupported(self.unsupported.len()));
                    self.slot_presences.push(true);
                    self.unsupported.push(object.id);
                }
            }
        }

        let (group_offsets, path_vertices_repacked, path_indices_repacked) =
            if self.resident_vertex_count != 0 || self.resident_index_count != 0 {
                self.transient_path_groups_packed = false;
                self.pack_resident_path_groups(path_groups)
            } else {
                self.pack_transient_path_groups(path_groups, &previous_path_batch_cache_indices)
            };
        for slot in &mut self.slots {
            if let PreparedSlot::Path { index, batch, .. } = slot {
                *index += group_offsets[*batch];
            }
        }
        self.active_instance_count = self
            .slots
            .iter()
            .copied()
            .zip(self.slot_presences.iter().copied())
            .filter_map(|(slot, present)| present.then_some(prepared_slot_instance_count(slot)))
            .sum();
        self.rebuild_ordered_render_batches();
        self.rebuild_mega_path_draws();
        self.rebuild_render_order_chunks(None);

        if !self.circles.is_empty() {
            self.circle_dirty_ranges.push(0..self.circles.len());
        }
        if !self.rectangles.is_empty() {
            self.rectangle_dirty_ranges.push(0..self.rectangles.len());
        }
        if !self.lines.is_empty() {
            self.line_dirty_ranges.push(0..self.lines.len());
        }
        if !self.paths.is_empty() {
            self.path_dirty_ranges.push(0..self.paths.len());
        }
        self.sync_zero_contribution();
        self.initialized = true;
        self.path_mesh_cache_prune_baseline = self.path_mesh_cache.len();

        let capacities_after = self.capacities();
        let capacity_growths = capacities_before
            .into_iter()
            .zip(capacities_after)
            .filter(|(before, after)| after > before)
            .count();

        self.sync_paint_routes();
        self.prepared_frame(
            frame.time,
            capacity_growths,
            self.circles.len() + self.rectangles.len() + self.lines.len() + self.paths.len(),
            geometry_cache_misses,
            path_vertices_repacked,
            path_indices_repacked,
            0,
            0,
            1,
        )
    }

    fn pack_transient_path_groups(
        &mut self,
        path_groups: Vec<PathGroup>,
        previous_path_batch_cache_indices: &[usize],
    ) -> (Vec<usize>, usize, usize) {
        let reuse_packed_path_geometry = self.packed_path_mesh_cache_generation
            == self.path_mesh_cache_generation
            && self.transient_path_groups_packed
            && previous_path_batch_cache_indices.len() == path_groups.len()
            && previous_path_batch_cache_indices
                .iter()
                .zip(&path_groups)
                .all(|(&cache_index, group)| cache_index == group.cache_index);
        let mut next_vertices = (!reuse_packed_path_geometry).then(Vec::new);
        let mut next_indices = (!reuse_packed_path_geometry).then(Vec::new);
        let mut vertex_count = 0usize;
        let mut index_count = 0usize;
        let mut group_offsets = Vec::with_capacity(path_groups.len());
        for group in path_groups {
            let instance_start = self.paths.len();
            group_offsets.push(instance_start);
            self.path_ids.extend(group.ids);
            self.paths.extend(group.instances);

            let mesh = &self.path_mesh_cache[group.cache_index].mesh;
            let vertex_start =
                u32::try_from(vertex_count).expect("path vertex count exceeds renderer limits");
            let index_start =
                u32::try_from(index_count).expect("path index count exceeds renderer limits");
            if let (Some(vertices), Some(indices)) = (next_vertices.as_mut(), next_indices.as_mut())
            {
                let (packed_vertices, local_indices) = pack_path_mesh(mesh);
                vertices.extend_from_slice(&packed_vertices);
                indices.extend(local_indices.iter().map(|index| {
                    index
                        .checked_add(vertex_start)
                        .expect("path index exceeds renderer limits")
                }));
            }
            vertex_count += packed_path_vertex_count(mesh);
            index_count += packed_path_index_count(mesh);
            let vertex_end =
                u32::try_from(vertex_count).expect("path vertex count exceeds renderer limits");
            let index_end =
                u32::try_from(index_count).expect("path index count exceeds renderer limits");
            self.path_batch_vertex_ranges.push(vertex_start..vertex_end);
            let instance_end = u32::try_from(self.paths.len())
                .expect("path instance count exceeds renderer limits");
            self.path_batches.push(PathBatch {
                index_range: index_start..index_end,
                instance_range: u32::try_from(instance_start)
                    .expect("path instance count exceeds renderer limits")
                    ..instance_end,
                coverage: path_coverage(mesh),
            });
            self.path_batch_cache_indices.push(group.cache_index);
        }
        let (path_vertices_repacked, path_indices_repacked) = if reuse_packed_path_geometry {
            self.path_geometry_dirty = false;
            (0, 0)
        } else {
            let next_vertices = next_vertices.expect("path vertices must be repacked");
            let next_indices = next_indices.expect("path indices must be repacked");
            let repacked = (next_vertices.len(), next_indices.len());
            self.path_geometry_dirty =
                self.path_vertices != next_vertices || self.path_indices != next_indices;
            self.path_vertices = next_vertices;
            self.path_indices = next_indices;
            if !self.path_vertices.is_empty() {
                self.path_vertex_dirty_ranges
                    .push(0..self.path_vertices.len());
            }
            if !self.path_indices.is_empty() {
                self.path_index_dirty_ranges
                    .push(0..self.path_indices.len());
            }
            self.packed_path_mesh_cache_generation = self.path_mesh_cache_generation;
            repacked
        };
        self.transient_path_groups_packed = true;
        (group_offsets, path_vertices_repacked, path_indices_repacked)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepared_frame(
        &self,
        time: f64,
        capacity_growths: usize,
        instances_repacked: usize,
        geometry_cache_misses: usize,
        path_vertices_repacked: usize,
        path_indices_repacked: usize,
        structural_slots_added: usize,
        structural_slots_retired: usize,
        full_rebuilds: usize,
    ) -> PreparedFrame<'_> {
        let batch_count = if !self.render_chunks_active {
            self.render_batches.len()
        } else {
            self.render_order_batch_count - self.render_order_boundary_merge_count
        };
        let dirty_instance_count = dirty_len(&self.circle_dirty_ranges)
            + dirty_len(&self.rectangle_dirty_ranges)
            + dirty_len(&self.line_dirty_ranges);
        let dirty_instance_count = dirty_instance_count + dirty_len(&self.path_dirty_ranges);
        PreparedFrame {
            color_profile: self.color_profile,
            fill_paints: &self.fill_paints,
            paint_changes: &self.paint_changes,
            paint_indices: &self.paint_indices,
            time,
            circle_ids: &self.circle_ids,
            circles: &self.circles,
            rectangle_ids: &self.rectangle_ids,
            rectangles: &self.rectangles,
            line_ids: &self.line_ids,
            lines: &self.lines,
            path_ids: &self.path_ids,
            paths: &self.paths,
            path_vertices: &self.path_vertices,
            path_indices: &self.path_indices,
            path_batches: &self.path_batches,
            path_mesh_cache: &self.path_mesh_cache,
            path_batch_cache_indices: &self.path_batch_cache_indices,
            mega_path_indices: &self.mega_path_indices,
            mega_path_vertex_instances: &self.mega_path_vertex_instances,
            mega_path_batches: &self.mega_path_batches,
            render_batches: &self.render_batches,
            render_chunks: if self.render_chunks_active {
                &self.render_chunks
            } else {
                &[]
            },
            render_chunks_active: self.render_chunks_active,
            unsupported: &self.unsupported,
            circle_dirty_ranges: &self.circle_dirty_ranges,
            rectangle_dirty_ranges: &self.rectangle_dirty_ranges,
            line_dirty_ranges: &self.line_dirty_ranges,
            path_dirty_ranges: &self.path_dirty_ranges,
            path_vertex_dirty_ranges: &self.path_vertex_dirty_ranges,
            path_index_dirty_ranges: &self.path_index_dirty_ranges,
            mega_path_instance_dirty_ranges: &self.mega_path_instance_dirty_ranges,
            mega_path_index_dirty_ranges: &self.mega_path_index_dirty_ranges,
            mega_path_index_dirty: self.mega_path_index_dirty,
            path_geometry_dirty: self.path_geometry_dirty,
            stats: RenderStats {
                batch_count,
                instance_count: self.active_instance_count,
                unsupported_count: self.unsupported.len(),
                capacity_growths,
                instances_repacked,
                dirty_instance_count,
                geometry_cache_misses,
                path_vertices_repacked,
                path_indices_repacked,
                mega_path_count: if !self.render_chunks_active {
                    self.mega_path_batches
                        .iter()
                        .map(|batch| batch.path_count)
                        .sum()
                } else {
                    self.render_order_mega_path_count
                },
                mega_path_batch_count: if !self.render_chunks_active {
                    self.mega_path_batches.len()
                } else {
                    self.render_order_mega_batch_count - self.render_order_mega_boundary_merge_count
                },
                mega_path_index_count: self.mega_path_indices.len(),
                mega_path_indices_repacked: dirty_len(&self.mega_path_index_dirty_ranges),
                mega_path_instance_vertices_repacked: dirty_len(
                    &self.mega_path_instance_dirty_ranges,
                ),
                path_vertex_free_range_count: self.path_vertex_free_ranges.len(),
                path_vertex_free_element_count: self
                    .path_vertex_free_ranges
                    .iter()
                    .map(|range| (range.end - range.start) as usize)
                    .sum(),
                path_index_free_range_count: self.path_index_free_ranges.len(),
                path_index_free_element_count: self
                    .path_index_free_ranges
                    .iter()
                    .map(|range| (range.end - range.start) as usize)
                    .sum(),
                mega_path_detached_count: self
                    .mega_path_detached
                    .iter()
                    .filter(|&&detached| detached)
                    .count(),
                structural_slots_added,
                structural_slots_retired,
                full_rebuilds,
                render_order_positions_visited: self.render_order_positions_visited,
                render_order_chunks_rebuilt: self.render_order_chunks_rebuilt,
            },
            slots: &self.slots,
            slot_presences: &self.slot_presences,
            complete_submission: true,
            submitted_source_slots: None,
            zero_contribution: &self.zero_contribution,
            mega_path_offsets: &self.mega_path_offsets,
        }
    }

    fn clear_dirty_ranges(&mut self) {
        self.paint_changes.clear();
        self.paint_order_changes.clear();
        self.paint_routes_pending.clear();
        self.circle_dirty_ranges.clear();
        self.rectangle_dirty_ranges.clear();
        self.line_dirty_ranges.clear();
        self.path_dirty_ranges.clear();
        self.path_vertex_dirty_ranges.clear();
        self.path_index_dirty_ranges.clear();
        self.mega_path_instance_dirty_ranges.clear();
        self.mega_path_index_dirty_ranges.clear();
        self.mega_path_index_dirty = false;
        self.path_geometry_dirty = false;
        self.render_order_positions_visited = 0;
        self.render_order_chunks_rebuilt = 0;
    }

    fn slot_matches(&self, frame: &FrameState, object_index: usize) -> bool {
        let Some(object) = frame.objects.get(object_index) else {
            return false;
        };
        let Some(slot) = self.slots.get(object_index) else {
            return false;
        };
        if !frame.is_drawable(object_index) {
            return matches!(slot, PreparedSlot::Absent);
        }
        if matches!(slot, PreparedSlot::Absent) {
            return false;
        }
        let Some(render_geometry) = frame.render_geometry(object_index) else {
            return false;
        };
        match slot {
            PreparedSlot::Absent => false,
            PreparedSlot::Circle(index) => {
                matches!(render_geometry, GeometryRef::Circle { .. })
                    && !retains_full_analytic_outline(object.style)
                    && effective_background_stroke_width(object.style) == 0.0
                    && self.circle_ids.get(*index) == Some(&object.id)
            }
            PreparedSlot::Rectangle(index) => {
                matches!(render_geometry, GeometryRef::Rectangle { .. })
                    && !retains_full_analytic_outline(object.style)
                    && effective_background_stroke_width(object.style) == 0.0
                    && frame.reveal(object_index) >= 1.0
                    && self.rectangle_ids.get(*index) == Some(&object.id)
            }
            PreparedSlot::Line(index) => {
                matches!(render_geometry, GeometryRef::Line { .. })
                    && !retains_full_analytic_outline(object.style)
                    && effective_background_stroke_width(object.style) == 0.0
                    && self.line_ids.get(*index) == Some(&object.id)
            }
            PreparedSlot::Path {
                index,
                batch,
                analytic_reveal,
                partial_reveal_bits,
                reveal_head,
            } => {
                let Some(cache_index) = self.path_batch_cache_indices.get(*batch) else {
                    return false;
                };
                let cache = &self.path_mesh_cache[*cache_index];
                let geometry_matches = match analytic_reveal {
                    Some(expected) if retains_full_analytic_outline(object.style) => {
                        partial_reveal_bits.is_none()
                            && analytic_outline_key(render_geometry) == Some(*expected)
                    }
                    Some(expected) => {
                        let reveal = frame.reveal(object_index).clamp(0.0, 1.0);
                        *partial_reveal_bits == Some(reveal.to_bits())
                            && temporary_style_path(render_geometry, reveal, object.style)
                                .is_some_and(|(key, path)| *expected == key && cache.path == path)
                    }
                    None => {
                        let GeometryRef::VectorPath(path) = render_geometry else {
                            return false;
                        };
                        cache.path == **path
                    }
                };
                let reveal_head_available = reveal_head.is_some()
                    || !should_create_path_reveal_head(object, frame.reveal(object_index));
                let flow_dimensions_valid = object.style.stroke_flow.is_none_or(|flow| {
                    let previous = self.paths[*index].stroke_flow;
                    (previous[0] == flow.dash()
                        && previous[1] == flow.period()
                        && previous[3]
                            == if flow.is_dotted() {
                                object.style.stroke_width * 0.5
                            } else {
                                0.0
                            })
                        || cache
                            .mesh
                            .stroke_flow_geometry()
                            .is_some_and(|geometry| geometry.validate(flow).is_ok())
                });
                self.path_ids.get(*index) == Some(&object.id)
                    && geometry_matches
                    && cache.sampled.as_ref().is_none_or(|sampled| {
                        sampled.owner == sampled_morph::SampledMeshOwner::Stable(object.id)
                            && sampled.progress_bits == frame.morph(object_index).to_bits()
                    })
                    && reveal_head_available
                    && cache.stroke_transform
                        == path_stroke_transform_key(
                            object.style,
                            frame.render_transform(object_index),
                        )
                    && cache.stroke_width_bits == object.style.stroke_width.to_bits()
                    && cache.background_stroke_width_bits
                        == effective_background_stroke_width(object.style).to_bits()
                    && cache.stroke_join == object.style.stroke_join
                    && cache.stroke_cap == object.style.stroke_cap
                    && cache.sketch_stroke == sketch_stroke_key(object.style)
                    && cache.stroke_flow == object.style.stroke_flow.is_some()
                    && flow_dimensions_valid
                    && validate_stroke_flow_profile(&cache.path, object.style).is_ok()
                    && path_fill_cache_matches(cache.fill_enabled, &cache.path, object.style)
            }
            PreparedSlot::Unsupported(index) => {
                matches!(render_geometry, GeometryRef::External(_))
                    && self.unsupported.get(*index) == Some(&object.id)
            }
        }
    }

    fn capacities(&self) -> [usize; 34] {
        [
            self.circle_ids.capacity(),
            self.circles.capacity(),
            self.rectangle_ids.capacity(),
            self.rectangles.capacity(),
            self.line_ids.capacity(),
            self.lines.capacity(),
            self.path_ids.capacity(),
            self.paths.capacity(),
            self.path_vertices.capacity(),
            self.path_indices.capacity(),
            self.path_batches.capacity(),
            self.path_batch_vertex_ranges.capacity(),
            self.mega_path_indices.capacity(),
            self.mega_path_vertex_instances.capacity(),
            self.mega_path_batches.capacity(),
            self.mega_path_segments.capacity(),
            self.mega_path_offsets.capacity(),
            self.mega_path_detached.capacity(),
            self.mega_path_instance_dirty_ranges.capacity(),
            self.mega_path_index_dirty_ranges.capacity(),
            self.path_batch_cache_indices.capacity(),
            self.path_mesh_cache.capacity(),
            self.path_mesh_lookup.capacity(),
            self.unsupported.capacity(),
            self.slots.capacity(),
            self.slot_presences.capacity(),
            self.circle_dirty_ranges.capacity(),
            self.rectangle_dirty_ranges.capacity(),
            self.line_dirty_ranges.capacity(),
            self.path_dirty_ranges.capacity(),
            self.path_vertex_dirty_ranges.capacity(),
            self.path_index_dirty_ranges.capacity(),
            self.path_vertex_free_ranges.capacity(),
            self.path_index_free_ranges.capacity(),
        ]
    }

    fn cache_path_mesh(
        &mut self,
        path: &VectorPath,
        style: Style,
        transform: Transform2D,
    ) -> Result<(usize, bool), noon_geometry::GeometryError> {
        let stroke_transform = path_stroke_transform_key(style, transform);
        let stroke_width_bits = style.stroke_width.to_bits();
        let background_stroke_width_bits = effective_background_stroke_width(style).to_bits();
        for fill_enabled in path_fill_cache_candidates(path, style)
            .into_iter()
            .flatten()
        {
            let key = path_mesh_key(
                path,
                stroke_transform,
                stroke_width_bits,
                background_stroke_width_bits,
                style.stroke_join,
                style.stroke_cap,
                sketch_stroke_key(style),
                fill_enabled,
                style.stroke_flow.is_some(),
            );
            if let Some(index) = self.find_cached_path_mesh_index(path, key) {
                if let (Some(flow), Some(geometry)) = (
                    style.stroke_flow,
                    self.path_mesh_cache[index].mesh.stroke_flow_geometry(),
                ) {
                    geometry.validate(flow)?;
                }
                self.mark_path_mesh_used(index);
                return Ok((index, false));
            }
        }

        let requested_fill = style.fill.is_some();
        let (mesh, fill_enabled) =
            match tessellate_path_mesh_with_fill(path, style, transform, requested_fill) {
                Ok(mesh) => (mesh, requested_fill),
                Err(_) if transparent_morph_fill_fallback_allowed(path, style) => (
                    tessellate_path_mesh_with_fill(path, style, transform, false)?,
                    false,
                ),
                Err(error) => return Err(error),
            };
        let key = path_mesh_key(
            path,
            stroke_transform,
            stroke_width_bits,
            background_stroke_width_bits,
            style.stroke_join,
            style.stroke_cap,
            sketch_stroke_key(style),
            fill_enabled,
            style.stroke_flow.is_some(),
        );
        let index = self.path_mesh_cache.len();
        let last_used = self.next_path_mesh_use();
        self.path_mesh_cache.push(CachedPathMesh {
            path: path.clone(),
            stroke_transform,
            stroke_width_bits,
            background_stroke_width_bits,
            stroke_join: style.stroke_join,
            stroke_cap: style.stroke_cap,
            sketch_stroke: sketch_stroke_key(style),
            fill_enabled,
            stroke_flow: style.stroke_flow.is_some(),
            bounds: tessellated_path_bounds(&mesh),
            mesh,
            resident: None,
            last_used,
            sampled: None,
        });
        self.path_mesh_lookup.entry(key).or_default().push(index);
        Ok((index, true))
    }

    fn find_cached_path_mesh_index(&self, path: &VectorPath, key: PathMeshKey) -> Option<usize> {
        self.path_mesh_lookup.get(&key).and_then(|candidates| {
            candidates.iter().copied().find(|&index| {
                let entry = &self.path_mesh_cache[index];
                entry.path == *path
                    && entry.stroke_transform == key.stroke_transform
                    && entry.stroke_width_bits == key.stroke_width_bits
                    && entry.background_stroke_width_bits == key.background_stroke_width_bits
                    && entry.stroke_join == key.stroke_join
                    && entry.stroke_cap == key.stroke_cap
                    && entry.sketch_stroke == key.sketch_stroke
                    && entry.fill_enabled == key.fill_enabled
                    && entry.stroke_flow == key.stroke_flow
            })
        })
    }

    pub(crate) fn cached_path_mesh(
        &mut self,
        path: &VectorPath,
        style: Style,
        transform: Transform2D,
        owner: sampled_morph::SampledMeshOwner,
        progress: f32,
    ) -> Result<(&TessellatedPath, bool), noon_geometry::GeometryError> {
        let (index, cache_miss) =
            self.cache_path_mesh_at_progress(path, style, transform, owner, progress)?;
        Ok((&self.path_mesh_cache[index].mesh, cache_miss))
    }

    #[cfg(test)]
    pub(crate) fn path_mesh_cache_len(&self) -> usize {
        self.path_mesh_cache.len()
    }

    fn next_path_mesh_use(&mut self) -> u64 {
        self.path_mesh_clock = self.path_mesh_clock.saturating_add(1);
        self.path_mesh_clock
    }

    fn mark_path_mesh_used(&mut self, index: usize) {
        let last_used = self.next_path_mesh_use();
        self.path_mesh_cache[index].last_used = last_used;
    }

    fn prune_path_mesh_cache(&mut self, frame: &FrameState, preserve_current_batches: bool) {
        let limit = self.path_mesh_cache_limit();
        if self.path_mesh_cache.len() <= limit {
            self.path_mesh_cache_prune_baseline = self.path_mesh_cache.len();
            return;
        }

        // Analytic Create uses temporary path meshes that are not represented by
        // `frame.render_geometry`. Defer eviction while any such outline is active
        // so a full rebuild cannot evict and immediately retessellate visible work.
        // Once all analytic reveals complete, normal bounded LRU pruning resumes.
        if !preserve_current_batches
            && frame.objects.iter().enumerate().any(|(object_index, _)| {
                frame.is_drawable(object_index)
                    && frame.reveal(object_index) < 1.0
                    && frame
                        .render_geometry(object_index)
                        .and_then(analytic_reveal_key)
                        .is_some()
            })
        {
            return;
        }

        let mut keep: Vec<_> = self
            .path_mesh_cache
            .iter()
            .map(|entry| entry.resident.is_some())
            .collect();
        if preserve_current_batches {
            for &index in &self.path_batch_cache_indices {
                keep[index] = true;
            }
        }
        for (object_index, object) in frame.objects.iter().enumerate() {
            if !frame.is_drawable(object_index) {
                continue;
            }
            let Some(GeometryRef::VectorPath(path)) = frame.render_geometry(object_index) else {
                continue;
            };
            if let Some(&index) = self
                .sampled_path_mesh_lookup
                .get(&sampled_morph::SampledMeshOwner::Stable(object.id))
            {
                keep[index] = true;
            }
            let stroke_transform =
                path_stroke_transform_key(object.style, frame.render_transform(object_index));
            let stroke_width_bits = object.style.stroke_width.to_bits();
            let background_stroke_width_bits =
                effective_background_stroke_width(object.style).to_bits();
            if let Some(index) = path_fill_cache_candidates(path, object.style)
                .into_iter()
                .flatten()
                .find_map(|fill_enabled| {
                    let key = path_mesh_key(
                        path,
                        stroke_transform,
                        stroke_width_bits,
                        background_stroke_width_bits,
                        object.style.stroke_join,
                        object.style.stroke_cap,
                        sketch_stroke_key(object.style),
                        fill_enabled,
                        object.style.stroke_flow.is_some(),
                    );
                    self.find_cached_path_mesh_index(path, key)
                })
            {
                keep[index] = true;
            }
        }

        let pinned_count = keep.iter().filter(|&&pinned| pinned).count();
        let stale_budget = limit.saturating_sub(pinned_count);
        let mut order: Vec<usize> = (0..self.path_mesh_cache.len())
            .filter(|&index| !keep[index])
            .collect();
        order.sort_unstable_by(|&left, &right| {
            self.path_mesh_cache[right]
                .last_used
                .cmp(&self.path_mesh_cache[left].last_used)
                .then_with(|| right.cmp(&left))
        });
        for index in order.into_iter().take(stale_budget) {
            keep[index] = true;
        }
        if keep.iter().all(|&retained| retained) {
            self.path_mesh_cache_prune_baseline = self.path_mesh_cache.len();
            return;
        }

        let packed_generation_current =
            self.packed_path_mesh_cache_generation == self.path_mesh_cache_generation;
        self.path_mesh_cache_generation = self.path_mesh_cache_generation.saturating_add(1);
        let old_cache = std::mem::take(&mut self.path_mesh_cache);
        let mut remapped_indices = vec![None; old_cache.len()];
        self.path_mesh_lookup.clear();
        self.sampled_path_mesh_lookup.clear();
        for (old_index, entry) in old_cache.into_iter().enumerate() {
            if !keep[old_index] {
                continue;
            }
            let key = path_mesh_key(
                &entry.path,
                entry.stroke_transform,
                entry.stroke_width_bits,
                entry.background_stroke_width_bits,
                entry.stroke_join,
                entry.stroke_cap,
                entry.sketch_stroke,
                entry.fill_enabled,
                entry.stroke_flow,
            );
            let new_index = self.path_mesh_cache.len();
            remapped_indices[old_index] = Some(new_index);
            if let Some(sampled) = &entry.sampled {
                self.sampled_path_mesh_lookup
                    .insert(sampled.owner, new_index);
            } else {
                self.path_mesh_lookup
                    .entry(key)
                    .or_default()
                    .push(new_index);
            }
            self.path_mesh_cache.push(entry);
        }
        // Batch descriptors always need their cache indices remapped when all
        // referenced entries survive. The packed-generation marker separately
        // controls whether packed vertex/index bytes can be reused.
        let batches_survive = self
            .path_batch_cache_indices
            .iter()
            .all(|&index| remapped_indices[index].is_some());
        if batches_survive {
            for index in &mut self.path_batch_cache_indices {
                *index = remapped_indices[*index].expect("packed mesh survived cache pruning");
            }
            if packed_generation_current {
                self.packed_path_mesh_cache_generation = self.path_mesh_cache_generation;
            }
        }
        self.path_mesh_cache_prune_baseline = self.path_mesh_cache.len();
    }

    /// Sets the target number of path meshes retained across full rebuilds.
    ///
    /// Incoming-frame meshes are pinned before stale LRU eviction, so a prepared
    /// frame may contain more meshes than this limit without forcing retessellation
    /// or invalidating its path-batch cache indices.
    pub fn set_path_mesh_cache_limit(&mut self, limit: usize) {
        self.path_mesh_cache_limit = Some(limit);
    }

    pub fn path_mesh_cache_limit(&self) -> usize {
        self.path_mesh_cache_limit
            .unwrap_or(DEFAULT_PATH_MESH_CACHE_LIMIT)
    }

    pub fn cached_path_mesh_count(&self) -> usize {
        self.path_mesh_cache.len()
    }
}

fn range_usize_u32(range: &Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

pub(crate) fn allocate_replacement_range(
    old: Range<u32>,
    required_len: usize,
    free_ranges: &mut Vec<Range<u32>>,
    arena_len: usize,
) -> Range<u32> {
    let required = u32::try_from(required_len).expect("path arena range exceeds renderer limits");
    let old_len = old.end.saturating_sub(old.start);
    if required == 0 {
        insert_free_range(free_ranges, old);
        return 0..0;
    }
    if required <= old_len {
        let used = old.start..old.start + required;
        insert_free_range(free_ranges, used.end..old.end);
        return used;
    }

    insert_free_range(free_ranges, old);
    if let Some(index) = free_ranges
        .iter()
        .position(|range| range.end.saturating_sub(range.start) >= required)
    {
        let start = free_ranges[index].start;
        let used = start..start + required;
        free_ranges[index].start += required;
        if free_ranges[index].is_empty() {
            free_ranges.remove(index);
        }
        return used;
    }

    let start = u32::try_from(arena_len).expect("path arena exceeds renderer limits");
    start..start + required
}

pub(crate) fn insert_free_range(free_ranges: &mut Vec<Range<u32>>, range: Range<u32>) {
    if range.is_empty() {
        return;
    }
    free_ranges.push(range);
    free_ranges.sort_unstable_by_key(|range| range.start);
    let mut write = 0usize;
    for read in 0..free_ranges.len() {
        if write > 0 && free_ranges[write - 1].end >= free_ranges[read].start {
            free_ranges[write - 1].end = free_ranges[write - 1].end.max(free_ranges[read].end);
        } else {
            free_ranges[write] = free_ranges[read].clone();
            write += 1;
        }
    }
    free_ranges.truncate(write);
}

pub(crate) fn tessellate_path_mesh(
    path: &VectorPath,
    style: Style,
    transform: Transform2D,
) -> Result<TessellatedPath, noon_geometry::GeometryError> {
    tessellate_path_mesh_with_fill(path, style, transform, style.fill.is_some())
}

fn tessellate_path_mesh_with_fill(
    path: &VectorPath,
    style: Style,
    transform: Transform2D,
    fill_enabled: bool,
) -> Result<TessellatedPath, noon_geometry::GeometryError> {
    validate_stroke_flow_profile(path, style)?;
    let background_stroke_width = effective_background_stroke_width(style);
    if let Some(flow) = style.stroke_flow {
        let mesh = noon_geometry::tessellate_styled_with_stroke_flow(
            path,
            style.stroke_width,
            background_stroke_width,
            style.stroke_join,
            style.stroke_cap,
            fill_enabled,
        )?;
        mesh.stroke_flow_geometry().unwrap().validate(flow)?;
        return Ok(mesh);
    }
    let transformed_path;
    let tessellation_path = if style.stroke_width_mode == StrokeWidthMode::ScreenSpace {
        transformed_path = transform_path_without_translation(path, transform);
        &transformed_path
    } else {
        path
    };
    // Correspondence is established by shared transform preparation. Stroke
    // scaling affects tessellation coordinates, never semantic point pairing.
    let sketch = style
        .sketch_stroke
        .filter(|_| path.morph_target().is_none())
        .map(|stroke| {
            let outline = noon_geometry::sketch_outline(path, stroke);
            if style.stroke_width_mode == StrokeWidthMode::ScreenSpace {
                transform_path_without_translation(&outline, transform)
            } else {
                outline
            }
        });
    noon_geometry::tessellate_with_stroke_outline(
        tessellation_path,
        sketch.as_ref().unwrap_or(tessellation_path),
        style.stroke_width,
        background_stroke_width,
        style.stroke_join,
        style.stroke_cap,
        fill_enabled,
    )
}

fn validate_stroke_flow_profile(
    path: &VectorPath,
    style: Style,
) -> Result<(), noon_geometry::GeometryError> {
    if style.stroke_flow.is_some()
        && (path.morph_target().is_some()
            || style.stroke_width_mode != StrokeWidthMode::ScaleWithObject
            || style.sketch_stroke.is_some())
    {
        return Err(noon_geometry::GeometryError::Tessellation(
            "retained stroke flow requires a static, object-scaled, unsketched path".into(),
        ));
    }
    Ok(())
}

fn effective_background_stroke_width(style: Style) -> f32 {
    if style
        .background_stroke
        .is_some_and(|color| color.alpha > 0.0)
    {
        style.background_stroke_width
    } else {
        0.0
    }
}

fn transparent_morph_fill_fallback_allowed(path: &VectorPath, style: Style) -> bool {
    path.morph_target().is_some() && style.fill.is_some_and(|color| color.alpha == 0.0)
}

fn path_fill_cache_candidates(path: &VectorPath, style: Style) -> [Option<bool>; 2] {
    let requested = style.fill.is_some();
    [
        Some(requested),
        (requested && transparent_morph_fill_fallback_allowed(path, style)).then_some(false),
    ]
}

fn path_fill_cache_matches(fill_enabled: bool, path: &VectorPath, style: Style) -> bool {
    path_fill_cache_candidates(path, style)
        .into_iter()
        .flatten()
        .any(|candidate| candidate == fill_enabled)
}

fn path_stroke_transform_key(style: Style, transform: Transform2D) -> PathStrokeTransformKey {
    if style.stroke_width_mode == StrokeWidthMode::ScreenSpace {
        PathStrokeTransformKey {
            scale_x_bits: transform.scale.x.to_bits(),
            scale_y_bits: transform.scale.y.to_bits(),
            rotation_bits: transform.rotation.to_bits(),
        }
    } else {
        PathStrokeTransformKey::default()
    }
}

fn transform_path_without_translation(path: &VectorPath, transform: Transform2D) -> VectorPath {
    path.transformed(Transform2D {
        translation: Vec2::ZERO,
        ..transform
    })
}

pub(crate) fn packed_path_transform(style: Style, transform: Transform2D) -> PackedTransform {
    if style.stroke_width_mode == StrokeWidthMode::ScreenSpace {
        PackedTransform {
            translation: [transform.translation.x, transform.translation.y],
            scale: [1.0, 1.0],
            rotation: 0.0,
            padding: 0.0,
        }
    } else {
        transform.into()
    }
}

fn sketch_stroke_key(style: Style) -> Option<[u32; 2]> {
    style
        .sketch_stroke
        .map(|stroke| [stroke.roughness().to_bits(), stroke.seed()])
}

#[allow(clippy::too_many_arguments)]
fn path_mesh_key(
    path: &VectorPath,
    stroke_transform: PathStrokeTransformKey,
    stroke_width_bits: u32,
    background_stroke_width_bits: u32,
    stroke_join: StrokeJoin,
    stroke_cap: StrokeCap,
    sketch_stroke: Option<[u32; 2]>,
    fill_enabled: bool,
    stroke_flow: bool,
) -> PathMeshKey {
    let mut hasher = DefaultHasher::new();
    hash_vector_path(path, &mut hasher);
    PathMeshKey {
        path_hash: hasher.finish(),
        stroke_transform,
        stroke_width_bits,
        background_stroke_width_bits,
        stroke_join,
        stroke_cap,
        sketch_stroke,
        fill_enabled,
        stroke_flow,
    }
}

fn hash_vector_path(path: &VectorPath, hasher: &mut impl Hasher) {
    path.commands().len().hash(hasher);
    for command in path.commands() {
        match *command {
            PathCommand::MoveTo { to } => {
                0_u8.hash(hasher);
                hash_vec2(to, hasher);
            }
            PathCommand::LineTo { to } => {
                1_u8.hash(hasher);
                hash_vec2(to, hasher);
            }
            PathCommand::QuadraticTo { control, to } => {
                2_u8.hash(hasher);
                hash_vec2(control, hasher);
                hash_vec2(to, hasher);
            }
            PathCommand::CubicTo {
                control1,
                control2,
                to,
            } => {
                3_u8.hash(hasher);
                hash_vec2(control1, hasher);
                hash_vec2(control2, hasher);
                hash_vec2(to, hasher);
            }
            PathCommand::Close => 4_u8.hash(hasher),
        }
    }
    match path.morph_target() {
        Some(target) => {
            1_u8.hash(hasher);
            hash_vector_path(target, hasher);
        }
        None => 0_u8.hash(hasher),
    }
}

fn hash_vec2(value: noon_core::Vec2, hasher: &mut impl Hasher) {
    value.x.to_bits().hash(hasher);
    value.y.to_bits().hash(hasher);
}

fn pack_style(object: &FrameObjectState) -> PackedStyle {
    let mut style: PackedStyle = object.style.into();
    style.opacity *= object.appearance.clamp(0.0, 1.0);
    style
}

fn pack_circle(object: &FrameObjectState, reveal: f32) -> CircleInstance {
    let Some(GeometryRef::Circle { radius }) = object.geometry() else {
        unreachable!("circle slot must retain circle geometry")
    };
    CircleInstance {
        transform: object.transform.into(),
        style: pack_style(object),
        radius: *radius,
        padding: [reveal.clamp(0.0, 1.0), 0.0, 0.0],
    }
}

fn pack_rectangle(object: &FrameObjectState) -> RectangleInstance {
    let Some(GeometryRef::Rectangle { size }) = object.geometry() else {
        unreachable!("rectangle slot must retain rectangle geometry")
    };
    RectangleInstance {
        transform: object.transform.into(),
        style: pack_style(object),
        size: [size.x, size.y],
        padding: [0.0; 2],
    }
}

fn pack_line(object: &FrameObjectState, reveal: f32) -> LineInstance {
    let Some(GeometryRef::Line { start, end }) = object.geometry() else {
        unreachable!("line slot must retain line geometry")
    };
    let mut transform: PackedTransform = object.transform.into();
    transform.padding = reveal.clamp(0.0, 1.0);
    let mut style = pack_style(object);
    // Cap mode is line geometry, not a global style-packing concern. Keeping
    // these bits off circles/rectangles/paths preserves their exact packed bytes
    // and prevents line-cap semantics from perturbing unrelated raster paths.
    style.stroke_enabled |= match object.style.stroke_cap {
        StrokeCap::Auto | StrokeCap::Butt => 1 << 2,
        StrokeCap::Round => 0,
        StrokeCap::Square => 2 << 2,
    };
    LineInstance {
        transform,
        style,
        start: [start.x, start.y],
        end: [end.x, end.y],
    }
}

fn should_create_path_reveal_head(object: &FrameObjectState, reveal: f32) -> bool {
    // Sketch meshes play either direction without reallocating the rounded pen head.
    (reveal < 1.0 || object.style.sketch_stroke.is_some())
        && (object.style.stroke_flow.is_none() || object.style.stroke.is_none())
        && object.style.stroke_cap == StrokeCap::Round
        && object.style.stroke_width > 0.0
        && (object.style.stroke.is_some() || object.style.fill.is_some())
}

fn pack_path_reveal_head(
    object: &FrameObjectState,
    render_transform: Transform2D,
    mesh: &TessellatedPath,
    reveal: f32,
    morph: f32,
) -> LineInstance {
    let reveal = reveal.clamp(0.0, 1.0);
    let point = mesh
        .reveal_head_position_at_morph(reveal, morph)
        .unwrap_or(Vec2::ZERO);
    let mut transform = packed_path_transform(object.style, render_transform);
    transform.padding = 1.0;
    let mut style = pack_style(object);
    style.fill = [0.0; 4];
    style.fill_enabled = 0;
    if let Some(color) = object.style.stroke.or(object.style.fill) {
        style.stroke = [color.red, color.green, color.blue, color.alpha];
        style.stroke_enabled = (style.stroke_enabled & 2) | 1;
    } else {
        style.stroke = [0.0; 4];
        style.stroke_enabled = 0;
    }
    let active = reveal > 0.0 && reveal < 1.0 && should_create_path_reveal_head(object, reveal);
    style.opacity *= f32::from(active);
    if object.style.stroke.is_none() {
        style.opacity *= 1.0 - smoothstep(0.75, 1.0, reveal);
    }
    LineInstance {
        transform,
        style,
        start: [point.x, point.y],
        end: [point.x, point.y],
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    if edge1 <= edge0 {
        return f32::from(value >= edge1);
    }
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn pack_path(
    object: &FrameObjectState,
    render_transform: Transform2D,
    reveal: f32,
    morph: f32,
) -> PathInstance {
    PathInstance {
        transform: packed_path_transform(object.style, render_transform),
        style: pack_style(object),
        path_params: [reveal.clamp(0.0, 1.0), morph.clamp(0.0, 1.0)],
        stroke_flow: pack_stroke_flow(object.style),
        background_stroke: object
            .style
            .background_stroke
            .filter(|_| effective_background_stroke_width(object.style) > 0.0)
            .map(|color| [color.red, color.green, color.blue, color.alpha])
            .unwrap_or_default(),
    }
}

/// Preserve physical phase for per-contour GPU fitting. Preparing a dirty
/// instance never edits its geometry or evaluates a second clock.
fn pack_stroke_flow(style: Style) -> [f32; 4] {
    if style.stroke_width_mode != StrokeWidthMode::ScaleWithObject || style.sketch_stroke.is_some()
    {
        return [0.0; 4];
    }
    let Some(flow) = style.stroke_flow.filter(|flow| flow.is_valid()) else {
        return [0.0; 4];
    };
    [
        flow.dash(),
        flow.period(),
        flow.phase(),
        if flow.is_dotted() {
            style.stroke_width * 0.5
        } else {
            0.0
        },
    ]
}

const POLYGON_COVERAGE_FLAG: u32 = 1 << 25;
const POLYGON_QUAD_FLAG: u32 = 1 << 26;
const POLYGON_CORNER_SHIFT: u32 = 27;
const POLYGON_TIGHT_FLAG: u32 = 1 << 29;
const STROKE_FLOW_FLAG: u32 = 1 << 30;
/// Eligibility only examines bounded planner output so morph preparation stays
/// local even when an authored contour contains many segments.
const MAX_CONVEX_MORPH_VERTICES: usize = 129;
/// Dimensionless angular tolerance for f32 planner subdivision roundoff; it is
/// relative to adjacent edge lengths and therefore preserves geometry scale.
const MORPH_COLLINEAR_ANGLE_TOLERANCE: f64 = 1.0e-5;
#[cfg(test)]
const PATH_PROGRESS_MASK: u32 = (PATH_PROGRESS_MAX << 1) | 1;
const TRIANGLE_QUAD: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
const TRIANGLE_QUAD_INDICES: [u32; 6] = [0, 1, 2, 0, 2, 3];

pub(crate) fn pack_path_surface(surface: PathSurface, progress: f32) -> u32 {
    let progress = (progress.clamp(0.0, 1.0) * PATH_PROGRESS_MAX as f32).round() as u32;
    (progress << 1)
        | match surface {
            PathSurface::Fill => 0,
            PathSurface::Stroke => 1,
            PathSurface::BackgroundStroke => 1 | PATH_BACKGROUND_STROKE_FLAG,
        }
}

// Cache source/target tessellation boxes, including stroke triangles. Blending
// their extents conservatively bounds the GPU's current interpolated vertices.
fn tessellated_path_bounds(mesh: &TessellatedPath) -> Option<[noon_core::Rect; 2]> {
    if mesh.vertices.is_empty() {
        return None;
    }
    let mut min = [Vec2::new(f32::INFINITY, f32::INFINITY); 2];
    let mut max = [Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY); 2];
    for vertex in &mesh.vertices {
        for (index, point) in [vertex.position, vertex.target_position]
            .into_iter()
            .enumerate()
        {
            if !point.x.is_finite() || !point.y.is_finite() {
                return None;
            }
            min[index].x = min[index].x.min(point.x);
            min[index].y = min[index].y.min(point.y);
            max[index].x = max[index].x.max(point.x);
            max[index].y = max[index].y.max(point.y);
        }
    }
    if let Some(flow) = mesh.stroke_flow_geometry() {
        let radius = Vec2::new(flow.stroke_width * 0.5, flow.stroke_width * 0.5);
        for segment in &flow.segments {
            for point in [segment.start, segment.end] {
                for index in 0..2 {
                    min[index].x = min[index].x.min((point - radius).x);
                    min[index].y = min[index].y.min((point - radius).y);
                    max[index].x = max[index].x.max((point + radius).x);
                    max[index].y = max[index].y.max((point + radius).y);
                }
            }
        }
    }
    Some([
        noon_core::Rect::new(min[0], max[0]),
        noon_core::Rect::new(min[1], max[1]),
    ])
}

pub(crate) fn packed_path_vertex_count(mesh: &TessellatedPath) -> usize {
    if let Some((vertices, _)) = stroke_flow::counts(mesh) {
        vertices
    } else if single_filled_convex_polygon(mesh).is_some() {
        4
    } else if let Some((vertices, _)) = stroke_coverage::pack(mesh) {
        vertices.len()
    } else {
        mesh.vertices.len()
    }
}

pub(crate) fn packed_path_index_count(mesh: &TessellatedPath) -> usize {
    if let Some((_, indices)) = stroke_flow::counts(mesh) {
        indices
    } else if single_filled_convex_polygon(mesh).is_some() {
        6
    } else if let Some((_, indices)) = stroke_coverage::pack(mesh) {
        indices.len()
    } else {
        mesh.indices.len()
    }
}

pub(crate) fn pack_path_mesh(mesh: &TessellatedPath) -> (Vec<PathVertex>, Vec<u32>) {
    if let Some(packed) = stroke_flow::pack(mesh) {
        return packed;
    }
    if let Some(polygon) = single_filled_convex_polygon(mesh) {
        return (
            TRIANGLE_QUAD
                .iter()
                .enumerate()
                .map(|(corner, _)| PathVertex {
                    position: polygon[0][0],
                    target_position: polygon[0][1],
                    surface: pack_path_surface(PathSurface::Fill, 1.0)
                        | POLYGON_COVERAGE_FLAG
                        | if polygon[3] != polygon[2] {
                            POLYGON_QUAD_FLAG
                        } else {
                            0
                        }
                        | (u32::try_from(corner).expect("quad corner") << POLYGON_CORNER_SHIFT),
                    distance_bits: 0,
                    polygon: [polygon[1], polygon[2], polygon[3]],
                })
                .collect(),
            TRIANGLE_QUAD_INDICES.to_vec(),
        );
    }
    if let Some(packed) = stroke_coverage::pack(mesh) {
        return packed;
    }
    (
        mesh.vertices
            .iter()
            .map(|vertex| PathVertex {
                position: [vertex.position.x, vertex.position.y],
                target_position: [vertex.target_position.x, vertex.target_position.y],
                surface: pack_path_surface(vertex.surface, vertex.path_progress),
                distance_bits: if mesh.morphing {
                    (-1.0_f32).to_bits()
                } else {
                    vertex.path_distance.to_bits()
                },
                polygon: [[[0.0; 2]; 2]; 3],
            })
            .collect(),
        mesh.indices.clone(),
    )
}

pub(crate) fn path_coverage(mesh: &TessellatedPath) -> PathCoverage {
    if mesh.stroke_flow_geometry().is_some() {
        PathCoverage::PolygonalStroke
    } else if single_filled_convex_polygon(mesh).is_some() {
        PathCoverage::ConvexFill
    } else if stroke_coverage::eligible(mesh) {
        PathCoverage::PolygonalStroke
    } else {
        PathCoverage::Tessellated
    }
}

pub(crate) fn single_filled_convex_polygon(mesh: &TessellatedPath) -> Option<[[[f32; 2]; 2]; 4]> {
    let vertex_count = mesh.vertices.len();
    // Ordinary paths are never scanned beyond the small direct meshes. Morph
    // planning may linearly subdivide a straight contour, so only that bounded
    // case needs boundary recovery below.
    if (!mesh.morphing && vertex_count > 4)
        || (mesh.morphing && vertex_count > MAX_CONVEX_MORPH_VERTICES)
        || mesh.indices.len() < 3
        || !mesh.indices.len().is_multiple_of(3)
        || mesh
            .indices
            .iter()
            .any(|&index| index as usize >= vertex_count)
        || mesh.vertices.iter().any(|vertex| {
            vertex.surface != PathSurface::Fill
                || !vertex.position.x.is_finite()
                || !vertex.position.y.is_finite()
                || !vertex.target_position.x.is_finite()
                || !vertex.target_position.y.is_finite()
        })
    {
        return None;
    }

    let mut edges = BTreeMap::<(usize, usize), u8>::new();
    for triangle in mesh.indices.as_chunks::<3>().0 {
        for [left, right] in [
            [triangle[0], triangle[1]],
            [triangle[1], triangle[2]],
            [triangle[2], triangle[0]],
        ] {
            let edge = (left.min(right) as usize, left.max(right) as usize);
            let count = edges.entry(edge).or_default();
            *count = count.saturating_add(1);
        }
    }
    let mut adjacency = vec![[usize::MAX; 2]; vertex_count];
    for ((left, right), count) in edges {
        if count != 1 {
            continue;
        }
        let left_slot = adjacency[left]
            .iter()
            .position(|&value| value == usize::MAX)?;
        let right_slot = adjacency[right]
            .iter()
            .position(|&value| value == usize::MAX)?;
        adjacency[left][left_slot] = right;
        adjacency[right][right_slot] = left;
    }
    let start = adjacency
        .iter()
        .position(|neighbors| !neighbors.contains(&usize::MAX))?;
    let mut order = vec![start, adjacency[start][0]];
    while order.len() <= vertex_count {
        let previous = order[order.len() - 2];
        let current = *order.last()?;
        let next = adjacency[current]
            .into_iter()
            .find(|&candidate| candidate != previous)?;
        if next == start {
            break;
        }
        order.push(next);
    }
    if order.len() > vertex_count
        || !adjacency[*order.last()?].contains(&start)
        || adjacency
            .iter()
            .enumerate()
            .any(|(index, neighbors)| !neighbors.contains(&usize::MAX) && !order.contains(&index))
    {
        return None;
    }
    let mut boundary = order
        .into_iter()
        .map(|index| {
            let vertex = mesh.vertices[index];
            [
                [vertex.position.x, vertex.position.y],
                [vertex.target_position.x, vertex.target_position.y],
            ]
        })
        .collect::<Vec<_>>();
    while mesh.morphing && boundary.len() > 3 {
        let Some(index) = (0..boundary.len()).find(|&index| {
            collinear_morph_vertex(
                boundary[(index + boundary.len() - 1) % boundary.len()],
                boundary[index],
                boundary[(index + 1) % boundary.len()],
            )
        }) else {
            break;
        };
        boundary.remove(index);
    }
    if !(3..=4).contains(&boundary.len()) {
        return None;
    }
    let mut polygon = [[[0.0; 2]; 2]; 4];
    for (output, point) in polygon.iter_mut().zip(boundary.iter()) {
        *output = *point;
    }
    if boundary.len() == 3 {
        polygon[3] = polygon[2];
    }
    convex_polygon(&polygon[..boundary.len()]).then_some(polygon)
}

fn collinear_morph_vertex(a: [[f32; 2]; 2], b: [[f32; 2]; 2], c: [[f32; 2]; 2]) -> bool {
    [0.0_f64, 0.5, 1.0].into_iter().all(|time| {
        let point = |pair: [[f32; 2]; 2]| {
            [
                f64::from(pair[0][0]) + (f64::from(pair[1][0]) - f64::from(pair[0][0])) * time,
                f64::from(pair[0][1]) + (f64::from(pair[1][1]) - f64::from(pair[0][1])) * time,
            ]
        };
        let a = point(a);
        let b = point(b);
        let c = point(c);
        let ab = [b[0] - a[0], b[1] - a[1]];
        let bc = [c[0] - b[0], c[1] - b[1]];
        let ab_length = (ab[0] * ab[0] + ab[1] * ab[1]).sqrt();
        let bc_length = (bc[0] * bc[0] + bc[1] * bc[1]).sqrt();
        ab_length.is_finite()
            && bc_length.is_finite()
            && ab_length > f64::EPSILON
            && bc_length > f64::EPSILON
            && (ab[0] * bc[1] - ab[1] * bc[0]).abs()
                <= MORPH_COLLINEAR_ANGLE_TOLERANCE * ab_length * bc_length
            && ab[0] * bc[0] + ab[1] * bc[1] >= 0.0
    })
}

fn convex_polygon(points: &[[[f32; 2]; 2]]) -> bool {
    let mut winding = 0.0_f64;
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        let c = points[(index + 2) % points.len()];
        // Each turn is quadratic over the linear morph. Check its endpoints and
        // its interior extremum, if present, so an apparently convex pair of
        // endpoints cannot fold or reverse between frames.
        let cross = |time: f64| {
            let point = |pair: [[f32; 2]; 2]| {
                [
                    f64::from(pair[0][0]) + (f64::from(pair[1][0]) - f64::from(pair[0][0])) * time,
                    f64::from(pair[0][1]) + (f64::from(pair[1][1]) - f64::from(pair[0][1])) * time,
                ]
            };
            let a = point(a);
            let b = point(b);
            let c = point(c);
            (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
        };
        let at_zero = cross(0.0);
        let at_half = cross(0.5);
        let at_one = cross(1.0);
        let quadratic = 2.0_f64 * (at_one + at_zero - 2.0 * at_half);
        let linear = at_one - at_zero - quadratic;
        let mut checks = [0.0_f64, 1.0, f64::NAN];
        if quadratic.abs() > f64::EPSILON {
            let extremum = -linear / (2.0 * quadratic);
            if extremum > 0.0 && extremum < 1.0 {
                checks[2] = extremum;
            }
        }
        for time in checks.into_iter().filter(|time| time.is_finite()) {
            let turn = cross(time);
            if !turn.is_finite()
                || turn.abs() <= f64::EPSILON
                || (winding != 0.0 && turn.signum() != winding.signum())
            {
                return false;
            }
            winding = turn;
        }
    }
    true
}

#[cfg(test)]
fn unpack_path_progress(surface: u32) -> f32 {
    ((surface & PATH_PROGRESS_MASK) >> 1) as f32 / PATH_PROGRESS_MAX as f32
}

fn push_dirty_range(ranges: &mut Vec<Range<usize>>, index: usize) {
    if let Some(last) = ranges.last_mut() {
        if last.end == index {
            last.end += 1;
            return;
        }
    }
    ranges.push(index..index + 1);
}

fn normalize_dirty_ranges(ranges: &mut Vec<Range<usize>>) {
    if ranges.len() < 2 {
        return;
    }
    ranges.sort_unstable_by_key(|range| range.start);
    let mut write = 0;
    for read in 1..ranges.len() {
        if ranges[read].start <= ranges[write].end {
            ranges[write].end = ranges[write].end.max(ranges[read].end);
        } else {
            write += 1;
            ranges[write] = ranges[read].clone();
        }
    }
    ranges.truncate(write + 1);
}

fn dirty_len(ranges: &[Range<usize>]) -> usize {
    ranges.iter().map(Range::len).sum()
}

fn pack_optional_color(color: Option<Color>) -> ([f32; 4], u32) {
    match color {
        Some(color) => ([color.red, color.green, color.blue, color.alpha], 1),
        None => ([0.0; 4], 0),
    }
}

#[cfg(test)]
mod tests {
    mod path_residency;

    use noon_core::{Color, GeometryId, Vec2, VectorPath};
    use noon_runtime::FrameObjectState;

    use super::*;

    fn object(id: u64, geometry: GeometryRef) -> FrameObjectState {
        FrameObjectState {
            fill_paint: None,
            draw_enabled: true,
            effects: None,
            spatial: None,
            z_index: 0.0,
            id: ObjectId::new(id),
            content: noon_core::ObjectContentRef::Geometry(geometry),
            text_bounds: None,
            transform: Transform2D::IDENTITY,
            style: Style::default(),
            appearance: 1.0,
        }
    }

    fn frame(objects: Vec<FrameObjectState>) -> FrameState {
        let presences = vec![true; objects.len()];
        let reveals = vec![1.0; objects.len()];
        let morphs = vec![0.0; objects.len()];
        let render_geometries = vec![None; objects.len()];
        FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 1.25,
            objects,
            presences,
            reveals,
            morphs,
            render_transforms: vec![None; render_geometries.len()],
            render_geometries,
        }
    }

    #[test]
    fn raw_preparation_rejects_authored_emission_before_mutating_cached_geometry() {
        let mut state = frame(vec![object(1, GeometryRef::circle(0.5))]);
        let mut preparer = FramePreparer::new();
        let original = preparer.prepare(&state).unwrap().circles[0];
        state.objects[0].style.emission = noon_core::Emission::new(7.0).unwrap();
        let changes = FrameChanges::objects(vec![0]);
        assert!(matches!(
            preparer.prepare(&state),
            Err(ColorProfileError::UnsupportedEmission(_))
        ));
        assert!(matches!(
            preparer.prepare_incremental(&state, &changes),
            Err(ColorProfileError::UnsupportedEmission(_))
        ));
        assert!(matches!(
            preparer.prepare_incremental_visible(&state, &changes, &[0]),
            Err(VisibleRenderError::ColorProfile(
                ColorProfileError::UnsupportedEmission(_)
            ))
        ));
        state.objects[0].style.emission = noon_core::Emission::NONE;
        let clean = preparer
            .prepare_incremental(&state, &FrameChanges::default())
            .unwrap();
        assert_eq!(clean.circles[0], original);
        assert_eq!(clean.stats.instances_repacked, 0);
        assert_eq!(clean.stats.full_rebuilds, 0);
    }

    #[test]
    fn background_path_surface_uses_a_separate_flag_without_changing_reveal_bits() {
        let foreground = pack_path_surface(PathSurface::Stroke, 0.375);
        let background = pack_path_surface(PathSurface::BackgroundStroke, 0.375);

        assert_eq!(background & !PATH_BACKGROUND_STROKE_FLAG, foreground);
        assert_ne!(background & PATH_BACKGROUND_STROKE_FLAG, 0);
        assert_eq!(
            background & PATH_PROGRESS_MASK,
            foreground & PATH_PROGRESS_MASK
        );
    }

    #[test]
    fn filled_morph_reuses_geometry_after_cold_prepare() {
        let source = curved_path();
        let target = VectorPath::new()
            .move_to(Vec2::new(0.0, 1.3))
            .line_to(Vec2::new(0.38, 0.42))
            .line_to(Vec2::new(1.2, 0.4))
            .line_to(Vec2::new(0.5, -0.18))
            .line_to(Vec2::new(0.74, -1.05))
            .line_to(Vec2::new(0.0, -0.52))
            .line_to(Vec2::new(-0.74, -1.05))
            .line_to(Vec2::new(-0.5, -0.18))
            .line_to(Vec2::new(-1.2, 0.4))
            .line_to(Vec2::new(-0.38, 0.42))
            .close();
        let geometry = GeometryRef::path(source.with_morph_target(target));
        let mut path = object(7, geometry.clone());
        path.style.fill = Some(Color::WHITE);
        path.style.stroke = Some(Color::BLACK);
        path.style.stroke_width = 0.08;
        let mut initial = frame(vec![path.clone()]);
        initial.render_geometries[0] = Some(geometry.clone().into());
        let mut preparer = FramePreparer::new();

        let cold = preparer.prepare(&initial).unwrap();
        assert_eq!(cold.stats.geometry_cache_misses, 1);
        assert!(cold
            .path_vertices
            .iter()
            .any(|vertex| vertex.surface & 1 == 0));
        let vertices = cold.path_vertices.to_vec();
        let indices = cold.path_indices.to_vec();

        let mut advanced = initial.clone();
        advanced.morphs[0] = 0.5;
        let changes = FrameChanges::objects(vec![0]);
        let steady = preparer.prepare_incremental(&advanced, &changes).unwrap();
        assert_eq!(steady.stats.geometry_cache_misses, 0);
        assert!(!steady.path_geometry_dirty);
        assert_eq!(steady.path_vertices, vertices);
        assert_eq!(steady.path_indices, indices);
        assert_eq!(steady.path_dirty_ranges.len(), 1);
        assert_eq!(steady.path_dirty_ranges[0].start, 0);
        assert_eq!(steady.path_dirty_ranges[0].end, 1);
    }

    #[test]
    fn filled_half_turn_morph_prepares_its_initial_frame() {
        let source = VectorPath::new()
            .move_to(Vec2::new(-1.0, -1.0))
            .line_to(Vec2::new(1.0, -1.0))
            .line_to(Vec2::new(1.0, 1.0))
            .line_to(Vec2::new(-1.0, 1.0))
            .close();
        // Preserve point correspondence for a π turn: it collapses at the
        // midpoint but has valid filled endpoints and never reverses winding.
        let target = VectorPath::new()
            .move_to(Vec2::new(1.0, 1.0))
            .line_to(Vec2::new(-1.0, 1.0))
            .line_to(Vec2::new(-1.0, -1.0))
            .line_to(Vec2::new(1.0, -1.0))
            .close();
        let geometry = GeometryRef::path(source.with_morph_target(target));
        let mut path = object(8, geometry.clone());
        path.style.fill = Some(Color::BLUE);
        path.style.stroke = Some(Color::BLACK);
        path.style.stroke_width = 0.08;
        let mut initial = frame(vec![path]);
        initial.render_geometries[0] = Some(geometry.into());
        initial.render_transforms[0] = Some(Transform2D::IDENTITY);

        let mut preparer = FramePreparer::new();
        let prepared = preparer.prepare(&initial).unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 1);
        assert!(prepared
            .path_vertices
            .iter()
            .any(|vertex| vertex.surface & 1 == 0));
    }

    #[test]
    fn transparent_open_morph_falls_back_to_stroke_only_mesh() {
        let source = VectorPath::new().move_to(Vec2::new(-1.0, 0.0)).cubic_to(
            Vec2::new(-0.5, 1.0),
            Vec2::new(0.5, 1.0),
            Vec2::new(1.0, 0.0),
        );
        let target = VectorPath::new().move_to(Vec2::new(-1.25, 0.25)).cubic_to(
            Vec2::new(-0.25, 1.25),
            Vec2::new(0.75, 0.75),
            Vec2::new(1.25, -0.25),
        );
        let geometry = GeometryRef::path(source.with_morph_target(target));
        let mut path = object(91, geometry);
        path.style.fill = Some(Color {
            alpha: 0.0,
            ..Color::WHITE
        });
        path.style.stroke = Some(Color::WHITE);
        path.style.stroke_width = 0.08;
        let initial = frame(vec![path]);
        let mut preparer = FramePreparer::new();

        let vertices = {
            let cold = preparer.prepare(&initial).unwrap();
            assert_eq!(cold.stats.unsupported_count, 0);
            assert_eq!(cold.stats.geometry_cache_misses, 1);
            assert!(!cold.path_vertices.is_empty());
            assert!(cold
                .path_vertices
                .iter()
                .all(|vertex| vertex.surface & 1 == 1));
            cold.path_vertices.to_vec()
        };

        let mut advanced = initial.clone();
        advanced.morphs[0] = 0.5;
        let steady = preparer
            .prepare_incremental(&advanced, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(steady.stats.unsupported_count, 0);
        assert_eq!(steady.stats.geometry_cache_misses, 0);
        assert!(!steady.path_geometry_dirty);
        assert_eq!(steady.path_vertices, vertices);

        let mut visible = initial;
        visible.objects[0].style.fill = Some(Color::WHITE);
        let mut visible_preparer = FramePreparer::new();
        let filled = visible_preparer.prepare(&visible).unwrap();
        assert_eq!(filled.stats.unsupported_count, 0);
        assert!(filled
            .path_vertices
            .iter()
            .any(|vertex| vertex.surface & 1 == 0));
        visible.morphs[0] = 0.5;
        let middle = visible_preparer
            .prepare_incremental(&visible, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(middle.stats.unsupported_count, 0);
        assert!(middle.stats.path_vertices_repacked > 0);
    }

    #[test]
    fn fill_presence_is_part_of_path_mesh_cache_identity() {
        let geometry = GeometryRef::path(curved_path());
        let mut path = object(17, geometry);
        path.style.fill = None;
        path.style.stroke = Some(Color::WHITE);
        path.style.stroke_width = 0.08;
        let initial = frame(vec![path]);
        let mut preparer = FramePreparer::new();

        let cold = preparer.prepare(&initial).unwrap();
        assert_eq!(cold.stats.geometry_cache_misses, 1);
        assert_eq!(preparer.cached_path_mesh_count(), 1);

        let mut filled = initial.clone();
        filled.objects[0].style.fill = Some(Color::WHITE);
        let changes = FrameChanges::objects(vec![0]);
        let rebuilt = preparer.prepare_incremental(&filled, &changes).unwrap();
        assert_eq!(rebuilt.stats.geometry_cache_misses, 1);
        assert!(rebuilt.path_geometry_dirty);
        assert!(rebuilt
            .path_vertices
            .iter()
            .any(|vertex| vertex.surface & 1 == 0));
        assert_eq!(preparer.cached_path_mesh_count(), 2);
    }

    #[test]
    fn full_rebuild_reuses_unchanged_packed_path_geometry() {
        let geometry = GeometryRef::path(curved_path());
        let mut path = object(23, geometry);
        path.style.fill = Some(Color::WHITE);
        path.style.stroke = Some(Color::BLACK);
        path.style.stroke_width = 0.08;
        let initial = frame(vec![path]);
        let mut preparer = FramePreparer::new();

        let (vertices, indices) = {
            let cold = preparer.prepare(&initial).unwrap();
            assert!(cold.stats.path_vertices_repacked > 0);
            assert!(cold.stats.path_indices_repacked > 0);
            (cold.path_vertices.to_vec(), cold.path_indices.to_vec())
        };
        let rebuilt = preparer.prepare(&initial).unwrap();
        assert_eq!(rebuilt.stats.geometry_cache_misses, 0);
        assert_eq!(rebuilt.stats.path_vertices_repacked, 0);
        assert_eq!(rebuilt.stats.path_indices_repacked, 0);
        assert!(!rebuilt.path_geometry_dirty);
        assert_eq!(rebuilt.path_vertices, vertices);
        assert_eq!(rebuilt.path_indices, indices);
    }

    fn filled_triangle_mesh(points: [[f32; 2]; 3]) -> TessellatedPath {
        noon_geometry::tessellate(
            &VectorPath::new()
                .move_to(Vec2::new(points[0][0], points[0][1]))
                .line_to(Vec2::new(points[1][0], points[1][1]))
                .line_to(Vec2::new(points[2][0], points[2][1]))
                .close(),
            0.0,
        )
        .unwrap()
    }

    fn filled_quad_mesh(points: [[f32; 2]; 4]) -> TessellatedPath {
        noon_geometry::tessellate(
            &VectorPath::new()
                .move_to(Vec2::new(points[0][0], points[0][1]))
                .line_to(Vec2::new(points[1][0], points[1][1]))
                .line_to(Vec2::new(points[2][0], points[2][1]))
                .line_to(Vec2::new(points[3][0], points[3][1]))
                .close(),
            0.0,
        )
        .unwrap()
    }

    fn polygon_pixel_coverage(points: &[[f32; 2]], pixel_minimum: [f32; 2]) -> f32 {
        fn clip(
            polygon: Vec<[f32; 2]>,
            axis: usize,
            boundary: f32,
            keep_greater: bool,
        ) -> Vec<[f32; 2]> {
            if polygon.is_empty() {
                return polygon;
            }
            let mut clipped = Vec::with_capacity(8);
            for index in 0..polygon.len() {
                let point = polygon[index];
                let next = polygon[(index + 1) % polygon.len()];
                let point_inside = if keep_greater {
                    point[axis] >= boundary
                } else {
                    point[axis] <= boundary
                };
                let next_inside = if keep_greater {
                    next[axis] >= boundary
                } else {
                    next[axis] <= boundary
                };
                if point_inside {
                    clipped.push(point);
                }
                if point_inside != next_inside {
                    let t = (boundary - point[axis]) / (next[axis] - point[axis]);
                    clipped.push([
                        point[0] + (next[0] - point[0]) * t,
                        point[1] + (next[1] - point[1]) * t,
                    ]);
                }
            }
            clipped
        }

        let polygon = points
            .iter()
            .map(|point| [point[0] - pixel_minimum[0], point[1] - pixel_minimum[1]])
            .collect::<Vec<_>>();
        let polygon = clip(
            clip(
                clip(clip(polygon, 0, 0.0, true), 0, 1.0, false),
                1,
                0.0,
                true,
            ),
            1,
            1.0,
            false,
        );
        if polygon.len() < 3 {
            return 0.0;
        }
        let twice_area: f32 = polygon
            .iter()
            .enumerate()
            .map(|(index, point)| {
                let next = polygon[(index + 1) % polygon.len()];
                point[0] * next[1] - point[1] * next[0]
            })
            .sum();
        (twice_area.abs() * 0.5).clamp(0.0, 1.0)
    }

    fn conservative_convex_pixel_classification(
        points: &[[f32; 2]],
        pixel_minimum: [f32; 2],
    ) -> Option<f32> {
        const EPSILON: f32 = 1.907_348_6e-6;
        let points = points
            .iter()
            .map(|point| [point[0] - pixel_minimum[0], point[1] - pixel_minimum[1]])
            .collect::<Vec<_>>();
        let mut twice_area = 0.0_f32;
        let mut area_scale = 0.0_f32;
        for (index, point) in points.iter().enumerate() {
            let next = points[(index + 1) % points.len()];
            let positive = point[0] * next[1];
            let negative = point[1] * next[0];
            twice_area += positive - negative;
            area_scale += positive.abs() + negative.abs();
        }
        let area_guard = EPSILON * area_scale.max(1.0e-12);
        if !twice_area.is_finite() || !area_scale.is_finite() || twice_area.abs() <= area_guard {
            return None;
        }
        let winding = twice_area.signum();
        let mut inside = true;
        for (index, point) in points.iter().enumerate() {
            let next = points[(index + 1) % points.len()];
            let edge = [next[0] - point[0], next[1] - point[1]];
            let delta = [0.5 - point[0], 0.5 - point[1]];
            let positive = edge[0] * delta[1];
            let negative = edge[1] * delta[0];
            let signed = winding * (positive - negative);
            let support = 0.5 * (edge[0].abs() + edge[1].abs());
            let guard = EPSILON * (positive.abs() + negative.abs() + support).max(1.0e-12);
            if !signed.is_finite() || !support.is_finite() || !guard.is_finite() {
                return None;
            }
            if signed < -support - guard {
                return Some(0.0);
            }
            if signed <= support + guard {
                inside = false;
            }
        }
        inside.then_some(1.0)
    }

    fn polygon_pixel_coverage_f64(points: &[[f32; 2]], pixel: [f32; 2]) -> f64 {
        fn clip(input: Vec<[f64; 2]>, axis: usize, bound: f64, greater: bool) -> Vec<[f64; 2]> {
            let mut output = Vec::new();
            for index in 0..input.len() {
                let p = input[index];
                let q = input[(index + 1) % input.len()];
                let pin = if greater {
                    p[axis] >= bound
                } else {
                    p[axis] <= bound
                };
                let qin = if greater {
                    q[axis] >= bound
                } else {
                    q[axis] <= bound
                };
                if pin {
                    output.push(p);
                }
                if pin != qin {
                    let t = (bound - p[axis]) / (q[axis] - p[axis]);
                    output.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
                }
            }
            output
        }
        let mut polygon = points
            .iter()
            .map(|p| [f64::from(p[0] - pixel[0]), f64::from(p[1] - pixel[1])])
            .collect();
        for (axis, bound, greater) in [
            (0, 0.0, true),
            (0, 1.0, false),
            (1, 0.0, true),
            (1, 1.0, false),
        ] {
            polygon = clip(polygon, axis, bound, greater);
        }
        if polygon.len() < 3 {
            return 0.0;
        }
        polygon
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let q = polygon[(i + 1) % polygon.len()];
                p[0] * q[1] - p[1] * q[0]
            })
            .sum::<f64>()
            .abs()
            .mul_add(0.5, 0.0)
            .clamp(0.0, 1.0)
    }

    #[test]
    fn exact_polygon_packing_accepts_both_windings_and_rejects_degenerate_inputs() {
        let positive = filled_triangle_mesh([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
        let negative = filled_triangle_mesh([[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]]);
        for mesh in [&positive, &negative] {
            let (vertices, indices) = pack_path_mesh(mesh);
            assert_eq!(vertices.len(), 4);
            assert_eq!(indices.as_slice(), TRIANGLE_QUAD_INDICES);
            assert!(vertices
                .iter()
                .all(|vertex| vertex.surface & POLYGON_COVERAGE_FLAG != 0));
            let polygon = single_filled_convex_polygon(mesh).expect("filled triangle");
            let payload = [
                vertices[0].position,
                vertices[0].polygon[0][0],
                vertices[0].polygon[1][0],
            ];
            assert!(payload
                .iter()
                .all(|point| polygon.iter().any(|pair| pair[0] == *point)));
        }

        let degenerate = filled_triangle_mesh([[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]);
        assert!(single_filled_convex_polygon(&degenerate).is_none());
        let mut stroked = positive.clone();
        stroked.vertices[0].surface = PathSurface::Stroke;
        assert!(single_filled_convex_polygon(&stroked).is_none());
        let (fallback_vertices, fallback_indices) = pack_path_mesh(&stroked);
        assert_eq!(fallback_vertices.len(), stroked.vertices.len());
        assert_eq!(fallback_indices, stroked.indices);
        assert!(fallback_vertices
            .iter()
            .all(|vertex| vertex.surface & POLYGON_COVERAGE_FLAG == 0));
        let mut non_finite = negative;
        non_finite.vertices[0].position.x = f32::NAN;
        assert!(single_filled_convex_polygon(&non_finite).is_none());
    }

    #[test]
    fn exact_polygon_packing_covers_convex_morphing_kites_without_triangle_seams() {
        let source = [[-1.0, 0.0], [0.0, -1.0], [1.0, 0.0], [0.0, 1.0]];
        let target = [[-1.2, -0.1], [0.1, -0.8], [1.1, 0.2], [-0.1, 1.2]];
        let path = VectorPath::new()
            .move_to(Vec2::new(source[0][0], source[0][1]))
            .line_to(Vec2::new(source[1][0], source[1][1]))
            .line_to(Vec2::new(source[2][0], source[2][1]))
            .line_to(Vec2::new(source[3][0], source[3][1]))
            .close()
            .with_morph_target(
                VectorPath::new()
                    .move_to(Vec2::new(target[0][0], target[0][1]))
                    .line_to(Vec2::new(target[1][0], target[1][1]))
                    .line_to(Vec2::new(target[2][0], target[2][1]))
                    .line_to(Vec2::new(target[3][0], target[3][1]))
                    .close(),
            );
        let mesh = tessellate_path_mesh(
            &path,
            Style {
                fill: Some(Color::WHITE),
                stroke: None,
                stroke_width: 0.0,
                ..Style::default()
            },
            Transform2D::IDENTITY,
        )
        .expect("stable filled morph");
        let (vertices, indices) = pack_path_mesh(&mesh);
        assert_eq!(vertices.len(), 4, "mesh: {mesh:#?}");
        assert_eq!(indices.as_slice(), TRIANGLE_QUAD_INDICES);
        assert!(vertices.iter().all(|vertex| {
            vertex.surface & POLYGON_COVERAGE_FLAG != 0 && vertex.surface & POLYGON_QUAD_FLAG != 0
        }));

        // Convex endpoints alone are insufficient: a 180-degree rotation has
        // matching winding at both endpoints but collapses at t=0.5.
        let pinching = [
            [[-1.0, -1.0], [1.0, 1.0]],
            [[1.0, -1.0], [-1.0, 1.0]],
            [[1.0, 1.0], [-1.0, -1.0]],
            [[-1.0, 1.0], [1.0, -1.0]],
        ];
        assert!(!convex_polygon(&pinching));
        // Endpoint collinearity alone is unsafe: the different interpolation
        // fractions make this sampled point bow away from its rotating edge.
        assert!(!collinear_morph_vertex(
            [[0.0, 0.0], [0.0, 0.0]],
            [[0.25, 0.0], [0.0, 0.75]],
            [[1.0, 0.0], [0.0, 1.0]],
        ));

        let static_quad = filled_quad_mesh([[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]);
        assert!(single_filled_convex_polygon(&static_quad).is_some());
        let tiny_quad =
            filled_quad_mesh([[0.0, 0.0], [1.0e-4, 0.0], [1.0e-4, 1.0e-4], [0.0, 1.0e-4]]);
        let (tiny_vertices, _) = pack_path_mesh(&tiny_quad);
        assert!(tiny_vertices
            .iter()
            .all(|vertex| vertex.surface & POLYGON_QUAD_FLAG != 0));
        // The rotating-edge counterexample remains unsafe at a tiny scale.
        assert!(!collinear_morph_vertex(
            [[0.0, 0.0], [0.0, 0.0]],
            [[2.5e-5, 0.0], [0.0, 7.5e-5]],
            [[1.0e-4, 0.0], [0.0, 1.0e-4]],
        ));
    }

    #[test]
    fn exact_polygon_coverage_uses_pixel_area_for_each_winding() {
        let positive = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let negative = [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]];
        assert!((polygon_pixel_coverage(&positive, [0.0, 0.0]) - 0.5).abs() < 1e-6);
        assert!((polygon_pixel_coverage(&negative, [0.0, 0.0]) - 0.5).abs() < 1e-6);
        assert_eq!(
            polygon_pixel_coverage(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], [0.0, 0.0]),
            0.0
        );
        assert!(
            (polygon_pixel_coverage(
                &[[4096.0, 4096.0], [4097.0, 4096.0], [4096.0, 4097.0]],
                [4096.0, 4096.0],
            ) - 0.5)
                .abs()
                < 1e-6
        );
        assert!(
            (polygon_pixel_coverage(
                &[[-0.5, -0.5], [1.5, -0.5], [1.5, 1.5], [-0.5, 1.5]],
                [0.0, 0.0],
            ) - 1.0)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn conservative_polygon_classification_matches_f64_clipping_across_scales() {
        let mut seed = 0x9e37_79b9_u32;
        let mut inside = 0;
        let mut outside = 0;
        for scale in [1.0e-4_f32, 0.02, 1.0, 64.0, 4096.0] {
            for offset in [[0.0, 0.0], [1.0e7, -1.0e7]] {
                for _ in 0..1024 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let angle =
                        f32::from((seed >> 8) as u16) / f32::from(u16::MAX) * std::f32::consts::TAU;
                    let radius = scale * (0.2 + f32::from((seed >> 24) as u8) / 255.0 * 3.0);
                    let center = [
                        offset[0] + (f32::from((seed & 0xff) as u8) / 255.0 * 4.0 - 2.0) * scale,
                        offset[1]
                            + (f32::from(((seed >> 16) & 0xff) as u8) / 255.0 * 4.0 - 2.0) * scale,
                    ];
                    let quad = [
                        0.0,
                        std::f32::consts::FRAC_PI_2,
                        std::f32::consts::PI,
                        std::f32::consts::FRAC_PI_2 * 3.0,
                    ]
                    .map(|corner| {
                        let corner = corner + angle;
                        [
                            center[0] + radius * corner.cos(),
                            center[1] + radius * corner.sin(),
                        ]
                    });
                    for points in [&quad[..], &quad[..3]] {
                        for winding in [false, true] {
                            let mut points = points.to_vec();
                            if winding {
                                points.reverse();
                            }
                            for pixel in [
                                [center[0] - scale, center[1] - scale],
                                center,
                                [center[0] + scale, center[1] + scale],
                            ] {
                                let Some(classified) =
                                    conservative_convex_pixel_classification(&points, pixel)
                                else {
                                    continue;
                                };
                                let exact = polygon_pixel_coverage_f64(&points, pixel);
                                assert!(
                                    (exact - f64::from(classified)).abs() < 1.0e-8,
                                    "{points:?} at {pixel:?}"
                                );
                                if classified == 1.0 {
                                    inside += 1;
                                } else {
                                    outside += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(conservative_convex_pixel_classification(
            &[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]],
            [0.0, 0.0]
        )
        .is_none());
        // Pixel-edge uncertainty must retain partial-area clipping, including
        // almost-flat polygons whose winding is vulnerable to cancellation.
        for top in [1.0 - 1.0e-6, 1.0, 1.0 + 1.0e-6] {
            let points = [[-1.0, -1.0], [2.0, -1.0], [2.0, top], [-1.0, top]];
            assert!(conservative_convex_pixel_classification(&points, [0.0, 0.0]).is_none());
        }
        for points in [
            [[-4096.0, -4096.0], [4096.0, 4096.0], [4096.0, 4096.001]],
            [[0.0, 0.0], [f32::INFINITY, 0.0], [0.0, 1.0]],
            [[0.0, 0.0], [f32::NAN, 0.0], [0.0, 1.0]],
        ] {
            assert!(conservative_convex_pixel_classification(&points, [0.0, 0.0]).is_none());
        }
        assert!(
            inside > 100 && outside > 100,
            "both fast outcomes need coverage"
        );
    }

    #[test]
    fn packed_instance_layout_is_stable() {
        assert_eq!(std::mem::size_of::<PackedTransform>(), 24);
        assert_eq!(std::mem::size_of::<PackedStyle>(), 48);
        assert_eq!(std::mem::size_of::<CircleInstance>(), 88);
        assert_eq!(std::mem::size_of::<RectangleInstance>(), 88);
        assert_eq!(std::mem::size_of::<LineInstance>(), 88);
        assert_eq!(std::mem::size_of::<PathInstance>(), 112);
        assert_eq!(std::mem::offset_of!(PathInstance, background_stroke), 80);
        assert_eq!(std::mem::size_of::<PathVertex>(), 72);
    }

    fn curved_path() -> VectorPath {
        VectorPath::new()
            .move_to(Vec2::new(-1.0, -0.5))
            .quadratic_to(Vec2::new(0.0, 1.5), Vec2::new(1.0, -0.5))
            .cubic_to(
                Vec2::new(0.5, -1.0),
                Vec2::new(-0.5, -1.0),
                Vec2::new(-1.0, -0.5),
            )
            .close()
    }

    #[test]
    fn identical_paths_share_cached_mesh_and_instance_batch() {
        let geometry = GeometryRef::path(curved_path());
        let mut first = object(1, geometry.clone());
        let mut second = object(2, geometry);
        first.style.stroke = Some(Color::WHITE);
        first.style.stroke_width = 0.15;
        second.style = first.style;
        let frame = frame(vec![first, second]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 1);
        assert_eq!(prepared.stats.batch_count, 1);
        assert_eq!(prepared.stats.instance_count, 2);
        assert_eq!(prepared.path_batches.len(), 1);
        assert_eq!(prepared.path_batches[0].instance_range, 0..2);
        assert!(!prepared.path_vertices.is_empty());
        assert!(!prepared.path_indices.is_empty());
        assert!(prepared.path_geometry_dirty);
        assert_eq!(preparer.cached_path_mesh_count(), 1);
    }

    #[test]
    fn prepared_path_vertices_preserve_ordered_reveal_progress() {
        let mut state = object(
            7,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(0.0, 0.0))
                    .line_to(Vec2::new(3.0, 4.0)),
            ),
        );
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.2;
        let frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer.prepare(&frame).unwrap();

        let stroke_progresses: Vec<f32> = prepared
            .path_vertices
            .iter()
            .filter(|vertex| vertex.surface & 1 == 1)
            .map(|vertex| unpack_path_progress(vertex.surface))
            .collect();
        assert!(stroke_progresses.contains(&0.0));
        assert!(stroke_progresses
            .iter()
            .any(|progress| (*progress - 1.0).abs() < 1e-6));
        assert!(stroke_progresses
            .iter()
            .all(|progress| (0.0..=1.0).contains(progress)));
    }

    #[test]
    fn path_transform_and_color_changes_do_not_retessellate() {
        let mut state = object(7, GeometryRef::path(curved_path()));
        state.style.stroke = Some(Color::BLACK);
        state.style.stroke_width = 0.2;
        let mut frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        assert_eq!(preparer.cached_path_mesh_count(), 1);

        frame.objects[0].transform.translation = Vec2::new(2.0, -3.0);
        frame.objects[0].style.fill = Some(Color::rgb(0.2, 0.5, 0.8));
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 0);
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert!(!prepared.path_geometry_dirty);
        assert_eq!(prepared.path_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_dirty_ranges[0], 0..1);
        assert_eq!(preparer.cached_path_mesh_count(), 1);

        frame.objects[0].style.stroke_width = 0.4;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(prepared.stats.geometry_cache_misses, 1);
        assert!(prepared.path_geometry_dirty);
        assert_eq!(preparer.cached_path_mesh_count(), 2);
    }

    #[test]
    fn path_reveal_reuses_cached_geometry_and_moves_only_instance_and_head() {
        let mut state = object(7, GeometryRef::path(curved_path()));
        state.style.fill = None;
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.2;
        let mut frame = frame(vec![state]);
        frame.reveals[0] = 0.2;
        let mut preparer = FramePreparer::new();
        let cold = preparer.prepare(&frame).unwrap();
        assert_eq!(cold.paths.len(), 1);
        assert_eq!(cold.lines.len(), 1);
        assert_eq!(cold.lines[0].start, cold.lines[0].end);
        let head_before = cold.lines[0].start;
        assert_eq!(preparer.cached_path_mesh_count(), 1);

        frame.reveals[0] = 0.35;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 0);
        assert_eq!(prepared.stats.instances_repacked, 2);
        assert_eq!(prepared.stats.dirty_instance_count, 2);
        assert!(!prepared.path_geometry_dirty);
        assert_eq!(prepared.path_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_dirty_ranges[0], 0..1);
        assert_eq!(prepared.line_dirty_ranges.len(), 1);
        assert_eq!(prepared.line_dirty_ranges[0], 0..1);
        assert_eq!(prepared.paths[0].path_params[0], 0.35);
        assert_ne!(prepared.lines[0].start, head_before);
        assert_eq!(prepared.lines[0].start, prepared.lines[0].end);
        assert_eq!(preparer.cached_path_mesh_count(), 1);
    }

    #[test]
    fn circle_create_stays_analytic_while_reveal_progresses() {
        let mut state = object(7, GeometryRef::circle(1.25));
        state.style.fill = Some(Color::rgba(1.0, 0.0, 0.5, 0.5));
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.08;
        let mut frame = frame(vec![state]);
        frame.reveals[0] = 0.25;
        let mut preparer = FramePreparer::new();

        let cold = preparer.prepare(&frame).unwrap();
        assert_eq!(cold.circles.len(), 1);
        assert!(cold.paths.is_empty());
        assert!(cold.lines.is_empty());
        assert_eq!(cold.circles[0].padding[0], 0.25);
        assert_eq!(cold.stats.geometry_cache_misses, 0);
        assert!(!cold.path_geometry_dirty);

        frame.reveals[0] = 0.6;
        let steady = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(steady.circles.len(), 1);
        assert!(steady.paths.is_empty());
        assert_eq!(steady.circles[0].padding[0], 0.6);
        assert!(steady.lines.is_empty());
        assert_eq!(steady.stats.geometry_cache_misses, 0);
        assert!(!steady.path_geometry_dirty);

        frame.reveals[0] = 1.0;
        let complete = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(complete.circles.len(), 1);
        assert!(complete.paths.is_empty());
        assert_eq!(complete.circles[0].padding[0], 1.0);
        assert_eq!(complete.stats.geometry_cache_misses, 0);
        assert!(!complete.path_geometry_dirty);
        assert_eq!(complete.stats.instance_count, 1);
    }

    #[test]
    fn circle_create_and_line_stay_analytic_while_rectangle_uses_partial_path() {
        let mut circle = object(1, GeometryRef::circle(1.0));
        let mut rectangle = object(2, GeometryRef::rectangle(2.0, 1.0));
        let mut line = object(
            3,
            GeometryRef::line(Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)),
        );
        for state in [&mut circle, &mut rectangle, &mut line] {
            state.style.fill = None;
            state.style.stroke = Some(Color::WHITE);
            state.style.stroke_width = 0.05;
        }
        let mut frame = frame(vec![circle, rectangle, line]);
        frame.reveals.fill(0.5);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.circles.len(), 1);
        assert_eq!(prepared.circles[0].padding[0], 0.5);
        assert!(prepared.rectangles.is_empty());
        assert_eq!(prepared.paths.len(), 1);
        assert!(prepared
            .paths
            .iter()
            .all(|path| path.path_params == [1.0, 0.0]));
        assert_eq!(prepared.lines.len(), 1);
        assert_eq!(prepared.lines[0].transform.padding, 0.5);
        assert_eq!(prepared.stats.instance_count, 3);
        assert_eq!(prepared.stats.unsupported_count, 0);
        assert_eq!(prepared.stats.geometry_cache_misses, 1);

        frame.reveals[2] = 0.8;
        let advanced = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![2]))
            .unwrap();
        assert_eq!(advanced.lines.len(), 1);
        assert_eq!(advanced.lines[0].transform.padding, 0.8);
        assert_eq!(advanced.stats.geometry_cache_misses, 0);
        assert_eq!(advanced.stats.instances_repacked, 1);
        assert_eq!(advanced.line_dirty_ranges.len(), 1);
        assert_eq!(advanced.line_dirty_ranges[0], 0..1);
        assert!(!advanced.path_geometry_dirty);
    }

    #[test]
    fn stroke_flow_phase_reuses_cached_path_and_changes_one_instance() {
        let mut first = object(1, GeometryRef::path(curved_path()));
        first.style.fill = None;
        first.style.stroke = Some(Color::WHITE);
        first.style.stroke_width = 0.15;
        first.style.stroke_flow = noon_core::StrokeFlow::new(0.2, 0.3, -0.125);
        let mut second = first.clone();
        second.id = ObjectId::new(2);
        let mut frame = frame(vec![first, second]);
        let mut preparer = FramePreparer::new();
        let initial = preparer.prepare(&frame).unwrap();
        let vertices = initial.path_vertices.to_vec();
        assert_eq!(initial.paths[0].stroke_flow, [0.2, 0.5, -0.125, 0.0]);
        assert!(vertices
            .iter()
            .any(|v| f32::from_bits(v.distance_bits) > 1.0));
        frame.objects[0].style.stroke_flow = noon_core::StrokeFlow::new(0.2, 0.3, 0.125);
        let advanced = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(advanced.paths[0].stroke_flow, [0.2, 0.5, 0.125, 0.0]);
        assert_eq!(advanced.paths[1].stroke_flow, [0.2, 0.5, -0.125, 0.0]);
        assert_eq!(advanced.path_vertices, vertices.as_slice());
        assert!(!advanced.path_geometry_dirty);
        assert_eq!(advanced.stats.geometry_cache_misses, 0);
        assert_eq!(advanced.path_dirty_ranges.len(), 1);
        assert_eq!(advanced.path_dirty_ranges[0], 0..1);
    }

    #[test]
    fn stroke_flow_external_values_preserve_physical_fields() {
        let dots = noon_core::StrokeFlow::dots(0.7, -3.25).unwrap();
        let fields = serde_json::to_value(dots).unwrap();
        assert_eq!(
            fields.get("spacing").and_then(serde_json::Value::as_f64),
            Some(f64::from(0.7_f32))
        );
        assert!(fields.get("dash").is_none());
        assert_eq!(
            serde_json::from_value::<noon_core::StrokeFlow>(fields).unwrap(),
            dots
        );
        let dash_fields = serde_json::json!({"dash":0.2,"gap":0.3,"phase":-4.0});
        assert_eq!(
            serde_json::from_value::<noon_core::StrokeFlow>(dash_fields).unwrap(),
            noon_core::StrokeFlow::new(0.2, 0.3, -4.0).unwrap()
        );
        for invalid in [
            serde_json::json!({"spacing":0.0,"phase":0.0}),
            serde_json::json!({"dash":-1.0,"gap":1.0,"phase":0.0}),
        ] {
            assert!(serde_json::from_value::<noon_core::StrokeFlow>(invalid).is_err());
        }
    }

    #[test]
    fn analytic_stroke_flow_keeps_the_full_outline_across_phase_and_reveal() {
        for geometry in [
            GeometryRef::Line {
                start: Vec2::new(-1.0, 0.0),
                end: Vec2::new(1.0, 0.0),
            },
            GeometryRef::rectangle(1.5, 1.0),
            GeometryRef::circle(0.8),
        ] {
            let mut patterned = object(1, geometry);
            patterned.style.fill = None;
            patterned.style.stroke = Some(Color::WHITE);
            patterned.style.stroke_width = 0.15;
            patterned.style.stroke_width_mode = StrokeWidthMode::ScaleWithObject;
            patterned.style.stroke_cap = StrokeCap::Butt;
            patterned.style.stroke_flow = noon_core::StrokeFlow::new(0.2, 0.3, -0.125);
            let mut frame = frame(vec![patterned, object(2, GeometryRef::circle(0.3))]);
            let mut preparer = FramePreparer::new();
            let initial = preparer.prepare(&frame).unwrap();
            assert_eq!(initial.paths.len(), 1);
            assert_eq!(initial.circles.len(), 1);
            assert_eq!(initial.paths[0].stroke_flow, [0.2, 0.5, -0.125, 0.0]);
            let vertices = initial.path_vertices.to_vec();
            assert!(vertices
                .iter()
                .any(|v| f32::from_bits(v.distance_bits) > 1.0));

            for (phase, reveal) in [(0.125, 1.0), (0.125, 0.4), (-0.125, 0.4)] {
                frame.objects[0].style.stroke_flow = noon_core::StrokeFlow::new(0.2, 0.3, phase);
                frame.reveals[0] = reveal;
                let prepared = preparer
                    .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
                    .unwrap();
                assert_eq!(prepared.paths.len(), 1);
                assert_eq!(prepared.paths[0].stroke_flow[2], phase);
                assert_eq!(prepared.paths[0].path_params[0], reveal);
                assert_eq!(prepared.path_vertices, vertices.as_slice());
                assert!(!prepared.path_geometry_dirty);
                assert_eq!(prepared.stats.geometry_cache_misses, 0);
                assert_eq!(prepared.stats.full_rebuilds, 0);
                assert_eq!(prepared.path_dirty_ranges.len(), 1);
                assert_eq!(prepared.path_dirty_ranges[0], 0..1);
                assert!(prepared.circle_dirty_ranges.is_empty());
            }
        }
    }

    #[test]
    fn circular_stroke_flow_updates_only_the_retained_instance_across_seeks() {
        let path = VectorPath::new()
            .move_to(Vec2::new(-1.0, -1.0))
            .line_to(Vec2::new(1.0, -1.0))
            .line_to(Vec2::new(1.0, 1.0))
            .close();
        let mut state = object(1, GeometryRef::path(path));
        state.style.fill = Some(Color::BLACK);
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.2;
        state.style.background_stroke = Some(Color::WHITE);
        state.style.background_stroke_width = 0.3;
        state.style.stroke_flow = noon_core::StrokeFlow::dots(0.7, 0.0);
        let mut frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();
        let initial = preparer.prepare(&frame).unwrap();
        let vertices = initial.path_vertices.to_vec();
        let indices = initial.path_indices.to_vec();
        assert_eq!(initial.paths[0].stroke_flow, [0.0, 0.7, 0.0, 0.1]);
        assert!(vertices
            .iter()
            .any(|v| v.surface & PATH_BACKGROUND_STROKE_FLAG != 0));
        assert!(vertices.iter().any(|v| v.surface & 1 == 0));
        for (phase, reveal) in [(4.25, 1.0), (-2.0, 0.4), (0.0, 1.0)] {
            frame.objects[0].style.stroke_flow = noon_core::StrokeFlow::dots(0.7, phase);
            frame.reveals[0] = reveal;
            let prepared = preparer
                .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
                .unwrap();
            assert_eq!(prepared.paths[0].stroke_flow, [0.0, 0.7, phase, 0.1]);
            assert_eq!(prepared.path_vertices, vertices);
            assert_eq!(prepared.path_indices, indices);
            assert!(!prepared.path_geometry_dirty);
            assert_eq!(prepared.stats.geometry_cache_misses, 0);
            assert_eq!(prepared.stats.instances_repacked, 1);
            assert_eq!(prepared.path_dirty_ranges.len(), 1);
            assert_eq!(prepared.path_dirty_ranges[0], 0..1);
        }
        frame.objects[0].style.stroke_flow = noon_core::StrokeFlow::new(0.3, 0.4, 0.0);
        let switched = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(switched.path_vertices, vertices);
        assert_eq!(switched.path_indices, indices);
        assert!(!switched.path_geometry_dirty);
    }

    #[test]
    fn path_morph_changes_only_dirty_the_instance_record() {
        let target = VectorPath::new()
            .move_to(Vec2::new(0.0, -1.0))
            .line_to(Vec2::new(0.0, 1.0));
        let source = VectorPath::new()
            .move_to(Vec2::new(-1.0, 0.0))
            .line_to(Vec2::new(1.0, 0.0))
            .with_morph_target(target);
        let mut state = object(7, GeometryRef::path(source));
        // This regression is specifically for the established stroke-only morph
        // path. `Style::default()` carries a fill, which now has real topology
        // semantics and would intentionally reject this open contour.
        state.style.fill = None;
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.2;
        let mut frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();

        frame.morphs[0] = 0.6;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 0);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert!(!prepared.path_geometry_dirty);
        assert_eq!(prepared.paths[0].path_params, [1.0, 0.6]);
    }

    fn stress_morph_geometry(variant: usize) -> GeometryRef {
        let scale = 0.8 + variant as f32 * 0.03;
        let target = VectorPath::new()
            .move_to(Vec2::new(0.0, scale))
            .line_to(Vec2::new(scale, 0.0))
            .line_to(Vec2::new(0.0, -scale))
            .line_to(Vec2::new(-scale, 0.0))
            .close();
        GeometryRef::path(curved_path().with_morph_target(target))
    }

    #[test]
    fn six_hundred_morphs_reuse_twelve_meshes_and_coalesce_uploads() {
        const OBJECT_COUNT: usize = 600;
        const VARIANT_COUNT: usize = 12;
        let geometries: Vec<_> = (0..VARIANT_COUNT).map(stress_morph_geometry).collect();
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let mut state = object(index as u64, geometries[index % VARIANT_COUNT].clone());
                // Keep the 600-object stress regression scoped to stroke morphing;
                // filled morphs have their own topology/cache tests.
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.02;
                state
            })
            .collect();
        let mut frame = frame(objects);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.stats.instance_count, OBJECT_COUNT);
        assert_eq!(prepared.stats.geometry_cache_misses, VARIANT_COUNT);
        // Mesh/cache batching remains at 12 variants, while exact transparent painter order
        // requires one ordered draw batch per alternating object until mega-mesh packing lands.
        assert_eq!(prepared.stats.batch_count, OBJECT_COUNT);
        assert_eq!(prepared.path_batches.len(), VARIANT_COUNT);
        assert_eq!(prepared.paths.len(), OBJECT_COUNT);
        assert_eq!(preparer.cached_path_mesh_count(), VARIANT_COUNT);

        frame.morphs.fill(0.5);
        let changes = FrameChanges::objects((0..OBJECT_COUNT).collect());
        let prepared = preparer.prepare_incremental(&frame, &changes).unwrap();

        assert_eq!(prepared.stats.geometry_cache_misses, 0);
        assert_eq!(prepared.stats.instances_repacked, OBJECT_COUNT);
        assert_eq!(prepared.stats.dirty_instance_count, OBJECT_COUNT);
        assert!(!prepared.path_geometry_dirty);
        assert_eq!(prepared.path_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_dirty_ranges[0], 0..OBJECT_COUNT);
        assert_eq!(preparer.cached_path_mesh_count(), VARIANT_COUNT);
    }

    #[test]
    fn two_thousand_revealed_paths_share_one_mesh_without_per_frame_tessellation() {
        const OBJECT_COUNT: usize = 2_000;
        let geometry =
            GeometryRef::path(VectorPath::new().move_to(Vec2::new(-2.4, -1.0)).cubic_to(
                Vec2::new(-1.2, -2.0),
                Vec2::new(1.2, 0.0),
                Vec2::new(2.4, -1.0),
            ));
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let mut state = object(index as u64, geometry.clone());
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.05;
                state
            })
            .collect();
        let mut frame = frame(objects);
        frame.reveals.fill(0.25);
        let mut preparer = FramePreparer::new();

        let cold = preparer.prepare(&frame).unwrap();
        assert_eq!(cold.stats.geometry_cache_misses, 1);
        assert_eq!(cold.paths.len(), OBJECT_COUNT);
        assert_eq!(cold.lines.len(), OBJECT_COUNT);
        assert_eq!(cold.path_batches.len(), 1);
        assert_eq!(preparer.cached_path_mesh_count(), 1);

        frame.reveals.fill(0.65);
        let changes = FrameChanges::objects((0..OBJECT_COUNT).collect());
        let steady = preparer.prepare_incremental(&frame, &changes).unwrap();
        assert_eq!(steady.stats.geometry_cache_misses, 0);
        assert_eq!(steady.stats.instances_repacked, OBJECT_COUNT * 2);
        assert!(!steady.path_geometry_dirty);
        assert_eq!(preparer.cached_path_mesh_count(), 1);
    }

    #[test]
    fn one_hundred_thousand_circles_form_one_batch() {
        let objects = (0..100_000_u64)
            .map(|id| object(id, GeometryRef::circle(1.0)))
            .collect();
        let frame = frame(objects);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.stats.batch_count, 1);
        assert_eq!(prepared.stats.instance_count, 100_000);
        assert_eq!(prepared.circles.len(), 100_000);
        assert!(prepared.rectangles.is_empty());
        assert_eq!(prepared.circle_ids[99_999], ObjectId::new(99_999));
    }

    #[test]
    fn screen_space_stroke_mode_uses_existing_style_flag_bits() {
        let mut state = object(42, GeometryRef::circle(1.0));
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.04;
        state.style.stroke_width_mode = StrokeWidthMode::ScreenSpace;
        let frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.circles[0].style.stroke_enabled, 3);
        assert_eq!(prepared.circles[0].style.stroke_width, 0.04);
        assert_eq!(std::mem::size_of::<PackedStyle>(), 48);
    }

    #[test]
    fn prepared_object_observation_uses_indexed_slot_and_local_dirty_ranges() {
        let mut frame = frame(vec![
            object(41, GeometryRef::circle(1.0)),
            object(
                42,
                GeometryRef::line(Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)),
            ),
        ]);
        let mut preparer = FramePreparer::new();
        let _ = preparer.prepare(&frame).unwrap();

        frame.objects[1].transform.translation = Vec2::new(2.0, -3.0);
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        let unchanged = prepared.observe_object(0).unwrap();
        let changed = prepared.observe_object(1).unwrap();

        assert_eq!(unchanged.object, ObjectId::new(41));
        assert_eq!(unchanged.primitive, RenderPrimitive::Circle);
        assert!(!unchanged.instance_dirty);
        assert_eq!(changed.object, ObjectId::new(42));
        assert_eq!(changed.primitive, RenderPrimitive::Line);
        assert_eq!((changed.instance_start, changed.instance_end), (0, 1));
        assert_eq!(changed.transform.translation, [2.0, -3.0]);
        assert!(changed.instance_dirty);
        assert_eq!(changed.submission_membership, Some(true));
        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.instances_repacked, 1);
    }

    #[test]
    fn visibility_projection_does_not_claim_full_submission_membership() {
        let frame = frame(vec![
            object(51, GeometryRef::circle(1.0)),
            object(52, GeometryRef::rectangle(1.0, 1.0)),
        ]);
        let mut preparer = FramePreparer::new();
        let _ = preparer.prepare(&frame).unwrap();

        let prepared = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::default(), &[1])
            .unwrap();

        assert_eq!(
            prepared.observe_object(1).unwrap().submission_membership,
            None
        );
    }

    #[test]
    fn screen_space_path_bakes_scale_and_rotation_before_tessellation() {
        let geometry = GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::new(0.0, 0.0))
                .line_to(Vec2::new(1.0, 0.0)),
        );
        let mut state = object(43, geometry);
        state.transform = Transform2D {
            translation: Vec2::new(5.0, -2.0),
            rotation: std::f32::consts::FRAC_PI_2,
            scale: Vec2::new(2.0, 3.0),
        };
        state.style.fill = None;
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.04;
        state.style.stroke_width_mode = StrokeWidthMode::ScreenSpace;
        let frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.paths[0].transform.translation, [5.0, -2.0]);
        assert_eq!(prepared.paths[0].transform.scale, [1.0, 1.0]);
        assert_eq!(prepared.paths[0].transform.rotation, 0.0);
        let max_y = prepared
            .path_vertices
            .iter()
            .map(|vertex| vertex.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(max_y > 1.9, "scaled path must be tessellated near y=2");
    }

    #[test]
    fn mixed_primitives_batch_by_pipeline_not_object() {
        let mut objects = Vec::with_capacity(30_000);
        for id in 0..10_000_u64 {
            objects.push(object(id, GeometryRef::circle(1.0)));
        }
        for id in 10_000..20_000_u64 {
            objects.push(object(id, GeometryRef::rectangle(2.0, 3.0)));
        }
        for id in 20_000..30_000_u64 {
            objects.push(object(
                id,
                GeometryRef::line(Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)),
            ));
        }
        let frame = frame(objects);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.stats.instance_count, 30_000);
        assert_eq!(prepared.stats.batch_count, 3);
        assert_eq!(prepared.circles.len(), 10_000);
        assert_eq!(prepared.rectangles.len(), 10_000);
        assert_eq!(prepared.lines.len(), 10_000);
    }

    #[test]
    fn packing_preserves_transform_and_style() {
        let mut state = object(7, GeometryRef::circle(2.5));
        state.transform = Transform2D {
            translation: Vec2::new(4.0, -3.0),
            rotation: 0.75,
            scale: Vec2::new(2.0, 0.5),
        };
        state.style = Style {
            fill: Some(Color::rgba(0.1, 0.2, 0.3, 0.4)),
            stroke: Some(Color::rgb(0.8, 0.7, 0.6)),
            stroke_width: 3.0,
            stroke_width_mode: Default::default(),
            opacity: 0.5,
            stroke_join: noon_core::StrokeJoin::Round,
            stroke_cap: noon_core::StrokeCap::Round,
            ..Style::default()
        };
        let frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        let instance = prepared.circles[0];

        assert_eq!(instance.transform.translation, [4.0, -3.0]);
        assert_eq!(instance.transform.scale, [2.0, 0.5]);
        assert_eq!(instance.transform.rotation, 0.75);
        assert_eq!(instance.radius, 2.5);
        assert_eq!(instance.style.fill, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(instance.style.stroke, [0.8, 0.7, 0.6, 1.0]);
        assert_eq!(instance.style.fill_enabled, 1);
        assert_eq!(instance.style.stroke_enabled, 1);
        assert_eq!(instance.style.stroke_width, 3.0);
        assert_eq!(instance.style.opacity, 0.5);
    }

    #[test]
    fn repeated_preparation_reuses_allocated_capacity() {
        let frame = frame(
            (0..10_000_u64)
                .map(|id| object(id, GeometryRef::circle(1.0)))
                .collect(),
        );
        let mut preparer = FramePreparer::new();

        assert!(preparer.prepare(&frame).unwrap().stats.capacity_growths > 0);
        assert_eq!(preparer.prepare(&frame).unwrap().stats.capacity_growths, 0);
    }

    #[test]
    fn line_packing_preserves_semantic_endpoints_and_style() {
        let mut state = object(
            8,
            GeometryRef::line(Vec2::new(-2.0, 1.5), Vec2::new(3.0, -0.5)),
        );
        state.style = Style {
            fill: None,
            stroke: Some(Color::rgb(0.2, 0.8, 0.4)),
            stroke_width: 0.125,
            stroke_width_mode: Default::default(),
            opacity: 0.75,
            stroke_join: noon_core::StrokeJoin::Round,
            stroke_cap: noon_core::StrokeCap::Round,
            ..Style::default()
        };
        let frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();
        let instance = prepared.lines[0];

        assert_eq!(prepared.line_ids, &[ObjectId::new(8)]);
        assert_eq!(instance.start, [-2.0, 1.5]);
        assert_eq!(instance.end, [3.0, -0.5]);
        assert_eq!(instance.transform.padding, 1.0);
        assert_eq!(instance.style.stroke, [0.2, 0.8, 0.4, 1.0]);
        assert_eq!(instance.style.stroke_enabled, 1);
        assert_eq!(instance.style.stroke_width, 0.125);
        assert_eq!(instance.style.opacity, 0.75);
    }

    #[test]
    fn unsupported_geometry_is_reported_explicitly() {
        let frame = frame(vec![object(42, GeometryRef::External(GeometryId::new(3)))]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.stats.instance_count, 0);
        assert_eq!(prepared.stats.unsupported_count, 1);
        assert_eq!(prepared.unsupported, &[ObjectId::new(42)]);
    }

    #[test]
    fn absent_objects_keep_semantic_slots_without_gpu_instances() {
        let mut frame = frame(vec![
            object(1, GeometryRef::circle(1.0)),
            object(2, GeometryRef::circle(2.0)),
        ]);
        let mut preparer = FramePreparer::new();
        assert_eq!(preparer.prepare(&frame).unwrap().stats.instance_count, 2);

        frame.presences[0] = false;
        let hidden = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(hidden.stats.instance_count, 1);
        assert_eq!(
            hidden.circle_ids,
            &[ObjectId::new(1), ObjectId::new(2)],
            "resident IDs stay aligned with retained packed instances"
        );
        assert!(matches!(
            hidden.observe_object(0),
            Err(PreparedGeometryObjectOutcome::Absent)
        ));
        assert_eq!(hidden.stats.unsupported_count, 0);

        frame.presences[0] = true;
        let restored = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();
        assert_eq!(restored.stats.instance_count, 2);
        assert_eq!(
            restored.circle_ids,
            &[ObjectId::new(1), ObjectId::new(2)],
            "reactivation preserves the existing resident index mapping"
        );
        assert_eq!(restored.observe_object(0).unwrap().object, ObjectId::new(1));
    }

    #[test]
    fn initially_absent_analytic_object_materializes_locally_in_painter_order() {
        let mut frame = frame(vec![
            object(1, GeometryRef::circle(1.0)),
            object(2, GeometryRef::rectangle(2.0, 3.0)),
            object(3, GeometryRef::circle(0.5)),
        ]);
        frame.presences[1] = false;
        let mut preparer = FramePreparer::new();
        preparer.set_painter_order(&frame, &[2, 1, 0]);
        let initial = preparer.prepare(&frame).unwrap();
        assert_eq!(initial.stats.instance_count, 2);

        frame.presences[1] = true;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        let ordered = prepared
            .ordered_render_batches()
            .map(|prepared| prepared.batch.clone())
            .collect::<Vec<_>>();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert_eq!(prepared.stats.render_order_positions_visited, 3);
        assert_eq!(prepared.stats.render_order_chunks_rebuilt, 1);
        assert_eq!(prepared.rectangle_ids, &[ObjectId::new(2)]);
        assert_eq!(prepared.rectangle_dirty_ranges.len(), 1);
        assert_eq!(prepared.rectangle_dirty_ranges[0], 0..1);
        assert_eq!(
            ordered,
            vec![
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Circle,
                    instance_range: 1..2,
                },
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Rectangle,
                    instance_range: 0..1,
                },
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Circle,
                    instance_range: 0..1,
                },
            ]
        );
    }

    #[test]
    fn forward_path_append_rebuilds_only_its_active_painter_chunk() {
        const INITIAL_OBJECTS: usize = FramePreparer::RENDER_ORDER_CHUNK_SIZE;
        let mut frame = frame(
            (0..INITIAL_OBJECTS)
                .map(|index| object(index as u64, GeometryRef::circle(1.0)))
                .collect(),
        );
        let mut preparer = FramePreparer::new();
        let initial_order = (0..INITIAL_OBJECTS as u32).collect::<Vec<_>>();
        preparer.set_painter_order(&frame, &initial_order);
        preparer.prepare(&frame).unwrap();

        // Activate chunked submissions with a local painter change before the
        // later structural publication adds the plotted path.
        let mut active_order = initial_order;
        active_order.swap(0, 1);
        preparer.set_painter_order_range(&frame, &active_order, 0..2);
        preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(0..2))
            .unwrap();

        let mut curve = object(
            INITIAL_OBJECTS as u64,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(-1.0, -0.5))
                    .quadratic_to(Vec2::new(0.0, 1.0), Vec2::new(1.0, -0.5)),
            ),
        );
        curve.style.fill = None;
        curve.style.stroke = Some(Color::WHITE);
        curve.style.stroke_width = 0.02;
        frame.objects.push(curve);
        frame.presences.push(true);
        frame.reveals.push(0.734_193_44);
        frame.morphs.push(0.0);
        frame.render_geometries.push(None);
        frame.render_transforms.push(None);

        active_order.push(INITIAL_OBJECTS as u32);
        preparer.set_painter_order_range(&frame, &active_order, 0..active_order.len());
        let prepared = preparer
            .prepare_incremental(
                &frame,
                &FrameChanges::structural(vec![INITIAL_OBJECTS], Vec::new()),
            )
            .unwrap();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.render_order_chunks_rebuilt, 1);
        assert_eq!(prepared.stats.render_order_positions_visited, 1);
        assert!(prepared.stats.path_vertices_repacked > 0);
        assert!(prepared
            .ordered_render_batches()
            .any(|entry| { matches!(entry.batch.primitive, RenderPrimitive::MegaPath { .. }) }));
    }

    #[test]
    fn ordinary_presence_churn_keeps_path_geometry_resident() {
        let retained_path = VectorPath::new()
            .move_to(Vec2::new(-1.0, -1.0))
            .line_to(Vec2::new(1.0, -1.0))
            .line_to(Vec2::new(0.0, 1.0))
            .close();
        let mut frame = frame(vec![
            object(1, GeometryRef::circle(1.0)),
            object(2, GeometryRef::path(retained_path)),
            object(3, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();
        let initial = preparer.prepare(&frame).unwrap();
        assert_eq!(initial.stats.geometry_cache_misses, 1);
        assert!(initial.path_geometry_dirty);

        frame.presences[1] = false;
        let hidden = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        assert_eq!(hidden.stats.full_rebuilds, 0);
        assert_eq!(hidden.stats.structural_slots_retired, 1);
        assert_eq!(hidden.stats.geometry_cache_misses, 0);
        assert_eq!(hidden.stats.path_vertices_repacked, 0);
        assert_eq!(hidden.stats.path_indices_repacked, 0);
        assert_eq!(hidden.stats.mega_path_indices_repacked, 0);
        assert!(!hidden.path_geometry_dirty);
        assert_eq!(hidden.paths[0].style.opacity, 0.0);

        frame.presences[1] = true;
        let restored = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        assert_eq!(restored.stats.full_rebuilds, 0);
        assert_eq!(restored.stats.geometry_cache_misses, 0);
        assert_eq!(restored.stats.path_vertices_repacked, 0);
        assert_eq!(restored.stats.path_indices_repacked, 0);
        assert_eq!(restored.stats.mega_path_indices_repacked, 0);
        assert!(!restored.path_geometry_dirty);
        assert_ne!(restored.paths[0].style.opacity, 0.0);
    }

    #[test]
    fn unchanged_incremental_frame_skips_all_repacking() {
        let frame = frame(
            (0..100_000_u64)
                .map(|id| object(id, GeometryRef::circle(1.0)))
                .collect(),
        );
        let mut preparer = FramePreparer::new();
        assert_eq!(
            preparer.prepare(&frame).unwrap().stats.instances_repacked,
            100_000
        );

        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::default())
            .unwrap();

        assert_eq!(prepared.stats.instances_repacked, 0);
        assert_eq!(prepared.stats.dirty_instance_count, 0);
        assert!(prepared.circle_dirty_ranges.is_empty());
    }

    #[test]
    fn changed_objects_repack_and_dirty_only_their_packed_ranges() {
        let mut frame = frame(vec![
            object(1, GeometryRef::circle(1.0)),
            object(2, GeometryRef::rectangle(2.0, 3.0)),
            object(3, GeometryRef::circle(4.0)),
        ]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        frame.objects[2].transform.translation = Vec2::new(3.0, 4.0);

        let changes = FrameChanges::objects(vec![2]);
        let prepared = preparer.prepare_incremental(&frame, &changes).unwrap();

        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert_eq!(prepared.circle_dirty_ranges.len(), 1);
        assert_eq!(prepared.circle_dirty_ranges[0], 1..2);
        assert!(prepared.rectangle_dirty_ranges.is_empty());
        assert_eq!(prepared.circles[1].transform.translation, [3.0, 4.0]);
    }

    #[test]
    fn incompatible_incremental_layout_falls_back_to_full_rebuild() {
        let mut frame = frame(vec![object(1, GeometryRef::circle(1.0))]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        frame.objects[0].content =
            noon_core::ObjectContentRef::Geometry(GeometryRef::rectangle(2.0, 3.0));

        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert!(prepared.circles.is_empty());
        assert_eq!(prepared.rectangle_dirty_ranges.len(), 1);
        assert_eq!(prepared.rectangle_dirty_ranges[0], 0..1);
    }

    #[test]
    fn ten_thousand_unique_paths_collapse_into_one_mega_draw_batch() {
        const OBJECT_COUNT: usize = 10_000;
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let y = index as f32 * 0.0001;
                let geometry = GeometryRef::path(
                    VectorPath::new()
                        .move_to(Vec2::new(-0.5, y))
                        .line_to(Vec2::new(0.5, y)),
                );
                let mut state = object(index as u64, geometry);
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.01;
                state
            })
            .collect();
        let frame = frame(objects);
        let mut preparer = FramePreparer::new();
        let mut order = (0..OBJECT_COUNT as u32).collect::<Vec<_>>();
        preparer.set_painter_order(&frame, &order);

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.path_batches.len(), OBJECT_COUNT);
        assert_eq!(prepared.mega_path_batches.len(), 1);
        assert_eq!(prepared.stats.mega_path_count, OBJECT_COUNT);
        assert_eq!(prepared.stats.batch_count, 1);
        assert_eq!(prepared.render_batches.len(), 1);
        assert!(matches!(
            prepared.render_batches[0].primitive,
            RenderPrimitive::MegaPath { .. }
        ));

        let path_vertices = prepared.path_vertices.to_vec();
        let path_indices = prepared.path_indices.to_vec();
        let mega_indices = prepared.mega_path_indices.to_vec();
        order.swap(5_000, 5_001);
        preparer.set_painter_order_range(&frame, &order, 5_000..5_002);
        let reordered = preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(5_000..5_002))
            .unwrap();

        assert_eq!(reordered.stats.full_rebuilds, 0);
        assert_eq!(reordered.stats.instances_repacked, 0);
        assert_eq!(reordered.stats.render_order_chunks_rebuilt, 1);
        assert_eq!(
            reordered.stats.render_order_positions_visited,
            FramePreparer::RENDER_ORDER_CHUNK_SIZE
        );
        assert_eq!(reordered.stats.mega_path_batch_count, 4);
        assert_eq!(reordered.path_vertices, path_vertices);
        assert_eq!(reordered.path_indices, path_indices);
        assert_eq!(reordered.mega_path_indices, mega_indices);
        assert!(reordered.path_vertex_dirty_ranges.is_empty());
        assert!(reordered.path_index_dirty_ranges.is_empty());
        assert!(reordered.mega_path_index_dirty_ranges.is_empty());
    }

    #[test]
    fn structural_unique_path_append_touches_only_new_mesh_and_mega_suffix() {
        const OBJECT_COUNT: usize = 10_000;
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let y = index as f32 * 0.0001;
                let mut state = object(
                    index as u64,
                    GeometryRef::path(
                        VectorPath::new()
                            .move_to(Vec2::new(-0.5, y))
                            .line_to(Vec2::new(0.5, y)),
                    ),
                );
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.01;
                state
            })
            .collect();
        let mut frame = frame(objects);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        let first_vertex_range = preparer.path_batch_vertex_ranges[0].clone();
        let middle_vertex_range = preparer.path_batch_vertex_ranges[OBJECT_COUNT / 2].clone();
        let last_vertex_range = preparer.path_batch_vertex_ranges[OBJECT_COUNT - 1].clone();
        let first_index_range = preparer.path_batches[0].index_range.clone();
        let last_index_range = preparer.path_batches[OBJECT_COUNT - 1].index_range.clone();
        let old_vertex_count = preparer.path_vertices.len();
        let old_index_count = preparer.path_indices.len();
        let old_mega_index_count = preparer.mega_path_indices.len();

        let mut appended = object(
            OBJECT_COUNT as u64,
            GeometryRef::path(VectorPath::new().move_to(Vec2::new(-0.75, 1.5)).cubic_to(
                Vec2::new(-0.25, 2.0),
                Vec2::new(0.25, 1.0),
                Vec2::new(0.75, 1.5),
            )),
        );
        appended.style.fill = None;
        appended.style.stroke = Some(Color::WHITE);
        appended.style.stroke_width = 0.015;
        frame.objects.push(appended);
        frame.presences.push(true);
        frame.reveals.push(1.0);
        frame.morphs.push(0.0);
        frame.render_geometries.push(None);
        frame.render_transforms.push(None);

        let prepared = preparer
            .prepare_incremental(
                &frame,
                &FrameChanges::structural(vec![OBJECT_COUNT], Vec::new()),
            )
            .unwrap();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.geometry_cache_misses, 1);
        assert_eq!(prepared.path_batches.len(), OBJECT_COUNT + 1);
        assert_eq!(prepared.stats.mega_path_count, OBJECT_COUNT + 1);
        assert_eq!(prepared.stats.mega_path_batch_count, 1);
        assert!(prepared.stats.path_vertices_repacked > 0);
        assert!(prepared.stats.path_vertices_repacked < old_vertex_count);
        assert!(prepared.stats.path_indices_repacked > 0);
        assert!(prepared.stats.path_indices_repacked < old_index_count);
        assert_eq!(prepared.path_vertex_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_vertex_dirty_ranges[0].start, old_vertex_count);
        assert_eq!(prepared.path_index_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_index_dirty_ranges[0].start, old_index_count);
        assert_eq!(prepared.mega_path_index_dirty_ranges.len(), 1);
        assert_eq!(
            prepared.mega_path_index_dirty_ranges[0].start,
            old_mega_index_count
        );
        assert_eq!(
            prepared.stats.mega_path_indices_repacked,
            prepared.mega_path_index_dirty_ranges[0].len()
        );
        assert!(prepared.stats.mega_path_indices_repacked < old_mega_index_count);
        assert_eq!(preparer.path_batch_vertex_ranges[0], first_vertex_range);
        assert_eq!(
            preparer.path_batch_vertex_ranges[OBJECT_COUNT / 2],
            middle_vertex_range
        );
        assert_eq!(
            preparer.path_batch_vertex_ranges[OBJECT_COUNT - 1],
            last_vertex_range
        );
        assert_eq!(preparer.path_batches[0].index_range, first_index_range);
        assert_eq!(
            preparer.path_batches[OBJECT_COUNT - 1].index_range,
            last_index_range
        );
    }

    #[test]
    fn structural_repeated_path_append_reuses_existing_geometry_without_repacking() {
        let mut original = object(
            1,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(-1.0, 0.0))
                    .line_to(Vec2::new(1.0, 0.0)),
            ),
        );
        original.style.fill = None;
        original.style.stroke = Some(Color::WHITE);
        original.style.stroke_width = 0.02;
        let mut frame = frame(vec![original.clone()]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        let old_vertex_count = preparer.path_vertices.len();
        let old_index_count = preparer.path_indices.len();

        original.id = ObjectId::new(2);
        original.transform.translation = Vec2::new(0.0, 1.0);
        frame.objects.push(original);
        frame.presences.push(true);
        frame.reveals.push(1.0);
        frame.morphs.push(0.0);
        frame.render_geometries.push(None);
        frame.render_transforms.push(None);
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::structural(vec![1], Vec::new()))
            .unwrap();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.geometry_cache_misses, 0);
        assert_eq!(prepared.stats.path_vertices_repacked, 0);
        assert_eq!(prepared.stats.path_indices_repacked, 0);
        assert_eq!(prepared.path_vertices.len(), old_vertex_count);
        assert_eq!(prepared.path_indices.len(), old_index_count);
        assert!(prepared.path_vertex_dirty_ranges.is_empty());
        assert!(prepared.path_index_dirty_ranges.is_empty());
        assert!(prepared.mega_path_index_dirty_ranges.is_empty());
        assert_eq!(prepared.path_batches.len(), 2);
        assert_eq!(
            prepared.path_batches[0].index_range,
            prepared.path_batches[1].index_range
        );
        assert!(matches!(
            prepared.render_batches.last().unwrap().primitive,
            RenderPrimitive::Path { batch: 1 }
        ));
    }

    #[test]
    fn repeated_paths_keep_true_instancing_instead_of_entering_mega_mesh() {
        const OBJECT_COUNT: usize = 2_000;
        let geometry = GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::new(-0.5, 0.0))
                .line_to(Vec2::new(0.5, 0.0)),
        );
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let mut state = object(index as u64, geometry.clone());
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.01;
                state
            })
            .collect();
        let frame = frame(objects);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.path_batches.len(), 1);
        assert!(prepared.mega_path_batches.is_empty());
        assert_eq!(prepared.stats.batch_count, 1);
        assert!(matches!(
            prepared.render_batches[0].primitive,
            RenderPrimitive::Path { batch: 0 }
        ));
    }

    #[test]
    fn unique_path_transform_update_rewrites_attributes_not_geometry() {
        let make_path = |id: u64, y: f32| {
            let mut state = object(
                id,
                GeometryRef::path(
                    VectorPath::new()
                        .move_to(Vec2::new(-0.5, y))
                        .line_to(Vec2::new(0.5, y)),
                ),
            );
            state.style.fill = None;
            state.style.stroke = Some(Color::WHITE);
            state.style.stroke_width = 0.01;
            state
        };
        let mut frame = frame(vec![make_path(1, 0.0), make_path(2, 0.2)]);
        let mut preparer = FramePreparer::new();
        let total_vertex_instances = preparer
            .prepare(&frame)
            .unwrap()
            .mega_path_vertex_instances
            .len();

        frame.objects[0].transform.translation = Vec2::new(1.25, -0.75);
        frame.objects[0].style.stroke = Some(Color::rgb(0.2, 0.8, 0.4));
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(prepared.stats.path_vertices_repacked, 0);
        assert_eq!(prepared.stats.path_indices_repacked, 0);
        assert!(!prepared.path_geometry_dirty);
        assert_eq!(prepared.mega_path_instance_dirty_ranges.len(), 1);
        let dirty = &prepared.mega_path_instance_dirty_ranges[0];
        assert!(!dirty.is_empty());
        assert!(dirty.len() < total_vertex_instances);
    }

    #[test]
    fn unique_path_replacement_dirties_only_its_geometry_chunks() {
        const OBJECT_COUNT: usize = 1_000;
        const REPLACED: usize = 500;
        let objects = (0..OBJECT_COUNT)
            .map(|index| {
                let y = index as f32 * 0.002;
                let mut state = object(
                    index as u64,
                    GeometryRef::path(
                        VectorPath::new()
                            .move_to(Vec2::new(-0.5, y))
                            .line_to(Vec2::new(0.5, y)),
                    ),
                );
                state.style.fill = None;
                state.style.stroke = Some(Color::WHITE);
                state.style.stroke_width = 0.01;
                state
            })
            .collect();
        let mut frame = frame(objects);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        let first_vertex_range = preparer.path_batch_vertex_ranges[0].clone();
        let last_vertex_range = preparer.path_batch_vertex_ranges[OBJECT_COUNT - 1].clone();
        let first_index_range = preparer.path_batches[0].index_range.clone();
        let last_index_range = preparer.path_batches[OBJECT_COUNT - 1].index_range.clone();
        let original_vertex_count = preparer.path_vertices.len();
        let original_index_count = preparer.path_indices.len();

        frame.objects[REPLACED].content = noon_core::ObjectContentRef::Geometry(GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::new(-0.5, 1.0))
                .cubic_to(
                    Vec2::new(-0.5, 2.0),
                    Vec2::new(0.5, 0.0),
                    Vec2::new(0.5, 1.0),
                )
                .cubic_to(
                    Vec2::new(0.5, 2.0),
                    Vec2::new(-0.5, 0.0),
                    Vec2::new(-0.5, 1.0),
                ),
        ));
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![REPLACED]))
            .unwrap();

        assert_eq!(prepared.path_vertex_dirty_ranges.len(), 1);
        assert_eq!(prepared.path_index_dirty_ranges.len(), 1);
        assert!(prepared.stats.path_vertices_repacked > 0);
        assert!(prepared.stats.path_indices_repacked > 0);
        assert!(prepared.stats.path_vertices_repacked < original_vertex_count);
        assert!(prepared.stats.path_indices_repacked < original_index_count);
        assert!(prepared.path_geometry_dirty);
        assert_eq!(prepared.stats.geometry_cache_misses, 1);
        assert_eq!(prepared.stats.mega_path_count, OBJECT_COUNT - 1);
        assert_eq!(prepared.stats.mega_path_batch_count, 2);
        assert_eq!(prepared.stats.mega_path_detached_count, 1);
        // The GPU consumes the canonical chunk iterator, not the obsolete
        // flat snapshot. Adjacent mega chunks coalesce at draw encoding.
        let ordered = prepared.ordered_render_batches().collect::<Vec<_>>();
        let pivot = ordered
            .iter()
            .position(|entry| {
                matches!(
                    entry.batch.primitive,
                    RenderPrimitive::Path { batch: REPLACED }
                )
            })
            .unwrap();
        assert!(pivot > 0 && pivot + 1 < ordered.len());
        assert!(ordered[..pivot]
            .iter()
            .all(|entry| matches!(entry.batch.primitive, RenderPrimitive::MegaPath { .. })));
        assert!(ordered[pivot + 1..]
            .iter()
            .all(|entry| matches!(entry.batch.primitive, RenderPrimitive::MegaPath { .. })));
        assert_eq!(prepared.stats.render_order_chunks_rebuilt, 1);
        assert!(prepared.stats.render_order_positions_visited <= 64);
        assert!(!prepared.mega_path_index_dirty);
        assert!(prepared.mega_path_instance_dirty_ranges.is_empty());
        assert!(prepared.stats.path_vertex_free_range_count > 0);
        assert!(prepared.stats.path_vertex_free_element_count > 0);
        assert!(prepared.stats.path_index_free_range_count > 0);
        assert!(prepared.stats.path_index_free_element_count > 0);
        assert_eq!(preparer.path_batch_vertex_ranges[0], first_vertex_range);
        assert_eq!(
            preparer.path_batch_vertex_ranges[OBJECT_COUNT - 1],
            last_vertex_range
        );
        assert_eq!(preparer.path_batches[0].index_range, first_index_range);
        assert_eq!(
            preparer.path_batches[OBJECT_COUNT - 1].index_range,
            last_index_range
        );

        let compacted = preparer.prepare(&frame).unwrap();
        assert_eq!(compacted.stats.path_vertex_free_range_count, 0);
        assert_eq!(compacted.stats.path_vertex_free_element_count, 0);
        assert_eq!(compacted.stats.path_index_free_range_count, 0);
        assert_eq!(compacted.stats.path_index_free_element_count, 0);
        assert_eq!(compacted.stats.mega_path_detached_count, 0);
        assert_eq!(compacted.stats.mega_path_count, OBJECT_COUNT);
        assert_eq!(compacted.stats.mega_path_batch_count, 1);
    }

    #[test]
    fn full_rebuild_repacks_transient_arena_after_unique_path_relocation() {
        let make_path = |id: u64, y: f32| {
            let mut state = object(
                id,
                GeometryRef::path(
                    VectorPath::new()
                        .move_to(Vec2::new(-0.5, y))
                        .line_to(Vec2::new(0.5, y)),
                ),
            );
            state.style.fill = None;
            state.style.stroke = Some(Color::WHITE);
            state.style.stroke_width = 0.02;
            state
        };
        let mut frame = frame(vec![make_path(1, 0.0), make_path(2, 0.5)]);
        let mut preparer = FramePreparer::for_individual_path_draws();
        preparer.prepare(&frame).unwrap();

        // This larger replacement cannot fit in the old second path range, so
        // the incremental path arena releases that range and appends a new one.
        frame.objects[1].content = noon_core::ObjectContentRef::Geometry(GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::new(-0.5, 0.5))
                .cubic_to(
                    Vec2::new(-0.5, 1.5),
                    Vec2::new(0.5, -0.5),
                    Vec2::new(0.5, 0.5),
                )
                .cubic_to(
                    Vec2::new(0.5, 1.5),
                    Vec2::new(-0.5, -0.5),
                    Vec2::new(-0.5, 0.5),
                ),
        ));
        let incremental = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        assert!(incremental.stats.path_vertices_repacked > 0);
        assert!(incremental.stats.path_indices_repacked > 0);

        let mut fresh = FramePreparer::for_individual_path_draws();
        let (expected_vertices, expected_indices) = {
            let expected = fresh.prepare(&frame).unwrap();
            (
                expected.path_vertices.to_vec(),
                expected.path_indices.to_vec(),
            )
        };
        let rebuilt = preparer.prepare(&frame).unwrap();

        assert_eq!(rebuilt.path_vertices, expected_vertices);
        assert_eq!(rebuilt.path_indices, expected_indices);
        assert!(rebuilt.stats.path_vertices_repacked > 0);
        assert!(rebuilt.stats.path_indices_repacked > 0);
    }

    #[test]
    fn path_arena_reuses_released_chunks_without_shifting_other_batches() {
        let make_path = |id: u64, y: f32| {
            let mut state = object(
                id,
                GeometryRef::path(
                    VectorPath::new()
                        .move_to(Vec2::new(-0.5, y))
                        .line_to(Vec2::new(0.5, y)),
                ),
            );
            state.style.fill = None;
            state.style.stroke = Some(Color::WHITE);
            state.style.stroke_width = 0.02;
            state
        };
        let mut frame = frame(vec![
            make_path(1, 0.0),
            make_path(2, 0.5),
            make_path(3, 1.0),
        ]);
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();

        frame.objects[1].content = noon_core::ObjectContentRef::Geometry(GeometryRef::path(
            VectorPath::new().move_to(Vec2::new(-1.0, 0.5)).cubic_to(
                Vec2::new(-0.5, 1.5),
                Vec2::new(0.5, -0.5),
                Vec2::new(1.0, 0.5),
            ),
        ));
        preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
            .unwrap();
        assert!(!preparer.path_vertex_free_ranges.is_empty());
        assert!(!preparer.path_index_free_ranges.is_empty());
        let arena_vertices_after_growth = preparer.path_vertices.len();
        let arena_indices_after_growth = preparer.path_indices.len();

        frame.objects[0].content = noon_core::ObjectContentRef::Geometry(GeometryRef::path(
            VectorPath::new()
                .move_to(Vec2::new(-0.25, 0.0))
                .line_to(Vec2::new(0.25, 0.0)),
        ));
        preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
            .unwrap();

        assert_eq!(preparer.path_vertices.len(), arena_vertices_after_growth);
        assert_eq!(preparer.path_indices.len(), arena_indices_after_growth);
    }

    #[test]
    fn stale_cache_pruning_preserves_packed_survivors_and_gpu_uploads() {
        const CACHE_LIMIT: usize = 256;
        const PINNED: usize = 300;
        let make_frame = |seed: usize, count: usize| {
            frame(
                (0..count)
                    .map(|index| {
                        let x = (seed + index) as f32;
                        let mut state = object(
                            index as u64,
                            GeometryRef::path(
                                VectorPath::new()
                                    .move_to(Vec2::new(x, 0.0))
                                    .line_to(Vec2::new(x + 0.5, 0.5)),
                            ),
                        );
                        state.style.fill = None;
                        state.style.stroke = Some(Color::WHITE);
                        state.style.stroke_width = 0.02;
                        state
                    })
                    .collect(),
            )
        };
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut renderer = GpuRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        let mut preparer = FramePreparer::for_individual_path_draws();
        preparer.set_path_mesh_cache_limit(CACHE_LIMIT);
        let stale = make_frame(0, CACHE_LIMIT);
        renderer.upload(&device, &queue, &preparer.prepare(&stale).unwrap());
        let mut active = make_frame(1000, PINNED);
        let cold = preparer.prepare(&active).unwrap();
        assert_eq!(cold.stats.geometry_cache_misses, PINNED);
        renderer.upload(&device, &queue, &cold);
        assert_eq!(preparer.cached_path_mesh_count(), CACHE_LIMIT + PINNED);

        active.morphs.fill(0.3);
        let warm = preparer.prepare(&active).unwrap();
        assert_eq!(warm.stats.geometry_cache_misses, 0);
        assert_eq!(warm.stats.path_vertices_repacked, 0);
        assert_eq!(warm.stats.path_indices_repacked, 0);
        assert!(warm.path_vertex_dirty_ranges.is_empty());
        assert!(warm.path_index_dirty_ranges.is_empty());
        let upload = renderer.upload(&device, &queue, &warm);
        assert_eq!(upload.bytes_uploaded, std::mem::size_of_val(warm.paths));
        assert_eq!(upload.buffer_reallocations, 0);
        assert_eq!(preparer.cached_path_mesh_count(), PINNED);

        // If a packed mesh actually disappears, cache compaction must invalidate
        // packed reuse even when all remaining geometry is already cached.
        active.objects[0].content = active.objects[1].content.clone();
        let changed = preparer.prepare(&active).unwrap();
        assert_eq!(changed.stats.geometry_cache_misses, 0);
        assert!(changed.stats.path_vertices_repacked > 0);
        assert!(changed.stats.path_indices_repacked > 0);
        let actual_vertices = changed.path_vertices.to_vec();
        let actual_indices = changed.path_indices.to_vec();
        let mut fresh = FramePreparer::for_individual_path_draws();
        let expected = fresh.prepare(&active).unwrap();
        assert_eq!(actual_vertices, expected.path_vertices);
        assert_eq!(actual_indices, expected.path_indices);
        assert_eq!(preparer.cached_path_mesh_count(), PINNED - 1);
    }

    #[test]
    fn individual_path_order_can_transition_from_one_draw_to_empty() {
        let mut path = object(
            1,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(-1.0, 0.0))
                    .line_to(Vec2::new(1.0, 0.0)),
            ),
        );
        path.style.fill = None;
        path.style.stroke = Some(Color::WHITE);
        path.style.stroke_width = 0.02;
        let frame = frame(vec![path]);
        let mut preparer = FramePreparer::for_individual_path_draws();
        preparer.set_painter_order(&frame, &[0]);
        let visible = preparer.prepare(&frame).unwrap();
        assert_eq!(visible.ordered_render_batches().count(), 1);
        let vertices = visible.path_vertices.to_vec();
        let indices = visible.path_indices.to_vec();

        preparer.set_painter_order_range(&frame, &[], 0..1);
        let empty = preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(0..1))
            .unwrap();

        assert_eq!(empty.ordered_render_batches().count(), 0);
        assert_eq!(empty.stats.batch_count, 0);
        assert_eq!(empty.stats.instances_repacked, 0);
        assert_eq!(empty.path_vertices, vertices);
        assert_eq!(empty.path_indices, indices);
        assert!(empty.path_vertex_dirty_ranges.is_empty());
        assert!(empty.path_index_dirty_ranges.is_empty());
    }

    #[test]
    fn mega_paths_never_coalesce_across_an_analytic_painter_boundary() {
        let mut first = object(
            1,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(-1.0, 0.0))
                    .line_to(Vec2::new(-0.25, 0.0)),
            ),
        );
        first.style.fill = None;
        first.style.stroke = Some(Color::WHITE);
        first.style.stroke_width = 0.02;
        let middle = object(2, GeometryRef::circle(0.5));
        let mut last = object(
            3,
            GeometryRef::path(
                VectorPath::new()
                    .move_to(Vec2::new(0.25, 0.0))
                    .line_to(Vec2::new(1.0, 0.0)),
            ),
        );
        last.style.fill = None;
        last.style.stroke = Some(Color::WHITE);
        last.style.stroke_width = 0.02;
        let frame = frame(vec![first, middle, last]);
        let mut preparer = FramePreparer::new();

        let prepared = preparer.prepare(&frame).unwrap();

        assert_eq!(prepared.render_batches.len(), 3);
        assert!(matches!(
            prepared.render_batches[0].primitive,
            RenderPrimitive::MegaPath { .. }
        ));
        assert_eq!(
            prepared.render_batches[1].primitive,
            RenderPrimitive::Circle
        );
        assert!(matches!(
            prepared.render_batches[2].primitive,
            RenderPrimitive::MegaPath { .. }
        ));
    }
}

#[cfg(test)]
mod structural_execution_delta_tests {
    use super::*;
    use noon_core::{GeometryRef, ObjectId, Style, Transform2D};

    fn circle(id: u64) -> FrameObjectState {
        FrameObjectState {
            fill_paint: None,
            draw_enabled: true,
            effects: None,
            spatial: None,
            z_index: 0.0,
            id: ObjectId::new(id),
            content: noon_core::ObjectContentRef::Geometry(GeometryRef::circle(0.1)),
            text_bounds: None,
            transform: Transform2D::IDENTITY,
            style: Style::default(),
            appearance: 1.0,
        }
    }

    #[test]
    fn removing_one_of_100k_objects_retires_one_packed_slot_without_rebuild() {
        let count = 100_000usize;
        let mut frame = FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: (0..count).map(|id| circle(id as u64)).collect(),
            presences: vec![true; count],
            reveals: vec![1.0; count],
            morphs: vec![0.0; count],
            render_geometries: vec![None; count],
            render_transforms: vec![None; count],
        };
        let mut preparer = FramePreparer::new();
        let initial = preparer.prepare(&frame).unwrap();
        assert_eq!(initial.stats.full_rebuilds, 1);
        frame.presences[10] = false;
        let changes = FrameChanges::structural(Vec::new(), vec![10]);
        let prepared = preparer.prepare_incremental(&frame, &changes).unwrap();
        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_retired, 1);
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert_eq!(prepared.circles.len(), count);
        assert_eq!(prepared.circle_dirty_ranges.len(), 1);
        assert_eq!(prepared.circle_dirty_ranges[0], 10..11);
        assert_eq!(prepared.circles[10].style.opacity, 0.0);
    }

    #[test]
    fn reentering_a_retired_non_tail_row_reuses_its_painter_slot_without_rebuild() {
        let mut frame = FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: (0..3).map(circle).collect(),
            presences: vec![true; 3],
            reveals: vec![1.0; 3],
            morphs: vec![0.0; 3],
            render_geometries: vec![None; 3],
            render_transforms: vec![None; 3],
        };
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();

        frame.presences[0] = false;
        preparer
            .prepare_incremental(&frame, &FrameChanges::structural(Vec::new(), vec![0]))
            .unwrap();
        frame.presences[0] = true;
        frame.objects[0].transform.translation.x = 2.0;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::structural(vec![0], Vec::new()))
            .unwrap();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(
            prepared.circle_ids,
            &[ObjectId::new(0), ObjectId::new(1), ObjectId::new(2)]
        );
        assert_eq!(prepared.circles[0].transform.translation, [2.0, 0.0]);
        assert_ne!(prepared.circles[0].style.opacity, 0.0);
        assert_eq!(prepared.circle_dirty_ranges.len(), 1);
        assert_eq!(prepared.circle_dirty_ranges[0], 0..1);
    }

    #[test]
    fn painter_reorder_rebuilds_only_draw_metadata() {
        let frame = FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: (0..4).map(circle).collect(),
            presences: vec![true; 4],
            reveals: vec![1.0; 4],
            morphs: vec![0.0; 4],
            render_geometries: vec![None; 4],
            render_transforms: vec![None; 4],
        };
        let mut preparer = FramePreparer::new();
        preparer.set_painter_order(&frame, &[0, 1, 2, 3]);
        preparer.prepare(&frame).unwrap();
        preparer.set_painter_order_range(&frame, &[0, 2, 1, 3], 1..3);

        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(1..3))
            .unwrap();

        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.instances_repacked, 0);
        assert_eq!(
            prepared.circle_ids,
            &[
                ObjectId::new(0),
                ObjectId::new(1),
                ObjectId::new(2),
                ObjectId::new(3)
            ]
        );
        assert_eq!(preparer.painter_order_indices, vec![0, 2, 1, 3]);
    }

    #[test]
    fn explicit_empty_painter_order_does_not_scan_tombstone_history() {
        const OBJECT_COUNT: usize = 10_000;
        let frame = FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: (0..OBJECT_COUNT).map(|id| circle(id as u64)).collect(),
            presences: vec![true; OBJECT_COUNT],
            reveals: vec![1.0; OBJECT_COUNT],
            morphs: vec![0.0; OBJECT_COUNT],
            render_geometries: vec![None; OBJECT_COUNT],
            render_transforms: vec![None; OBJECT_COUNT],
        };
        let mut preparer = FramePreparer::new();
        let last = u32::try_from(OBJECT_COUNT - 1).expect("test object count fits u32");
        preparer.set_painter_order(&frame, &[last]);
        let only_last = preparer.prepare(&frame).unwrap();
        assert_eq!(only_last.ordered_render_batches().count(), 1);
        let circles = only_last.circles.to_vec();

        preparer.set_painter_order_range(&frame, &[], 0..1);
        let empty = preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(0..1))
            .unwrap();

        assert_eq!(empty.ordered_render_batches().count(), 0);
        assert_eq!(empty.stats.batch_count, 0);
        assert_eq!(empty.stats.render_order_positions_visited, 0);
        assert_eq!(empty.stats.render_order_chunks_rebuilt, 0);
        assert_eq!(empty.stats.instances_repacked, 0);
        assert_eq!(empty.circles, circles);
        assert!(empty.circle_dirty_ranges.is_empty());
        assert!(empty.path_vertex_dirty_ranges.is_empty());
        assert!(empty.path_index_dirty_ranges.is_empty());
        assert!(empty.mega_path_index_dirty_ranges.is_empty());
    }

    #[test]
    fn appended_analytic_object_packs_only_the_new_slot() {
        let count = 10_000usize;
        let mut frame = FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects: (0..count).map(|id| circle(id as u64)).collect(),
            presences: vec![true; count],
            reveals: vec![1.0; count],
            morphs: vec![0.0; count],
            render_geometries: vec![None; count],
            render_transforms: vec![None; count],
        };
        let mut preparer = FramePreparer::new();
        preparer.prepare(&frame).unwrap();
        frame.objects.push(circle(count as u64));
        frame.presences.push(true);
        frame.reveals.push(1.0);
        frame.morphs.push(0.0);
        frame.render_geometries.push(None);
        frame.render_transforms.push(None);
        let changes = FrameChanges::structural(vec![count], Vec::new());
        let prepared = preparer.prepare_incremental(&frame, &changes).unwrap();
        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(prepared.stats.structural_slots_added, 1);
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.dirty_instance_count, 1);
        assert_eq!(prepared.circle_dirty_ranges.len(), 1);
        assert_eq!(prepared.circle_dirty_ranges[0], count..count + 1);
    }
}
