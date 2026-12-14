use std::{
    cell::{Cell, RefCell},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use eframe::{egui, egui_wgpu::SurfaceErrorAction};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::{editor::Editor, files::SaveDestination};

pub fn run_native() -> eframe::Result {
    let editor = RefCell::new(None);
    let mut size = egui::vec2(1100.0, 720.0);
    let mut recovered_once = false;
    loop {
        let device_lost = Arc::new(AtomicBool::new(false));
        let reopen = Cell::new(None);
        let opened = Cell::new(false);
        let result = open_window(&editor, &reopen, &opened, device_lost.clone(), size);

        if let Some(old_size) = reopen.get() {
            size = old_size.max(egui::vec2(420.0, 360.0));
        } else if result.is_err()
            && device_lost.load(Ordering::Acquire)
            && editor.borrow().is_some()
        {
            suspend(&editor);
        } else if !(recovered_once && !opened.get() && result.is_err()) {
            return result;
        }

        // Repeated loss or an unavailable adapter needs an explicit retry.
        if recovered_once && !retry_graphics(&editor, result.is_err()) {
            return Ok(());
        }
        recovered_once = true;
    }
}

fn open_window(
    editor: &RefCell<Option<Editor>>,
    reopen: &Cell<Option<egui::Vec2>>,
    opened: &Cell<bool>,
    device_lost: Arc<AtomicBool>,
    size: egui::Vec2,
) -> eframe::Result {
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_min_inner_size([420.0, 360.0]),
        renderer: eframe::Renderer::Wgpu,
        run_and_return: true,
        ..Default::default()
    };
    let surface_lost = device_lost.clone();
    let surface_status = options.wgpu_options.on_surface_status;
    options.wgpu_options.on_surface_status = Arc::new(move |status| {
        if surface_lost.load(Ordering::Acquire) {
            SurfaceErrorAction::SkipFrame
        } else {
            surface_status(status)
        }
    });

    eframe::run_native(
        "Noon Sketch",
        options,
        Box::new(move |cc| {
            let device = &cc
                .wgpu_render_state
                .as_ref()
                .ok_or("No WGPU device")?
                .device;
            let wake_editor = cc.egui_ctx.clone();
            let watch = device_lost.clone();
            device.set_device_lost_callback(move |_, _| {
                watch.store(true, Ordering::Release);
                wake_editor.request_repaint();
            });
            {
                let mut saved = editor.borrow_mut();
                if let Some(open) = saved.as_mut() {
                    open.restore_graphics(cc)?;
                } else {
                    *saved = Some(Editor::new(cc)?);
                }
            }
            opened.set(true);
            Ok(Box::new(DesktopEditor {
                editor,
                reopen,
                device_lost,
            }))
        }),
    )
}

struct DesktopEditor<'a> {
    editor: &'a RefCell<Option<Editor>>,
    reopen: &'a Cell<Option<egui::Vec2>>,
    device_lost: Arc<AtomicBool>,
}

impl eframe::App for DesktopEditor<'_> {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.device_lost.load(Ordering::Acquire)
            && self.reopen.get().is_none()
            && !ctx.input(|input| input.viewport().close_requested())
        {
            self.reopen.set(Some(ctx.content_rect().size()));
            suspend(self.editor);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.device_lost.load(Ordering::Acquire) {
            if let Some(editor) = self.editor.borrow_mut().as_mut() {
                editor.ui(ui, frame);
            }
        }
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        // eframe still visits the painter before it handles the close command.
        if self.device_lost.load(Ordering::Acquire) {
            output.shapes.clear();
            output.textures_delta.clear();
        }
    }

    fn on_exit(&mut self) {
        if let Some(editor) = self.editor.borrow_mut().as_mut() {
            editor.on_exit();
        }
    }
}

fn suspend(editor: &RefCell<Option<Editor>>) {
    if let Some(editor) = editor.borrow_mut().as_mut() {
        if let Err(error) = editor.suspend_graphics() {
            eprintln!("Noon Sketch could not update the recovery copy. {error}");
        }
    }
}

fn retry_graphics(editor: &RefCell<Option<Editor>>, failed_to_restart: bool) -> bool {
    const RETRY: &str = "Retry graphics";
    const SAVE_AND_CLOSE: &str = "Save and close…";
    let mut message = if failed_to_restart {
        "Sketch could not restart graphics. Your drawing is still open.".to_owned()
    } else {
        "Graphics stopped again. Your drawing is still open.".to_owned()
    };
    loop {
        #[cfg(target_os = "windows")]
        let description =
            format!("{message}\n\nChoose Yes to retry, No to save and close, or Cancel to close without saving.");
        #[cfg(not(target_os = "windows"))]
        let description = message.clone();
        let answer = MessageDialog::new()
            .set_title("Noon Sketch")
            .set_level(MessageLevel::Warning)
            .set_description(description)
            .set_buttons(MessageButtons::YesNoCancelCustom(
                RETRY.into(),
                SAVE_AND_CLOSE.into(),
                "Close without saving".into(),
            ))
            .show();
        let save = match answer {
            MessageDialogResult::Yes => return true,
            MessageDialogResult::No => true,
            MessageDialogResult::Custom(ref text) if text == RETRY => return true,
            MessageDialogResult::Custom(ref text) => text == SAVE_AND_CLOSE,
            _ => false,
        };
        if !save {
            return false;
        }
        let mut editor = editor.borrow_mut();
        let Some(editor) = editor.as_mut() else {
            return false;
        };
        match editor.try_save_drawing(SaveDestination::Choose) {
            Ok(true) => return false,
            Ok(false) => {}
            Err(error) => message = format!("Could not save the drawing. {error}"),
        }
    }
}
