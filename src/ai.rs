//! Cover text from any OpenAI-compatible chat endpoint (9Router by default).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, PartialEq)]
pub struct Config {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { base_url: "http://localhost:20128/v1".into(), api_key: String::new(), model: String::new() }
    }
}

fn settings_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Lyricom").join("ai.json"))
}

impl Config {
    /// From %APPDATA%\Lyricom\ai.json.
    pub fn load() -> Config {
        settings_path().map_or_else(Config::default, |p| Config::load_from(&p))
    }

    /// From a settings file; defaults when it is missing or unreadable.
    pub fn load_from(path: &Path) -> Config {
        let d = Config::default();
        let Some(v) = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            return d;
        };
        let get = |k: &str, def: &str| v[k].as_str().unwrap_or(def).to_string();
        Config { base_url: get("base_url", &d.base_url), api_key: get("api_key", ""), model: get("model", "") }
    }

    /// Saved as plain text (the apps use ai.json in their data folder, on this device only).
    pub fn save_to(&self, p: &Path) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let v = json!({ "base_url": self.base_url, "api_key": self.api_key, "model": self.model });
        let _ = std::fs::write(p, serde_json::to_string_pretty(&v).unwrap());
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base_url.trim().trim_end_matches('/'))
    }

    /// Adds the API key. Refuses to send it in clear text (plain http) to anything but this PC.
    fn auth(&self, req: ureq::Request) -> Result<ureq::Request, String> {
        let key = self.api_key.trim();
        if key.is_empty() {
            return Ok(req);
        }
        if !key_safe(&self.base_url) {
            return Err(format!(
                "Refusing to send the API key over plain http to {}. Use https, or a localhost server.",
                self.base_url.trim()
            ));
        }
        Ok(req.set("Authorization", &format!("Bearer {key}")))
    }
}

/// True for https URLs and for plain http to a loopback host.
fn key_safe(base_url: &str) -> bool {
    let url = base_url.trim();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return true;
    }
    let Some(rest) = lower.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Largest response body read from the AI server.
const MAX_BODY: u64 = 1024 * 1024;

/// Reads at most `MAX_BODY` bytes of a response as text.
fn body_text(resp: ureq::Response) -> Result<String, String> {
    use std::io::Read;
    let mut buf = Vec::new();
    resp.into_reader().take(MAX_BODY + 1).read_to_end(&mut buf).map_err(|e| format!("Could not read the AI reply: {e}"))?;
    if buf.len() as u64 > MAX_BODY {
        return Err("The AI reply was larger than 1 MiB.".into());
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn body_json(resp: ureq::Response) -> Result<Value, String> {
    serde_json::from_str(&body_text(resp)?).map_err(|e| format!("Could not read the AI reply: {e}"))
}

/// At most `n` chars of `s`.
fn cap(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn agent(secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout(Duration::from_secs(secs)).build()
}

fn describe(e: ureq::Error, cfg: &Config) -> String {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = body_text(resp).unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().or(v["error"].as_str()).map(String::from))
                .unwrap_or(body);
            format!("AI server said {code}: {}", msg.chars().take(300).collect::<String>())
        }
        ureq::Error::Transport(t) => format!("Could not reach {} ({t}). Is 9Router running?", cfg.base_url),
    }
}

pub fn list_models(cfg: &Config) -> Result<Vec<String>, String> {
    let v = body_json(cfg.auth(agent(15).get(&cfg.url("models")))?.call().map_err(|e| describe(e, cfg))?)?;
    let mut ids: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
    ids.sort();
    if ids.is_empty() {
        return Err("The server returned no models.".into());
    }
    Ok(ids)
}

#[derive(Clone, Debug)]
pub struct CoverText {
    pub title: String,
    pub hook: String,
    pub line: usize,
    pub caption: String,
}

/// Asks the model for a cover title, a short code-style hook, the line to feature and a caption.
pub fn cover_text(cfg: &Config, code: &str, title: &str, artist: &str) -> Result<CoverText, String> {
    if cfg.model.trim().is_empty() {
        return Err("Pick a model first (Fetch models).".into());
    }
    let numbered: String = code.lines().enumerate().map(|(i, l)| format!("{:>3}| {}\n", i + 1, l.trim_start_matches(['+', '!']))).collect();
    let system = "You design social media covers for short videos where song lyrics are typed out as code. \
                  Reply with one JSON object only, no markdown.";
    let user = format!(
        "Song title: {title}\nArtist: {artist}\n\nCode (line numbers on the left):\n{numbered}\n\
         Return JSON with these keys:\n\
         \"title\": cover headline, max 30 characters. Use the song title if given, optionally with a short code-style twist.\n\
         \"hook\": one short code-flavoured teaser, max 40 characters, e.g. a function call or condition. Do not copy a full lyric line.\n\
         \"line\": the number of the single most emotional code line to feature.\n\
         \"caption\": a post caption, max 180 characters, ending with 4 to 6 relevant hashtags.",
        title = if title.trim().is_empty() { "(unknown)" } else { title.trim() },
        artist = if artist.trim().is_empty() { "(unknown)" } else { artist.trim() },
    );
    let body = json!({
        "model": cfg.model.trim(),
        "temperature": 0.8,
        "stream": false,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
    });
    let raw = body_text(cfg.auth(agent(120).post(&cfg.url("chat/completions")))?.send_json(body).map_err(|e| describe(e, cfg))?)?;
    parse(&reply_text(&raw)?, code.lines().count())
}

/// Text of a message's `content`: a plain string, or an array of `{type: "text", text}` parts.
fn content_text(c: &Value) -> Option<String> {
    match c {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(|p| p["text"].as_str()).collect()),
        _ => None,
    }
}

/// The answer text of a chat completion. Some routers stream (`data: {...}` lines) even when
/// `stream: false` is asked for, so both a JSON body and a server-sent event stream are accepted.
/// Reasoning text (`reasoning_content`) is ignored.
fn reply_text(raw: &str) -> Result<String, String> {
    let body = raw.trim_start();
    if !body.starts_with("data:") {
        let v: Value = serde_json::from_str(body).map_err(|e| format!("Could not read the AI reply: {e}"))?;
        if let Some(e) = v["error"]["message"].as_str() {
            return Err(format!("AI server said: {e}"));
        }
        let text = content_text(&v["choices"][0]["message"]["content"]).unwrap_or_default();
        return if text.trim().is_empty() { Err("The AI reply had no text.".into()) } else { Ok(text) };
    }
    let mut text = String::new();
    for line in body.lines() {
        let Some(data) = line.trim().strip_prefix("data:") else { continue };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
        if let Some(e) = v["error"]["message"].as_str() {
            return Err(format!("AI server said: {e}"));
        }
        let choice = &v["choices"][0];
        if let Some(t) = content_text(&choice["delta"]["content"]).or_else(|| content_text(&choice["message"]["content"])) {
            text.push_str(&t);
        }
    }
    if text.trim().is_empty() { Err("The AI reply had no text.".into()) } else { Ok(text) }
}

fn parse(content: &str, n_lines: usize) -> Result<CoverText, String> {
    let (a, b) = (content.find('{'), content.rfind('}'));
    let (Some(a), Some(b)) = (a, b) else {
        return Err(format!("The AI did not reply with JSON: {}", content.chars().take(200).collect::<String>()));
    };
    let v: Value = serde_json::from_str(&content[a..=b]).map_err(|e| format!("Could not read the AI reply: {e}"))?;
    let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let line = v["line"].as_u64().or_else(|| v["line"].as_str().and_then(|x| x.trim().parse().ok())).unwrap_or(0) as usize;
    Ok(CoverText {
        title: cap(&s("title"), MAX_TITLE),
        hook: cap(&s("hook"), MAX_HOOK),
        line: if line <= n_lines { line } else { 0 },
        caption: cap(&s("caption"), MAX_CAPTION),
    })
}

/// Longest cover text kept from a reply, in chars (the prompt asks for 30 / 40 / 180).
const MAX_TITLE: usize = 80;
const MAX_HOOK: usize = 120;
const MAX_CAPTION: usize = 500;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_streamed_replies_and_skips_reasoning() {
        // shape of a real reply from a router that streams although stream=false was sent
        let raw = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Line three {is} best.\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"{\\n  \\\"title\\\": \\\"December\\\",\\n  \\\"hook\\\": \\\"wait();\\\"\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\",\\n  \\\"line\\\": 3,\\n  \\\"caption\\\": \\\"cold #code\\\"\\n}\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"completion_tokens\":579}}\n\n",
            "data: [DONE]\n",
        );
        let text = reply_text(raw).unwrap();
        assert!(!text.contains("Line three"));
        let r = parse(&text, 4).unwrap();
        assert_eq!((r.title.as_str(), r.hook.as_str(), r.line, r.caption.as_str()), ("December", "wait();", 3, "cold #code"));
    }

    /// One real request with the saved settings. Run with: cargo test --release live_cover_text -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_cover_text() {
        let code = "if (hope) {\n     you.find(\"a quiet place to land\");\n     your.coffeeCup.is = \"cold again\";\n}";
        let r = cover_text(&Config::load(), code, "December", "Neck Deep").unwrap();
        println!("{r:#?}");
        assert!(!r.title.is_empty() && !r.caption.is_empty());
    }

    #[test]
    fn reads_plain_and_part_array_replies() {
        let plain = r#"{"choices":[{"message":{"content":"{\"title\":\"A\"}"}}]}"#;
        assert_eq!(reply_text(plain).unwrap(), "{\"title\":\"A\"}");
        let parts = r#"{"choices":[{"message":{"content":[{"type":"text","text":"{\"title\":"},{"type":"text","text":"\"B\"}"}]}}]}"#;
        assert_eq!(reply_text(parts).unwrap(), "{\"title\":\"B\"}");
        assert!(reply_text(r#"{"error":{"message":"quota"}}"#).unwrap_err().contains("quota"));
        assert!(reply_text("data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"x\"}}]}\n").is_err());
    }

    #[test]
    fn parses_fenced_json() {
        let r =
            parse("```json\n{\"title\":\"December.js\",\"hook\":\"await(you);\",\"line\":\"3\",\"caption\":\"x #code\"}\n```", 10).unwrap();
        assert_eq!(r.title, "December.js");
        assert_eq!(r.line, 3);
        assert_eq!(parse("{\"line\": 99}", 10).unwrap().line, 0);
    }

    #[test]
    fn long_replies_are_truncated() {
        let long = "x".repeat(5000);
        let r = parse(&format!("{{\"title\":\"{long}\",\"hook\":\"{long}\",\"caption\":\"{long}\"}}"), 3).unwrap();
        assert_eq!((r.title.chars().count(), r.hook.chars().count(), r.caption.chars().count()), (MAX_TITLE, MAX_HOOK, MAX_CAPTION));
    }

    #[test]
    fn api_key_only_over_https_or_loopback() {
        for ok in
            ["https://api.example.com/v1", "http://localhost:20128/v1", "HTTP://127.0.0.1/v1", "http://[::1]:8080/v1", "http://127.5.5.5"]
        {
            assert!(key_safe(ok), "{ok}");
        }
        for bad in [
            "http://api.example.com/v1",
            "http://localhost.evil.com/v1",
            "http://localhost@evil.com/v1",
            "http://10.0.0.2:20128/v1",
            "ftp://localhost/",
            "localhost:20128",
        ] {
            assert!(!key_safe(bad), "{bad}");
        }
        let cfg = Config { base_url: "http://example.com/v1".into(), api_key: "secret".into(), model: "m".into() };
        assert!(cfg.auth(agent(1).get("http://example.com/v1/models")).is_err());
        let no_key = Config { api_key: String::new(), ..cfg };
        assert!(no_key.auth(agent(1).get("http://example.com/v1/models")).is_ok());
    }
}
