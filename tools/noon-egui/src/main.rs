#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    noon_egui_prototype::run_native()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
