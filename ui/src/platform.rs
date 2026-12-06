//! Everything OS-specific the editor needs, so one `State` runs on the desktop and on Android.

use std::path::{Path, PathBuf};

/// What a file picker should ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum PickKind {
    /// One song (audio or video file).
    Song,
    /// One lyrics file (.lrc / .txt).
    Lyrics,
    /// Any number of photos.
    Photos,
    /// A project to open, starting in `dir` when given.
    OpenProject { dir: Option<PathBuf> },
    /// Where to save a project, suggesting `name`.
    SaveProject { dir: Option<PathBuf>, name: String },
    /// Where to write an export file with extension `ext`, suggesting `name`.
    SaveFile { dir: Option<PathBuf>, name: String, ext: String },
    /// A folder to write into; `title` says what for.
    Folder { dir: Option<PathBuf>, title: String },
    /// A project library backup (.zip) to restore.
    Backup,
}

/// Screen edges covered by system bars and the soft keyboard, in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    /// Height of the on-screen keyboard; 0 when it is hidden.
    pub keyboard: f32,
}

/// OS services for [`crate::State`]. Stored as `Arc<dyn Platform>`, used from the UI thread.
///
/// File pickers are request + poll: [`Platform::pick`] starts one, and [`Platform::poll_pick`]
/// returns its answer once (on Android the system picker answers some frames later).
pub trait Platform: Send + Sync {
    /// Opens a picker. Only one is open at a time; `State` waits for its answer first.
    fn pick(&self, kind: PickKind);
    /// The answer to the last [`Platform::pick`], once: `Some` with the chosen paths (empty when
    /// cancelled), `None` while the picker is still open or when none was requested.
    fn poll_pick(&self) -> Option<Vec<PathBuf>>;
    /// Text on the system clipboard, if any.
    fn clipboard_text(&self) -> Option<String>;
    /// Puts text on the system clipboard.
    fn set_clipboard_text(&self, text: &str);
    /// Shows a file in the file manager (or opens a folder).
    fn reveal(&self, path: &Path);
    /// Folder for settings (prefs.json, ai.json); `None` when there is none.
    fn data_dir(&self) -> Option<PathBuf>;
    /// Folder for scratch files.
    fn temp_dir(&self) -> PathBuf;
    /// Makes a finished export visible to the user (Android: copies it into the gallery).
    /// Returns where it ended up; the desktop keeps it where it was written.
    fn save_to_gallery(&self, path: &Path) -> Result<PathBuf, String>;
    /// Opens the system share sheet for a file (desktop: nothing to do).
    fn share(&self, path: &Path) -> Result<(), String>;
    /// Makes a written file (a backup zip) easy to find: Android copies it into Downloads/Lyricom.
    /// Returns where it ended up; the desktop keeps it where it was written.
    fn save_to_downloads(&self, path: &Path) -> Result<PathBuf, String> {
        Ok(path.to_path_buf())
    }
    /// The ffmpeg executable song analysis and export go through, or `None` when no media
    /// backend is available. A platform with a built-in backend returns a placeholder path.
    fn ffmpeg(&self) -> Option<PathBuf>;
    /// What system bars and the soft keyboard cover (phones); the desktop has none.
    fn insets(&self) -> Insets {
        Insets::default()
    }
    /// Sends the app to the background, for Back on the home screen (phones).
    fn leave(&self) {}
}
