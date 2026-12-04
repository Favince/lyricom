# lyricom-cli

Everything the app can render, from the command line. Run `lyricom-cli <command> --help` for details.

| Command | What it does |
|---|---|
| `new <out.lyricom> [--lyrics file] [--song file] [--title T] [--artist A] [--preset NAME] [--force]` | Creates a project. Without `--lyrics` it uses an original sample text. Presets: `clean`, `cinematic`, `retro-crt`, `dreamy`, `noir`. |
| `render <project> --out <path> [--format F] [--no-audio] [--force] [--json]` | Renders the video. Formats: `mp4`, `mkv`, `webm`, `gif`, `png` (PNG sequence into a folder), `prores` (ProRes 4444 `.mov` with alpha). By default the format comes from the `--out` extension. |
| `cover <project> --out <dir> [--size 9x16\|1x1\|4x5\|all] [--force]` | Saves cover PNGs, and the caption as a `.txt` when the project has one. |
| `frame <project> --t <ms> --out frame.png [--scale 0.5] [--force]` | Renders one frame at a timeline time inside the video (`info` shows the start and end). |
| `info <project> [--json]` | Duration, lines, timing, song, photos, keyframes and line overrides. |
| `convert <lyrics.txt\|->` | Prints the code version of plain or LRC lyrics. `-` reads stdin. |
| `mcp` | Runs the MCP server on stdin/stdout. See [mcp.md](mcp.md). |

## Safety rules

- **No silent overwrites.** `render`, `cover` and `frame` refuse to replace an existing file (and `render --format png` refuses a non-empty folder) unless you pass `--force`. `new` refuses an existing project unless `--force`.
- **Crash-safe output.** Videos are encoded to `<name>.partial.<ext>` next to the output and renamed only when ffmpeg succeeds; a failed or cancelled render deletes only that partial file. Projects are saved through a `.tmp` file and a rename.
- **Validated projects.** A project file must be a JSON object with a `version` field. Out-of-range numbers are clamped on load (see [project-format.md](project-format.md)). Videos longer than 30 minutes are refused.
- **Local media only.** The song and photos must be absolute paths on this PC. Network shares (`\\server\...`), URLs and relative paths are rejected before anything is opened, and ffmpeg only reads local files.

Progress goes to stderr. The result (an output path, or JSON with `--json`) goes to stdout, so it is easy to script.

## Example

```powershell
lyricom-cli new december.lyricom --lyrics december.lrc --song "Artist - Title.mp3" --preset cinematic
lyricom-cli render december.lyricom --out december.mp4
lyricom-cli render december.lyricom --out december.mov --format prores --no-audio
lyricom-cli cover december.lyricom --out covers --size all
```

ffmpeg must be installed for song analysis and for every format except `png`.
