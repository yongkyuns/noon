//! A bounded display filter over consecutive sharp pictures. The source stays
//! in encoded SDR, and only the shutter taps are blended in linear light.

use super::Camera2D;

const FLOW_SCALE: u32 = 6;
const TARGET_BUDGET: u64 = 36 * 1024 * 1024;
const HISTORY_MAX_GAP_MS: f64 = 80.0;
// The shader can reproject camera motion only within this displacement.
const MAX_CAMERA_HISTORY_SHIFT: f32 = 64.0;
const MAX_ZOOM_STEP: f32 = 0.16;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MotionBlurUniform {
    camera: [f32; 4],
    strength: f32,
    _pad: [f32; 3],
}

const UNIFORM_SIZE: u64 = size_of::<MotionBlurUniform>() as u64;

#[derive(Debug)]
pub(super) struct PlaybackMotionBlur {
    size: [u32; 2],
    sharp: [wgpu::TextureView; 2],
    flow: wgpu::TextureView,
    parameters: wgpu::Buffer,
    flow_program: wgpu::RenderPipeline,
    blur_program: wgpu::RenderPipeline,
    copy_program: wgpu::RenderPipeline,
    flow_bindings: [wgpu::BindGroup; 2],
    blur_bindings: [wgpu::BindGroup; 2],
    current: usize,
    history: Option<(f64, f64, Camera2D)>,
    use_history: bool,
}

impl PlaybackMotionBlur {
    pub(super) fn supports_extent(size: [u32; 2]) -> bool {
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let flow_pixels =
            u64::from(size[0].div_ceil(FLOW_SCALE)) * u64::from(size[1].div_ceil(FLOW_SCALE));
        !size.contains(&0)
            && pixels.saturating_mul(8).saturating_add(flow_pixels * 4) <= TARGET_BUDGET
    }

    pub(super) fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        scene_format: wgpu::TextureFormat,
        target_format: wgpu::TextureFormat,
        decode_for_store: bool,
    ) -> Self {
        let sharp = std::array::from_fn(|_| target(device, size, scene_format));
        let flow = target(device, size.map(|n| n.div_ceil(FLOW_SCALE)), FORMAT);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Noon motion blur linear sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let parameters = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noon playback shutter parameters"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let textures = [
            texture_entry(0),
            texture_entry(1),
            texture_entry(2),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ];
        let parameter_layout = wgpu::BindGroupLayoutEntry {
            binding: 4,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(UNIFORM_SIZE),
            },
            count: None,
        };
        let flow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon motion estimation inputs"),
            entries: &[textures[0], textures[1], parameter_layout],
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon motion exposure inputs"),
            entries: &[
                textures[0],
                textures[1],
                textures[2],
                textures[3],
                parameter_layout,
            ],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("playback_motion_blur.wgsl"));
        let flow_program = program(device, &shader, &flow_layout, "estimate", FORMAT);
        let blur_program = program(
            device,
            &shader,
            &blur_layout,
            if decode_for_store {
                "blur_linear"
            } else {
                "blur_encoded"
            },
            target_format,
        );
        let copy_program = program(
            device,
            &shader,
            &blur_layout,
            if decode_for_store {
                "copy_linear"
            } else {
                "copy_encoded"
            },
            target_format,
        );
        let parameter_binding = wgpu::BindGroupEntry {
            binding: 4,
            resource: parameters.as_entire_binding(),
        };
        let flow_bindings = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Noon sharp picture pair"),
                layout: &flow_layout,
                entries: &[
                    binding(0, &sharp[i]),
                    binding(1, &sharp[1 - i]),
                    parameter_binding.clone(),
                ],
            })
        });
        let blur_bindings = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Noon directional shutter inputs"),
                layout: &blur_layout,
                entries: &[
                    binding(0, &sharp[i]),
                    binding(1, &sharp[1 - i]),
                    binding(2, &flow),
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    parameter_binding.clone(),
                ],
            })
        });
        Self {
            size,
            sharp,
            flow,
            parameters,
            flow_program,
            blur_program,
            copy_program,
            flow_bindings,
            blur_bindings,
            current: 0,
            history: None,
            use_history: false,
        }
    }

    pub(super) fn size(&self) -> [u32; 2] {
        self.size
    }

    pub(super) fn reset(&mut self) {
        self.history = None;
        self.use_history = false;
    }

    pub(super) fn begin_frame(
        &mut self,
        queue: &wgpu::Queue,
        now_ms: f64,
        authored_time: f64,
        camera: Camera2D,
        strength: f32,
    ) {
        self.current = 1 - self.current;
        self.use_history = false;
        let Some((prev_ms, prev_time, previous)) =
            self.history.replace((now_ms, authored_time, camera))
        else {
            return;
        };
        if now_ms <= prev_ms || now_ms - prev_ms > HISTORY_MAX_GAP_MS || authored_time < prev_time {
            return;
        }
        let motion = [
            (camera.center.x - previous.center.x) * self.size[0] as f32 / previous.world_size.x,
            (previous.center.y - camera.center.y) * self.size[1] as f32 / previous.world_size.y,
            camera.world_size.x / previous.world_size.x - 1.0,
            camera.world_size.y / previous.world_size.y - 1.0,
        ];
        let zoomed = camera.world_size != previous.world_size;
        // A zoom at a still authored time is a viewer magnification of the
        // same picture. A large zoom or pan may expose an unrelated picture.
        // In both cases the next sharp render is the new history anchor.
        if (zoomed && authored_time == prev_time)
            || !motion.iter().all(|value| value.is_finite())
            || motion[2].abs().max(motion[3].abs()) > MAX_ZOOM_STEP
            || (0..2).any(|i| {
                motion[i].abs() + motion[i + 2].abs() * self.size[i] as f32 * 0.5
                    > MAX_CAMERA_HISTORY_SHIFT
            })
        {
            return;
        }
        self.use_history = true;
        let parameters = MotionBlurUniform {
            camera: motion,
            strength,
            _pad: [0.0; 3],
        };
        queue.write_buffer(&self.parameters, 0, bytemuck::bytes_of(&parameters));
    }

    pub(super) fn scene_view(&self) -> &wgpu::TextureView {
        &self.sharp[self.current]
    }

    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if self.use_history {
            pass(
                encoder,
                &self.flow,
                &self.flow_program,
                &self.flow_bindings[self.current],
            );
        }
        let program = if self.use_history {
            &self.blur_program
        } else {
            &self.copy_program
        };
        pass(encoder, view, program, &self.blur_bindings[self.current]);
    }
}

fn target(device: &wgpu::Device, size: [u32; 2], format: wgpu::TextureFormat) -> wgpu::TextureView {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    #[cfg(test)]
    let usage = usage | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC;
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Noon playback motion blur attachment"),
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
        .create_view(&Default::default())
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn binding(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn program(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    fragment: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Noon playback motion blur layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn pass(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    input: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Noon playback motion blur"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, input, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a native GPU adapter"]
    fn playback_shutter_spreads_motion_and_resets_at_a_seek() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        assert_ne!(adapter.get_info().backend, wgpu::Backend::Noop);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let size = [120, 72];
        let view = target(&device, size, FORMAT);
        let mut blur = PlaybackMotionBlur::new(&device, size, FORMAT, FORMAT, false);
        let picture = |left| {
            (0..size[1])
                .flat_map(|y| {
                    (0..size[0]).flat_map(move |x| {
                        let color = if (left..left + 21).contains(&x) && (12..60).contains(&y) {
                            255
                        } else {
                            0
                        };
                        [color, color, color, 255]
                    })
                })
                .collect::<Vec<_>>()
        };
        let render_with_camera =
            |blur: &mut PlaybackMotionBlur, ms, time, left, camera, strength| {
                blur.begin_frame(&queue, ms, time, camera, strength);
                let texture = blur.scene_view().texture();
                queue.write_texture(
                    texture.as_image_copy(),
                    &picture(left),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * size[0]),
                        rows_per_image: Some(size[1]),
                    },
                    texture.size(),
                );
                let mut encoder = device.create_command_encoder(&Default::default());
                blur.encode(&mut encoder, &view);
                queue.submit([encoder.finish()]);
                crate::gpu::test_read_hdr(&device, &queue, view.texture())
            };
        let render = |blur: &mut PlaybackMotionBlur, ms, left| {
            render_with_camera(blur, ms, ms / 1000.0, left, Camera2D::DEFAULT, 1.0)
        };
        assert_eq!(render(&mut blur, 0.0, 30), picture(30));
        let moving = render(&mut blur, 16.0, 41);
        let row = moving
            .as_chunks::<4>()
            .0
            .chunks_exact(size[0] as usize)
            .nth(36)
            .unwrap();
        assert!(
            row[37..41].iter().any(|p| p[0] > 0 && p[0] < 255),
            "moving edge must spread into neighboring pixels"
        );
        assert_eq!(row[25], [0, 0, 0, 255], "still background");
        assert_eq!(render(&mut blur, 32.0, 41), picture(41), "stationary frame");
        blur.reset();
        assert_eq!(render(&mut blur, 48.0, 12), picture(12), "explicit seek");
        assert_eq!(render(&mut blur, 200.0, 25), picture(25), "stale history");

        let pan = Camera2D::new(
            noon_core::Vec2::new(-22.0 * 2.0 / size[0] as f32, 0.0),
            Camera2D::DEFAULT.world_size,
        )
        .unwrap();
        let camera_motion = render_with_camera(&mut blur, 216.0, 0.216, 47, pan, 1.0);
        let row_start = (36 * size[0]) as usize;
        let row = &camera_motion.as_chunks::<4>().0[row_start..row_start + size[0] as usize];
        assert!(
            row[41..47].iter().any(|p| p[0] > 0 && p[0] < 255),
            "effective camera motion must blur beyond the local search range"
        );

        // Render the identical movement at half strength and compare the
        // length of the illuminated tail outside the sharp edge.
        blur.reset();
        render_with_camera(&mut blur, 200.0, 0.2, 25, Camera2D::DEFAULT, 0.5);
        let half = render_with_camera(&mut blur, 216.0, 0.216, 47, pan, 0.5);
        let half_row = &half.as_chunks::<4>().0[row_start..row_start + size[0] as usize];
        let tail = |row: &[[u8; 4]]| row[..47].iter().filter(|pixel| pixel[0] > 8).count();
        assert!(
            tail(row) >= 19 && tail(row) >= tail(half_row) + 8,
            "full strength must give a visibly longer trail: full {}, half {}",
            tail(row),
            tail(half_row)
        );

        let inspected = Camera2D::new(pan.center, pan.world_size * 0.90).unwrap();
        assert_eq!(
            render_with_camera(&mut blur, 225.0, 0.216, 55, inspected, 1.0),
            picture(55),
            "zooming a still authored frame copies the sharp picture"
        );
        let jump = Camera2D::new(pan.center, pan.world_size * 0.16).unwrap();
        assert_eq!(
            render_with_camera(&mut blur, 241.0, 0.241, 21, jump, 1.0),
            picture(21),
            "a large zoom discontinues the history even during authored playback"
        );
    }
}
