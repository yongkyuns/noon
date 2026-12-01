use super::wasm::CanonicalAuthoringSceneContext;
use crate::{
    authoring_error::js_error, WasmAuthoringMobjectHandle, WasmCodeHandle,
    WasmCodeHighlightOptions, WasmCodeOptions,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
impl CanonicalAuthoringSceneContext {
    #[wasm_bindgen(js_name = codeLineRegion)]
    pub fn code_line_region(
        &mut self,
        code: &WasmCodeHandle,
        start: f64,
        stop: Option<f64>,
        options: &WasmCodeHighlightOptions,
        attached: bool,
    ) -> Result<WasmAuthoringMobjectHandle, JsValue> {
        let range = noon::integration::code_input::line_range(start, stop).map_err(js_error)?;
        self.inner
            .local_authoring_scene()
            .map_err(js_error)?
            .code_line_highlight(&code.code, range, options.0, attached)
            .map(WasmAuthoringMobjectHandle::from_semantic_mobject)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = createCode)]
    pub fn create_code(
        &mut self,
        source: &str,
        options: WasmCodeOptions,
    ) -> Result<WasmCodeHandle, JsValue> {
        noon::Code::new(
            self.inner.local_authoring_scene().map_err(js_error)?,
            source,
            options.options,
        )
        .map(WasmCodeHandle::new)
        .map_err(js_error)
    }
}
