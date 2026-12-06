//! Draws preview frames on a worker thread so the window never waits on rendering.

use eframe::egui;
use lyricom::overlay::Layer;
use lyricom::project::{Effects, LineFx, PhotoClip};
use lyricom::render::{Font, FrameParams, Look, Media, Scene, Surface};
use lyricom::timeline::Timeline;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

/// Preview resolution choices; the scale is relative to 1080x1920.
#[derive(Clone, Copy, PartialEq)]
pub enum Quality {
    Full,
    Half,
    Quarter,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Full, Quality::Half, Quality::Quarter];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Full => "Full",
            Quality::Half => "Half",
            Quality::Quarter => "Quarter",
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Quality::Full => 1.0,
            Quality::Half => 0.5,
            Quality::Quarter => 0.25,
        }
    }

    pub fn index(self) -> usize {
        Quality::ALL.iter().position(|q| *q == self).unwrap_or(1)
    }
}

pub struct Job {
    pub font: Arc<Font>,
    pub tl: Arc<Timeline>,
    pub look: Look,
    pub fx: Effects,
    pub lines: BTreeMap<usize, LineFx>,
    pub beats: Arc<Vec<f64>>,
    pub media: Arc<Media>,
    pub photo_clips: BTreeMap<usize, PhotoClip>,
    pub layers: Vec<Layer>,
    pub video_start: f64,
    pub params: FrameParams,
    pub scale: f32,
}

pub struct Previewer {
    ctx: egui::Context,
    tx: Sender<Job>,
    rx: Receiver<(Vec<u8>, [usize; 2])>,
    /// A frame is being drawn.
    pub busy: bool,
    /// Something besides the frame params changed; draw even if the params are the same.
    pub dirty: bool,
    pub last: Option<FrameParams>,
}

impl Previewer {
    pub fn spawn(ctx: egui::Context) -> Previewer {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let mut surface: Option<(f32, Surface)> = None;
            while let Ok(mut job) = jobs.recv() {
                // latest job wins
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                if surface.as_ref().is_none_or(|(s, _)| *s != job.scale) {
                    surface = Some((job.scale, Surface::new(job.scale)));
                }
                let s = &mut surface.as_mut().unwrap().1;
                let scene = Scene {
                    tl: &job.tl,
                    look: &job.look,
                    fx: &job.fx,
                    lines: &job.lines,
                    beats: &job.beats,
                    media: &job.media,
                    photo_clips: Some((&job.photo_clips, job.video_start)),
                    layers: &job.layers,
                };
                s.draw(&job.font, &scene, &job.params);
                let f = &s.frame;
                if done.send((f.data().to_vec(), [f.width() as usize, f.height() as usize])).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        });
        Previewer { ctx, tx, rx, busy: false, dirty: true, last: None }
    }

    /// The newest finished frame, if any. Starts a new worker when the old one died (a panic).
    pub fn take(&mut self) -> Option<(Vec<u8>, [usize; 2])> {
        let mut latest = None;
        loop {
            match self.rx.try_recv() {
                Ok(f) => latest = Some(f),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    *self = Previewer::spawn(self.ctx.clone());
                    return None;
                }
            }
        }
        if latest.is_some() {
            self.busy = false;
        }
        latest
    }

    /// Sends a job unless one is in flight or nothing changed. Returns true when sent.
    pub fn submit(&mut self, job: Job) -> bool {
        if self.busy || (!self.dirty && self.last == Some(job.params)) {
            return false;
        }
        let params = job.params;
        if self.tx.send(job).is_ok() {
            self.busy = true;
            self.dirty = false;
            self.last = Some(params);
            return true;
        }
        false
    }
}
