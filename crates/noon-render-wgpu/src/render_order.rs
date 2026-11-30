use std::{collections::HashSet, ops::Range};

use crate::{
    FramePreparer, MegaPathBatch, PathCoverage, PreparedFrame, PreparedRenderChunk, PreparedSlot,
    RenderStats, VisibleProjectionKey,
};
use noon_runtime::{FrameChanges, FrameState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderPrimitive {
    Circle,
    Rectangle,
    Line,
    /// Index into `PreparedFrame::path_batches` identifying the mesh/index range.
    Path {
        batch: usize,
    },
    /// Index into `PreparedFrame::mega_path_batches` for a painter-ordered
    /// packed draw containing one or more unique path meshes.
    MegaPath {
        batch: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderedRenderBatch {
    pub primitive: RenderPrimitive,
    pub instance_range: Range<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisibleRenderError {
    ColorProfile(crate::ColorProfileError),
    ObjectIndexOutOfRange { index: usize, objects: usize },
    DuplicateObjectIndex(usize),
}

/// Cumulative candidate-sized work used to derive geometry draw submissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisibleRenderProjectionStats {
    pub projections: u64,
    pub candidates_projected: u64,
    pub render_batches_projected: u64,
}

impl VisibleRenderProjectionStats {
    fn record(&mut self, candidates: usize, render_batches: usize) {
        self.projections = self.projections.saturating_add(1);
        self.candidates_projected = self.candidates_projected.saturating_add(candidates as u64);
        self.render_batches_projected = self
            .render_batches_projected
            .saturating_add(render_batches as u64);
    }
}

impl std::fmt::Display for VisibleRenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ColorProfile(error) => error.fmt(formatter),
            Self::ObjectIndexOutOfRange { index, objects } => write!(
                formatter,
                "visible render object index {index} is outside frame object count {objects}"
            ),
            Self::DuplicateObjectIndex(index) => {
                write!(formatter, "duplicate visible render object index {index}")
            }
        }
    }
}

impl std::error::Error for VisibleRenderError {}

impl FramePreparer {
    pub(crate) const RENDER_ORDER_CHUNK_SIZE: usize = 64;

    /// Install the runtime-derived painter permutation without relocating or
    /// re-realizing stable object slots. Callers need invoke this only for the
    /// initial frame or a publication carrying a painter-order change.
    pub fn set_painter_order(&mut self, frame: &FrameState, order: &[u32]) {
        debug_assert!(order
            .iter()
            .all(|&object_index| (object_index as usize) < frame.objects.len()));
        self.painter_order_indices.clear();
        self.painter_order_indices.extend_from_slice(order);
        self.painter_order_positions.clear();
        self.painter_order_positions
            .resize(frame.objects.len(), None);
        for (position, &index) in order.iter().enumerate() {
            self.painter_order_positions[index as usize] = Some(position);
        }
        self.painter_order_installed = true;
    }

    /// Return to storage order when a parent switches to compact scratch rows.
    pub(crate) fn clear_painter_order(&mut self) {
        self.painter_order_indices.clear();
        self.painter_order_positions.clear();
        self.painter_order_installed = false;
    }

    /// Update only the changed portion of the runtime-derived painter permutation.
    pub fn set_painter_order_range(
        &mut self,
        frame: &FrameState,
        order: &[u32],
        range: Range<usize>,
    ) {
        self.painter_order_installed = true;
        debug_assert!(range.start <= order.len());
        debug_assert!(order[range.start..range.end.min(order.len())]
            .iter()
            .all(|&object_index| (object_index as usize) < frame.objects.len()));
        let old_end = range.end.min(self.painter_order_indices.len());
        let new_end = range.end.min(order.len());
        self.painter_order_positions
            .resize(frame.objects.len(), None);
        for &index in &self.painter_order_indices[range.start.min(old_end)..old_end] {
            if let Some(position) = self.painter_order_positions.get_mut(index as usize) {
                *position = None;
            }
        }
        for (offset, &index) in order[range.start..new_end].iter().enumerate() {
            self.painter_order_positions[index as usize] = Some(range.start + offset);
        }
        self.painter_order_indices.splice(
            range.start.min(old_end)..old_end,
            order[range.start..new_end].iter().copied(),
        );
        debug_assert_eq!(self.painter_order_indices.len(), order.len());
    }
    /// Prepare one incremental frame while limiting ordered draw submission to the
    /// supplied retained-visibility candidates.
    ///
    /// `visible_object_indices` must already be in back-to-front painter order, as
    /// returned by the retained viewport query. The ordinary incremental preparation
    /// still updates packed instance and mesh caches for dirty objects; this method
    /// projects only candidate-sized draw descriptors while the canonical all-live
    /// painter batches remain untouched inside the retained preparer.
    pub fn prepare_incremental_visible<'a>(
        &'a mut self,
        frame: &FrameState,
        changes: &FrameChanges,
        visible_object_indices: &[usize],
    ) -> Result<PreparedFrame<'a>, VisibleRenderError> {
        crate::validate_color_profile(
            frame,
            changes,
            noon_core::ViewColorProfile::Compatibility,
            !self.initialized || self.color_profile != noon_core::ViewColorProfile::Compatibility,
        )
        .map_err(VisibleRenderError::ColorProfile)?;
        self.prepare_incremental_visible_with_color_profile(
            frame,
            changes,
            visible_object_indices,
            noon_core::ViewColorProfile::Compatibility,
        )
    }

    pub(crate) fn prepare_incremental_visible_with_color_profile<'a>(
        &'a mut self,
        frame: &FrameState,
        changes: &FrameChanges,
        visible_object_indices: &[usize],
        profile: noon_core::ViewColorProfile,
    ) -> Result<PreparedFrame<'a>, VisibleRenderError> {
        let mut seen = HashSet::with_capacity(visible_object_indices.len());
        for &object_index in visible_object_indices {
            if object_index >= frame.objects.len() {
                return Err(VisibleRenderError::ObjectIndexOutOfRange {
                    index: object_index,
                    objects: frame.objects.len(),
                });
            }
            if !seen.insert(object_index) {
                return Err(VisibleRenderError::DuplicateObjectIndex(object_index));
            }
        }

        self.visible_submission_slots = seen;
        let mut stats = self
            .prepare_with_color_profile(frame, changes, profile)
            .stats;

        if !self.visible_projection_matches(visible_object_indices) {
            self.visible_projection_key.clear();
            for &object_index in visible_object_indices {
                let slot = self.slots[object_index];
                let present = self.slot_presences[object_index];
                let (mega_path_segment, mega_path_detached) = match slot {
                    PreparedSlot::Path { batch, .. } => (
                        self.mega_path_segments.get(batch).cloned().flatten(),
                        self.mega_path_detached.get(batch).copied().unwrap_or(true),
                    ),
                    _ => (None, false),
                };
                self.visible_projection_key.push(VisibleProjectionKey {
                    object_index,
                    present,
                    slot,
                    mega_path_segment,
                    mega_path_detached,
                });
            }

            let mut raw_render_batches = std::mem::take(&mut self.visible_raw_render_batches);
            raw_render_batches.clear();
            for &object_index in visible_object_indices {
                if self.slot_presences[object_index] {
                    push_slot_batches(&mut raw_render_batches, self.slots[object_index]);
                }
            }
            let mut render_batches = std::mem::take(&mut self.visible_render_batches);
            let mut mega_path_batches = std::mem::take(&mut self.visible_mega_path_batches);
            project_mega_render_batches(
                self,
                &raw_render_batches,
                &mut render_batches,
                &mut mega_path_batches,
            );
            self.visible_raw_render_batches = raw_render_batches;
            self.visible_render_batches = render_batches;
            self.visible_mega_path_batches = mega_path_batches;
            self.visible_projection_ready = true;
            self.visible_projection_stats.record(
                visible_object_indices.len(),
                self.visible_render_batches.len(),
            );
        }

        stats.batch_count = self.visible_render_batches.len();
        stats.mega_path_count = self
            .visible_mega_path_batches
            .iter()
            .map(|batch| batch.path_count)
            .sum();
        stats.mega_path_batch_count = self.visible_mega_path_batches.len();

        Ok(projected_frame(
            self,
            &self.visible_render_batches,
            &self.visible_mega_path_batches,
            frame.time,
            stats,
        ))
    }

    /// Cumulative descriptor projection work. An unchanged candidate view whose
    /// exact slot/mega topology is unchanged reuses the prior projection.
    pub const fn visible_projection_stats(&self) -> VisibleRenderProjectionStats {
        self.visible_projection_stats
    }

    fn visible_projection_matches(&self, visible_object_indices: &[usize]) -> bool {
        self.visible_projection_ready
            && self.visible_projection_key.len() == visible_object_indices.len()
            && self
                .visible_projection_key
                .iter()
                .zip(visible_object_indices)
                .all(|(cached, &object_index)| {
                    if cached.object_index != object_index
                        || cached.present != self.slot_presences[object_index]
                        || cached.slot != self.slots[object_index]
                    {
                        return false;
                    }
                    match cached.slot {
                        PreparedSlot::Path { batch, .. } => {
                            cached.mega_path_segment
                                == self.mega_path_segments.get(batch).cloned().flatten()
                                && cached.mega_path_detached
                                    == self.mega_path_detached.get(batch).copied().unwrap_or(true)
                        }
                        _ => cached.mega_path_segment.is_none() && !cached.mega_path_detached,
                    }
                })
    }
}

impl FramePreparer {
    pub(crate) fn append_ordered_render_slot(&mut self, slot: PreparedSlot) {
        push_slot_batches(&mut self.render_batches, slot);
    }

    pub(crate) fn append_ordered_reveal_head(&mut self, line_index: usize) {
        push_batch(&mut self.render_batches, RenderPrimitive::Line, line_index);
    }

    pub(crate) fn rebuild_ordered_render_batches(&mut self) {
        self.render_batches.clear();

        if self.painter_order_installed {
            for &object_index in &self.painter_order_indices {
                if self
                    .slot_presences
                    .get(object_index as usize)
                    .copied()
                    .unwrap_or(false)
                {
                    if let Some(slot) = self.slots.get(object_index as usize).copied() {
                        push_slot_batches(&mut self.render_batches, slot);
                    }
                }
            }
            return;
        }

        // Low-level scratch frames without a runtime permutation use storage order.
        for (object_index, slot) in self.slots.iter().copied().enumerate() {
            if self.slot_presences[object_index] {
                push_slot_batches(&mut self.render_batches, slot);
            }
        }
    }

    /// Rebuild fixed-size painter partitions intersecting `range`.
    ///
    /// Stored batches stop at partition boundaries so an adjacent reorder remains
    /// proportional to its affected partition. The draw iterator lazily rejoins
    /// compatible boundary batches without touching immutable geometry or mega-path
    /// streams.
    pub(crate) fn rebuild_render_order_chunks(&mut self, range: Option<Range<usize>>) {
        let position_count = if self.painter_order_installed {
            self.painter_order_indices.len()
        } else {
            self.slots.len()
        };
        let chunk_count = position_count.div_ceil(Self::RENDER_ORDER_CHUNK_SIZE);
        let rebuild_all = range.is_none();
        if !rebuild_all && chunk_count < self.render_chunks.len() {
            for chunk in &self.render_chunks[chunk_count..] {
                self.render_order_batch_count -= chunk.render_batches.len();
                self.render_order_mega_batch_count -= chunk.mega_path_batches.len();
                self.render_order_mega_path_count -= chunk
                    .mega_path_batches
                    .iter()
                    .map(|batch| batch.path_count)
                    .sum::<usize>();
            }
            for &(ordinary, mega) in
                &self.render_chunk_boundary_merges[chunk_count.saturating_sub(1)..]
            {
                self.render_order_boundary_merge_count -= usize::from(ordinary);
                self.render_order_mega_boundary_merge_count -= usize::from(mega);
            }
        }
        self.render_chunks
            .resize_with(chunk_count, PreparedRenderChunk::default);
        self.render_chunks.truncate(chunk_count);
        self.render_chunk_boundary_merges
            .resize(chunk_count.saturating_sub(1), (false, false));
        if position_count == 0 {
            self.render_chunks_active = range.is_some();
            self.render_order_batch_count = 0;
            self.render_order_mega_batch_count = 0;
            self.render_order_mega_path_count = 0;
            self.render_order_boundary_merge_count = 0;
            self.render_order_mega_boundary_merge_count = 0;
            return;
        }

        let activate_chunks = range.is_some();
        let affected = range.unwrap_or(0..position_count);
        let first_chunk = affected.start.min(position_count - 1) / Self::RENDER_ORDER_CHUNK_SIZE;
        let last_position = affected.end.max(affected.start + 1).min(position_count) - 1;
        let last_chunk = last_position / Self::RENDER_ORDER_CHUNK_SIZE;
        if rebuild_all {
            self.render_order_batch_count = 0;
            self.render_order_mega_batch_count = 0;
            self.render_order_mega_path_count = 0;
            self.render_order_boundary_merge_count = 0;
            self.render_order_mega_boundary_merge_count = 0;
        }
        for chunk_index in first_chunk..=last_chunk {
            let start = chunk_index * Self::RENDER_ORDER_CHUNK_SIZE;
            let end = (start + Self::RENDER_ORDER_CHUNK_SIZE).min(position_count);
            let mut raw = Vec::with_capacity((end - start) * 2);
            for position in start..end {
                let object_index = self
                    .painter_order_indices
                    .get(position)
                    .map_or(position, |&index| index as usize);
                if self
                    .slot_presences
                    .get(object_index)
                    .copied()
                    .unwrap_or(false)
                {
                    if let Some(slot) = self.slots.get(object_index).copied() {
                        push_slot_batches(&mut raw, slot);
                    }
                }
            }
            let mut render_batches = Vec::new();
            let mut mega_path_batches = Vec::new();
            project_mega_render_batches(self, &raw, &mut render_batches, &mut mega_path_batches);
            if !rebuild_all {
                let old = &self.render_chunks[chunk_index];
                self.render_order_batch_count -= old.render_batches.len();
                self.render_order_mega_batch_count -= old.mega_path_batches.len();
                self.render_order_mega_path_count -= old
                    .mega_path_batches
                    .iter()
                    .map(|batch| batch.path_count)
                    .sum::<usize>();
            }
            self.render_order_batch_count += render_batches.len();
            self.render_order_mega_batch_count += mega_path_batches.len();
            self.render_order_mega_path_count += mega_path_batches
                .iter()
                .map(|batch| batch.path_count)
                .sum::<usize>();
            self.render_chunks[chunk_index] = PreparedRenderChunk {
                render_batches,
                mega_path_batches,
            };
            self.render_order_positions_visited += end - start;
            self.render_order_chunks_rebuilt += 1;
        }
        let first_boundary = first_chunk.saturating_sub(1);
        let last_boundary = last_chunk.min(chunk_count.saturating_sub(2));
        let has_boundary = chunk_count >= 2 && first_boundary <= last_boundary;
        if !rebuild_all && has_boundary {
            for boundary in first_boundary..=last_boundary {
                let (ordinary, mega) = self.render_chunk_boundary_merges[boundary];
                self.render_order_boundary_merge_count -= usize::from(ordinary);
                self.render_order_mega_boundary_merge_count -= usize::from(mega);
            }
        }
        if has_boundary {
            for boundary in first_boundary..=last_boundary {
                let merge = render_chunk_boundary_merge(
                    &self.render_chunks[boundary],
                    &self.render_chunks[boundary + 1],
                );
                self.render_chunk_boundary_merges[boundary] = merge;
                self.render_order_boundary_merge_count += usize::from(merge.0);
                self.render_order_mega_boundary_merge_count += usize::from(merge.1);
            }
        }
        if activate_chunks {
            self.render_chunks_active = true;
        }
    }
}

fn render_chunk_boundary_merge(
    left: &PreparedRenderChunk,
    right: &PreparedRenderChunk,
) -> (bool, bool) {
    let (Some(left_batch), Some(right_batch)) =
        (left.render_batches.last(), right.render_batches.first())
    else {
        return (false, false);
    };
    match (&left_batch.primitive, &right_batch.primitive) {
        (
            RenderPrimitive::MegaPath { batch: left_index },
            RenderPrimitive::MegaPath { batch: right_index },
        ) => {
            let left = &left.mega_path_batches[*left_index];
            let right = &right.mega_path_batches[*right_index];
            let merge =
                left.index_range.end == right.index_range.start && left.coverage == right.coverage;
            (merge, merge)
        }
        _ => {
            let merge = left_batch.primitive == right_batch.primitive
                && left_batch.instance_range.end == right_batch.instance_range.start;
            (merge, false)
        }
    }
}

fn project_mega_render_batches(
    preparer: &FramePreparer,
    ordered: &[OrderedRenderBatch],
    render_batches: &mut Vec<OrderedRenderBatch>,
    mega_path_batches: &mut Vec<MegaPathBatch>,
) {
    render_batches.clear();
    mega_path_batches.clear();
    let mut active_mega = None::<usize>;

    for ordered_batch in ordered.iter().cloned() {
        let RenderPrimitive::Path {
            batch: path_batch_index,
        } = ordered_batch.primitive
        else {
            active_mega = None;
            render_batches.push(ordered_batch);
            continue;
        };

        let segment = preparer
            .mega_path_segments
            .get(path_batch_index)
            .and_then(|segment| segment.as_ref())
            .filter(|_| !preparer.path_range_has_paint(&ordered_batch.instance_range))
            .filter(|_| {
                !preparer
                    .mega_path_detached
                    .get(path_batch_index)
                    .copied()
                    .unwrap_or(true)
            })
            .cloned();
        let Some(segment) = segment else {
            active_mega = None;
            render_batches.push(ordered_batch);
            continue;
        };

        if let Some(mega_index) = active_mega {
            let mega = &mut mega_path_batches[mega_index];
            if mega.index_range.end == segment.start
                && mega.coverage == preparer.path_batches[path_batch_index].coverage
            {
                mega.index_range.end = segment.end;
                mega.path_count += 1;
                let ordered = render_batches
                    .last_mut()
                    .expect("active visible mega batch must have an ordered batch");
                ordered.instance_range.end += 1;
                continue;
            }
        }

        let mega_index = mega_path_batches.len();
        mega_path_batches.push(MegaPathBatch {
            index_range: segment,
            path_count: 1,
            coverage: preparer.path_batches[path_batch_index].coverage,
        });
        render_batches.push(OrderedRenderBatch {
            primitive: RenderPrimitive::MegaPath { batch: mega_index },
            instance_range: 0..1,
        });
        active_mega = Some(mega_index);
    }
}

fn projected_frame<'a>(
    preparer: &'a FramePreparer,
    render_batches: &'a [OrderedRenderBatch],
    mega_path_batches: &'a [MegaPathBatch],
    time: f64,
    stats: RenderStats,
) -> PreparedFrame<'a> {
    PreparedFrame {
        color_profile: preparer.color_profile,
        fill_paints: &preparer.fill_paints,
        paint_changes: &preparer.paint_changes,
        paint_indices: &preparer.paint_indices,
        time,
        circle_ids: &preparer.circle_ids,
        circles: &preparer.circles,
        rectangle_ids: &preparer.rectangle_ids,
        rectangles: &preparer.rectangles,
        line_ids: &preparer.line_ids,
        lines: &preparer.lines,
        path_ids: &preparer.path_ids,
        paths: &preparer.paths,
        path_vertices: &preparer.path_vertices,
        path_indices: &preparer.path_indices,
        path_batches: &preparer.path_batches,
        path_mesh_cache: &preparer.path_mesh_cache,
        path_batch_cache_indices: &preparer.path_batch_cache_indices,
        mega_path_indices: &preparer.mega_path_indices,
        mega_path_vertex_instances: &preparer.mega_path_vertex_instances,
        mega_path_batches,
        render_batches,
        render_chunks: &[],
        render_chunks_active: false,
        unsupported: &preparer.unsupported,
        circle_dirty_ranges: &preparer.circle_dirty_ranges,
        rectangle_dirty_ranges: &preparer.rectangle_dirty_ranges,
        line_dirty_ranges: &preparer.line_dirty_ranges,
        path_dirty_ranges: &preparer.path_dirty_ranges,
        path_vertex_dirty_ranges: &preparer.path_vertex_dirty_ranges,
        path_index_dirty_ranges: &preparer.path_index_dirty_ranges,
        mega_path_instance_dirty_ranges: &preparer.mega_path_instance_dirty_ranges,
        mega_path_index_dirty_ranges: &preparer.mega_path_index_dirty_ranges,
        mega_path_index_dirty: preparer.mega_path_index_dirty,
        path_geometry_dirty: preparer.path_geometry_dirty,
        stats,
        slots: &preparer.slots,
        slot_presences: &preparer.slot_presences,
        complete_submission: false,
        submitted_source_slots: Some(&preparer.visible_submission_slots),
        zero_contribution: &preparer.zero_contribution,
        mega_path_offsets: &preparer.mega_path_offsets,
    }
}

/// Disposable index of zero-paint spans in one packed buffer. Source paint is
/// authoritative; only uploaded dirty rows update this cache. Coalesced spans
/// make an all-transparent batch O(log spans), not a per-frame instance scan.
#[derive(Debug, Default)]
pub(crate) struct ZeroContributionRanges {
    ranges: std::collections::BTreeMap<u32, u32>,
}

impl ZeroContributionRanges {
    pub(crate) fn set(&mut self, mut span: Range<u32>, zero: bool) {
        if span.is_empty() {
            return;
        }
        let previous = self
            .ranges
            .range(..=span.start)
            .next_back()
            .map(|(&a, &b)| (a, b));
        if zero {
            if let Some((start, end)) = previous {
                if end >= span.end {
                    return;
                }
                if end >= span.start {
                    self.ranges.remove(&start);
                    span.start = start;
                }
            }
            while let Some((&start, &end)) = self.ranges.range(span.start..).next() {
                if start > span.end {
                    break;
                }
                self.ranges.remove(&start);
                span.end = span.end.max(end);
            }
            self.ranges.insert(span.start, span.end);
        } else {
            if let Some((start, end)) =
                previous.filter(|&(start, end)| start < span.start && end > span.start)
            {
                *self
                    .ranges
                    .get_mut(&start)
                    .expect("retained preceding span") = span.start;
                if end > span.end {
                    self.ranges.insert(span.end, end);
                    return;
                }
            }
            while let Some((&start, &end)) = self.ranges.range(span.start..span.end).next() {
                self.ranges.remove(&start);
                if end > span.end {
                    self.ranges.insert(span.end, end);
                    break;
                }
            }
        }
    }

    fn visible_ranges(
        zero: Option<&Self>,
        span: Range<u32>,
    ) -> impl Iterator<Item = Range<u32>> + '_ {
        let mut cursor = span.start;
        let end = span.end;
        let start = zero
            .and_then(|zero| {
                zero.ranges
                    .range(..=cursor)
                    .next_back()
                    .map(|(&start, _)| start)
            })
            .unwrap_or(cursor);
        let mut ranges = zero
            .into_iter()
            .flat_map(move |zero| zero.ranges.range(start..end));
        std::iter::from_fn(move || {
            for (&start, &stop) in ranges.by_ref() {
                let visible_start = cursor;
                let visible_end = start.min(end);
                cursor = cursor.max(stop.min(end));
                if visible_start < visible_end {
                    return Some(visible_start..visible_end);
                }
            }
            let start = cursor;
            cursor = end;
            (start < end).then_some(start..end)
        })
    }
}

impl FramePreparer {
    /// Only already-dirty packed rows are visited. A clean frame does no work;
    /// opacity changes never erase source painter anchors or rebuild their order.
    pub(crate) fn sync_zero_contribution(&mut self) {
        for range in &self.circle_dirty_ranges {
            for index in range.clone() {
                self.zero_contribution[0].set(
                    packed_row_span(index),
                    !self.circles[index].style.may_contribute_color(),
                );
            }
        }
        for range in &self.rectangle_dirty_ranges {
            for index in range.clone() {
                self.zero_contribution[1].set(
                    packed_row_span(index),
                    !self.rectangles[index].style.may_contribute_color(),
                );
            }
        }
        for range in &self.line_dirty_ranges {
            for index in range.clone() {
                self.zero_contribution[2].set(
                    packed_row_span(index),
                    !self.lines[index].style.may_contribute_color(),
                );
            }
        }
        for range in &self.path_dirty_ranges {
            for index in range.clone() {
                self.zero_contribution[3].set(
                    packed_row_span(index),
                    !self.paths[index].may_contribute_color(),
                );
            }
        }
    }

    pub(crate) fn set_mega_zero_contribution(
        &mut self,
        range: Range<u32>,
        path: crate::PathInstance,
    ) {
        self.zero_contribution[4].set(range, !path.may_contribute_color());
    }
}

fn packed_row_span(index: usize) -> Range<u32> {
    u32::try_from(index).expect("packed instance index exceeds renderer limits")
        ..u32::try_from(index + 1).expect("packed instance count exceeds renderer limits")
}

impl PreparedFrame<'_> {
    /// Preserve source descriptors (including transient anchors), but submit
    /// only contributing instance spans at the shared GPU draw boundary.
    pub(crate) fn contributing_instance_ranges(
        &self,
        batch: &OrderedRenderBatch,
    ) -> impl Iterator<Item = Range<u32>> + '_ {
        let zero = match batch.primitive {
            RenderPrimitive::Circle => Some(&self.zero_contribution[0]),
            RenderPrimitive::Rectangle => Some(&self.zero_contribution[1]),
            RenderPrimitive::Line => Some(&self.zero_contribution[2]),
            RenderPrimitive::Path { .. } => Some(&self.zero_contribution[3]),
            // Packed mega draws are filtered in index units, below.
            RenderPrimitive::MegaPath { .. } => None,
        };
        ZeroContributionRanges::visible_ranges(zero, batch.instance_range.clone())
    }

    pub(crate) fn contributing_mega_index_ranges(
        &self,
        span: Range<u32>,
    ) -> impl Iterator<Item = (Range<u32>, usize)> + '_ {
        ZeroContributionRanges::visible_ranges(Some(&self.zero_contribution[4]), span).map(|span| {
            let start = self
                .mega_path_offsets
                .partition_point(|&offset| offset < span.start);
            let end = self
                .mega_path_offsets
                .partition_point(|&offset| offset < span.end);
            (span, end - start)
        })
    }
}

fn push_slot_batches(batches: &mut Vec<OrderedRenderBatch>, slot: PreparedSlot) {
    match slot {
        PreparedSlot::Absent | PreparedSlot::Unsupported(_) => {}
        PreparedSlot::Circle(index) => {
            push_batch(batches, RenderPrimitive::Circle, index);
        }
        PreparedSlot::Rectangle(index) => {
            push_batch(batches, RenderPrimitive::Rectangle, index);
        }
        PreparedSlot::Line(index) => {
            push_batch(batches, RenderPrimitive::Line, index);
        }
        PreparedSlot::Path {
            index,
            batch,
            reveal_head,
            ..
        } => {
            push_batch(batches, RenderPrimitive::Path { batch }, index);
            // The animated reveal head belongs to this object's painter
            // position and should sit immediately above its path body.
            if let Some(line_index) = reveal_head {
                push_batch(batches, RenderPrimitive::Line, line_index);
            }
        }
    }
}

fn push_batch(batches: &mut Vec<OrderedRenderBatch>, primitive: RenderPrimitive, index: usize) {
    let start = u32::try_from(index).expect("render instance count exceeds u32 limits");
    let end = start
        .checked_add(1)
        .expect("render instance count exceeds u32 limits");
    if let Some(last) = batches.last_mut() {
        if last.primitive == primitive && last.instance_range.end == start {
            last.instance_range.end = end;
            return;
        }
    }
    batches.push(OrderedRenderBatch {
        primitive,
        instance_range: start..end,
    });
}

#[cfg(test)]
mod tests {
    fn eligible_geometry_count(prepared: &PreparedFrame<'_>) -> usize {
        prepared
            .ordered_render_batches()
            .map(|ordered| {
                if let Some(mega) = ordered.mega_path_batch {
                    prepared
                        .contributing_mega_index_ranges(mega.index_range.clone())
                        .map(|(_, count)| count)
                        .sum::<usize>()
                } else {
                    prepared
                        .contributing_instance_ranges(ordered.batch)
                        .map(|range| range.len())
                        .sum::<usize>()
                }
            })
            .sum()
    }

    #[test]
    fn zero_contribution_keeps_camera_and_painter_anchors_without_order_rebuilds() {
        let mut frame = frame(
            (0..8192)
                .map(|id| object(id, GeometryRef::rectangle(14.222222, 8.0)))
                .collect(),
        );
        let camera = 4096;
        frame.objects[camera].style.opacity = 0.0;
        let mut preparer = FramePreparer::new();
        let cold = preparer.prepare(&frame).unwrap();
        assert_eq!(cold.rectangles.len(), 8192);
        assert_eq!(
            cold.observe_object(camera).unwrap().submission_membership,
            Some(false)
        );
        assert_eq!(
            cold.ordered_render_batches()
                .map(|b| b.batch.instance_range.len())
                .sum::<usize>(),
            8192
        );
        assert_eq!(eligible_geometry_count(&cold), 8191);
        for opacity in [0.25, 1.0, 0.0, f32::MIN_POSITIVE, 0.0] {
            frame.objects[camera].style.opacity = opacity;
            frame.objects[camera].transform.translation.x += 0.125;
            let prepared = preparer
                .prepare_incremental(&frame, &FrameChanges::objects(vec![camera]))
                .unwrap();
            assert_eq!(prepared.stats.full_rebuilds, 0);
            assert_eq!(prepared.stats.instances_repacked, 1);
            assert_eq!(prepared.stats.geometry_cache_misses, 0);
            assert_eq!(prepared.stats.render_order_positions_visited, 0);
            assert_eq!(prepared.stats.render_order_chunks_rebuilt, 0);
            assert_eq!(
                prepared
                    .observe_object(camera)
                    .unwrap()
                    .submission_membership,
                Some(opacity != 0.0)
            );
            assert_eq!(prepared.rectangles.len(), 8192);
            assert_eq!(prepared.rectangle_ids[camera], frame.objects[camera].id);
            assert_eq!(
                prepared.rectangles[camera].transform.translation[0],
                frame.objects[camera].transform.translation.x
            );
            assert_eq!(
                eligible_geometry_count(&prepared),
                8191 + usize::from(opacity != 0.0)
            );
            assert_eq!(
                prepared.zero_contribution[1].ranges.len(),
                usize::from(opacity == 0.0)
            );
        }
        let clean = preparer
            .prepare_incremental(&frame, &FrameChanges::default())
            .unwrap();
        assert_eq!(clean.stats.instances_repacked, 0);
        assert_eq!(clean.stats.render_order_positions_visited, 0);
        assert_eq!(clean.stats.render_order_chunks_rebuilt, 0);
        assert!(clean.rectangle_dirty_ranges.is_empty());
        assert!(frame.presences[camera]);
    }

    #[test]
    fn zero_contribution_is_exact_and_preserves_stroke_and_flag_semantics() {
        use noon_core::{Color, StrokeWidthMode};
        let mut state = object(0, GeometryRef::rectangle(2.0, 2.0));
        let mut preparer = FramePreparer::new();
        for (fill, stroke, opacity, expected) in [
            (None, None, 1.0, false),
            (Some(Color::rgba(1.0, 0.5, 0.3, 0.0)), None, 1.0, false),
            (None, Some(Color::WHITE), 1.0, true),
            (
                Some(Color::rgba(1.0, 1.0, 1.0, 0.0)),
                Some(Color::WHITE),
                1.0,
                true,
            ),
            (Some(Color::WHITE), Some(Color::WHITE), 0.0, false),
            (Some(Color::WHITE), None, -0.0, false),
            (Some(Color::WHITE), None, f32::MIN_POSITIVE, true),
            (
                Some(Color::rgba(1.0, 1.0, 1.0, f32::MIN_POSITIVE)),
                None,
                1.0,
                true,
            ),
            (None, None, f32::NAN, true),
            (Some(Color::rgba(f32::NAN, 0.0, 0.0, 0.0)), None, 0.0, true),
        ] {
            state.style.fill = fill;
            state.style.stroke = stroke;
            state.style.opacity = opacity;
            state.style.stroke_width = 0.1;
            state.style.stroke_width_mode = StrokeWidthMode::ScreenSpace;
            let prepared = preparer.prepare(&frame(vec![state.clone()])).unwrap();
            assert_eq!(
                eligible_geometry_count(&prepared) != 0,
                expected,
                "style: {:?}",
                state.style
            );
        }
    }

    #[test]
    fn background_only_path_eligibility_is_exact_local_and_shared_with_mega_paths() {
        use noon_core::{Color, Vec2, VectorPath};
        for individual in [false, true] {
            let mut state = object(
                0,
                GeometryRef::path(
                    VectorPath::new()
                        .move_to(Vec2::new(-0.5, 0.0))
                        .line_to(Vec2::new(0.5, 0.0)),
                ),
            );
            state.style.fill = None;
            state.style.stroke = None;
            state.style.stroke_width = 0.0;
            state.style.background_stroke = Some(Color::WHITE);
            state.style.background_stroke_width = 0.2;
            let mut frame = frame(vec![state]);
            let mut preparer = FramePreparer::new();
            preparer.individual_path_draws = individual;
            let prepared = preparer.prepare(&frame).unwrap();
            assert!(eligible_geometry_count(&prepared) > 0);
            let vertices = prepared.path_vertices.to_vec();
            let indices = prepared.mega_path_indices.to_vec();
            for opacity in [0.0, f32::MIN_POSITIVE, 0.3, 1.0, 0.0] {
                frame.objects[0].style.opacity = opacity;
                let prepared = preparer
                    .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
                    .unwrap();
                assert_eq!(eligible_geometry_count(&prepared) > 0, opacity != 0.0);
                assert_eq!(prepared.stats.full_rebuilds, 0);
                assert_eq!(prepared.stats.geometry_cache_misses, 0);
                assert_eq!(prepared.stats.render_order_positions_visited, 0);
                assert_eq!(prepared.path_vertices, vertices);
                assert_eq!(prepared.mega_path_indices, indices);
            }
        }
    }

    #[test]
    fn zero_contribution_appearance_restores_without_rebuilding_visibility_projection() {
        let mut frame = frame(vec![object(0, GeometryRef::rectangle(2.0, 2.0))]);
        let mut preparer = FramePreparer::new();
        for appearance in [0.0, 0.5, 1.0, 0.0, 1.0] {
            frame.objects[0].appearance = appearance;
            let prepared = preparer
                .prepare_incremental_visible(&frame, &FrameChanges::objects(vec![0]), &[0])
                .unwrap();
            assert_eq!(
                eligible_geometry_count(&prepared),
                usize::from(appearance != 0.0)
            );
            assert_eq!(prepared.rectangles.len(), 1);
            assert_eq!(
                prepared.observe_object(0).unwrap().submission_membership,
                None
            );
            assert_eq!(preparer.visible_projection_stats().projections, 1);
        }
    }

    #[test]
    fn zero_contribution_batched_holes_keep_painter_anchors_and_independent_rows() {
        let mut frame = frame(
            (0..5)
                .map(|id| object(id, GeometryRef::rectangle(2.0, 2.0)))
                .collect(),
        );
        frame.objects[1].style.opacity = 0.0;
        frame.objects[3].style.opacity = 0.0;
        let mut preparer = FramePreparer::new();
        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.render_batches[0].instance_range, 0..5);
        assert_eq!(
            prepared
                .contributing_instance_ranges(&prepared.render_batches[0])
                .collect::<Vec<_>>(),
            vec![0..1, 2..3, 4..5]
        );
        preparer.set_painter_order(&frame, &[4, 3, 2, 1, 0]);
        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.ordered_render_batches().count(), 5);
        let ranges = prepared
            .ordered_render_batches()
            .flat_map(|b| prepared.contributing_instance_ranges(b.batch))
            .collect::<Vec<_>>();
        assert_eq!(ranges, vec![4..5, 2..3, 0..1]);
    }

    #[test]
    fn zero_contribution_reveal_primitive_transitions_agree_with_fresh_preparation() {
        use noon_core::Color;
        let mut state = object(0, GeometryRef::rectangle(2.0, 1.0));
        state.style.stroke = Some(Color::WHITE);
        state.style.stroke_width = 0.1;
        let mut frame = frame(vec![state]);
        let mut preparer = FramePreparer::new();
        for (reveal, opacity) in [
            (1.0, 0.0),
            (0.25, 0.0),
            (0.5, 0.5),
            (1.0, 1.0),
            (1.0, 0.0),
            (0.75, 1.0),
        ] {
            frame.reveals[0] = reveal;
            frame.objects[0].style.opacity = opacity;
            let prepared = preparer
                .prepare_incremental(&frame, &FrameChanges::objects(vec![0]))
                .unwrap();
            let mut fresh = FramePreparer::new();
            let reference = fresh.prepare(&frame).unwrap();
            assert_eq!(
                prepared.observe_object(0).unwrap().primitive,
                reference.observe_object(0).unwrap().primitive
            );
            assert_eq!(
                prepared.observe_object(0).unwrap().submission_membership,
                Some(opacity != 0.0)
            );
            assert_eq!(
                eligible_geometry_count(&prepared),
                eligible_geometry_count(&reference)
            );
            assert!(frame.presences[0]);
        }
    }

    #[test]
    fn zero_contribution_interval_edits_match_dense_reference_and_coalesce() {
        let mut zero = ZeroContributionRanges::default();
        let mut expected = [false; 64];
        let mut seed = 0x1653_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..1000 {
            let a = next() as usize % 65;
            let b = next() as usize % 65;
            let hidden = next() & 1 != 0;
            let span = a.min(b)..a.max(b);
            expected[span.clone()].fill(hidden);
            zero.set(span.start as u32..span.end as u32, hidden);
            let mut previous_end = None;
            for (&start, &end) in &zero.ranges {
                assert!(start < end);
                assert!(previous_end.is_none_or(|previous| previous < start));
                previous_end = Some(end);
            }
            for query_start in [0, a.min(b), a.max(b), 64] {
                let query = query_start..64;
                let actual = ZeroContributionRanges::visible_ranges(
                    Some(&zero),
                    query.start as u32..query.end as u32,
                )
                .flatten()
                .map(|index| index as usize)
                .collect::<Vec<_>>();
                let reference = query.filter(|&index| !expected[index]).collect::<Vec<_>>();
                assert_eq!(actual, reference);
            }
        }
        let mut huge = ZeroContributionRanges::default();
        huge.set(100..2_000_000_000, true);
        huge.set(1000..2000, false);
        assert_eq!(huge.ranges.len(), 2);
        assert_eq!(
            ZeroContributionRanges::visible_ranges(Some(&huge), 0..u32::MAX).collect::<Vec<_>>(),
            vec![0..100, 1000..2000, 2_000_000_000..u32::MAX]
        );
    }

    #[test]
    fn zero_contribution_mega_paths_restore_append_and_reorder_without_mesh_rebuild() {
        use noon_core::{Color, Vec2, VectorPath};
        let path_object = |id| {
            let y = id as f32 * 0.02;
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
        let mut frame = frame((0..5).map(path_object).collect());
        frame.objects[1].style.opacity = 0.0;
        frame.objects[3].style.opacity = 0.0;
        let mut preparer = FramePreparer::new();
        let cold = preparer.prepare(&frame).unwrap();
        assert_eq!(cold.stats.mega_path_count, 5);
        assert_eq!(eligible_geometry_count(&cold), 3);
        let vertices = cold.path_vertices.to_vec();
        let indices = cold.mega_path_indices.to_vec();
        for opacity in [1.0, 0.0, 0.5] {
            frame.objects[1].style.opacity = opacity;
            let prepared = preparer
                .prepare_incremental(&frame, &FrameChanges::objects(vec![1]))
                .unwrap();
            assert_eq!(prepared.stats.full_rebuilds, 0);
            assert_eq!(prepared.stats.render_order_positions_visited, 0);
            assert_eq!(prepared.stats.geometry_cache_misses, 0);
            assert_eq!(
                eligible_geometry_count(&prepared),
                3 + usize::from(opacity != 0.0)
            );
            assert_eq!(prepared.path_vertices, vertices);
            assert_eq!(prepared.mega_path_indices, indices);
            assert!(prepared.mega_path_index_dirty_ranges.is_empty());
        }
        let mut appended = path_object(5);
        appended.style.opacity = 0.0;
        frame.objects.push(appended);
        frame.presences.push(true);
        frame.reveals.push(1.0);
        frame.morphs.push(0.0);
        frame.render_geometries.push(None);
        frame.render_transforms.push(None);
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::structural(vec![5], Vec::new()))
            .unwrap();
        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(eligible_geometry_count(&prepared), 4);
        assert_eq!(prepared.mega_path_offsets.len(), 6);
        frame.objects[5].style.opacity = 1.0;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::objects(vec![5]))
            .unwrap();
        assert_eq!(eligible_geometry_count(&prepared), 5);
        assert!(prepared.mega_path_index_dirty_ranges.is_empty());
        preparer.set_painter_order(&frame, &[5, 4, 3, 2, 1, 0]);
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::painter_order(0..6))
            .unwrap();
        assert_eq!(eligible_geometry_count(&prepared), 5);
        assert!(prepared.mega_path_index_dirty_ranges.is_empty());
        frame.presences[2] = false;
        let prepared = preparer
            .prepare_incremental(&frame, &FrameChanges::structural(Vec::new(), vec![2]))
            .unwrap();
        assert_eq!(eligible_geometry_count(&prepared), 4);
    }

    use noon_core::{GeometryRef, ObjectId, Style, Transform2D};
    use noon_runtime::{FrameObjectState, FrameState};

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
            transform: Transform2D::default(),
            style: Style::default(),
            appearance: 1.0,
        }
    }

    fn frame(objects: Vec<FrameObjectState>) -> FrameState {
        let count = objects.len();
        FrameState {
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
            time: 0.0,
            objects,
            presences: vec![true; count],
            reveals: vec![1.0; count],
            morphs: vec![0.0; count],
            render_geometries: vec![None; count],
            render_transforms: vec![None; count],
        }
    }

    #[test]
    fn mixed_analytic_primitives_keep_painter_order() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
            object(2, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(
            prepared.render_batches,
            &[
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Circle,
                    instance_range: 0..1,
                },
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Rectangle,
                    instance_range: 0..1,
                },
                OrderedRenderBatch {
                    primitive: RenderPrimitive::Circle,
                    instance_range: 1..2,
                },
            ]
        );
    }

    #[test]
    fn contiguous_same_type_instances_still_batch() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::circle(0.8)),
            object(2, GeometryRef::circle(0.6)),
        ]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(prepared.render_batches.len(), 1);
        assert_eq!(prepared.render_batches[0].instance_range, 0..3);
    }

    #[test]
    fn runtime_painter_order_preserves_instance_storage() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
            object(2, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();
        preparer.set_painter_order(&frame, &[1, 0, 2]);
        let prepared = preparer.prepare(&frame).unwrap();
        assert_eq!(
            prepared.render_batches[0].primitive,
            RenderPrimitive::Rectangle
        );
        assert_eq!(
            prepared.render_batches[1].primitive,
            RenderPrimitive::Circle
        );
        assert_eq!(prepared.render_batches[1].instance_range, 0..2);
    }

    #[test]
    fn visible_preparation_filters_draw_batches_without_repacking_storage() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
            object(2, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::all(), &[0, 2])
            .unwrap();

        assert_eq!(prepared.circles.len(), 2);
        assert_eq!(prepared.rectangles.len(), 1);
        assert_eq!(prepared.stats.instance_count, 3);
        assert_eq!(prepared.stats.batch_count, 1);
        assert_eq!(
            prepared.render_batches,
            &[OrderedRenderBatch {
                primitive: RenderPrimitive::Circle,
                instance_range: 0..2,
            }]
        );
    }

    #[test]
    fn visible_preparation_preserves_candidate_painter_order() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
            object(2, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::all(), &[1, 2])
            .unwrap();

        assert_eq!(prepared.render_batches.len(), 2);
        assert_eq!(
            prepared.render_batches[0].primitive,
            RenderPrimitive::Rectangle
        );
        assert_eq!(
            prepared.render_batches[1].primitive,
            RenderPrimitive::Circle
        );
        assert_eq!(prepared.render_batches[1].instance_range, 1..2);
    }

    #[test]
    fn empty_visibility_keeps_packed_instances_but_submits_no_draws() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
        ]);
        let mut preparer = FramePreparer::new();
        let prepared = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::all(), &[])
            .unwrap();

        assert_eq!(prepared.stats.instance_count, 2);
        assert_eq!(prepared.stats.batch_count, 0);
        assert!(prepared.render_batches.is_empty());
    }

    #[test]
    fn invalid_visibility_is_rejected_before_preparation() {
        let frame = frame(vec![object(0, GeometryRef::circle(1.0))]);
        let mut preparer = FramePreparer::new();

        assert!(matches!(
            preparer.prepare_incremental_visible(&frame, &FrameChanges::all(), &[1]),
            Err(VisibleRenderError::ObjectIndexOutOfRange {
                index: 1,
                objects: 1
            })
        ));
        assert!(matches!(
            preparer.prepare_incremental_visible(&frame, &FrameChanges::all(), &[0, 0]),
            Err(VisibleRenderError::DuplicateObjectIndex(0))
        ));
    }

    #[test]
    fn visibility_projection_does_not_poison_unculled_submission() {
        let frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
            object(2, GeometryRef::circle(0.5)),
        ]);
        let mut preparer = FramePreparer::new();

        let visible = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::all(), &[0])
            .unwrap();
        assert_eq!(visible.render_batches.len(), 1);
        assert_eq!(visible.stats.batch_count, 1);

        let full = preparer
            .prepare_incremental(&frame, &FrameChanges::default())
            .unwrap();
        assert_eq!(full.render_batches.len(), 3);
        assert_eq!(full.stats.batch_count, 3);
        assert_eq!(full.render_batches[0].primitive, RenderPrimitive::Circle);
        assert_eq!(full.render_batches[1].primitive, RenderPrimitive::Rectangle);
        assert_eq!(full.render_batches[2].primitive, RenderPrimitive::Circle);
    }

    #[test]
    fn unchanged_candidates_reuse_geometry_projection_across_clean_and_offscreen_changes() {
        let mut frame = frame(vec![
            object(0, GeometryRef::circle(1.0)),
            object(1, GeometryRef::rectangle(2.0, 2.0)),
        ]);
        let mut preparer = FramePreparer::new();

        preparer
            .prepare_incremental_visible(&frame, &FrameChanges::all(), &[0])
            .unwrap();
        let projected_once = preparer.visible_projection_stats();
        assert_eq!(projected_once.projections, 1);
        assert_eq!(projected_once.candidates_projected, 1);

        preparer
            .prepare_incremental_visible(&frame, &FrameChanges::default(), &[0])
            .unwrap();
        assert_eq!(preparer.visible_projection_stats(), projected_once);

        frame.objects[1].transform.translation = noon_core::Vec2::new(20.0, 0.0);
        let prepared = preparer
            .prepare_incremental_visible(&frame, &FrameChanges::objects(vec![1]), &[0])
            .unwrap();
        assert_eq!(prepared.stats.instances_repacked, 1);
        assert_eq!(prepared.stats.full_rebuilds, 0);
        assert_eq!(preparer.visible_projection_stats(), projected_once);

        frame.objects[0].content =
            noon_core::ObjectContentRef::Geometry(GeometryRef::rectangle(3.0, 3.0));
        {
            let prepared = preparer
                .prepare_incremental_visible(&frame, &FrameChanges::objects(vec![0]), &[0])
                .unwrap();
            assert_eq!(prepared.render_batches.len(), 1);
            assert_eq!(
                prepared.render_batches[0].primitive,
                RenderPrimitive::Rectangle
            );
        }
        assert_eq!(preparer.visible_projection_stats().projections, 2);
    }
}

/// Geometry source selected for one identity-free transient vector path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivedPathGeometrySource {
    /// Vertices and indices are publication-local and live in transient GPU buffers.
    Transient,
    /// Indices address the stable preparer's already-resident path geometry buffers.
    Retained,
}

/// Packed primitive kind for one identity-free derived display occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivedDisplayPrimitive {
    Circle,
    Rectangle,
    Line,
    Path {
        batch: usize,
        source: DerivedPathGeometrySource,
    },
}

/// One lookup row into the transient derived-instance buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedDerivedDisplaySlot {
    pub anchor_object_index: u32,
    pub anchor_side: noon_runtime::TransientAnchorSide,
    pub occurrence_index: u32,
    pub primitive: DerivedDisplayPrimitive,
    pub instance_index: usize,
}

/// Sparse painter descriptor for transient presentation.
///
/// New preparation emits only `Derived` rows. Stable ordering remains owned by the
/// retained `PreparedFrame`; `Stable` remains as a compatibility spelling for older
/// callers that may construct descriptors directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayPainterItem {
    Stable { object_index: u32 },
    Derived { occurrence_index: u32 },
}

/// Explicit transient-locality work counters. They deliberately exclude stable draw
/// traversal: that work is already owned by the retained prepared frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransientPresentationPrepareStats {
    pub occurrences_packed: usize,
    pub painter_positions_visited: usize,
    pub path_vertices_repacked: usize,
    pub path_indices_repacked: usize,
    pub resident_path_reuses: usize,
}

/// Transient packed geometry for one renderer publication.
///
/// These arrays deliberately contain no `ObjectId` side tables. `painter_items` is
/// sparse: it contains only transient insertions. The stable prepared frame keeps
/// canonical painter ordering and is never recopied merely because a transient row
/// changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreparedDerivedDisplay {
    pub circles: Vec<crate::CircleInstance>,
    pub rectangles: Vec<crate::RectangleInstance>,
    pub lines: Vec<crate::LineInstance>,
    pub paths: Vec<crate::PathInstance>,
    pub path_vertices: Vec<crate::PathVertex>,
    pub path_indices: Vec<u32>,
    pub path_batches: Vec<crate::PathBatch>,
    pub slots: Vec<PreparedDerivedDisplaySlot>,
    pub painter_items: Vec<DisplayPainterItem>,
    pub stats: TransientPresentationPrepareStats,
}

impl PreparedDerivedDisplay {
    /// Lookup is logarithmic because preparation sorts the identity-free occurrence
    /// index once. The hot draw path resolves all slots into one O(D) hash table and
    /// does not call this method per painter item.
    pub fn slot_for_occurrence(&self, occurrence_index: u32) -> Option<PreparedDerivedDisplaySlot> {
        self.slots
            .binary_search_by_key(&occurrence_index, |slot| slot.occurrence_index)
            .ok()
            .map(|index| self.slots[index])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivedDisplayRenderError {
    MissingAnchorInPainterOrder(u32),
    ZIndexDiffersFromAnchor(u32),
    DerivedObjectNotPresent(u32),
    UnsupportedContent(u32),
    UnsupportedGeometry(u32),
    UnsupportedPaint(u32),
}

impl std::fmt::Display for DerivedDisplayRenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::MissingAnchorInPainterOrder(anchor) => write!(
                formatter,
                "derived display anchor {anchor} is absent from the stable painter order"
            ),
            Self::ZIndexDiffersFromAnchor(occurrence) => write!(
                formatter,
                "derived display occurrence {occurrence} changes z-index relative to its source anchor"
            ),
            Self::DerivedObjectNotPresent(occurrence) => write!(
                formatter,
                "derived display occurrence {occurrence} is not present"
            ),
            Self::UnsupportedContent(occurrence) => write!(
                formatter,
                "derived display occurrence {occurrence} requires non-geometry content packing"
            ),
            Self::UnsupportedGeometry(occurrence) => write!(
                formatter,
                "derived display occurrence {occurrence} could not be prepared as transient geometry"
            ),
            Self::UnsupportedPaint(occurrence) => write!(
                formatter, "derived display occurrence {occurrence} requires continuous-paint packing"
            ),
        }
    }
}

impl std::error::Error for DerivedDisplayRenderError {}

/// Pack transient presentation rows without duplicating stable painter descriptors.
pub fn prepare_derived_display(
    publication: &noon_runtime::RendererPublication<'_>,
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    prepare_derived_display_inner(
        publication.frame(),
        publication.painter_order(),
        publication.transient_presentations(),
        None,
        None,
    )
}

/// Pack identity-free transient rows already recovered at a genuine transport
/// boundary. Stable painter order and the real source-anchor indices remain
/// authoritative; no stable renderer identity is allocated for the occurrences.
pub fn prepare_transient_presentation_rows(
    frame: &FrameState,
    painter_order: &[u32],
    presentations: &[noon_runtime::TransientPresentationOccurrence],
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    prepare_derived_display_inner(frame, painter_order, presentations, None, None)
}

pub(crate) fn prepare_transient_presentation_rows_cached(
    frame: &FrameState,
    painter_order: &[u32],
    presentations: &[noon_runtime::TransientPresentationOccurrence],
    path_preparer: &mut crate::FramePreparer,
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    prepare_derived_display_inner(
        frame,
        painter_order,
        presentations,
        None,
        Some(path_preparer),
    )
}

/// Prepare only transient occurrences whose real source anchor participates in this
/// viewport projection. Stable ordering stays resident in the prepared frame.
pub fn prepare_derived_display_visible(
    publication: &noon_runtime::RendererPublication<'_>,
    visible_object_indices: &[usize],
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    let visible = visible_object_indices
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    prepare_derived_display_inner(
        publication.frame(),
        publication.painter_order(),
        publication.transient_presentations(),
        Some(&visible),
        None,
    )
}

pub(crate) fn prepare_derived_display_visible_cached(
    publication: &noon_runtime::RendererPublication<'_>,
    visible_object_indices: &[usize],
    path_preparer: &mut crate::FramePreparer,
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    let visible = visible_object_indices
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    prepare_derived_display_inner(
        publication.frame(),
        publication.painter_order(),
        publication.transient_presentations(),
        Some(&visible),
        Some(path_preparer),
    )
}

fn prepare_derived_display_inner(
    frame: &FrameState,
    _painter_order: &[u32],
    transient_presentations: &[noon_runtime::TransientPresentationOccurrence],
    visible: Option<&std::collections::HashSet<usize>>,
    mut path_preparer: Option<&mut crate::FramePreparer>,
) -> Result<PreparedDerivedDisplay, DerivedDisplayRenderError> {
    let mut by_anchor =
        std::collections::BTreeMap::<u32, Vec<&noon_runtime::DerivedDisplayObject>>::new();
    for object in transient_presentations {
        if visible
            .is_some_and(|visible| !visible.contains(&(object.anchor_object_index() as usize)))
        {
            continue;
        }
        let anchor = object.anchor_object_index();
        let state = object.state();
        if state.z_index != frame.objects[anchor as usize].z_index {
            return Err(DerivedDisplayRenderError::ZIndexDiffersFromAnchor(
                object.occurrence_index(),
            ));
        }
        by_anchor.entry(anchor).or_default().push(object);
    }
    for objects in by_anchor.values_mut() {
        objects.sort_unstable_by_key(|object| (object.anchor_side(), object.occurrence_index()));
    }

    let mut prepared = PreparedDerivedDisplay::default();
    // RendererPublication validates source-anchor membership/presence before this
    // layer is entered. Re-scanning the stable painter permutation here would turn a
    // one-occurrence transient update into O(total scene) work, so preparation keeps
    // only the sparse anchor indices carried by the transient rows themselves.
    for objects in by_anchor.values() {
        for &object in objects {
            pack_derived_display_object(object, &mut prepared, path_preparer.as_deref_mut())?;
            prepared.painter_items.push(DisplayPainterItem::Derived {
                occurrence_index: object.occurrence_index(),
            });
            prepared.stats.occurrences_packed += 1;
        }
    }
    prepared
        .slots
        .sort_unstable_by_key(|slot| slot.occurrence_index);
    Ok(prepared)
}

fn pack_derived_display_object(
    object: &noon_runtime::DerivedDisplayObject,
    prepared: &mut PreparedDerivedDisplay,
    path_preparer: Option<&mut crate::FramePreparer>,
) -> Result<(), DerivedDisplayRenderError> {
    let state = object.state();
    let occurrence = object.occurrence_index();
    if state.fill_paint.is_some() {
        return Err(DerivedDisplayRenderError::UnsupportedPaint(occurrence));
    }
    if !state.presence {
        return Err(DerivedDisplayRenderError::DerivedObjectNotPresent(
            occurrence,
        ));
    }
    let geometry = state
        .effective_render_geometry()
        .ok_or(DerivedDisplayRenderError::UnsupportedContent(occurrence))?;
    let render_transform = state.effective_render_transform();
    let transform: crate::PackedTransform = render_transform.into();
    let style = pack_derived_display_style(state);
    let (primitive, instance_index) = match geometry {
        noon_core::GeometryRef::Circle { radius } => {
            let index = prepared.circles.len();
            prepared.circles.push(crate::CircleInstance {
                transform,
                style,
                radius: *radius,
                padding: [state.reveal.clamp(0.0, 1.0), 0.0, 0.0],
            });
            (DerivedDisplayPrimitive::Circle, index)
        }
        noon_core::GeometryRef::Rectangle { size } => {
            let index = prepared.rectangles.len();
            prepared.rectangles.push(crate::RectangleInstance {
                transform,
                style,
                size: [size.x, size.y],
                padding: [0.0; 2],
            });
            (DerivedDisplayPrimitive::Rectangle, index)
        }
        noon_core::GeometryRef::Line { start, end } => {
            let index = prepared.lines.len();
            let mut transform = transform;
            transform.padding = state.reveal.clamp(0.0, 1.0);
            let mut style = style;
            style.stroke_enabled |= match state.style.stroke_cap {
                noon_core::StrokeCap::Auto | noon_core::StrokeCap::Butt => 1 << 2,
                noon_core::StrokeCap::Round => 0,
                noon_core::StrokeCap::Square => 2 << 2,
            };
            prepared.lines.push(crate::LineInstance {
                transform,
                style,
                start: [start.x, start.y],
                end: [end.x, end.y],
            });
            (DerivedDisplayPrimitive::Line, index)
        }
        noon_core::GeometryRef::VectorPath(path) => {
            let owner = crate::sampled_morph::SampledMeshOwner::Derived {
                anchor: object.anchor_object_index(),
                occurrence,
            };
            if let Some(path_preparer) = path_preparer {
                let (cache_index, _) = path_preparer
                    .cache_path_mesh_at_progress(
                        path,
                        state.style,
                        render_transform,
                        owner,
                        state.morph,
                    )
                    .map_err(|_| DerivedDisplayRenderError::UnsupportedGeometry(occurrence))?;
                let resident_indices = path_preparer.path_mesh_cache[cache_index]
                    .resident
                    .as_ref()
                    .map(|resident| resident.indices.clone());
                if let Some(indices) = resident_indices {
                    prepared.stats.resident_path_reuses += 1;
                    let coverage =
                        crate::path_coverage(&path_preparer.path_mesh_cache[cache_index].mesh);
                    pack_derived_path_instance(
                        prepared,
                        indices,
                        state,
                        render_transform,
                        style,
                        DerivedPathGeometrySource::Retained,
                        coverage,
                    )
                } else {
                    let (mesh, _) = path_preparer
                        .cached_path_mesh(path, state.style, render_transform, owner, state.morph)
                        .map_err(|_| DerivedDisplayRenderError::UnsupportedGeometry(occurrence))?;
                    pack_derived_path_mesh(prepared, mesh, state, render_transform, style)
                }
            } else {
                let mesh = crate::sampled_morph::tessellate_path_at_progress(
                    path,
                    state.style,
                    render_transform,
                    state.morph,
                )
                .map_err(|_| DerivedDisplayRenderError::UnsupportedGeometry(occurrence))?;
                pack_derived_path_mesh(prepared, &mesh, state, render_transform, style)
            }
        }
        noon_core::GeometryRef::MeshMorph(_) | noon_core::GeometryRef::External(_) => {
            return Err(DerivedDisplayRenderError::UnsupportedGeometry(occurrence));
        }
    };
    prepared.slots.push(PreparedDerivedDisplaySlot {
        anchor_object_index: object.anchor_object_index(),
        anchor_side: object.anchor_side(),
        occurrence_index: occurrence,
        primitive,
        instance_index,
    });
    Ok(())
}

fn pack_derived_path_mesh(
    prepared: &mut PreparedDerivedDisplay,
    mesh: &noon_geometry::TessellatedPath,
    state: &noon_runtime::DerivedDisplayObjectState,
    render_transform: noon_core::Transform2D,
    style: crate::PackedStyle,
) -> (DerivedDisplayPrimitive, usize) {
    let vertex_start = u32::try_from(prepared.path_vertices.len())
        .expect("transient path vertex count exceeds renderer limits");
    let (packed_vertices, local_indices) = crate::pack_path_mesh(mesh);
    prepared.path_vertices.extend_from_slice(&packed_vertices);
    prepared.stats.path_vertices_repacked += packed_vertices.len();
    let index_start = u32::try_from(prepared.path_indices.len())
        .expect("transient path index count exceeds renderer limits");
    prepared
        .path_indices
        .extend(local_indices.iter().map(|index| {
            index
                .checked_add(vertex_start)
                .expect("transient path index exceeds renderer limits")
        }));
    prepared.stats.path_indices_repacked += local_indices.len();
    let index_end = u32::try_from(prepared.path_indices.len())
        .expect("transient path index count exceeds renderer limits");
    pack_derived_path_instance(
        prepared,
        index_start..index_end,
        state,
        render_transform,
        style,
        DerivedPathGeometrySource::Transient,
        crate::path_coverage(mesh),
    )
}

fn pack_derived_path_instance(
    prepared: &mut PreparedDerivedDisplay,
    index_range: Range<u32>,
    state: &noon_runtime::DerivedDisplayObjectState,
    render_transform: noon_core::Transform2D,
    style: crate::PackedStyle,
    source: DerivedPathGeometrySource,
    coverage: PathCoverage,
) -> (DerivedDisplayPrimitive, usize) {
    let index = prepared.paths.len();
    prepared.paths.push(crate::PathInstance {
        transform: crate::packed_path_transform(state.style, render_transform),
        style,
        path_params: [state.reveal.clamp(0.0, 1.0), state.morph.clamp(0.0, 1.0)],
        stroke_flow: crate::pack_stroke_flow(state.style),
        background_stroke: state
            .style
            .background_stroke
            .filter(|_| state.style.background_stroke_width > 0.0)
            .map(|color| [color.red, color.green, color.blue, color.alpha])
            .unwrap_or_default(),
    });
    let instance_start =
        u32::try_from(index).expect("transient path instance count exceeds renderer limits");
    let batch = prepared.path_batches.len();
    prepared.path_batches.push(crate::PathBatch {
        index_range,
        instance_range: instance_start..instance_start + 1,
        coverage,
    });
    (DerivedDisplayPrimitive::Path { batch, source }, index)
}

fn pack_derived_display_style(
    state: &noon_runtime::DerivedDisplayObjectState,
) -> crate::PackedStyle {
    let mut style: crate::PackedStyle = state.style.into();
    style.opacity *= state.appearance.clamp(0.0, 1.0);
    style
}

#[cfg(test)]
mod derived_display_tests {
    use noon_compile::{CompiledObject, CompiledScene};
    use noon_core::{GeometryRef, ObjectContentRef, ObjectId, Style, Transform2D, Vec2};
    use noon_runtime::{DerivedDisplayObject, DerivedDisplayObjectState, SceneInstance};

    use super::*;

    fn runtime(geometries: Vec<GeometryRef>) -> SceneInstance {
        let objects = geometries
            .into_iter()
            .enumerate()
            .map(|(index, geometry)| {
                CompiledObject::new(
                    ObjectId::new(index as u64 + 1),
                    geometry,
                    Transform2D::IDENTITY,
                    Style::default(),
                )
            })
            .collect();
        SceneInstance::new(CompiledScene::compile_objects(objects, &[]).unwrap())
    }

    fn state(geometry: GeometryRef) -> DerivedDisplayObjectState {
        DerivedDisplayObjectState {
            fill_paint: None,
            z_index: 0.0,
            content: ObjectContentRef::Geometry(geometry),
            text_bounds: None,
            transform: Transform2D::IDENTITY,
            style: Style::default(),
            appearance: 1.0,
            presence: true,
            reveal: 1.0,
            morph: 0.0,
            render_geometry: None,
            render_transform: None,
        }
    }

    #[test]
    fn derived_circle_is_packed_without_object_id_storage() {
        let mut runtime = runtime(vec![GeometryRef::circle(1.0)]);
        let mut derived_state = state(GeometryRef::circle(0.5));
        derived_state.appearance = 0.25;
        derived_state.reveal = 0.5;
        derived_state.transform.translation = Vec2::new(2.0, -1.0);
        let derived = [DerivedDisplayObject::new(0, 7, derived_state)];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();

        let prepared = prepare_derived_display(&publication).unwrap();
        assert_eq!(prepared.circles.len(), 1);
        assert_eq!(prepared.circles[0].transform.translation, [2.0, -1.0]);
        assert_eq!(prepared.circles[0].style.opacity, 0.25);
        assert_eq!(prepared.circles[0].padding[0], 0.5);
        assert_eq!(prepared.stats.occurrences_packed, 1);
        assert_eq!(
            prepared.slot_for_occurrence(7),
            Some(PreparedDerivedDisplaySlot {
                anchor_object_index: 0,
                anchor_side: noon_runtime::TransientAnchorSide::After,
                occurrence_index: 7,
                primitive: DerivedDisplayPrimitive::Circle,
                instance_index: 0,
            })
        );
    }

    #[test]
    fn painter_projection_keeps_only_sparse_transient_descriptors() {
        let mut runtime = runtime(vec![
            GeometryRef::circle(1.0),
            GeometryRef::rectangle(1.0, 1.0),
        ]);
        let derived = [
            DerivedDisplayObject::new(0, 4, state(GeometryRef::circle(0.4))),
            DerivedDisplayObject::new(0, 2, state(GeometryRef::circle(0.2))),
            DerivedDisplayObject::new(1, 8, state(GeometryRef::rectangle(0.5, 0.5))),
        ];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();

        let prepared = prepare_derived_display(&publication).unwrap();
        assert_eq!(
            prepared.painter_items,
            vec![
                DisplayPainterItem::Derived {
                    occurrence_index: 2
                },
                DisplayPainterItem::Derived {
                    occurrence_index: 4
                },
                DisplayPainterItem::Derived {
                    occurrence_index: 8
                },
            ]
        );
        assert_eq!(prepared.stats.painter_positions_visited, 0);
        assert_eq!(prepared.stats.occurrences_packed, 3);
    }

    #[test]
    fn transient_renderer_packs_nonresident_path_without_synthetic_id() {
        let mut runtime = runtime(vec![GeometryRef::circle(1.0)]);
        let path = noon_core::VectorPath::new()
            .move_to(Vec2::new(-0.5, -0.5))
            .line_to(Vec2::new(0.5, -0.5))
            .line_to(Vec2::new(0.0, 0.5))
            .close();
        let mut path_state = state(GeometryRef::path(path));
        path_state.style.fill = Some(noon_core::Color::WHITE);
        path_state.style.stroke = None;
        path_state.morph = 0.25;
        let derived = [DerivedDisplayObject::new(0, 3, path_state)];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();

        let prepared = prepare_derived_display(&publication).unwrap();
        assert_eq!(prepared.paths.len(), 1);
        assert!(!prepared.path_vertices.is_empty());
        assert!(!prepared.path_indices.is_empty());
        assert_eq!(prepared.path_batches.len(), 1);
        assert_eq!(prepared.paths[0].path_params, [1.0, 0.25]);
        assert_eq!(
            prepared.slot_for_occurrence(3),
            Some(PreparedDerivedDisplaySlot {
                anchor_object_index: 0,
                anchor_side: noon_runtime::TransientAnchorSide::After,
                occurrence_index: 3,
                primitive: DerivedDisplayPrimitive::Path {
                    batch: 0,
                    source: DerivedPathGeometrySource::Transient,
                },
                instance_index: 0,
            })
        );
    }

    #[test]
    fn cached_transient_path_reuses_resident_mesh_without_geometry_repack() {
        let path = noon_core::VectorPath::new()
            .move_to(Vec2::new(-1.0, -0.5))
            .line_to(Vec2::new(0.0, 0.75))
            .line_to(Vec2::new(1.0, -0.5))
            .close();
        let geometry = GeometryRef::path(path);
        let mut runtime = runtime(vec![geometry.clone()]);
        let derived = [DerivedDisplayObject::new(0, 7, state(geometry.clone()))];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();
        let mut preparer = crate::FramePreparer::for_individual_path_draws();
        preparer
            .preload_paths(&[crate::PathMeshPreload {
                geometry: &geometry,
                style: Style::default(),
                transform: Transform2D::IDENTITY,
            }])
            .unwrap();
        assert_eq!(preparer.path_mesh_cache_len(), 1);
        preparer.set_painter_order(publication.frame(), publication.painter_order());
        {
            let stable = preparer.prepare(publication.frame()).unwrap();
            assert_eq!(stable.stats.full_rebuilds, 1);
        }

        let first =
            prepare_derived_display_visible_cached(&publication, &[0], &mut preparer).unwrap();
        assert!(first.path_vertices.is_empty());
        assert!(first.path_indices.is_empty());
        assert_eq!(first.stats.path_vertices_repacked, 0);
        assert_eq!(first.stats.path_indices_repacked, 0);
        assert_eq!(first.stats.resident_path_reuses, 1);
        assert_eq!(first.stats.painter_positions_visited, 0);
        assert_eq!(
            first.slot_for_occurrence(7).unwrap().primitive,
            DerivedDisplayPrimitive::Path {
                batch: 0,
                source: DerivedPathGeometrySource::Retained,
            }
        );

        let second =
            prepare_derived_display_visible_cached(&publication, &[0], &mut preparer).unwrap();
        assert!(second.path_vertices.is_empty());
        assert!(second.path_indices.is_empty());
        assert_eq!(second.stats.resident_path_reuses, 1);
        assert_eq!(preparer.path_mesh_cache_len(), 1);

        let stable = preparer
            .prepare_incremental(publication.frame(), &noon_runtime::FrameChanges::default())
            .unwrap();
        assert_eq!(stable.stats.full_rebuilds, 0);
        assert_eq!(stable.stats.instances_repacked, 0);
        assert_eq!(stable.stats.geometry_cache_misses, 0);
    }

    #[test]
    fn single_transient_does_not_reconstruct_large_stable_painter_stream() {
        const STABLE_COUNT: usize = 20_000;
        let mut runtime = runtime(
            (0..STABLE_COUNT)
                .map(|_| GeometryRef::circle(1.0))
                .collect(),
        );
        let anchor = (STABLE_COUNT / 2) as u32;
        let derived = [DerivedDisplayObject::new(
            anchor,
            1,
            state(GeometryRef::circle(0.25)),
        )];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();

        let stateless = prepare_derived_display(&publication).unwrap();
        assert_eq!(stateless.stats.painter_positions_visited, 0);
        assert_eq!(stateless.stats.occurrences_packed, 1);
        assert_eq!(stateless.painter_items.len(), 1);

        let mut preparer = crate::FramePreparer::new();
        preparer.set_painter_order(publication.frame(), publication.painter_order());
        preparer.prepare(publication.frame()).unwrap();
        let cached =
            prepare_derived_display_visible_cached(&publication, &[anchor as usize], &mut preparer)
                .unwrap();
        assert_eq!(cached.stats.painter_positions_visited, 0);
        assert_eq!(cached.stats.occurrences_packed, 1);
        assert_eq!(cached.painter_items.len(), 1);
        assert_eq!(cached.slots.len(), 1);
    }

    #[test]
    fn occurrence_lookup_is_indexed_after_one_preparation_sort() {
        const COUNT: u32 = 4_096;
        let mut runtime = runtime(vec![GeometryRef::circle(1.0)]);
        let derived = (0..COUNT)
            .rev()
            .map(|occurrence| {
                DerivedDisplayObject::new(0, occurrence, state(GeometryRef::circle(0.25)))
            })
            .collect::<Vec<_>>();
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();
        let prepared = prepare_derived_display(&publication).unwrap();

        assert_eq!(prepared.slots.len(), COUNT as usize);
        for occurrence in 0..COUNT {
            assert_eq!(
                prepared
                    .slot_for_occurrence(occurrence)
                    .map(|slot| slot.occurrence_index),
                Some(occurrence)
            );
        }
    }

    #[test]
    fn painter_anchor_requires_source_z_index_and_stable_order_membership() {
        let mut runtime = runtime(vec![GeometryRef::circle(1.0)]);
        let mut different_z = state(GeometryRef::circle(0.5));
        different_z.z_index = 1.0;
        let derived = [DerivedDisplayObject::new(0, 9, different_z)];
        let publication = runtime
            .take_renderer_publication()
            .with_derived_display_objects(&derived)
            .unwrap();

        assert_eq!(
            prepare_derived_display(&publication).unwrap_err(),
            DerivedDisplayRenderError::ZIndexDiffersFromAnchor(9)
        );
    }
}
