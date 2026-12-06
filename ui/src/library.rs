//! The project library. Every project lives in its own folder under `<data_dir>/projects`, with
//! copies of its media, a thumbnail, metadata and its last autosave snapshots, so work survives
//! crashes and moved files. [`Library`] is the store (plain files, no UI); the `impl State` block
//! wires it into the editor: autosave, crash recovery, version restore, backups and the actions of
//! the home screens.
//!
//! ```text
//! <data_dir>/projects/<id>/project.lyricom         last explicit save
//!                          autosave.lyricom        newer unsaved work (gone after the next save)
//!                          meta.json               title, artist, times, duration, line count
//!                          thumbnail.png           the 9:16 cover, small
//!                          media/                  copies of the song and photos
//!                          versions/<ms>.lyricom   the last VERSIONS_MAX snapshots
//! <data_dir>/projects/.trash/<id>/                 deleted projects, purged after 30 days
//! <data_dir>/logs/crash-<ms>.txt                   panic reports, one plain sentence first
//! <data_dir>/session.json                          exists while the app runs; names the open project
//! ```

use crate::{PickKind, State, theme::*};
use eframe::egui::{self, Color32, Id, RichText, Vec2};
use lyricom::export;
use lyricom::project::{self, Effects, Project};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Autosave snapshots kept per project.
pub const VERSIONS_MAX: usize = 20;
/// How often a changed project is autosaved.
pub const AUTOSAVE_EVERY: Duration = Duration::from_secs(30);
const PROJECT: &str = "project.lyricom";
const AUTOSAVE: &str = "autosave.lyricom";
const META: &str = "meta.json";
const THUMB: &str = "thumbnail.png";
const MEDIA: &str = "media";
const VERSIONS: &str = "versions";
const TRASH: &str = ".trash";
const TRASH_DAYS: u64 = 30;
/// Thumbnails are the 1080x1920 story cover at this scale (162x288).
const THUMB_SCALE: f32 = 0.15;
/// The middle 3:4 of a thumbnail, the part feed grids show; the home cards draw that.
pub const THUMB_UV: egui::Rect = egui::Rect { min: egui::pos2(0.0, 0.125), max: egui::pos2(1.0, 0.875) };

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Writes a `.tmp` sibling, then renames it over `path`.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, path));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Ids are folder names we made: letters, digits, '-' and '_' (never ".trash" or "..").
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// What the home screens show about a project; stored as meta.json.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    #[serde(skip)]
    pub id: String,
    pub title: String,
    pub artist: String,
    pub created_ms: u64,
    pub modified_ms: u64,
    /// Last explicit save; 0 when never saved.
    pub saved_ms: u64,
    pub autosaved_ms: u64,
    pub duration_s: f64,
    pub lines: usize,
    /// The autosave slot of a file opened from outside the library: not listed, removed when the
    /// app closes normally, kept after a crash for recovery.
    pub hidden: bool,
    /// The file outside the library the project came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
}

impl Meta {
    fn describe(&mut self, p: &Project) {
        let tl = p.timeline();
        let (s, e) = export::video_span(p, &tl);
        self.title = p.look.title.trim().to_string();
        self.artist = p.look.artist.trim().to_string();
        self.duration_s = ((e - s) / 1000.0).max(0.0);
        self.lines = tl.cues.len();
    }

    /// The title, or "Untitled".
    pub fn name(&self) -> &str {
        if self.title.is_empty() { "Untitled" } else { &self.title }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// An explicit save: the project file.
    Save,
    /// The autosave slot.
    Auto,
}

/// One autosave snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub ms: u64,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
}

impl Library {
    /// The library in `root` (created), with loose `.lyricom` files of older versions moved into
    /// entries and old trash purged.
    pub fn open(root: PathBuf) -> Library {
        let _ = fs::create_dir_all(&root);
        let lib = Library { root };
        lib.migrate();
        lib.purge_trash();
        lib
    }

    pub fn dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn project_file(&self, id: &str) -> PathBuf {
        self.dir(id).join(PROJECT)
    }

    pub fn thumbnail(&self, id: &str) -> PathBuf {
        self.dir(id).join(THUMB)
    }

    pub fn exists(&self, id: &str) -> bool {
        valid_id(id) && self.dir(id).join(META).is_file()
    }

    /// The entry whose project file `path` is.
    pub fn entry_of(&self, path: &Path) -> Option<String> {
        if path.file_name()? != PROJECT {
            return None;
        }
        let dir = path.parent()?;
        let same_root =
            dir.parent().is_some_and(|r| r == self.root || r.to_string_lossy().eq_ignore_ascii_case(&self.root.to_string_lossy()));
        let id = dir.file_name()?.to_str()?;
        (same_root && self.exists(id)).then(|| id.to_string())
    }

    fn new_id(&self) -> io::Result<String> {
        let base = format!("p{:x}", now_ms());
        for n in 1.. {
            let id = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            match fs::create_dir(self.dir(&id)) {
                Ok(()) => return Ok(id),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    /// A new entry described by `project`; nothing is saved into it yet.
    pub fn create(&self, project: &Project, hidden: bool, source: Option<PathBuf>) -> Result<String, String> {
        let id = self.new_id().map_err(|e| format!("Could not create a project folder: {e}"))?;
        let now = now_ms();
        let mut m = Meta { id: id.clone(), created_ms: now, modified_ms: now, hidden, source, ..Meta::default() };
        m.describe(project);
        self.put_meta(&m)?;
        Ok(id)
    }

    pub fn meta(&self, id: &str) -> Option<Meta> {
        if !valid_id(id) {
            return None;
        }
        let s = fs::read_to_string(self.dir(id).join(META)).ok()?;
        let mut m: Meta = serde_json::from_str(&s).ok()?;
        m.id = id.to_string();
        Some(m)
    }

    fn put_meta(&self, m: &Meta) -> Result<(), String> {
        let json = serde_json::to_string_pretty(m).map_err(|e| e.to_string())?;
        write_atomic(&self.dir(&m.id).join(META), json.as_bytes()).map_err(|e| format!("Could not save the project details: {e}"))
    }

    fn ids(&self) -> Vec<String> {
        let Ok(rd) = fs::read_dir(&self.root) else { return Vec::new() };
        rd.flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .filter(|id| valid_id(id))
            .collect()
    }

    /// Listed projects, last changed first.
    pub fn list(&self) -> Vec<Meta> {
        let mut v: Vec<Meta> = self.ids().iter().filter_map(|id| self.meta(id)).filter(|m| !m.hidden).collect();
        v.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// Saves `project` into entry `id`: the project file (`Save`) or the autosave slot (`Auto`), plus a
    /// version snapshot, the metadata and `thumb` (PNG bytes). Song and photos outside the entry are
    /// copied into its media folder first, and the written project points at the copies (the
    /// project in memory keeps its paths).
    pub fn write(&self, id: &str, project: &Project, kind: Kind, thumb: Option<&[u8]>) -> Result<(), String> {
        if !self.exists(id) {
            return Err("The project folder is missing.".into());
        }
        let dir = self.dir(id);
        let mut p = project.clone();
        self.adopt_media(id, &mut p);
        match kind {
            Kind::Save => {
                p.save(&dir.join(PROJECT))?;
                let _ = fs::remove_file(dir.join(AUTOSAVE));
            }
            Kind::Auto => p.save(&dir.join(AUTOSAVE))?,
        }
        self.snapshot(id, &p);
        if let Some(png) = thumb {
            let _ = write_atomic(&dir.join(THUMB), png);
        }
        let mut m = self.meta(id).unwrap_or_else(|| Meta { id: id.to_string(), created_ms: now_ms(), ..Meta::default() });
        let now = now_ms();
        m.modified_ms = now;
        match kind {
            Kind::Save => m.saved_ms = now.max(m.autosaved_ms),
            Kind::Auto => m.autosaved_ms = now.max(m.saved_ms + 1),
        }
        m.describe(&p);
        self.put_meta(&m)
    }

    pub fn set_thumbnail(&self, id: &str, png: &[u8]) {
        let _ = write_atomic(&self.thumbnail(id), png);
    }

    /// Copies the song and photos into the entry's media folder and points `p` at the copies.
    /// Files that are missing (or not local) keep their paths.
    fn adopt_media(&self, id: &str, p: &mut Project) {
        let media = self.dir(id).join(MEDIA);
        let adopt = |path: &mut PathBuf| {
            if path.starts_with(&media) || project::local_path(path).is_err() || !path.is_file() {
                return;
            }
            match copy_into(&media, path) {
                Ok(copy) => *path = copy,
                Err(e) => eprintln!("could not copy {} into the library: {e}", path.display()),
            }
        };
        if let Some(s) = &mut p.song {
            adopt(s);
        }
        p.photos.iter_mut().for_each(adopt);
    }

    /// Points song and photo paths that name a file in some media folder (another entry's, or
    /// another device's after a backup) at the same file in this entry's media folder, when it is there.
    fn relink(&self, id: &str, p: &mut Project) {
        let media = self.dir(id).join(MEDIA);
        let fix = |path: &mut PathBuf| {
            if path.starts_with(&media) {
                return;
            }
            let s = path.to_string_lossy().to_string();
            let mut parts = s.rsplit(['/', '\\']);
            let (Some(file), Some(MEDIA)) = (parts.next(), parts.next()) else { return };
            let local = media.join(file);
            if !file.is_empty() && local.is_file() {
                *path = local;
            }
        };
        if let Some(s) = &mut p.song {
            fix(s);
        }
        p.photos.iter_mut().for_each(fix);
    }

    fn load_file(&self, id: &str, path: &Path) -> Result<Project, String> {
        let mut p = Project::load(path)?;
        self.relink(id, &mut p);
        Ok(p)
    }

    /// The saved project, or the autosave of an entry that was never saved.
    pub fn load(&self, id: &str) -> Result<Project, String> {
        let saved = self.project_file(id);
        if saved.is_file() { self.load_file(id, &saved) } else { self.load_file(id, &self.dir(id).join(AUTOSAVE)) }
    }

    pub fn load_autosave(&self, id: &str) -> Option<Project> {
        self.load_file(id, &self.dir(id).join(AUTOSAVE)).ok()
    }

    fn snapshot(&self, id: &str, p: &Project) {
        let Ok(json) = serde_json::to_string_pretty(p) else { return };
        let list = self.versions(id);
        if list.first().is_some_and(|v| fs::read_to_string(&v.path).is_ok_and(|s| s == json)) {
            return;
        }
        let dir = self.dir(id).join(VERSIONS);
        let _ = fs::create_dir_all(&dir);
        let ms = list.first().map_or(0, |v| v.ms + 1).max(now_ms());
        let _ = write_atomic(&dir.join(format!("{ms}.{}", project::EXT)), json.as_bytes());
        for old in self.versions(id).into_iter().skip(VERSIONS_MAX) {
            let _ = fs::remove_file(old.path);
        }
    }

    /// Snapshots, newest first.
    pub fn versions(&self, id: &str) -> Vec<Version> {
        let Ok(rd) = fs::read_dir(self.dir(id).join(VERSIONS)) else { return Vec::new() };
        let mut v: Vec<Version> = rd
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let ms = path.file_name()?.to_str()?.strip_suffix(&format!(".{}", project::EXT))?.parse().ok()?;
                Some(Version { ms, path })
            })
            .collect();
        v.sort_by_key(|v| std::cmp::Reverse(v.ms));
        v
    }

    pub fn load_version(&self, id: &str, v: &Version) -> Result<Project, String> {
        self.load_file(id, &v.path)
    }

    /// Sets the title in the metadata and in the saved files.
    pub fn rename(&self, id: &str, title: &str) -> Result<(), String> {
        let mut m = self.meta(id).ok_or("The project is gone.")?;
        for f in [PROJECT, AUTOSAVE] {
            let path = self.dir(id).join(f);
            if path.is_file() {
                let mut p = Project::load(&path)?;
                p.look.title = title.to_string();
                p.save(&path)?;
            }
        }
        m.title = title.trim().to_string();
        m.modified_ms = now_ms();
        self.put_meta(&m)
    }

    /// A copy of entry `id` (media included, version history not) named "<title> (copy)".
    pub fn duplicate(&self, id: &str) -> Result<String, String> {
        let m = self.meta(id).ok_or("The project is gone.")?;
        let new = self.new_id().map_err(|e| format!("Could not create a project folder: {e}"))?;
        let res = (|| -> io::Result<()> {
            for e in fs::read_dir(self.dir(id))?.flatten() {
                let name = e.file_name();
                if name == VERSIONS || name.to_string_lossy().ends_with(".tmp") {
                    continue;
                }
                copy_tree(&e.path(), &self.dir(&new).join(name))?;
            }
            Ok(())
        })();
        if let Err(e) = res {
            let _ = fs::remove_dir_all(self.dir(&new));
            return Err(format!("Could not copy the project: {e}"));
        }
        let now = now_ms();
        let copy = Meta {
            id: new.clone(),
            title: format!("{} (copy)", m.name()),
            created_ms: now,
            modified_ms: now,
            saved_ms: if m.saved_ms > 0 { now } else { 0 },
            autosaved_ms: if m.autosaved_ms > m.saved_ms { now + 1 } else { 0 },
            hidden: false,
            source: None,
            ..m
        };
        self.put_meta(&copy)?;
        self.rename(&new, &copy.title)?;
        Ok(new)
    }

    /// Moves an entry into the trash; [`Library::untrash`] brings it back.
    pub fn trash(&self, id: &str) -> Result<(), String> {
        if !self.exists(id) {
            return Err("The project is gone.".into());
        }
        let bin = self.root.join(TRASH);
        let dest = bin.join(id);
        let res = fs::create_dir_all(&bin).and_then(|_| {
            if dest.exists() {
                fs::remove_dir_all(&dest)?;
            }
            fs::rename(self.dir(id), &dest)
        });
        res.map_err(|e| format!("Could not delete the project: {e}"))?;
        // the folder keeps its old modified time when moved, so the deletion time is written down
        let _ = fs::write(dest.join("deleted"), now_ms().to_string());
        Ok(())
    }

    pub fn untrash(&self, id: &str) -> Result<(), String> {
        let from = self.root.join(TRASH).join(id);
        if !valid_id(id) || !from.is_dir() || self.dir(id).exists() {
            return Err("The deleted project cannot be brought back.".into());
        }
        fs::rename(&from, self.dir(id)).map_err(|e| format!("Could not restore the project: {e}"))?;
        let _ = fs::remove_file(self.dir(id).join("deleted"));
        Ok(())
    }

    /// Deletes an entry for good (hidden autosave slots).
    pub fn remove(&self, id: &str) {
        if valid_id(id) {
            let _ = fs::remove_dir_all(self.dir(id));
        }
    }

    fn purge_trash(&self) {
        let Ok(rd) = fs::read_dir(self.root.join(TRASH)) else { return };
        let limit = TRASH_DAYS * 86_400_000;
        for e in rd.flatten() {
            let at: u64 = fs::read_to_string(e.path().join("deleted")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            if now_ms().saturating_sub(at) > limit {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }

    /// Removes hidden autosave slots, except `keep` (offered for recovery).
    pub fn purge_hidden(&self, keep: Option<&str>) {
        for id in self.ids() {
            if Some(id.as_str()) != keep && self.meta(&id).is_some_and(|m| m.hidden) {
                self.remove(&id);
            }
        }
    }

    /// Moves loose `.lyricom` files (the phone app saved them straight into projects/) into entries.
    fn migrate(&self) {
        let Ok(rd) = fs::read_dir(&self.root) else { return };
        for e in rd.flatten() {
            let path = e.path();
            if !path.is_file() || path.extension().is_none_or(|x| !x.eq_ignore_ascii_case(project::EXT)) {
                continue;
            }
            let Ok(p) = Project::load(&path) else { continue };
            let Ok(id) = self.create(&p, false, None) else { continue };
            if fs::rename(&path, self.project_file(&id)).is_err() {
                self.remove(&id);
                continue;
            }
            if let Some(mut m) = self.meta(&id) {
                let mtime = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                let ms = mtime.map_or(now_ms(), |d| d.as_millis() as u64);
                m.created_ms = ms;
                m.modified_ms = ms;
                m.saved_ms = ms;
                let _ = self.put_meta(&m);
            }
        }
    }

    /// Writes entries `ids` (every listed project when `None`) into a zip at `out`, as
    /// `projects/<id>/...`. Returns how many projects went in.
    pub fn backup(&self, ids: Option<&[String]>, out: &Path) -> Result<usize, String> {
        let ids: Vec<String> = match ids {
            Some(i) => i.iter().filter(|id| self.exists(id)).cloned().collect(),
            None => self.list().into_iter().map(|m| m.id).collect(),
        };
        if ids.is_empty() {
            return Err("There are no projects to back up.".into());
        }
        let mut tmp = out.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let res = (|| -> Result<(), String> {
            let file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
            let mut zw = zip::ZipWriter::new(BufWriter::new(file));
            for id in &ids {
                let root = self.dir(id);
                for path in files_in(&root) {
                    let Ok(rel) = path.strip_prefix(&root) else { continue };
                    let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
                    if rel.last().is_some_and(|n| n.ends_with(".tmp")) {
                        continue;
                    }
                    // media and PNGs are compressed already
                    let packed = rel[0] == MEDIA || rel.last().is_some_and(|n| n.ends_with(".png"));
                    let method = if packed { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
                    let len = fs::metadata(&path).map_or(0, |m| m.len());
                    let opts = zip::write::SimpleFileOptions::default().compression_method(method).large_file(len >= u32::MAX as u64);
                    zw.start_file(format!("projects/{id}/{}", rel.join("/")), opts).map_err(|e| e.to_string())?;
                    let mut f = fs::File::open(&path).map_err(|e| e.to_string())?;
                    io::copy(&mut f, &mut zw).map_err(|e| e.to_string())?;
                }
            }
            zw.finish().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())?;
            fs::rename(&tmp, out).map_err(|e| e.to_string())
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Could not write the backup: {e}"));
        }
        Ok(ids.len())
    }

    /// Adds the projects in a backup zip, each under a new id when its id is taken. Returns their ids.
    pub fn restore(&self, zip_path: &Path) -> Result<Vec<String>, String> {
        let file = fs::File::open(zip_path).map_err(|e| format!("Could not open the backup: {e}"))?;
        let mut ar =
            zip::ZipArchive::new(BufReader::new(file)).map_err(|_| "This file is not a Lyricom backup (not a zip).".to_string())?;
        let mut ids: HashMap<String, String> = HashMap::new();
        let res = (|| -> Result<(), String> {
            for i in 0..ar.len() {
                let mut f = ar.by_index(i).map_err(|e| e.to_string())?;
                if f.is_dir() {
                    continue;
                }
                // enclosed_name refuses absolute paths and ".."
                let Some(name) = f.enclosed_name() else { continue };
                let parts: Vec<String> = name.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
                if parts.len() < 3 || parts[0] != "projects" || !valid_id(&parts[1]) || parts.last().is_some_and(|n| n.ends_with(".tmp")) {
                    continue;
                }
                let id = match ids.get(&parts[1]) {
                    Some(id) => id.clone(),
                    None => {
                        let id = match fs::create_dir(self.dir(&parts[1])) {
                            Ok(()) => parts[1].clone(),
                            Err(_) => self.new_id().map_err(|e| e.to_string())?,
                        };
                        ids.insert(parts[1].clone(), id.clone());
                        id
                    }
                };
                let dest = parts[2..].iter().fold(self.dir(&id), |p, c| p.join(c));
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut out = fs::File::create(&dest).map_err(|e| e.to_string())?;
                io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        let mut done = Vec::new();
        for id in ids.values() {
            match self.meta(id) {
                Some(mut m) if res.is_ok() && (self.project_file(id).is_file() || self.dir(id).join(AUTOSAVE).is_file()) => {
                    m.hidden = false;
                    m.source = None;
                    let _ = self.put_meta(&m);
                    done.push(id.clone());
                }
                _ => self.remove(id),
            }
        }
        res.map_err(|e| format!("Could not read the backup: {e}"))?;
        if done.is_empty() {
            return Err("This file has no Lyricom projects in it.".into());
        }
        done.sort();
        Ok(done)
    }
}

/// Copies `src` into `dir` under its own name, reusing an earlier copy of the same name and size.
fn copy_into(dir: &Path, src: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let name = src.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().to_string();
    let len = fs::metadata(src)?.len();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for n in 1.. {
        let cand = dir.join(if n == 1 { name.clone() } else { format!("{stem}-{n}{ext}") });
        match fs::metadata(&cand) {
            Ok(m) if m.len() == len => return Ok(cand),
            Ok(_) => continue,
            Err(_) => {
                let mut tmp = cand.as_os_str().to_owned();
                tmp.push(".tmp");
                let tmp = PathBuf::from(tmp);
                let r = fs::copy(src, &tmp).and_then(|_| fs::rename(&tmp, &cand));
                if r.is_err() {
                    let _ = fs::remove_file(&tmp);
                }
                return r.map(|()| cand);
            }
        }
    }
    unreachable!()
}

fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dest)?;
        for e in fs::read_dir(src)?.flatten() {
            copy_tree(&e.path(), &dest.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dest).map(|_| ())
    }
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(files_in(&p)) } else { out.push(p) }
    }
    out.sort();
    out
}

// ---- session marker and crash log ----

fn session_file(data_dir: &Path) -> PathBuf {
    data_dir.join("session.json")
}

/// Notes that the app runs with `project` open; removed by [`end_session`] on a normal exit.
pub fn mark_session(data_dir: &Path, project: Option<&str>) {
    let v = serde_json::json!({ "pid": std::process::id(), "at_ms": now_ms(), "project": project });
    let _ = fs::create_dir_all(data_dir);
    let _ = write_atomic(&session_file(data_dir), v.to_string().as_bytes());
}

pub fn end_session(data_dir: &Path) {
    let _ = fs::remove_file(session_file(data_dir));
}

/// Work worth offering back after the last run ended without closing normally.
#[derive(Clone, Debug, PartialEq)]
pub struct Recovery {
    pub id: String,
    pub title: String,
    pub autosaved_ms: u64,
}

/// The project the last run had open, if that run did not end normally (its session marker is
/// still there) and the project's autosave is newer than its last explicit save.
pub fn recovery(data_dir: &Path, lib: &Library) -> Option<Recovery> {
    let s = fs::read_to_string(session_file(data_dir)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    let id = v["project"].as_str()?;
    let m = lib.meta(id)?;
    (m.autosaved_ms > m.saved_ms && lib.dir(id).join(AUTOSAVE).is_file()).then(|| Recovery {
        id: id.to_string(),
        title: m.name().to_string(),
        autosaved_ms: m.autosaved_ms,
    })
}

/// The title of the open project, for the crash log.
static OPEN_TITLE: Mutex<String> = Mutex::new(String::new());

fn set_open_title(title: &str) {
    if let Ok(mut t) = OPEN_TITLE.lock() {
        title.clone_into(&mut t);
    }
}

/// Writes a crash log into `logs` when the app panics, then runs the panic hook that was there before.
pub fn install_panic_hook(logs: PathBuf) {
    static ONCE: Once = Once::new();
    ONCE.call_once(move || {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let title = OPEN_TITLE.try_lock().map(|t| t.clone()).unwrap_or_default();
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            let at = info.location().map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
            let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            let report = crash_report(&title, now_ms(), &msg, &at, &thread, &bt);
            if fs::create_dir_all(&logs).is_ok() {
                let _ = fs::write(logs.join(format!("crash-{}.txt", now_ms())), report);
            }
            prev(info);
        }));
    });
}

/// The crash log text: one plain sentence first, then the details.
fn crash_report(title: &str, ms: u64, msg: &str, at: &str, thread: &str, backtrace: &str) -> String {
    let what = if title.trim().is_empty() { "a project".to_string() } else { format!("\"{}\"", title.trim()) };
    format!(
        "Lyricom stopped unexpectedly while you were editing {what}; your last autosave is kept and will be offered when you start Lyricom again.\n\n\
         Time: {} UTC\nVersion: {}\nPanic: {msg}\nAt: {at}\nThread: {thread}\n\nBacktrace:\n{backtrace}\n",
        utc(ms),
        env!("CARGO_PKG_VERSION"),
    )
}

// ---- times and summaries ----

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// "2026-12-05 14:03" (UTC).
pub fn utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", s / 3600, s / 60 % 60)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago", then the date.
pub fn ago(now: u64, ms: u64) -> String {
    let secs = now.saturating_sub(ms) / 1000;
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        86_400..172_800 => "yesterday".into(),
        172_800..604_800 => format!("{} days ago", secs / 86_400),
        _ => utc(ms)[..10].to_string(),
    }
}

/// "3:25" for a duration in seconds.
pub fn minutes(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What a version is made of, for the restore dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub lines: usize,
    /// Per-line effects plus whole-frame effect settings changed from the defaults.
    pub effects: usize,
    pub keys: usize,
}

pub fn counts(p: &Project) -> Counts {
    let fx = |e: &Effects| serde_json::to_value(e).unwrap_or_default();
    let (now, plain) = (fx(&p.fx), fx(&Effects::default()));
    let changed = now.as_object().map_or(0, |o| o.iter().filter(|(k, v)| plain.get(k.as_str()) != Some(v)).count());
    Counts { lines: p.timeline().cues.len(), effects: p.lines.len() + changed, keys: p.keys.iter().map(|t| t.keys.len()).sum() }
}

/// "24 lines (+2) · 3 effects · 5 keyframes (−1)": a version's counts against the open project's.
pub fn diff_summary(v: Counts, now: Counts) -> String {
    let part = |n: usize, cur: usize, one: &str, many: &str| {
        let name = if n == 1 { one } else { many };
        let d = n as i64 - cur as i64;
        match d {
            0 => format!("{n} {name}"),
            d if d > 0 => format!("{n} {name} (+{d})"),
            d => format!("{n} {name} (\u{2212}{})", -d),
        }
    };
    [
        part(v.lines, now.lines, "line", "lines"),
        part(v.effects, now.effects, "effect", "effects"),
        part(v.keys, now.keys, "keyframe", "keyframes"),
    ]
    .join(" \u{00b7} ")
}

// ---- the editor side ----

/// Library state of the editor: the store, which entry the open project autosaves into, and what
/// the home screens and dialogs show.
pub(crate) struct LibState {
    pub store: Option<Library>,
    data_dir: Option<PathBuf>,
    /// The entry the open project autosaves into.
    pub id: Option<String>,
    /// The project as last written to the library (or loaded).
    autosaved: Project,
    autosave_at: Instant,
    focused: bool,
    pub recovery: Option<Recovery>,
    /// The open project is a file outside the library: offer to import it (desktop).
    pub offer_import: bool,
    /// Bumped whenever a project is loaded, so a shell knows to leave its home screen.
    pub generation: u64,
    /// File > Home ran: the shell shows its home screen.
    pub want_home: bool,
    pub home: Home,
    /// The open Restore version dialog: snapshots with their counts.
    versions: Option<Vec<(Version, Counts)>>,
    /// The session marker is ours to write: the last run's was read (`lib_start`) and this run did not end.
    started: bool,
    ended: bool,
    /// A backup or restore runs in the background.
    pub busy: bool,
}

/// What the home screens are showing.
#[derive(Default)]
pub(crate) struct Home {
    items: Option<Vec<Meta>>,
    thumbs: HashMap<String, (u64, Option<egui::TextureHandle>)>,
    pub search: String,
    /// Entry being renamed and the name typed so far.
    pub renaming: Option<(String, String)>,
    /// Entry waiting for the delete confirmation: (id, title).
    pub deleting: Option<(String, String)>,
    /// The last deleted entry, while its Undo is offered: (id, title, when).
    pub undo: Option<(String, String, Instant)>,
}

/// How long the Undo of a delete stays offered.
pub const UNDO_FOR: Duration = Duration::from_secs(8);

impl LibState {
    pub fn new(data_dir: Option<PathBuf>) -> LibState {
        LibState {
            store: data_dir.as_ref().map(|d| Library::open(d.join("projects"))),
            data_dir,
            id: None,
            autosaved: Project::default(),
            autosave_at: Instant::now(),
            focused: true,
            recovery: None,
            offer_import: false,
            generation: 0,
            want_home: false,
            home: Home::default(),
            versions: None,
            started: false,
            ended: false,
            busy: false,
        }
    }

    /// Makes the home screens read the library again.
    pub fn reload(&mut self) {
        self.home.items = None;
    }
}

/// Messages from backup / restore threads.
pub(crate) enum LibMsg {
    Done(Result<String, String>),
}

impl State {
    /// After the first project is open: crash log hook, recovery offer, session marker.
    pub(crate) fn lib_start(&mut self) {
        let (Some(store), Some(data)) = (self.lib.store.clone(), self.lib.data_dir.clone()) else { return };
        install_panic_hook(data.join("logs"));
        self.lib.recovery = recovery(&data, &store);
        self.lib.started = true;
        store.purge_hidden(self.lib.recovery.as_ref().map(|r| r.id.as_str()).or(self.lib.id.as_deref()));
        self.lib_mark();
    }

    fn lib_mark(&self) {
        set_open_title(&self.project.look.title);
        if let (Some(data), true, false) = (&self.lib.data_dir, self.lib.started, self.lib.ended) {
            mark_session(data, self.lib.id.as_deref());
        }
    }

    /// Called when a project is loaded from `path`: autosave goes to the entry `path` belongs to.
    pub(crate) fn lib_bind(&mut self, path: Option<&Path>) {
        self.lib_unbind();
        self.lib.id = path.and_then(|p| self.lib.store.as_ref()?.entry_of(p));
        self.lib.autosaved = self.project.clone();
        self.lib.autosave_at = Instant::now();
        self.lib.offer_import = path.is_some() && self.lib.id.is_none() && self.lib.store.is_some();
        self.lib.versions = None;
        self.lib.generation += 1;
        self.lib_mark();
    }

    /// Lets go of the bound entry. Unsaved changes were dealt with by now (Save / Don't save), so a
    /// hidden autosave slot goes, and so does an entry that was never saved explicitly (to the trash).
    fn lib_unbind(&mut self) {
        let (Some(store), Some(id)) = (self.lib.store.clone(), self.lib.id.take()) else { return };
        match store.meta(&id) {
            Some(m) if m.hidden => store.remove(&id),
            Some(_) if !store.project_file(&id).is_file() => {
                let _ = store.trash(&id);
            }
            _ => {}
        }
        self.lib.reload();
    }

    /// The bound entry, creating one when there is none: a listed project for a new project, a
    /// hidden autosave slot for a file opened from outside the library.
    fn lib_entry(&mut self) -> Option<String> {
        if let Some(id) = &self.lib.id {
            return Some(id.clone());
        }
        let store = self.lib.store.clone()?;
        let hidden = self.path.is_some();
        match store.create(&self.project, hidden, self.path.clone()) {
            Ok(id) => {
                self.lib.id = Some(id.clone());
                self.lib.reload();
                self.lib_mark();
                Some(id)
            }
            Err(e) => {
                self.status = e;
                None
            }
        }
    }

    /// The project file of the bound entry (created if needed): where Save goes for a project that
    /// has no file yet.
    pub(crate) fn lib_save_target(&mut self) -> Option<PathBuf> {
        let id = self.lib_entry()?;
        Some(self.lib.store.as_ref()?.project_file(&id))
    }

    pub(crate) fn is_lib_file(&self, path: &Path) -> bool {
        matches!((&self.lib.store, &self.lib.id), (Some(s), Some(id)) if s.project_file(id) == path)
    }

    /// The cover at thumbnail size, as PNG.
    fn thumbnail(&self) -> Option<Vec<u8>> {
        let font = self.font.as_ref()?;
        lyricom::cover::render(font, &self.tl, &self.project.cover_spec(), lyricom::cover::Size::Story, THUMB_SCALE).encode_png().ok()
    }

    fn lib_write(&mut self, kind: Kind) -> Result<(), String> {
        let (Some(store), Some(id)) = (self.lib.store.clone(), self.lib.id.clone()) else { return Ok(()) };
        store.write(&id, &self.project, kind, self.thumbnail().as_deref())?;
        self.lib.autosaved = self.project.clone();
        self.lib.reload();
        set_open_title(&self.project.look.title);
        Ok(())
    }

    /// An explicit save into the bound entry (none bound: nothing to do).
    pub(crate) fn lib_save(&mut self) -> Result<(), String> {
        self.lib_write(Kind::Save)
    }

    /// Writes the project to the library's autosave slot when it changed since the last write.
    /// The undo history, the unsaved dot and the Save target stay as they are.
    pub(crate) fn autosave(&mut self) {
        self.lib.autosave_at = Instant::now();
        if self.lib.store.is_none() || self.lib.ended || self.tap.is_some() || self.project == self.lib.autosaved {
            return;
        }
        if self.lib_entry().is_none() {
            return;
        }
        if let Err(e) = self.lib_write(Kind::Auto) {
            self.status = format!("Autosave failed: {e}");
        }
    }

    /// Once a frame: autosave every 30 s and when the window loses focus.
    pub(crate) fn autosave_tick(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let lost = self.lib.focused && !focused;
        self.lib.focused = focused;
        if lost || self.lib.autosave_at.elapsed() >= AUTOSAVE_EVERY {
            self.autosave();
        }
    }

    /// On a normal exit: tidies the bound entry like closing it and removes the session marker.
    pub(crate) fn lib_end(&mut self) {
        if self.lib.ended {
            return;
        }
        self.lib_unbind();
        self.lib.ended = true;
        if let Some(data) = &self.lib.data_dir {
            end_session(data);
        }
    }

    /// File > Home, once unsaved changes are dealt with.
    pub(crate) fn go_home(&mut self) {
        self.new_project();
        self.status.clear();
        self.lib.want_home = true;
        self.lib.reload();
    }

    /// Puts the open file into the library: an entry with copies of its media becomes the Save target.
    pub(crate) fn import_into_library(&mut self) {
        let Some(store) = self.lib.store.clone() else { return };
        let source = self.path.clone();
        let id = match self.lib.id.clone() {
            Some(id) => id,
            None => match store.create(&self.project, false, source.clone()) {
                Ok(id) => id,
                Err(e) => {
                    self.status = e;
                    return;
                }
            },
        };
        if let Some(mut m) = store.meta(&id) {
            m.hidden = false;
            m.source = source;
            let _ = store.put_meta(&m);
        }
        self.lib.id = Some(id.clone());
        self.lib.offer_import = false;
        match self.lib_write(Kind::Save) {
            Ok(()) => {
                self.path = Some(store.project_file(&id));
                self.saved = self.project.clone();
                self.status = "Imported into your library. Saves now go there.".into();
                self.lib_mark();
            }
            Err(e) => self.status = e,
        }
    }

    /// Opens a library project in the editor.
    pub(crate) fn open_entry(&mut self, id: &str) -> bool {
        let Some(store) = self.lib.store.clone() else { return false };
        match store.load(id) {
            Ok(p) => {
                let file = store.project_file(id);
                if file.is_file() {
                    self.load_project(p, Some(file));
                } else {
                    // autosaved but never saved: it stays an entry without a file until Save
                    self.load_project(p.clone(), None);
                    self.lib.id = Some(id.to_string());
                    self.lib.autosaved = p;
                    self.lib_mark();
                }
                self.status = format!("Opened {}", store.meta(id).map_or_else(|| "the project".into(), |m| m.name().to_string()));
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    /// Opens the project offered for recovery with the recovered work as one undoable, unsaved change.
    pub(crate) fn recover(&mut self) {
        let Some(r) = self.lib.recovery.take() else { return };
        let Some(store) = self.lib.store.clone() else { return };
        let (Some(m), Some(work)) = (store.meta(&r.id), store.load_autosave(&r.id)) else {
            self.status = "The autosave could not be read.".into();
            return;
        };
        let file = store.project_file(&r.id);
        let (base, path) = if file.is_file() {
            (store.load(&r.id).ok(), Some(file))
        } else if let Some(src) = m.source.clone().filter(|_| m.hidden) {
            (Project::load(&src).ok(), Some(src))
        } else {
            (None, None)
        };
        match base {
            Some(b) => self.load_project(b, path.clone()),
            None => {
                self.new_project();
                self.path = path.clone();
            }
        }
        self.lib.id = Some(r.id.clone());
        self.lib.offer_import = m.hidden;
        self.project = work;
        self.lib.autosaved = self.project.clone();
        self.discrete = true;
        self.refresh();
        self.lib_mark();
        self.status = format!("Recovered your unsaved work on {}. Save to keep it.", r.title);
    }

    pub(crate) fn dismiss_recovery(&mut self) {
        self.lib.recovery = None;
        if let Some(store) = &self.lib.store {
            store.purge_hidden(self.lib.id.as_deref());
        }
    }

    // ---- versions ----

    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) fn can_restore_version(&self) -> bool {
        matches!((&self.lib.store, &self.lib.id), (Some(s), Some(id)) if !s.versions(id).is_empty())
    }

    /// Opens the Restore version dialog for the open project.
    pub(crate) fn show_versions(&mut self) {
        let (Some(store), Some(id)) = (self.lib.store.clone(), self.lib.id.clone()) else { return };
        let list = store.versions(&id).into_iter().filter_map(|v| store.load_version(&id, &v).ok().map(|p| (v, counts(&p)))).collect();
        self.lib.versions = Some(list);
    }

    /// Replaces the project with a snapshot, as an undoable change.
    fn restore_version(&mut self, v: &Version) {
        let (Some(store), Some(id)) = (self.lib.store.clone(), self.lib.id.clone()) else { return };
        match store.load_version(&id, v) {
            Ok(p) => {
                self.pause_playback();
                self.project = p;
                self.discrete = true;
                self.sel_key = None;
                self.key_drag = None;
                self.lyric_drag = None;
                self.media_drag = None;
                self.refresh();
                self.status = format!("Restored the version from {}. Undo brings your work back.", ago(now_ms(), v.ms));
            }
            Err(e) => self.status = e,
        }
    }

    // ---- home screen actions ----

    /// Listed projects matching the search box.
    pub(crate) fn home_items(&mut self) -> Vec<Meta> {
        if self.lib.home.items.is_none() {
            self.lib.home.items = Some(self.lib.store.as_ref().map(Library::list).unwrap_or_default());
        }
        let q = self.lib.home.search.trim().to_lowercase();
        let all = self.lib.home.items.as_deref().unwrap_or_default();
        all.iter()
            .filter(|m| q.is_empty() || m.title.to_lowercase().contains(&q) || m.artist.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    /// True when the library has projects (before the search filter).
    pub(crate) fn home_has_projects(&mut self) -> bool {
        self.home_items();
        self.lib.home.items.as_ref().is_some_and(|v| !v.is_empty())
    }

    /// The thumbnail texture of an entry, loaded once per change.
    pub(crate) fn home_thumb(&mut self, ctx: &egui::Context, m: &Meta) -> Option<egui::TextureHandle> {
        if let Some((at, tex)) = self.lib.home.thumbs.get(&m.id)
            && *at == m.modified_ms
        {
            return tex.clone();
        }
        // entries moved in from loose files (or written without a font) get theirs drawn now
        if self.lib.store.as_ref().is_some_and(|s| !s.thumbnail(&m.id).is_file()) {
            self.redraw_thumbnail(&m.id);
        }
        let tex = self.lib.store.as_ref().and_then(|s| fs::read(s.thumbnail(&m.id)).ok()).and_then(|png| {
            let pix = tiny_skia::Pixmap::decode_png(&png).ok()?;
            let img = egui::ColorImage::from_rgba_premultiplied([pix.width() as usize, pix.height() as usize], pix.data());
            Some(ctx.load_texture(format!("thumb-{}", m.id), img, egui::TextureOptions::LINEAR))
        });
        self.lib.home.thumbs.insert(m.id.clone(), (m.modified_ms, tex.clone()));
        tex
    }

    pub(crate) fn home_rename(&mut self, id: &str, name: &str) {
        let Some(store) = self.lib.store.clone() else { return };
        let name = name.trim();
        if let Err(e) = store.rename(id, name) {
            self.status = e;
            return;
        }
        // the cover shows the title, so the thumbnail is drawn again
        self.redraw_thumbnail(id);
        self.lib.reload();
        self.status = format!("Renamed to {}.", if name.is_empty() { "Untitled" } else { name });
    }

    /// Draws an entry's thumbnail from its saved project.
    fn redraw_thumbnail(&self, id: &str) {
        let (Some(store), Some(font)) = (&self.lib.store, &self.font) else { return };
        let Ok(p) = store.load(id) else { return };
        let (tl, spec) = (p.timeline(), p.cover_spec());
        let mut font = (**font).clone();
        font.prepare(tl.text.iter().copied().chain(spec.chars()));
        if let Ok(png) = lyricom::cover::render(&font, &tl, &spec, lyricom::cover::Size::Story, THUMB_SCALE).encode_png() {
            store.set_thumbnail(id, &png);
        }
    }

    pub(crate) fn home_duplicate(&mut self, id: &str) {
        let Some(store) = self.lib.store.clone() else { return };
        match store.duplicate(id) {
            Ok(new) => {
                // the copied thumbnail still shows the old title
                self.redraw_thumbnail(&new);
                self.status = format!("Made {}.", store.meta(&new).map_or_else(|| "a copy".into(), |m| m.name().to_string()));
            }
            Err(e) => self.status = e,
        }
        self.lib.reload();
    }

    /// Moves an entry to the trash and offers Undo for a few seconds.
    pub(crate) fn home_delete(&mut self, id: &str) {
        let Some(store) = self.lib.store.clone() else { return };
        let title = store.meta(id).map_or_else(|| "Untitled".into(), |m| m.name().to_string());
        if self.lib.id.as_deref() == Some(id) {
            // the open project is going: the editor starts over instead of saving into the trash
            self.lib.id = None;
            self.new_project();
        }
        match store.trash(id) {
            Ok(()) => {
                // the undo bar says it; a status toast would cover it on the phone
                self.lib.home.undo = Some((id.to_string(), title, Instant::now()));
            }
            Err(e) => self.status = e,
        }
        self.lib.reload();
    }

    pub(crate) fn home_undo_delete(&mut self) {
        let Some((id, title, _)) = self.lib.home.undo.take() else { return };
        let Some(store) = self.lib.store.clone() else { return };
        self.status = match store.untrash(&id) {
            Ok(()) => format!("Brought back {title}."),
            Err(e) => e,
        };
        self.lib.reload();
    }

    /// Asks where to write a backup of `id` (every project when `None`).
    pub(crate) fn backup(&mut self, id: Option<String>) {
        if self.lib.busy || self.lib.store.is_none() {
            return;
        }
        self.request(crate::Pending::Backup(id), PickKind::Folder { dir: None, title: "Folder for the backup".into() });
    }

    /// Writes the backup zip into `dir` in the background; the phone then copies it to Downloads.
    pub(crate) fn write_backup(&mut self, id: Option<String>, dir: PathBuf) {
        let Some(store) = self.lib.store.clone() else { return };
        let stamp = utc(now_ms()).replace([' ', ':'], "-");
        let name = match id.as_ref().and_then(|i| store.meta(i)) {
            Some(m) => format!("{}-{stamp}.zip", export::slug(m.name())),
            None => format!("lyricom-backup-{stamp}.zip"),
        };
        let out = dir.join(name);
        let (tx, platform) = (self.tx.clone(), self.platform.clone());
        self.lib.busy = true;
        self.status = "Writing the backup…".into();
        std::thread::spawn(move || {
            let ids = id.map(|i| vec![i]);
            let r = store.backup(ids.as_deref(), &out).and_then(|n| {
                let shown = platform.save_to_downloads(&out)?;
                let where_ = if shown == out {
                    out.display().to_string()
                } else {
                    // the phone copied it into Downloads; the app's own copy is not needed
                    let _ = fs::remove_file(&out);
                    "Downloads/Lyricom".into()
                };
                Ok(format!("Backed up {n} project{} to {where_}.", if n == 1 { "" } else { "s" }))
            });
            let _ = tx.send(crate::Msg::Lib(LibMsg::Done(r)));
        });
    }

    /// Asks for a backup zip to restore.
    pub(crate) fn restore_backup(&mut self) {
        if !self.lib.busy && self.lib.store.is_some() {
            self.request(crate::Pending::Restore, PickKind::Backup);
        }
    }

    pub(crate) fn read_backup(&mut self, zip: PathBuf) {
        let Some(store) = self.lib.store.clone() else { return };
        let tx = self.tx.clone();
        self.lib.busy = true;
        self.status = "Restoring the backup…".into();
        std::thread::spawn(move || {
            let r = store.restore(&zip).map(|ids| format!("Restored {} project{}.", ids.len(), if ids.len() == 1 { "" } else { "s" }));
            let _ = tx.send(crate::Msg::Lib(LibMsg::Done(r)));
        });
    }

    pub(crate) fn lib_msg(&mut self, msg: LibMsg) {
        match msg {
            LibMsg::Done(r) => {
                self.lib.busy = false;
                self.lib.reload();
                self.status = r.unwrap_or_else(|e| e);
            }
        }
    }

    /// Shares a project file (the phone's share sheet).
    pub(crate) fn share_entry(&mut self, id: &str) {
        let Some(store) = self.lib.store.clone() else { return };
        let Some(m) = store.meta(id) else { return };
        // a self-contained copy: the zip has the media too
        let out = self.platform.temp_dir().join(format!("{}.zip", export::slug(m.name())));
        let r = store.backup(Some(&[id.to_string()]), &out).and_then(|_| self.platform.share(&out));
        // the share sheet reads the copy the platform made
        let _ = fs::remove_file(&out);
        if let Err(e) = r {
            self.status = e;
        }
    }

    // ---- dialogs ----

    /// The desktop's library dialogs: the recovery offer and the import bar, then [`State::library_dialogs`].
    pub(crate) fn library_modals(&mut self, ctx: &egui::Context) {
        let fit = |w: f32| w.min(ctx.content_rect().width() - 48.0);
        let btn = |ui: &mut egui::Ui, text: &str, main: bool| {
            let b = if main { primary(text) } else { egui::Button::new(text) };
            ui.add(b.min_size(Vec2::new(96.0, 28.0))).clicked()
        };

        if self.lib.offer_import && self.confirm.is_none() && self.picking.is_none() {
            let name = self.path.as_ref().and_then(|p| p.file_name()).map_or_else(String::new, |n| n.to_string_lossy().to_string());
            egui::Area::new(Id::unique("lib_import"))
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 50.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, EDGE))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("{name} is outside your library.")).color(SILVER));
                                if ui
                                    .add(primary("Import into library"))
                                    .on_hover_text("Copies the project and its media into the library")
                                    .clicked()
                                {
                                    self.import_into_library();
                                }
                                if ui.button("Keep as file").clicked() {
                                    self.lib.offer_import = false;
                                }
                            });
                        });
                });
        }

        if let Some(r) = self.lib.recovery.clone()
            && self.confirm.is_none()
        {
            let mut choice = None;
            egui::Modal::new(Id::unique("lib_recover")).show(ctx, |ui| {
                ui.set_width(fit(420.0));
                ui.label(RichText::new("Recover unsaved work?").heading().color(Color32::WHITE));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Lyricom did not close normally last time. {} has changes from {} that were never saved.",
                        r.title,
                        ago(now_ms(), r.autosaved_ms)
                    ))
                    .color(SILVER_DIM),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if btn(ui, "Recover", true) {
                        choice = Some(true);
                    }
                    if btn(ui, "Not now", false) {
                        choice = Some(false);
                    }
                });
            });
            match choice {
                Some(true) => self.recover(),
                Some(false) => self.dismiss_recovery(),
                None => {}
            }
        }
        self.library_dialogs(ctx);
    }

    /// Restore version, Rename and Delete dialogs (both shells).
    pub(crate) fn library_dialogs(&mut self, ctx: &egui::Context) {
        let fit = |w: f32| w.min(ctx.content_rect().width() - 48.0);
        let btn = |ui: &mut egui::Ui, text: &str, main: bool| {
            let b = if main { primary(text) } else { egui::Button::new(text) };
            ui.add(b.min_size(Vec2::new(96.0, 28.0))).clicked()
        };

        if let Some(list) = self.lib.versions.take() {
            let now = counts(&self.project);
            let mut open = true;
            let mut pick = None;
            egui::Modal::new(Id::unique("lib_versions")).show(ctx, |ui| {
                ui.set_width(fit(520.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Restore version").heading().color(Color32::WHITE));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            open = false;
                        }
                    });
                });
                hint(ui, "Autosaves of this project, newest first. Restoring is one undo step.");
                ui.add_space(6.0);
                if list.is_empty() {
                    ui.label(RichText::new("No versions yet. They are made as you work.").color(SILVER_DIM));
                }
                egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.6).min(460.0)).show(ui, |ui| {
                    for (i, (v, c)) in list.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!("{}  \u{00b7}  {} UTC", ago(now_ms(), v.ms), utc(v.ms))).color(Color32::WHITE),
                                );
                                ui.label(RichText::new(diff_summary(*c, now)).size(12.0).color(SILVER_DIM));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Restore").clicked() {
                                    pick = Some(i);
                                }
                            });
                        });
                        ui.separator();
                    }
                });
            });
            if let Some(i) = pick {
                self.restore_version(&list[i].0);
            } else if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.lib.versions = Some(list);
            }
        }

        if let Some((id, mut name)) = self.lib.home.renaming.take() {
            let mut done = None;
            egui::Modal::new(Id::unique("lib_rename")).show(ctx, |ui| {
                ui.set_width(fit(380.0));
                ui.label(RichText::new("Rename project").heading().color(Color32::WHITE));
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                if !r.has_focus() && !r.lost_focus() {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if btn(ui, "Rename", true) || enter {
                        done = Some(true);
                    }
                    if btn(ui, "Cancel", false) {
                        done = Some(false);
                    }
                });
            });
            match done {
                Some(true) => self.home_rename(&id, &name),
                Some(false) => {}
                None => self.lib.home.renaming = Some((id, name)),
            }
        }

        if let Some((id, title)) = self.lib.home.deleting.take() {
            let mut done = None;
            egui::Modal::new(Id::unique("lib_delete")).show(ctx, |ui| {
                ui.set_width(fit(380.0));
                ui.label(RichText::new(format!("Delete {title}?")).heading().color(Color32::WHITE));
                ui.add_space(4.0);
                ui.label(RichText::new("It moves to the trash. You can undo right after.").color(SILVER_DIM));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Delete").color(Color32::WHITE))
                                .fill(RED.gamma_multiply(0.8))
                                .min_size(Vec2::new(96.0, 28.0)),
                        )
                        .clicked()
                    {
                        done = Some(true);
                    }
                    if btn(ui, "Cancel", false) {
                        done = Some(false);
                    }
                });
            });
            match done {
                Some(true) => self.home_delete(&id),
                Some(false) => {}
                None => self.lib.home.deleting = Some((id, title)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyricom::project::{Key, Param, Track};

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lyricom_lib_{name}_{}_{}", std::process::id(), now_ms()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn titled(t: &str) -> Project {
        let mut p = Project::default();
        p.look.title = t.into();
        p.look.artist = "Band".into();
        p
    }

    #[test]
    fn create_list_rename_duplicate_delete_restore() {
        let d = temp("store");
        let lib = Library::open(d.join("projects"));
        let a = lib.create(&titled("Alpha"), false, None).unwrap();
        lib.write(&a, &titled("Alpha"), Kind::Save, Some(b"png")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let b = lib.create(&titled("Beta"), false, None).unwrap();
        lib.write(&b, &titled("Beta"), Kind::Auto, None).unwrap();
        let hidden = lib.create(&titled("Hidden"), true, Some(d.join("x.lyricom"))).unwrap();

        let list = lib.list();
        assert_eq!(list.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Beta", "Alpha"], "newest first, hidden left out");
        assert_eq!(list[1].artist, "Band");
        assert!(list[1].lines > 0 && list[1].duration_s > 0.0);
        assert_eq!(lib.entry_of(&lib.project_file(&a)), Some(a.clone()));
        assert_eq!(lib.entry_of(&d.join("elsewhere").join(PROJECT)), None);

        // a never-saved entry opens from its autosave
        assert_eq!(lib.load(&b).unwrap().look.title, "Beta");

        lib.rename(&a, "Alpha 2").unwrap();
        assert_eq!(lib.meta(&a).unwrap().title, "Alpha 2");
        assert_eq!(lib.load(&a).unwrap().look.title, "Alpha 2");

        let c = lib.duplicate(&a).unwrap();
        assert_ne!(c, a);
        assert_eq!(lib.load(&c).unwrap().look.title, "Alpha 2 (copy)");
        assert!(lib.thumbnail(&c).is_file());
        assert!(lib.versions(&c).is_empty(), "a copy starts its own history");

        lib.trash(&a).unwrap();
        assert!(!lib.exists(&a));
        assert!(lib.list().iter().all(|m| m.id != a));
        lib.untrash(&a).unwrap();
        assert_eq!(lib.load(&a).unwrap().look.title, "Alpha 2");

        lib.purge_hidden(None);
        assert!(!lib.dir(&hidden).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn media_is_copied_and_paths_rewritten() {
        let d = temp("media");
        let outside = d.join("music");
        fs::create_dir_all(&outside).unwrap();
        let song = outside.join("Artist - Song.mp3");
        let photo = outside.join("a.jpg");
        fs::write(&song, b"song bytes").unwrap();
        fs::write(&photo, b"photo").unwrap();
        let lib = Library::open(d.join("projects"));
        let mut p = titled("Media");
        p.song = Some(song.clone());
        p.photos = vec![photo.clone(), d.join("missing.jpg")];
        let id = lib.create(&p, false, None).unwrap();
        lib.write(&id, &p, Kind::Save, None).unwrap();
        // the project in memory keeps its paths
        assert_eq!(p.song.as_ref(), Some(&song));

        let saved = lib.load(&id).unwrap();
        let media = lib.dir(&id).join(MEDIA);
        assert_eq!(saved.song, Some(media.join("Artist - Song.mp3")));
        assert_eq!(saved.photos[0], media.join("a.jpg"));
        assert_eq!(saved.photos[1], d.join("missing.jpg"), "missing files keep their path");
        assert!(saved.validate().is_ok(), "copies are absolute local paths");

        // the originals can move away now
        fs::remove_dir_all(&outside).unwrap();
        assert_eq!(fs::read(saved.song.as_ref().unwrap()).unwrap(), b"song bytes");

        // writing again reuses the copy; a different file with the same name gets its own
        lib.write(&id, &saved, Kind::Save, None).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("a.jpg"), b"another photo").unwrap();
        let mut q = saved.clone();
        q.photos.push(outside.join("a.jpg"));
        lib.write(&id, &q, Kind::Save, None).unwrap();
        let again = lib.load(&id).unwrap();
        assert_eq!(again.photos[2], media.join("a-2.jpg"));
        assert_eq!(fs::read_dir(&media).unwrap().count(), 3);

        // a duplicate points at its own copies
        let dup = lib.duplicate(&id).unwrap();
        let dp = lib.load(&dup).unwrap();
        assert!(dp.song.unwrap().starts_with(lib.dir(&dup)));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn versions_rotate_and_skip_duplicates() {
        let d = temp("versions");
        let lib = Library::open(d.join("projects"));
        let mut p = titled("V");
        let id = lib.create(&p, false, None).unwrap();
        for i in 0..(VERSIONS_MAX + 5) {
            p.speed = 10.0 + i as f64;
            lib.write(&id, &p, Kind::Auto, None).unwrap();
        }
        lib.write(&id, &p, Kind::Auto, None).unwrap();
        let vs = lib.versions(&id);
        assert_eq!(vs.len(), VERSIONS_MAX);
        assert!(vs.windows(2).all(|w| w[0].ms > w[1].ms), "newest first");
        assert_eq!(lib.load_version(&id, &vs[0]).unwrap().speed, 10.0 + (VERSIONS_MAX + 4) as f64);
        assert_eq!(lib.load_version(&id, vs.last().unwrap()).unwrap().speed, 15.0, "the oldest ones went");

        let mut q = p.clone();
        q.keys.push(Track { param: Param::Glow, keys: vec![Key { t: 0.0, v: 0.5, ease: Default::default() }] });
        let s = diff_summary(counts(&p), counts(&q));
        assert!(s.contains("0 keyframes (\u{2212}1)"), "{s}");
        assert!(diff_summary(counts(&q), counts(&q)).ends_with("1 keyframe"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn recovery_needs_marker_and_newer_autosave() {
        let d = temp("recovery");
        let lib = Library::open(d.join("projects"));
        let p = titled("Crashy");
        let id = lib.create(&p, false, None).unwrap();
        lib.write(&id, &p, Kind::Save, None).unwrap();

        // no marker: the last run closed normally
        assert_eq!(recovery(&d, &lib), None);
        mark_session(&d, Some(&id));
        assert_eq!(recovery(&d, &lib), None, "nothing newer than the save");

        let mut work = p.clone();
        work.speed = 123.0;
        lib.write(&id, &work, Kind::Auto, None).unwrap();
        let r = recovery(&d, &lib).unwrap();
        assert_eq!((r.id.as_str(), r.title.as_str()), (id.as_str(), "Crashy"));
        assert_eq!(lib.load_autosave(&id).unwrap().speed, 123.0);
        assert_eq!(lib.load(&id).unwrap().speed, p.speed, "the saved file is untouched");

        // a save afterwards (e.g. the phone going to the background) makes it safe again
        lib.write(&id, &work, Kind::Save, None).unwrap();
        assert_eq!(recovery(&d, &lib), None);
        end_session(&d);
        assert!(!d.join("session.json").exists());

        let report = crash_report("Crashy", 0, "boom", "x.rs:1", "main", "bt");
        assert!(report.lines().next().unwrap().starts_with("Lyricom stopped unexpectedly while you were editing \"Crashy\";"));
        assert!(report.contains("Time: 1970-01-01 00:00 UTC") && report.contains("Panic: boom"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn zip_round_trip() {
        let d = temp("zip");
        let src = d.join("music.mp3");
        fs::write(&src, vec![7u8; 5000]).unwrap();
        let lib = Library::open(d.join("projects"));
        let mut p = titled("Zipped");
        p.song = Some(src);
        let id = lib.create(&p, false, None).unwrap();
        lib.write(&id, &p, Kind::Save, Some(b"thumb")).unwrap();
        let other = lib.create(&titled("Other"), false, None).unwrap();
        lib.write(&other, &titled("Other"), Kind::Save, None).unwrap();

        let zip = d.join("backup.zip");
        assert_eq!(lib.backup(None, &zip).unwrap(), 2);

        // into an empty library on "another device": same ids, media relinked
        let fresh = Library::open(d.join("device2").join("projects"));
        let mut ids = fresh.restore(&zip).unwrap();
        ids.sort();
        let mut want = vec![id.clone(), other.clone()];
        want.sort();
        assert_eq!(ids, want);
        let back = fresh.load(&id).unwrap();
        assert_eq!(back.look.title, "Zipped");
        let song = back.song.unwrap();
        assert!(song.starts_with(fresh.dir(&id)), "{}", song.display());
        assert_eq!(fs::read(song).unwrap().len(), 5000);
        assert!(fresh.thumbnail(&id).is_file());

        // into the same library: taken ids get new ones
        let again = lib.restore(&zip).unwrap();
        assert_eq!(again.len(), 2);
        assert!(again.iter().all(|i| *i != id && *i != other));
        assert_eq!(lib.list().len(), 4);

        // a single project, and a file that is not a backup
        assert_eq!(lib.backup(Some(std::slice::from_ref(&id)), &d.join("one.zip")).unwrap(), 1);
        fs::write(d.join("junk.zip"), b"not a zip").unwrap();
        assert!(lib.restore(&d.join("junk.zip")).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn loose_files_migrate_into_entries() {
        let d = temp("migrate");
        let root = d.join("projects");
        fs::create_dir_all(&root).unwrap();
        titled("Old phone project").save(&root.join("old.lyricom")).unwrap();
        let lib = Library::open(root.clone());
        let list = lib.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "Old phone project");
        assert!(list[0].saved_ms > 0);
        assert!(!root.join("old.lyricom").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn times_read_well() {
        assert_eq!(utc(0), "1970-01-01 00:00");
        assert_eq!(utc(1_764_942_180_000), "2025-12-05 13:43");
        assert_eq!(ago(10_000_000, 10_000_000 - 5 * 60_000), "5 min ago");
        assert_eq!(minutes(205.4), "3:25");
    }
}
