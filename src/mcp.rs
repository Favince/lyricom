//! Minimal MCP server: newline-delimited JSON-RPC 2.0 over stdin/stdout. Logs go to stderr only.

use crate::convert;
use crate::cover::Size;
use crate::export::{self, Job};
use crate::project::{self, Preset, Project};
use crate::render::Font;
use serde_json::{Map, Value, json};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Serves requests from stdin until it closes.
pub fn run_stdio() -> io::Result<()> {
    eprintln!("lyricom mcp {} ready on stdio", env!("CARGO_PKG_VERSION"));
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(e) => {
                eprintln!("lyricom mcp: bad JSON: {e}");
                Some(error(Value::Null, -32700, "Parse error"))
            }
        };
        if let Some(r) = reply {
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn reply(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Handles one JSON-RPC message. Returns the response, or None for notifications and client responses.
pub fn handle(msg: &Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else { return Some(error(Value::Null, -32600, "Invalid Request")) };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // a response to something we never send, or garbage with an id
        return id.map(|id| error(id, -32600, "Invalid Request"));
    };
    // notifications (no id) never get a reply
    let id = id?;
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS.iter().find(|&&v| v == asked).copied().unwrap_or(VERSIONS[0]);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "lyricom", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Lyricom turns song lyrics into typing-code lyric videos. Create or edit a .lyricom project, then render video, covers or single frames."
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({"tools": tools()})),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else { return Some(error(id, -32602, "Missing tool name")) };
            let empty = Value::Object(Map::new());
            let args = params.get("arguments").filter(|a| a.is_object()).unwrap_or(&empty);
            match call(name, args) {
                None => error(id, -32602, &format!("Unknown tool: {name}")),
                Some(Ok(text)) => reply(id, json!({"content": [{"type": "text", "text": text}]})),
                Some(Err(e)) => reply(id, json!({"content": [{"type": "text", "text": e}], "isError": true})),
            }
        }
        _ => error(id, -32601, &format!("Method not found: {method}")),
    })
}

fn tools() -> Value {
    let path = json!({"type": "string", "description": "Path to a .lyricom project file"});
    let overwrite = json!({"type": "boolean", "description": "Replace existing output (default false)"});
    json!([
        {
            "name": "lyrics_to_code",
            "description": "Convert plain lyrics (optionally LRC-stamped [mm:ss.xx]) into Lyricom's code-style text.",
            "inputSchema": {"type": "object", "properties": {"lyrics": {"type": "string"}}, "required": ["lyrics"]}
        },
        {
            "name": "create_project",
            "description": "Create a new .lyricom project file. Without lyrics it uses an original sample text.",
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "lyrics": {"type": "string", "description": "Plain or LRC-stamped lyrics"},
                "song": {"type": "string", "description": "Path to the song audio/video file"},
                "title": {"type": "string"},
                "artist": {"type": "string"},
                "preset": {"type": "string", "enum": ["clean", "cinematic", "retro-crt", "dreamy", "noir", "vhs-tape", "dream-glass", "hype-pulse"]},
                "overwrite": {"type": "boolean", "description": "Replace an existing file (default false)"}
            }, "required": ["path"]}
        },
        {
            "name": "get_project",
            "description": "Read a project: a summary plus the full project JSON.",
            "inputSchema": {"type": "object", "properties": {"path": path}, "required": ["path"]}
        },
        {
            "name": "update_project",
            "description": "Apply a JSON merge patch (RFC 7396) to the project JSON, validate and save. Null removes a field (back to its default). Only .lyricom files are accepted; out-of-range values are rejected.",
            "inputSchema": {"type": "object", "properties": {"path": path, "patch": {"type": "object"}}, "required": ["path", "patch"]}
        },
        {
            "name": "render_video",
            "description": "Render the project to a video (blocks until done, max 30 minutes of video). The format comes from 'format', else the out extension, else the project. For format png, out is a folder of frames.",
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "out": {"type": "string", "description": "Output file, or folder for png"},
                "format": {"type": "string", "enum": ["mp4", "mkv", "webm", "gif", "png", "prores"]},
                "with_audio": {"type": "boolean"},
                "overwrite": {"type": "boolean", "description": "Replace an existing file, or write frames into a non-empty folder (default false)"}
            }, "required": ["path", "out"]}
        },
        {
            "name": "render_cover",
            "description": "Save cover images (and the caption, if set) into a folder.",
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "out_dir": {"type": "string"},
                "sizes": {"type": "array", "items": {"type": "string", "enum": ["9x16", "1x1", "4x5"]}},
                "overwrite": overwrite
            }, "required": ["path", "out_dir"]}
        },
        {
            "name": "render_frame",
            "description": "Render one still frame of the video to a PNG.",
            "inputSchema": {"type": "object", "properties": {
                "path": path,
                "t_ms": {"type": "number", "description": "Timeline time in ms, inside the video (see start_ms / end_ms from get_project)"},
                "out": {"type": "string", "description": "PNG path"},
                "scale": {"type": "number", "description": "1 = 1080x1920 (default), 0.5 = half"},
                "overwrite": overwrite
            }, "required": ["path", "t_ms", "out"]}
        }
    ])
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().ok_or_else(|| format!("Missing string argument '{key}'"))
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::to_string)
}

/// Runs a tool. None for an unknown tool.
fn call(name: &str, args: &Value) -> Option<Result<String, String>> {
    Some(match name {
        "lyrics_to_code" => str_arg(args, "lyrics").map(convert::lyrics_to_code),
        "create_project" => create_project(args),
        "get_project" => get_project(args),
        "update_project" => update_project(args),
        "render_video" => render_video(args),
        "render_cover" => render_cover(args),
        "render_frame" => render_frame(args),
        _ => return None,
    })
}

/// Short machine-readable summary of a project, shared with `lyricom-cli info`.
pub fn project_info(p: &Project) -> Value {
    let tl = p.timeline();
    let (start, end) = export::video_span(p, &tl);
    json!({
        "title": p.look.title,
        "artist": p.look.artist,
        "style": p.style,
        "duration_s": ((end - start) / 1000.0 * 100.0).round() / 100.0,
        "start_ms": start,
        "end_ms": end,
        "lines": tl.lines.len(),
        "timed": tl.timed,
        "song": p.song,
        "offset_s": p.offset_s,
        "photos": p.photos,
        "key_tracks": p.keys.len(),
        "keys": p.keys.iter().map(|t| t.keys.len()).sum::<usize>(),
        "line_overrides": p.lines.len(),
        "format": p.export.format,
        "with_audio": p.export.with_audio,
    })
}

fn overwrite(args: &Value) -> bool {
    args["overwrite"].as_bool().unwrap_or(false)
}

/// Project paths the tools write must end in .lyricom, so a patch can never rewrite some other JSON file.
fn project_path(args: &Value) -> Result<PathBuf, String> {
    let path = PathBuf::from(str_arg(args, "path")?);
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case(project::EXT)) {
        return Err(format!("{} is not a .{} file", path.display(), project::EXT));
    }
    Ok(path)
}

fn create_project(args: &Value) -> Result<String, String> {
    let path = project_path(args)?;
    let overwrite = overwrite(args);
    if path.exists() && !overwrite {
        return Err(format!("{} already exists. Pass overwrite: true to replace it.", path.display()));
    }
    let preset = match args["preset"].as_str() {
        Some(s) => Some(Preset::parse(s).ok_or_else(|| format!("Unknown preset '{s}'"))?),
        None => None,
    };
    let p = Project::create(
        args["lyrics"].as_str(),
        opt_str(args, "song").map(PathBuf::from),
        opt_str(args, "title"),
        opt_str(args, "artist"),
        preset,
    );
    p.validate()?;
    if overwrite {
        p.save(&path)?;
    } else {
        p.save_new(&path).map_err(|e| format!("{e}. Pass overwrite: true to replace it."))?;
    }
    Ok(format!("Created {}\n{}", path.display(), project_info(&p)))
}

fn get_project(args: &Value) -> Result<String, String> {
    let p = Project::load(Path::new(str_arg(args, "path")?))?;
    let v = json!({"info": project_info(&p), "project": p});
    serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
}

/// RFC 7396 JSON merge patch.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(p) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let t = target.as_object_mut().unwrap();
    for (k, v) in p {
        if v.is_null() {
            t.remove(k);
        } else {
            merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
        }
    }
}

fn update_project(args: &Value) -> Result<String, String> {
    let path = project_path(args)?;
    let patch = args.get("patch").filter(|p| p.is_object()).ok_or("Argument 'patch' must be an object")?;
    let mut v = serde_json::to_value(Project::load(&path)?).map_err(|e| e.to_string())?;
    merge_patch(&mut v, patch);
    let p: Project = serde_json::from_value(v).map_err(|e| format!("The patch makes an invalid project: {e}"))?;
    p.validate().map_err(|e| format!("The patch makes an invalid project: {e}"))?;
    p.save(&path)?;
    Ok(format!("Updated {}\n{}", path.display(), project_info(&p)))
}

fn render_video(args: &Value) -> Result<String, String> {
    let mut p = Project::load(Path::new(str_arg(args, "path")?))?;
    let (out, fmt) = export::resolve_output(Path::new(str_arg(args, "out")?), args["format"].as_str(), p.export.format)?;
    p.export.format = fmt;
    if let Some(a) = args["with_audio"].as_bool() {
        p.export.with_audio = a;
    }
    export::check_out(&out, fmt, overwrite(args))?;
    let ffmpeg = export::find_ffmpeg();
    let ff = match (&ffmpeg, p.export.format.is_sequence()) {
        (Some(f), _) => f.clone(),
        (None, true) => PathBuf::from("ffmpeg"),
        (None, false) => return Err("ffmpeg not found. Install it with: winget install Gyan.FFmpeg".into()),
    };
    let font = Font::load()?;
    let (media, errs) = p.media();
    for e in errs {
        eprintln!("lyricom mcp: photo skipped: {e}");
    }
    let beats = export::project_beats(ffmpeg.as_deref(), &p, &p.timeline()).unwrap_or_else(|e| {
        eprintln!("lyricom mcp: no beats: {e}");
        Vec::new()
    });
    let prog = export::start(Job { ffmpeg: ff, out, project: p, font, media: Arc::new(media), beats });
    loop {
        if let Some(r) = prog.result.lock().unwrap().take() {
            let path = r?;
            let secs = prog.started.elapsed().as_secs_f64();
            let frames = prog.done.load(Ordering::Relaxed);
            return Ok(json!({"out": path, "seconds": (secs * 10.0).round() / 10.0, "frames": frames}).to_string());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Parses "9x16" / "1x1" / "4x5".
pub fn parse_size(s: &str) -> Option<Size> {
    Size::ALL.into_iter().find(|z| z.slug() == s.trim())
}

fn render_cover(args: &Value) -> Result<String, String> {
    let p = Project::load(Path::new(str_arg(args, "path")?))?;
    let dir = PathBuf::from(str_arg(args, "out_dir")?);
    let sizes: Vec<Size> = match args["sizes"].as_array() {
        Some(list) => list
            .iter()
            .map(|s| s.as_str().and_then(parse_size).ok_or_else(|| format!("Unknown size {s}; use 9x16, 1x1 or 4x5")))
            .collect::<Result<_, _>>()?,
        None => Size::ALL.into_iter().zip(p.cover.sizes).filter(|(_, on)| *on).map(|(s, _)| s).collect(),
    };
    for f in export::cover_paths(&p, &dir, &sizes) {
        export::check_new_file(&f, overwrite(args))?;
    }
    let saved = export::save_covers(&p, &Font::load()?, &dir, &sizes)?;
    Ok(json!({"files": saved}).to_string())
}

fn render_frame(args: &Value) -> Result<String, String> {
    let p = Project::load(Path::new(str_arg(args, "path")?))?;
    let t = args["t_ms"].as_f64().ok_or("Missing number argument 't_ms'")?;
    export::check_frame_time(&p, t)?;
    let out = PathBuf::from(str_arg(args, "out")?);
    let scale = args["scale"].as_f64().unwrap_or(1.0) as f32;
    if !(0.05..=2.0).contains(&scale) {
        return Err("scale must be between 0.05 and 2".into());
    }
    export::check_new_file(&out, overwrite(args))?;
    let (media, _) = p.media();
    let beats = export::project_beats(export::find_ffmpeg().as_deref(), &p, &p.timeline()).unwrap_or_default();
    let pix = export::render_frame(&p, &Font::load()?, &media, &beats, t, scale, false);
    pix.save_png(&out).map_err(|e| format!("Could not save {}: {e}", out.display()))?;
    Ok(json!({"out": out, "width": pix.width(), "height": pix.height()}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: i64, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    #[test]
    fn initialize_negotiates_version() {
        let r = handle(&req(
            1,
            "initialize",
            json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        ))
        .unwrap();
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"]["name"], "lyricom");
        assert!(r["result"]["capabilities"]["tools"].is_object());
        let r = handle(&req(2, "initialize", json!({"protocolVersion": "1999-01-01"}))).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    }

    #[test]
    fn notifications_get_no_reply() {
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        assert_eq!(handle(&req(3, "ping", Value::Null)).unwrap()["result"], json!({}));
    }

    #[test]
    fn lists_tools_with_schemas() {
        let r = handle(&req(4, "tools/list", json!({}))).unwrap();
        let tools = r["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["lyrics_to_code", "create_project", "get_project", "update_project", "render_video", "render_cover", "render_frame"]
        );
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
            assert!(t["description"].is_string());
        }
    }

    #[test]
    fn unknown_method_and_tool() {
        let r = handle(&req(5, "resources/list", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], -32601);
        let r = handle(&req(6, "tools/call", json!({"name": "nope", "arguments": {}}))).unwrap();
        assert_eq!(r["error"]["code"], -32602);
    }

    #[test]
    fn lyrics_to_code_tool() {
        let r =
            handle(&req(7, "tools/call", json!({"name": "lyrics_to_code", "arguments": {"lyrics": "hello there\nhello there"}}))).unwrap();
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, convert::lyrics_to_code("hello there\nhello there"));
        assert!(r["result"].get("isError").is_none());
        let r = handle(&req(8, "tools/call", json!({"name": "lyrics_to_code", "arguments": {}}))).unwrap();
        assert_eq!(r["result"]["isError"], true);
    }

    #[test]
    fn merge_patch_rfc7396() {
        let mut t = json!({"a": "b", "c": {"d": "e", "f": "g"}, "keep": [1, 2]});
        merge_patch(&mut t, &json!({"a": "z", "c": {"f": null}, "keep": [3], "new": {"x": 1}}));
        assert_eq!(t, json!({"a": "z", "c": {"d": "e"}, "keep": [3], "new": {"x": 1}}));
        let mut t = json!([1]);
        merge_patch(&mut t, &json!({"a": 1}));
        assert_eq!(t, json!({"a": 1}));
    }

    #[test]
    fn update_project_patches_file() {
        let path = std::env::temp_dir().join(format!("lyricom_mcp_patch_{}.lyricom", std::process::id()));
        Project::default().save(&path).unwrap();
        let p = path.to_string_lossy().to_string();
        let ok = call("update_project", &json!({"path": p, "patch": {"fx": {"grain": 0.5}, "lines": {"2": {"hit": "Flash"}}}})).unwrap();
        assert!(ok.is_ok(), "{ok:?}");
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.fx.grain, 0.5);
        assert_eq!(loaded.lines[&2].hit, crate::project::Hit::Flash);
        let bad = call("update_project", &json!({"path": p, "patch": {"speed": "fast"}})).unwrap();
        assert!(bad.is_err());
        assert_eq!(Project::load(&path).unwrap(), loaded);
        let bad = call("update_project", &json!({"path": p, "patch": {"speed": 1e9}})).unwrap();
        assert!(bad.unwrap_err().contains("speed"));
        let bad = call("update_project", &json!({"path": p, "patch": {"song": "\\\\evil\\share\\a.mp3"}})).unwrap();
        assert!(bad.unwrap_err().contains("song"));
        assert_eq!(Project::load(&path).unwrap(), loaded);
        let _ = std::fs::remove_file(path);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lyricom_mcp_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_lyricom_files_are_written() {
        let dir = scratch("ext");
        let pkg = dir.join("package.json");
        let original = r#"{"name":"x","version":1,"scripts":{"a":"b"}}"#;
        std::fs::write(&pkg, original).unwrap();
        let p = pkg.to_string_lossy().to_string();
        assert!(call("update_project", &json!({"path": p, "patch": {"speed": 80}})).unwrap().unwrap_err().contains(".lyricom"));
        assert!(call("create_project", &json!({"path": p, "overwrite": true})).unwrap().is_err());
        assert_eq!(std::fs::read_to_string(&pkg).unwrap(), original);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_project_checks_and_never_clobbers() {
        let dir = scratch("create");
        let path = dir.join("a.lyricom").to_string_lossy().to_string();
        call("create_project", &json!({"path": path})).unwrap().unwrap();
        assert!(call("create_project", &json!({"path": path})).unwrap().unwrap_err().contains("already exists"));
        call("create_project", &json!({"path": path, "overwrite": true, "title": "T"})).unwrap().unwrap();
        assert_eq!(Project::load(Path::new(&path)).unwrap().look.title, "T");
        let rel = dir.join("b.lyricom").to_string_lossy().to_string();
        assert!(call("create_project", &json!({"path": rel, "song": "song.mp3"})).unwrap().unwrap_err().contains("song"));
        assert!(!Path::new(&rel).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn renders_refuse_bad_times_and_existing_outputs() {
        let dir = scratch("render");
        let path = dir.join("a.lyricom");
        Project::default().save(&path).unwrap();
        let p = path.to_string_lossy().to_string();
        let taken = dir.join("taken.png");
        std::fs::write(&taken, b"x").unwrap();
        let out = taken.to_string_lossy().to_string();
        for t in [json!(1e18), json!(-5)] {
            let r = call("render_frame", &json!({"path": p, "t_ms": t, "out": dir.join("f.png")})).unwrap();
            assert!(r.unwrap_err().contains("frame time"));
        }
        let r = call("render_frame", &json!({"path": p, "t_ms": 1000, "out": out})).unwrap();
        assert!(r.unwrap_err().contains("already exists"));
        let video = dir.join("v.mp4");
        std::fs::write(&video, b"keep").unwrap();
        let r = call("render_video", &json!({"path": p, "out": video})).unwrap();
        assert!(r.unwrap_err().contains("already exists"));
        let r = call("render_video", &json!({"path": p, "out": dir, "format": "png"})).unwrap();
        assert!(r.unwrap_err().contains("not empty"));
        assert_eq!(std::fs::read(&video).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(dir);
    }
}
