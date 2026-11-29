//! Retained transparent triangles are partitioned in world space. Uncut triangles
//! draw from their original mesh; only newly clipped corners need vertex storage.
use super::{
    create_buffer_with_data, DepthDraw, Draw, GpuState, PipelineKind, ResidentMesh,
    SpatialPrepareError, StagedDraw, Vertex,
};
use noon_core::{
    GeometryResourceHandle, MeshResource, MeshTopology, SemanticCamera3D, SemanticWorldTransform3D,
};
use noon_geometry::TrianglePartition;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    ops::Range,
    sync::Arc,
};

#[derive(Clone, Debug)]
struct Source {
    handle: GeometryResourceHandle,
    mesh: Arc<MeshResource>,
    textured: bool,
    world: SemanticWorldTransform3D,
}
impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle && self.world == other.world && self.textured == other.textured
    }
}

#[derive(Clone, Debug)]
struct Piece {
    row: usize,
    range: Range<u32>,
    split: bool,
}

#[derive(Debug, Default)]
pub(super) struct Transparency {
    sources: BTreeMap<usize, Source>,
    tree: TrianglePartition,
    pieces: Vec<Piece>,
    split: Option<wgpu::Buffer>,
    uvs: Option<wgpu::Buffer>,
    order: Vec<usize>,
    draws: Vec<Piece>,
    camera: Option<SemanticCamera3D>,
}

pub(super) struct Prepared {
    sources: BTreeMap<usize, Source>,
    tree: TrianglePartition,
    pieces: Vec<Piece>,
    vertices: Vec<Vertex>,
    uvs: Vec<[f32; 2]>,
}

impl Transparency {
    pub(super) fn prepare(
        &self,
        staged: &[(usize, Option<StagedDraw>)],
        frame: &noon_runtime::FrameState,
        painter: &[u32],
        order_changed: bool,
        max_bytes: u64,
    ) -> Result<Option<Prepared>, SpatialPrepareError> {
        let mut sources = Cow::Borrowed(&self.sources);
        for (row, draw) in staged {
            let next = draw
                .as_ref()
                .filter(|d| {
                    d.transparent
                        && d.instance.color[3] > 0.
                        && d.stroke.is_none()
                        && d.mesh.topology() == MeshTopology::Triangles
                        && (!super::is_cairo(d.material)
                            || d.mesh
                                .cairo_appearance()
                                .is_some_and(|appearance| appearance.boundary_controls.is_none()))
                })
                .map(|d| Source {
                    handle: d.handle,
                    mesh: d.mesh.clone(),
                    textured: d.textured,
                    world: frame.objects[*row]
                        .world_transform()
                        .expect("compiled spatial mesh"),
                });
            if sources.get(row) != next.as_ref() {
                if let Some(source) = next {
                    sources.to_mut().insert(*row, source);
                } else {
                    sources.to_mut().remove(row);
                }
            }
        }
        if matches!(sources, Cow::Borrowed(_)) && (!order_changed || sources.is_empty()) {
            return Ok(None);
        }
        let sources = sources.into_owned();
        // Every split introduces at least one extra triangle. Bound the partition
        // before growing it, including scenes instancing the same mesh many times.
        let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX) / (3 * size_of::<Vertex>());
        let mut primitives = Vec::new();
        let mut triangles = Vec::new();
        let mut ranks = HashMap::new();
        for (rank, &slot) in painter.iter().enumerate() {
            if sources.contains_key(&(slot as usize)) {
                ranks.insert(slot as usize, rank);
            }
        }
        let mut rows: Vec<_> = sources.iter().collect();
        rows.sort_unstable_by_key(|&(&row, _)| (ranks.get(&row).copied().unwrap_or(row), row));
        for (&row, source) in rows {
            if source.mesh.indices().len() / 3 > limit - triangles.len() {
                return Err(SpatialPrepareError::BufferLimit);
            }
            for (i, &indices) in source.mesh.indices().as_chunks::<3>().0.iter().enumerate() {
                let mut tri = [[0.; 3]; 3];
                for (point, j) in tri.iter_mut().zip(indices) {
                    let p = source
                        .world
                        .transform_point(source.mesh.positions()[j as usize])
                        .ok_or(SpatialPrepareError::InvalidWorld(row))?;
                    *point = [p.x, p.y, p.z];
                }
                triangles.push(tri);
                primitives.push((row, i, indices));
            }
        }
        let tree =
            TrianglePartition::new(&triangles, limit).ok_or(SpatialPrepareError::BufferLimit)?;
        let mut vertices = Vec::new();
        let mut uvs = Vec::new();
        let need_uvs = sources.values().any(|s| s.textured);
        let mut pieces = Vec::with_capacity(tree.pieces().len());
        for piece in tree.pieces() {
            let (row, index, indices) = primitives[piece.primitive];
            let range = if let Some(polygon) = &piece.weights {
                let mesh = &sources[&row].mesh;
                let corners = indices.map(|i| {
                    let p = mesh.positions()[i as usize];
                    Vertex {
                        position: [p.x as f32, p.y as f32, p.z as f32],
                        normal: mesh
                            .normals()
                            .map_or([0.; 3], |n| noon_core::unit_mesh_normal(n[i as usize])),
                    }
                });
                let coordinates = indices.map(|i| {
                    if let Some(uvs) = mesh.uvs() {
                        return uvs[i as usize];
                    }
                    mesh.grid_cells().map_or([0.; 2], |[u, v]| {
                        let stride = v + 1;
                        [
                            (i / stride) as f32 / u as f32,
                            (i % stride) as f32 / v as f32,
                        ]
                    })
                });
                let start =
                    u32::try_from(vertices.len()).map_err(|_| SpatialPrepareError::BufferLimit)?;
                for j in 1..polygon.len() - 1 {
                    for &weights in [&polygon[0], &polygon[j], &polygon[j + 1]] {
                        if need_uvs {
                            uvs.push(blend(coordinates, weights));
                        }
                        vertices.push(Vertex {
                            position: blend(corners.map(|v| v.position), weights),
                            normal: blend(corners.map(|v| v.normal), weights),
                        });
                    }
                }
                let end =
                    u32::try_from(vertices.len()).map_err(|_| SpatialPrepareError::BufferLimit)?;
                if u64::from(end) * size_of::<Vertex>() as u64 > max_bytes {
                    return Err(SpatialPrepareError::BufferLimit);
                }
                start..end
            } else {
                let first =
                    u32::try_from(index * 3).map_err(|_| SpatialPrepareError::BufferLimit)?;
                first
                    ..first
                        .checked_add(3)
                        .ok_or(SpatialPrepareError::BufferLimit)?
            };
            pieces.push(Piece {
                row,
                range,
                split: piece.weights.is_some(),
            });
        }
        Ok(Some(Prepared {
            sources,
            tree,
            pieces,
            vertices,
            uvs,
        }))
    }

    pub(super) fn update(
        &mut self,
        prepared: Option<Prepared>,
        camera: Option<SemanticCamera3D>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> usize {
        let changed = prepared.is_some();
        let mut bytes = 0;
        if let Some(p) = prepared {
            for (slot, data, label) in [
                (
                    &mut self.split,
                    bytemuck::cast_slice(&p.vertices),
                    "Noon clipped translucent triangles",
                ),
                (
                    &mut self.uvs,
                    bytemuck::cast_slice(&p.uvs),
                    "Noon clipped mesh UVs",
                ),
            ] {
                bytes += data.len();
                if data.is_empty() {
                    *slot = None;
                } else if let Some(buffer) = slot.as_ref().filter(|b| b.size() >= data.len() as u64)
                {
                    queue.write_buffer(buffer, 0, data);
                } else {
                    *slot = Some(create_buffer_with_data(
                        device,
                        queue,
                        Some(label),
                        data,
                        wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    ));
                }
            }
            self.sources = p.sources;
            self.tree = p.tree;
            self.pieces = p.pieces;
        }
        if changed || camera != self.camera {
            self.camera = camera;
            self.draws.clear();
            if let Some(camera) = camera.filter(|_| !self.sources.is_empty()) {
                self.tree.back_to_front(camera, &mut self.order);
                for &index in &self.order {
                    let p = &self.pieces[index];
                    if let Some(last) = self.draws.last_mut().filter(|l| {
                        l.row == p.row && l.split == p.split && l.range.end == p.range.start
                    }) {
                        last.range.end = p.range.end;
                    } else {
                        self.draws.push(p.clone());
                    }
                }
            }
        }
        bytes
    }

    pub(super) fn covers(&self, order: &[super::DepthOrderEntry]) -> bool {
        !self.sources.is_empty()
            && self.sources.len() == order.len()
            && order.iter().all(|e| matches!(e.draw, DepthDraw::Mesh(_)))
    }

    pub(super) fn encode<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        gpu: &'a GpuState,
        meshes: &'a HashMap<GeometryResourceHandle, ResidentMesh>,
        rows: &BTreeMap<usize, Draw>,
        images: Option<&'a super::RasterImageGpuRenderer>,
        samples: u32,
    ) -> usize {
        pass.set_bind_group(0, &gpu.camera_group, &[]);
        pass.set_vertex_buffer(1, gpu.instances.slice(..));
        for p in &self.draws {
            let draw = &rows[&p.row];
            let mesh = &meshes[&draw.handle];
            if draw.textured {
                let uv = if p.split {
                    self.uvs.as_ref()
                } else {
                    mesh.uvs.as_ref()
                };
                if !gpu.bind_texture(pass, images, p.row, samples, true, uv) {
                    continue;
                }
            } else if super::is_cairo(draw.material) {
                pass.set_pipeline(
                    gpu.cairo
                        .as_ref()
                        .expect("Cairo pipelines")
                        .select(samples, PipelineKind::CairoMesh),
                );
                pass.set_bind_group(1, mesh.cairo.as_ref().expect("Cairo appearance"), &[]);
            } else {
                pass.set_pipeline(gpu.pipelines.select(samples, PipelineKind::BlendedMesh));
            }
            let id = draw.instance as u32;
            if p.split {
                pass.set_vertex_buffer(0, self.split.as_ref().unwrap().slice(..));
                pass.draw(p.range.clone(), id..id + 1);
            } else {
                let mesh = mesh.triangles.as_ref().unwrap();
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(p.range.clone(), 0, id..id + 1);
            }
        }
        self.draws.len()
    }
}

fn blend<const N: usize>(values: [[f32; N]; 3], weights: [f64; 3]) -> [f32; N] {
    std::array::from_fn(|i| {
        (f64::from(values[0][i]) * weights[0]
            + f64::from(values[1][i]) * weights[1]
            + f64::from(values[2][i]) * weights[2]) as f32
    })
}
