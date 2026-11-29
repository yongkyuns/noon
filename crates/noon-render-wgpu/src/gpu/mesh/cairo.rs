//! Optional retained Cairo endpoint-gradient data. Ordinary mesh vertices and
//! instances keep their existing layouts; one immutable uniform is shared by
//! every Cairo instance of the resource.

use super::{create_buffer_with_data, PipelineCache, PipelineKind, SpatialPrepareError};
use bytemuck::{Pod, Zeroable};
use noon_core::{CairoSurfaceAppearance, SemanticVec3};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Uniform {
    points_and_spans: [[f32; 4]; 6],
    // W is the sampled perimeter count.
    center: [f32; 4],
    // X and Y complete a depth plane through perimeter[0]. Z enables the proxy.
    proxy_plane: [u32; 4],
    perimeter: [[f32; 4]; 16],
}

impl Uniform {
    pub(super) fn lower(
        value: &CairoSurfaceAppearance,
        positions: &[SemanticVec3],
        vertices: &[super::Vertex],
        planar_proxy: Option<[u32; 2]>,
    ) -> Result<Self, SpatialPrepareError> {
        let center = if value.boundary_controls.is_some() {
            let [x, y, z] = vertices
                .first()
                .ok_or(SpatialPrepareError::UnrepresentableVertex)?
                .position;
            SemanticVec3::new(f64::from(x), f64::from(y), f64::from(z))
        } else {
            super::boundary::face_center(positions)
        };
        let mut perimeter = [[0.0; 4]; 16];
        let count = if value.boundary_controls.is_some() {
            let points = vertices
                .get(1..)
                .filter(|points| (3..=perimeter.len()).contains(&points.len()))
                .ok_or(SpatialPrepareError::UnrepresentableVertex)?;
            for (output, vertex) in perimeter.iter_mut().zip(points) {
                let [x, y, z] = vertex.position;
                *output = [x, y, z, 1.0];
            }
            points.len()
        } else {
            0
        };
        let result = Self {
            points_and_spans: [
                value.p0,
                value.p6,
                value.span_p3_p0,
                value.span_p12_p0,
                value.span_p9_p6,
                value.span_p3_p6,
            ]
            .map(|p| [p.x as f32, p.y as f32, p.z as f32, 0.0]),
            center: [
                center.x as f32,
                center.y as f32,
                center.z as f32,
                count as f32,
            ],
            proxy_plane: planar_proxy.map_or([0; 4], |[a, b]| [a, b, 1, 0]),
            perimeter,
        };
        if result
            .points_and_spans
            .iter()
            .flatten()
            .chain(result.center.iter())
            .chain(result.perimeter.iter().flatten())
            .all(|v| v.is_finite())
        {
            Ok(result)
        } else {
            Err(SpatialPrepareError::UnrepresentableVertex)
        }
    }
}

pub(super) struct PreparedCell {
    endpoints: [Uniform; 2],
    pub(super) count: u32,
}

#[derive(Debug)]
pub(super) struct ResidentCell {
    endpoints: [wgpu::BindGroup; 2],
    pub(super) count: u32,
}

impl PreparedCell {
    pub(super) fn new(
        cells: &[noon_core::CairoCellEndpoint; 2],
    ) -> Result<Self, SpatialPrepareError> {
        let controls = cells
            .each_ref()
            .map(|c| c.appearance.boundary_controls.expect("validated cell"));
        let segments = std::array::from_fn(|i| {
            (0..2)
                .map(|e| {
                    super::boundary::segment_count(
                        cells[e].positions[i],
                        Some(controls[e][i]),
                        cells[e].positions[(i + 1) % 4],
                    )
                })
                .max()
                .unwrap()
        });
        let endpoint = |e: usize| {
            let cell = &cells[e];
            let corners = cell.positions.map(|p| super::Vertex {
                position: [p.x as f32, p.y as f32, p.z as f32],
                normal: [0.; 3],
            });
            let fill =
                super::boundary::sampled_fill(&cell.positions, controls[e], &corners, segments)?;
            Uniform::lower(
                &cell.appearance,
                &cell.positions,
                &fill.vertices,
                fill.planar_proxy,
            )
        };
        Ok(Self {
            endpoints: [endpoint(0)?, endpoint(1)?],
            count: segments.iter().sum(),
        })
    }
    pub(super) fn retain(
        self,
        pipelines: &Pipelines,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> ResidentCell {
        ResidentCell {
            endpoints: self.endpoints.map(|v| pipelines.retain(device, queue, v)),
            count: self.count,
        }
    }
    pub(super) const BYTES: usize = size_of::<[Uniform; 2]>();
}

impl ResidentCell {
    pub(super) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        gpu: &'a super::GpuState,
        samples: u32,
        kind: PipelineKind,
        instance: u32,
    ) {
        let boundary = matches!(kind, PipelineKind::CairoMorphBoundary);
        self.draw_layer(
            pass,
            gpu,
            samples,
            kind,
            instance,
            super::Layer::Paint,
            0..self.count * if boundary { 6 } else { 3 },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_layer<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        gpu: &'a super::GpuState,
        samples: u32,
        kind: PipelineKind,
        instance: u32,
        layer: super::Layer,
        range: std::ops::Range<u32>,
    ) {
        let pipelines = gpu.cairo.as_ref().expect("resident Cairo cell");
        let boundary = matches!(kind, PipelineKind::CairoMorphBoundary);
        pass.set_pipeline(pipelines.morph(gpu).layer(samples, kind, layer));
        pass.set_bind_group(0, &gpu.camera_group, &[]);
        pass.set_bind_group(1, &self.endpoints[0], &[]);
        pass.set_bind_group(2, &self.endpoints[1], &[]);
        let instances = if boundary {
            gpu.stroke_instances.as_ref().expect("stroked cell")
        } else {
            &gpu.instances
        };
        pass.set_vertex_buffer(1, instances.slice(..));
        pass.draw(range, instance..instance + 1);
    }
}

#[derive(Debug)]
pub(super) struct Pipelines {
    appearance_layout: wgpu::BindGroupLayout,
    pub(super) variants: PipelineCache,
    morph: std::sync::OnceLock<PipelineCache>,
}

impl Pipelines {
    pub(super) fn new(
        device: &wgpu::Device,
        camera_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let appearance_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon retained Cairo face appearance"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noon Cairo face pipeline layout"),
            bind_group_layouts: &[Some(camera_layout), Some(&appearance_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noon retained Cairo face shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../lighting.wgsl"),
                    "\n",
                    include_str!("../layer.wgsl"),
                    include_str!("../mesh.wgsl"),
                    "\n",
                    include_str!("../spatial_math.wgsl"),
                    "\n",
                    include_str!("../cairo_lighting.wgsl"),
                    "\n",
                    include_str!("../../polygon_coverage.wgsl"),
                    "\n",
                    include_str!("cairo.wgsl")
                )
                .into(),
            ),
        });
        Self {
            morph: Default::default(),
            appearance_layout,
            variants: PipelineCache::new(device, layout, shader, format),
        }
    }

    fn morph(&self, gpu: &super::GpuState) -> &PipelineCache {
        self.morph.get_or_init(|| {
            let layout = gpu
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Noon paired Cairo cell"),
                    bind_group_layouts: &[
                        Some(&gpu.camera_layout),
                        Some(&self.appearance_layout),
                        Some(&self.appearance_layout),
                    ],
                    immediate_size: 0,
                });
            PipelineCache::new(
                &gpu.device,
                layout,
                self.variants.shader.clone(),
                gpu.format,
            )
        })
    }

    pub(super) fn retain(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        value: Uniform,
    ) -> wgpu::BindGroup {
        let buffer = create_buffer_with_data(
            device,
            queue,
            Some("Noon immutable Cairo face geometry"),
            bytemuck::bytes_of(&value),
            wgpu::BufferUsages::UNIFORM,
        );
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noon immutable Cairo face geometry"),
            layout: &self.appearance_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    pub(super) fn select(&self, sample_count: u32, kind: PipelineKind) -> &wgpu::RenderPipeline {
        self.variants.select(sample_count, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use noon_core::SemanticVec3;

    #[test]
    fn optional_appearance_has_a_bounded_uniform_and_checks_gpu_precision() {
        let mut value = CairoSurfaceAppearance {
            p0: SemanticVec3::ZERO,
            p6: SemanticVec3::new(1., 1., 0.),
            span_p3_p0: SemanticVec3::new(1., 0., 0.),
            span_p12_p0: SemanticVec3::new(0., 1., 0.),
            span_p9_p6: SemanticVec3::new(-1., 0., 0.),
            span_p3_p6: SemanticVec3::new(0., -1., 0.),
            boundary_controls: None,
        };
        assert_eq!(std::mem::size_of::<Uniform>(), 384);
        assert_eq!(std::mem::size_of::<super::super::Vertex>(), 24);
        assert_eq!(std::mem::size_of::<super::super::Instance>(), 128);
        let positions = [SemanticVec3::ZERO, SemanticVec3::new(1., 1., 0.)];
        let uniform = Uniform::lower(&value, &positions, &[], None).unwrap();
        assert_eq!(uniform.points_and_spans[1], [1., 1., 0., 0.]);
        value.boundary_controls = Some([[SemanticVec3::ZERO; 2]; 4]);
        assert_eq!(
            Uniform::lower(&value, &positions, &[], None),
            Err(SpatialPrepareError::UnrepresentableVertex)
        );
        value.boundary_controls = None;
        value.p6.x = f64::MAX;
        assert_eq!(
            Uniform::lower(&value, &positions, &[], None),
            Err(SpatialPrepareError::UnrepresentableVertex)
        );
    }
}
