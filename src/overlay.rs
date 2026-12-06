//! Independent visual layers, ordered from back to front and timed in video seconds.

use crate::project::{Ease, MAX_OFFSET_S};
use serde::{Deserialize, Serialize};

pub const MAX_LAYERS: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Text(String),
    Photo(usize),
    Rectangle,
    Ellipse,
    Star,
    Heart,
}

impl Content {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Text(_) => "Text",
            Self::Photo(_) => "Photo",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Star => "Star sticker",
            Self::Heart => "Heart sticker",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Motion {
    #[default]
    None,
    Fade,
    Slide,
    Pop,
}

impl Motion {
    pub const ALL: [Self; 4] = [Self::None, Self::Fade, Self::Slide, Self::Pop];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Fade => "Fade",
            Self::Slide => "Slide",
            Self::Pop => "Pop",
        }
    }

    /// Vertical offset as a fraction of the frame, scale, and opacity.
    fn sample(self, amount: f32, direction: f32) -> (f32, f32, f32) {
        match self {
            Self::None => (0.0, 1.0, 1.0),
            Self::Fade => (0.0, 1.0, 1.0 - amount),
            Self::Slide => (0.14 * amount * direction, 1.0, 1.0),
            Self::Pop => (0.0, 1.0 - 0.38 * amount, 1.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
    pub content: Content,
    pub start_s: f64,
    pub end_s: f64,
    pub visible: bool,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub opacity: f32,
    pub color: [u8; 3],
    pub enter: Motion,
    pub exit: Motion,
    pub repeat: Motion,
    pub transition_s: f64,
    pub ease: Ease,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            content: Content::Text("Your text".into()),
            start_s: 0.0,
            end_s: 3.0,
            visible: true,
            x: 0.5,
            y: 0.25,
            size: 0.35,
            opacity: 1.0,
            color: [245, 197, 66],
            enter: Motion::None,
            exit: Motion::None,
            repeat: Motion::None,
            transition_s: 0.35,
            ease: Ease::Ease,
        }
    }
}

impl Layer {
    pub const TRANSITION_RANGE: (f64, f64) = (0.05, 5.0);
    pub const SIZE_RANGE: (f32, f32) = (0.03, 1.0);

    pub fn label(&self) -> &str {
        match &self.content {
            Content::Text(text) if !text.trim().is_empty() => text.lines().next().unwrap_or("Text"),
            _ => self.content.label(),
        }
    }

    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        match &self.content {
            Content::Text(text) => text.as_str(),
            _ => "",
        }
        .chars()
    }

    pub(crate) fn valid(&self, photo_count: usize) -> bool {
        let (min_size, max_size) = Self::SIZE_RANGE;
        let (min_time, max_time) = Self::TRANSITION_RANGE;
        self.start_s >= 0.0
            && self.end_s - self.start_s >= 0.01
            && self.end_s <= MAX_OFFSET_S
            && [self.x, self.y, self.opacity].iter().all(|v| (0.0..=1.0).contains(v))
            && (min_size..=max_size).contains(&self.size)
            && (min_time..=max_time).contains(&self.transition_s)
            && match &self.content {
                Content::Photo(index) => *index < photo_count,
                Content::Text(text) => text.len() <= 4096,
                _ => true,
            }
    }

    pub(crate) fn pose(&self, second: f64) -> Option<(f32, f32, f32)> {
        if !self.visible || !(self.start_s..self.end_s).contains(&second) {
            return None;
        }
        let age = second - self.start_s;
        let remaining = self.end_s - second;
        let window = self.transition_s.min((self.end_s - self.start_s) * 0.5);
        let phase = |t: f64| 1.0 - self.ease.sample((t / window).clamp(0.0, 1.0) as f32);
        let (in_y, in_scale, in_alpha) = self.enter.sample(phase(age), 1.0);
        let (out_y, out_scale, out_alpha) = self.exit.sample(phase(remaining), -1.0);
        let wave = ((age * std::f64::consts::TAU / 1.5).cos() * -0.5 + 0.5) as f32 * 0.4;
        let (loop_y, loop_scale, loop_alpha) = self.repeat.sample(wave, 1.0);
        Some((
            self.y + in_y + out_y + loop_y,
            self.size * in_scale * out_scale * loop_scale,
            (self.opacity * in_alpha * out_alpha * loop_alpha).clamp(0.0, 1.0),
        ))
    }
}
