mod canvas;
mod document;
mod editor;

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

    #[wasm_bindgen]
    pub async fn start(canvas: HtmlCanvasElement) -> Result<(), JsValue> {
        eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| Ok(Box::new(Editor::new(cc)?))),
            )
            .await
    }
}
