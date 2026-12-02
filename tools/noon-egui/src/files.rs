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
    use wasm_bindgen::{closure::Closure, JsCast, JsValue};
    use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};

    fn download(name: &str, source: &str) -> Result<(), JsValue> {
        let window = web_sys::window().ok_or("Browser window unavailable")?;
        let document = window.document().ok_or("Browser document unavailable")?;
        let link: HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
        let parts = js_sys::Array::of1(&source.into());
        let options = BlobPropertyBag::new();
        options.set_type("text/x-python;charset=utf-8");
        let blob = Blob::new_with_str_sequence_and_options(&parts, &options)?;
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
    }

    if name.is_empty() || name.contains(['/', '\\']) {
        return Err("Enter a file name without directories.".to_owned());
    }
    download(name, source).map_err(|error| {
        error
            .as_string()
            .unwrap_or_else(|| "The browser could not start the download.".to_owned())
    })
}
