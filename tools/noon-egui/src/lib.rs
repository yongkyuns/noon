mod canvas;
mod document;
mod editor;
mod files;
mod theme;

use editor::Editor;

#[cfg(not(target_arch = "wasm32"))]
pub fn run_native() -> eframe::Result {
    eframe::run_native(
        "Noon Sketch",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_inner_size([1100.0, 720.0])
                .with_min_inner_size([420.0, 360.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(Editor::new(cc)?))),
    )
}

#[cfg(target_arch = "wasm32")]
mod web {
    use wasm_bindgen::prelude::*;
    use web_sys::HtmlCanvasElement;

    use super::Editor;

    struct WebEditor {
        editor: Editor,
        canvas: HtmlCanvasElement,
        wake_touch_cancel: Closure<dyn FnMut()>,
    }

    impl eframe::App for WebEditor {
        fn ui(&mut self, ui: &mut eframe::egui::Ui, frame: &mut eframe::Frame) {
            self.editor.ui(ui, frame);
        }
    }

    impl Drop for WebEditor {
        fn drop(&mut self) {
            let _ = self.canvas.remove_event_listener_with_callback_and_bool(
                "touchcancel",
                self.wake_touch_cancel.as_ref().unchecked_ref(),
                true,
            );
        }
    }

    #[wasm_bindgen]
    pub async fn start(canvas: HtmlCanvasElement) -> Result<(), JsValue> {
        eframe::WebRunner::new()
            .start(
                canvas.clone(),
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    let editor = Editor::new(cc)?;
                    // eframe records Touch::Cancel without waking the event loop.
                    // Capture the occurrence and let the editor consume it that frame.
                    let ctx = cc.egui_ctx.clone();
                    let wake_touch_cancel = Closure::new(move || ctx.request_repaint());
                    canvas
                        .add_event_listener_with_callback_and_bool(
                            "touchcancel",
                            wake_touch_cancel.as_ref().unchecked_ref(),
                            true,
                        )
                        .map_err(|error| {
                            format!("Could not observe touch cancellation: {error:?}")
                        })?;
                    Ok(Box::new(WebEditor {
                        editor,
                        canvas,
                        wake_touch_cancel,
                    }))
                }),
            )
            .await
    }
}
