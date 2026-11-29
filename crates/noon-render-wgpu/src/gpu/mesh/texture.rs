//! Mesh materials bind pixel resources already held by the retained image renderer.
use super::{GpuState, PipelineCache, PipelineKind, RasterImageGpuRenderer};

impl GpuState {
    pub(super) fn bind_texture<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        images: Option<&'a RasterImageGpuRenderer>,
        row: usize,
        samples: u32,
        blended: bool,
        uvs: Option<&'a wgpu::Buffer>,
    ) -> bool {
        self.bind_layer_texture(
            pass,
            images,
            row,
            samples,
            blended,
            uvs,
            super::Layer::Paint,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind_layer_texture<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        images: Option<&'a RasterImageGpuRenderer>,
        row: usize,
        samples: u32,
        blended: bool,
        uvs: Option<&'a wgpu::Buffer>,
        layer: super::Layer,
    ) -> bool {
        let Some((images, (params, texture))) =
            images.and_then(|i| Some((i, i.mesh_texture(row)?)))
        else {
            return false;
        };
        let pipelines = self.textured.get_or_init(|| {
            let layout = self
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Noon UV mesh pipeline layout"),
                    immediate_size: 0,
                    bind_group_layouts: &[
                        Some(&self.camera_layout),
                        Some(
                            images
                                .mesh_mapping_layout
                                .get()
                                .expect("resident mesh image mapping"),
                        ),
                        Some(&images.texture_layout),
                    ],
                });
            let shader = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Noon textured mesh"),
                    source: wgpu::ShaderSource::Wgsl(
                        [
                            include_str!("../lighting.wgsl"),
                            include_str!("../layer.wgsl"),
                            include_str!("../mesh.wgsl"),
                            include_str!("../spatial_math.wgsl"),
                            &crate::color_profile::working_color_shader(self.format),
                            include_str!("../raster_sampling.wgsl"),
                            include_str!("texture.wgsl"),
                        ]
                        .join("\n")
                        .into(),
                    ),
                });
            PipelineCache::new(&self.device, layout, shader, self.format)
        });
        let kind = match (uvs, blended) {
            (None, false) => PipelineKind::Texture,
            (None, true) => PipelineKind::BlendedTexture,
            (Some(_), false) => PipelineKind::ExplicitTexture,
            (Some(_), true) => PipelineKind::BlendedExplicitTexture,
        };
        pass.set_pipeline(pipelines.layer(samples, kind, layer));
        if let Some(uvs) = uvs {
            pass.set_vertex_buffer(2, uvs.slice(..));
        }
        pass.set_bind_group(0, &self.camera_group, &[]);
        pass.set_bind_group(1, params, &[]);
        pass.set_bind_group(2, texture, &[]);
        pass.set_vertex_buffer(1, self.instances.slice(..));
        true
    }
}
