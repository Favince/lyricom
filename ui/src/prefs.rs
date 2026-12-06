//! Settings kept between runs in prefs.json in the platform's data folder (%APPDATA%\Lyricom on Windows).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const RECENT_MAX: usize = 8;

#[derive(Default)]
pub struct Prefs {
    pub watermark: String,
    pub file_name: Option<String>,
    pub recent: Vec<PathBuf>,
    /// Preview scale index (see `Quality`).
    pub quality: usize,
    /// The settings file; None keeps settings for this run only.
    path: Option<PathBuf>,
}

fn read(path: Option<&Path>) -> Value {
    path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}))
}

impl Prefs {
    pub fn load(path: Option<PathBuf>) -> Prefs {
        let v = read(path.as_deref());
        Prefs {
            watermark: v["watermark"].as_str().unwrap_or("").into(),
            file_name: v["file_name"].as_str().map(String::from),
            recent: v["recent"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(PathBuf::from).collect()).unwrap_or_default(),
            quality: v["preview_quality"].as_u64().unwrap_or(1).min(2) as usize,
            path,
        }
    }

    /// Writes our keys and keeps any others already in the file.
    pub fn save(&self) {
        let Some(p) = &self.path else { return };
        let mut v = read(Some(p));
        if !v.is_object() {
            v = json!({});
        }
        v["watermark"] = json!(self.watermark);
        if let Some(f) = &self.file_name {
            v["file_name"] = json!(f);
        }
        v["recent"] = json!(self.recent.iter().map(|r| r.to_string_lossy().to_string()).collect::<Vec<_>>());
        v["preview_quality"] = json!(self.quality);
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string_pretty(&v).unwrap());
    }

    pub fn push_recent(&mut self, file: &Path) {
        push_recent(&mut self.recent, file);
    }
}

fn push_recent(list: &mut Vec<PathBuf>, file: &Path) {
    let same = |p: &PathBuf| p.to_string_lossy().eq_ignore_ascii_case(&file.to_string_lossy());
    list.retain(|p| !same(p));
    list.insert(0, file.to_path_buf());
    list.truncate(RECENT_MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_is_unique_newest_first_and_capped() {
        let mut l = Vec::new();
        for i in 0..10 {
            push_recent(&mut l, Path::new(&format!(r"C:\p\{i}.lyricom")));
        }
        push_recent(&mut l, Path::new(r"c:\P\5.LYRICOM"));
        assert_eq!(l.len(), RECENT_MAX);
        assert_eq!(l[0], PathBuf::from(r"c:\P\5.LYRICOM"));
        assert_eq!(l.iter().filter(|p| p.to_string_lossy().eq_ignore_ascii_case(r"C:\p\5.lyricom")).count(), 1);
    }
}
