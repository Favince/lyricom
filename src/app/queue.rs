//! Render queue: jobs run one at a time, each from a snapshot of the project.

use lyricom::export::{self, Format, Progress};
use lyricom::project::Project;
use lyricom::render::{Font, Media};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

pub enum Status {
    Queued,
    /// Loading photos / finding beats before the export starts.
    Preparing(Receiver<Result<Arc<Progress>, String>>, Arc<AtomicBool>),
    /// Cancelled while preparing; waits for the prep thread so a render it started gets stopped too.
    Cancelling(Receiver<Result<Arc<Progress>, String>>),
    Rendering(Arc<Progress>),
    Done {
        secs: f64,
    },
    Failed(String),
    Cancelled,
}

pub struct Job {
    pub id: u64,
    pub out: PathBuf,
    pub project: Project,
    /// Decoded photos when they were ready at the time of adding; loaded at start otherwise.
    media: Option<Arc<Media>>,
    /// Beat times when the song was analysed; found at start otherwise.
    beats: Option<Vec<f64>>,
    pub status: Status,
}

impl Job {
    pub fn name(&self) -> String {
        self.out.file_name().map_or_else(|| self.out.display().to_string(), |n| n.to_string_lossy().to_string())
    }

    pub fn format(&self) -> Format {
        self.project.export.format
    }

    pub fn is_active(&self) -> bool {
        matches!(self.status, Status::Preparing(..) | Status::Cancelling(_) | Status::Rendering(_))
    }
}

#[derive(Default)]
pub struct Queue {
    pub jobs: Vec<Job>,
    /// Start the next queued job whenever nothing is rendering.
    pub running: bool,
    /// Output chosen in the panel for the next job, and the format it was chosen for.
    pub out: Option<PathBuf>,
    pub out_fmt: Option<Format>,
    next_id: u64,
}

impl Queue {
    pub fn add(&mut self, project: Project, out: PathBuf, media: Option<Arc<Media>>, beats: Option<Vec<f64>>) {
        self.next_id += 1;
        self.jobs.push(Job { id: self.next_id, out, project, media, beats, status: Status::Queued });
    }

    pub fn active(&self) -> bool {
        self.jobs.iter().any(Job::is_active)
    }

    pub fn queued(&self) -> usize {
        self.jobs.iter().filter(|j| matches!(j.status, Status::Queued)).count()
    }

    /// Short status for the status bar.
    pub fn summary(&self) -> Option<String> {
        let j = self.jobs.iter().find(|j| j.is_active())?;
        let pct = match &j.status {
            Status::Rendering(p) => {
                let total = p.total.load(Ordering::Relaxed).max(1);
                format!("{:.0}%", p.done.load(Ordering::Relaxed) as f64 * 100.0 / total as f64)
            }
            Status::Cancelling(_) => "cancelling".into(),
            _ => "preparing".into(),
        };
        Some(format!("Rendering {} \u{00b7} {pct}", j.name()))
    }

    pub fn cancel(&mut self, id: u64) {
        let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) else { return };
        match &j.status {
            Status::Queued => j.status = Status::Cancelled,
            Status::Preparing(..) => {
                if let Status::Preparing(rx, stop) = std::mem::replace(&mut j.status, Status::Cancelled) {
                    stop.store(true, Ordering::Relaxed);
                    j.status = Status::Cancelling(rx);
                }
            }
            Status::Rendering(p) => p.cancel.store(true, Ordering::Relaxed),
            _ => {}
        }
    }

    /// Cancels every job that has not finished; for Exit.
    pub fn cancel_all(&mut self) {
        let ids: Vec<u64> = self.jobs.iter().map(|j| j.id).collect();
        for id in ids {
            self.cancel(id);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.jobs.retain(|j| j.id != id || j.is_active());
    }

    pub fn clear_finished(&mut self) {
        self.jobs.retain(|j| matches!(j.status, Status::Queued) || j.is_active());
    }

    /// Updates job states and starts the next job when the queue runs.
    pub fn tick(&mut self, font: &Font, ffmpeg: Option<&Path>) {
        for j in &mut self.jobs {
            let next = match &j.status {
                Status::Preparing(rx, _) => match rx.try_recv() {
                    Ok(Ok(p)) => Some(Status::Rendering(p)),
                    Ok(Err(e)) => Some(Status::Failed(e)),
                    Err(TryRecvError::Disconnected) => Some(Status::Failed("The render stopped unexpectedly.".into())),
                    Err(TryRecvError::Empty) => None,
                },
                Status::Cancelling(rx) => match rx.try_recv() {
                    // the render had already started: stop it and wait for it to wind down
                    Ok(Ok(p)) => {
                        p.cancel.store(true, Ordering::Relaxed);
                        Some(Status::Rendering(p))
                    }
                    Ok(Err(_)) | Err(TryRecvError::Disconnected) => Some(Status::Cancelled),
                    Err(TryRecvError::Empty) => None,
                },
                Status::Rendering(p) => p.result.lock().unwrap().take().map(|r| match r {
                    Ok(_) => Status::Done { secs: p.started.elapsed().as_secs_f64() },
                    Err(e) if p.cancel.load(Ordering::Relaxed) || e.contains("cancelled") => Status::Cancelled,
                    Err(e) => Status::Failed(e),
                }),
                _ => None,
            };
            if let Some(s) = next {
                j.status = s;
            }
        }
        if !self.running || self.active() {
            return;
        }
        let Some(j) = self.jobs.iter_mut().find(|j| matches!(j.status, Status::Queued)) else { return };
        // a PNG sequence needs no ffmpeg (beats are skipped without it), like the CLI
        let ffmpeg = ffmpeg.map(Path::to_path_buf);
        let ff = match (&ffmpeg, j.format().is_sequence()) {
            (Some(f), _) => f.clone(),
            (None, true) => PathBuf::from("ffmpeg"),
            (None, false) => {
                j.status = Status::Failed("ffmpeg not found. Install it with: winget install Gyan.FFmpeg".into());
                return;
            }
        };
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (project, out, media, beats, font, stop2) =
            (j.project.clone(), j.out.clone(), j.media.clone(), j.beats.clone(), font.clone(), stop.clone());
        std::thread::spawn(move || {
            let media = media.unwrap_or_else(|| Arc::new(project.media().0));
            let beats = match beats {
                Some(b) => Ok(b),
                None => export::project_beats(ffmpeg.as_deref(), &project, &project.timeline()),
            };
            let r = match beats {
                Ok(beats) if !stop2.load(Ordering::Relaxed) => {
                    Ok(export::start(export::Job { ffmpeg: ff, out, project, font, media, beats }))
                }
                Ok(_) => Err("Export cancelled.".into()),
                Err(e) => Err(e),
            };
            let _ = tx.send(r);
        });
        j.status = Status::Preparing(rx, stop);
    }
}
