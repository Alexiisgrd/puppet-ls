//! LSP server (JSON-RPC on the standard input and output).

use crate::builtins::{self, Builtins};
use crate::complete::{self, ItemKind, capitalize};
use crate::docs;
use crate::index::{Index, Symbol};
use crate::lint::{self, Severity};
use crate::nav::{self, Key, Occ};
use crate::parser::{DefKind, parse};
use lsp_server::{Connection, ErrorCode, Message, Notification, Response};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Utf16,
    Bytes,
}

struct State {
    docs: HashMap<String, String>,
    index: Index,
    builtins: Builtins,
    encoding: Encoding,
    snippets: bool,
    /// The client can show Markdown (completion documentation, hover).
    markdown_docs: bool,
    markdown_hover: bool,
    lint: bool,
    disabled: HashSet<String>,
    scanned: Instant,
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

fn is_yaml(uri: &str) -> bool {
    [".yaml", ".yml", ".eyaml"].iter().any(|x| uri.ends_with(x))
}

fn capitalize_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

pub fn path_to_uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

fn position(src: &str, offset: usize, enc: Encoding) -> Value {
    let mut offset = offset.min(src.len());
    while !src.is_char_boundary(offset) {
        offset -= 1;
    }
    let head = &src[..offset];
    let line = head.matches('\n').count();
    let col = &head[head.rfind('\n').map_or(0, |p| p + 1)..];
    let character = if enc == Encoding::Bytes { col.len() } else { col.encode_utf16().count() };
    json!({"line": line, "character": character})
}

fn offset(src: &str, pos: &Value, enc: Encoding) -> usize {
    let line = pos["line"].as_u64().unwrap_or(0) as usize;
    let want = pos["character"].as_u64().unwrap_or(0) as usize;
    let start: usize = src.split_inclusive('\n').take(line).map(str::len).sum();
    if start >= src.len() {
        return src.len();
    }
    let text = src[start..].split('\n').next().unwrap_or("").trim_end_matches('\r');
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= want {
            return start + i;
        }
        units += if enc == Encoding::Bytes { c.len_utf8() } else { c.len_utf16() };
    }
    start + text.len()
}

fn range(src: &str, a: usize, b: usize, enc: Encoding) -> Value {
    json!({"start": position(src, a, enc), "end": position(src, b, enc)})
}

impl State {
    fn rescan(&mut self) {
        if self.scanned.elapsed() > Duration::from_secs(5) {
            self.index.refresh();
            self.scanned = Instant::now();
        }
    }

    fn diagnostics(&self, uri: &str) -> Value {
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        if !self.lint {
            return json!([]);
        }
        let path = uri_to_path(uri);
        let mut disabled = self.disabled.clone();
        if let Some(dir) = path.as_deref().and_then(Path::parent) {
            disabled.extend(lint::rc_disabled(dir));
        }
        let opts = lint::Options { builtins: &self.builtins, index: &self.index, path: path.as_deref(), disabled: &disabled };
        lint::lint(src, &opts)
            .iter()
            .map(|d| {
                let severity = match d.severity {
                    Severity::Error => 1,
                    Severity::Warning => 2,
                    Severity::Info => 3,
                    Severity::Hint => 4,
                };
                json!({
                    "range": range(src, d.start, d.end.max(d.start), self.encoding),
                    "severity": severity,
                    "source": "puppet-ls",
                    "code": d.check,
                    "message": format!("{} [{}]", d.message, d.check),
                })
            })
            .collect()
    }

    fn completion(&mut self, params: &Value) -> Value {
        self.rescan();
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        let cursor = offset(src, &params["position"], self.encoding);
        if is_yaml(uri) {
            return self.hiera_completion(src, cursor);
        }
        if uri.ends_with(".json") {
            return json!([]);
        }
        if uri.ends_with(".erb") {
            return self.erb_completion(uri, src, cursor);
        }
        // In an EPP template, only the code of the tags is completed.
        let masked;
        let mut extra = Vec::new();
        let src = if uri.ends_with(".epp") {
            if !crate::erb::parse_erb(src).in_code(cursor) {
                return json!([]);
            }
            let typed = src[..cursor].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next().unwrap_or("");
            let from = cursor - typed.len();
            if src[..from].ends_with('$') || src[..from].ends_with("${") {
                for p in crate::epp::parse_epp(src).params.iter().flatten().filter(|p| p.name.starts_with(typed)) {
                    let dollar = usize::from(src[..from].ends_with('$'));
                    let word = format!("{}{}", &"$"[..dollar], p.name);
                    extra.push(self.item(src, from - dollar, cursor, &word, 6, tr!("template parameter", "paramètre du gabarit")));
                }
            }
            masked = crate::epp::mask(src).0;
            &masked
        } else {
            src
        };
        let req = complete::Request { src, cursor, builtins: &self.builtins, index: &self.index };
        let items: Vec<Value> = complete::complete(&req)
            .into_iter()
            .take(200)
            .enumerate()
            .flat_map(|(n, it)| {
                let kind = match it.kind {
                    ItemKind::Keyword => 14,
                    ItemKind::Class => 7,
                    ItemKind::Resource => 22,
                    ItemKind::Function => 3,
                    ItemKind::Variable => 6,
                    ItemKind::Param => 10,
                    ItemKind::Value => 12,
                    ItemKind::Type => 25,
                };
                let mut edit = it.word.clone();
                let about = self.about(&it);
                let mut v = json!({
                    "label": it.word,
                    "kind": kind,
                    "detail": if it.prefix.is_some() { it.full.clone() } else { it.detail.clone() },
                    "documentation": self.markup(self.markdown_docs, about.as_ref().map_or(it.doc.trim(), |a| a.doc.as_str())),
                    "sortText": format!("{n:05}b"),
                    "filterText": it.word,
                });
                if let (true, Some(s)) = (self.snippets, &it.snippet) {
                    edit = s.clone();
                    v["insertTextFormat"] = json!(2);
                }
                v["insertText"] = json!(edit);
                v["textEdit"] = json!({"range": range(src, it.start, cursor, self.encoding), "newText": edit});
                if let Some((at, text)) = &it.prefix {
                    v["additionalTextEdits"] = json!([{"range": range(src, *at, *at, self.encoding), "newText": text}]);
                }
                let Some(about) = about else { return vec![v] };
                if !about.names.is_empty() {
                    v["labelDetails"] = json!({"detail": about.names});
                }
                // Like modern servers: the same function also exists as a skeleton.
                match about.snippet.filter(|_| self.snippets) {
                    Some(body) => {
                        let mut snip = v.clone();
                        snip["kind"] = json!(15);
                        snip["sortText"] = json!(format!("{n:05}a"));
                        snip["insertTextFormat"] = json!(2);
                        snip["insertText"] = json!(body);
                        snip["textEdit"]["newText"] = json!(body);
                        vec![snip, v]
                    }
                    None => vec![v],
                }
            })
            .collect();
        // A template parameter is also seen as a local variable: a single item.
        let known: Vec<Value> = extra.iter().map(|i: &Value| i["label"].clone()).collect();
        extra.extend(items.into_iter().filter(|i| !known.contains(&i["label"])));
        json!({"isIncomplete": true, "items": extra})
    }

    fn markup(&self, markdown: bool, text: &str) -> Value {
        if markdown && !text.is_empty() { json!({"kind": "markdown", "value": text}) } else { json!(text) }
    }

    /// Signature, documentation and skeleton of a callable item.
    fn about(&self, it: &complete::Item) -> Option<About> {
        let md = self.markdown_docs;
        let snippet_call = |name: &str, required: &[&str]| {
            let args: Vec<String> = required.iter().enumerate().map(|(i, p)| format!("${{{}:{p}}}", i + 1)).collect();
            if args.is_empty() { format!("{name}(${{1}})$0") } else { format!("{name}({})$0", args.join(", ")) }
        };
        let snippet_resource = |name: &str, required: &[&str]| {
            let attrs: String = required.iter().enumerate().map(|(i, p)| format!("  {p} => ${{{}}},\n", i + 2)).collect();
            format!("{name} {{ '${{1:titre}}':\n{}{}}}", attrs, if attrs.is_empty() { "  $0\n" } else { "" })
        };
        let required = |s: &Symbol| -> Vec<String> {
            s.params.iter().filter(|p| p.default.is_none() && !p.ty.as_deref().is_some_and(|t| t.starts_with("Optional"))).map(|p| p.name.clone()).collect()
        };
        let names = |s: &Symbol| {
            format!("({})", s.params.iter().take(6).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ") + if s.params.len() > 6 { ", ..." } else { "" })
        };
        let kind = match it.kind {
            ItemKind::Function => DefKind::Function,
            ItemKind::Resource => DefKind::Define,
            ItemKind::Class => DefKind::Class,
            _ => return None,
        };
        let name = it.full.as_str();
        if let Some(s) = self.index.find(name, &[kind]) {
            let returns = (kind == DefKind::Function).then(|| self.return_type(s)).flatten();
            let doc = docs::render(md, &docs::symbol_signature(s, returns.as_deref()), &docs::parse_strings(&s.doc));
            let req = required(s);
            let req: Vec<&str> = req.iter().map(String::as_str).collect();
            let snippet = match kind {
                DefKind::Function => Some(snippet_call(&it.word, &req)),
                DefKind::Define => Some(snippet_resource(&it.word, &req)),
                _ => None,
            };
            return Some(About { names: names(s), doc, snippet });
        }
        if kind == DefKind::Function {
            let summary = docs::parse_strings(self.builtins.functions.get(name)?);
            let Some(sigs) = self.builtins.signatures.get(name) else {
                return Some(About {
                    names: String::new(),
                    doc: docs::render(md, &format!("function {name}()"), &summary),
                    snippet: Some(snippet_call(name, &[])),
                });
            };
            let code: Vec<String> = sigs.iter().take(6).map(|s| docs::builtin_signature(name, s)).collect();
            let first = &sigs[0];
            let req: Vec<&str> = first.params.iter().filter(|p| p.2.is_empty()).map(|p| p.1.as_str()).collect();
            return Some(About {
                names: docs::builtin_names(first),
                doc: docs::render(md, &code.join("\n"), &summary),
                snippet: Some(snippet_call(name, &req)),
            });
        }
        let t = self.builtins.types.get(name)?;
        let summary = docs::parse_strings(&t.doc);
        let snippet = Some(format!("{name} {{ '${{1:titre}}':\n  $0\n}}"));
        Some(About { names: String::new(), doc: docs::render(md, &format!("type natif {name}"), &summary), snippet })
    }

    fn item(&self, src: &str, from: usize, to: usize, word: &str, kind: u8, detail: &str) -> Value {
        json!({"label": word, "kind": kind, "detail": detail, "filterText": word, "insertText": word,
               "textEdit": {"range": range(src, from, to, self.encoding), "newText": word}})
    }

    /// Variables of the calling classes after "@", qualified names in scope['.
    fn erb_completion(&self, uri: &str, src: &str, cursor: usize) -> Value {
        if !crate::erb::parse_erb(src).in_code(cursor) {
            return json!([]);
        }
        let typed = src[..cursor].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).next().unwrap_or("");
        let from = cursor - typed.len();
        let mut words: Vec<(String, String)> = Vec::new();
        if src[..from].ends_with('@') {
            let callers = uri_to_path(uri).map(|p| self.index.callers(&p)).unwrap_or_default();
            for c in callers {
                words.extend(c.vars.iter().map(|v| (v.clone(), c.owner.clone())));
            }
        } else if src[..from].ends_with("scope['") || src[..from].ends_with("scope[\"") || src[..from].ends_with("lookupvar('") {
            for s in self.index.symbols().filter(|s| s.kind == DefKind::Class) {
                words.extend(s.params.iter().map(|p| (format!("{}::{}", s.name, p.name), s.name.clone())));
            }
        }
        words.sort();
        words.dedup_by(|a, b| a.0 == b.0);
        let leaf = typed.rfind("::").map_or(0, |p| p + 2);
        let items: Vec<Value> =
            words.iter().filter(|w| w.0.starts_with(typed)).take(300).map(|(w, d)| self.item(src, from + leaf, cursor, &w[leaf..], 6, d)).collect();
        json!({"isIncomplete": true, "items": items})
    }

    fn highlight(&self, params: &Value) -> Value {
        let Some((path, src, occ)) = self.target(params) else { return json!([]) };
        self.occurrences(&path, &src)
            .iter()
            .filter(|o| o.key == occ.key)
            .map(|o| json!({"range": range(&src, o.s, o.e, self.encoding), "kind": if o.def { 3 } else { 2 }}))
            .collect()
    }

    /// Signature of the function whose arguments are being written.
    fn signature(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return Value::Null };
        let cursor = offset(src, &params["position"], self.encoding);
        let toks: Vec<_> = crate::lexer::lex(&src[..cursor]);
        let (mut depth, mut commas, mut open) = (0i32, 0usize, None);
        for (i, t) in toks.iter().enumerate().rev() {
            match &src[t.start..t.end] {
                ")" | "]" | "}" => depth += 1,
                "(" if depth == 0 => {
                    open = Some(i);
                    break;
                }
                "(" | "[" | "{" => depth -= 1,
                "," if depth == 0 => commas += 1,
                _ => {}
            }
        }
        let Some(name) = open.and_then(|i| i.checked_sub(1)).map(|i| &src[toks[i].start..toks[i].end]) else { return Value::Null };
        // (list of parameters, last one repeated, documentation) for each form.
        let mut forms: Vec<(Vec<String>, bool)> = Vec::new();
        let doc: String = if let Some(sym) = self.index.find(name, &[DefKind::Function]) {
            if sym.params.is_empty() {
                forms.extend(sym.sigs.iter().map(|s| (s.iter().map(|p| p.0.clone()).collect(), false)));
            } else {
                forms.push((sym.params.iter().map(|p| format!("{} ${}", p.ty.as_deref().unwrap_or("Any"), p.name)).collect(), false));
            }
            docs::parse_strings(&sym.doc).summary
        } else if let Some(doc) = self.builtins.functions.get(name) {
            for s in self.builtins.signatures.get(name).into_iter().flatten() {
                let repeated = s.params.iter().any(|p| matches!(p.2.as_str(), "*" | "+"));
                forms.push((s.params.iter().filter(|p| !p.2.starts_with('&')).map(docs::builtin_param).collect(), repeated));
            }
            docs::parse_strings(doc).summary
        } else {
            return Value::Null;
        };
        if forms.is_empty() {
            forms.push((Vec::new(), false));
        }
        let active = forms.iter().position(|(p, repeated)| p.len() > commas || *repeated).unwrap_or(0);
        let index = commas.min(forms[active].0.len().saturating_sub(1));
        let signatures: Vec<Value> = forms
            .iter()
            .map(|(labels, _)| {
                let parameters: Vec<Value> = labels.iter().map(|l| json!({"label": l})).collect();
                json!({"label": format!("{name}({})", labels.join(", ")), "documentation": self.markup(self.markdown_docs, &docs::shorten(&doc, 600)), "parameters": parameters})
            })
            .collect();
        json!({"signatures": signatures, "activeSignature": active, "activeParameter": index})
    }

    fn with_options<T>(&self, uri: &str, f: impl FnOnce(&lint::Options) -> T) -> T {
        let path = uri_to_path(uri);
        let mut disabled = self.disabled.clone();
        if let Some(dir) = path.as_deref().and_then(Path::parent) {
            disabled.extend(lint::rc_disabled(dir));
        }
        f(&lint::Options { builtins: &self.builtins, index: &self.index, path: path.as_deref(), disabled: &disabled })
    }

    fn whole(&self, src: &str, new: String) -> Value {
        json!({"range": range(src, 0, src.len(), self.encoding), "newText": new})
    }

    /// Foldable blocks: braces, brackets, parentheses and runs of comments.
    fn folding(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        let newlines: Vec<usize> = src.match_indices('\n').map(|m| m.0).collect();
        let line = |at: usize| newlines.partition_point(|&n| n < at);
        let mut open: Vec<usize> = Vec::new();
        let mut out = Vec::new();
        let mut comments: Option<(usize, usize)> = None;
        let flush = |c: &mut Option<(usize, usize)>, out: &mut Vec<Value>| {
            if let Some((a, b)) = c.take().filter(|(a, b)| b > a) {
                out.push(json!({"startLine": a, "endLine": b, "kind": "comment"}));
            }
        };
        for t in crate::lexer::lex(src) {
            if t.kind == crate::lexer::Kind::Comment && t.bol {
                let l = line(t.start);
                match &mut comments {
                    Some(c) if c.1 + 1 == l => c.1 = l,
                    _ => {
                        flush(&mut comments, &mut out);
                        comments = Some((l, l));
                    }
                }
                continue;
            }
            match t.text(src) {
                "{" | "[" | "(" => open.push(line(t.start)),
                "}" | "]" | ")" => {
                    if let Some(a) = open.pop() {
                        let b = line(t.start);
                        if b > a + 1 {
                            out.push(json!({"startLine": a, "endLine": b - 1}));
                        }
                    }
                }
                _ => {}
            }
        }
        flush(&mut comments, &mut out);
        Value::Array(out)
    }

    /// After "=>": aligns the arrows of the neighbouring attributes, touching nothing else.
    fn align_arrows(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        let lines: Vec<&str> = src.split('\n').collect();
        let at = params["position"]["line"].as_u64().unwrap_or(0) as usize;
        // (indentation, end of the name, position of the arrow) of a line "name => ...".
        let arrow = |l: &str| -> Option<(usize, usize, usize)> {
            let indent = l.len() - l.trim_start().len();
            let name = l[indent..].split(|c: char| c.is_whitespace() || c == '=').next()?;
            let end = indent + name.len();
            let gap = l[end..].len() - l[end..].trim_start().len();
            (!name.is_empty() && l[end + gap..].starts_with("=>")).then_some((indent, end, end + gap))
        };
        let Some((indent, ..)) = lines.get(at).and_then(|l| arrow(l)) else { return json!([]) };
        let same = |i: usize| lines.get(i).and_then(|l| arrow(l)).filter(|a| a.0 == indent);
        let first = (0..=at).rev().take_while(|&i| same(i).is_some()).last().unwrap_or(at);
        let block: Vec<(usize, (usize, usize, usize))> = (first..lines.len()).map_while(|i| same(i).map(|a| (i, a))).collect();
        let width = block.iter().map(|(i, a)| lines[*i][..a.1].chars().count()).max().unwrap_or(0);
        block
            .iter()
            .filter_map(|(i, (_, end, pos))| {
                let l = lines[*i];
                let spaces = width + 1 - l[..*end].chars().count();
                if pos - end == spaces && l[*end..*pos].bytes().all(|b| b == b' ') {
                    return None;
                }
                let start: usize = lines[..*i].iter().map(|l| l.len() + 1).sum();
                Some(json!({"range": range(src, start + end, start + pos, self.encoding), "newText": " ".repeat(spaces)}))
            })
            .collect()
    }

    /// "puppet/fixDiagnosticErrors" request of the existing OpenVox clients.
    fn fix_document(&self, params: &Value) -> Value {
        let uri = params["documentUri"].as_str().unwrap_or("");
        let edits = self.formatting(&json!({"textDocument": {"uri": uri}}));
        let count = edits.as_array().map_or(0, Vec::len);
        let content = edits[0]["newText"].clone();
        let content = if content.is_null() && params["alwaysReturnContent"] == true { json!(self.docs.get(uri)) } else { content };
        json!({"documentUri": uri, "fixesApplied": count, "newContent": content})
    }

    fn formatting(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        let (new, n) = self.with_options(uri, |o| crate::fix::fix(src, o, None));
        if n == 0 { json!([]) } else { json!([self.whole(src, new)]) }
    }

    fn code_actions(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        if uri_to_path(uri).is_none_or(|p| p.extension().is_some_and(|x| x != "pp")) {
            return json!([]);
        }
        let first = params["range"]["start"]["line"].as_u64().unwrap_or(0);
        let last = params["range"]["end"]["line"].as_u64().unwrap_or(first);
        self.with_options(uri, |o| {
            let mut actions = Vec::new();
            for d in lint::lint(src, o) {
                let line = src[..d.start.min(src.len())].matches('\n').count() as u64;
                if line < first || line > last {
                    continue;
                }
                if let Some((s, e, new)) = crate::fix::fix_for(src, &d) {
                    let changes = json!({uri: [{"range": range(src, s, e, self.encoding), "newText": new}]});
                    actions.push(json!({"title": trf!("Fix: {}", "Corriger : {}", d.message), "kind": "quickfix", "edit": {"changes": changes}}));
                }
            }
            let (new, n) = crate::fix::fix(src, o, None);
            if n > 0 {
                let changes = json!({uri: [self.whole(src, new)]});
                actions.push(json!({"title": trf!("Fix the whole file ({n} fixes)", "Corriger tout le fichier ({n} corrections)"), "kind": "source.fixAll", "edit": {"changes": changes}}));
            }
            actions.into()
        })
    }

    /// Word (qualified name or variable) under the cursor.
    fn word_at(&self, params: &Value) -> Option<(String, String, usize, usize)> {
        let uri = params["textDocument"]["uri"].as_str()?;
        let src = self.docs.get(uri)?;
        let at = offset(src, &params["position"], self.encoding);
        let b = src.as_bytes();
        let part = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b':';
        let mut s = at;
        while s > 0 && part(b[s - 1]) {
            s -= 1;
        }
        let mut e = at;
        while e < b.len() && part(b[e]) {
            e += 1;
        }
        if s > 0 && b[s - 1] == b'$' {
            s -= 1;
        }
        let w = src[s..e].trim_end_matches(':');
        let w = if w.starts_with("::") { w } else { w.trim_start_matches(':') };
        let s = src[s..e].find(w).map_or(s, |p| s + p);
        (!w.is_empty()).then(|| (uri.to_string(), w.to_string(), s, s + w.len()))
    }

    fn lookup(&self, word: &str) -> Option<&Symbol> {
        use DefKind::*;
        let upper = word.starts_with(|c: char| c.is_ascii_uppercase());
        let kinds: &[DefKind] = if upper { &[TypeAlias, Define, Class] } else { &[Class, Define, Function, TypeAlias] };
        self.index.find(word, kinds)
    }

    /// Content of a file: the version open in the editor, else the disk.
    fn text(&self, path: &Path) -> Option<String> {
        self.docs.iter().find(|(u, _)| uri_to_path(u).as_deref() == Some(path)).map(|(_, t)| t.clone()).or_else(|| std::fs::read_to_string(path).ok())
    }

    fn occurrences(&self, path: &Path, text: &str) -> Vec<Occ> {
        nav::occurrences(path, text, &self.index, &self.builtins)
    }

    /// Occurrence under the cursor: (file, text, occurrence).
    fn target(&self, params: &Value) -> Option<(PathBuf, String, Occ)> {
        let uri = params["textDocument"]["uri"].as_str()?;
        let src = self.docs.get(uri)?.clone();
        let path = uri_to_path(uri)?;
        let at = offset(&src, &params["position"], self.encoding);
        let mut all = self.occurrences(&path, &src);
        let mut i = (0..all.len()).filter(|&i| all[i].s <= at && at <= all[i].e).min_by_key(|&i| all[i].e - all[i].s)?;
        // In a Hiera key, the whole "class::param" means the parameter.
        if is_yaml(uri) && matches!(all[i].key, Key::Class(_)) {
            i = all.iter().position(|o| o.s == all[i].e + 2 && matches!(o.key, Key::Member(..))).unwrap_or(i);
        }
        let occ = all.swap_remove(i);
        Some((path, src, occ))
    }

    /// All the occurrences of a name in the project: (file, text, ranges).
    fn everywhere(&self, key: &Key, origin: &Path) -> Vec<(PathBuf, String, Vec<Occ>)> {
        let mut files = match key {
            // A local variable does not leave its file, except the keys given to epp().
            Key::Local(p, ..) if p.extension().is_none_or(|x| x != "epp") => vec![p.clone()],
            _ => nav::workspace_files(&self.index),
        };
        if !files.iter().any(|f| f == origin) {
            files.push(origin.to_path_buf());
        }
        let needle = match key {
            Key::Member(_, n) | Key::Local(_, _, n) | Key::Resource(_, n) => n.clone(),
            Key::Class(n) | Key::Function(n) | Key::TypeAlias(n) => n.rsplit("::").next().unwrap_or(n).to_string(),
            Key::File(_) => String::new(),
        };
        files
            .into_iter()
            .filter_map(|f| {
                let text = self.text(&f)?;
                // Types are written with capitals in references.
                if !text.to_lowercase().contains(&needle.to_lowercase()) {
                    return None;
                }
                let found: Vec<Occ> = self.occurrences(&f, &text).into_iter().filter(|o| o.key == *key).collect();
                (!found.is_empty()).then_some((f, text, found))
            })
            .collect()
    }

    fn location(&self, path: &Path, text: &str, s: usize, e: usize) -> Value {
        json!({"uri": path_to_uri(path), "range": range(text, s, e, self.encoding)})
    }

    fn definition(&self, params: &Value) -> Value {
        let Some((path, _, occ)) = self.target(params) else { return self.definition_by_word(params) };
        let defs = |file: &Path| -> Option<Value> {
            let text = self.text(file)?;
            let o = self.occurrences(file, &text).into_iter().find(|o| o.def && o.key == occ.key)?;
            Some(self.location(file, &text, o.s, o.e))
        };
        let found = match &occ.key {
            Key::File(p) => Some(json!({"uri": path_to_uri(p), "range": range("", 0, 0, self.encoding)})),
            Key::Local(p, ..) => defs(p),
            Key::Member(class, _) => self.index.find(class, &[DefKind::Class, DefKind::Define]).and_then(|s| defs(&s.path)),
            Key::Class(n) => self.symbol_location(n, &[DefKind::Class, DefKind::Define]),
            Key::Function(n) => self.symbol_location(n, &[DefKind::Function]),
            Key::TypeAlias(n) => self.symbol_location(n, &[DefKind::TypeAlias]),
            Key::Resource(..) => {
                defs(&path).or_else(|| nav::workspace_files(&self.index).iter().filter(|f| f.extension().is_some_and(|x| x == "pp")).find_map(|f| defs(f)))
            }
        };
        found.unwrap_or_else(|| self.definition_by_word(params))
    }

    fn symbol_location(&self, name: &str, kinds: &[DefKind]) -> Option<Value> {
        let sym = self.index.find(name, kinds)?;
        let text = self.text(&sym.path)?;
        let at = sym.offset.min(text.len());
        Some(self.location(&sym.path, &text, at, at))
    }

    fn references(&self, params: &Value) -> Value {
        let Some((path, _, occ)) = self.target(params) else { return json!([]) };
        let declarations = params["context"]["includeDeclaration"] != false;
        self.everywhere(&occ.key, &path)
            .iter()
            .flat_map(|(f, text, found)| found.iter().filter(|o| declarations || !o.def).map(|o| self.location(f, text, o.s, o.e)))
            .collect()
    }

    /// Only names written by the user and declared somewhere can be renamed.
    fn renamable(&self, key: &Key, path: &Path) -> bool {
        match key {
            Key::File(_) | Key::Resource(..) => false,
            Key::Class(n) => self.index.find(n, &[DefKind::Class, DefKind::Define]).is_some_and(|s| !s.native),
            Key::Function(n) => self.index.find(n, &[DefKind::Function]).is_some_and(|s| !s.native),
            Key::TypeAlias(n) => self.index.find(n, &[DefKind::TypeAlias]).is_some(),
            Key::Member(..) | Key::Local(..) => self.everywhere(key, path).iter().any(|f| f.2.iter().any(|o| o.def)),
        }
    }

    fn prepare_rename(&self, params: &Value) -> Value {
        match self.target(params) {
            Some((path, src, occ)) if self.renamable(&occ.key, &path) => range(&src, occ.s, occ.e, self.encoding),
            _ => Value::Null,
        }
    }

    fn rename(&self, params: &Value) -> Result<Value, String> {
        let Some((path, _, occ)) = self.target(params) else { return Ok(Value::Null) };
        let new = params["newName"].as_str().unwrap_or("").trim_start_matches('$');
        let valid = !new.is_empty()
            && new.split("::").all(|p| {
                p.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            });
        if !valid || !self.renamable(&occ.key, &path) {
            return Ok(Value::Null);
        }
        let mut changes = serde_json::Map::new();
        for (f, text, found) in self.everywhere(&occ.key, &path) {
            // An "@x" of a shared template also means the variable of another class.
            if f.extension().is_some_and(|x| x == "erb") {
                let all = self.occurrences(&f, &text);
                if found.iter().any(|o| all.iter().any(|a| a.s == o.s && a.key != o.key)) {
                    return Err(trf!(
                        "renaming refused: the template {} is shared by several classes",
                        "renommage refusé : le gabarit {} est partagé entre plusieurs classes",
                        f.display()
                    ));
                }
            }
            let edits: Vec<Value> = found
                .iter()
                .map(|o| {
                    // "Apache::Vhost" keeps its capitals.
                    let old = &text[o.s..o.e];
                    let new = if old.starts_with(|c: char| c.is_ascii_uppercase()) {
                        new.split("::").map(capitalize_first).collect::<Vec<_>>().join("::")
                    } else {
                        new.to_string()
                    };
                    json!({"range": range(&text, o.s, o.e, self.encoding), "newText": new})
                })
                .collect();
            changes.insert(path_to_uri(&f), edits.into());
        }
        Ok(json!({"changes": changes}))
    }

    fn workspace_symbols(&self, params: &Value) -> Value {
        let query = params["query"].as_str().unwrap_or("").to_lowercase();
        let mut texts: HashMap<&Path, Option<String>> = HashMap::new();
        self.index
            .symbols()
            .filter(|s| s.name.to_lowercase().contains(&query))
            .take(500)
            .filter_map(|s| {
                let text = texts.entry(&s.path).or_insert_with(|| self.text(&s.path)).as_deref()?;
                let at = s.offset.min(text.len());
                let kind = match s.kind {
                    DefKind::Function => 12,
                    DefKind::TypeAlias => 26,
                    _ => 5,
                };
                Some(json!({"name": s.name, "kind": kind, "location": self.location(&s.path, text, at, at)}))
            })
            .collect()
    }

    /// "class::parameter" keys offered in the Hiera data.
    fn hiera_completion(&self, src: &str, cursor: usize) -> Value {
        let start = src[..cursor].rfind('\n').map_or(0, |p| p + 1);
        let typed = src[start..cursor].trim_start_matches(['"', '\'']);
        if src[start..cursor].starts_with([' ', '\t', '#']) {
            return json!([]);
        }
        // After "key:", the possible values of an Enum or a Boolean.
        if let Some((key, value)) = typed.split_once(": ") {
            let key = key.trim_end_matches(['"', '\'']);
            let ty = key
                .rsplit_once("::")
                .and_then(|(c, n)| self.index.find(c, &[DefKind::Class])?.params.iter().find(|p| p.name == n)?.ty.clone())
                .unwrap_or_default();
            let values: Vec<String> = if ty.contains("Boolean") {
                vec!["true".into(), "false".into()]
            } else if let Some(list) = ty.split_once("Enum[").and_then(|x| x.1.split_once(']')) {
                list.0.split(',').map(|v| v.trim().trim_matches(['\'', '"']).to_string()).collect()
            } else {
                Vec::new()
            };
            // A bare "on" would be a boolean in YAML: the needed quotes are added.
            let typed = value.trim_start_matches(['"', '\'']);
            let quoted = typed.len() < value.len();
            let from = cursor - typed.len();
            let boolean = ty.contains("Boolean");
            let items: Vec<Value> = values
                .iter()
                .filter(|v| v.starts_with(typed))
                .map(|v| {
                    let word = if quoted || boolean || crate::data::is_plain_string(v) { v.clone() } else { format!("'{v}'") };
                    self.item(src, from, cursor, &word, 12, &ty)
                })
                .collect();
            return json!({"isIncomplete": true, "items": items});
        }
        let leaf = typed.rfind("::").map_or(0, |p| p + 2);
        let from = cursor - typed.len() + leaf;
        let mut items: Vec<Value> = self
            .index
            .symbols()
            .filter(|s| s.kind == DefKind::Class)
            .flat_map(|s| s.params.iter().map(move |p| (format!("{}::{}", s.name, p.name), p.ty.clone().unwrap_or_default())))
            .filter(|(k, _)| k.starts_with(typed))
            .map(|(k, ty)| {
                let rest = &k[leaf..];
                json!({"label": rest, "kind": 10, "detail": format!("{k} : {ty}"), "sortText": k, "filterText": rest, "insertText": format!("{rest}: "),
                       "textEdit": {"range": range(src, from, cursor, self.encoding), "newText": format!("{rest}: ")}})
            })
            .collect();
        items.sort_by_key(|i| i["sortText"].as_str().map(String::from));
        items.truncate(500);
        json!({"isIncomplete": true, "items": items})
    }

    /// Variable of a template or Hiera key: the parameter meant is described.
    fn hover_member(&self, params: &Value) -> Option<Value> {
        let uri = params["textDocument"]["uri"].as_str()?;
        if !(is_yaml(uri) || uri.ends_with(".erb")) {
            return None;
        }
        let (_, src, occ) = self.target(params)?;
        let Key::Member(class, name) = &occ.key else { return None };
        let sym = self.index.find(class, &[DefKind::Class, DefKind::Define])?;
        let p = sym.params.iter().find(|p| p.name == *name);
        let text = match p {
            Some(p) => {
                let ty = p.ty.as_ref().map(|t| format!("{t} ")).unwrap_or_default();
                let def = p.default.as_ref().map(|d| format!(" = {d}")).unwrap_or_default();
                let doc = sym.doc.lines().find_map(|l| l.trim().strip_prefix(&format!("@param {name} "))).unwrap_or("");
                format!("{class} : {ty}${name}{def}\n\n{doc}")
            }
            None => format!("{class} : variable ${name}"),
        };
        let md = self.markdown_hover;
        let text = match text.trim().split_once("\n\n") {
            Some((head, rest)) if md => format!("```puppet\n{head}\n```\n\n---\n\n{rest}"),
            _ if md => format!("```puppet\n{}\n```", text.trim()),
            _ => text.trim().to_string(),
        };
        Some(json!({"contents": {"kind": if md { "markdown" } else { "plaintext" }, "value": text}, "range": range(&src, occ.s, occ.e, self.encoding)}))
    }

    fn hover(&self, params: &Value) -> Value {
        if let Some(v) = self.hover_member(params) {
            return v;
        }
        let Some((uri, word, s, e)) = self.word_at(params) else { return Value::Null };
        let src = &self.docs[&uri];
        let md = self.markdown_hover;
        let text = if let Some(sym) = self.lookup(&word) {
            let returns = (sym.kind == DefKind::Function).then(|| self.return_type(sym)).flatten();
            docs::render(md, &docs::symbol_signature(sym, returns.as_deref()), &docs::parse_strings(&sym.doc))
        } else if let Some(t) = self.builtins.types.get(&word.to_lowercase()) {
            docs::render(md, &format!("type natif {}", word.to_lowercase()), &docs::parse_strings(&t.doc))
        } else if let Some(d) = self.builtins.functions.get(&word) {
            let code: Vec<String> = self.builtins.signatures.get(&word).into_iter().flatten().take(6).map(|s| docs::builtin_signature(&word, s)).collect();
            let code = if code.is_empty() { format!("function {word}()") } else { code.join("\n") };
            docs::render(md, &code, &docs::parse_strings(d))
        } else {
            // Parameter of a native resource: the closest resource around it is taken.
            let parsed = parse(src);
            let found = parsed.resources.iter().find_map(|r| {
                r.bodies.iter().flat_map(|b| &b.attrs).find(|a| a.start == s)?;
                let p = self.builtins.types.get(&r.ty).and_then(|t| t.params.get(&word)).or_else(|| self.builtins.metaparams.get(&word))?;
                Some(docs::render(md, &format!("{}.{word}", r.ty), &docs::parse_strings(&p.doc)))
            });
            match found {
                Some(t) => t,
                None => return Value::Null,
            }
        };
        json!({"contents": {"kind": if md { "markdown" } else { "plaintext" }, "value": text.trim()}, "range": range(src, s, e, self.encoding)})
    }

    fn definition_by_word(&self, params: &Value) -> Value {
        let Some((uri, word, s, _)) = self.word_at(params) else { return Value::Null };
        let src = &self.docs[&uri];
        let location = |uri: String, text: &str, at: usize| json!({"uri": uri, "range": range(text, at, at, self.encoding)});
        if let Some(var) = word.strip_prefix('$') {
            let var = var.trim_start_matches(':');
            let parsed = parse(src);
            let local = parsed.vars.iter().filter(|v| v.name == var && v.scope.0 <= s && s <= v.scope.1).min_by_key(|v| v.scope.1 - v.scope.0);
            if let Some(v) = local {
                return location(uri.clone(), src, v.offset);
            }
            // $module::class::variable
            let Some((class, name)) = var.rsplit_once("::") else { return Value::Null };
            let Some(sym) = self.index.find(class, &[DefKind::Class]) else { return Value::Null };
            let Ok(text) = std::fs::read_to_string(&sym.path) else { return Value::Null };
            let at = parse(&text).vars.iter().find(|v| v.name == name).map_or(sym.offset, |v| v.offset);
            return location(path_to_uri(&sym.path), &text, at);
        }
        let Some(sym) = self.lookup(&word) else { return Value::Null };
        let target = path_to_uri(&sym.path);
        let text = self.docs.get(&target).cloned().or_else(|| std::fs::read_to_string(&sym.path).ok());
        text.map_or(Value::Null, |t| location(target, &t, sym.offset.min(t.len())))
    }

    fn return_type(&self, sym: &Symbol) -> Option<String> {
        let text = self.text(&sym.path)?;
        let after = &text[sym.offset.min(text.len())..];
        let header = &after[..after.find('{')?];
        header.rsplit_once(">>").map(|x| x.1.trim().to_string())
    }

    fn symbols(&self, params: &Value) -> Value {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
        let Some(src) = self.docs.get(uri) else { return json!([]) };
        let parsed = parse(src);
        let defs = parsed.defs.iter().map(|d| {
            let r = range(src, d.start, d.end, self.encoding);
            let kind = match d.kind {
                DefKind::Function => 12,
                DefKind::TypeAlias => 26,
                _ => 5,
            };
            json!({"name": d.name, "kind": kind, "range": r, "selectionRange": r})
        });
        let res = parsed.resources.iter().flat_map(|r| {
            r.bodies.iter().filter_map(move |b| {
                let (s, e) = b.title?;
                let rg = range(src, s, e, self.encoding);
                Some(json!({"name": format!("{}[{}]", capitalize(&r.ty), &src[s..e]), "kind": 19, "range": rg, "selectionRange": rg}))
            })
        });
        defs.chain(res).collect()
    }
}

/// A session without an editor, for the command line.
pub struct Session(State);

impl Session {
    pub fn new(roots: &[PathBuf], version: &str) -> Session {
        let mut state = State::new(version, Encoding::Utf16);
        for r in roots {
            state.index.add_root(r.clone());
        }
        state.index.refresh();
        Session(state)
    }

    /// Reads again the files changed since the last call.
    pub fn refresh(&mut self) {
        self.0.index.refresh();
    }

    pub fn open(&mut self, path: &Path, text: &str) {
        self.0.open(&path_to_uri(path), text.to_string());
    }

    pub fn close_all(&mut self) {
        self.0.docs.clear();
    }

    pub fn request(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.0.request(method, params)
    }

    pub fn builtins(&self) -> &Builtins {
        &self.0.builtins
    }

    pub fn index(&self) -> &Index {
        &self.0.index
    }
}

impl State {
    fn new(version: &str, encoding: Encoding) -> State {
        State {
            docs: HashMap::new(),
            index: Index::default(),
            builtins: builtins::load(version),
            encoding,
            snippets: false,
            markdown_docs: false,
            markdown_hover: false,
            lint: true,
            disabled: crate::style::OPT_IN.iter().map(|c| c.to_string()).collect(),
            scanned: Instant::now(),
        }
    }

    fn open(&mut self, uri: &str, text: String) {
        if let Some(path) = uri_to_path(uri).filter(|p| p.extension().is_none_or(|x| x == "pp")) {
            self.index.update(&path, &text);
        }
        self.docs.insert(uri.to_string(), text);
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        Ok(match method {
            "textDocument/completion" => self.completion(params),
            "textDocument/hover" => self.hover(params),
            "textDocument/definition" => self.definition(params),
            "textDocument/documentSymbol" => self.symbols(params),
            "textDocument/references" => self.references(params),
            "textDocument/documentHighlight" => self.highlight(params),
            "textDocument/prepareRename" => self.prepare_rename(params),
            "textDocument/rename" => self.rename(params)?,
            "textDocument/signatureHelp" => self.signature(params),
            "textDocument/codeAction" => self.code_actions(params),
            "textDocument/formatting" => self.formatting(params),
            "workspace/symbol" => self.workspace_symbols(params),
            "textDocument/foldingRange" => self.folding(params),
            "textDocument/onTypeFormatting" => self.align_arrows(params),
            "puppet/getVersion" => {
                json!({"puppetVersion": self.builtins.version, "languageServerVersion": env!("CARGO_PKG_VERSION"), "factsLoaded": true, "functionsLoaded": true, "typesLoaded": true, "classesLoaded": true})
            }
            "puppet/fixDiagnosticErrors" => self.fix_document(params),
            _ => return Err(UNKNOWN.into()),
        })
    }
}

/// Short signature, full documentation and skeleton of an item.
struct About {
    names: String,
    doc: String,
    snippet: Option<String>,
}

/// Does the client prefer Markdown? The order of its list decides.
fn wants_markdown(formats: &Value) -> bool {
    formats.as_array().and_then(|a| a.first()).is_some_and(|f| f == "markdown")
}

// Internal marker, also the message of the error sent back.
const UNKNOWN: &str = "method not handled";

pub fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let (conn, io) = Connection::stdio();
    let (id, params) = conn.initialize_start()?;
    // The editor may give its language: messages in English or French.
    if let Some(locale) = params["locale"].as_str() {
        crate::i18n::set_locale(locale);
    }
    let opts = &params["initializationOptions"];
    let version =
        opts["openvoxVersion"].as_str().map(String::from).or_else(|| opts["openvoxVersion"].as_u64().map(|n| n.to_string())).unwrap_or_else(|| "9".into());
    let offers_utf8 = params["capabilities"]["general"]["positionEncodings"].as_array().is_some_and(|a| a.iter().any(|v| v == "utf-8"));
    // ALE counts columns in bytes without saying so: it asks for it with an option.
    let forced = opts["positionEncoding"] == "bytes";
    let mut state = State {
        docs: HashMap::new(),
        index: Index::default(),
        builtins: builtins::load(&version),
        encoding: if forced || offers_utf8 { Encoding::Bytes } else { Encoding::Utf16 },
        snippets: params["capabilities"]["textDocument"]["completion"]["completionItem"]["snippetSupport"] == true,
        markdown_docs: wants_markdown(&params["capabilities"]["textDocument"]["completion"]["completionItem"]["documentationFormat"]),
        markdown_hover: wants_markdown(&params["capabilities"]["textDocument"]["hover"]["contentFormat"]),
        lint: opts["lint"] != false,
        disabled: {
            let list = |key: &str| opts[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect::<HashSet<_>>();
            let enabled = list("enabledChecks");
            let mut off = list("disabledChecks");
            off.extend(crate::style::OPT_IN.iter().filter(|c| !enabled.contains(**c)).map(|c| c.to_string()));
            off
        },
        scanned: Instant::now(),
    };
    if let Some(root) = params["rootUri"].as_str().and_then(uri_to_path) {
        state.index.add_root(root);
    }
    for key in ["extraRoots", "modulePath"] {
        for p in opts[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
            state.index.add_root(PathBuf::from(p));
        }
    }

    let mut caps = json!({
        "textDocumentSync": {"openClose": true, "change": 2, "save": true},
        "referencesProvider": true,
        "renameProvider": {"prepareProvider": true},
        "workspaceSymbolProvider": true,
        "documentHighlightProvider": true,
        "documentFormattingProvider": true,
        "documentOnTypeFormattingProvider": {"firstTriggerCharacter": ">"},
        "foldingRangeProvider": true,
        "codeActionProvider": {"codeActionKinds": ["quickfix", "source.fixAll"]},
        "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
        "completionProvider": {"triggerCharacters": [":", "$", ">", "["]},
        "hoverProvider": true,
        "definitionProvider": true,
        "documentSymbolProvider": true,
    });
    if offers_utf8 && !forced {
        caps["positionEncoding"] = json!("utf-8");
    }
    conn.initialize_finish(id, json!({"capabilities": caps, "serverInfo": {"name": "puppet-ls", "version": env!("CARGO_PKG_VERSION")}}))?;
    state.index.refresh();
    state.scanned = Instant::now();

    for msg in &conn.receiver {
        match msg {
            Message::Request(req) => {
                if conn.handle_shutdown(&req)? {
                    break;
                }
                // A panic on an unexpected file must not kill the server.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.request(&req.method, &req.params)));
                let response = match result {
                    Ok(Ok(v)) => Response::new_ok(req.id, v),
                    Ok(Err(e)) if e == UNKNOWN => Response::new_err(req.id, ErrorCode::MethodNotFound as i32, e),
                    Ok(Err(e)) => Response::new_err(req.id, ErrorCode::RequestFailed as i32, e),
                    Err(_) => Response::new_err(req.id, ErrorCode::InternalError as i32, tr!("internal error", "erreur interne").into()),
                };
                conn.sender.send(Message::Response(response))?;
            }
            Message::Notification(n) => {
                let uri = n.params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                let text = match n.method.as_str() {
                    "textDocument/didOpen" => n.params["textDocument"]["text"].as_str().map(String::from),
                    "textDocument/didChange" => {
                        // The changes apply in order, with or without a range.
                        let mut text = state.docs.get(&uri).cloned().unwrap_or_default();
                        for c in n.params["contentChanges"].as_array().into_iter().flatten() {
                            let new = c["text"].as_str().unwrap_or("");
                            if c["range"].is_object() {
                                let a = offset(&text, &c["range"]["start"], state.encoding);
                                let b = offset(&text, &c["range"]["end"], state.encoding).max(a);
                                text.replace_range(a..b, new);
                            } else {
                                text = new.to_string();
                            }
                        }
                        Some(text)
                    }
                    "textDocument/didSave" => {
                        state.index.refresh();
                        state.docs.get(&uri).cloned()
                    }
                    "textDocument/didClose" => {
                        state.docs.remove(&uri);
                        continue;
                    }
                    _ => continue,
                };
                let Some(text) = text else { continue };
                state.open(&uri, text);
                // After a save, the other open documents may change too.
                let targets: Vec<String> = if n.method == "textDocument/didSave" { state.docs.keys().cloned().collect() } else { vec![uri] };
                for uri in targets {
                    let diags = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| state.diagnostics(&uri))).unwrap_or_else(|_| json!([]));
                    conn.sender
                        .send(Message::Notification(Notification::new("textDocument/publishDiagnostics".into(), json!({"uri": uri, "diagnostics": diags}))))?;
                }
            }
            Message::Response(_) => {}
        }
    }
    drop(conn);
    io.join()?;
    Ok(())
}
