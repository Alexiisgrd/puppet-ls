//! Outils pour les scripts et les agents : mêmes analyses que l'éditeur, en JSON.
//! Sert les sous-commandes de la ligne de commande.

use crate::lint::{self, Severity};
use crate::parser::DefKind;
use crate::server::{uri_to_path, Session};
use crate::docs::shorten;
use crate::{builtins, fix, index, style};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct LintConfig {
    pub version: String,
    pub roots: Vec<PathBuf>,
    pub disabled: HashSet<String>,
}

impl Default for LintConfig {
    fn default() -> Self {
        LintConfig { version: "9".into(), roots: Vec::new(), disabled: style::OPT_IN.iter().map(|c| c.to_string()).collect() }
    }
}

/// Racine du projet qui contient `file`.
pub fn project_root(file: &Path) -> Option<PathBuf> {
    let dirs = || file.ancestors().skip(1);
    dirs()
        .find(|d| d.join("environment.conf").is_file() || d.join("Puppetfile").is_file())
        .or_else(|| dirs().find(|d| d.join("metadata.json").is_file() || d.join("manifests").is_dir()))
        .map(PathBuf::from)
}

/// Fichiers analysés quand on désigne un dossier.
fn lintable(p: &Path) -> bool {
    let inside = |name: &str| p.components().any(|c| c.as_os_str() == name);
    match p.extension().and_then(|e| e.to_str()) {
        Some("pp" | "epp") => true,
        Some("erb") => inside("templates"),
        Some("yaml" | "yml" | "eyaml") => crate::data::is_hiera(p),
        Some("json") => p.file_name().is_some_and(|n| n == "metadata.json"),
        _ => false,
    }
}

pub fn collect(p: PathBuf, out: &mut Vec<PathBuf>, depth: usize) {
    if p.is_dir() {
        let Ok(rd) = std::fs::read_dir(&p) else { return };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for e in entries {
            let skip = e.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.') || n == "spec" || n == "vendor");
            if !skip && !e.is_symlink() && depth < 30 && (e.is_dir() || lintable(&e)) {
                collect(e, out, depth + 1);
            }
        }
    } else {
        out.push(p);
    }
}

fn read(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{} : {e}", path.display()))?;
    if !meta.is_file() || meta.len() > 5_000_000 {
        return Err(format!("{} : fichier trop gros ou spécial", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{} : {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Ligne et colonne (caractères, à partir de 1) d'un octet.
fn line_col(src: &str, at: usize) -> (usize, usize) {
    let mut at = at.min(src.len());
    while !src.is_char_boundary(at) {
        at -= 1;
    }
    let head = &src[..at];
    (head.matches('\n').count() + 1, head[head.rfind('\n').map_or(0, |p| p + 1)..].chars().count() + 1)
}

fn build_index(inputs: &[PathBuf], cfg: &LintConfig) -> index::Index {
    let mut index = index::Index::default();
    for r in &cfg.roots {
        index.add_root(r.canonicalize().unwrap_or_else(|_| r.clone()));
    }
    // Le projet de chaque entrée est indexé, quel que soit le dossier courant.
    for i in inputs {
        if let Ok(full) = i.canonicalize() {
            let probe = if full.is_dir() { full.join("_") } else { full };
            if let Some(r) = project_root(&probe) {
                index.add_root(r);
            }
        }
    }
    index.refresh();
    index
}

/// Signalements d'un ensemble de fichiers ; `stdin` remplace le contenu d'un seul fichier.
pub fn lint_paths(inputs: &[PathBuf], stdin: Option<&str>, cfg: &LintConfig) -> Result<(Vec<Value>, usize), String> {
    let builtins = builtins::load(&cfg.version);
    let index = build_index(inputs, cfg);
    let mut files = Vec::new();
    for i in inputs {
        if stdin.is_some() {
            files.push(i.clone());
        } else {
            collect(i.clone(), &mut files, 0);
        }
    }
    let mut report = Vec::new();
    for f in &files {
        let src = match stdin {
            Some(s) => s.to_string(),
            None => read(f)?,
        };
        let full = f.canonicalize().unwrap_or_else(|_| std::env::current_dir().map_or(f.clone(), |d| d.join(f)));
        let mut off = cfg.disabled.clone();
        if let Some(dir) = full.parent() {
            off.extend(lint::rc_disabled(dir));
        }
        let opts = lint::Options { builtins: &builtins, index: &index, path: Some(&full), disabled: &off };
        // Un défaut de l'analyseur sur un fichier ne doit pas faire perdre les autres.
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lint::lint(&src, &opts)));
        let Ok(found) = found else {
            report.push(json!({"file": f, "line": 1, "column": 1, "end_line": 1, "end_column": 1, "code": "internal-error", "severity": "warning", "message": "analyse interrompue : merci de signaler ce fichier", "fixable": false}));
            continue;
        };
        let fixable_file = f.extension().is_none_or(|x| x == "pp");
        for d in found {
            let severity = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Info => "info",
                Severity::Hint => "hint",
            };
            let (line, column) = line_col(&src, d.start);
            let (end_line, end_column) = line_col(&src, d.end.max(d.start));
            report.push(json!({
                "file": f, "line": line, "column": column, "end_line": end_line, "end_column": end_column,
                "code": d.check, "severity": severity, "message": d.message,
                "fixable": fixable_file && fix::fix_for(&src, &d).is_some(),
            }));
        }
    }
    Ok((report, files.len()))
}

/// Différences ligne à ligne, au format unifié sans contexte.
pub fn diff(name: &str, old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let mut out = format!("--- {name}\n+++ {name}\n");
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // Prochaine ligne commune la plus proche.
        let mut next = (a.len(), b.len());
        'search: for d in 1..(a.len() - i + b.len() - j + 1) {
            for x in 0..=d {
                let (p, q) = (i + x, j + d - x);
                if p < a.len() && q < b.len() && a[p] == b[q] {
                    next = (p, q);
                    break 'search;
                }
            }
            if d > 400 {
                break;
            }
        }
        out.push_str(&format!("@@ -{},{} +{},{} @@\n", i + 1, next.0 - i, j + 1, next.1 - j));
        for (sign, lines) in [('-', &a[i..next.0]), ('+', &b[j..next.1])] {
            for l in lines {
                out.push(sign);
                out.push_str(l.trim_end_matches('\n'));
                out.push('\n');
            }
        }
        (i, j) = next;
    }
    out
}

/// Remplace un fichier sans jamais le laisser à moitié écrit.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let real = path.canonicalize().map_err(|e| e.to_string())?;
    let tmp = real.with_extension(format!("puppet-ls-{}", std::process::id()));
    let done = std::fs::write(&tmp, text)
        .and_then(|()| std::fs::set_permissions(&tmp, std::fs::metadata(&real)?.permissions()))
        .and_then(|()| std::fs::rename(&tmp, &real));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.map_err(|e| format!("{} : {e}", path.display()))
}

/// Corrige un fichier. Renvoie (ancien texte, nouveau texte, nombre de corrections).
pub fn fix_path(path: &Path, stdin: Option<&str>, cfg: &LintConfig, index: &index::Index, write: bool) -> Result<(String, String, usize), String> {
    let builtins = builtins::load(&cfg.version);
    let src = match stdin {
        Some(s) => s.to_string(),
        None => read(path)?,
    };
    // Un fichier qui n'est pas en UTF-8 serait abîmé par la réécriture.
    if stdin.is_none() && std::fs::read(path).is_ok_and(|b| std::str::from_utf8(&b).is_err()) {
        return Ok((src.clone(), src, 0));
    }
    let full = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut off = cfg.disabled.clone();
    if let Some(dir) = full.parent() {
        off.extend(lint::rc_disabled(dir));
    }
    let opts = lint::Options { builtins: &builtins, index, path: Some(&full), disabled: &off };
    let (new, n) = fix::fix(&src, &opts, None);
    if write && n > 0 {
        write_atomic(path, &new)?;
    }
    Ok((src, new, n))
}

pub fn index_for(inputs: &[PathBuf], cfg: &LintConfig) -> index::Index {
    build_index(inputs, cfg)
}

/// Projet interrogé par nom ou par position.
pub struct Project {
    session: Session,
    roots: Vec<PathBuf>,
}

impl Project {
    pub fn new(roots: &[PathBuf], version: &str) -> Project {
        let roots: Vec<PathBuf> = roots.iter().map(|r| r.canonicalize().unwrap_or_else(|_| r.clone())).collect();
        Project { session: Session::new(&roots, version), roots }
    }

    fn relative(&self, path: &Path) -> String {
        let base = self.roots.first();
        base.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path).display().to_string()
    }

    fn inside(&self, path: &Path) -> bool {
        path.canonicalize().is_ok_and(|p| self.roots.iter().any(|r| p.starts_with(r)))
    }

    /// `fichier:ligne:colonne` ou nom (`classe`, `classe::parametre`, fonction, type).
    fn locate(&mut self, target: &str) -> Result<Value, String> {
        let mut parts = target.rsplitn(3, ':');
        let (col, line, file) = (parts.next(), parts.next(), parts.next());
        if let (Some(Ok(col)), Some(Ok(line)), Some(file)) = (col.map(str::parse::<usize>), line.map(str::parse::<usize>), file) {
            let path = self.roots.first().map_or_else(|| PathBuf::from(file), |r| r.join(file));
            let path = path.canonicalize().map_err(|e| format!("{file} : {e}"))?;
            let text = read(&path)?;
            let content = text.split('\n').nth(line.saturating_sub(1)).ok_or("ligne hors du fichier")?;
            let character: usize = content.chars().take(col.saturating_sub(1)).map(char::len_utf16).sum();
            self.session.open(&path, &text);
            return Ok(json!({"textDocument": {"uri": file_uri(&path)}, "position": {"line": line - 1, "character": character}}));
        }
        let kinds = [DefKind::Class, DefKind::Define, DefKind::Function, DefKind::TypeAlias, DefKind::Plan];
        let name = target.trim_start_matches("::");
        let (symbol, member) = match self.session.index().find(name, &kinds) {
            Some(s) => (s.clone(), None),
            None => {
                let (class, param) = name.rsplit_once("::").ok_or_else(|| format!("nom introuvable : {target}"))?;
                let s = self.session.index().find(class, &kinds).ok_or_else(|| format!("nom introuvable : {target}"))?;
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
                    .ok_or_else(|| format!("{} ne déclare pas ${m}", symbol.name))?
            }
        };
        let at = at.min(text.len());
        let start = text[..at].rfind('\n').map_or(0, |p| p + 1);
        let character: usize = text[start..at].encode_utf16().count();
        self.session.open(&symbol.path, &text);
        Ok(json!({"textDocument": {"uri": file_uri(&symbol.path)}, "position": {"line": text[..at].matches('\n').count(), "character": character}}))
    }

    /// Une position LSP rendue lisible : fichier, ligne, colonne et contenu de la ligne.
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
            return Err("définition introuvable".into());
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
        let changes = result["changes"].as_object().ok_or("ce nom ne peut pas être renommé (natif, fait, ressource, ou nouveau nom invalide)")?;
        let mut report = Vec::new();
        let mut files = Vec::new();
        for (uri, edits) in changes {
            let path = uri_to_path(uri).ok_or("URI invalide")?;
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
            // Tout vérifier avant d'écrire quoi que ce soit.
            if let Some((p, _)) = files.iter().find(|f| !self.inside(&f.0)) {
                return Err(format!("écriture refusée hors du projet : {}", p.display()));
            }
            for (path, text) in &files {
                write_atomic(path, text)?;
            }
            self.session.close_all();
            self.session.refresh();
        }
        Ok(json!({"written": write, "edits": report}))
    }

    /// Ce qu'il faut savoir pour utiliser une classe, un define, une fonction ou un type.
    pub fn describe(&mut self, name: &str) -> Result<Value, String> {
        let kinds = [DefKind::Class, DefKind::Define, DefKind::Function, DefKind::TypeAlias, DefKind::Plan];
        if let Some(s) = self.session.index().find(name, &kinds) {
            let text = read(&s.path)?;
            let (summary, docs) = split_doc(&s.doc);
            // Une interface très large ne doit pas noyer la réponse : une ligne par
            // paramètre, et le détail avec « nom::parametre ».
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
        if let Some((owner, param)) = name.rsplit_once("::") {
            if let Some(s) = self.session.index().find(owner, &kinds) {
                if let Some(p) = s.params.iter().find(|p| p.name == param.trim_start_matches('$')) {
                    let doc = split_doc(&s.doc).1.into_iter().find(|d| d.0 == p.name).map(|d| d.1).unwrap_or_default();
                    return Ok(json!({"name": format!("{}::{}", s.name, p.name), "kind": "parameter", "file": self.relative(&s.path),
                        "type": p.ty, "default": p.default, "required": p.default.is_none(), "doc": shorten(&doc, 6000)}));
                }
            }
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
        Err(format!("nom introuvable : {name}"))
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

/// Documentation puppet-strings : le texte général, puis chaque « @param ».
fn split_doc(doc: &str) -> (String, Vec<(String, String)>) {
    let mut summary = String::new();
    let mut params: Vec<(String, String)> = Vec::new();
    let mut current: Option<bool> = None; // Some(true) : dans un « @param ».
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
