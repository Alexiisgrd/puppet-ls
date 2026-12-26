//! ERB templates: extraction of the Ruby code and of the Puppet variables used.
//! Nothing is run; "ruby -c" (syntax check only) is used when it exists.

use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct VarRef {
    /// "name" for @name, "a::b" for scope['a::b'].
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub assigned: bool,
}

#[derive(Default)]
pub struct Erb {
    /// Content of the tags: (start, end, "<%=" tag).
    pub tags: Vec<(usize, usize, bool)>,
    pub refs: Vec<VarRef>,
    pub error: Option<(usize, usize, String)>,
}

impl Erb {
    /// Is the cursor in Ruby code?
    pub fn in_code(&self, at: usize) -> bool {
        self.tags.iter().any(|t| t.0 <= at && at <= t.1)
    }
}

pub fn parse_erb(src: &str) -> Erb {
    let b = src.as_bytes();
    let mut erb = Erb::default();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] != b'<' || b[i + 1] != b'%' {
            i += 1;
            continue;
        }
        if b.get(i + 2) == Some(&b'%') {
            i += 3;
            continue;
        }
        let kind = b.get(i + 2).copied();
        let from = i + 2 + usize::from(matches!(kind, Some(b'=') | Some(b'-') | Some(b'#')));
        // ERB closes the tag at the first "%>", even inside a string.
        let Some(end) = src[from..].find("%>").map(|p| from + p) else {
            erb.error = Some((i, i + 2, tr!("unclosed \"<%\" tag", "balise « <% » non refermée").into()));
            // The end can still be completed while typing.
            erb.tags.push((from, src.len(), false));
            break;
        };
        if kind != Some(b'#') {
            let to = if end > from && b[end - 1] == b'-' { end - 1 } else { end };
            erb.tags.push((from, to, kind == Some(b'=')));
        }
        i = end + 2;
    }
    for &(from, to, _) in &erb.tags.clone() {
        scan(src, from, to, &mut erb.refs, 0);
    }
    erb
}

fn ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Walks Ruby code, skipping strings, comments and regular expressions.
fn scan(src: &str, from: usize, to: usize, out: &mut Vec<VarRef>, depth: usize) {
    let b = src.as_bytes();
    let mut i = from;
    // Last significant byte: tells a division from a regular expression.
    let mut last = b'(';
    while i < to {
        let c = b[i];
        match c {
            b'#' => {
                while i < to && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'\'' | b'"' | b'`' => i = string(src, i + 1, to, c, c != b'\'', out, depth),
            b'/' if !(ident(last) || last == b')' || last == b']') => i = string(src, i + 1, to, b'/', true, out, depth),
            b'%' if i + 2 < to && matches!(b[i + 1], b'w' | b'i' | b'q' | b'Q') && matches!(b[i + 2], b'(' | b'[' | b'{') => {
                let close = match b[i + 2] {
                    b'(' => b')',
                    b'[' => b']',
                    _ => b'}',
                };
                i = string(src, i + 3, to, close, false, out, depth);
            }
            b'@' if i + 1 < to && (b[i + 1].is_ascii_alphabetic() || b[i + 1] == b'_') && (i == 0 || b[i - 1] != b'@') => {
                let mut e = i + 1;
                while e < to && ident(b[e]) {
                    e += 1;
                }
                let rest = src[e..to].trim_start();
                let assigned = (rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=~")) || rest.starts_with("||=");
                out.push(VarRef { name: src[i + 1..e].into(), start: i + 1, end: e, assigned });
                i = e - 1;
            }
            b's' if src[i..to].starts_with("scope") && (i == 0 || !ident(b[i - 1]) && b[i - 1] != b'.' && b[i - 1] != b'@') => {
                let after = &src[i + 5..to];
                let open = ["[", ".lookupvar(", ".lookupvar ", "['"]
                    .iter()
                    .find(|p| after.starts_with(**p))
                    .map(|p| p.len().min(if after.starts_with('[') { 1 } else { p.len() }));
                if let Some(n) = open {
                    let q = i + 5 + n;
                    if q < to && matches!(b[q], b'\'' | b'"') {
                        if let Some(len) = src[q + 1..to].find(b[q] as char) {
                            let name = &src[q + 1..q + 1 + len];
                            let bare = name.trim_start_matches("::");
                            if !bare.is_empty() && bare.bytes().all(|c| ident(c) || c == b':') {
                                let start = q + 1 + name.len() - bare.len();
                                out.push(VarRef { name: bare.into(), start, end: start + bare.len(), assigned: false });
                            }
                            i = q + 1 + len;
                        }
                    }
                }
            }
            _ => {}
        }
        if !b[i.min(b.len() - 1)].is_ascii_whitespace() {
            last = b[i.min(b.len() - 1)];
        }
        i += 1;
    }
}

/// Skips a string and analyses its "#{ ... }"; returns the position of the closing delimiter.
fn string(src: &str, mut i: usize, to: usize, close: u8, interpolate: bool, out: &mut Vec<VarRef>, depth: usize) -> usize {
    let b = src.as_bytes();
    while i < to && b[i] != close {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if interpolate && b[i] == b'#' && b.get(i + 1) == Some(&b'{') && depth < 8 {
            let start = i + 2;
            let mut level = 1;
            let mut e = start;
            while e < to {
                match b[e] {
                    b'{' => level += 1,
                    b'}' => {
                        level -= 1;
                        if level == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                e += 1;
            }
            scan(src, start, e, out, depth + 1);
            i = e;
        }
        i += 1;
    }
    i.min(to)
}

/// Ruby program equivalent to the template, with the original line of each line.
fn to_ruby(src: &str, erb: &Erb) -> (String, Vec<usize>) {
    let mut code = String::new();
    let mut lines = vec![0];
    let mut line = 0;
    let mut push = |code: &mut String, text: &str, line: &mut usize, keep: bool| {
        for c in text.chars() {
            code.push(c);
            if c == '\n' {
                *line += usize::from(keep);
                lines.push(*line);
            }
        }
    };
    let b = src.as_bytes();
    let mut pos = 0;
    let mut chunks: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut i = 0;
    while let Some(p) = src[i..].find("<%").map(|p| i + p) {
        if b.get(p + 2) == Some(&b'%') {
            i = p + 3;
            continue;
        }
        let Some(end) = src[p + 2..].find("%>").map(|x| p + 2 + x) else { break };
        chunks.push((p, end + 2, p, end));
        i = end + 2;
    }
    for (open, after, _, end) in chunks {
        let mut text = &src[pos..open];
        // "<%-" removes the indentation before it.
        if b.get(open + 2) == Some(&b'-') {
            text = text.trim_end_matches([' ', '\t']);
        }
        if !text.is_empty() {
            push(&mut code, "_t;", &mut line, true);
        }
        let newlines = "\n".repeat(src[pos..open].matches('\n').count());
        push(&mut code, &newlines, &mut line, true);
        match erb.tags.iter().find(|t| t.0 >= open && t.0 < after) {
            Some(&(from, to, true)) => {
                let expr = &src[from..to];
                push(&mut code, "print((", &mut line, true);
                push(&mut code, expr, &mut line, true);
                // A final comment would hide the closing parenthesis.
                if expr.lines().last().is_some_and(|l| l.contains('#')) {
                    push(&mut code, "\n", &mut line, false);
                }
                push(&mut code, ").to_s);", &mut line, true);
            }
            Some(&(from, to, false)) => {
                push(&mut code, &src[from..to], &mut line, true);
                if src[from..to].lines().last().is_some_and(|l| l.contains('#')) {
                    push(&mut code, "\n", &mut line, false);
                } else {
                    push(&mut code, ";", &mut line, true);
                }
            }
            None => {
                // Comment: only its lines count.
                let newlines = "\n".repeat(src[open..after].matches('\n').count());
                push(&mut code, &newlines, &mut line, true);
            }
        }
        pos = after;
        // "-%>" swallows the newline after it.
        if src[..end].ends_with('-') && src[pos..].starts_with('\n') {
            pos += 1;
            push(&mut code, "\n", &mut line, true);
        }
    }
    (code, lines)
}

/// Ruby syntax errors of the template: (line from 0, message).
pub fn ruby_check(src: &str, erb: &Erb) -> Vec<(usize, String)> {
    if erb.error.is_some() || src.len() > 500_000 {
        return Vec::new();
    }
    let (code, lines) = to_ruby(src, erb);
    // The code of the project is only checked ("-c"): no libraries, no inherited options.
    let child = Command::new("ruby")
        .args(["--disable=gems,rubyopt", "-c", "-"])
        .env_remove("RUBYOPT")
        .env_remove("RUBYLIB")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else { return Vec::new() };
    if let Some(mut stdin) = child.stdin.take() {
        // A neutral first line keeps a "# encoding" or "#!" of the template from acting.
        let _ = stdin.write_all(b"nil\n");
        let _ = stdin.write_all(code.as_bytes());
    }
    let Ok(done) = child.wait_with_output() else { return Vec::new() };
    if done.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&done.stderr);
    let found = text.lines().find_map(|l| {
        let rest = l.split_once("-:")?.1;
        let (n, message) = rest.split_once(':')?;
        Some((n.parse::<usize>().ok()?, message.trim().to_string()))
    });
    let Some((n, message)) = found else { return Vec::new() };
    let line = lines.get(n.saturating_sub(2)).or(lines.last()).copied().unwrap_or(0);
    let message = message.trim_start_matches("warning: ").trim_start_matches("syntax error, ").to_string();
    vec![(line, message)]
}
