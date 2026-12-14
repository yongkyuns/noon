use std::{cell::RefCell, rc::Rc};

use eframe::egui;

pub struct OpenedProject {
    pub file: ProjectFile,
    pub bytes: Vec<u8>,
}

pub struct ProjectFile {
    pub name: String,
    #[cfg(not(target_arch = "wasm32"))]
    destination: Option<DiskProject>,
}

impl ProjectFile {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            #[cfg(not(target_arch = "wasm32"))]
            destination: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn at_path(path: std::path::PathBuf, bytes: &[u8]) -> Self {
        Self {
            name: file_name(&path),
            destination: Some(DiskProject {
                path,
                fingerprint: fingerprint(bytes),
            }),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_destination(&self) -> bool {
        self.destination.is_some()
    }
}

#[derive(Clone, Copy)]
pub enum SaveDestination {
    Current,
    #[cfg(not(target_arch = "wasm32"))]
    Choose,
}

#[cfg(not(target_arch = "wasm32"))]
struct DiskProject {
    path: std::path::PathBuf,
    fingerprint: (usize, u64),
}

#[cfg(not(target_arch = "wasm32"))]
fn fingerprint(bytes: &[u8]) -> (usize, u64) {
    use std::hash::{DefaultHasher, Hasher};

    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    (bytes.len(), hash.finish())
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
        .map(|path| read_project(&path))
        .transpose();
    ctx.request_repaint();
    Ok(ProjectPicker {
        result: Rc::new(RefCell::new(Some(result))),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn read_project(path: &std::path::Path) -> Result<OpenedProject, String> {
    let resolved = path.canonicalize().map_err(|error| error.to_string())?;
    if !resolved
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Choose a drawing file.".to_owned());
    }
    let bytes = std::fs::read(&resolved).map_err(|error| error.to_string())?;
    let mut file = ProjectFile::at_path(resolved, &bytes);
    file.name = file_name(path);
    Ok(OpenedProject { file, bytes })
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
                                file: ProjectFile::named(file.name()),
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
pub fn save_project(
    file: &ProjectFile,
    bytes: &[u8],
    destination: SaveDestination,
) -> Result<Option<ProjectFile>, String> {
    if let (SaveDestination::Current, Some(disk)) = (destination, &file.destination) {
        save_in_place(disk, bytes)?;
        let mut saved = ProjectFile::at_path(disk.path.clone(), bytes);
        saved.name.clone_from(&file.name);
        return Ok(Some(saved));
    }
    let mut dialog = project_dialog().set_file_name(&file.name);
    if let Some(directory) = file
        .destination
        .as_ref()
        .and_then(|disk| disk.path.parent())
    {
        dialog = dialog.set_directory(directory);
    }
    let Some(path) = dialog.save_file() else {
        return Ok(None);
    };
    write_file(&path, bytes).map_err(|error| error.to_string())?;
    Ok(Some(ProjectFile::at_path(path, bytes)))
}

#[cfg(not(target_arch = "wasm32"))]
fn save_in_place(disk: &DiskProject, bytes: &[u8]) -> Result<(), String> {
    use std::{fs, io::Read as _};

    let changed = "The file changed or moved since it was opened or saved. Use Save drawing as… to save your edits.";
    let pending = prepare_file(&disk.path, bytes).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(&disk.path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => changed.to_owned(),
        _ => error.to_string(),
    })?;
    let (length, _) = disk.fingerprint;
    if !metadata.is_file() || metadata.len() != length as u64 {
        return Err(changed.to_owned());
    }
    if metadata.permissions().readonly() {
        return Err("The file is read-only. Use Save drawing as… to save your edits.".to_owned());
    }
    let mut before = Vec::new();
    fs::File::open(&disk.path)
        .and_then(|file| file.take(length as u64 + 1).read_to_end(&mut before))
        .map_err(|error| error.to_string())?;
    if fingerprint(&before) != disk.fingerprint {
        return Err(changed.to_owned());
    }
    pending
        .as_file()
        .set_permissions(metadata.permissions())
        .map_err(|error| error.to_string())?;
    pending
        .persist(&disk.path)
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    prepare_file(path, bytes)?.persist(path)?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn prepare_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    use std::{io::Write as _, path::Path};

    let parent = path
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty());
    let mut pending = tempfile::NamedTempFile::new_in(parent.unwrap_or(Path::new(".")))?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    Ok(pending)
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

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn native_save_updates_its_opened_file_and_keeps_external_changes() {
    use std::fs;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("test.noon");
    fs::write(&path, b"original").unwrap();
    let opened = read_project(&path).unwrap();
    assert_eq!(opened.bytes, b"original");

    let save = |file, bytes| save_project(file, bytes, SaveDestination::Current);
    let updated = save(&opened.file, b"revision one").unwrap().unwrap();
    let updated = save(&updated, b"revision two").unwrap().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"revision two");

    fs::write(&path, b"another edit").unwrap();
    let result = save(&updated, b"stale edit");
    assert!(matches!(result, Err(message) if message.contains("Save drawing as")));
    assert_eq!(fs::read(&path).unwrap(), b"another edit");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[cfg(target_arch = "wasm32")]
pub fn save_project(
    file: &ProjectFile,
    bytes: &[u8],
    _: SaveDestination,
) -> Result<Option<ProjectFile>, String> {
    download(&file.name, bytes, "application/json")?;
    Ok(Some(ProjectFile::named(&file.name)))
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
