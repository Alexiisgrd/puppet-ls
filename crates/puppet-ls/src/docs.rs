//! Presentation of the symbols: signatures and documentation, in Markdown or text.
//! Completion, hover and signature help share this module.

use crate::builtins::Signature;
use crate::index::Symbol;
use crate::parser::DefKind;

/// A parameter as written in a signature.
pub fn builtin_param(p: &(String, String, String)) -> String {
    let (ty, name, mark) = p;
    let ty = shorten(ty, 40);
    match mark.as_str() {
        "?" => format!("{ty} ${name}?"),
        "*" => format!("{ty} *${name}"),
        "+" => format!("{ty} *${name}"),
        "&" => format!("{ty} &${name}"),
        "&?" => format!("{ty} &${name}?"),
        _ => format!("{ty} ${name}"),
    }
}

/// Names only, for the completion list: "(target, pattern, flags?)".
pub fn builtin_names(s: &Signature) -> String {
    let names: Vec<String> = s
        .params
        .iter()
        .map(|(_, name, mark)| match mark.as_str() {
            "?" | "&?" => format!("{name}?"),
            "*" | "+" => format!("*{name}"),
            "&" => format!("&{name}"),
            _ => name.clone(),
        })
        .collect();
    format!("({})", names.join(", "))
}

pub fn builtin_signature(name: &str, s: &Signature) -> String {
    let params: Vec<String> = s.params.iter().map(builtin_param).collect();
    let returns = s.returns.as_ref().map(|r| format!(" >> {r}")).unwrap_or_default();
    format!("function {name}({}){returns}", params.join(", "))
}

/// Cuts a text that is too long on a character boundary.
pub fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}...", text[..at].trim_end()),
        None => text.to_string(),
    }
}

/// puppet-strings documentation, split up.
#[derive(Default)]
pub struct Strings {
    pub summary: String,
    pub params: Vec<(String, String)>,
    pub returns: String,
    pub examples: Vec<(String, String)>,
}

pub fn parse_strings(doc: &str) -> Strings {
    enum At {
        Summary,
        Param,
        Returns,
        Example,
        Other,
    }
    let mut out = Strings::default();
    let mut at = At::Summary;
    for line in doc.lines() {
        let trimmed = line.trim_start();
        let tag = trimmed.strip_prefix('@').map(|t| t.split_once(char::is_whitespace).unwrap_or((t, "")));
        match tag {
            Some(("param", rest)) => {
                let (name, text) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
                out.params.push((name.to_string(), text.trim().to_string()));
                at = At::Param;
            }
            Some(("example", title)) => {
                out.examples.push((title.trim().to_string(), String::new()));
                at = At::Example;
            }
            Some(("return", rest)) => {
                out.returns = rest.trim().to_string();
                at = At::Returns;
            }
            Some(("summary", rest)) => {
                out.summary.push_str(rest.trim());
                out.summary.push('\n');
                at = At::Summary;
            }
            Some(_) => at = At::Other,
            None => match at {
                At::Summary => {
                    out.summary.push_str(line.trim_end());
                    out.summary.push('\n');
                }
                At::Param => {
                    if let Some(p) = out.params.last_mut() {
                        p.1.push('\n');
                        p.1.push_str(trimmed);
                    }
                }
                At::Returns => {
                    out.returns.push(' ');
                    out.returns.push_str(trimmed);
                }
                At::Example => {
                    if let Some(e) = out.examples.last_mut() {
                        e.1.push_str(line.strip_prefix("  ").unwrap_or(line));
                        e.1.push('\n');
                    }
                }
                At::Other => {}
            },
        }
    }
    out.summary = out.summary.trim().to_string();
    out.params.iter_mut().for_each(|p| p.1 = p.1.trim().to_string());
    out
}

/// Full signature of a symbol of the project, one parameter per line.
pub fn symbol_signature(s: &Symbol, returns: Option<&str>) -> String {
    let what = match s.kind {
        DefKind::Class => "class",
        DefKind::Define if s.native => tr!("native type", "type natif"),
        DefKind::Define => "define",
        DefKind::Function => "function",
        DefKind::Plan => "plan",
        DefKind::TypeAlias => "type",
        DefKind::Node => "node",
    };
    if let Some(alias) = &s.alias {
        return format!("type {} = {}", s.name, shorten(alias, 200));
    }
    let params: Vec<String> = s
        .params
        .iter()
        .take(30)
        .map(|p| {
            let ty = p.ty.as_ref().map(|t| format!("{} ", shorten(t, 50))).unwrap_or_default();
            let def = p.default.as_ref().map(|d| format!(" = {}", shorten(d, 40))).unwrap_or_default();
            format!("  {ty}${}{def}", p.name)
        })
        .collect();
    let mut out = format!("{what} {}", s.name);
    if !params.is_empty() {
        let more = s.params.len().saturating_sub(30);
        let more = if more > 0 { trf!("\n  # ... {more} more parameters", "\n  # … {more} autres paramètres") } else { String::new() };
        out.push_str(&format!(" (\n{}{more}\n)", params.join(",\n")));
    }
    if let Some(r) = returns {
        out.push_str(&format!(" >> {r}"));
    }
    out
}

/// Puts together signature, text, parameters and examples.
pub fn render(markdown: bool, code: &str, doc: &Strings) -> String {
    let fence = |c: &str| if markdown { format!("```puppet\n{}\n```", c.trim_end()) } else { c.trim_end().to_string() };
    let mut parts = vec![fence(code)];
    if markdown {
        parts.push("---".into());
    }
    if !doc.summary.is_empty() {
        parts.push(shorten(&doc.summary, 1200));
    }
    if !doc.params.is_empty() {
        let list: Vec<String> = doc
            .params
            .iter()
            .take(20)
            .map(|(n, d)| {
                let d = shorten(&d.replace('\n', " "), 160);
                if markdown { format!("- `${n}` — {d}") } else { format!("  ${n} : {d}") }
            })
            .collect();
        parts.push(format!("{}\n{}", if markdown { tr!("**Parameters**", "**Paramètres**") } else { tr!("Parameters:", "Paramètres :") }, list.join("\n")));
    }
    if !doc.returns.is_empty() {
        parts.push(format!("{} {}", if markdown { tr!("**Return**", "**Retour**") } else { tr!("Return:", "Retour :") }, doc.returns));
    }
    for (title, code) in doc.examples.iter().take(3) {
        let head = if title.is_empty() { tr!("Example", "Exemple").to_string() } else { trf!("Example: {title}", "Exemple : {title}") };
        parts.push(format!("{head}\n{}", fence(&shorten(code, 600))));
    }
    parts.join("\n\n")
}
