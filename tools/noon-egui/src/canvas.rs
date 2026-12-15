use std::error::Error;

use eframe::{egui, egui_wgpu, wgpu};
use noon::integration::{
    NativePointerInputToken, PointerFillOutcome, PointerFrameSnapshot, RendererPublication,
};
use noon::{PlanarPickCache, PlanarPickFrame, SpatialInspectionMotion};
use noon_core::{
    NativeInputModifiers, NativePointerCancellation, NativePointerId, NativePointerInput,
    NativePointerInputKind, NativePointerPosition, SemanticNodeId, Vec2,
};
use noon_render_wgpu::{
    text::TextDeviceMetrics, Camera2D, GpuRenderer, RetainedFramePreparer, RetainedTextGpuState,
};

use noon_runtime::RuntimeIdentity;

use crate::document::{is_canvas_editable, is_shape_pick_target, Document, EditKind};

mod frame_export;
use frame_export::FrameExport;

pub(crate) const EXPORT_SIZE: [u32; 2] = [1280, 720];

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct DisplayedCanvas {
    runtime: RuntimeIdentity,
    pointer: PointerFrameSnapshot,
    pick: Option<PlanarPickFrame>,
}

struct ScenePainter {
    renderer: GpuRenderer,
    preparer: RetainedFramePreparer,
    text: RetainedTextGpuState,
}

impl ScenePainter {
    fn new(gpu: &egui_wgpu::RenderState) -> Self {
        let renderer = GpuRenderer::new(&gpu.device, &gpu.queue, FORMAT);
        let text = renderer.create_retained_text_state(&gpu.device, &gpu.queue);
        Self {
            renderer,
            preparer: RetainedFramePreparer::new(),
            text,
        }
    }

    fn set_view(&mut self, gpu: &egui_wgpu::RenderState, size: [u32; 2], camera: Camera2D) {
        self.renderer
            .set_viewport(&gpu.device, &gpu.queue, size[0], size[1]);
        self.renderer.set_camera(&gpu.queue, camera);
    }

    fn encode(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        texture: &wgpu::Texture,
        publication: &RendererPublication<'_>,
        camera: Camera2D,
        clear: wgpu::Color,
    ) -> Result<wgpu::CommandEncoder, Box<dyn Error>> {
        let width = texture.width() as f32;
        let height = texture.height() as f32;
        let density = Vec2::new(width / camera.world_size.x, height / camera.world_size.y);
        let metrics = TextDeviceMetrics::new(density)?.with_world_origin_pixels(Vec2::new(
            width * 0.5 - camera.center.x * density.x,
            height * 0.5 + camera.center.y * density.y,
        ))?;
        let prepared = self
            .preparer
            .prepare_publication(&gpu.device, publication, metrics)?;
        self.renderer
            .upload_retained(&gpu.device, &gpu.queue, &prepared, &mut self.text);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.renderer.encode_retained(
            &mut encoder,
            &texture.create_view(&Default::default()),
            &prepared,
            &self.text,
            clear,
            None,
        )?;
        Ok(encoder)
    }
}

pub struct Canvas {
    gpu: egui_wgpu::RenderState,
    painter: ScenePainter,
    target: Option<(wgpu::Texture, egui::TextureId)>,
    displayed: Option<DisplayedCanvas>,
    picker: PlanarPickCache,
    surface: Option<(egui::Rect, f32)>,
    sequence: u64,
    rendered_fill: egui::Color32,
    frame_export: Option<FrameExport>,
}

impl Canvas {
    pub fn new(gpu: egui_wgpu::RenderState) -> Self {
        Self {
            painter: ScenePainter::new(&gpu),
            gpu,
            target: None,
            displayed: None,
            picker: PlanarPickCache::default(),
            surface: None,
            sequence: 0,
            rendered_fill: egui::Color32::TRANSPARENT,
            frame_export: None,
        }
    }

    pub fn frame_export_available(&self) -> bool {
        self.displayed.is_some() && self.frame_export.is_none()
    }

    pub fn request_frame_export(&mut self, ctx: &egui::Context, name: String) {
        if let Some(frame) = self
            .displayed
            .as_ref()
            .filter(|_| self.frame_export.is_none())
        {
            self.frame_export = Some(FrameExport::new(
                name,
                frame.runtime,
                frame.pointer.publication(),
                ctx.input(|input| input.time),
            ));
            ctx.request_repaint();
        }
    }

    pub fn poll_frame_export(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<(String, Result<Vec<u8>, String>)> {
        let result = self.frame_export.as_mut()?.poll(&self.gpu.device, ctx)?;
        let export = self.frame_export.take().expect("completed frame export");
        Some((export.name, result))
    }

    pub fn render(
        &mut self,
        document: &mut Document,
        rect: egui::Rect,
        pixels_per_point: f32,
        fill: egui::Color32,
    ) -> Result<egui::TextureId, Box<dyn Error>> {
        let size = rect.size();
        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let scale = pixels_per_point
            .min(device.limits().max_texture_dimension_2d as f32 / size.x.max(size.y));
        let [width, height] =
            [size.x, size.y].map(|dimension| (dimension * scale).round().max(1.0) as u32);
        let logical = Vec2::new(size.x, size.y);
        let session = document.execution.session_mut();
        let runtime = session.runtime_identity();
        let export = self
            .frame_export
            .as_mut()
            .filter(|export| export.is_queued());
        let authored_camera = export.as_ref().map(|export| export.camera(session));
        let picking = !session.authoring_preview_active();
        let resize = self
            .target
            .as_ref()
            .is_none_or(|(texture, _)| texture.width() != width || texture.height() != height);
        let surface = (rect, pixels_per_point);
        let surface_changed = self.surface != Some(surface);
        let revision = self
            .displayed
            .as_ref()
            .map_or(0, |frame| frame.pointer.view().revision());
        let view =
            session.inspection_pointer_view(revision + u64::from(surface_changed), logical)?;
        let view_changed = self.displayed.as_ref().is_none_or(|frame| {
            frame.pointer.view() != view
                || frame.pointer.inspection_revision() != session.inspection_view_revision()
        });
        if let (Some((_, id)), Some(frame)) = (&self.target, &self.displayed) {
            if !resize
                && !view_changed
                && export.is_none()
                && self.rendered_fill == fill
                && frame.pick.is_some() == picking
                && frame.runtime == runtime
                && frame.pointer.publication() == session.publication_context()
            {
                return Ok(*id);
            }
        }

        let mapping = session.capture_pointer_frame(view)?;
        let inspection = view.camera();
        let camera = Camera2D::new(
            inspection.center,
            Vec2::new(inspection.height * size.x / size.y, inspection.height),
        )?;
        if resize || view_changed {
            self.painter.set_view(&self.gpu, [width, height], camera);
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
        let encoder = self.painter.encode(
            &self.gpu,
            texture,
            &publication,
            camera,
            wgpu::Color {
                r: f64::from(fill.r()) / 255.0,
                g: f64::from(fill.g()) / 255.0,
                b: f64::from(fill.b()) / 255.0,
                a: 1.0,
            },
        )?;
        let pick = picking.then(|| {
            let snapshot = self
                .displayed
                .as_ref()
                .is_none_or(|frame| frame.pick.is_none());
            let world_units_per_pixel = f64::from(inspection.height) / f64::from(logical.y);
            self.picker
                .capture(&publication, snapshot, world_units_per_pixel)
        });
        queue.submit([encoder.finish()]);
        if let (Some(export), Some(camera)) = (export, authored_camera) {
            export.render(&self.gpu, &publication, camera);
        }
        self.rendered_fill = fill;
        self.displayed = Some(DisplayedCanvas {
            runtime,
            pointer: mapping,
            pick,
        });
        self.surface = Some(surface);
        Ok(*id)
    }

    pub fn surface_changed(&self, rect: egui::Rect, scale: f32) -> bool {
        self.surface != Some((rect, scale))
    }

    pub fn reset_document(&mut self) {
        self.displayed = None;
        self.picker = PlanarPickCache::default();
        self.painter.preparer = RetainedFramePreparer::new();
        self.painter
            .renderer
            .reset_retained_source_state(&self.gpu.device);
        self.painter
            .text
            .reset_retained_source_state(&self.gpu.device, &self.gpu.queue);
        self.sequence = 0;
    }

    fn pointer_position(&self, position: egui::Pos2) -> Option<NativePointerPosition> {
        let frame = self.displayed.as_ref()?;
        let local = position - self.surface?.0.min;
        frame.pointer.position(Vec2::new(local.x, local.y)).ok()
    }

    pub fn point(&self, position: egui::Pos2) -> Option<Vec2> {
        Some(self.pointer_position(position)?.scene())
    }

    pub fn view_center(&self) -> Option<Vec2> {
        Some(self.displayed.as_ref()?.pointer.view().camera().center)
    }

    pub fn project(&self, rect: egui::Rect, point: Vec2) -> Option<egui::Pos2> {
        let frame = self.displayed.as_ref()?;
        let camera = frame.pointer.view().camera();
        let scale = rect.height() / camera.height;
        Some(
            rect.center()
                + egui::vec2(point.x - camera.center.x, camera.center.y - point.y) * scale,
        )
    }

    pub fn project_on_surface(&self, point: Vec2) -> Option<egui::Pos2> {
        self.project(self.surface?.0, point)
    }

    pub fn pan(
        &self,
        document: &mut Document,
        delta: egui::Vec2,
    ) -> Result<bool, noon::InspectionNavigationError> {
        let height = f64::from(self.surface.expect("canvas is rendered").0.height());
        document
            .execution
            .session_mut()
            .move_spatial_inspection(SpatialInspectionMotion {
                pan: [f64::from(delta.x) / height, f64::from(delta.y) / height],
                ..Default::default()
            })
    }

    pub fn zoom(
        &self,
        document: &mut Document,
        position: egui::Pos2,
        factor: f64,
    ) -> Result<bool, noon::InspectionNavigationError> {
        let frame = &self.displayed.as_ref().expect("canvas is rendered").pointer;
        let local = position - self.surface.expect("canvas is rendered").0.min;
        document.execution.session_mut().zoom_inspection_view(
            frame,
            frame.view(),
            Vec2::new(local.x, local.y),
            factor,
        )
    }

    pub fn pick(
        &self,
        document: &Document,
        point: egui::Pos2,
    ) -> Result<Option<SemanticNodeId>, Box<dyn Error>> {
        let frame = self.displayed.as_ref().expect("canvas is rendered");
        let session = document.execution.session();
        frame
            .pointer
            .validate_current(session, frame.pointer.view())?;
        let store = document.execution.scene().integration_store().borrow();
        Ok(self
            .point(point)
            .and_then(|point| frame.pick.as_ref()?.pick_object(point))
            .and_then(|object| session.inspect_scene_object(&frame.pointer, object, &store, None))
            .and_then(|target| {
                if is_canvas_editable(&store, target.object) {
                    Some(target.object)
                } else {
                    document.connector_line(target.object)
                }
            }))
    }

    pub fn press(
        &mut self,
        document: &mut Document,
        origin: egui::Pos2,
        modifiers: egui::Modifiers,
        drag: bool,
    ) -> Result<Option<SemanticNodeId>, Box<dyn Error>> {
        let selected = self.pick(document, origin)?;
        let Some(target) = selected.filter(|_| drag) else {
            return Ok(selected);
        };
        let store = document.execution.scene().integration_store().clone();
        if !is_shape_pick_target(&store.borrow(), target) {
            return Ok(selected);
        }
        let frame = &self.displayed.as_ref().expect("canvas is rendered").pointer;
        let position = self
            .pointer_position(origin)
            .ok_or("Invalid pointer position")?;
        let session = document.execution.session_mut();
        session.configure_native_pointer_input(
            NativePointerId {
                source: 1,
                pointer: 1,
            },
            frame.view().revision(),
        )?;
        let token = frame.input_token(session, frame.view())?;
        self.sequence += 1;
        let input = pointer_input(
            self.sequence,
            &token,
            modifiers,
            NativePointerInputKind::Press {
                position,
                button: 0,
            },
        );
        let hit = {
            let store = store.borrow();
            session
                .pick_native_pointer_fill(&token, input, |node| is_shape_pick_target(&store, node))?
                .outcome()
        };
        if hit == PointerFillOutcome::Hit(target) {
            document
                .execution
                .submit_translation_drag_input(&token, input)?;
        }
        Ok(selected)
    }

    pub fn drag(
        &mut self,
        document: &mut Document,
        position: egui::Pos2,
        modifiers: egui::Modifiers,
        release: bool,
    ) -> Result<bool, Box<dyn Error>> {
        let frame = &self.displayed.as_ref().expect("canvas is rendered").pointer;
        let position = self
            .pointer_position(position)
            .ok_or("Invalid pointer position")?;
        let token = frame.input_token(document.execution.session(), frame.view())?;
        let kind = if release {
            NativePointerInputKind::Release {
                position,
                button: 0,
            }
        } else {
            NativePointerInputKind::Move(position)
        };
        self.sequence += 1;
        let input = pointer_input(self.sequence, &token, modifiers, kind);
        let applied = document
            .execution
            .submit_translation_drag_input(&token, input)?;
        let Some(undo) = applied.undo else {
            return Ok(false);
        };
        let receipt = undo.into_scene_edit(document.execution.scene())?;
        Ok(document.record_edit(EditKind::Move, receipt))
    }

    pub fn cancel_drag(
        &mut self,
        document: &mut Document,
        reason: NativePointerCancellation,
    ) -> Result<(), Box<dyn Error>> {
        let session = document.execution.session();
        if !session.translation_drag_active() {
            return Ok(());
        }
        let token = session.native_pointer_input_token()?;
        self.sequence += 1;
        let input = pointer_input(
            self.sequence,
            &token,
            egui::Modifiers::NONE,
            NativePointerInputKind::Cancel(reason),
        );
        document
            .execution
            .submit_translation_drag_input(&token, input)?;
        Ok(())
    }
}

fn pointer_input(
    sequence: u64,
    token: &NativePointerInputToken,
    modifiers: egui::Modifiers,
    kind: NativePointerInputKind,
) -> NativePointerInput {
    NativePointerInput::new(
        sequence,
        token.pointer(),
        token.context(),
        NativeInputModifiers {
            shift: modifiers.shift,
            control: modifiers.ctrl,
            alt: modifiers.alt,
            meta: modifiers.mac_cmd,
        },
        kind,
    )
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if let Some((_, id)) = &self.target {
            self.gpu.renderer.write().free_texture(id);
        }
    }
}
