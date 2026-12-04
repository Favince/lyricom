use crate::convert::{normalize_lrc, parse_stamp};

pub type Rgb = (u8, u8, u8);

pub mod color {
    use super::Rgb;
    pub const KW: Rgb = (0xff, 0x4d, 0x4d);
    pub const STR: Rgb = (0xff, 0xc2, 0x66);
    pub const FN: Rgb = (0xff, 0xb5, 0x47);
    pub const PROP: Rgb = (0x8c, 0xbc, 0xff);
    pub const COM: Rgb = (0x8a, 0xa6, 0xd6);
    pub const NUM: Rgb = (0xc9, 0xa0, 0xff);
    pub const ID: Rgb = (0xec, 0xec, 0xec);
    pub const PUNC: Rgb = (0x9a, 0x9a, 0x9a);
    pub const CARET: Rgb = (0xff, 0x2a, 0x2a);
    pub const LINE_NO: Rgb = (0x6a, 0x6a, 0x6a);
}

const KEYWORDS: &[&str] = &[
    "if", "else", "return", "while", "for", "try", "catch", "finally", "new", "await", "async", "break", "continue", "throw", "switch",
    "case", "default", "do", "import", "from", "export", "yield", "delete", "typeof", "of", "in", "const", "let", "var", "function",
    "class", "this", "void",
];
const LITERALS: &[&str] = &["true", "false", "null", "undefined", "NaN", "Infinity"];

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// One color per char, using a small JS-like lexer.
pub fn colorize(text: &[char]) -> Vec<Rgb> {
    let n = text.len();
    let mut out = vec![color::PUNC; n];
    let mut i = 0;
    while i < n {
        let c = text[i];
        let start = i;
        let col;
        if c == '/' && text.get(i + 1) == Some(&'/') {
            while i < n && text[i] != '\n' {
                i += 1;
            }
            col = color::COM;
        } else if c == '"' || c == '\'' {
            i += 1;
            while i < n && text[i] != c && text[i] != '\n' {
                i += 1;
            }
            if i < n && text[i] == c {
                i += 1;
            }
            col = color::STR;
        } else if c == '`' {
            i += 1;
            while i < n && text[i] != '`' {
                i += 1;
            }
            if i < n {
                i += 1;
            }
            col = color::STR;
        } else if c.is_ascii_digit() && (i == 0 || !is_word(text[i - 1])) {
            while i < n && (text[i].is_ascii_digit() || text[i] == '.') {
                i += 1;
            }
            col = color::NUM;
        } else if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            while i < n && is_word(text[i]) {
                i += 1;
            }
            let word: String = text[start..i].iter().collect();
            let mut k = i;
            while k < n && (text[k] == ' ' || text[k] == '\t') {
                k += 1;
            }
            let call = k < n && text[k] == '(';
            let prop = start > 0 && text[start - 1] == '.';
            col = if KEYWORDS.contains(&word.as_str()) {
                color::KW
            } else if LITERALS.contains(&word.as_str()) {
                color::NUM
            } else if call {
                color::FN
            } else if prop {
                color::PROP
            } else {
                color::ID
            };
        } else {
            let rest: String = text[i..n.min(i + 3)].iter().collect();
            let op = ["===", "!==", "==", "!=", "=>", "&&", "||"].iter().find(|o| rest.starts_with(**o));
            if let Some(o) = op {
                i += o.len();
                col = color::KW;
            } else if "=!<>+-*/%".contains(c) {
                i += 1;
                col = color::KW;
            } else {
                i += 1;
                col = color::PUNC;
            }
        }
        for o in out.iter_mut().take(i).skip(start) {
            *o = col;
        }
    }
    out
}

#[derive(Clone)]
pub struct Run {
    pub a: usize,
    pub end: usize,
    pub color: Rgb,
    pub col: usize,
}

#[derive(Clone)]
pub struct Line {
    pub start: usize,
    pub len: usize,
    pub runs: Vec<Run>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Method,
    Variable,
    Property,
    Keyword,
}

/// Autocomplete popup for the word `a..end`. The tail of the word is "accepted" in one go.
#[derive(Clone)]
pub struct Suggest {
    pub a: usize,
    pub end: usize,
    pub items: Vec<(String, Kind)>,
}

/// A red squiggle under `a..end` that appears at `t`.
#[derive(Clone)]
pub struct Diag {
    pub line: usize,
    pub a: usize,
    pub end: usize,
    pub t: f64,
    pub msg: String,
    pub code: &'static str,
}

/// Extra names the autocomplete list can offer next to the words in the song.
const COMMON: &[(&str, Kind)] = &[
    ("addEventListener", Kind::Method),
    ("async", Kind::Keyword),
    ("await", Kind::Keyword),
    ("break", Kind::Keyword),
    ("catch", Kind::Keyword),
    ("console", Kind::Variable),
    ("constructor", Kind::Method),
    ("continue", Kind::Keyword),
    ("document", Kind::Variable),
    ("dispatchEvent", Kind::Method),
    ("else", Kind::Keyword),
    ("encodeURI", Kind::Method),
    ("fetch", Kind::Method),
    ("finally", Kind::Keyword),
    ("forEach", Kind::Method),
    ("function", Kind::Keyword),
    ("globalThis", Kind::Variable),
    ("hasOwnProperty", Kind::Method),
    ("history", Kind::Variable),
    ("import", Kind::Keyword),
    ("includes", Kind::Method),
    ("indexOf", Kind::Method),
    ("isFinite", Kind::Method),
    ("JSON", Kind::Variable),
    ("keys", Kind::Method),
    ("length", Kind::Property),
    ("localStorage", Kind::Variable),
    ("location", Kind::Variable),
    ("Math", Kind::Variable),
    ("navigator", Kind::Variable),
    ("Number", Kind::Variable),
    ("Object", Kind::Variable),
    ("onload", Kind::Property),
    ("parseInt", Kind::Method),
    ("Promise", Kind::Variable),
    ("prototype", Kind::Property),
    ("queueMicrotask", Kind::Method),
    ("requestAnimationFrame", Kind::Method),
    ("return", Kind::Keyword),
    ("setTimeout", Kind::Method),
    ("String", Kind::Variable),
    ("structuredClone", Kind::Method),
    ("then", Kind::Method),
    ("toString", Kind::Method),
    ("undefined", Kind::Keyword),
    ("valueOf", Kind::Method),
    ("window", Kind::Variable),
    ("while", Kind::Keyword),
    ("yield", Kind::Keyword),
];

/// Names that never get an "is not defined" squiggle.
const KNOWN: &[&str] = &["print", "true", "false", "null", "undefined", "console", "Math"];

/// Identifier-like tokens outside strings and comments: (start, end).
fn word_spans(text: &[char], colors: &[Rgb]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        let starts = (c.is_ascii_alphabetic() || c == '_' || c == '$') && (i == 0 || !is_word(text[i - 1]));
        if starts && colors[i] != color::STR && colors[i] != color::COM {
            let a = i;
            while i < text.len() && is_word(text[i]) {
                i += 1;
            }
            out.push((a, i));
        } else {
            i += 1;
        }
    }
    out
}

fn kind_of(c: Rgb) -> Kind {
    match c {
        color::KW => Kind::Keyword,
        color::FN => Kind::Method,
        color::PROP => Kind::Property,
        _ => Kind::Variable,
    }
}

#[derive(Clone)]
pub struct Timeline {
    pub text: Vec<char>,
    pub times: Vec<f64>,
    pub lines: Vec<Line>,
    /// Start of each line, before the first character is typed.
    pub line_starts: Vec<f64>,
    /// Source lines that can be timed independently of the preceding lyric.
    pub cues: Vec<usize>,
    pub line_of: Vec<usize>,
    pub col_of: Vec<usize>,
    pub echoes: Vec<(usize, f64)>,
    pub suggests: Vec<Suggest>,
    pub diags: Vec<Diag>,
    pub fin_t: f64,
    pub end_t: f64,
    pub max_cols: usize,
    pub base: f64,
    pub timed: bool,
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64) / ((1u64 << 31) as f64)
    }
}

fn strip_marks(s: &str) -> &str {
    let s = s.strip_prefix('+').unwrap_or(s);
    s.strip_prefix('!').unwrap_or(s)
}

/// LRC stamps later than this (24 h) are ignored.
pub const MAX_STAMP_S: f64 = 86_400.0;

/// Builds when each character appears. Times are milliseconds of song time when the text has stamps.
/// With `autocomplete`, longer names are typed part way and the rest is accepted from the popup at once.
/// `lead_ms` delays the start of untimed lyrics (room for an intro card).
/// `line_speed[i]` multiplies the time per char on code line `i` (2.0 = twice as slow); missing lines use 1.0.
pub fn build(src: &str, speed: f64, pause: f64, autocomplete: bool, lead_ms: f64, line_speed: &[f64]) -> Timeline {
    let raw = normalize_lrc(src);
    let parsed: Vec<(Option<f64>, String)> = raw
        .split('\n')
        .map(|ln| match parse_stamp(ln) {
            Some((sec, n)) if sec <= MAX_STAMP_S => (Some(sec * 1000.0), ln[n..].to_string()),
            // a stamp past 24 h would make a day-long video; treat the line as untimed
            Some((_, n)) => (None, ln[n..].to_string()),
            None => (None, ln.to_string()),
        })
        .collect();
    let timed = parsed.iter().any(|p| p.0.is_some());
    let mut rng = Lcg(0x2545_f491_4f6c_dd1d);
    let mut text: Vec<char> = Vec::new();
    let mut times: Vec<f64> = Vec::new();
    let mut echoes = Vec::new();
    let mut line_starts = Vec::with_capacity(parsed.len());
    let cues = parsed
        .iter()
        .enumerate()
        .filter(|(_, (stamp, line))| {
            let line = line.trim_start();
            !line.starts_with('+') && (line.chars().any(char::is_alphanumeric) || (stamp.is_some() && !line.is_empty()))
        })
        .map(|(i, _)| i)
        .collect();
    let mut t: f64 = if timed { 0.0 } else { 700.0 + lead_ms };
    let mut group_d = speed;
    let (mut group_t, mut group_char, mut group_line, mut group_echo) = (t, 0, 0, 0);

    for (li, (at, ln0)) in parsed.iter().enumerate() {
        let mut ln: &str = ln0.strip_prefix('+').unwrap_or(ln0);
        let echo = ln.starts_with('!');
        if echo {
            ln = &ln[1..];
        }
        if timed && let Some(at) = at {
            // Keep overlapping typing inside its cue so the next lyric still starts on time.
            if *at >= group_t && t > *at {
                let scale = (*at - group_t) / (t - group_t);
                let fit = |time: &mut f64| *time = group_t + (*time - group_t) * scale;
                times[group_char..].iter_mut().for_each(fit);
                line_starts[group_line..].iter_mut().for_each(fit);
                echoes[group_echo..].iter_mut().for_each(|(_, time)| fit(time));
                t = *at;
            }
            t = t.max(*at);
            (group_t, group_char, group_line, group_echo) = (t, times.len(), li, echoes.len());
            let (mut chars, mut n) = (0usize, 0usize);
            let mut k = li;
            while k < parsed.len() && (k == li || parsed[k].0.is_none()) {
                chars += strip_marks(&parsed[k].1).chars().filter(|&c| c != '~').count();
                n += 1;
                k += 1;
            }
            let next = parsed[li + 1..].iter().find_map(|q| q.0);
            group_d = match next {
                Some(nx) if chars > 0 => ((nx - t - 350.0 - 120.0 * n as f64) / chars as f64).min(speed).max(15.0),
                _ => speed,
            };
        }
        line_starts.push(t);
        let d = if timed { group_d } else { speed } * line_speed.get(li).copied().unwrap_or(1.0);
        for ch in ln.chars() {
            if ch == '~' {
                t += 400.0;
                continue;
            }
            t += d * (0.6 + rng.next() * 0.8);
            text.push(ch);
            times.push(t);
        }
        if echo {
            echoes.push((li, t));
            if !timed {
                t += 1900.0;
            }
        }
        if li + 1 < parsed.len() {
            t += if timed { 120.0 } else { pause };
            text.push('\n');
            times.push(t);
        }
    }

    let colors = colorize(&text);
    let (mut line_of, mut col_of) = (Vec::with_capacity(text.len() + 1), Vec::with_capacity(text.len() + 1));
    let (mut l, mut c) = (0, 0);
    for i in 0..=text.len() {
        line_of.push(l);
        col_of.push(c);
        if text.get(i) == Some(&'\n') {
            l += 1;
            c = 0;
        } else {
            c += 1;
        }
    }

    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        let end = text[start..].iter().position(|&ch| ch == '\n').map_or(text.len(), |p| start + p);
        let mut runs: Vec<Run> = Vec::new();
        for (i, &c) in colors.iter().enumerate().take(end).skip(start) {
            match runs.last_mut() {
                Some(r) if r.color == c => r.end = i + 1,
                _ => runs.push(Run { a: i, end: i + 1, color: c, col: i - start }),
            }
        }
        lines.push(Line { start, len: end - start, runs });
        if end >= text.len() {
            break;
        }
        start = end + 1;
    }

    let spans = word_spans(&text, &colors);
    let word = |a: usize, b: usize| text[a..b].iter().collect::<String>();

    let mut suggests = Vec::new();
    if autocomplete {
        let mut vocab: Vec<(String, Kind)> = COMMON.iter().map(|(w, k)| (w.to_string(), *k)).collect();
        vocab.extend(KEYWORDS.iter().map(|w| (w.to_string(), Kind::Keyword)));
        for &(a, b) in &spans {
            if b - a >= 2 {
                vocab.push((word(a, b), kind_of(colors[a])));
            }
        }
        vocab.sort_by(|x, y| x.0.to_lowercase().cmp(&y.0.to_lowercase()).then(x.0.cmp(&y.0)));
        vocab.dedup_by(|x, y| x.0 == y.0);
        for &(a, b) in &spans {
            if b - a < 4 {
                continue;
            }
            let target = word(a, b);
            let first = target.chars().next().unwrap().to_ascii_lowercase();
            let mut items = vec![(target.clone(), kind_of(colors[a]))];
            items.extend(
                vocab
                    .iter()
                    .filter(|(w, _)| *w != target && w.chars().next().is_some_and(|c| c.to_ascii_lowercase() == first))
                    .take(8)
                    .cloned(),
            );
            let typed = (((b - a) as f64) * 0.4).round().max(1.0) as usize;
            let accept = times[b - 1];
            for tk in &mut times[a + typed..b] {
                *tk = accept;
            }
            suggests.push(Suggest { a, end: b, items });
        }
    }

    // flag roughly every third line that has an unknown name
    let mut diags = Vec::new();
    let (mut last_line, mut skip) = (usize::MAX, 0);
    for &(a, b) in &spans {
        let c = colors[a];
        let line = line_of[a];
        let w = word(a, b);
        let candidate = (c == color::ID || c == color::FN) && b - a >= 3 && !KNOWN.contains(&w.as_str());
        if !candidate || line == last_line {
            continue;
        }
        last_line = line;
        if skip > 0 {
            skip -= 1;
            continue;
        }
        skip = 2;
        let (msg, code) = if c == color::FN {
            (format!("Cannot find name '{w}'."), "ts(2304)")
        } else {
            (format!("'{w}' is not defined."), "eslint(no-undef)")
        };
        diags.push(Diag { line, a, end: b, t: times[b - 1] + 350.0, msg, code });
    }

    let max_cols = lines.iter().map(|l| l.len).max().unwrap_or(1).max(1);
    let fin_t = t + 1000.0;
    let base = parsed.iter().find_map(|p| p.0).map_or(0.0, |a| (a - 1500.0).max(0.0));
    Timeline {
        text,
        times,
        lines,
        line_starts,
        cues,
        line_of,
        col_of,
        echoes,
        suggests,
        diags,
        fin_t,
        end_t: fin_t + 3800.0,
        max_cols,
        base,
        timed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_lines_start_at_stamps() {
        let tl = build("[00:01.00]abc\n[00:03.00]de\n+fg", 75.0, 700.0, true, 0.0, &[]);
        assert!(tl.timed);
        assert_eq!(tl.lines.len(), 3);
        let start_of_line2 = tl.line_of.iter().position(|&l| l == 1).unwrap();
        assert!(tl.times[start_of_line2] >= 3000.0 && tl.times[start_of_line2] < 3200.0);
        assert_eq!(tl.text.iter().collect::<String>(), "abc\nde\nfg");
    }

    #[test]
    fn close_cues_fit_before_the_next_lyric() {
        let tl =
            build("[00:01.00]A long line that would usually take much longer\n+continued\n[00:01.15]次の歌詞", 75.0, 700.0, true, 0.0, &[]);
        assert_eq!(tl.cues, [0, 2]);
        assert_eq!(tl.line_starts[0], 1000.0);
        assert_eq!(tl.line_starts[2], 1150.0);
        assert!(tl.times[..tl.lines[2].start].iter().all(|&t| t <= 1150.0));
        assert!(tl.times.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn stamps_past_a_day_are_ignored() {
        let tl = build("[00:01.00]abc\n[99999:00.00]de", 75.0, 700.0, false, 0.0, &[]);
        assert!(tl.timed);
        assert_eq!(tl.text.iter().collect::<String>(), "abc\nde");
        assert!(tl.end_t < 60_000.0, "{}", tl.end_t);
        let untimed = build("[99999:00.00]abc", 75.0, 700.0, false, 0.0, &[]);
        assert!(!untimed.timed);
        assert_eq!(untimed.text.iter().collect::<String>(), "abc");
    }

    #[test]
    fn colors_keywords_and_strings() {
        let t: Vec<char> = "if (x) { a.b(\"s\"); }".chars().collect();
        let c = colorize(&t);
        assert_eq!(c[0], color::KW);
        assert_eq!(c[11], color::FN);
        assert_eq!(c[13], color::STR);
    }

    #[test]
    fn autocomplete_and_squiggles() {
        let tl = build("if (hope) {\n  your.coffeeCup.is = \"cold\";\n}", 75.0, 700.0, true, 0.0, &[]);
        let s = tl.suggests.iter().find(|s| tl.text[s.a..s.end].iter().collect::<String>() == "coffeeCup").unwrap();
        assert_eq!(s.items[0].0, "coffeeCup");
        // typed "coff" (40% of 9 rounds to 4), then "eeCup" lands together
        assert!(tl.times[s.a + 3] < tl.times[s.a + 4]);
        assert!(tl.times[s.a + 4..s.end].iter().all(|&x| x == tl.times[s.end - 1]));
        assert_eq!(tl.diags[0].msg, "'hope' is not defined.");
        assert!(tl.diags[0].t > tl.times[tl.diags[0].end - 1]);

        let plain = build("if (hope) {\n  your.coffeeCup.is = \"cold\";\n}", 75.0, 700.0, false, 0.0, &[]);
        assert!(plain.suggests.is_empty());
    }
}
