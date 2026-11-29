//! GPU-resident, sparsely packed screen tiles for single-sample analytic coverage.
//! Each draw captures both material color and fragment depth. One
//! fullscreen pass composites the contributing samples at each pixel.
use super::{
    create_buffer_with_data,
    visibility::{begin, Surface},
    visibility_plan::{Plan, TileCopy, TILE},
    GpuState, Layer, RasterImageGpuRenderer, SpatialGpuState,
};
use wgpu::{TextureFormat, TextureUsages as Usage};

#[derive(Debug)]
pub(super) struct Atlas {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    packed_color: wgpu::TextureView,
    packed_depth: wgpu::TextureView,
    headers: wgpu::Texture,
    copies: wgpu::Buffer,
    params: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    input: wgpu::BindGroup,
    packed: wgpu::BindGroup,
    blit: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    extent: [u32; 2],
}

fn texture(
    device: &wgpu::Device,
    format: TextureFormat,
    size: [u32; 2],
    usage: Usage,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Noon visibility tiles"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}
fn planes(device: &wgpu::Device, format: TextureFormat, size: [u32; 2]) -> [wgpu::TextureView; 2] {
    [format, TextureFormat::R32Uint].map(|f| {
        texture(
            device,
            f,
            size,
            Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
        )
        .create_view(&Default::default())
    })
}
fn group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    headers: &wgpu::Texture,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let head = headers.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Noon visibility tile inputs"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&head),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: params.as_entire_binding(),
            },
        ],
    })
}
fn capacity(device: &wgpu::Device, slots: u32) -> Option<[u32; 2]> {
    let limit = device.limits().max_texture_dimension_2d / TILE;
    let columns = ((f64::from(slots).sqrt().ceil() as u32).next_power_of_two()).min(limit);
    let rows = slots.div_ceil(columns).next_power_of_two();
    let bytes = u64::from(columns) * u64::from(rows) * u64::from(TILE * TILE) * 12;
    (rows <= limit && bytes <= device.limits().max_buffer_size)
        .then_some([columns * TILE, rows * TILE])
}
impl Atlas {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: TextureFormat,
        size: [u32; 2],
        extent: [u32; 2],
        data: &[TileCopy],
    ) -> Self {
        let texture_binding = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon packed translucent samples"),
            entries: &[
                texture_binding(0, wgpu::TextureSampleType::Float { filterable: false }),
                texture_binding(1, wgpu::TextureSampleType::Uint),
                texture_binding(2, wgpu::TextureSampleType::Uint),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noon packed transparency"),
            source: wgpu::ShaderSource::Wgsl(include_str!("visibility_atlas.wgsl").into()),
        });
        let instances = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<TileCopy>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0=>Uint32x2,1=>Uint32],
        })];
        let pipeline = |copy: bool| {
            let targets = [
                Some(wgpu::ColorTargetState {
                    format,
                    blend: (!copy).then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: TextureFormat::R32Uint,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if copy {
                    "Noon pack visible samples"
                } else {
                    "Noon resolve ordered samples"
                }),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(if copy { "copy_vertex" } else { "fullscreen" }),
                    buffers: if copy { &instances } else { &[] },
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if copy { "copy_pixel" } else { "resolve" }),
                    compilation_options: Default::default(),
                    targets: &targets[..if copy { 2 } else { 1 }],
                }),
                depth_stencil: None,
                multisample: Default::default(),
                primitive: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let [color, depth] = planes(device, format, size);
        let [packed_color, packed_depth] = planes(device, format, extent);
        let headers = texture(
            device,
            TextureFormat::Rg32Uint,
            size.map(|n| n.div_ceil(TILE)),
            Usage::TEXTURE_BINDING | Usage::COPY_DST,
        );
        let copies = create_buffer_with_data(
            device,
            queue,
            Some("Noon visibility tile copies"),
            bytemuck::cast_slice(data),
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );
        let params = create_buffer_with_data(
            device,
            queue,
            Some("Noon visibility atlas dimensions"),
            bytemuck::cast_slice(&[extent[0], extent[1], TILE, 0]),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let input = group(device, &layout, &color, &depth, &headers, &params);
        let packed = group(
            device,
            &layout,
            &packed_color,
            &packed_depth,
            &headers,
            &params,
        );
        Self {
            color,
            depth,
            packed_color,
            packed_depth,
            headers,
            copies,
            params,
            layout,
            input,
            packed,
            blit: pipeline(true),
            resolve: pipeline(false),
            extent,
        }
    }
    pub(super) fn update(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: TextureFormat,
        size: [u32; 2],
        plan: &Plan,
    ) -> usize {
        if plan.copies.is_empty() {
            *slot = None;
            return 0;
        }
        let Some(extent) = capacity(device, plan.copies.len() as u32) else {
            *slot = None;
            return 0;
        };
        let data = bytemuck::cast_slice(&plan.copies);
        let state = if let Some(state) = slot {
            if extent
                .into_iter()
                .zip(state.extent)
                .any(|(need, allocated)| need > allocated)
            {
                state.extent = std::array::from_fn(|i| extent[i].max(state.extent[i]));
                [state.packed_color, state.packed_depth] = planes(device, format, state.extent);
                queue.write_buffer(
                    &state.params,
                    0,
                    bytemuck::cast_slice(&[state.extent[0], state.extent[1], TILE, 0]),
                );
                state.packed = group(
                    device,
                    &state.layout,
                    &state.packed_color,
                    &state.packed_depth,
                    &state.headers,
                    &state.params,
                );
            }
            if state.copies.size() < data.len() as u64 {
                state.copies = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Noon visibility tile copies"),
                    size: (data.len() as u64).next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            queue.write_buffer(&state.copies, 0, data);
            state
        } else {
            slot.insert(Self::new(device, queue, format, size, extent, &plan.copies))
        };
        let headers = bytemuck::cast_slice(&plan.headers);
        queue.write_texture(
            state.headers.as_image_copy(),
            headers,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(state.headers.width() * 8),
                rows_per_image: None,
            },
            state.headers.size(),
        );
        data.len() + headers.len()
    }
}
fn begin_pair<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    planes: [&wgpu::TextureView; 2],
    load: wgpu::LoadOp<wgpu::Color>,
    scene_depth: Option<&wgpu::TextureView>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &planes.map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })
        }),
        depth_stencil_attachment: scene_depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}
impl SpatialGpuState {
    pub(super) fn encode_atlas(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        gpu: &GpuState,
        atlas: &Atlas,
        images: Option<&RasterImageGpuRenderer>,
        destination: Surface<'_>,
    ) -> usize {
        use wgpu::LoadOp::{Clear, Load};
        let mut calls = 0;
        for (group, range) in self
            .visibility_plan
            .groups
            .iter()
            .zip(&self.visibility_plan.runs)
        {
            {
                let mut pass = begin_pair(
                    encoder,
                    "Noon capture visible material samples",
                    [&atlas.color, &atlas.depth],
                    Clear(wgpu::Color::TRANSPARENT),
                    Some(destination.depth),
                );
                for atom in group {
                    calls += self.encode_batch(
                        &mut pass,
                        gpu,
                        images,
                        1,
                        &self.batches[atom.batch],
                        atom.range.clone(),
                        Layer::Capture,
                        &mut None,
                    );
                }
            }
            let mut pass = begin_pair(
                encoder,
                "Noon pack covered tiles",
                [&atlas.packed_color, &atlas.packed_depth],
                Load,
                None,
            );
            pass.set_pipeline(&atlas.blit);
            pass.set_bind_group(0, &atlas.input, &[]);
            pass.set_vertex_buffer(0, atlas.copies.slice(..));
            pass.draw(0..6, range.clone());
            calls += 1;
        }
        {
            let mut pass = begin(
                encoder,
                "Noon resolve translucent coverage",
                destination.color,
                None,
                Load,
                None,
            );
            pass.set_pipeline(&atlas.resolve);
            pass.set_bind_group(0, &atlas.packed, &[]);
            pass.draw(0..3, 0..1);
            calls += 1;
        }
        let mut pass = begin(
            encoder,
            "Noon fixed orientation overlays",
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
                    1,
                    noon_core::SemanticSpatialCompositionDomain::FixedOrientation,
                    None,
                )
                .0
    }
}
