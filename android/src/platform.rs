//! `lyricom_ui::Platform` on Android: the system file picker, the clipboard, the gallery and the
//! share sheet through `Bridge`, the app's own storage, and the NDK media backend.

use crate::bridge::Bridge;
use lyricom::export;
use lyricom_ui::{Insets, PickKind, Platform};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct AndroidPlatform {
    bridge: Bridge,
    /// The system picker is open; its answer comes from `Bridge::take_picked`.
    waiting: AtomicBool,
    /// An answer known right away (Android has no save dialog: saves go into app storage).
    ready: Mutex<Option<Vec<PathBuf>>>,
}

impl AndroidPlatform {
    pub fn new(bridge: Bridge) -> AndroidPlatform {
        AndroidPlatform { bridge, waiting: AtomicBool::new(false), ready: Mutex::new(None) }
    }

    /// `files/<name>`, created.
    fn folder(&self, name: &str) -> Option<PathBuf> {
        let dir = self.bridge.files_dir()?.join(name);
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    }

    fn open(&self, mimes: &[&str], multiple: bool) {
        for mime in mimes {
            match self.bridge.pick_files(mime, multiple) {
                Ok(()) => {
                    self.waiting.store(true, Ordering::Relaxed);
                    return;
                }
                Err(e) => log::warn!("picker for {mime} failed: {e}"),
            }
        }
        *self.ready.lock().unwrap() = Some(Vec::new());
    }
}

/// `name` in `dir`, with `-2`, `-3`... before the extension when it is taken.
fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|n| dir.join(format!("{stem}-{n}{ext}"))).find(|p| !p.exists()).unwrap()
}

fn mime_of(path: &Path) -> &'static str {
    let s = path.to_string_lossy().to_ascii_lowercase();
    if s.starts_with("content://") {
        // gallery URIs name their collection
        return if s.contains("/images/") {
            "image/png"
        } else if s.contains("/audio/") {
            "audio/mp4"
        } else {
            "video/mp4"
        };
    }
    match path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webm") => "video/webm",
        Some("m4a") => "audio/mp4",
        Some("zip") => "application/zip",
        Some("lyricom" | "json") => "application/json",
        _ => "video/mp4",
    }
}

impl Platform for AndroidPlatform {
    fn pick(&self, kind: PickKind) {
        let now = |p: Option<PathBuf>| *self.ready.lock().unwrap() = Some(p.into_iter().collect());
        match kind {
            // "audio/*" hides MP4 videos, whose sound can be the song
            PickKind::Song | PickKind::OpenProject { .. } => self.open(&["*/*"], false),
            // .lrc files usually have no text type, so octet-stream files are offered too
            PickKind::Lyrics => self.open(&["text/*,application/octet-stream", "*/*"], false),
            PickKind::Photos => self.open(&["image/*"], true),
            PickKind::Backup => self.open(&["application/zip,application/octet-stream", "*/*"], false),
            PickKind::SaveProject { name, .. } => now(self.folder("projects").map(|d| unique(&d, &name))),
            PickKind::SaveFile { name, .. } => now(self.folder("exports").map(|d| unique(&d, &name))),
            PickKind::Folder { .. } => now(self.folder("exports")),
        }
    }

    fn poll_pick(&self) -> Option<Vec<PathBuf>> {
        if let Some(r) = self.ready.lock().unwrap().take() {
            return Some(r);
        }
        if !self.waiting.load(Ordering::Relaxed) {
            return None;
        }
        match self.bridge.take_picked() {
            Ok(Some(files)) => {
                self.waiting.store(false, Ordering::Relaxed);
                Some(files)
            }
            Ok(None) => None,
            Err(e) => {
                log::error!("reading the picker result failed: {e}");
                self.waiting.store(false, Ordering::Relaxed);
                Some(Vec::new())
            }
        }
    }

    fn clipboard_text(&self) -> Option<String> {
        self.bridge.paste().map_err(|e| log::warn!("paste failed: {e}")).ok().filter(|t| !t.is_empty())
    }

    fn set_clipboard_text(&self, text: &str) {
        if let Err(e) = self.bridge.copy(text) {
            log::warn!("copy failed: {e}");
        }
    }

    /// There is no file manager to show a file in, so it opens the share sheet.
    fn reveal(&self, path: &Path) {
        if let Err(e) = self.share(path) {
            log::warn!("share failed: {e}");
        }
    }

    fn data_dir(&self) -> Option<PathBuf> {
        self.bridge.files_dir()
    }

    fn temp_dir(&self) -> PathBuf {
        // android_main points TMPDIR at the app's cache folder
        std::env::temp_dir()
    }

    /// Copies the file into Movies/Lyricom (videos), Pictures/Lyricom (images) or Music/Lyricom (audio); returns
    /// its content:// URI.
    fn save_to_gallery(&self, path: &Path) -> Result<PathBuf, String> {
        let name = path.file_name().map_or_else(|| "lyricom".into(), |n| n.to_string_lossy().to_string());
        self.bridge.save_to_gallery(path, mime_of(path), &name).map(PathBuf::from)
    }

    /// Media goes through the gallery; other files (project backups) through Downloads.
    fn share(&self, path: &Path) -> Result<(), String> {
        let mime = mime_of(path);
        let uri = if path.to_string_lossy().starts_with("content://") {
            path.to_path_buf()
        } else if mime.starts_with("application/") {
            self.save_to_downloads(path)?
        } else {
            self.save_to_gallery(path)?
        };
        let mime = if mime.starts_with("application/") { mime } else { mime_of(&uri) };
        self.bridge.share(&uri.to_string_lossy(), mime)
    }

    /// Copies the file into Downloads/Lyricom; returns its content:// URI.
    fn save_to_downloads(&self, path: &Path) -> Result<PathBuf, String> {
        let name = path.file_name().map_or_else(|| "lyricom".into(), |n| n.to_string_lossy().to_string());
        self.bridge.save_to_downloads(path, mime_of(path), &name).map(PathBuf::from)
    }

    fn ffmpeg(&self) -> Option<PathBuf> {
        export::media_backend()
    }

    fn insets(&self) -> Insets {
        match self.bridge.insets() {
            Ok([left, top, right, bottom, keyboard]) => Insets { left, top, right, bottom, keyboard },
            Err(e) => {
                log::warn!("insets: {e}");
                Insets::default()
            }
        }
    }

    fn leave(&self) {
        if let Err(e) = self.bridge.move_to_back() {
            log::warn!("move to back failed: {e}");
        }
    }
}
