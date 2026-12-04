<p align="center">
  <img src="assets/icon/lyricom-128.png" width="96" height="96" alt="Lyricom icon: cyan curly braces around a red cursor">
</p>

<h1 align="center">Lyricom</h1>

<p align="center">
  <b>Turn song lyrics into cinematic short videos.</b><br>
  A desktop studio written in pure Rust: type your lyrics out as code, animate the camera in 3D,
  sync to the beat, add your photos, and export a vertical video ready for TikTok, Reels and Shorts.
</p>

<p align="center">
  <img src="docs/images/lyricom-hero.png" alt="Lyricom's main window: Project and Effects panels on the left, the 9:16 Viewer in the middle, Properties and Render Queue on the right, and a Timeline with audio waveform, beat markers, lyric lines, intro and outro cards and keyframe tracks" width="100%">
</p>

> Lyricom is young. The first style is **code** (lyrics typed in an editor). More styles are on the [roadmap](ROADMAP.md).

## What it does

- **Lyrics → code.** Plain lyrics become block-style code: `if (hope) { you.find("a quiet place to land"); }`.
- **Sync to the song.** Import `.lrc`, look up timed lyrics by title or a Spotify or YouTube link, estimate timing from beats, or tap along with Space.
- **Media timing.** Move and trim audio on the timeline. Move photo clips or resize their edges to set when they appear.
- **3D camera.** Push-in, follow, tilt and a perspective swing, all adjustable and keyframeable.
- **Editor look.** Tabs, minimap, status bar, autocomplete popup, red error squiggles with hover cards.
- **Effects and presets.** Glow, bloom, film grain, chromatic aberration, scanlines, vignette, light leaks,
  color grade (contrast, saturation, warmth) and glitch. One-click presets: Clean, Cinematic, Retro CRT, Dreamy, Noir.
- **Keyframes.** Animate any effect or camera value over time with Linear, Ease or Hold, and edit the keys on the timeline.
- **Per-line control.** Give a single lyric line a hit (shake, flash, zoom punch, glitch), its own color,
  a slower or faster typing time, or a camera move (close-up, wide, tilt, orbit).
- **Beat sync.** Beats are detected from the song, shown on the timeline, and can pulse the camera and glow.
- **Memory photos.** Your pictures drift behind the code as polaroids, one at a time.
- **Start and finish.** Fades for video and sound, intro and outro title cards.
- **Covers.** 9:16, 1:1 and 4:5 cover images, with an optional AI writer for the title, hook and caption.
- **Render queue.** MP4, MKV, WebM, GIF, PNG sequence, and ProRes 4444 with alpha for compositing elsewhere.
- **Projects you can read.** Everything is saved as a readable JSON `.lyricom` file, with undo and redo.
- **Scriptable.** `lyricom-cli` renders from the command line, and `lyricom-cli mcp` lets AI agents build videos.

## Install (Windows)

1. Install ffmpeg. Lyricom uses it to read songs and encode videos:

   ```powershell
   winget install Gyan.FFmpeg
   ```

2. Download `lyricom-windows.zip` from the Releases page, unzip it and run `lyricom.exe`.

## Build from source

You need [Rust](https://rustup.rs) (stable).

```powershell
cargo build --release
```

This builds `target\release\lyricom.exe` (the app) and `target\release\lyricom-cli.exe`.
You can open a project directly: `lyricom.exe my-video.lyricom`.

## How to use

1. Import audio or video in **Song & Media**. Paste lyrics or open a `.txt` or `.lrc` file in **Lyrics**. Use **Lyrics → code** for the code style.
2. In **Automatic**, enter a title or paste a Spotify or YouTube link and click **Find synced lyrics**. Select the matching recording. For an excerpt, set **Excerpt starts at** to where the local file begins in that recording. **Estimate timing** places untimed lines using detected beats. In **Manual**, use **Tap sync** and press Space as each line starts.
3. Drag a clip to move it. Drag the edges of audio and photo clips to trim them. Select a clip for precise timing controls in the **Inspector**. **Snap to beats** helps when dragging lyrics.
4. Set per-line effects in the **Inspector** and overall settings in **Effects & Presets**. Click a diamond beside a property to keyframe it at the playhead.
5. Open **Export video** to choose a format and queue the render. Save cover images from the **Cover** panel.

Shortcuts: Space play/pause, ←/→ jump 2 s (Shift: 0.1 s), Ctrl+Z/Ctrl+Y undo/redo, Ctrl+S save,
Ctrl+O open, Ctrl+N new, Ctrl+M add to render queue. **Help ▸ Keyboard shortcuts** lists them all.

Line markers you can type in the code: `!` echo trail, `+` continues the lyric above, `~` 400 ms pause.

## Command line and agents

```powershell
lyricom-cli new song.lyricom --lyrics lyrics.lrc --song "Artist - Title.mp3" --preset cinematic
lyricom-cli render song.lyricom --out video.mp4
lyricom-cli cover song.lyricom --out covers --size all
```

See [docs/cli.md](docs/cli.md), [docs/mcp.md](docs/mcp.md) and [docs/project-format.md](docs/project-format.md).

## Fonts

Lyricom draws text with a monospace font already on your computer (Cascadia Mono or Consolas on Windows,
Menlo on macOS, DejaVu Sans Mono on Linux). To use another one, put a `.ttf` or `.otf` file in a `fonts`
folder next to `lyricom.exe`.

## Privacy

- Songs, lyrics, photos and projects stay on your computer.
- **Find synced lyrics** sends the track title and artist to LRCLIB when clicked. If you paste a link, the app requests metadata from Spotify or YouTube first. Track lengths are compared locally, and playback and export use the imported local media file.
- The optional AI writer sends only the code text, title and artist, and only when you press **Write with AI**,
  to the OpenAI-compatible server you set (for example a local [9Router](https://github.com/decolua/9Router)).
- AI settings, including the API key, are stored in plain text in `%APPDATA%\Lyricom\ai.json`.

## Songs and copyright

Lyricom ships no lyrics or music. You are responsible for having the rights to the songs, lyrics and photos
you use. Platforms may mute or block videos with copyrighted audio. Untick **Include the song** in the
Render Queue to add the official sound inside the app you post to instead.

"VS Code", "TikTok" and other names belong to their owners. Lyricom is not affiliated with them.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Ideas and bug reports are welcome.

## License

[MIT](LICENSE)
