//! Automatic fixes. Only rewrites that do not change the meaning of the
//! manifest are offered.

use crate::builtins::{FACTS, LEGACY_FACTS};
use crate::lint::{Diag, Options, Severity, lint};
use crate::parser::parse;

/// A replacement: (start, end, text).
pub type Edit = (usize, usize, String);

fn line_start(src: &str, at: usize) -> usize {
    src[..at].rfind('\n').map_or(0, |p| p + 1)
}

/// The fix of a finding, when a safe one exists.
pub fn fix_for(src: &str, d: &Diag) -> Option<Edit> {
    let (s, e) = (d.start, d.end);
    let text = src.get(s..e)?;
    let edit = |new: String| Some((s, e, new));
    match d.check {
        "trailing_whitespace" => edit(String::new()),
        "trailing_newline" => edit("\n".into()),
        "hard_tabs" => edit(text.replace('\t', "  ")),
        "double_quoted_strings" => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            (!body.contains(['\'', '\\', '$'])).then(|| (s, e, format!("'{body}'")))
        }
        "variables_not_enclosed" => edit(format!("${{{}}}", text.strip_prefix('$')?)),
        "unquoted_resource_title" | "unquoted_node_name" => edit(format!("'{text}'")),
        // "Debian" is a type: quoting it would change the meaning.
        "unquoted_string_in_case" => text.starts_with(|c: char| c.is_ascii_lowercase()).then(|| (s, e, format!("'{text}'"))),
        "unquoted_file_mode" | "file_mode" => {
            let digits = text.trim_matches(['\'', '"']);
            let octal = digits.bytes().all(|c| (b'0'..=b'7').contains(&c));
            (octal && (3..=4).contains(&digits.len())).then(|| (s, e, format!("'{digits:0>4}'")))
        }
        "space_before_arrow" => Some((s, s, " ".into())),
        "trailing_comma" => Some((e, e, ",".into())),
        "slash_comments" => Some((s, s + 2, "#".into())),
        "star_comments" => star_comment(src, s),
        "arrow_alignment" => align(src, s),
        "legacy_facts" => {
            if let Some(name) = text.strip_prefix('$') {
                let name = name.trim_start_matches("::");
                let new = LEGACY_FACTS.iter().find(|f| f.0 == name)?.1;
                edit(format!("$facts['{new}']"))
            } else {
                // The key in $facts['...'].
                let name = text.strip_prefix('\'')?.strip_suffix('\'')?;
                let new = LEGACY_FACTS.iter().find(|f| f.0 == name)?.1;
                edit(format!("'{new}'"))
            }
        }
        // Only for a known fact: "$::x" may also come from site.pp or an ENC.
        "top_scope_facts" => {
            let name = text.strip_prefix("$::")?;
            FACTS.contains(&name).then(|| (s, e, format!("$facts['{name}']")))
        }
        _ => None,
    }
}

fn star_comment(src: &str, s: usize) -> Option<Edit> {
    let end = s + 2 + src[s + 2..].find("*/")?;
    let after = src[end + 2..].split('\n').next().unwrap_or("");
    let before = &src[line_start(src, s)..s];
    if !after.trim().is_empty() || !before.trim().is_empty() {
        return None;
    }
    let lines: Vec<String> =
        src[s + 2..end].trim().lines().map(|l| format!("# {}", l.trim().trim_start_matches('*').trim_start()).trim_end().to_string()).collect();
    Some((s, end + 2, if lines.is_empty() { "#".into() } else { lines.join(&format!("\n{before}")) }))
}

/// Aligns the arrow on the column of the longest attribute of the block.
fn align(src: &str, arrow: usize) -> Option<Edit> {
    let col = |p: usize| src[line_start(src, p)..p].chars().count();
    let parsed = parse(src);
    let body = parsed.resources.iter().flat_map(|r| &r.bodies).find(|b| b.attrs.iter().any(|a| a.arrow == arrow))?;
    let max = body.attrs.iter().map(|a| col(a.start) + a.name.len() + 1).max()?;
    let attr = body.attrs.iter().find(|a| a.arrow == arrow)?;
    let from = attr.start + attr.name.len();
    let pad = max.checked_sub(col(from))?;
    src.get(from..arrow)?.trim().is_empty().then(|| (from, arrow, " ".repeat(pad.max(1))))
}

pub fn apply_edits(src: &str, edits: &mut [Edit]) -> (String, usize) {
    edits.sort_by_key(|e| (e.0, e.1));
    let mut out = String::with_capacity(src.len());
    let (mut pos, mut done, mut last) = (0, 0, None);
    for (s, e, new) in edits.iter() {
        if *s < pos || last == Some((*s, *e)) {
            continue;
        }
        out.push_str(&src[pos..*s]);
        out.push_str(new);
        pos = *e;
        last = Some((*s, *e));
        done += 1;
    }
    out.push_str(&src[pos..]);
    (out, done)
}

/// Applies the safe fixes until nothing changes. Returns the text and their number.
pub fn fix(src: &str, o: &Options, only: Option<&str>) -> (String, usize) {
    if o.path.is_some_and(|p| p.extension().is_some_and(|x| x != "pp")) {
        return (src.to_string(), 0);
    }
    let errors = |text: &str| lint(text, o).iter().filter(|d| d.severity == Severity::Error && d.check != "file_mode" && d.check != "hard_tabs").count();
    let mut text = src.to_string();
    let mut total = 0;
    for _ in 0..6 {
        let mut edits: Vec<Edit> = lint(&text, o).iter().filter(|d| only.is_none_or(|c| c == d.check)).filter_map(|d| fix_for(&text, d)).collect();
        let (next, n) = apply_edits(&text, &mut edits);
        // Safeguard: a fix must never introduce an error.
        let broke = parse(&text).error.is_none() && parse(&next).error.is_some();
        if n == 0 || next == text || broke || errors(&next) > errors(&text) {
            break;
        }
        text = next;
        total += n;
    }
    (text, total)
}
