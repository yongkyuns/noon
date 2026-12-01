//! CPython handles for the shared Rust Code constructor and retained listing.
use crate::{
    context::{Context, Store},
    engine_error,
    family::FamilyHandle,
    text::FontFace,
};
use noon::integration::code_input;
use pyo3::prelude::*;
use std::rc::Rc;

#[pyclass(skip_from_py_object, module = "_noon_native")]
struct CodeOptions(noon::CodeOptions);

#[pymethods]
impl CodeOptions {
    #[new]
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (language, source_path, formatter_style, tab_width, add_line_numbers, line_numbers_from, background))]
    fn new(
        language: Option<String>,
        source_path: Option<String>,
        formatter_style: String,
        tab_width: f64,
        add_line_numbers: bool,
        line_numbers_from: f64,
        background: &str,
    ) -> PyResult<Self> {
        code_input::options(
            language,
            source_path,
            formatter_style,
            tab_width,
            add_line_numbers,
            line_numbers_from,
            background,
        )
        .map(Self)
        .map_err(engine_error)
    }

    #[pyo3(name = "setParagraph")]
    fn set_paragraph(
        &mut self,
        font: String,
        font_size: f64,
        line_spacing: f64,
        disable_ligatures: bool,
        font_face: Option<&FontFace>,
    ) -> PyResult<()> {
        self.0.paragraph_config = code_input::paragraph(
            font,
            font_size,
            line_spacing,
            disable_ligatures,
            font_face.map(|input| input.face.clone()),
        )
        .map_err(engine_error)?;
        Ok(())
    }

    #[pyo3(name = "setBackgroundGeometry")]
    fn set_background_geometry(&mut self, buff: f64, corner_radius: f64) {
        self.0.background_config.buff = buff;
        self.0.background_config.corner_radius = corner_radius;
    }

    #[pyo3(name = "setBackgroundOpacity")]
    fn set_background_opacity(&mut self, opacity: f64) {
        self.0.background_config.fill_opacity = opacity;
    }

    #[pyo3(name = "setBackgroundFill")]
    fn set_background_fill(&mut self, red: f64, green: f64, blue: f64, alpha: f64) -> PyResult<()> {
        self.0.background_config.fill_color =
            Some(code_input::color(red, green, blue, alpha).map_err(engine_error)?);
        Ok(())
    }

    #[pyo3(name = "setBackgroundStroke")]
    fn set_background_stroke(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
        width: f64,
        opacity: f64,
    ) -> PyResult<()> {
        self.0.background_config.stroke_color =
            code_input::color(red, green, blue, alpha).map_err(engine_error)?;
        self.0.background_config.stroke_width = width;
        self.0.background_config.stroke_opacity = opacity;
        Ok(())
    }

    #[pyo3(name = "setLineNumberLayout")]
    fn set_line_number_layout(&mut self, min_digits: f64, font_size: Option<f64>) -> PyResult<()> {
        code_input::line_number_layout(&mut self.0, min_digits, font_size).map_err(engine_error)
    }

    #[pyo3(name = "setLineNumberColor")]
    fn set_line_number_color(
        &mut self,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> PyResult<()> {
        self.0.line_number_config.color =
            Some(code_input::color(red, green, blue, alpha).map_err(engine_error)?);
        Ok(())
    }

    #[pyo3(name = "setSyntaxColor")]
    fn set_syntax_color(
        &mut self,
        category: &str,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> PyResult<()> {
        let color = code_input::color(red, green, blue, alpha).map_err(engine_error)?;
        code_input::set_syntax_color(&mut self.0, category, color).map_err(engine_error)
    }

    #[pyo3(name = "setTokenColor")]
    fn set_token_color(
        &mut self,
        token: String,
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    ) -> PyResult<()> {
        let color = code_input::color(red, green, blue, alpha).map_err(engine_error)?;
        code_input::set_token_color(&mut self.0, token, color).map_err(engine_error)
    }

    #[pyo3(name = "setReservedSource")]
    fn set_reserved_source(&mut self, source: String) {
        self.0.reserved_source = Some(source);
    }

    #[pyo3(name = "setLineCapacity")]
    fn set_line_capacity(&mut self, capacity: f64) -> PyResult<()> {
        self.0.line_capacity =
            Some(code_input::line_index("line_capacity", capacity).map_err(engine_error)?);
        Ok(())
    }

    fn free(&self) {}
}

#[pyclass(
    name = "CodeHighlightOptions",
    skip_from_py_object,
    module = "_noon_native"
)]
struct CodeHighlightInput(noon::CodeHighlightOptions);

#[pymethods]
impl CodeHighlightInput {
    #[new]
    #[pyo3(signature = (include_line_numbers, padding, fill_opacity, rgba))]
    fn new(
        include_line_numbers: bool,
        padding: Option<f64>,
        fill_opacity: Option<f64>,
        rgba: Option<Vec<f64>>,
    ) -> PyResult<Self> {
        code_input::highlight_options(include_line_numbers, padding, fill_opacity, rgba.as_deref())
            .map(Self)
            .map_err(engine_error)
    }
}

#[pyclass(unsendable, skip_from_py_object, module = "_noon_native")]
struct CodeRowEdit(noon::CodeLineReplacement);

#[pymethods]
impl CodeRowEdit {
    fn previous(&self) -> crate::mobject::MobjectHandle {
        crate::mobject::MobjectHandle::from_semantic_mobject(self.0.previous.clone())
    }

    fn current(&self) -> crate::mobject::MobjectHandle {
        crate::mobject::MobjectHandle::from_semantic_mobject(self.0.current.clone())
    }

    fn free(&self) {}
}

#[pyclass(unsendable, skip_from_py_object, module = "_noon_native")]
struct CodeLineSplice(noon::CodeLineSplice);

#[pymethods]
impl CodeLineSplice {
    fn removed(&self) -> Vec<crate::mobject::MobjectHandle> {
        self.0
            .removed
            .iter()
            .cloned()
            .map(crate::mobject::MobjectHandle::from_semantic_mobject)
            .collect()
    }

    fn inserted(&self) -> Vec<crate::mobject::MobjectHandle> {
        self.0
            .inserted
            .iter()
            .cloned()
            .map(crate::mobject::MobjectHandle::from_semantic_mobject)
            .collect()
    }

    fn free(&self) {}
}

#[pyclass(unsendable, skip_from_py_object, module = "_noon_native")]
struct CodeHandle(noon::Code);

#[pymethods]
impl CodeHandle {
    fn family(&self) -> FamilyHandle {
        FamilyHandle::from_semantic_family(self.0.family().clone())
    }

    fn background(&self) -> FamilyHandle {
        FamilyHandle::from_semantic_family(self.0.background().clone())
    }

    #[pyo3(name = "codeLines")]
    fn code_lines(&self) -> FamilyHandle {
        FamilyHandle::from_semantic_family(self.0.code_lines().clone())
    }

    #[pyo3(name = "replaceLine", signature = (index, source, context))]
    fn replace_line(
        &self,
        index: f64,
        source: &str,
        context: Option<&mut Context>,
    ) -> PyResult<CodeRowEdit> {
        let index = code_input::line_index("line index", index).map_err(engine_error)?;
        let edited = match context {
            Some(context) => {
                context.available()?;
                context.scene.replace_code_line(&self.0, index, source)
            }
            None => self.0.replace_line(index, source),
        };
        edited.map(CodeRowEdit).map_err(engine_error)
    }

    #[pyo3(name = "spliceLines", signature = (start, stop, replacement, context))]
    fn splice_lines(
        &self,
        start: f64,
        stop: f64,
        replacement: Vec<String>,
        context: Option<&mut Context>,
    ) -> PyResult<CodeLineSplice> {
        let range = code_input::splice_range(start, stop).map_err(engine_error)?;
        let rows = replacement.iter().map(String::as_str).collect::<Vec<_>>();
        let edited = match context {
            Some(context) => {
                context.available()?;
                context.scene.splice_code_lines(&self.0, range, &rows)
            }
            None => self.0.splice_lines(range, &rows),
        };
        edited.map(CodeLineSplice).map_err(engine_error)
    }

    fn highlights(&self) -> FamilyHandle {
        FamilyHandle::from_semantic_family(self.0.highlights().clone())
    }

    #[pyo3(name = "lineRegion", signature = (start, stop, options, attached, context))]
    fn line_region(
        &self,
        start: f64,
        stop: Option<f64>,
        options: &CodeHighlightInput,
        attached: bool,
        context: Option<&mut Context>,
    ) -> PyResult<crate::mobject::MobjectHandle> {
        let range = code_input::line_range(start, stop).map_err(engine_error)?;
        let result = match context {
            Some(context) => {
                context.available()?;
                context
                    .scene
                    .code_line_highlight(&self.0, range, options.0, attached)
            }
            None if attached => self.0.highlight_lines(range, options.0),
            None => self.0.get_highlighted_lines(range, options.0),
        };
        result
            .map(crate::mobject::MobjectHandle::from_semantic_mobject)
            .map_err(engine_error)
    }

    #[pyo3(name = "lineNumbers")]
    fn line_numbers(&self) -> Option<FamilyHandle> {
        self.0
            .line_numbers()
            .cloned()
            .map(FamilyHandle::from_semantic_family)
    }

    #[pyo3(name = "lineSources")]
    fn line_sources(&self) -> PyResult<Vec<String>> {
        self.0
            .line_sources()
            .map(|sources| sources.iter().map(ToString::to_string).collect())
            .map_err(engine_error)
    }

    #[pyo3(name = "lineNumberSources")]
    fn line_number_sources(&self) -> PyResult<Vec<String>> {
        self.0
            .line_number_sources()
            .map(|sources| sources.iter().map(ToString::to_string).collect())
            .map_err(engine_error)
    }
}

#[pyfunction]
#[pyo3(signature = (store, source, options, context))]
fn create_code(
    store: &Store,
    source: &str,
    options: &CodeOptions,
    context: Option<&mut Context>,
) -> PyResult<CodeHandle> {
    let options = options.0.clone();
    match context {
        Some(context) => {
            context.available()?;
            noon::Code::new(&mut context.scene, source, options)
        }
        None => noon::Code::in_store(Rc::clone(&store.semantics), source, options),
    }
    .map(CodeHandle)
    .map_err(engine_error)
}

#[pyfunction]
fn code_from_family(family: &FamilyHandle) -> PyResult<CodeHandle> {
    noon::Code::from_family(family.family.clone())
        .map(CodeHandle)
        .map_err(engine_error)
}

#[pyfunction]
fn code_styles_list() -> Vec<String> {
    noon::Code::get_styles_list()
}

#[pyfunction]
fn code_languages_list() -> Vec<String> {
    noon::Code::get_languages_list()
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<CodeOptions>()?;
    module.add_class::<CodeHighlightInput>()?;
    module.add_class::<CodeHandle>()?;
    module.add_class::<CodeLineSplice>()?;
    module.add_class::<CodeRowEdit>()?;
    module.add_function(wrap_pyfunction!(create_code, module)?)?;
    module.add_function(wrap_pyfunction!(code_from_family, module)?)?;
    module.add_function(wrap_pyfunction!(code_styles_list, module)?)?;
    module.add_function(wrap_pyfunction!(code_languages_list, module)?)
}
