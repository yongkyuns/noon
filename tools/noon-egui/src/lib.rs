mod canvas;
mod document;
mod editor;
mod files;
mod recovery;
mod theme;
#[cfg(target_arch = "wasm32")]
mod web_accessibility;
#[cfg(target_arch = "wasm32")]
mod web_pointer;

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

    use super::{web_accessibility::CanvasAccessibility, web_pointer::CanvasPointer, Editor};

    struct WebEditor {
        editor: Editor,
        accessibility: CanvasAccessibility,
        pointer: CanvasPointer,
        canvas: HtmlCanvasElement,
        wake_touch_cancel: Closure<dyn FnMut()>,
    }

    impl eframe::App for WebEditor {
        fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
            Some(self)
        }

        fn raw_input_hook(
            &mut self,
            ctx: &eframe::egui::Context,
            input: &mut eframe::egui::RawInput,
        ) {
            self.accessibility.receive(input);
            self.pointer.receive(ctx, input);
        }

        fn output_hook(
            &mut self,
            ctx: &eframe::egui::Context,
            output: &mut eframe::egui::FullOutput,
        ) {
            if let Some(update) = &output.platform_output.accesskit_update {
                if let Err(error) = self.accessibility.update(update) {
                    web_sys::console::error_1(&error);
                }
            }
            self.accessibility.apply_focus_request(ctx);
        }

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
    pub async fn start(canvas: HtmlCanvasElement) -> Result<js_sys::Function, JsValue> {
        let runner = eframe::WebRunner::new();
        runner
            .start(
                canvas.clone(),
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    let editor = Editor::new(cc)?;
                    let accessibility =
                        CanvasAccessibility::new(canvas.clone(), cc.egui_ctx.clone()).map_err(
                            |error| format!("Could not expose Sketch controls: {error:?}"),
                        )?;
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
                        accessibility,
                        pointer: CanvasPointer::default(),
                        canvas,
                        wake_touch_cancel,
                    }))
                }),
            )
            .await?;
        let checkpoint = Closure::<dyn Fn() -> Result<(), JsValue>>::new(move || {
            if let Some(mut app) = runner.app_mut::<WebEditor>() {
                app.editor
                    .flush_recovery()
                    .map_err(|error| JsValue::from_str(&error))?;
            }
            Ok(())
        });
        Ok(checkpoint.into_js_value().unchecked_into())
    }
}
