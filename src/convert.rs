use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// Indent used inside blocks.
pub const INDENT: usize = 5;
const IND: &str = "     ";

static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[(\d+):(\d+(?:\.\d+)?)\]").unwrap());
static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*\[[a-z#]+:.*\]\s*$").unwrap());
static MULTI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^((?:\[\d+:\d+(?:\.\d+)?\])+)(.*)$").unwrap());
static ONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(\d+):(\d+(?:\.\d+)?)\]").unwrap());
static NON_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9' ]").unwrap());
static TRAIL_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[,.!?;:]+$").unwrap());
static CONTRACT: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"\bi'm\b", "i am"),
        (r"\bit's\b", "it is"),
        (r"\bthat's\b", "that is"),
        (r"\bwhat's\b", "what is"),
        (r"\b(she|he|there|who|love|life)'s\b", "${1} is"),
        (r"\bcan't\b", "cannot"),
        (r"\bwon't\b", "will not"),
        (r"\bain't\b", "is not"),
        (r"(\w+)n't\b", "${1} not"),
        (r"(\w+)'re\b", "${1} are"),
        (r"(\w+)'ve\b", "${1} have"),
        (r"(\w+)'ll\b", "${1} will"),
        (r"(\w+)'d\b", "${1} would"),
        (r"(\w+)'s\b", "${1}s"),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).unwrap(), r))
    .collect()
});

fn set(words: &[&'static str]) -> HashSet<&'static str> {
    words.iter().copied().collect()
}

static SUBJ: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    set(&[
        "i",
        "you",
        "we",
        "they",
        "he",
        "she",
        "it",
        "that",
        "this",
        "everything",
        "nobody",
        "somebody",
        "someone",
        "everyone",
        "love",
        "life",
    ])
});
static POSS: LazyLock<HashSet<&str>> = LazyLock::new(|| set(&["my", "your", "our", "their", "his", "her"]));
static ADV: LazyLock<HashSet<&str>> = LazyLock::new(|| set(&["never", "ever", "just", "still", "always", "really", "only", "even"]));
static AUX: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    let mut s = set(&[
        "am", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had", "would", "will", "do", "does", "did", "can",
        "could", "should", "must", "might", "not", "cannot",
    ]);
    s.extend(ADV.iter());
    s
});
static BE: LazyLock<HashSet<&str>> = LazyLock::new(|| set(&["am", "is", "are", "was", "were", "be", "been"]));
static CONJ: LazyLock<HashSet<&str>> =
    LazyLock::new(|| set(&["and", "so", "cause", "because", "but", "oh", "yeah", "now", "then", "well"]));
static DESIRE: LazyLock<HashSet<&str>> =
    LazyLock::new(|| set(&["hope", "wish", "want", "need", "pray", "miss", "believe", "know", "guess", "swear", "think", "remember"]));
static OBJ: LazyLock<HashSet<&str>> = LazyLock::new(|| set(&["you", "me", "him", "her", "them", "us", "it"]));
static WH: LazyLock<HashSet<&str>> = LazyLock::new(|| set(&["how", "what", "why", "where", "when", "who"]));
static PAST: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    set(&[
        "told", "thought", "gone", "lost", "left", "felt", "done", "seen", "said", "made", "got", "found", "held", "kept", "meant", "sent",
        "come", "run", "let", "heard", "fought", "bought", "brought", "taught", "won", "become",
    ])
});

/// Parses a leading `[mm:ss.xx]` stamp. Returns (seconds, byte length of the stamp).
pub fn parse_stamp(line: &str) -> Option<(f64, usize)> {
    let c = STAMP.captures(line)?;
    let mm: f64 = c[1].parse().ok()?;
    let ss: f64 = c[2].parse().ok()?;
    Some((mm * 60.0 + ss, c[0].len()))
}

pub fn strip_stamp(line: &str) -> &str {
    match parse_stamp(line) {
        Some((_, n)) => &line[n..],
        None => line,
    }
}

pub fn fmt_stamp(s: f64) -> String {
    let cs = (s * 100.0).round() as u64;
    format!("[{:02}:{:02}.{:02}]", cs / 6000, cs / 100 % 60, cs % 100)
}

/// Drops LRC header tags, splits lines that carry several stamps, and sorts fully stamped files by time.
pub fn normalize_lrc(raw: &str) -> String {
    let mut out: Vec<(Option<f64>, String)> = Vec::new();
    let mut stamped = false;
    for line in raw.trim_start_matches('\u{feff}').replace('\r', "").split('\n') {
        if META.is_match(line) {
            continue;
        }
        let Some(m) = MULTI.captures(line) else {
            out.push((None, line.to_string()));
            continue;
        };
        stamped = true;
        let rest = &m[2];
        let rest = rest.strip_prefix(' ').filter(|s| !s.starts_with(char::is_whitespace)).unwrap_or(rest);
        for s in ONE.captures_iter(&m[1]) {
            let at = s[1].parse::<f64>().unwrap_or(0.0) * 60.0 + s[2].parse::<f64>().unwrap_or(0.0);
            out.push((Some(at), format!("{}{}", &s[0], rest)));
        }
    }
    if stamped && out.iter().all(|o| o.0.is_some()) {
        out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    }
    out.into_iter().map(|o| o.1).collect::<Vec<_>>().join("\n")
}

struct Tokens {
    raw: Vec<String>,
    ri: Vec<usize>,
    ws: Vec<String>,
}

fn tokens(line: &str) -> Tokens {
    let raw: Vec<String> = line.split_whitespace().map(String::from).collect();
    let (mut ri, mut ws) = (Vec::new(), Vec::new());
    for (i, rw) in raw.iter().enumerate() {
        let mut t = rw.to_lowercase().replace(['\u{2019}', '`'], "'");
        for (re, r) in CONTRACT.iter() {
            t = re.replace_all(&t, *r).into_owned();
        }
        let t = NON_WORD.replace_all(&t, " ").replace('\'', "");
        for w in t.split_whitespace() {
            ri.push(i);
            ws.push(w.to_string());
        }
    }
    Tokens { raw, ri, ws }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn camel(ws: &[String]) -> String {
    let s: String = ws
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if i == 0 {
                w.clone()
            } else {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<String>()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    if s.is_empty() { "_".into() } else { s }
}

fn ident(w: &str) -> String {
    if w == "i" { "I".into() } else { w.into() }
}

fn rest_text(t: &Tokens, i: usize) -> String {
    if i >= t.ws.len() {
        return String::new();
    }
    let s = t.raw[t.ri[i]..].join(" ").replace('\u{2019}', "'");
    TRAIL_PUNCT.replace(&s, "").into_owned()
}

fn arg(t: &Tokens, i: usize) -> String {
    let ws = &t.ws;
    if i >= ws.len() {
        return String::new();
    }
    let next = ws.get(i + 1).map(String::as_str);
    if OBJ.contains(ws[i].as_str()) && next.is_some_and(|n| WH.contains(n) || n == "that") {
        return format!("{}, {}", ws[i], quote(&rest_text(t, i + 1)));
    }
    if WH.contains(ws[i].as_str()) {
        return quote(&rest_text(t, i));
    }
    if let Some(c) = clause(t, i) {
        return c;
    }
    if ws.len() - i == 1 {
        return ident(&ws[i]);
    }
    quote(&rest_text(t, i))
}

fn clause(t: &Tokens, mut i: usize) -> Option<String> {
    let ws = &t.ws;
    let subj;
    if SUBJ.contains(ws[i].as_str()) {
        subj = ident(&ws[i]);
        i += 1;
    } else if POSS.contains(ws[i].as_str()) && i + 1 < ws.len() {
        let a = (i + 2..ws.len().min(i + 5)).find(|&j| AUX.contains(ws[j].as_str()))?;
        subj = format!("{}.{}", ws[i], camel(&ws[i + 1..a]));
        i = a;
    } else {
        return None;
    }
    let mut aux: Vec<String> = Vec::new();
    while i < ws.len() && AUX.contains(ws[i].as_str()) {
        aux.push(ws[i].clone());
        i += 1;
    }
    if aux.is_empty() && i >= ws.len() {
        return None;
    }
    if let Some(last) = aux.last()
        && BE.contains(last.as_str())
        && !aux.iter().any(|a| a == "not")
    {
        let name = if aux.iter().any(|a| a == "been") {
            "hasBeen".to_string()
        } else if last == "be" {
            camel(&aux)
        } else {
            last.clone()
        };
        let val = rest_text(t, i);
        let val = if val.is_empty() { "true".to_string() } else { quote(&val) };
        return Some(format!("{subj}.{name} = {val}"));
    }
    if i >= ws.len() {
        return Some(format!("{subj}.{}()", camel(&aux)));
    }
    let verb = ws[i].clone();
    i += 1;
    if aux.last().is_some_and(|a| a == "would")
        && (verb.ends_with("ed") || verb.ends_with("en") || verb.ends_with("wn") || PAST.contains(verb.as_str()))
    {
        *aux.last_mut().unwrap() = "had".into();
    }
    aux.push(verb);
    Some(format!("{subj}.{}({})", camel(&aux), arg(t, i)))
}

fn statement(t: &Tokens, i: usize) -> String {
    let ws = &t.ws;
    if (ws[i] == "that" || ws[i] == "this") && ws.get(i + 1).is_some_and(|w| w == "is") && ws.len() > i + 2 {
        return format!("return {};", quote(&rest_text(t, i + 2)));
    }
    if let Some(c) = clause(t, i) {
        return c + ";";
    }
    if ws.len() - i <= 3 {
        return format!("{}();", ws[i..].join("_"));
    }
    format!("print({});", quote(&rest_text(t, i)))
}

/// Turns plain lyrics (optionally LRC-stamped) into block-style code.
/// `!` marks a repeated line (echo), `+` marks a line that continues the lyric above.
pub fn lyrics_to_code(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let (mut open, mut body) = (false, 0);
    let close = |out: &mut Vec<String>, open: &mut bool, body: &mut i32| {
        if *open {
            out.push("}".into());
            *open = false;
            *body = 0;
        }
    };
    for line0 in normalize_lrc(raw).split('\n') {
        let (st, line) = match parse_stamp(line0) {
            Some((_, n)) => (&line0[..n], line0[n..].trim()),
            None => ("", line0.trim()),
        };
        if line.is_empty() {
            close(&mut out, &mut open, &mut body);
            out.push(String::new());
            continue;
        }
        let t = tokens(line);
        let ws = &t.ws;
        if ws.is_empty() {
            continue;
        }
        let mut i = 0;
        while i < ws.len() - 1 && CONJ.contains(ws[i].as_str()) {
            i += 1;
        }
        let key = ws[i..].join(" ");
        let mark = format!("{st}{}", if seen.contains(&key) { "!" } else { "" });
        seen.insert(key);

        let kw = match ws[i].as_str() {
            "if" | "when" => Some("if"),
            "unless" => Some("if (!"),
            "until" => Some("while (!"),
            "while" => Some("while"),
            _ => None,
        };
        if let Some(kw) = kw.filter(|_| ws.len() - i > 1) {
            close(&mut out, &mut open, &mut body);
            let c = arg(&t, i + 1);
            out.push(if kw.ends_with("(!") { format!("{mark}{kw}{c}) {{") } else { format!("{mark}{kw} ({c}) {{") });
            open = true;
            continue;
        }

        let mut j = i;
        if ws[i] == "i" {
            j += 1;
            while j < ws.len() && ADV.contains(ws[j].as_str()) {
                j += 1;
            }
        }
        if ws[i] == "i" && j < ws.len() && DESIRE.contains(ws[j].as_str()) && ws.len() >= j + 4 {
            close(&mut out, &mut open, &mut body);
            let mut b = j + 1;
            if ws[b] == "that" {
                b += 1;
            }
            out.push(format!("{mark}if ({}) {{", ws[j]));
            out.push(format!("+{IND}{}", statement(&t, b)));
            open = true;
            body = 1;
            continue;
        }

        if ws[0] == "but" && open {
            out.push(format!("{mark}}} else {{"));
            out.push(format!("+{IND}{}", statement(&t, i)));
            body = 1;
            continue;
        }

        if open && body >= 4 {
            close(&mut out, &mut open, &mut body);
        }
        out.push(format!("{mark}{}{}", if open { IND } else { "" }, statement(&t, i)));
        if open {
            body += 1;
        }
    }
    close(&mut out, &mut open, &mut body);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_blocks() {
        let code = lyrics_to_code(
            "I hope you find a quiet place to land\nYour coffee cup is cold again\nBut I was waiting by the door\nThat's the only thing I know",
        );
        assert_eq!(
            code,
            "if (hope) {\n+     you.find(\"a quiet place to land\");\n     your.coffeeCup.is = \"cold again\";\n} else {\n+     I.was = \"waiting by the door\";\n     return \"the only thing I know\";\n}"
        );
    }

    #[test]
    fn lrc_headers_and_multi_stamps() {
        let n = normalize_lrc("[ar:x]\n[00:28.00][00:40.00] a\n[00:30.00] b");
        assert_eq!(n, "[00:28.00]a\n[00:30.00]b\n[00:40.00]a");
    }

    #[test]
    fn had_told() {
        assert_eq!(lyrics_to_code("I wish I'd told you how I felt"), "if (wish) {\n+     I.hadTold(you, \"how I felt\");\n}");
    }

    #[test]
    fn stamp_format() {
        assert_eq!(fmt_stamp(67.8), "[01:07.80]");
        assert_eq!(fmt_stamp(59.999), "[01:00.00]");
        assert_eq!(parse_stamp("[01:07.80]x"), Some((67.8, 10)));
    }

    #[test]
    fn repeated_normalization_keeps_code_indented() {
        let code = "[00:01.00]     print(\"hello\");";
        assert_eq!(normalize_lrc(code), code);
    }
}
