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

#[cfg(not(target_arch = "wasm32"))]
mod desktop;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::run_native;
#[cfg(target_arch = "wasm32")]
use editor::Editor;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::{cell::RefCell, rc::Rc};

    use wasm_bindgen::prelude::*;
    use web_sys::{Event, HtmlCanvasElement};

    use super::{web_accessibility::CanvasAccessibility, web_pointer::CanvasPointer, Editor};

    struct WebEditor {
        editor: Rc<RefCell<Option<Editor>>>,
        accessibility: CanvasAccessibility,
        pointer: CanvasPointer,
        canvas: HtmlCanvasElement,
        wake_touch_cancel: Closure<dyn FnMut()>,
    }

    impl eframe::App for WebEditor {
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
            let update = output.platform_output.accesskit_update.as_ref();
            if let Some(update) = update {
                if let Err(error) = self.accessibility.update(update) {
                    web_sys::console::error_1(&error);
                }
            }
            if self.accessibility.apply_focus_request(ctx) || output.platform_output.ime.is_some() {
                return;
            }
            if let Some(update) = update {
                self.accessibility
                    .follow_focus_from_text_agent(update.focus);
            }
        }

        fn ui(&mut self, ui: &mut eframe::egui::Ui, frame: &mut eframe::Frame) {
            if let Some(editor) = self.editor.borrow_mut().as_mut() {
                editor.ui(ui, frame);
            }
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
    pub struct Sketch {
        runner: eframe::WebRunner,
        editor: Rc<RefCell<Option<Editor>>>,
    }

    impl Default for Sketch {
        fn default() -> Self {
            Self {
                runner: eframe::WebRunner::new(),
                editor: Rc::default(),
            }
        }
    }

    #[wasm_bindgen]
    impl Sketch {
        #[wasm_bindgen(constructor)]
        pub fn new() -> Self {
            Self::default()
        }

        pub async fn start(&self, canvas: HtmlCanvasElement) -> Result<(), JsValue> {
            let editor = self.editor.clone();
            let result = self
                .runner
                .start(
                    canvas.clone(),
                    eframe::WebOptions::default(),
                    Box::new(move |cc| {
                        let accessibility =
                            CanvasAccessibility::new(canvas.clone(), cc.egui_ctx.clone()).map_err(
                                |error| format!("Could not expose Sketch controls: {error:?}"),
                            )?;
                        {
                            let mut current = editor.borrow_mut();
                            if let Some(open) = current.as_mut() {
                                open.restore_graphics(cc)?;
                            } else {
                                *current = Some(Editor::new(cc)?);
                            }
                        }
                        if let Some(render_state) = &cc.wgpu_render_state {
                            watch_device_loss(&render_state.device, &canvas);
                        }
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
                .await;
            if result.is_err() {
                self.runner.destroy();
            }
            result
        }

        pub fn checkpoint(&self) -> Result<(), JsValue> {
            self.editor
                .borrow_mut()
                .as_mut()
                .map_or(Ok(()), Editor::flush_recovery)
                .map_err(|error| JsValue::from_str(&error))
        }

        pub fn suspend(&self) -> Result<(), JsValue> {
            let saved = self
                .editor
                .borrow_mut()
                .as_mut()
                .map_or(Ok(()), Editor::suspend_graphics);
            self.runner.destroy();
            saved.map_err(|error| JsValue::from_str(&error))
        }
    }

    fn watch_device_loss(device: &eframe::wgpu::Device, canvas: &HtmlCanvasElement) {
        let id = canvas.id();
        let generation = canvas.get_attribute("data-renderer");
        device.set_device_lost_callback(move |_, _| {
            let canvas = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.get_element_by_id(&id));
            // A device may report loss after its canvas has been replaced.
            if let Some(canvas) =
                canvas.filter(|canvas| canvas.get_attribute("data-renderer") == generation)
            {
                if let Ok(event) = Event::new("noon-sketch-device-lost") {
                    let _ = canvas.dispatch_event(&event);
                }
            }
        });
    }
}
