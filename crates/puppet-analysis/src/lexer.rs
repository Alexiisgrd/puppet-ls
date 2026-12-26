//! Analyseur lexical Puppet, tolérant aux fichiers en cours de frappe.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Name,     // foo, foo::bar, ::foo
    TypeName, // String, Foo::Bar
    Var,      // $x, $facts, $::x
    SStr,     // '...'
    DStr,     // "..."
    Heredoc,
    Num,
    Regex,
    Op,
    Comment,
    Eof,
}

#[derive(Debug, Clone, Copy)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// Un blanc précède le jeton (`a [1]` n'est pas un accès).
    pub space: bool,
    /// Premier jeton de sa ligne.
    pub bol: bool,
    /// Chaîne, commentaire ou expression régulière non refermé(e).
    pub unterminated: bool,
}

impl Token {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
    pub fn is(&self, src: &str, s: &str) -> bool {
        matches!(self.kind, Kind::Op | Kind::Name) && self.text(src) == s
    }
}

const OPS: &[&str] = &[
    "<<|", "|>>", "<|", "|>", "->", "~>", "<-", "<~", "=>", "+>", "==", "!=", "=~", "!~", "<=",
    ">=", "<<", ">>", "+=", "-=", "@@", "=", "<", ">", "!", "+", "-", "*", "/", "%", "?", ":",
    ",", ";", ".", "|", "{", "}", "[", "]", "(", ")", "@",
];

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Fin d'un nom qualifié commençant à `i`.
fn qualified(b: &[u8], mut i: usize, hyphen: bool) -> usize {
    loop {
        while i < b.len() && (word(b[i]) || (hyphen && b[i] == b'-' && i + 1 < b.len() && word(b[i + 1]))) {
            i += 1;
        }
        if i + 2 < b.len() && b[i] == b':' && b[i + 1] == b':' && word(b[i + 2]) {
            i += 2;
        } else {
            return i;
        }
    }
}

/// Position après le guillemet fermant, en sautant les `${ ... }` imbriqués.
fn quoted(b: &[u8], mut i: usize, q: u8) -> (usize, bool) {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'$' if q == b'"' && depth == 0 && i + 1 < b.len() && b[i + 1] == b'{' => {
                depth = 1;
                i += 1;
            }
            b'{' if depth > 0 => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            c @ (b'\'' | b'"') if depth > 0 => {
                let (e, _) = quoted(b, i + 1, c);
                i = e;
                continue;
            }
            c if c == q && depth == 0 => return (i + 1, false),
            _ => {}
        }
        i += 1;
    }
    (b.len(), true)
}

fn regex_end(b: &[u8], mut i: usize) -> Option<usize> {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'/' => return Some(i + 1),
            b'\n' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

pub fn lex(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let (mut space, mut bol) = (false, true);
    // Heredocs ouverts sur la ligne courante : (indice du jeton, mot de fin).
    let mut pending: Vec<(usize, String)> = Vec::new();
    // Dernier jeton significatif, pour distinguer `/regex/` d'une division.
    let mut last: Option<(Kind, usize, usize)> = None;

    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            i += 1;
            for (idx, tag) in pending.drain(..) {
                let mut closed = false;
                while i < b.len() && !closed {
                    let e = src[i..].find('\n').map(|p| i + p).unwrap_or(b.len());
                    let l = src[i..e].trim();
                    let l = l.strip_prefix('|').unwrap_or(l).trim_start();
                    let l = l.strip_prefix('-').unwrap_or(l).trim();
                    closed = l == tag;
                    i = if e < b.len() { e + 1 } else { e };
                }
                out[idx].unterminated = !closed;
            }
            space = true;
            bol = true;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            space = true;
            continue;
        }
        let start = i;
        let mut unterminated = false;
        let ahead = [b.get(i + 1).copied().unwrap_or(0), b.get(i + 2).copied().unwrap_or(0)];
        let next = |k: usize| ahead[k - 1];
        let value_before = match last {
            Some((Kind::Op, s, e)) => matches!(&src[s..e], ")" | "]" | "}"),
            Some((Kind::Name, s, e)) => !matches!(&src[s..e], "node" | "and" | "or" | "in"),
            Some(_) => true,
            None => false,
        };
        let kind = if c == b'#' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            Kind::Comment
        } else if c == b'/' && next(1) == b'*' {
            match src[i + 2..].find("*/") {
                Some(p) => i += p + 4,
                None => {
                    i = b.len();
                    unterminated = true;
                }
            }
            Kind::Comment
        } else if c == b'/' && (bol || !value_before) && regex_end(b, i + 1).is_some() {
            i = regex_end(b, i + 1).unwrap();
            Kind::Regex
        } else if c == b'\'' || c == b'"' {
            let (e, u) = quoted(b, i + 1, c);
            i = e;
            unterminated = u;
            if c == b'"' { Kind::DStr } else { Kind::SStr }
        } else if c == b'@' && next(1) == b'(' {
            let e = src[i..].find(['\n', ')']).map(|p| i + p).unwrap_or(b.len());
            let spec = src[i + 2..e].split(['/', ':']).next().unwrap_or("").trim().trim_matches('"').trim();
            i = if e < b.len() && b[e] == b')' { e + 1 } else { e };
            pending.push((out.len(), spec.to_string()));
            Kind::Heredoc
        } else if c == b'$' {
            i += 1;
            if b[i..].starts_with(b"::") {
                i += 2;
            }
            i = qualified(b, i, false);
            Kind::Var
        } else if c.is_ascii_digit() {
            while i < b.len() && (word(b[i]) || (b[i] == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()))) {
                i += 1;
            }
            Kind::Num
        } else if word(c) || (c == b':' && next(1) == b':' && word(next(2))) {
            let first = if c == b':' { next(2) } else { c };
            if c == b':' {
                i += 2;
            }
            let upper = first.is_ascii_uppercase();
            i = qualified(b, i, !upper);
            if upper { Kind::TypeName } else { Kind::Name }
        } else {
            match OPS.iter().find(|o| b[i..].starts_with(o.as_bytes())) {
                Some(o) => i += o.len(),
                None => i += src[i..].chars().next().map_or(1, char::len_utf8),
            }
            Kind::Op
        };
        out.push(Token { kind, start, end: i, space, bol, unterminated });
        if kind != Kind::Comment {
            last = Some((kind, start, i));
            bol = false;
        }
        space = false;
    }
    for (idx, _) in pending {
        out[idx].unterminated = true;
    }
    out
}
