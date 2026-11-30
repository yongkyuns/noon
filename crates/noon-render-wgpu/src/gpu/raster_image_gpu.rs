//! Disposable image texture/instance residency in the existing retained renderer.
use super::{
    create_buffer_with_data,
    raster_image_prepare::{ImageMappingUniform, ImageUniform, RasterImageFramePreparer},
    CameraUniform, PATH_SAMPLE_COUNT,
};
use noon_core::RasterImageResourceHandle;
use std::{
    collections::{BTreeSet, HashMap},
    mem::size_of,
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RasterImageUploadStats {
    pub textures_uploaded: usize,
    pub pixel_bytes_uploaded: usize,
    pub instances_uploaded: usize,
    pub instance_bytes_uploaded: usize,
    pub textures_retired: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RasterImageResidencyStats {
    pub textures: usize,
    pub objects: usize,
    pub pixel_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterImageDrawError {
    NotUploaded,
    MissingObject(usize),
}
impl std::fmt::Display for RasterImageDrawError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotUploaded => f.write_str("retained images must be uploaded before drawing"),
            Self::MissingObject(index) => write!(f, "retained image slot {index} is not resident"),
        }
    }
}
impl std::error::Error for RasterImageDrawError {}

#[derive(Debug)]
struct TextureResidency {
    _texture: wgpu::Texture,
    binding: wgpu::BindGroup,
    references: usize,
    pixel_bytes: usize,
    video: bool,
    video_frame: Option<usize>,
}
#[derive(Debug)]
struct MeshImageBinding {
    value: ImageMappingUniform,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}
#[derive(Debug)]
struct ObjectResidency {
    resource: RasterImageResourceHandle,
    uniform: ImageUniform,
    buffer: wgpu::Buffer,
    binding: wgpu::BindGroup,
}

/// An isolated source reuses the immutable resident texture and ordinary image
/// shader, with a separately normalized uniform in the source's retained buffer.
#[derive(Clone, Debug)]
pub(super) struct CapturedImageBinding {
    pub resource: RasterImageResourceHandle,
    pub offset: u64,
    texture: wgpu::BindGroup,
    object: wgpu::BindGroup,
}

/// Renderer-owned texture binding, sharing the ordinary image sampling pipeline.
/// It never enters semantic resource arenas or their upload/retirement accounting.
#[derive(Debug)]
pub(super) struct ExternalImageBinding {
    texture: wgpu::BindGroup,
    object: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    uniform: ImageUniform,
}

impl ExternalImageBinding {
    pub(super) fn update(&mut self, queue: &wgpu::Queue, uniform: ImageUniform) {
        if self.uniform != uniform {
            queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&uniform));
            self.uniform = uniform;
        }
    }
}

#[derive(Debug)]
pub(super) struct RasterImageGpuRenderer {
    pipeline: wgpu::RenderPipeline,
    pipeline_msaa: wgpu::RenderPipeline,
    pub(super) texture_layout: wgpu::BindGroupLayout,
    pub(super) mesh_mapping_layout: std::sync::OnceLock<wgpu::BindGroupLayout>,
    mesh_mappings: HashMap<usize, MeshImageBinding>,
    object_layout: wgpu::BindGroupLayout,
    textures: HashMap<RasterImageResourceHandle, TextureResidency>,
    changed_video_frames: BTreeSet<RasterImageResourceHandle>,
    objects: HashMap<usize, ObjectResidency>,
    paints: HashMap<usize, RasterImageResourceHandle>,
    owner: Option<Arc<()>>,
    generation: Option<u64>,
    pixel_bytes: usize,
}

impl RasterImageGpuRenderer {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let camera_layout = uniform_layout(
            device,
            "image camera",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            size_of::<CameraUniform>(),
        );
        let object_layout = uniform_layout(
            device,
            "image instance",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            size_of::<ImageUniform>(),
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noon retained image pipeline layout"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(texture_layout),
                Some(&object_layout),
            ],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noon raster image shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    crate::color_profile::working_color_shader(format),
                    include_str!("raster_sampling.wgsl"),
                    include_str!("raster_image.wgsl")
                )
                .into(),
            ),
        });
        Self {
            pipeline: pipeline(device, &layout, &shader, format, 1),
            pipeline_msaa: pipeline(device, &layout, &shader, format, PATH_SAMPLE_COUNT),
            texture_layout: texture_layout.clone(),
            object_layout,
            textures: HashMap::new(),
            changed_video_frames: BTreeSet::new(),
            objects: HashMap::new(),
            paints: HashMap::new(),
            mesh_mappings: HashMap::new(),
            mesh_mapping_layout: Default::default(),
            owner: None,
            generation: None,
            pixel_bytes: 0,
        }
    }

    pub(super) fn bind_external(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        uniform: ImageUniform,
    ) -> ExternalImageBinding {
        let texture = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noon inset captured image"),
            layout: &self.texture_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        });
        let buffer = create_buffer_with_data(
            device,
            queue,
            Some("Noon inset image placement"),
            bytemuck::bytes_of(&uniform),
            wgpu::BufferUsages::UNIFORM,
        );
        let object = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noon inset image placement binding"),
            layout: &self.object_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        ExternalImageBinding {
            texture,
            object,
            buffer,
            uniform,
        }
    }

    pub(super) fn draw_external<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        camera: &'a wgpu::BindGroup,
        image: &'a ExternalImageBinding,
        sample_count: u32,
    ) {
        pass.set_pipeline(if sample_count == 1 {
            &self.pipeline
        } else {
            &self.pipeline_msaa
        });
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, &image.texture, &[]);
        pass.set_bind_group(2, &image.object, &[]);
        pass.draw(0..6, 0..1);
    }

    pub(super) fn bind_captured(
        &self,
        device: &wgpu::Device,
        index: usize,
        resource: RasterImageResourceHandle,
        buffer: &wgpu::Buffer,
        offset: u64,
    ) -> Result<CapturedImageBinding, RasterImageDrawError> {
        if !self
            .objects
            .get(&index)
            .is_some_and(|row| row.resource == resource)
        {
            return Err(RasterImageDrawError::MissingObject(index));
        }
        let texture = self
            .textures
            .get(&resource)
            .ok_or(RasterImageDrawError::MissingObject(index))?;
        let object = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noon isolated image placement"),
            layout: &self.object_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset,
                    size: wgpu::BufferSize::new(size_of::<ImageUniform>() as u64),
                }),
            }],
        });
        Ok(CapturedImageBinding {
            resource,
            offset,
            texture: texture.binding.clone(),
            object,
        })
    }

    pub(super) fn draw_captured<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        camera: &'a wgpu::BindGroup,
        image: &'a CapturedImageBinding,
        sample_count: u32,
    ) {
        if self
            .textures
            .get(&image.resource)
            .is_some_and(|texture| texture.video && texture.video_frame.is_none())
        {
            return;
        }
        pass.set_pipeline(if sample_count == 1 {
            &self.pipeline
        } else {
            &self.pipeline_msaa
        });
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, &image.texture, &[]);
        pass.set_bind_group(2, &image.object, &[]);
        pass.draw(0..6, 0..1);
    }

    pub fn stats(&self) -> RasterImageResidencyStats {
        RasterImageResidencyStats {
            textures: self.textures.len(),
            objects: self.objects.len(),
            pixel_bytes: self.pixel_bytes,
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        prepared: &RasterImageFramePreparer,
    ) -> RasterImageUploadStats {
        let mut stats = RasterImageUploadStats::default();
        if !self
            .owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, &prepared.owner))
        {
            stats.textures_retired = self.textures.len();
            self.objects.clear();
            self.paints.clear();
            self.mesh_mappings.clear();
            self.textures.clear();
            self.changed_video_frames.clear();
            self.pixel_bytes = 0;
            self.owner = Some(prepared.owner.clone());
            self.generation = None;
        }
        if self.generation == Some(prepared.generation) {
            return stats;
        }
        let partial = self.generation == Some(prepared.base_generation);
        let mut retired = Vec::new();
        if partial {
            for &index in &prepared.removed {
                self.remove_object(index, &mut retired);
            }
        } else {
            // A new consumer or skipped prepared generations needs reconciliation;
            // ordinary deltas touch only dirty or retired slots.
            let removed: Vec<_> = self
                .objects
                .keys()
                .copied()
                .filter(|index| !prepared.objects.contains_key(index))
                .collect();
            for index in removed {
                self.remove_object(index, &mut retired);
            }
        }
        let mut update = |index: usize| {
            let Some(row) = prepared.objects.get(&index) else {
                return;
            };
            let handle = row.content.resource();
            if self
                .objects
                .get(&index)
                .is_some_and(|old| old.resource != handle)
            {
                self.remove_object(index, &mut retired);
            }
            if let Some(old) = self.objects.get_mut(&index) {
                if old.uniform != row.uniform {
                    queue.write_buffer(&old.buffer, 0, bytemuck::bytes_of(&row.uniform));
                    old.uniform = row.uniform;
                    stats.instances_uploaded += 1;
                    stats.instance_bytes_uploaded += size_of::<ImageUniform>();
                }
                return;
            }
            self.retain_texture(device, queue, handle, &row.resource, &mut stats);
            let buffer = create_buffer_with_data(
                device,
                queue,
                Some("Noon retained image instance"),
                bytemuck::bytes_of(&row.uniform),
                wgpu::BufferUsages::UNIFORM,
            );
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Noon image instance binding"),
                layout: &self.object_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            self.objects.insert(
                index,
                ObjectResidency {
                    resource: handle,
                    uniform: row.uniform,
                    buffer,
                    binding,
                },
            );
            stats.instances_uploaded += 1;
            stats.instance_bytes_uploaded += size_of::<ImageUniform>();
        };
        if partial {
            for &index in &prepared.dirty {
                update(index);
            }
        } else {
            for &index in prepared.objects.keys() {
                update(index);
            }
        }
        let removed_paints: Vec<_> = if partial {
            prepared.paint_removed.clone()
        } else {
            self.paints
                .keys()
                .copied()
                .filter(|index| !prepared.paints.contains_key(index))
                .collect()
        };
        for index in removed_paints {
            self.mesh_mappings.remove(&index);
            if let Some(handle) = self.paints.remove(&index) {
                self.release_texture(handle, &mut retired);
            }
        }
        let mut update_paint = |index: usize| {
            let Some(row) = prepared.paints.get(&index) else {
                return;
            };
            if let Some(value) = row.mesh_mapping {
                let binding = self.mesh_mappings.entry(index).or_insert_with(|| {
                    let layout = self.mesh_mapping_layout.get_or_init(|| {
                        uniform_layout(
                            device,
                            "Noon mesh UV mapping",
                            wgpu::ShaderStages::VERTEX_FRAGMENT,
                            size_of::<ImageMappingUniform>(),
                        )
                    });
                    let buffer = create_buffer_with_data(
                        device,
                        queue,
                        Some("Noon mesh UV mapping"),
                        bytemuck::bytes_of(&value),
                        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    );
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Noon mesh UV parameters"),
                        layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    });
                    stats.instance_bytes_uploaded += size_of::<ImageMappingUniform>();
                    MeshImageBinding {
                        value,
                        buffer,
                        group,
                    }
                });
                if binding.value != value {
                    queue.write_buffer(&binding.buffer, 0, bytemuck::bytes_of(&value));
                    stats.instance_bytes_uploaded += size_of::<ImageMappingUniform>();
                    binding.value = value;
                }
            } else {
                self.mesh_mappings.remove(&index);
            }
            if self.paints.get(&index) == Some(&row.handle) {
                return;
            }
            if let Some(handle) = self.paints.remove(&index) {
                self.release_texture(handle, &mut retired);
            }
            self.retain_texture(device, queue, row.handle, &row.resource, &mut stats);
            self.paints.insert(index, row.handle);
        };
        if partial {
            for &index in &prepared.paint_dirty {
                update_paint(index);
            }
        } else {
            for &index in prepared.paints.keys() {
                update_paint(index);
            }
        }
        for handle in retired {
            if self
                .textures
                .get(&handle)
                .is_some_and(|texture| texture.references == 0)
            {
                let texture = self.textures.remove(&handle).expect("retirement checked");
                self.changed_video_frames.remove(&handle);
                self.pixel_bytes -= texture.pixel_bytes;
                stats.textures_retired += 1;
            }
        }
        self.generation = Some(prepared.generation);
        stats
    }

    fn retain_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: RasterImageResourceHandle,
        resource: &noon_core::RasterImageResource,
        stats: &mut RasterImageUploadStats,
    ) {
        let texture = self.textures.entry(handle).or_insert_with(|| {
            let size = wgpu::Extent3d {
                width: resource.width(),
                height: resource.height(),
                depth_or_array_layers: 1,
            };
            let video = resource.video().is_some();
            let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            if cfg!(target_arch = "wasm32") && video {
                usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Noon immutable raster image"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            });
            if !video {
                write_pixels(queue, &texture, resource.rgba8());
                stats.pixel_bytes_uploaded += resource.rgba8().len();
            }
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Noon image texture binding"),
                layout: &self.texture_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            let pixel_bytes = size.width as usize * size.height as usize * 4;
            stats.textures_uploaded += 1;
            self.pixel_bytes += pixel_bytes;
            TextureResidency {
                _texture: texture,
                binding,
                references: 0,
                pixel_bytes,
                video,
                video_frame: None,
            }
        });
        texture.references += 1;
    }

    pub(super) fn write_video_frame(
        &mut self,
        queue: &wgpu::Queue,
        handle: RasterImageResourceHandle,
        frame: Option<(usize, &[u8])>,
    ) -> std::io::Result<usize> {
        let Some(texture) = self.textures.get_mut(&handle) else {
            return Ok(0);
        };
        if !texture.video {
            return Err(std::io::Error::other(
                "video samples require a video raster texture",
            ));
        }
        if texture.video_frame == frame.map(|(index, _)| index) {
            return Ok(0);
        }
        if let Some((index, pixels)) = frame {
            if pixels.len() != texture.pixel_bytes {
                return Err(std::io::Error::other("decoded video dimensions changed"));
            }
            write_pixels(queue, &texture._texture, pixels);
            texture.video_frame = Some(index);
            self.changed_video_frames.insert(handle);
            Ok(pixels.len())
        } else {
            texture.video_frame = None;
            self.changed_video_frames.insert(handle);
            Ok(0)
        }
    }

    pub(super) fn take_video_frame_changes(&mut self) -> BTreeSet<RasterImageResourceHandle> {
        std::mem::take(&mut self.changed_video_frames)
    }

    #[cfg(all(target_arch = "wasm32", feature = "web"))]
    pub(super) fn has_video_frame(&self, handle: RasterImageResourceHandle, index: usize) -> bool {
        self.textures
            .get(&handle)
            .is_some_and(|texture| texture.video_frame == Some(index))
    }

    #[cfg(all(target_arch = "wasm32", feature = "web"))]
    pub(super) fn write_external_video_frame(
        &mut self,
        queue: &wgpu::Queue,
        handle: RasterImageResourceHandle,
        frame: Option<(usize, wgpu::ExternalImageSource)>,
    ) -> std::io::Result<usize> {
        let Some((index, source)) = frame else {
            return self.write_video_frame(queue, handle, None);
        };
        let Some(texture) = self.textures.get_mut(&handle) else {
            return Ok(0);
        };
        if !texture.video {
            return Err(std::io::Error::other(
                "video samples require a video raster texture",
            ));
        }
        if texture.video_frame == Some(index) {
            return Ok(0);
        }
        let texture_size = texture._texture.size();
        if (source.width(), source.height()) != (texture_size.width, texture_size.height) {
            return Err(std::io::Error::other("decoded video dimensions changed"));
        }
        queue.copy_external_image_to_texture(
            &wgpu::CopyExternalImageSourceInfo {
                source,
                origin: wgpu::Origin2d::ZERO,
                flip_y: false,
            },
            wgpu::CopyExternalImageDestInfo {
                texture: &texture._texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
                color_space: wgpu::PredefinedColorSpace::Srgb,
                premultiplied_alpha: false,
            },
            texture_size,
        );
        texture.video_frame = Some(index);
        self.changed_video_frames.insert(handle);
        Ok(texture.pixel_bytes)
    }

    pub(super) fn mesh_texture(&self, row: usize) -> Option<(&wgpu::BindGroup, &wgpu::BindGroup)> {
        Some((
            &self.mesh_mappings.get(&row)?.group,
            self.texture_binding(*self.paints.get(&row)?)?,
        ))
    }

    pub(super) fn texture_binding(
        &self,
        handle: RasterImageResourceHandle,
    ) -> Option<&wgpu::BindGroup> {
        self.textures.get(&handle).map(|texture| &texture.binding)
    }

    pub(super) fn texture_dimensions(&self, handle: RasterImageResourceHandle) -> Option<[u32; 2]> {
        self.textures
            .get(&handle)
            .map(|texture| [texture._texture.width(), texture._texture.height()])
    }

    fn release_texture(
        &mut self,
        handle: RasterImageResourceHandle,
        retired: &mut Vec<RasterImageResourceHandle>,
    ) {
        let texture = self
            .textures
            .get_mut(&handle)
            .expect("resident image texture");
        texture.references -= 1;
        if texture.references == 0 {
            retired.push(handle);
        }
    }

    fn remove_object(&mut self, index: usize, retired: &mut Vec<RasterImageResourceHandle>) {
        if let Some(row) = self.objects.remove(&index) {
            self.release_texture(row.resource, retired);
        }
    }

    /// Returns false when the painter stream carries an absent image whose slot was
    /// retired. Keeping that item resident avoids rebuilding the mixed scratch stream
    /// for visibility churn; no draw is encoded for the absent slot.
    pub fn draw_if_resident<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        camera: &'a wgpu::BindGroup,
        index: usize,
        sample_count: u32,
    ) -> Result<bool, RasterImageDrawError> {
        let Some(row) = self.objects.get(&index) else {
            return Ok(false);
        };
        let texture = self
            .textures
            .get(&row.resource)
            .ok_or(RasterImageDrawError::MissingObject(index))?;
        if texture.video && texture.video_frame.is_none() {
            return Ok(false);
        }
        pass.set_pipeline(if sample_count == 1 {
            &self.pipeline
        } else {
            &self.pipeline_msaa
        });
        pass.set_bind_group(0, camera, &[]);
        pass.set_bind_group(1, &texture.binding, &[]);
        pass.set_bind_group(2, &row.binding, &[]);
        pass.draw(0..6, 0..1);
        Ok(true)
    }
}

fn write_pixels(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 4),
            rows_per_image: Some(texture.height()),
        },
        texture.size(),
    );
}

fn uniform_layout(
    device: &wgpu::Device,
    label: &str,
    visibility: wgpu::ShaderStages,
    bytes: usize,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(bytes as u64),
            },
            count: None,
        }],
    })
}
fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    count: u32,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Noon retained image pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_image"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_image"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

pub(super) fn texture_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Noon image texture layout"),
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
    })
}
