use super::wasm::CanonicalAuthoringSceneContext;
use crate::{
    authoring_error::js_error, WasmAuthoringMobjectHandle, WasmCodeHandle,
    WasmCodeHighlightOptions, WasmCodeLineSplice, WasmCodeOptions, WasmCodeRowEdit,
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

    #[wasm_bindgen(js_name = replaceCodeLine)]
    pub fn replace_code_line(
        &mut self,
        code: &WasmCodeHandle,
        index: f64,
        source: &str,
    ) -> Result<WasmCodeRowEdit, JsValue> {
        let index =
            noon::integration::code_input::line_index("line index", index).map_err(js_error)?;
        self.inner
            .local_authoring_scene()
            .map_err(js_error)?
            .replace_code_line(&code.code, index, source)
            .map(WasmCodeRowEdit)
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = spliceCodeLines)]
    pub fn splice_code_lines(
        &mut self,
        code: &WasmCodeHandle,
        start: f64,
        stop: f64,
        replacement: Vec<String>,
    ) -> Result<WasmCodeLineSplice, JsValue> {
        let range = noon::integration::code_input::splice_range(start, stop).map_err(js_error)?;
        let rows = replacement.iter().map(String::as_str).collect::<Vec<_>>();
        self.inner
            .local_authoring_scene()
            .map_err(js_error)?
            .splice_code_lines(&code.code, range, &rows)
            .map(WasmCodeLineSplice)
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
