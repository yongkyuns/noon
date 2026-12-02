use std::error::Error;

use eframe::{egui, egui_wgpu, wgpu};
use noon::integration::PointerFrameSnapshot;
use noon::{PlanarPickCache, PlanarPickFrame};
use noon_core::{ObjectId, Vec2};
use noon_render_wgpu::{Camera2D, FramePreparer, GpuRenderer};

use crate::document::Document;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct Canvas {
    gpu: egui_wgpu::RenderState,
    renderer: GpuRenderer,
    preparer: FramePreparer,
    target: Option<(wgpu::Texture, egui::TextureId)>,
    pick_cache: PlanarPickCache,
    displayed: Option<(PointerFrameSnapshot, PlanarPickFrame)>,
}

impl Canvas {
    pub fn new(gpu: egui_wgpu::RenderState) -> Self {
        Self {
            renderer: GpuRenderer::new(&gpu.device, &gpu.queue, FORMAT),
            gpu,
            preparer: FramePreparer::new(),
            target: None,
            pick_cache: PlanarPickCache::default(),
            displayed: None,
        }
    }

    pub fn render(
        &mut self,
        document: &mut Document,
        size: egui::Vec2,
        pixels_per_point: f32,
    ) -> Result<egui::TextureId, Box<dyn Error>> {
        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let scale = pixels_per_point
            .min(device.limits().max_texture_dimension_2d as f32 / size.x.max(size.y));
        let [width, height] =
            [size.x, size.y].map(|dimension| (dimension * scale).round().max(1.0) as u32);
        let logical = Vec2::new(size.x, size.y);
        let session = document.execution.session_mut();
        let resize = self
            .target
            .as_ref()
            .is_none_or(|(texture, _)| texture.width() != width || texture.height() != height);
        let view_changed = self
            .displayed
            .as_ref()
            .is_none_or(|(frame, _)| frame.view().viewport() != logical);
        if let (Some((_, id)), Some((frame, _))) = (&self.target, &self.displayed) {
            if !resize && !view_changed && frame.publication() == session.publication_context() {
                return Ok(*id);
            }
        }

        let revision = self
            .displayed
            .as_ref()
            .map_or(0, |(frame, _)| frame.view().revision());
        let view = session
            .inspection_pointer_view(revision + u64::from(view_changed || resize), logical)?;
        let mapping = session.capture_pointer_frame(view)?;
        let camera = view.camera();
        if resize || view_changed {
            self.renderer.set_viewport(device, queue, width, height);
            self.renderer.set_camera(
                queue,
                Camera2D::new(
                    camera.center,
                    Vec2::new(camera.height * size.x / size.y, camera.height),
                )?,
            );
        }
        if resize {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Noon editor canvas"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let mut egui = self.gpu.renderer.write();
            let id = if let Some((_, id)) = self.target {
                egui.update_egui_texture_from_wgpu_texture(
                    device,
                    &view,
                    wgpu::FilterMode::Linear,
                    id,
                );
                id
            } else {
                egui.register_native_texture(device, &view, wgpu::FilterMode::Linear)
            };
            self.target = Some((texture, id));
        }
        let (texture, id) = self.target.as_ref().expect("canvas texture is initialized");
        let publication = session.take_renderer_publication();
        let prepared = self.preparer.prepare_publication(&publication)?;
        self.renderer.upload(device, queue, &prepared);
        let mut encoder = device.create_command_encoder(&Default::default());
        self.renderer.encode(
            &mut encoder,
            &texture.create_view(&Default::default()),
            &prepared,
            wgpu::Color::BLACK,
        );
        queue.submit([encoder.finish()]);
        let pick = self
            .pick_cache
            .capture(&publication, false, f64::from(camera.height / size.y));
        self.displayed = Some((mapping, pick));
        Ok(*id)
    }

    pub fn point(&self, rect: egui::Rect, position: egui::Pos2) -> Option<Vec2> {
        let (frame, _) = self.displayed.as_ref()?;
        let local = position - rect.min;
        frame
            .position(Vec2::new(local.x, local.y))
            .ok()
            .map(|point| point.scene())
    }

    pub fn project(&self, rect: egui::Rect, point: Vec2) -> Option<egui::Pos2> {
        let (frame, _) = self.displayed.as_ref()?;
        let camera = frame.view().camera();
        let scale = rect.height() / camera.height;
        Some(
            rect.center()
                + egui::vec2(point.x - camera.center.x, camera.center.y - point.y) * scale,
        )
    }

    pub fn pick(&self, position: Vec2) -> Option<ObjectId> {
        self.displayed.as_ref()?.1.pick_object(position)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if let Some((_, id)) = &self.target {
            self.gpu.renderer.write().free_texture(id);
        }
    }
}
