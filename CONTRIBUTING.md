# Contributing to Lyricom

Thanks for helping. Lyricom is written in Rust, and new code should be Rust too.

## Setup

- Install [Rust](https://rustup.rs) (stable) and ffmpeg (`winget install Gyan.FFmpeg` on Windows).
- `cargo run --release --bin lyricom` starts the app. `cargo run --release --bin lyricom-cli -- --help` shows the CLI.

## Layout

| Path | What it holds |
|---|---|
| `src/project.rs` | The `.lyricom` project model: effects, presets, keyframes, per-line settings |
| `src/render.rs` | The renderer: 3D camera, editor look, effects, cards, photos |
| `src/timeline.rs` | When every character appears, autocomplete and error timing |
| `src/convert.rs` | Lyrics → code, LRC parsing |
| `src/audio.rs` | WAV decoding, waveform peaks, beat (onset) detection |
| `src/export.rs` | Rendering to files through ffmpeg, all formats |
| `src/cover.rs` | Cover images and intro/outro cards |
| `src/mcp.rs` | The MCP server behind `lyricom-cli mcp` |
| `ui/` | `lyricom-ui`: editor state, logic and panels shared by desktop and Android, behind a `Platform` trait |
| `ui/src/desktop/` | The desktop shell (egui_dock layout, menu bar, rfd dialogs); `ui/src/main.rs` is `lyricom.exe` |
| `src/bin/lyricom-cli.rs` | The command line tool |
| `tools/icongen/` | Regenerates `assets/icon/` |

## Before you open a pull request

Run the same checks as CI:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --release
```

Visual changes: the ignored snapshot tests write PNGs to your temp folder so you can look at them.

```powershell
cargo test --release snapshot_frames -- --ignored
cargo test --release effects_snapshots -- --ignored
```

Keep preview and export identical: every effect must depend only on the timeline time, never on wall-clock time or randomness.

## Rules

- Never commit song lyrics or audio you don't own. Tests and samples use original text.
- Don't add fonts unless their license allows redistribution.
- Keep the `.lyricom` format backward compatible: new fields need `#[serde(default)]`.
