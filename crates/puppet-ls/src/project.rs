//! Queries for scripts and agents: the project asked by name or by position,
//! answers in JSON.

use crate::check::{line_col, read, write_atomic};
use crate::docs::shorten;
use crate::fix;
use crate::parser::DefKind;
use crate::server::{Session, uri_to_path};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Project asked by name or by position.
pub struct Project {
    session: Session,
    roots: Vec<PathBuf>,
}

impl Project {
    pub fn new(roots: &[PathBuf], version: &str) -> Project {
        let roots: Vec<PathBuf> = roots.iter().map(|r| crate::paths::canonical(r).unwrap_or_else(|_| r.clone())).collect();
        Project { session: Session::new(&roots, version), roots }
    }

    fn relative(&self, path: &Path) -> String {
        let base = self.roots.first();
        base.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path).display().to_string()
    }

    fn inside(&self, path: &Path) -> bool {
        crate::paths::canonical(path).is_ok_and(|p| self.roots.iter().any(|r| p.starts_with(r)))
    }

    /// `file:line:column` or name (`class`, `class::parameter`, function, type).
    fn locate(&mut self, target: &str) -> Result<Value, String> {
        let mut parts = target.rsplitn(3, ':');
        let (col, line, file) = (parts.next(), parts.next(), parts.next());
        if let (Some(Ok(col)), Some(Ok(line)), Some(file)) = (col.map(str::parse::<usize>), line.map(str::parse::<usize>), file) {
            let path = self.roots.first().map_or_else(|| PathBuf::from(file), |r| r.join(file));
            let path = crate::paths::canonical(&path).map_err(|e| format!("{file}: {e}"))?;
            let text = read(&path)?;
            let content = text.split('\n').nth(line.saturating_sub(1)).ok_or(tr!("line outside of the file", "ligne hors du fichier"))?;
            let character: usize = content.chars().take(col.saturating_sub(1)).map(char::len_utf16).sum();
            self.session.open(&path, &text);
            return Ok(json!({"textDocument": {"uri": file_uri(&path)}, "position": {"line": line - 1, "character": character}}));
        }
        let kinds = [DefKind::Class, DefKind::Define, DefKind::Function, DefKind::TypeAlias, DefKind::Plan];
        let name = target.trim_start_matches("::");
        let (symbol, member) = match self.session.index().find(name, &kinds) {
            Some(s) => (s.clone(), None),
            None => {
                let (class, param) = name.rsplit_once("::").ok_or_else(|| trf!("name not found: {target}", "nom introuvable : {target}"))?;
                let s = self.session.index().find(class, &kinds).ok_or_else(|| trf!("name not found: {target}", "nom introuvable : {target}"))?;
                (s.clone(), Some(param.trim_start_matches('$').to_string()))
            }
        };
        let text = read(&symbol.path)?;
        let at = match &member {
            None => symbol.offset,
            Some(m) => {
                let builtins = self.session.builtins();
                crate::nav::occurrences(&symbol.path, &text, self.session.index(), builtins)
                    .iter()
                    .find(|o| o.def && o.key == crate::nav::Key::Member(symbol.name.clone(), m.clone()))
                    .map(|o| o.s)
                    .ok_or_else(|| trf!("{} does not declare ${m}", "{} ne déclare pas ${m}", symbol.name))?
            }
        };
        let at = at.min(text.len());
        let start = text[..at].rfind('\n').map_or(0, |p| p + 1);
        let character: usize = text[start..at].encode_utf16().count();
        self.session.open(&symbol.path, &text);
        Ok(json!({"textDocument": {"uri": file_uri(&symbol.path)}, "position": {"line": text[..at].matches('\n').count(), "character": character}}))
    }

    /// An LSP position made readable: file, line, column and content of the line.
    fn place(&self, uri: &str, range: &Value) -> Value {
        let Some(path) = uri_to_path(uri) else { return Value::Null };
        let text = read(&path).unwrap_or_default();
        let line = range["start"]["line"].as_u64().unwrap_or(0) as usize;
        let content = text.split('\n').nth(line).unwrap_or("").trim_end_matches('\r');
        let column = utf16_to_byte(content, range["start"]["character"].as_u64().unwrap_or(0) as usize);
        json!({"file": self.relative(&path), "line": line + 1, "column": content[..column].chars().count() + 1, "text": content.trim()})
    }

    pub fn definition(&mut self, target: &str) -> Result<Value, String> {
        let params = self.locate(target)?;
        let found = self.session.request("textDocument/definition", &params)?;
        if found.is_null() {
            return Err(tr!("definition not found", "définition introuvable").into());
        }
        Ok(self.place(found["uri"].as_str().unwrap_or(""), &found["range"]))
    }

    pub fn references(&mut self, target: &str) -> Result<Value, String> {
        let params = self.locate(target)?;
        let found = self.session.request("textDocument/references", &params)?;
        Ok(found.as_array().into_iter().flatten().map(|l| self.place(l["uri"].as_str().unwrap_or(""), &l["range"])).collect())
    }

    pub fn rename(&mut self, target: &str, new_name: &str, write: bool) -> Result<Value, String> {
        let mut params = self.locate(target)?;
        params["newName"] = json!(new_name);
        let result = self.session.request("textDocument/rename", &params)?;
        let changes = result["changes"].as_object().ok_or(tr!(
            "this name cannot be renamed (built-in, fact, resource, or invalid new name)",
            "ce nom ne peut pas être renommé (natif, fait, ressource, ou nouveau nom invalide)"
        ))?;
        let mut report = Vec::new();
        let mut files = Vec::new();
        for (uri, edits) in changes {
            let path = uri_to_path(uri).ok_or(tr!("invalid URI", "URI invalide"))?;
            let text = read(&path)?;
            let lines: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|m| m.0 + 1)).collect();
            let byte = |p: &Value| {
                let start = lines.get(p["line"].as_u64().unwrap_or(0) as usize).copied().unwrap_or(text.len());
                let line = text[start..].split('\n').next().unwrap_or("");
                start + utf16_to_byte(line, p["character"].as_u64().unwrap_or(0) as usize)
            };
            let mut list: Vec<fix::Edit> = edits
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| (byte(&e["range"]["start"]), byte(&e["range"]["end"]), e["newText"].as_str().unwrap_or("").to_string()))
                .collect();
            list.sort_by_key(|e| e.0);
            for (s, e, new) in &list {
                let (line, column) = line_col(&text, *s);
                report.push(json!({"file": self.relative(&path), "line": line, "column": column, "old": &text[*s..*e], "new": new}));
            }
            let (new, _) = fix::apply_edits(&text, &mut list);
            files.push((path, new));
        }
        if write {
            // Check everything before writing anything.
            if let Some((p, _)) = files.iter().find(|f| !self.inside(&f.0)) {
                return Err(trf!("writing refused outside of the project: {}", "écriture refusée hors du projet : {}", p.display()));
            }
            for (path, text) in &files {
                write_atomic(path, text)?;
            }
            self.session.close_all();
            self.session.refresh();
        }
        Ok(json!({"written": write, "edits": report}))
    }

    /// What is needed to use a class, define, function or type.
    pub fn describe(&mut self, name: &str) -> Result<Value, String> {
        let kinds = [DefKind::Class, DefKind::Define, DefKind::Function, DefKind::TypeAlias, DefKind::Plan];
        if let Some(s) = self.session.index().find(name, &kinds) {
            let text = read(&s.path)?;
            let (summary, docs) = split_doc(&s.doc);
            // A very large interface must not flood the answer: one line per
            // parameter, and the detail with "name::parameter".
            let compact = s.params.len() > 40;
            let params: Vec<Value> = s
                .params
                .iter()
                .map(|p| {
                    if compact {
                        let default = p.default.as_deref().map_or(" (obligatoire)".to_string(), |d| format!(" = {}", shorten(d, 60)));
                        return json!(format!("{} ${}{default}", p.ty.as_deref().map_or("Any".into(), |t| shorten(t, 80)), p.name));
                    }
                    let doc = docs.iter().find(|d| d.0 == p.name).map_or(String::new(), |d| shorten(&d.1, 600));
                    json!({"name": p.name, "type": p.ty, "default": p.default, "required": p.default.is_none(), "doc": doc})
                })
                .collect();
            return Ok(json!({
                "name": s.name, "kind": format!("{:?}", s.kind).to_lowercase(), "file": self.relative(&s.path),
                "line": line_col(&text, s.offset).0, "inherits": s.inherits, "alias": s.alias, "params": params, "doc": shorten(&summary, 1500),
            }));
        }
        if let Some((owner, param)) = name.rsplit_once("::")
            && let Some(s) = self.session.index().find(owner, &kinds)
            && let Some(p) = s.params.iter().find(|p| p.name == param.trim_start_matches('$'))
        {
            let doc = split_doc(&s.doc).1.into_iter().find(|d| d.0 == p.name).map(|d| d.1).unwrap_or_default();
            return Ok(json!({"name": format!("{}::{}", s.name, p.name), "kind": "parameter", "file": self.relative(&s.path),
                        "type": p.ty, "default": p.default, "required": p.default.is_none(), "doc": shorten(&doc, 6000)}));
        }
        let builtins = self.session.builtins();
        if let Some(t) = builtins.types.get(&name.to_lowercase()) {
            let mut params: Vec<(&String, &str)> = t.params.iter().map(|(n, p)| (n, p.doc.as_str())).collect();
            params.sort();
            let params: Vec<Value> = params.iter().map(|(n, d)| json!({"name": n, "doc": shorten(d.split("\n\n").next().unwrap_or(""), 300)})).collect();
            return Ok(json!({"name": name.to_lowercase(), "kind": "native type", "params": params, "doc": shorten(&t.doc, 1500)}));
        }
        if let Some(doc) = builtins.functions.get(name) {
            return Ok(json!({"name": name, "kind": "native function", "doc": doc}));
        }
        Err(trf!("name not found: {name}", "nom introuvable : {name}"))
    }

    pub fn symbols(&mut self, query: &str) -> Value {
        let q = query.to_lowercase();
        let mut list: Vec<(String, String, String)> = self
            .session
            .index()
            .symbols()
            .filter(|s| s.name.to_lowercase().contains(&q))
            .map(|s| (s.name.clone(), format!("{:?}", s.kind).to_lowercase(), self.relative(&s.path)))
            .collect();
        list.sort();
        list.truncate(1000);
        list.into_iter().map(|(name, kind, file)| json!({"name": name, "kind": kind, "file": file})).collect()
    }
}

/// puppet-strings documentation: the general text, then each "@param".
fn split_doc(doc: &str) -> (String, Vec<(String, String)>) {
    let mut summary = String::new();
    let mut params: Vec<(String, String)> = Vec::new();
    let mut current: Option<bool> = None; // Some(true): inside an "@param".
    for line in doc.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("@param ") {
            let (name, text) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
            params.push((name.to_string(), text.trim().to_string()));
            current = Some(true);
        } else if trimmed.starts_with('@') && !trimmed.starts_with("@summary") {
            current = Some(false);
        } else {
            match (current, params.last_mut()) {
                (Some(true), Some(p)) => {
                    p.1.push('\n');
                    p.1.push_str(trimmed);
                }
                (Some(false), _) => {}
                _ => {
                    summary.push_str(trimmed.strip_prefix("@summary").unwrap_or(line).trim_end());
                    summary.push('\n');
                }
            }
        }
    }
    params.iter_mut().for_each(|p| p.1 = p.1.trim().to_string());
    (summary.trim().to_string(), params)
}

fn file_uri(p: &Path) -> String {
    crate::server::path_to_uri(p)
}

fn utf16_to_byte(line: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in line.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    line.len()
}
