//! Non-overlapping screen rectangles can share one temporary color/depth layer.
//! Bounds only cull work. The GPU computes every coverage and depth comparison.
use super::{
    ordered::{Batch, Material},
    SpatialGpuState,
};
use noon_core::SemanticVec3;
use std::ops::Range;

pub(super) const TILE: u32 = 16;

#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(super) struct TileCopy {
    pub(super) source: [u32; 2],
    pub(super) slot: u32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Rect {
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
}
impl Rect {
    fn full([right, bottom]: [u32; 2]) -> Self {
        Self {
            x: 0,
            y: 0,
            right,
            bottom,
        }
    }
    fn meets(self, other: Self) -> bool {
        self.x < other.right
            && other.x < self.right
            && self.y < other.bottom
            && other.y < self.bottom
    }
    pub(super) fn scissor(self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_scissor_rect(self.x, self.y, self.right - self.x, self.bottom - self.y);
    }
}
#[derive(Debug)]
pub(super) struct Atom {
    pub(super) batch: usize,
    pub(super) range: Range<u32>,
    pub(super) rect: Rect,
}
#[derive(Debug, Default)]
pub(super) struct Plan {
    pub(super) groups: Vec<Vec<Atom>>,
    pub(super) bounds: Vec<Option<Rect>>,
    pub(super) headers: Vec<[u32; 2]>,
    pub(super) copies: Vec<TileCopy>,
    pub(super) runs: Vec<Range<u32>>,
}
struct Projector {
    m: [f32; 16],
    size: [u32; 2],
    pad: f32,
}
impl Projector {
    fn new(camera: [f32; 16], world: [f32; 16], size: [u32; 2], pad: f32) -> Self {
        let m = std::array::from_fn(|i| {
            (0..4)
                .map(|k| camera[k * 4 + i % 4] * world[i / 4 * 4 + k])
                .sum()
        });
        Self { m, size, pad }
    }
    fn point(&self, p: SemanticVec3) -> Option<[f32; 2]> {
        let clip = |i: usize| {
            self.m[i] * p.x as f32
                + self.m[i + 4] * p.y as f32
                + self.m[i + 8] * p.z as f32
                + self.m[i + 12]
        };
        let w = clip(3);
        if !w.is_finite() || w <= 1e-6 {
            return None;
        }
        let xy =
            std::array::from_fn(|i| (1. + [1., -1.][i] * clip(i) / w) * 0.5 * self.size[i] as f32);
        xy.into_iter().all(f32::is_finite).then_some(xy)
    }
    fn rect(&self, points: impl IntoIterator<Item = SemanticVec3>) -> Option<Rect> {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for p in points {
            let Some(xy) = self.point(p) else {
                return Some(Rect::full(self.size));
            };
            for i in 0..2 {
                lo[i] = lo[i].min(xy[i]);
                hi[i] = hi[i].max(xy[i]);
            }
        }
        let lo: [u32; 2] =
            std::array::from_fn(|i| ((lo[i] - self.pad).floor() as u32).min(self.size[i]));
        let hi: [u32; 2] =
            std::array::from_fn(|i| ((hi[i] + self.pad).ceil() as u32).min(self.size[i]));
        (hi[0] > lo[0] && hi[1] > lo[1]).then_some(Rect {
            x: lo[0],
            y: lo[1],
            right: hi[0],
            bottom: hi[1],
        })
    }
    /// A simple quad fan shades each sample once if no expanded perimeter edge
    /// can cross its center. Bound the vertex shader's miter expansion by the
    /// adjacent turn angle; small, grazing and concave faces keep individual triangles.
    fn disjoint_fan(&self, points: &[SemanticVec3]) -> bool {
        let Ok(vertices) = <&[SemanticVec3; 5]>::try_from(points) else {
            return false;
        };
        let [Some(center), Some(a), Some(b), Some(c), Some(d)] = vertices.map(|p| self.point(p))
        else {
            return false;
        };
        let corners = [a, b, c, d];
        let mut edges = [[0.; 2]; 4];
        let mut side = 0.;
        let mut clearance = f32::INFINITY;
        for i in 0..4 {
            let [x, y] = corners[i];
            let [u, v] = corners[(i + 1) % 4];
            let len = (u - x).hypot(v - y);
            if len < 1e-4 {
                return false;
            }
            edges[i] = [(u - x) / len, (v - y) / len];
            let cross = edges[i][0] * (center[1] - y) - edges[i][1] * (center[0] - x);
            if i == 0 {
                side = cross.signum();
            }
            clearance = clearance.min(side * cross);
        }
        for i in 0..4 {
            let [x, y] = edges[i];
            let [u, v] = edges[(i + 1) % 4];
            if side * (x * v - y * u) <= 0. {
                return false;
            }
            let denominator = 1. + x * u + y * v;
            if denominator <= 0. || clearance <= 1.25 * (2. / denominator).sqrt() + 0.25 {
                return false;
            }
        }
        true
    }
}
impl Plan {
    pub(super) fn new(
        state: &SpatialGpuState,
        batches: &[Batch],
        matrix: [f32; 16],
        size: [u32; 2],
        camera: super::super::Camera2D,
        limits: &wgpu::Limits,
    ) -> Self {
        let mut plan = Self::default();
        let cols = size[0].div_ceil(TILE);
        let mut tiles = vec![Vec::<usize>::new(); (cols * size[1].div_ceil(TILE)) as usize];
        // Limit CPU tile records to the largest atlas this device could hold.
        // The original atoms also drive multisample composition when packed storage fills.
        let max_tiles = (limits.max_buffer_size / u64::from(TILE * TILE * 8))
            .min(u64::from(limits.max_texture_dimension_2d / TILE).pow(2));
        let mut tile_count = 0u64;
        let mut occupied = Vec::new();
        let mut sequence = 0usize;
        let pixel_scale =
            (size[0] as f32 / camera.world_size.x).max(size[1] as f32 / camera.world_size.y);
        for (index, batch) in batches.iter().enumerate() {
            let mut projected = None;
            let mut stroke_segments = None;
            let mut step = batch.step;
            let bounds = match batch.material {
                Material::Path(_) => Some(Rect::full(size)),
                Material::Fill(row, _) | Material::Stroke(row, _) => {
                    let draw = &state.draws[&row];
                    let pad = if matches!(batch.material, Material::Stroke(..)) {
                        draw.stroke.unwrap().normals[1][3] * 0.5 * pixel_scale + 3.
                    } else {
                        3.
                    };
                    let projector =
                        Projector::new(matrix, state.instances[draw.instance].world, size, pad);
                    let lo = draw.bounds.min;
                    let hi = draw.bounds.max;
                    let bounds = projector.rect((0..8).map(|i| {
                        SemanticVec3::new(
                            if i & 1 == 0 { lo.x } else { hi.x },
                            if i & 2 == 0 { lo.y } else { hi.y },
                            if i & 4 == 0 { lo.z } else { hi.z },
                        )
                    }));
                    if draw.morph.is_none() {
                        let resource = &state.meshes[&draw.handle];
                        match batch.material {
                            Material::Stroke(..) => {
                                let segments = resource.visibility_edges.get_or_init(|| {
                                    super::boundary::vertices(&draw.geometry)
                                        .expect("validated boundary")
                                        .as_chunks::<6>()
                                        .0
                                        .iter()
                                        .map(|e| e[0].endpoints())
                                        .collect()
                                });
                                stroke_segments = Some((projector, segments));
                            }
                            Material::Fill(..)
                                if draw
                                    .geometry
                                    .cairo_appearance()
                                    .is_none_or(|a| a.boundary_controls.is_none()) =>
                            {
                                projected = Some((projector, &draw.geometry));
                            }
                            Material::Fill(..) if batch.range.end == 12 => {
                                let fan = resource.visibility_fan.get_or_init(|| {
                                    super::boundary::fill_geometry(&draw.geometry)
                                        .expect("validated Cairo geometry")
                                        .vertices
                                        .iter()
                                        .map(|v| {
                                            let [x, y, z] = v.position.map(f64::from);
                                            SemanticVec3::new(x, y, z)
                                        })
                                        .collect()
                                });
                                if projector.disjoint_fan(fan) {
                                    step = batch.range.end;
                                }
                            }
                            _ => {}
                        }
                    }
                    bounds
                }
            };
            plan.bounds.push(bounds);
            let Some(whole) = bounds else { continue };
            for start in batch.range.clone().step_by(step as usize) {
                let end = (start + step).min(batch.range.end);
                let area = if let Some((projector, mesh)) = &projected {
                    projector.rect(
                        mesh.indices()[start as usize..end as usize]
                            .iter()
                            .map(|&i| mesh.positions()[i as usize]),
                    )
                } else if let Some((projector, segments)) = &stroke_segments {
                    projector.rect(segments[start as usize / 6].map(|p| {
                        let [x, y, z] = p.map(f64::from);
                        SemanticVec3::new(x, y, z)
                    }))
                } else {
                    Some(whole)
                };
                let Some(rect) = area else { continue };
                let atom = Atom {
                    batch: index,
                    range: start..end,
                    rect,
                };
                tile_count = tile_count.saturating_add(
                    u64::from(rect.bottom.div_ceil(TILE) - rect.y / TILE)
                        * u64::from(rect.right.div_ceil(TILE) - rect.x / TILE),
                );
                if tile_count > max_tiles {
                    tiles.clear();
                    plan.groups.push(vec![atom]);
                    continue;
                }
                sequence += 1;
                let overlap = || {
                    (rect.y / TILE..rect.bottom.div_ceil(TILE)).flat_map(|v| {
                        (rect.x / TILE..rect.right.div_ceil(TILE))
                            .map(move |u| (v * cols + u) as usize)
                    })
                };
                for tile in overlap() {
                    for &group in &tiles[tile] {
                        occupied[group] = sequence;
                    }
                }
                let group = occupied
                    .iter()
                    .position(|&at| at != sequence)
                    .unwrap_or(occupied.len());
                if group == plan.groups.len() {
                    plan.groups.push(Vec::new());
                    occupied.push(0);
                }
                plan.groups[group].push(atom);
                for tile in overlap() {
                    tiles[tile].push(group);
                }
            }
        }
        // Each tile lists its contributing groups in original painter order.
        // Pack only occupied tiles. Camera movement uploads integer placement
        // records; all scene vertices, materials and original textures stay resident.
        if tiles.is_empty() {
            return plan;
        }
        let mut copies = vec![Vec::new(); plan.groups.len()];
        let mut slot = 0;
        for (tile, entries) in tiles.into_iter().enumerate() {
            plan.headers.push([slot, entries.len() as u32]);
            for group in entries {
                copies[group].push(TileCopy {
                    source: [tile as u32 % cols * TILE, tile as u32 / cols * TILE],
                    slot,
                });
                slot += 1;
            }
        }
        for entries in copies {
            let start = plan.copies.len() as u32;
            plan.copies.extend(entries);
            plan.runs.push(start..plan.copies.len() as u32);
        }
        plan
    }
}
pub(super) fn candidates(plan: &Plan, rect: Rect) -> impl Iterator<Item = usize> + '_ {
    plan.bounds
        .iter()
        .enumerate()
        .filter_map(move |(i, r)| r.is_some_and(|b| rect.meets(b)).then_some(i))
}
