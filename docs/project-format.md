# The `.lyricom` project format

A project is one readable JSON file. It must be a JSON object with a `version` number; every other field is optional
when loading: missing fields take their defaults, so older files keep working. Paths are absolute.

| Field | Type | Meaning |
|---|---|---|
| `version` | number | Format version, currently `1` |
| `style` | string | Video style, currently `"code"` |
| `song` | path or null | Song audio or video file |
| `offset_s` | number | Lyric timestamp at the start of the video and default audio in point (seconds) |
| `song_clip` | object or null | Explicit audio placement as `start_s` seconds from the start of the video and `in_s` / `out_s` in source seconds. If omitted, audio starts at `offset_s`. |
| `src` | string | The code text. Lines may start with an LRC stamp `[mm:ss.xx]` and the markers `!` (echo), `+` (continues the line above) and `~` (400 ms pause) |
| `speed` | number | Typing speed in ms per character |
| `pause` | number | Pause after each line (ms) when the lyrics have no times |
| `cam` | object | `motion` 0..1, `depth` (3D) 0..1, `framed` |
| `look` | object | `watermark`, `file_name`, `title`, `artist`, `frame`, `suggest`, `errors`, `fade`, `intro`, `outro`, `photo_strength`, `transition` (`{"kind": "None"|"Fade"|"Slide"|"Zoom"|"Blur", "secs": 0.1..1.5}`, how earlier lines make way for each new line) |
| `fx` | object | `glow`, `bloom`, `grain`, `chroma`, `scanlines`, `vignette`, `light_leak`, `contrast`, `saturation`, `warmth`, `glitch`, `beat_pulse` |
| `keys` | array | Keyframe tracks, see below |
| `lines` | object | Per-line settings keyed by code line index (0-based, as a string) |
| `photos` | array of paths | Memory photos, in order |
| `photo_clips` | object | Optional visibility intervals, keyed by 0-based photo index. `start_s` and `end_s` are seconds from the start of the video. Photos without intervals use automatic timing. |
| `photo_gray` | bool | Show photos in black and white |
| `layers` | array | Visual layers in back-to-front order. Times are seconds from the start of the video. |
| `cover` | object | `hook`, `line` (0 = auto), `sizes` (`[9:16, 1:1, 4:5]` as bools), `caption` |
| `export` | object | `format` (`Mp4`, `Mkv`, `WebM`, `Gif`, `PngSeq`, `ProRes`, `Wav`, `Mp3`, `M4a`, `Frame`), `with_audio`, `gif_fps` (10-30, default 30), `audio_full_song` (audio-only exports: the whole trimmed song instead of the video's length) |
| `audio` | object | `volume` (0-200 %, default 100), `fade_in_s` / `fade_out_s` (0-30 s; missing = 0.8 / 1.2 s when the look's fade is on), `eq_low_db` / `eq_mid_db` / `eq_high_db` (-12..12 dB at 100 Hz / 1 kHz / 8 kHz), `normalize`, `beats_manual` and `beats_hidden` (song seconds of hand-added beats and of detected beats removed by hand) |

## Limits

Loading clamps out-of-range numbers into these ranges (NaN takes the default); `update_project` in the MCP server
rejects them instead.

| Value | Allowed |
|---|---|
| `speed` | 5 .. 5000 ms per character |
| `pause` | 0 .. 60000 ms |
| `offset_s` | 0 .. 86400 s |
| Clip times | 0 .. 86400 s. Audio `out_s` must exceed `in_s`, and a photo `end_s` must exceed `start_s`. |
| `cam.*`, `look.photo_strength`, `fx.*` and keyframe `v` | The param range: `Glow` 0..1.5, `Contrast` 0.5..1.5, `Saturation` 0..2, `Warmth` -1..1, the rest 0..1 |
| keyframe `t` | finite and >= 0; keys are sorted by time on load |
| `lines` keys | below 100000; `lines.*.speed` 0.1 .. 10; `look.transition.secs` and `lines.*.transition.secs` 0.1 .. 1.5 |
| `cover.line` | at most 100000 |
| `photos` | at most 200 |
| LRC stamps in `src` | up to 24 h; later stamps are ignored |
| `song`, `photos` | absolute local paths only (no `\\server\share`, no URLs, no relative paths) |

Rendered videos are limited to 30 minutes.

## Keyframes

```json
"keys": [
  { "param": "Depth", "keys": [ { "t": 30500, "v": 0.2, "ease": "Ease" }, { "t": 36000, "v": 0.9, "ease": "Linear" } ] }
]
```

- `t` is timeline time in ms. With synced lyrics this is song time; without, it starts at 0.
- `ease` is how the value moves from this key to the next. Values are `Linear`, `Ease`, `Hold`, `EaseIn`, `EaseOut`, `Bezier`, `Bounce` and `Elastic`, or `{"Custom": [x1, y1, x2, y2]}`, a CSS-style cubic-bezier with x in 0..1 and y in -1..2 (out-of-range handles are clamped on load).
- Params: `Depth`, `Motion`, `Glow`, `Bloom`, `Grain`, `Chroma`, `Scanlines`, `Vignette`, `LightLeak`,
  `Contrast`, `Saturation`, `Warmth`, `Glitch`, `PhotoStrength`, `BeatPulse`.

## Visual layers

Each layer has `content`, `start_s`, `end_s`, `visible`, normalized `x`, `y`, `size` and `opacity`, and an RGB `color`. Content is `{"Text":"…"}`, `{"Photo":0}` (an index into `photos`), `"Rectangle"`, `"Ellipse"`, `"Star"` or `"Heart"`. The `enter`, `exit` and `repeat` motions accept `None`, `Fade`, `SlideUp` (older files say `Slide`), `SlideDown`, `SlideLeft`, `SlideRight`, `Pop`, `Zoom` or `Spin` (as a loop, a slow continuous turn). In and out use `transition_s` and `ease` from the keyframe easing options above. `rotation` is in degrees (-360..360). Optional `keys` animate a layer: `[{"param": "X"|"Y"|"Size"|"Opacity"|"Rotation", "keys": [{"t": 0.5, "v": 0.3, "ease": "Linear"}]}]`, with `t` in seconds from the layer's `start_s`; motions are added on top of the keyed values.

## Per-line settings

```json
"lines": { "1": { "hit": "Flash", "color": [255, 200, 120], "speed": 1.5, "camera": "CloseUp", "transition": { "kind": "Zoom", "secs": 0.6 } } }
```

- `hit`: `None`, `Shake`, `Flash`, `ZoomPunch`, `Glitch` (plays when the line starts).
- `color`: RGB for the whole line, or `null`.
- `speed`: typing time multiplier (2 = twice as slow).
- `camera`: `Auto`, `CloseUp`, `Wide`, `TiltLeft`, `TiltRight`, `Orbit`.
