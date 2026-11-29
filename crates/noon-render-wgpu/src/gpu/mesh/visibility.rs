//! For materials whose coverage is evaluated in the fragment shader, isolate each
//! contribution with the original shaders and hardware sample depths. Source-over is
//! the sum of each premultiplied fragment multiplied by the transmission of every
//! closer fragment. Multiplication is commutative, including for cyclic overlaps.
use super::{depth, GpuState, Layer, RasterImageGpuRenderer, SpatialGpuState};

#[derive(Debug)]
pub(super) struct Targets {
    color: wgpu::TextureView,
    resolved: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    add: wgpu::RenderPipeline,
    input: wgpu::BindGroup,
}

impl Targets {
    pub(super) fn new(gpu: &GpuState, samples: u32) -> Self {
        let device = &gpu.device;
        let texture = |sample_count| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("Noon translucent layer"),
                    size: wgpu::Extent3d {
                        width: gpu.viewport[0],
                        height: gpu.viewport[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format: gpu.format,
                    usage: if sample_count == 1 {
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                    } else {
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                    },
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let color = texture(samples);
        let resolved = (samples != 1).then(|| texture(1));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon translucent layer input"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let input = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(resolved.as_ref().unwrap_or(&color)),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noon layer addition"),
            source: wgpu::ShaderSource::Wgsl(include_str!("visibility.wgsl").into()),
        });
        let sum = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let add = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Noon add visible translucent contribution"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("contribution"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: gpu.format,
                    blend: Some(wgpu::BlendState {
                        color: sum,
                        alpha: sum,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Self {
            color,
            resolved,
            depth: depth(device, gpu.viewport, samples),
            add,
            input,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Surface<'a> {
    pub color: &'a wgpu::TextureView,
    pub resolve: Option<&'a wgpu::TextureView>,
    pub depth: &'a wgpu::TextureView,
}

pub(super) fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    color: &wgpu::TextureView,
    resolve: Option<&wgpu::TextureView>,
    load: wgpu::LoadOp<wgpu::Color>,
    depth: Option<(&wgpu::TextureView, wgpu::LoadOp<f32>)>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            resolve_target: resolve,
            depth_slice: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: depth.map(|(view, load)| {
            wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }
        }),
        ..Default::default()
    })
}

impl SpatialGpuState {
    pub(super) fn encode_visibility(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        gpu: &GpuState,
        images: Option<&RasterImageGpuRenderer>,
        destination: Surface<'_>,
        samples: u32,
    ) -> usize {
        use wgpu::LoadOp::{Clear, Load};
        if samples == 1 {
            if let Some(atlas) = &gpu.atlas {
                return self.encode_atlas(encoder, gpu, atlas, images, destination);
            }
        }
        let buffers =
            gpu.visibility[usize::from(samples != 1)].get_or_init(|| Targets::new(gpu, samples));
        let mut calls = 0;
        // Attenuate the opaque background using its original depth.
        {
            let mut pass = begin(
                encoder,
                "Noon translucent background transmission",
                destination.color,
                None,
                Load,
                Some((destination.depth, Load)),
            );
            for batch in &self.batches {
                calls += self.encode_batch(
                    &mut pass,
                    gpu,
                    images,
                    samples,
                    batch,
                    batch.range.clone(),
                    Layer::Background,
                    &mut None,
                );
            }
        }
        for group in &self.visibility_plan.groups {
            // Targets with disjoint conservative bounds share isolated color and depth.
            {
                let mut pass = begin(
                    encoder,
                    "Noon isolate visible fragments",
                    &buffers.color,
                    None,
                    Clear(wgpu::Color::TRANSPARENT),
                    Some((destination.depth, Load)),
                );
                for target in group {
                    calls += self.encode_batch(
                        &mut pass,
                        gpu,
                        images,
                        samples,
                        &self.batches[target.batch],
                        target.range.clone(),
                        Layer::Paint,
                        &mut None,
                    );
                }
            }
            {
                let mut pass = begin(
                    encoder,
                    "Noon foreground transmission",
                    &buffers.color,
                    buffers.resolved.as_ref(),
                    Load,
                    Some((&buffers.depth, Clear(1.))),
                );
                for target in group {
                    calls += self.encode_batch(
                        &mut pass,
                        gpu,
                        images,
                        samples,
                        &self.batches[target.batch],
                        target.range.clone(),
                        Layer::Depth,
                        &mut None,
                    );
                }
                for target in group {
                    target.rect.scissor(&mut pass);
                    for j in super::visibility_plan::candidates(&self.visibility_plan, target.rect)
                    {
                        let batch = &self.batches[j];
                        if j == target.batch {
                            for (range, op) in [
                                (batch.range.start..target.range.start, Layer::Earlier),
                                (target.range.end..batch.range.end, Layer::Later),
                            ] {
                                if !range.is_empty() {
                                    calls += self.encode_batch(
                                        &mut pass, gpu, images, samples, batch, range, op,
                                        &mut None,
                                    );
                                }
                            }
                        } else {
                            calls += self.encode_batch(
                                &mut pass,
                                gpu,
                                images,
                                samples,
                                batch,
                                batch.range.clone(),
                                if j < target.batch {
                                    Layer::Earlier
                                } else {
                                    Layer::Later
                                },
                                &mut None,
                            );
                        }
                    }
                }
            }
            let mut pass = begin(
                encoder,
                "Noon add visible color",
                destination.color,
                None,
                Load,
                None,
            );
            pass.set_pipeline(&buffers.add);
            pass.set_bind_group(0, &buffers.input, &[]);
            pass.draw(0..3, 0..1);
            calls += 1;
        }
        let mut pass = begin(
            encoder,
            "Noon complete spatial layers",
            destination.color,
            destination.resolve,
            Load,
            Some((destination.depth, Load)),
        );
        calls
            + self
                .paths
                .encode(
                    &mut pass,
                    samples,
                    noon_core::SemanticSpatialCompositionDomain::FixedOrientation,
                    None,
                )
                .0
    }
}
