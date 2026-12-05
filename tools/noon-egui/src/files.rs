use std::{cell::RefCell, rc::Rc};

use eframe::egui;

pub struct OpenedProject {
    pub name: String,
    pub bytes: Vec<u8>,
}

type OpenResult = Result<Option<OpenedProject>, String>;

pub struct ProjectPicker {
    result: Rc<RefCell<Option<OpenResult>>>,
    #[cfg(target_arch = "wasm32")]
    input: web_sys::HtmlInputElement,
    #[cfg(target_arch = "wasm32")]
    _listener: wasm_bindgen::closure::Closure<dyn Fn(web_sys::Event)>,
}

impl ProjectPicker {
    pub fn take(&self) -> Option<OpenResult> {
        self.result.borrow_mut().take()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn pick_project(ctx: &egui::Context) -> Result<ProjectPicker, String> {
    let result = project_dialog()
        .pick_file()
        .map(|path| {
            let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
            Ok(OpenedProject {
                name: file_name(&path),
                bytes,
            })
        })
        .transpose();
    ctx.request_repaint();
    Ok(ProjectPicker {
        result: Rc::new(RefCell::new(Some(result))),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn project_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("Noon drawing", &["noon"])
}

#[cfg(not(target_arch = "wasm32"))]
fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "drawing.noon".to_owned())
}

#[cfg(target_arch = "wasm32")]
pub fn pick_project(ctx: &egui::Context) -> Result<ProjectPicker, String> {
    use wasm_bindgen::{closure::Closure, JsCast};
    use wasm_bindgen_futures::{spawn_local, JsFuture};
    use web_sys::{Event, HtmlInputElement};

    let create_picker = || {
        let document = browser_document()?;
        let input: HtmlInputElement = document.create_element("input")?.dyn_into()?;
        input.set_type("file");
        input.set_accept(".noon");
        input.set_hidden(true);
        let result = Rc::new(RefCell::new(None));
        let listener = {
            let result = result.clone();
            let ctx = ctx.clone();
            Closure::<dyn Fn(Event)>::new(move |event: Event| {
                let file = event
                    .target()
                    .and_then(|target| target.dyn_into::<HtmlInputElement>().ok())
                    .and_then(|input| input.files())
                    .and_then(|files| files.item(0));
                let Some(file) = file else {
                    result.replace(Some(Ok(None)));
                    ctx.request_repaint();
                    return;
                };
                let result = result.clone();
                let ctx = ctx.clone();
                spawn_local(async move {
                    let opened = JsFuture::from(file.array_buffer())
                        .await
                        .map(|buffer| {
                            Some(OpenedProject {
                                name: file.name(),
                                bytes: js_sys::Uint8Array::new(&buffer).to_vec(),
                            })
                        })
                        .map_err(|error| browser_error(error, "Could not read the drawing."));
                    result.replace(Some(opened));
                    ctx.request_repaint();
                });
            })
        };
        input.set_onchange(Some(listener.as_ref().unchecked_ref()));
        input.set_oncancel(Some(listener.as_ref().unchecked_ref()));
        document
            .body()
            .ok_or("Browser page unavailable")?
            .append_child(&input)?;
        input.click();
        Ok(ProjectPicker {
            result,
            input,
            _listener: listener,
        })
    };
    create_picker().map_err(|error| browser_error(error, "Could not open the file picker."))
}

#[cfg(target_arch = "wasm32")]
impl Drop for ProjectPicker {
    fn drop(&mut self) {
        self.input.set_onchange(None);
        self.input.set_oncancel(None);
        self.input.remove();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_project(name: &str, bytes: &[u8]) -> Result<Option<String>, String> {
    let Some(path) = project_dialog().set_file_name(name).save_file() else {
        return Ok(None);
    };
    write_file(&path, bytes).map_err(|error| error.to_string())?;
    Ok(Some(file_name(&path)))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::{io::Write as _, path::Path};

    let parent = path
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty());
    let mut pending = tempfile::NamedTempFile::new_in(parent.unwrap_or(Path::new(".")))?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    pending.persist(path)?;
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn native_save_publishes_a_complete_file_at_the_chosen_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.noon");
    write_file(&path, b"first drawing").unwrap();
    write_file(&path, b"revised drawing").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"revised drawing");
    assert!(write_file(directory.path(), b"invalid destination").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"revised drawing");
}

#[cfg(target_arch = "wasm32")]
pub fn save_project(name: &str, bytes: &[u8]) -> Result<Option<String>, String> {
    download(name, bytes, "application/json")?;
    Ok(Some(name.to_owned()))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn export_frame(name: &str, png: &[u8]) -> Result<Option<String>, String> {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("PNG image", &["png"])
        .set_file_name(name)
        .save_file()
    else {
        return Ok(None);
    };
    write_file(&path, png).map_err(|error| error.to_string())?;
    Ok(Some(file_name(&path)))
}

#[cfg(target_arch = "wasm32")]
pub fn export_frame(name: &str, png: &[u8]) -> Result<Option<String>, String> {
    download(name, png, "image/png")?;
    Ok(Some(name.to_owned()))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_python(path: &str, source: &str) -> Result<(), String> {
    use std::{fs::OpenOptions, io::Write as _};

    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(source.as_bytes()))
        .map_err(|error| error.to_string())
}

#[cfg(target_arch = "wasm32")]
pub fn save_python(name: &str, source: &str) -> Result<(), String> {
    download(name, source.as_bytes(), "text/x-python;charset=utf-8")
}

#[cfg(target_arch = "wasm32")]
fn browser_document() -> Result<web_sys::Document, wasm_bindgen::JsValue> {
    web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| "Browser document unavailable".into())
}

#[cfg(target_arch = "wasm32")]
fn browser_error(error: wasm_bindgen::JsValue, fallback: &str) -> String {
    error.as_string().unwrap_or_else(|| fallback.to_owned())
}

#[cfg(target_arch = "wasm32")]
fn download(name: &str, bytes: &[u8], mime: &str) -> Result<(), String> {
    use wasm_bindgen::{closure::Closure, JsCast};
    use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};

    if name.is_empty() || name.contains(['/', '\\']) {
        return Err("Enter a file name without directories.".to_owned());
    }
    let start_download = || {
        let window = web_sys::window().ok_or("Browser window unavailable")?;
        let document = browser_document()?;
        let link: HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
        let parts = js_sys::Array::of1(js_sys::Uint8Array::from(bytes).as_ref());
        let options = BlobPropertyBag::new();
        options.set_type(mime);
        let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)?;
        let url = Url::create_object_url_with_blob(&blob)?;
        link.set_href(&url);
        link.set_download(name);
        link.click();
        // The browser consumes the URL asynchronously after the click.
        let revoke = Closure::once_into_js(move || {
            let _ = Url::revoke_object_url(&url);
        });
        window
            .set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 1000)?;
        Ok(())
    };
    start_download()
        .map_err(|error| browser_error(error, "The browser could not start the download."))
}
