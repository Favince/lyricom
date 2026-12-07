//! Independent visual layers, ordered from back to front and timed in video seconds.

use crate::project::{Ease, Key, MAX_OFFSET_S, clamp32, eval_keys, upsert_key};
use serde::{Deserialize, Serialize};

pub const MAX_LAYERS: usize = 64;
/// Layer keys closer than this many seconds are the same key.
const KEY_EPS_S: f64 = 0.001;

/// Key times start at the layer's in-point: a playhead before it keys (and reads) the first moment.
fn key_time(local_s: f64) -> f64 {
    if local_s.is_finite() { local_s.max(0.0) } else { 0.0 }
}
/// Seconds per turn of the Spin loop.
const SPIN_PERIOD_S: f64 = 4.0;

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
    #[serde(alias = "Slide")]
    SlideUp,
    SlideDown,
    SlideLeft,
    SlideRight,
    Pop,
    /// Grows from nothing to full size.
    Zoom,
    /// Turns half a circle while growing in; as a loop, a slow continuous spin.
    Spin,
}

/// What a motion adds at one moment: offset (fractions of the frame), scale, opacity and rotation (degrees).
struct Offset {
    dx: f32,
    dy: f32,
    scale: f32,
    alpha: f32,
    rot: f32,
}

impl Motion {
    pub const ALL: [Self; 9] =
        [Self::None, Self::Fade, Self::SlideUp, Self::SlideDown, Self::SlideLeft, Self::SlideRight, Self::Pop, Self::Zoom, Self::Spin];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Fade => "Fade",
            Self::SlideUp => "Slide up",
            Self::SlideDown => "Slide down",
            Self::SlideLeft => "Slide left",
            Self::SlideRight => "Slide right",
            Self::Pop => "Pop",
            Self::Zoom => "Zoom",
            Self::Spin => "Spin",
        }
    }

    /// `amount` 0..1 is how far out of place the layer is; `direction` is 1 coming in, -1 going out.
    fn sample(self, amount: f32, direction: f32) -> Offset {
        let slide = 0.14 * amount * direction;
        let (mut o, a) = (Offset { dx: 0.0, dy: 0.0, scale: 1.0, alpha: 1.0, rot: 0.0 }, amount);
        match self {
            Self::None => {}
            Self::Fade => o.alpha = 1.0 - a,
            Self::SlideUp => o.dy = slide,
            Self::SlideDown => o.dy = -slide,
            Self::SlideLeft => o.dx = slide,
            Self::SlideRight => o.dx = -slide,
            Self::Pop => o.scale = 1.0 - 0.38 * a,
            Self::Zoom => o.scale = 1.0 - a,
            Self::Spin => {
                o.scale = 1.0 - a;
                o.rot = -180.0 * a * direction;
            }
        }
        // a custom ease can overshoot past 1; a scale below zero would mirror or hide the layer
        o.scale = o.scale.max(0.0);
        o
    }
}

/// A layer value that can be keyframed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LayerParam {
    X,
    Y,
    Size,
    Opacity,
    Rotation,
}

impl LayerParam {
    pub const ALL: [Self; 5] = [Self::X, Self::Y, Self::Size, Self::Opacity, Self::Rotation];

    pub fn label(self) -> &'static str {
        match self {
            Self::X => "Horizontal",
            Self::Y => "Vertical",
            Self::Size => "Size",
            Self::Opacity => "Opacity",
            Self::Rotation => "Rotation",
        }
    }

    pub fn range(self) -> (f32, f32) {
        match self {
            Self::X | Self::Y | Self::Opacity => (0.0, 1.0),
            Self::Size => Layer::SIZE_RANGE,
            Self::Rotation => Layer::ROTATION_RANGE,
        }
    }
}

/// Keys for one layer value, sorted by time. Key times are seconds from the layer's `start_s`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerTrack {
    pub param: LayerParam,
    #[serde(default)]
    pub keys: Vec<Key>,
}

/// Where and how a layer shows at one moment, after keys and motions. `x`, `y` and `size` are fractions of
/// the frame (size of its width), `rotation` is in degrees, clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub opacity: f32,
    pub rotation: f32,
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
    /// Degrees, clockwise, in `ROTATION_RANGE`.
    pub rotation: f32,
    pub color: [u8; 3],
    pub enter: Motion,
    pub exit: Motion,
    pub repeat: Motion,
    pub transition_s: f64,
    pub ease: Ease,
    /// Keyframed values; a value without a track (or with no keys) uses its base field.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<LayerTrack>,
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
            rotation: 0.0,
            color: [245, 197, 66],
            enter: Motion::None,
            exit: Motion::None,
            repeat: Motion::None,
            transition_s: 0.35,
            ease: Ease::Ease,
            keys: Vec::new(),
        }
    }
}

impl Layer {
    pub const TRANSITION_RANGE: (f64, f64) = (0.05, 5.0);
    pub const SIZE_RANGE: (f32, f32) = (0.03, 1.0);
    pub const ROTATION_RANGE: (f32, f32) = (-360.0, 360.0);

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

    /// Layer-local seconds (what key times count) for a video second.
    pub fn local(&self, video_s: f64) -> f64 {
        video_s - self.start_s
    }

    /// Moves the layer's in-point while its keys stay where they are in video time (a left trim).
    /// Keys that end up before the new start are dropped, leaving a key at the start with the value they gave there.
    pub fn set_start(&mut self, start_s: f64) {
        let delta = start_s - self.start_s;
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        for tr in &mut self.keys {
            if tr.keys.first().is_some_and(|k| k.t < delta - KEY_EPS_S) {
                let v = eval_keys(&tr.keys, delta, tr.param.range()).unwrap_or_default();
                let ease = tr.keys.iter().rev().find(|k| k.t <= delta).map(|k| k.ease).unwrap_or_default();
                tr.keys.retain(|k| k.t >= delta - KEY_EPS_S);
                let i = upsert_key(&mut tr.keys, delta, v, KEY_EPS_S);
                tr.keys[i].ease = ease;
            }
            for k in &mut tr.keys {
                k.t = (k.t - delta).max(0.0);
            }
        }
        self.start_s = start_s;
    }

    /// The value `p` has when it is not animated.
    pub fn base(&self, p: LayerParam) -> f32 {
        match p {
            LayerParam::X => self.x,
            LayerParam::Y => self.y,
            LayerParam::Size => self.size,
            LayerParam::Opacity => self.opacity,
            LayerParam::Rotation => self.rotation,
        }
    }

    /// Sets the unanimated value of `p`, clamped to its range.
    pub fn set_base(&mut self, p: LayerParam, v: f32) {
        let v = clamp32(v, p.range(), self.base(p));
        match p {
            LayerParam::X => self.x = v,
            LayerParam::Y => self.y = v,
            LayerParam::Size => self.size = v,
            LayerParam::Opacity => self.opacity = v,
            LayerParam::Rotation => self.rotation = v,
        }
    }

    pub fn track(&self, p: LayerParam) -> Option<&LayerTrack> {
        self.keys.iter().find(|tr| tr.param == p)
    }

    pub fn track_mut(&mut self, p: LayerParam) -> Option<&mut LayerTrack> {
        self.keys.iter_mut().find(|tr| tr.param == p)
    }

    /// True when `p` has at least one key.
    pub fn animated(&self, p: LayerParam) -> bool {
        self.track(p).is_some_and(|tr| !tr.keys.is_empty())
    }

    /// Value of `p` at layer-local second `local_s`: its keys when animated, else the base value.
    pub fn value_at(&self, p: LayerParam, local_s: f64) -> f32 {
        self.track(p).and_then(|tr| eval_keys(&tr.keys, local_s, p.range())).unwrap_or_else(|| self.base(p))
    }

    /// Adds a key for `p` at layer-local second `local_s` (or updates the one within 1 ms), creating the
    /// track if needed. The value is clamped to the range. Returns the key's index in the track.
    pub fn set_key(&mut self, p: LayerParam, local_s: f64, value: f32) -> usize {
        let t = key_time(local_s);
        let v = clamp32(value, p.range(), self.value_at(p, t));
        if self.track(p).is_none() {
            self.keys.push(LayerTrack { param: p, keys: Vec::new() });
        }
        upsert_key(&mut self.track_mut(p).expect("track exists").keys, t, v, KEY_EPS_S)
    }

    /// Removes key `index` of `p`. When it was the last one the track goes too and its value becomes the base.
    pub fn remove_key(&mut self, p: LayerParam, index: usize) -> Option<Key> {
        let ti = self.keys.iter().position(|tr| tr.param == p)?;
        let keys = &mut self.keys[ti].keys;
        let removed = (index < keys.len()).then(|| keys.remove(index))?;
        if keys.is_empty() {
            self.keys.remove(ti);
            self.set_base(p, removed.v);
        }
        Some(removed)
    }

    /// (`p` is animated, a key of `p` sits at layer-local second `local_s`).
    pub fn key_mark(&self, p: LayerParam, local_s: f64) -> (bool, bool) {
        let local_s = key_time(local_s);
        match self.track(p).filter(|tr| !tr.keys.is_empty()) {
            Some(tr) => (true, tr.keys.iter().any(|k| (k.t - local_s).abs() < KEY_EPS_S)),
            None => (false, false),
        }
    }

    /// Sets `p` from a control: writes a key at `local_s` when animated, else the base value.
    pub fn set_value(&mut self, p: LayerParam, local_s: f64, v: f32) {
        if self.animated(p) {
            self.set_key(p, local_s, v);
        } else {
            self.set_base(p, v);
        }
    }

    /// The diamond button: adds a key at `local_s` with the current value, or removes the key there.
    /// Returns true when a key was added.
    pub fn toggle_key(&mut self, p: LayerParam, local_s: f64) -> bool {
        let local_s = key_time(local_s);
        let here = self.track(p).and_then(|tr| tr.keys.iter().position(|k| (k.t - local_s).abs() < KEY_EPS_S));
        match here {
            Some(i) => {
                self.remove_key(p, i);
                false
            }
            None => {
                self.set_key(p, local_s, self.value_at(p, local_s));
                true
            }
        }
    }

    pub(crate) fn valid(&self, photo_count: usize) -> bool {
        let (min_size, max_size) = Self::SIZE_RANGE;
        let (min_time, max_time) = Self::TRANSITION_RANGE;
        let (min_rot, max_rot) = Self::ROTATION_RANGE;
        self.start_s >= 0.0
            && self.end_s - self.start_s >= 0.01
            && self.end_s <= MAX_OFFSET_S
            && [self.x, self.y, self.opacity].iter().all(|v| (0.0..=1.0).contains(v))
            && (min_size..=max_size).contains(&self.size)
            && (min_rot..=max_rot).contains(&self.rotation)
            && (min_time..=max_time).contains(&self.transition_s)
            && self.ease.is_valid()
            && self.keys.len() <= LayerParam::ALL.len()
            && self.keys.iter().all(|tr| {
                let (lo, hi) = tr.param.range();
                tr.keys.iter().all(|k| k.t.is_finite() && k.t >= 0.0 && (lo..=hi).contains(&k.v) && k.ease.is_valid())
                    && tr.keys.is_sorted_by(|a, b| a.t <= b.t)
            })
            && match &self.content {
                Content::Photo(index) => *index < photo_count,
                Content::Text(text) => text.len() <= 4096,
                _ => true,
            }
    }

    /// Clamps the rotation and the keys (dropping non-finite times, duplicate and empty tracks), sorts the
    /// keys and fixes custom easing handles. The older fields are checked by `valid`.
    pub(crate) fn sanitize(&mut self) {
        self.rotation = clamp32(self.rotation, Self::ROTATION_RANGE, 0.0);
        self.ease = self.ease.sanitized();
        let mut seen = Vec::new();
        self.keys.retain(|tr| {
            !seen.contains(&tr.param) && !tr.keys.is_empty() && {
                seen.push(tr.param);
                true
            }
        });
        for tr in &mut self.keys {
            let range = tr.param.range();
            tr.keys.retain(|k| k.t.is_finite());
            for k in &mut tr.keys {
                k.t = k.t.max(0.0);
                k.v = clamp32(k.v, range, range.0);
                k.ease = k.ease.sanitized();
            }
            tr.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        self.keys.retain(|tr| !tr.keys.is_empty());
    }

    /// The layer at video second `second`: keyed values, then the In / Out / Loop motions on top.
    /// None while it is hidden or outside its time.
    pub fn pose(&self, second: f64) -> Option<Pose> {
        if !self.visible || !(self.start_s..self.end_s).contains(&second) {
            return None;
        }
        let age = second - self.start_s;
        let remaining = self.end_s - second;
        let window = self.transition_s.min((self.end_s - self.start_s) * 0.5);
        let phase = |t: f64| 1.0 - self.ease.sample((t / window).clamp(0.0, 1.0) as f32);
        let enter = self.enter.sample(phase(age), 1.0);
        let exit = self.exit.sample(phase(remaining), -1.0);
        let repeat = if self.repeat == Motion::Spin {
            let rot = ((age / SPIN_PERIOD_S).fract() * 360.0) as f32;
            Offset { dx: 0.0, dy: 0.0, scale: 1.0, alpha: 1.0, rot }
        } else {
            let wave = ((age * std::f64::consts::TAU / 1.5).cos() * -0.5 + 0.5) as f32 * 0.4;
            self.repeat.sample(wave, 1.0)
        };
        let v = |p| self.value_at(p, age);
        let parts = [&enter, &exit, &repeat];
        Some(Pose {
            x: v(LayerParam::X) + parts.iter().map(|o| o.dx).sum::<f32>(),
            y: v(LayerParam::Y) + parts.iter().map(|o| o.dy).sum::<f32>(),
            size: v(LayerParam::Size) * parts.iter().map(|o| o.scale).product::<f32>(),
            opacity: (v(LayerParam::Opacity) * parts.iter().map(|o| o.alpha).product::<f32>()).clamp(0.0, 1.0),
            rotation: v(LayerParam::Rotation) + parts.iter().map(|o| o.rot).sum::<f32>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_keys_evaluate_and_edit() {
        let mut l = Layer { start_s: 2.0, end_s: 10.0, ..Layer::default() };
        assert_eq!(l.value_at(LayerParam::X, 1.0), 0.5);
        assert_eq!(l.key_mark(LayerParam::X, 0.0), (false, false));
        // not animated: set_value writes the base
        l.set_value(LayerParam::X, 1.0, 0.2);
        assert_eq!((l.x, l.keys.len()), (0.2, 0));

        assert_eq!(l.set_key(LayerParam::X, 0.0, 0.0), 0);
        assert_eq!(l.set_key(LayerParam::X, 4.0, 1.0), 1);
        assert_eq!(l.set_key(LayerParam::X, 2.0, 0.25), 1);
        assert_eq!(l.track(LayerParam::X).unwrap().keys.len(), 3);
        assert_eq!(l.key_mark(LayerParam::X, 2.0), (true, true));
        assert_eq!(l.key_mark(LayerParam::X, 3.0), (true, false));
        assert!((l.value_at(LayerParam::X, 1.0) - 0.125).abs() < 1e-5);
        assert!((l.value_at(LayerParam::X, 3.0) - 0.625).abs() < 1e-5);
        assert_eq!(l.value_at(LayerParam::X, 9.0), 1.0);
        // values clamp to the range; updating within 1 ms keeps one key
        assert_eq!(l.set_key(LayerParam::X, 4.0004, 7.0), 2);
        assert_eq!(l.track(LayerParam::X).unwrap().keys[2].v, 1.0);
        // animated: set_value writes a key, not the base
        l.set_value(LayerParam::X, 3.0, 0.9);
        assert_eq!((l.x, l.track(LayerParam::X).unwrap().keys.len()), (0.2, 4));

        // the pose uses video seconds: layer second 3 is video second 5
        assert!((l.pose(5.0).unwrap().x - 0.9).abs() < 1e-5);

        // removing every key drops the track and keeps the last value as the base
        while l.animated(LayerParam::X) {
            l.remove_key(LayerParam::X, 0);
        }
        assert!(l.keys.is_empty());
        assert_eq!(l.x, 1.0);
        assert!(l.remove_key(LayerParam::X, 0).is_none());

        // toggle adds the current value, then removes it
        assert!(l.toggle_key(LayerParam::Rotation, 1.0));
        assert_eq!(l.track(LayerParam::Rotation).unwrap().keys[0].v, 0.0);
        assert!(!l.toggle_key(LayerParam::Rotation, 1.0));
        assert!(l.keys.is_empty());
    }

    #[test]
    fn motions_move_scale_and_spin() {
        let base = Layer { start_s: 0.0, end_s: 4.0, transition_s: 1.0, ease: Ease::Linear, ..Layer::default() };
        let at = |enter: Motion, s: f64| Layer { enter, ..base.clone() }.pose(s).unwrap();
        let still = base.pose(0.25).unwrap();
        assert!(at(Motion::SlideUp, 0.25).y > still.y);
        assert!(at(Motion::SlideDown, 0.25).y < still.y);
        assert!(at(Motion::SlideLeft, 0.25).x > still.x);
        assert!(at(Motion::SlideRight, 0.25).x < still.x);
        assert!(at(Motion::Zoom, 0.25).size < still.size * 0.8);
        assert!(at(Motion::Spin, 0.25).rotation.abs() > 90.0);
        // in place once the transition is over
        for m in Motion::ALL {
            assert_eq!(at(m, 2.0), base.pose(2.0).unwrap(), "{m:?}");
        }
        let spin = Layer { repeat: Motion::Spin, ..base.clone() };
        assert!((spin.pose(1.0).unwrap().rotation - 90.0).abs() < 1e-3);
        assert!(spin.pose(3.0).unwrap().rotation > spin.pose(2.0).unwrap().rotation);
    }

    #[test]
    fn custom_ease_undershoot_never_flips_scale() {
        let ease = Ease::Custom(0.3, -0.6, 0.7, 1.0);
        for enter in [Motion::Zoom, Motion::Spin, Motion::Pop] {
            let l = Layer { start_s: 0.0, end_s: 4.0, transition_s: 1.0, ease, enter, ..Layer::default() };
            for i in 0..20 {
                assert!(l.pose(f64::from(i) * 0.05).unwrap().size >= 0.0, "{enter:?}");
            }
        }
    }

    #[test]
    fn keys_before_the_layer_start_use_the_first_moment() {
        let mut l = Layer { start_s: 10.0, end_s: 20.0, ..Layer::default() };
        assert!(l.toggle_key(LayerParam::X, -2.0));
        assert_eq!(l.key_mark(LayerParam::X, -2.0), (true, true));
        assert!(!l.toggle_key(LayerParam::X, -2.0));
        assert!(l.keys.is_empty());
    }

    #[test]
    fn left_trim_keeps_keys_in_video_time() {
        let mut l = Layer { start_s: 10.0, end_s: 20.0, ..Layer::default() };
        l.set_key(LayerParam::X, 0.0, 0.0);
        l.set_key(LayerParam::X, 2.0, 1.0);
        let before = |l: &Layer, video_s: f64| l.value_at(LayerParam::X, l.local(video_s));
        let at_11 = before(&l, 11.0);
        l.set_start(11.0);
        // the key at video 10 s is cut off and replaced by one at the new start with the same value
        let keys = &l.track(LayerParam::X).unwrap().keys;
        assert_eq!(keys.len(), 2);
        assert_eq!((keys[0].t, keys[1].t), (0.0, 1.0));
        assert!((before(&l, 11.0) - at_11).abs() < 1e-5);
        assert_eq!(before(&l, 12.0), 1.0);
        // extending the start back moves the keys later in layer time, not in video time
        l.set_start(9.0);
        assert_eq!(before(&l, 12.0), 1.0);
        assert!((before(&l, 11.0) - at_11).abs() < 1e-5);
    }

    #[test]
    fn old_motion_names_and_layers_load() {
        let m: Motion = serde_json::from_str("\"Slide\"").unwrap();
        assert_eq!(m, Motion::SlideUp);
        assert_eq!(serde_json::to_string(&Motion::SlideUp).unwrap(), "\"SlideUp\"");
        let l: Layer = serde_json::from_str(r#"{"content":"Rectangle","x":0.3,"enter":"Slide"}"#).unwrap();
        assert_eq!((l.rotation, l.keys.len(), l.enter, l.x), (0.0, 0, Motion::SlideUp, 0.3));
        // no keys: the field is not written
        assert!(!serde_json::to_string(&l).unwrap().contains("\"keys\""));
    }

    #[test]
    fn sanitize_clamps_layer_fields() {
        let key = |t: f64, v: f32| Key { t, v, ease: Ease::Custom(3.0, 0.0, 0.5, 9.0) };
        let mut l = Layer {
            rotation: 900.0,
            ease: Ease::Custom(-1.0, 0.0, 0.5, 1.0),
            keys: vec![
                LayerTrack { param: LayerParam::Size, keys: vec![key(2.0, 5.0), key(f64::NAN, 0.5), key(-1.0, f32::NAN)] },
                LayerTrack { param: LayerParam::Size, keys: vec![key(1.0, 0.5)] },
                LayerTrack { param: LayerParam::X, keys: vec![] },
            ],
            ..Layer::default()
        };
        assert!(!l.valid(0));
        l.sanitize();
        assert!(l.valid(0), "{l:?}");
        assert_eq!(l.rotation, 360.0);
        assert_eq!(l.keys.len(), 1);
        let keys = &l.keys[0].keys;
        assert_eq!(keys.iter().map(|k| (k.t, k.v)).collect::<Vec<_>>(), vec![(0.0, Layer::SIZE_RANGE.0), (2.0, 1.0)]);
        assert!(keys.iter().all(|k| k.ease.is_valid()));
    }
}
