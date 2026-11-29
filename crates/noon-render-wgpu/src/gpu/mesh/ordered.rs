//! One description of an ordered material draw for ordinary blending and visibility passes.
use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Debug)]
pub(super) enum Material {
    Fill(usize, PipelineKind),
    Stroke(usize, PipelineKind),
    Path(DrawId),
}

#[derive(Clone, Debug)]
pub(super) struct Batch {
    pub(super) material: Material,
    pub(super) range: Range<u32>,
    pub(super) step: u32,
}

impl Batch {
    pub(super) fn order_key(&self) -> (usize, u32, bool) {
        match self.material {
            Material::Path(id) => (id.row, id.item, false),
            Material::Fill(row, _) => (row, 0, false),
            Material::Stroke(row, _) => (row, 0, true),
        }
    }
}
impl SpatialGpuState {
    pub(super) fn ordered_batches(
        &self,
        split_coverage: bool,
        split_lines: bool,
        batches: &mut Vec<Batch>,
    ) {
        batches.clear();
        for entry in &self.depth_order {
            let index = match entry.draw {
                DepthDraw::Path(id) => {
                    batches.push(Batch {
                        material: Material::Path(id),
                        range: self.paths.depth_range(id),
                        step: 3,
                    });
                    continue;
                }
                DepthDraw::Mesh(index) => index,
            };
            let draw = &self.draws[&index];
            let mesh = &self.meshes[&draw.handle];
            if self.instances[draw.instance].color[3] > 0. {
                let fringe = split_coverage && !draw.transparent;
                let (kind, count, step) = if let Some(cell) = draw.cairo_morph() {
                    (
                        if fringe {
                            PipelineKind::CairoMorphFringe
                        } else {
                            PipelineKind::CairoMorph
                        },
                        cell.count * 3,
                        3,
                    )
                } else {
                    let kind = if draw.textured {
                        PipelineKind::BlendedTexture
                    } else if is_cairo(draw.material) {
                        if fringe {
                            PipelineKind::CairoFringe
                        } else {
                            PipelineKind::CairoMesh
                        }
                    } else {
                        PipelineKind::BlendedMesh
                    };
                    let n = mesh.triangles.as_ref().expect("mesh fill").index_count;
                    (kind, n, 3)
                };
                batches.push(Batch {
                    material: Material::Fill(index, kind),
                    range: 0..count,
                    step,
                });
            }
            if let Some(pen) = &draw.stroke {
                if pen.color[3] == 0. {
                    continue;
                }
                let (kind, count) = if let Some(cell) = draw.cairo_morph() {
                    (PipelineKind::CairoMorphBoundary, cell.count * 6)
                } else if let Some((_, count)) = &mesh.boundary {
                    (
                        if is_cairo(draw.material) {
                            PipelineKind::CairoBoundary
                        } else if split_lines && mesh.triangles.is_none() && pen.color[3] == 1. {
                            PipelineKind::BoundaryFringe
                        } else {
                            PipelineKind::Boundary
                        },
                        *count,
                    )
                } else {
                    continue;
                };
                if count > 0 {
                    batches.push(Batch {
                        material: Material::Stroke(index, kind),
                        range: 0..count,
                        step: 6,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_batch<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        gpu: &'a GpuState,
        images: Option<&'a RasterImageGpuRenderer>,
        samples: u32,
        batch: &Batch,
        range: Range<u32>,
        layer: Layer,
        path: &mut Option<super::super::spatial_path::PathPass>,
    ) -> usize {
        let (row, kind, stroke) = match batch.material {
            Material::Path(id) => {
                return self
                    .paths
                    .encode_layer(pass, id, samples, path, layer, range)
            }
            Material::Fill(row, kind) => (row, kind, false),
            Material::Stroke(row, kind) => (row, kind, true),
        };
        *path = None;
        let draw = &self.draws[&row];
        let mesh = &self.meshes[&draw.handle];
        let id = draw.instance as u32;
        if let Some(cell) = draw.cairo_morph() {
            cell.draw_layer(pass, gpu, samples, kind, id, layer, range);
            return 1;
        }
        if draw.textured && !stroke {
            if !gpu.bind_layer_texture(pass, images, row, samples, true, mesh.uvs.as_ref(), layer) {
                return 0;
            }
        } else if is_cairo(draw.material) {
            pass.set_pipeline(
                gpu.cairo
                    .as_ref()
                    .unwrap()
                    .variants
                    .layer(samples, kind, layer),
            );
            pass.set_bind_group(1, mesh.cairo.as_ref().unwrap(), &[]);
        } else {
            pass.set_pipeline(gpu.pipelines.layer(samples, kind, layer));
        }
        pass.set_bind_group(0, &gpu.camera_group, &[]);
        if stroke {
            pass.set_vertex_buffer(0, mesh.boundary.as_ref().unwrap().0.slice(..));
            pass.set_vertex_buffer(1, gpu.stroke_instances.as_ref().unwrap().slice(..));
            pass.draw(range, id..id + 1);
        } else {
            let triangles = mesh.triangles.as_ref().unwrap();
            pass.set_vertex_buffer(0, triangles.vertices.slice(..));
            pass.set_vertex_buffer(1, gpu.instances.slice(..));
            pass.set_index_buffer(triangles.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(range, 0, id..id + 1);
        }
        1
    }
}
