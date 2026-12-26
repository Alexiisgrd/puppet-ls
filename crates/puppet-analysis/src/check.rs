//! Checking and fixing files from the command line: the same analyses as the
//! editor, as JSON.

use crate::lint::{self, Severity};
use crate::{builtins, fix, index, style};
use serde_json::{Value, json};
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

/// Root of the project that holds `file`.
pub fn project_root(file: &Path) -> Option<PathBuf> {
    let dirs = || file.ancestors().skip(1);
    dirs()
        .find(|d| d.join("environment.conf").is_file() || d.join("Puppetfile").is_file())
        .or_else(|| dirs().find(|d| d.join("metadata.json").is_file() || d.join("manifests").is_dir()))
        .map(PathBuf::from)
}

/// Files checked when a directory is given.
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

pub fn read(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{} : {e}", path.display()))?;
    if !meta.is_file() || meta.len() > 5_000_000 {
        return Err(trf!("{}: file too big or special", "{} : fichier trop gros ou spécial", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{} : {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Line and column (characters, from 1) of a byte.
pub fn line_col(src: &str, at: usize) -> (usize, usize) {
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
        index.add_root(crate::paths::canonical(r).unwrap_or_else(|_| r.clone()));
    }
    // The project of each input is indexed, whatever the current directory.
    for i in inputs {
        if let Ok(full) = crate::paths::canonical(i) {
            let probe = if full.is_dir() { full.join("_") } else { full };
            if let Some(r) = project_root(&probe) {
                index.add_root(r);
            }
        }
    }
    index.refresh();
    index
}

/// Findings of a set of files; `stdin` replaces the content of a single file.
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
        let full = crate::paths::canonical(f).unwrap_or_else(|_| std::env::current_dir().map_or(f.clone(), |d| d.join(f)));
        let mut off = cfg.disabled.clone();
        if let Some(dir) = full.parent() {
            off.extend(lint::rc_disabled(dir));
        }
        let opts = lint::Options { builtins: &builtins, index: &index, path: Some(&full), disabled: &off };
        // A bug of the analyser on one file must not lose the others.
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lint::lint(&src, &opts)));
        let Ok(found) = found else {
            report.push(json!({"file": f, "line": 1, "column": 1, "end_line": 1, "end_column": 1, "code": "internal-error", "severity": "warning", "message": tr!("analysis interrupted: please report this file", "analyse interrompue : merci de signaler ce fichier"), "fixable": false}));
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

/// Line by line differences, in unified format without context.
pub fn diff(name: &str, old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let mut out = format!("--- {name}\n+++ {name}\n");
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // Closest next common line.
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

/// Replaces a file without ever leaving it half written.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let real = crate::paths::canonical(path).map_err(|e| e.to_string())?;
    let tmp = real.with_extension(format!("puppet-ls-{}", std::process::id()));
    let done = std::fs::write(&tmp, text)
        .and_then(|()| std::fs::set_permissions(&tmp, std::fs::metadata(&real)?.permissions()))
        .and_then(|()| std::fs::rename(&tmp, &real));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.map_err(|e| format!("{} : {e}", path.display()))
}

/// Fixes a file. Returns (old text, new text, number of fixes).
pub fn fix_path(path: &Path, stdin: Option<&str>, cfg: &LintConfig, index: &index::Index, write: bool) -> Result<(String, String, usize), String> {
    let builtins = builtins::load(&cfg.version);
    let src = match stdin {
        Some(s) => s.to_string(),
        None => read(path)?,
    };
    // A file that is not UTF-8 would be damaged by the rewrite.
    if stdin.is_none() && std::fs::read(path).is_ok_and(|b| std::str::from_utf8(&b).is_err()) {
        return Ok((src.clone(), src, 0));
    }
    let full = crate::paths::canonical(path).unwrap_or_else(|_| path.to_path_buf());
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
