//! Data files: Hiera YAML and metadata.json.

use crate::lint::{Options, Out, Severity};
use crate::parser::DefKind;
use crate::types::{Val, accepts_text};
use Severity::{Error, Warning};
use std::collections::HashSet;
use std::path::Path;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

/// A Hiera data file (not just any YAML).
pub fn is_hiera(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yaml" || e == "yml" || e == "eyaml")
        && (path.file_name().is_some_and(|n| n == "hiera.yaml") || path.components().any(|c| c.as_os_str() == "data" || c.as_os_str() == "hieradata"))
}

pub struct Entry {
    pub key: String,
    /// Bytes of the key in the file.
    pub start: usize,
    pub end: usize,
    pub value: Val,
    pub value_start: usize,
}

/// Value of a scalar, resolved as the Ruby of Hiera does (YAML 1.1).
fn scalar(text: &str, style: TScalarStyle) -> Val {
    if text.contains("%{") {
        return Val::Unknown;
    }
    if style != TScalarStyle::Plain {
        return Val::Str(text.into());
    }
    match text {
        "" | "~" | "null" | "Null" | "NULL" => Val::Undef,
        "true" | "True" | "TRUE" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Val::Bool(true),
        "false" | "False" | "FALSE" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => Val::Bool(false),
        // ":symbol" and dates match no type that can be checked.
        t if t.starts_with(':') => Val::Unknown,
        t => {
            if let Ok(i) = t.parse() {
                Val::Int(i)
            } else if t.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+' || c == '.') {
                t.parse().map(Val::Float).unwrap_or(Val::Unknown)
            } else {
                Val::Str(t.into())
            }
        }
    }
}

enum Frame {
    Seq(Vec<Val>),
    Map(Vec<(Val, Val)>, Option<Val>, HashSet<String>),
}

struct Reader<'a> {
    src: &'a str,
    lines: Vec<usize>,
    stack: Vec<Frame>,
    entries: Vec<Entry>,
    duplicates: Vec<(usize, usize, String)>,
    pending: Option<(String, usize, usize)>,
    value_start: usize,
}

impl Reader<'_> {
    fn offset(&self, m: Marker) -> usize {
        let start = self.lines.get(m.line().saturating_sub(1)).copied().unwrap_or(self.src.len());
        let line = &self.src[start..];
        start + line.char_indices().nth(m.col()).map_or(line.len(), |x| x.0)
    }

    fn put(&mut self, v: Val) {
        let top = self.stack.len() == 1;
        match self.stack.last_mut() {
            Some(Frame::Seq(a)) => a.push(v),
            Some(Frame::Map(pairs, key, _)) => match key.take() {
                None => *key = Some(v),
                Some(k) => {
                    if top {
                        if let Some((name, start, end)) = self.pending.take() {
                            self.entries.push(Entry { key: name, start, end, value: v.clone(), value_start: self.value_start });
                        }
                    }
                    pairs.push((k, v));
                }
            },
            None => {}
        }
    }
}

impl MarkedEventReceiver for Reader<'_> {
    fn on_event(&mut self, ev: Event, mark: Marker) {
        let at = self.offset(mark);
        let is_key = matches!(self.stack.last(), Some(Frame::Map(_, None, _)));
        if !is_key && self.stack.len() == 1 {
            self.value_start = at;
        }
        match ev {
            Event::Scalar(text, style, ..) => {
                if is_key {
                    let quote = usize::from(matches!(style, TScalarStyle::SingleQuoted | TScalarStyle::DoubleQuoted));
                    let (s, e) = (at + quote, (at + quote + text.len()).min(self.src.len()));
                    if let Some(Frame::Map(_, _, seen)) = self.stack.last_mut() {
                        if text != "<<" && !seen.insert(text.clone()) {
                            self.duplicates.push((s, e, text.clone()));
                        }
                    }
                    if self.stack.len() == 1 {
                        self.pending = Some((text.clone(), s, e));
                    }
                    self.put(Val::Str(text));
                } else {
                    self.put(scalar(&text, style));
                }
            }
            Event::Alias(_) => self.put(Val::Unknown),
            Event::SequenceStart(..) => self.stack.push(Frame::Seq(Vec::new())),
            Event::MappingStart(..) => self.stack.push(Frame::Map(Vec::new(), None, HashSet::new())),
            Event::SequenceEnd => {
                if let Some(Frame::Seq(a)) = self.stack.pop() {
                    self.put(Val::Array(a));
                }
            }
            Event::MappingEnd => {
                if let Some(Frame::Map(pairs, ..)) = self.stack.pop() {
                    self.put(Val::Hash(pairs));
                }
            }
            _ => {}
        }
    }
}

/// Is this word, written without quotes, still a string?
pub fn is_plain_string(word: &str) -> bool {
    !word.contains([':', '#', '{', '}', '[', ']', ',', '&', '*', '!', '|', '>', '%', '@']) && matches!(scalar(word, TScalarStyle::Plain), Val::Str(_))
}

/// Top-level keys, duplicate keys, or the error (position, message).
#[allow(clippy::type_complexity)]
pub fn parse_yaml(src: &str) -> Result<(Vec<Entry>, Vec<(usize, usize, String)>), (usize, String)> {
    let mut lines = vec![0];
    lines.extend(src.match_indices('\n').map(|x| x.0 + 1));
    let mut r = Reader { src, lines, stack: Vec::new(), entries: Vec::new(), duplicates: Vec::new(), pending: None, value_start: 0 };
    // A document nested too deep would overflow the stack of the parser.
    let deep = src.lines().any(|l| l.len() - l.trim_start_matches([' ', '[', '{', '-']).len() > 400);
    if deep {
        return Ok((Vec::new(), Vec::new()));
    }
    match Parser::new_from_str(src).load(&mut r, true) {
        Ok(()) => Ok((r.entries, r.duplicates)),
        Err(e) => {
            let at = r.offset(*e.marker());
            Err((at, e.info().to_string()))
        }
    }
}

pub fn lint_yaml(src: &str, o: &Options, out: &mut Out) {
    let (entries, duplicates) = match parse_yaml(src) {
        Ok(x) => x,
        Err((at, m)) => {
            out.push("syntax", Error, at, at + 1, format!("YAML invalide : {m}"));
            return;
        }
    };
    for (s, e, k) in duplicates {
        out.push(
            "hiera-duplicate-key",
            Warning,
            s,
            e,
            trf!("Duplicate key \"{k}\": only the last one counts", "Clé « {k} » en double : seule la dernière compte"),
        );
    }
    for entry in entries {
        let Some((class, param)) = entry.key.rsplit_once("::") else { continue };
        let Some(sym) = o.index.find(class, &[DefKind::Class]) else { continue };
        let Some(p) = sym.params.iter().find(|p| p.name == param) else {
            out.push(
                "hiera-unknown-key",
                Warning,
                entry.start,
                entry.end,
                trf!("Class {class} has no parameter ${param}", "La classe {class} n'a pas de paramètre ${param}"),
            );
            continue;
        };
        // A null value lets the default value apply.
        if matches!(entry.value, Val::Undef) && p.default.is_some() {
            continue;
        }
        if let Some(ty) = p.ty.as_deref().filter(|t| !accepts_text(t, &entry.value, o.index)) {
            let end = src[entry.value_start..].find('\n').map_or(src.len(), |n| entry.value_start + n);
            out.push("hiera-type-mismatch", Warning, entry.value_start, end, trf!("Expected type for {}: {ty}", "Type attendu pour {} : {ty}", entry.key));
        }
    }
}

pub fn lint_metadata(src: &str, out: &mut Out) {
    let value: serde_json::Value = match serde_json::from_str(src) {
        Ok(v) => v,
        Err(e) => {
            let start: usize = src.split_inclusive('\n').take(e.line().saturating_sub(1)).map(str::len).sum();
            let mut at = (start + e.column().saturating_sub(1)).min(src.len());
            while !src.is_char_boundary(at) {
                at -= 1;
            }
            out.push("syntax", Error, at, at + 1, format!("JSON invalide : {e}"));
            return;
        }
    };
    for field in ["name", "version"] {
        if value[field].as_str().is_none_or(str::is_empty) {
            out.push("metadata", Warning, 0, 1, trf!("Missing field \"{field}\"", "Champ « {field} » manquant"));
        }
    }
    let deps = &value["dependencies"];
    if !deps.is_null() && !deps.as_array().is_some_and(|a| a.iter().all(|d| d["name"].is_string())) {
        let at = src.find("\"dependencies\"").unwrap_or(0);
        out.push(
            "metadata",
            Warning,
            at,
            at + 1,
            tr!("\"dependencies\" must be a list of objects with \"name\"", "« dependencies » doit être une liste d'objets avec « name »"),
        );
    }
}
