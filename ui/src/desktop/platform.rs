//! Desktop OS services: native file dialogs (rfd), the system clipboard, Explorer.

use crate::{PickKind, Platform};
use eframe::egui;
use lyricom::{export, project};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Desktop {
    ctx: egui::Context,
    /// Answer of the last dialog, handed out by the next `poll_pick`.
    picked: Mutex<Option<Vec<PathBuf>>>,
}

impl Desktop {
    pub fn new(ctx: egui::Context) -> Desktop {
        Desktop { ctx, picked: Mutex::new(None) }
    }
}

fn dialog(dir: &Option<PathBuf>) -> rfd::FileDialog {
    let d = rfd::FileDialog::new();
    match dir {
        Some(dir) => d.set_directory(dir),
        None => d,
    }
}

impl Platform for Desktop {
    /// Shows the native dialog right away (it blocks, as native dialogs do); the next poll returns the answer.
    fn pick(&self, kind: PickKind) {
        let one = |p: Option<PathBuf>| p.into_iter().collect::<Vec<_>>();
        let project_filter = ("Lyricom project (*.lyricom)", &[project::EXT]);
        let paths = match kind {
            PickKind::Song => one(rfd::FileDialog::new()
                .add_filter("Audio / video", &["mp3", "mp4", "m4a", "wav", "flac", "ogg", "aac", "mkv", "webm", "mov"])
                .pick_file()),
            PickKind::Lyrics => one(rfd::FileDialog::new().add_filter("Lyrics", &["lrc", "txt"]).pick_file()),
            PickKind::Photos => {
                rfd::FileDialog::new().add_filter("Photos", &["jpg", "jpeg", "png", "webp"]).pick_files().unwrap_or_default()
            }
            PickKind::OpenProject { dir } => one(dialog(&dir).add_filter(project_filter.0, project_filter.1).pick_file()),
            PickKind::SaveProject { dir, name } => {
                one(dialog(&dir).add_filter(project_filter.0, project_filter.1).set_file_name(name).save_file())
            }
            PickKind::SaveFile { dir, name, ext } => {
                one(dialog(&dir).set_file_name(name).add_filter(ext.to_uppercase(), &[ext.as_str()]).save_file())
            }
            PickKind::Folder { dir, title } => one(dialog(&dir).set_title(title).pick_folder()),
            PickKind::Backup => one(rfd::FileDialog::new().add_filter("Lyricom backup (*.zip)", &["zip"]).pick_file()),
        };
        *self.picked.lock().unwrap() = Some(paths);
        self.ctx.request_repaint();
    }

    fn poll_pick(&self) -> Option<Vec<PathBuf>> {
        self.picked.lock().unwrap().take()
    }

    fn clipboard_text(&self) -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    fn set_clipboard_text(&self, text: &str) {
        self.ctx.copy_text(text.to_string());
    }

    /// Shows a file in Explorer (or opens the folder of a PNG sequence).
    fn reveal(&self, path: &Path) {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            // explorer parses its own command line: quote the path so spaces and commas survive
            #[cfg(windows)]
            std::os::windows::process::CommandExt::raw_arg(&mut cmd, format!("/select,\"{}\"", path.display()));
            #[cfg(not(windows))]
            cmd.arg(format!("/select,{}", path.display()));
        }
        let _ = cmd.spawn();
    }

    /// %APPDATA%\Lyricom
    fn data_dir(&self) -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Lyricom"))
    }

    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    fn save_to_gallery(&self, path: &Path) -> Result<PathBuf, String> {
        Ok(path.to_path_buf())
    }

    fn share(&self, _path: &Path) -> Result<(), String> {
        Ok(())
    }

    fn ffmpeg(&self) -> Option<PathBuf> {
        export::find_ffmpeg()
    }
}
