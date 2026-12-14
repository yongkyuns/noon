use eframe::egui;

use crate::document::Document;

const AUTOSAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(750);

pub struct Recovery {
    storage: Option<RecoveryStorage>,
    observed: (u64, bool),
    written: Option<u64>,
    deadline: Option<f64>,
    preserved_reason: Option<String>,
}

impl Recovery {
    pub fn new() -> Self {
        Self {
            storage: RecoveryStorage::new(),
            observed: (0, false),
            written: None,
            deadline: None,
            preserved_reason: None,
        }
    }

    pub fn load(&self) -> Result<Option<Vec<u8>>, String> {
        self.storage
            .as_ref()
            .map_or(Ok(None), RecoveryStorage::load)
    }

    pub fn preserve_unreadable(&mut self, reason: String) {
        self.preserved_reason = Some(reason);
        self.deadline = None;
    }

    pub fn preserved_reason(&self) -> Option<&str> {
        self.preserved_reason.as_deref()
    }

    pub fn discard_preserved(&mut self) -> Result<(), String> {
        if let Some(storage) = &self.storage {
            storage.clear()?;
        }
        self.preserved_reason = None;
        self.observed = (0, false);
        self.written = None;
        self.deadline = None;
        Ok(())
    }

    pub fn clear(&mut self) -> Result<(), String> {
        if self.preserved_reason.is_some() {
            return Ok(());
        }
        self.deadline = None;
        self.written = None;
        self.storage.as_ref().map_or(Ok(()), RecoveryStorage::clear)
    }

    pub fn follow(&mut self, document: &Document) {
        self.deadline = None;
        self.observed = document.recovery_checkpoint();
        // A replacement starts clean or was loaded from the recovery copy.
        self.written = self.observed.1.then_some(self.observed.0);
    }

    pub fn tick(&mut self, ctx: &egui::Context, document: &Document) -> Result<(), String> {
        if self.preserved_reason.is_some() {
            return Ok(());
        }
        let checkpoint = document.recovery_checkpoint();
        let now = ctx.input(|input| input.time);
        if self.observed != checkpoint {
            self.observed = checkpoint;
            if !document.is_dirty() {
                return self.clear();
            }
            self.deadline = Some(now + AUTOSAVE_DELAY.as_secs_f64());
        }
        if let Some(deadline) = self.deadline {
            if now >= deadline {
                self.deadline = None;
                self.flush(document)?;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(deadline - now));
            }
        }
        Ok(())
    }

    pub fn flush(&mut self, document: &Document) -> Result<(), String> {
        self.flush_with_bytes(document, None)
    }

    pub fn flush_with_bytes(
        &mut self,
        document: &Document,
        prepared: Option<&[u8]>,
    ) -> Result<(), String> {
        let (sequence, dirty) = document.recovery_checkpoint();
        if self.preserved_reason.is_some() || !dirty || self.written == Some(sequence) {
            return Ok(());
        }
        let storage = self
            .storage
            .as_ref()
            .ok_or("Recovery storage is unavailable.")?;
        let encoded;
        let bytes = if let Some(prepared) = prepared {
            prepared
        } else {
            encoded = document
                .project_bytes()
                .map_err(|error| error.to_string())?;
            &encoded
        };
        storage.save(bytes)?;
        self.observed = (sequence, dirty);
        self.written = Some(sequence);
        self.deadline = None;
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn recovery_preserves_a_committed_document_without_marking_it_saved() {
    use noon_core::{Color, Vec2};

    let root = tempfile::tempdir().unwrap();
    let mut recovery = Recovery {
        storage: Some(RecoveryStorage(
            root.path().join("noon").join("recovery.noon"),
        )),
        observed: (0, false),
        written: None,
        deadline: None,
        preserved_reason: None,
    };
    let mut drawing = Document::new().unwrap();
    drawing
        .add_shape(
            crate::document::Shape::Rectangle,
            Vec2::ZERO,
            Vec2::new(2.0, 1.0),
            Color::BLUE,
            false,
        )
        .unwrap();
    recovery.flush(&drawing).unwrap();
    assert!(drawing.is_dirty());
    let bytes = recovery.load().unwrap().unwrap();
    let mut restored = Document::open_project(&bytes).unwrap();
    restored.mark_recovered();
    assert!(restored.is_dirty());
    assert_eq!(
        restored.project_bytes().unwrap(),
        drawing.project_bytes().unwrap()
    );
    recovery.clear().unwrap();
    assert!(recovery.load().unwrap().is_none());

    let unreadable = br#"{"version":99}"#;
    recovery.storage.as_ref().unwrap().save(unreadable).unwrap();
    recovery.preserve_unreadable("Requires a newer build.".into());
    recovery.flush(&drawing).unwrap();
    recovery.flush_with_bytes(&drawing, Some(&bytes)).unwrap();
    recovery.clear().unwrap();
    assert_eq!(recovery.load().unwrap().unwrap(), unreadable);
    recovery.discard_preserved().unwrap();
    assert!(recovery.load().unwrap().is_none());
    recovery.flush(&drawing).unwrap();
    assert_eq!(recovery.load().unwrap().unwrap(), bytes);
}

#[cfg(not(target_arch = "wasm32"))]
struct RecoveryStorage(std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl RecoveryStorage {
    fn new() -> Option<Self> {
        Some(Self(
            dirs::data_local_dir()?
                .join("NoonSketch")
                .join("recovery.noon"),
        ))
    }

    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        let directory = self
            .0
            .parent()
            .expect("the recovery file has a parent directory");
        std::fs::create_dir_all(directory)
            .and_then(|()| crate::files::write_file(&self.0, bytes))
            .map_err(|error| error.to_string())
    }

    fn clear(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.0) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(target_arch = "wasm32")]
struct RecoveryStorage(web_sys::Storage);

#[cfg(target_arch = "wasm32")]
impl RecoveryStorage {
    const KEY: &'static str = "noon-sketch-recovery";

    fn new() -> Option<Self> {
        web_sys::window()?
            .session_storage()
            .ok()
            .flatten()
            .map(Self)
    }

    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        self.0
            .get_item(Self::KEY)
            .map(|value| value.map(String::into_bytes))
            .map_err(|_| "The browser could not read the recovery copy.".to_owned())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        let json = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
        self.0
            .set_item(Self::KEY, json)
            .map_err(|_| "The browser could not store the recovery copy.".to_owned())
    }

    fn clear(&self) -> Result<(), String> {
        self.0
            .remove_item(Self::KEY)
            .map_err(|_| "The browser could not remove the recovery copy.".to_owned())
    }
}
