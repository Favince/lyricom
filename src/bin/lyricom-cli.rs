//! Command-line front end: render, covers, convert, new, info, frame, and the MCP server.

use lyricom::cover::Size;
use lyricom::export::{self, Job};
use lyricom::mcp;
use lyricom::project::{Preset, Project};
use lyricom::render::Font;
use serde_json::json;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const USAGE: &str = "lyricom-cli - Lyricom from the command line

usage:
  lyricom-cli render  <project.lyricom> --out <path> [--format mp4|mkv|webm|gif|png|prores] [--no-audio] [--force] [--json]
  lyricom-cli cover   <project.lyricom> --out <dir> [--size 9x16|1x1|4x5|all] [--force]
  lyricom-cli convert <lyrics.txt|->
  lyricom-cli new     <out.lyricom> [--lyrics file] [--song file] [--title T] [--artist A] [--preset NAME] [--force]
  lyricom-cli info    <project.lyricom> [--json]
  lyricom-cli frame   <project.lyricom> --t <ms> --out frame.png [--scale 0.5] [--force]
  lyricom-cli mcp

Run `lyricom-cli <command> --help` for details.";

const HELP_RENDER: &str = "lyricom-cli render <project.lyricom> --out <path> [options]

Renders the whole video. Progress goes to stderr, the output path to stdout.
  -o, --out <path>     output file (a folder for --format png)
  --format <name>      mp4, mkv, webm, gif, png (PNG sequence) or prores (ProRes 4444 .mov with alpha).
                       Default: from the --out extension, else the project's export format.
  --no-audio           leave the song out
  --force              replace an existing file, or write frames into a non-empty folder
  --json               print the result as JSON
Videos longer than 30 minutes are refused.";

const HELP_COVER: &str = "lyricom-cli cover <project.lyricom> --out <dir> [--size 9x16|1x1|4x5|all] [--force]

Saves cover PNGs (and the caption, if the project has one) into <dir>.
  --size               one size, a comma list (9x16,1x1) or all. Default: the sizes ticked in the project.
  --force              replace existing cover files
  --json               print the saved files as JSON";

const HELP_CONVERT: &str = "lyricom-cli convert <lyrics.txt|->

Prints the code version of plain or LRC-stamped lyrics. Use - to read stdin.";

const HELP_NEW: &str = "lyricom-cli new <out.lyricom> [options]

Creates a project. Without --lyrics it uses an original sample text.
  --lyrics <file>      plain or LRC-stamped lyrics
  --song <file>        song audio/video; \"Artist - Title\" file names fill in the names
  --title <T>  --artist <A>
  --preset <name>      clean, cinematic, retro-crt, dreamy, noir, vhs-tape, dream-glass or hype-pulse
  --force              replace an existing file";

const HELP_INFO: &str = "lyricom-cli info <project.lyricom> [--json]

Shows duration, lines, timing, song, photos, keyframes and line overrides.";

const HELP_FRAME: &str = "lyricom-cli frame <project.lyricom> --t <ms> --out frame.png [--scale 0.5] [--force]

Renders one frame at timeline time <ms> (camera settled, keyframes and fade applied).
<ms> must lie inside the video (see start/end from `info`).
  --scale <s>          1 = 1080x1920 (default)
  --force              replace an existing file";

const HELP_MCP: &str = "lyricom-cli mcp

Runs the Model Context Protocol server on stdin/stdout (newline-delimited JSON-RPC).
Tools: lyrics_to_code, create_project, get_project, update_project, render_video, render_cover, render_frame.";

/// Flags that take no value.
const SWITCHES: [&str; 4] = ["--json", "--no-audio", "--force", "--help"];

struct Args {
    pos: Vec<String>,
    flags: HashMap<String, String>,
}

impl Args {
    fn parse(raw: &[String]) -> Result<Args, String> {
        let mut pos = Vec::new();
        let mut flags = HashMap::new();
        let mut it = raw.iter();
        while let Some(a) = it.next() {
            let name = match a.as_str() {
                "-o" => "--out",
                "-h" => "--help",
                s => s,
            };
            if !name.starts_with("--") {
                pos.push(a.clone());
            } else if let Some((k, v)) = name.split_once('=') {
                flags.insert(k.to_string(), v.to_string());
            } else if SWITCHES.contains(&name) {
                flags.insert(name.to_string(), String::new());
            } else {
                let v = it.next().ok_or_else(|| format!("{name} needs a value"))?;
                flags.insert(name.to_string(), v.clone());
            }
        }
        Ok(Args { pos, flags })
    }

    fn has(&self, k: &str) -> bool {
        self.flags.contains_key(k)
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str)
    }

    fn need(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or_else(|| format!("missing {k}"))
    }

    fn project_path(&self) -> Result<PathBuf, String> {
        self.pos.first().map(PathBuf::from).ok_or_else(|| "missing <project.lyricom>".into())
    }

    /// Only these flags are allowed.
    fn only(&self, allowed: &[&str]) -> Result<(), String> {
        match self.flags.keys().find(|k| !allowed.contains(&k.as_str()) && k.as_str() != "--help") {
            Some(k) => Err(format!("unknown option {k}")),
            None => Ok(()),
        }
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&raw) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn run(raw: &[String]) -> Result<(), String> {
    let Some(cmd) = raw.first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let args = Args::parse(&raw[1..])?;
    let help = match cmd.as_str() {
        "render" => HELP_RENDER,
        "cover" => HELP_COVER,
        "convert" => HELP_CONVERT,
        "new" => HELP_NEW,
        "info" => HELP_INFO,
        "frame" => HELP_FRAME,
        "mcp" => HELP_MCP,
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        other => return Err(format!("unknown command '{other}'\n\n{USAGE}")),
    };
    if args.has("--help") {
        println!("{help}");
        return Ok(());
    }
    match cmd.as_str() {
        "render" => render(&args),
        "cover" => cover(&args),
        "convert" => convert(&args),
        "new" => new(&args),
        "info" => info(&args),
        "frame" => frame(&args),
        _ => mcp::run_stdio().map_err(|e| e.to_string()),
    }
}

fn load(args: &Args) -> Result<Project, String> {
    Project::load(&args.project_path()?)
}

/// Photos, warning about any that fail to load.
fn media(p: &Project) -> Arc<lyricom::render::Media> {
    let (m, errs) = p.media();
    for e in errs {
        eprintln!("warning: photo skipped: {e}");
    }
    Arc::new(m)
}

fn beats(ffmpeg: Option<&Path>, p: &Project) -> Vec<f64> {
    export::project_beats(ffmpeg, p, &p.timeline()).unwrap_or_else(|e| {
        eprintln!("warning: beat detection failed, rendering without beats: {e}");
        Vec::new()
    })
}

fn render(args: &Args) -> Result<(), String> {
    args.only(&["--out", "--format", "--no-audio", "--force", "--json"])?;
    let mut p = load(args)?;
    let (out, fmt) = export::resolve_output(Path::new(args.need("--out")?), args.get("--format"), p.export.format)?;
    p.export.format = fmt;
    if args.has("--no-audio") {
        p.export.with_audio = false;
    }
    export::check_out(&out, fmt, args.has("--force"))?;
    let ffmpeg = export::find_ffmpeg();
    let ff = match (&ffmpeg, fmt.is_sequence()) {
        (Some(f), _) => f.clone(),
        (None, true) => PathBuf::from("ffmpeg"),
        (None, false) => return Err("ffmpeg not found. Install it with: winget install Gyan.FFmpeg".into()),
    };
    let font = Font::load()?;
    let media = media(&p);
    let beats = beats(ffmpeg.as_deref(), &p);
    eprintln!("rendering {} -> {}", fmt.label(), out.display());
    let prog = export::start(Job { ffmpeg: ff, out, project: p, font, media, beats });
    let mut last = Instant::now();
    loop {
        if let Some(r) = prog.result.lock().unwrap().take() {
            let path = r?;
            let secs = prog.started.elapsed().as_secs_f64();
            let frames = prog.done.load(Ordering::Relaxed);
            if args.has("--json") {
                println!("{}", json!({"out": path, "format": fmt, "frames": frames, "seconds": (secs * 10.0).round() / 10.0}));
            } else {
                eprintln!("done: {frames} frames in {secs:.1}s");
                println!("{}", path.display());
            }
            return Ok(());
        }
        if last.elapsed() >= Duration::from_millis(500) {
            last = Instant::now();
            let (done, total) = (prog.done.load(Ordering::Relaxed), prog.total.load(Ordering::Relaxed).max(1));
            let fps = done as f64 / prog.started.elapsed().as_secs_f64().max(0.001);
            eprintln!("frame {done}/{total} ({:.0}%) {fps:.1} fps", done as f64 * 100.0 / total as f64);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn cover(args: &Args) -> Result<(), String> {
    args.only(&["--out", "--size", "--force", "--json"])?;
    let p = load(args)?;
    let dir = PathBuf::from(args.need("--out")?);
    let sizes: Vec<Size> = match args.get("--size") {
        None => Size::ALL.into_iter().zip(p.cover.sizes).filter(|(_, on)| *on).map(|(s, _)| s).collect(),
        Some("all") => Size::ALL.to_vec(),
        Some(list) => list
            .split(',')
            .map(|s| mcp::parse_size(s).ok_or_else(|| format!("unknown size '{s}'; use 9x16, 1x1, 4x5 or all")))
            .collect::<Result<_, _>>()?,
    };
    for f in export::cover_paths(&p, &dir, &sizes) {
        export::check_new_file(&f, args.has("--force"))?;
    }
    let saved = export::save_covers(&p, &Font::load()?, &dir, &sizes)?;
    if args.has("--json") {
        println!("{}", json!({"files": saved}));
    } else {
        for f in saved {
            println!("{}", f.display());
        }
    }
    Ok(())
}

/// Reads a text file (or stdin for "-"), dropping the BOM Windows editors like to add.
fn read_text(path: &str) -> Result<String, String> {
    let mut s = String::new();
    if path == "-" {
        std::io::stdin().read_to_string(&mut s).map_err(|e| format!("could not read stdin: {e}"))?;
    } else {
        s = std::fs::read_to_string(path).map_err(|e| format!("could not read {path}: {e}"))?;
    }
    Ok(s.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(s))
}

fn convert(args: &Args) -> Result<(), String> {
    args.only(&[])?;
    let src = args.pos.first().ok_or("missing <lyrics.txt|->")?;
    println!("{}", lyricom::convert::lyrics_to_code(&read_text(src)?));
    Ok(())
}

fn new(args: &Args) -> Result<(), String> {
    args.only(&["--lyrics", "--song", "--title", "--artist", "--preset", "--force"])?;
    let out = args.project_path()?;
    if out.exists() && !args.has("--force") {
        return Err(format!("{} already exists; pass --force to replace it", out.display()));
    }
    let lyrics = args.get("--lyrics").map(read_text).transpose()?;
    let preset = match args.get("--preset") {
        Some(s) => Some(Preset::parse(s).ok_or_else(|| {
            format!("unknown preset '{s}'; use clean, cinematic, retro-crt, dreamy, noir, vhs-tape, dream-glass or hype-pulse")
        })?),
        None => None,
    };
    let song = args.get("--song").map(PathBuf::from);
    if let Some(s) = song.as_ref().filter(|s| !s.exists()) {
        eprintln!("warning: song {} does not exist", s.display());
    }
    let p = Project::create(lyrics.as_deref(), song, args.get("--title").map(Into::into), args.get("--artist").map(Into::into), preset);
    if args.has("--force") {
        p.save(&out)?;
    } else {
        p.save_new(&out).map_err(|e| format!("{e}; pass --force to replace it"))?;
    }
    println!("{}", out.display());
    Ok(())
}

fn info(args: &Args) -> Result<(), String> {
    args.only(&["--json"])?;
    let p = load(args)?;
    let v = mcp::project_info(&p);
    if args.has("--json") {
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
        return Ok(());
    }
    let song = p.song.as_ref().map_or_else(|| "(none)".into(), |s| s.display().to_string());
    println!("title:          {}", p.look.title);
    println!("artist:         {}", p.look.artist);
    println!("duration:       {:.2} s ({} -> {} ms)", v["duration_s"].as_f64().unwrap_or(0.0), v["start_ms"], v["end_ms"]);
    println!("lines:          {}", v["lines"]);
    println!("timed:          {}", v["timed"]);
    println!("song:           {song} (starts at {:.2} s)", p.offset_s);
    println!("photos:         {}", p.photos.len());
    println!("keyframes:      {} on {} tracks", v["keys"], v["key_tracks"]);
    println!("line overrides: {}", p.lines.len());
    println!("export:         {}{}", p.export.format.label(), if p.export.with_audio { "" } else { ", no audio" });
    Ok(())
}

fn frame(args: &Args) -> Result<(), String> {
    args.only(&["--t", "--out", "--scale", "--force"])?;
    let p = load(args)?;
    let t: f64 = args.need("--t")?.parse().map_err(|_| "--t must be a number of ms")?;
    export::check_frame_time(&p, t)?;
    let scale: f32 = args.get("--scale").map_or(Ok(1.0), str::parse).map_err(|_| "--scale must be a number")?;
    if !(0.05..=2.0).contains(&scale) {
        return Err("--scale must be between 0.05 and 2".into());
    }
    let out = PathBuf::from(args.need("--out")?);
    export::check_new_file(&out, args.has("--force"))?;
    let media = media(&p);
    let beats = beats(export::find_ffmpeg().as_deref(), &p);
    let pix = export::render_frame(&p, &Font::load()?, &media, &beats, t, scale, false);
    pix.save_png(&out).map_err(|e| format!("could not save {}: {e}", out.display()))?;
    println!("{}", out.display());
    Ok(())
}
