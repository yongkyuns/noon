use std::{
    error::Error,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

use eframe::{egui, egui_wgpu, wgpu};
use noon::integration::{
    scene_execution::ExecutionSession, PixelChannelOrder, PixelRowOrder, RendererPublication,
    Rgba8ReadbackLayout,
};
use noon_core::{Camera2DState, PublicationContext, Vec2};
use noon_render_wgpu::Camera2D;
use noon_runtime::RuntimeIdentity;

use super::{ScenePainter, EXPORT_SIZE, FORMAT};

const READBACK_TIMEOUT: f64 = 10.0;

pub(super) struct FrameExport {
    pub(super) name: String,
    runtime: RuntimeIdentity,
    publication: PublicationContext,
    state: ExportState,
    requested_at: f64,
}

enum ExportState {
    Queued,
    Reading(Readback),
    Failed(String),
}

struct Readback {
    buffer: wgpu::Buffer,
    layout: Rgba8ReadbackLayout,
    mapped: Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl FrameExport {
    pub(super) fn new(
        name: String,
        runtime: RuntimeIdentity,
        publication: PublicationContext,
        requested_at: f64,
    ) -> Self {
        Self {
            name,
            runtime,
            publication,
            state: ExportState::Queued,
            requested_at,
        }
    }

    pub(super) fn is_queued(&self) -> bool {
        matches!(self.state, ExportState::Queued)
    }

    pub(super) fn camera(&self, session: &ExecutionSession) -> Result<Camera2DState, String> {
        if self.runtime != session.runtime_identity()
            || self.publication != session.publication_context()
        {
            return Err("The drawing changed before the frame was captured. Try again.".into());
        }
        session.camera().map_err(|error| error.to_string())
    }

    pub(super) fn render(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        publication: &RendererPublication<'_>,
        camera: Result<Camera2DState, String>,
    ) {
        self.state = match camera.and_then(|camera| {
            Readback::begin(gpu, publication, camera).map_err(|error| error.to_string())
        }) {
            Ok(readback) => ExportState::Reading(readback),
            Err(error) => ExportState::Failed(error),
        };
    }

    pub(super) fn poll(
        &mut self,
        device: &wgpu::Device,
        ctx: &egui::Context,
    ) -> Option<Result<Vec<u8>, String>> {
        let result = match &self.state {
            ExportState::Queued => None,
            ExportState::Reading(readback) => readback.poll(device),
            ExportState::Failed(error) => Some(Err(error.clone())),
        };
        if result.is_some() {
            return result;
        }
        if ctx.input(|input| input.time) - self.requested_at >= READBACK_TIMEOUT {
            return Some(Err("The frame export timed out. Try again.".into()));
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        None
    }
}

#[cfg(test)]
#[test]
fn queued_export_rejects_a_replacement_with_matching_revisions() {
    use crate::document::{Document, Shape};
    use noon_core::Color;

    let open = |color| {
        let mut document = Document::new().unwrap();
        document
            .add_shape(
                Shape::Rectangle,
                Vec2::ZERO,
                Vec2::new(2.0, 1.0),
                color,
                false,
            )
            .unwrap();
        Document::open_project(&document.project_bytes().unwrap()).unwrap()
    };
    let first = open(Color::BLUE);
    let replacement = open(Color::RED);
    assert_ne!(
        first.project_bytes().unwrap(),
        replacement.project_bytes().unwrap()
    );

    let first = first.execution.session();
    let replacement = replacement.execution.session();
    assert_eq!(
        first.publication_context(),
        replacement.publication_context()
    );
    assert_ne!(first.runtime_identity(), replacement.runtime_identity());

    let export = FrameExport::new(
        "first.png".to_owned(),
        first.runtime_identity(),
        first.publication_context(),
        0.0,
    );
    assert!(export.camera(first).is_ok());
    assert!(export.camera(replacement).is_err());
}

impl Readback {
    fn begin(
        gpu: &egui_wgpu::RenderState,
        publication: &RendererPublication<'_>,
        camera: Camera2DState,
    ) -> Result<Self, Box<dyn Error>> {
        let [width, height] = EXPORT_SIZE;
        let layout = Rgba8ReadbackLayout::new(
            width,
            height,
            wgpu::COPY_BYTES_PER_ROW_ALIGNMENT,
            gpu.device.limits().max_buffer_size,
        )?;
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Noon frame export"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let camera = Camera2D::new(
            camera.center,
            Vec2::new(
                camera.height * (width as f32 / height as f32),
                camera.height,
            ),
        )?;
        // Export uses the same retained publication as the canvas, with its
        // own camera and text metrics. Do not disturb the live GPU caches.
        let mut painter = ScenePainter::new(gpu);
        painter.set_view(gpu, EXPORT_SIZE, camera);
        let mut encoder = painter.encode(gpu, &texture, publication, camera, wgpu::Color::BLACK)?;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noon frame export readback"),
            size: layout.buffer_len() as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(layout.padded_bytes_per_row()),
                    rows_per_image: Some(height),
                },
            },
            extent,
        );
        gpu.queue.submit([encoder.finish()]);
        let (sender, mapped) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        Ok(Self {
            buffer,
            layout,
            mapped,
        })
    }

    fn poll(&self, device: &wgpu::Device) -> Option<Result<Vec<u8>, String>> {
        if let Err(error) = device.poll(wgpu::PollType::Poll) {
            return Some(Err(error.to_string()));
        }
        match self.mapped.try_recv() {
            Ok(Ok(())) => Some(self.encode_png().map_err(|error| error.to_string())),
            Ok(Err(error)) => Some(Err(error.to_string())),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("Frame readback was cancelled.".into())),
        }
    }

    fn encode_png(&self) -> Result<Vec<u8>, Box<dyn Error>> {
        let pixels = {
            let mapped = self.buffer.get_mapped_range(..)?;
            self.layout
                .copy_rgba8(&mapped, PixelChannelOrder::Rgba, PixelRowOrder::TopToBottom)
        };
        self.buffer.unmap();
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.layout.width(), self.layout.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.write_header()?.write_image_data(&pixels?)?;
        Ok(bytes)
    }
}
