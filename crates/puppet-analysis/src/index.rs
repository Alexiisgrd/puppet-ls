//! Index of the symbols of the project: classes, defined types, functions, aliases and Ruby types.

use crate::parser::{DefKind, Param, parse};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct Symbol {
    pub kind: DefKind,
    pub name: String,
    pub params: Vec<Param>,
    pub doc: String,
    pub path: PathBuf,
    pub offset: usize,
    /// Resource type written in Ruby (lib/puppet/type).
    pub native: bool,
    /// Signatures of a function: (type, kind) with 0 required, 1 optional, 2 repeated.
    pub sigs: Vec<Vec<(String, u8)>>,
    /// Definition of a type alias.
    pub alias: Option<String>,
    /// List of parameters maybe incomplete (generated Ruby).
    pub open: bool,
    /// Parent class.
    pub inherits: Option<String>,
}

/// Call of template() or epp(): the template gets the variables of the caller.
#[derive(Debug, Clone)]
pub struct Call {
    pub spec: String,
    /// Calling class or define; empty at top level.
    pub owner: String,
    pub vars: HashSet<String>,
}

#[derive(Default)]
pub struct Index {
    calls: HashMap<PathBuf, Vec<Call>>,
    pub roots: Vec<PathBuf>,
    files: HashMap<PathBuf, (Option<SystemTime>, Vec<Symbol>)>,
    /// Keys of the Hiera data: `class::param` -> (file, position).
    pub hiera: HashMap<String, (PathBuf, usize)>,
    /// Modules present: name -> directory.
    pub modules: HashMap<String, PathBuf>,
    /// A Puppetfile, metadata.json or environment.conf describes the modules.
    pub described: bool,
    /// Dependencies declared (Puppetfile, metadata.json) but missing.
    pub missing: Vec<String>,
}

const SKIP: &[&str] = &["spec", "pkg", "vendor", "node_modules", "target", "examples", "acceptance"];
const MAX_FILES: usize = 30_000;
const MAX_SIZE: u64 = 1_000_000;

fn wanted(p: &Path) -> bool {
    match p.extension().and_then(|e| e.to_str()) {
        Some("pp") => true,
        Some("rb") => {
            let s = p.to_string_lossy().replace('\\', "/");
            s.contains("/lib/puppet/type/") || s.contains("/lib/puppet/functions/") || s.contains("/lib/puppet/parser/functions/")
        }
        _ => false,
    }
}

fn walk(dir: &Path, depth: usize, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    if depth > 10 || out.len() >= MAX_FILES {
        return;
    }
    // Symbolic links are common in modulepaths; loops are avoided.
    let Ok(real) = dir.canonicalize() else { return };
    if !seen.insert(real) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            // "modules/vendor" or "site/pkg" may be real modules.
            let is_module = p.join("manifests").is_dir();
            if !name.starts_with('.') && (!SKIP.contains(&name) || is_module) {
                walk(&p, depth + 1, seen, out);
            }
        } else if wanted(&p) {
            out.push(p);
        }
    }
}

impl Index {
    pub fn add_root(&mut self, root: PathBuf) {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        // Never walk the whole disk or the whole home directory.
        if root.parent().is_none() || Some(&root) == home.as_ref() || !root.is_dir() {
            return;
        }
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }

    /// Reads the new or changed files again and forgets the deleted ones.
    pub fn refresh(&mut self) {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        for r in &self.roots {
            walk(r, 0, &mut seen, &mut paths);
        }
        let present: HashSet<&PathBuf> = paths.iter().collect();
        self.files.retain(|p, _| present.contains(p));
        self.calls.retain(|p, _| present.contains(p));
        self.scan_modules();
        for p in &paths {
            let Ok(meta) = p.metadata() else { continue };
            let mtime = meta.modified().ok();
            if meta.len() > MAX_SIZE || self.files.get(p).is_some_and(|(t, _)| *t == mtime) {
                continue;
            }
            let Ok(src) = std::fs::read_to_string(p) else { continue };
            self.files.insert(p.clone(), (mtime, symbols(p, &src)));
            self.record_calls(p, &src);
        }
    }

    fn scan_modules(&mut self) {
        let mut modules = HashMap::new();
        let mut declared = HashSet::new();
        self.hiera.clear();
        let mut dirs: Vec<(PathBuf, usize)> = self.roots.iter().map(|r| (r.clone(), 0)).collect();
        let mut visited = 0;
        while let Some((dir, depth)) = dirs.pop() {
            visited += 1;
            if visited > 20_000 {
                break;
            }
            if let Some(text) = read_small(&dir.join("Puppetfile")) {
                for l in text.lines() {
                    if let Some(rest) = l.trim_start().strip_prefix("mod ") {
                        let name = rest.trim_start_matches(['(', ' ', '\'', '"']).split(['\'', '"']).next().unwrap_or("");
                        declared.insert(name.rsplit(['-', '/']).next().unwrap_or(name).to_string());
                    }
                }
            }
            if let Some(v) = read_small(&dir.join("metadata.json")).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
                for d in v["dependencies"].as_array().into_iter().flatten().filter_map(|d| d["name"].as_str()) {
                    declared.insert(d.rsplit(['-', '/']).next().unwrap_or(d).to_string());
                }
            }
            for sub in ["data", "hieradata"] {
                let mut stack = vec![dir.join(sub)];
                while let Some(d) = stack.pop().filter(|_| stack.len() < 200) {
                    for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                        let path = e.path();
                        if e.file_type().is_ok_and(|t| t.is_dir()) {
                            stack.push(path);
                        } else if path.extension().is_some_and(|x| x == "yaml" || x == "yml" || x == "eyaml" || x == "json") {
                            let text = read_small(&path).unwrap_or_default();
                            let mut at = 0;
                            for line in text.split_inclusive('\n') {
                                let key = line.trim_start().trim_start_matches(['"', '\'']);
                                if let Some((key, _)) = key.split_once([':', '"', '\'']).filter(|_| key.contains("::")) {
                                    let end = key.len() + line.len() - line.trim_start().len();
                                    let full = line.trim_start().trim_start_matches(['"', '\'']);
                                    let name = full.split(": ").next().unwrap_or(key).trim_end().trim_end_matches([':', '"', '\'']);
                                    let _ = end;
                                    if name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == ':') {
                                        self.hiera.entry(name.to_string()).or_insert((path.clone(), at));
                                    }
                                }
                                at += line.len();
                            }
                        }
                    }
                }
            }
            let is_module = ["manifests", "templates", "files", "lib", "types", "functions"].iter().any(|s| dir.join(s).is_dir());
            if is_module {
                // The name declared by metadata.json wins over the name of the directory.
                let declared_name = read_small(&dir.join("metadata.json"))
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .and_then(|v| v["name"].as_str().map(String::from));
                if let Some(n) = declared_name {
                    modules.insert(n.rsplit(['-', '/']).next().unwrap_or(&n).to_string(), dir.clone());
                }
                if let Some(n) = dir.file_name().and_then(|n| n.to_str()) {
                    modules.entry(n.rsplit('-').next().unwrap_or(n).to_string()).or_insert_with(|| dir.clone());
                }
            }
            if depth < 4 {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if e.path().is_dir()
                        && !n.starts_with('.')
                        && !SKIP.contains(&n.as_str())
                        && !matches!(n.as_str(), "manifests" | "templates" | "files" | "lib" | "data")
                    {
                        dirs.push((e.path(), depth + 1));
                    }
                }
            }
        }
        self.described = self.roots.iter().any(|r| ["Puppetfile", "metadata.json", "environment.conf"].iter().any(|f| r.join(f).is_file()));
        self.missing = declared.into_iter().filter(|d| !modules.contains_key(d)).collect();
        self.modules = modules;
    }

    /// Is there another definition of the same name in another file?
    pub fn duplicate(&self, name: &str, kinds: &[DefKind], here: Option<&Path>) -> bool {
        let Some(here) = here else { return false };
        let same = |p: &Path| p == here || std::fs::canonicalize(p).ok() == std::fs::canonicalize(here).ok();
        let found: Vec<&Symbol> = self.files.values().flat_map(|f| &f.1).filter(|s| kinds.contains(&s.kind) && s.name == name).collect();
        // Only the definition where Puppet looks for it counts: the others duplicate it.
        let canonical = |p: &Path| {
            let mut parts = name.split("::");
            let module = parts.next().unwrap_or("");
            let tail: Vec<&str> = parts.collect();
            let file = if tail.is_empty() { "init.pp".to_string() } else { format!("{}.pp", tail.join("/")) };
            let p = p.to_string_lossy().replace('\\', "/");
            p.strip_suffix(&format!("/manifests/{file}")).is_some_and(|root| {
                let dir = root.rsplit('/').next().unwrap_or("");
                dir == module || dir.ends_with(&format!("-{module}"))
            })
        };
        !canonical(here) && found.iter().any(|s| !same(&s.path) && canonical(&s.path))
    }

    /// `module/path` -> file under `module/<sub>/`; None when the module is unknown.
    pub fn module_file(&self, spec: &str, sub: &str) -> Option<PathBuf> {
        let (module, rest) = spec.split_once('/')?;
        Some(self.modules.get(module)?.join(sub).join(rest))
    }

    /// Replaces the symbols of a file by those of the buffer being edited.
    pub fn update(&mut self, path: &Path, src: &str) {
        let syms = symbols(path, src);
        // While typing, a broken file must not make its classes disappear.
        if syms.is_empty() && parse(src).error.is_some() {
            return;
        }
        self.files.insert(path.to_path_buf(), (None, syms));
        self.record_calls(path, src);
    }

    fn record_calls(&mut self, path: &Path, src: &str) {
        if path.extension().is_none_or(|e| e != "pp") {
            return;
        }
        let calls = if src.contains("template(") || src.contains("epp(") { template_calls(src) } else { Vec::new() };
        if calls.is_empty() {
            self.calls.remove(path);
        } else {
            self.calls.insert(path.to_path_buf(), calls);
        }
    }

    /// Who uses this template?
    pub fn callers(&self, template: &Path) -> Vec<&Call> {
        let same = |p: &Path| p == template || std::fs::canonicalize(p).ok() == std::fs::canonicalize(template).ok();
        let mut found: Vec<&Call> = self
            .calls
            .values()
            .flatten()
            .filter(|c| self.module_file(&c.spec, "templates").is_some_and(|p| p.file_name() == template.file_name() && same(&p)))
            .collect();
        found.sort_by(|a, b| a.owner.cmp(&b.owner));
        found
    }

    pub fn symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.files.values().flat_map(|(_, s)| s.iter())
    }

    pub fn find(&self, name: &str, kinds: &[DefKind]) -> Option<&Symbol> {
        let name = name.trim_start_matches("::").to_lowercase();
        self.symbols().filter(|s| kinds.contains(&s.kind) && s.name.to_lowercase() == name).min_by_key(|s| &s.path)
    }
}

fn template_calls(src: &str) -> Vec<Call> {
    use crate::parser::{K, Node, children};
    fn declared(n: &Node, set: &mut HashSet<String>) {
        match &n.k {
            K::Assign(l, _) => match &l.k {
                K::Var(v) => {
                    set.insert(v.clone());
                }
                K::Array(a) => a.iter().for_each(|x| {
                    if let K::Var(v) = &x.k {
                        set.insert(v.clone());
                    }
                }),
                _ => {}
            },
            K::Lambda { params, .. } => set.extend(params.iter().map(|p| p.name.clone())),
            _ => {}
        }
        children(n, &mut |c| declared(c, set));
    }
    fn calls(n: &Node, owner: &str, vars: &HashSet<String>, out: &mut Vec<Call>) {
        if let K::Def { name, params, body, .. } = &n.k {
            let mut own: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
            body.iter().for_each(|c| declared(c, &mut own));
            body.iter().for_each(|c| calls(c, name, &own, out));
            return;
        }
        if let K::Call { name, args, .. } = &n.k {
            if let K::Name(f) = &name.k {
                if f == "template" || f == "epp" {
                    for a in args.iter().take(if f == "epp" { 1 } else { args.len() }) {
                        if let K::Str { text: Some(spec), .. } = &a.k {
                            out.push(Call { spec: spec.clone(), owner: owner.to_string(), vars: vars.clone() });
                        }
                    }
                }
            }
        }
        children(n, &mut |c| calls(c, owner, vars, out));
    }
    let ast = parse(src).ast;
    let mut top = HashSet::new();
    ast.iter().for_each(|n| declared(n, &mut top));
    let mut out = Vec::new();
    ast.iter().for_each(|n| calls(n, "", &top, &mut out));
    out
}

fn read_small(p: &Path) -> Option<String> {
    let m = p.metadata().ok()?;
    (m.is_file() && m.len() < MAX_SIZE).then(|| std::fs::read_to_string(p).ok()).flatten()
}

fn symbols(path: &Path, src: &str) -> Vec<Symbol> {
    if path.extension().is_some_and(|e| e == "rb") {
        return ruby_symbols(path, src);
    }
    parse(src)
        .defs
        .into_iter()
        .filter(|d| d.kind != DefKind::Node)
        .map(|d| Symbol {
            kind: d.kind,
            name: d.name,
            open: false,
            sigs: if d.kind == DefKind::Function {
                vec![d.params.iter().map(|p| (p.ty.clone().unwrap_or_else(|| "Any".into()), if p.rest { 2 } else { u8::from(p.default.is_some()) })).collect()]
            } else {
                Vec::new()
            },
            alias: (d.kind == DefKind::TypeAlias).then(|| d.inherits.clone()).flatten(),
            inherits: (d.kind == DefKind::Class).then(|| d.inherits.clone()).flatten(),
            params: d.params,
            doc: d.doc,
            path: path.to_path_buf(),
            offset: d.name_start,
            native: false,
        })
        .collect()
}

/// Types declared with the Resource API: `register_type(name: ..., attributes: {...})`.
fn resource_api(src: &str, new: &dyn Fn(DefKind, String, usize) -> Symbol, out: &mut Vec<Symbol>) {
    let quoted = |t: &str| -> Option<String> {
        let t = t.trim_start();
        let q = t.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        t[1..].split(q).next().map(String::from)
    };
    let mut in_attrs = false;
    let mut offset = 0;
    for line in src.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(name) = t.strip_prefix("name:").and_then(quoted).filter(|_| out.is_empty()) {
            out.push(new(DefKind::Define, name, offset));
        } else if t.starts_with("attributes:") {
            in_attrs = true;
        } else if in_attrs {
            if let (Some((name, rest)), Some(sym)) = (t.split_once(": {"), out.last_mut()) {
                let ty = rest.split_once("type:").and_then(|x| quoted(x.1));
                sym.params.push(Param { name: name.trim().into(), ty, default: None, doc: String::new(), rest: false });
            }
        }
        offset += line.len();
    }
}

/// Rough reading of the types and functions written in Ruby, without running Ruby.
fn ruby_symbols(path: &Path, src: &str) -> Vec<Symbol> {
    let arg = |line: &str, call: &str| -> Option<(usize, String)> {
        let at = line.find(call)?;
        let rest = line[at + call.len()..].trim_start_matches([' ', '(']);
        let rest = rest.strip_prefix([':', '\'', '"'])?;
        let rest = rest.trim_start_matches([':', '\'', '"']);
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).unwrap_or(rest.len());
        Some((at, rest[..end].trim_end_matches(':').to_string()))
    };
    let new = |kind, name, offset| Symbol {
        kind,
        name,
        params: Vec::new(),
        doc: String::new(),
        path: path.to_path_buf(),
        offset,
        native: true,
        open: false,
        sigs: Vec::new(),
        alias: None,
        inherits: None,
    };
    let slash = path.to_string_lossy().replace('\\', "/");
    let mut out: Vec<Symbol> = Vec::new();
    if src.contains("register_type") {
        resource_api(src, &new, &mut out);
        return out;
    }
    // Parameters generated by a loop cannot be seen: then nothing is checked.
    let dynamic = [".each", "instance_eval", "class_eval", "instance_exec", "send("].iter().any(|m| src.contains(m));
    let mut offset = 0;
    let mut values: Vec<String> = Vec::new();
    for line in src.split_inclusive('\n') {
        let t = line.trim_start();
        if !t.starts_with('#') {
            if slash.contains("/lib/puppet/type/") {
                if let Some((at, name)) = arg(line, "newtype") {
                    out.push(new(DefKind::Define, name, offset + at));
                    out[0].open = dynamic;
                } else if let Some(sym) = out.last_mut() {
                    let param = arg(line, "newparam").or_else(|| arg(line, "newproperty")).map(|x| x.1);
                    let param = param.or_else(|| t.starts_with("ensurable").then(|| "ensure".into()));
                    if let Some(name) = param {
                        values.clear();
                        sym.params.push(Param { name, ty: None, default: None, doc: String::new(), rest: false });
                    } else if t.starts_with("newvalue") {
                        let list = t.split_once([' ', '(']).map_or("", |x| x.1);
                        for v in list.split(',') {
                            let v = v.trim().trim_end_matches(')').trim_start_matches(':').trim_matches(['\'', '"']);
                            if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                                values.push(format!("'{v}'"));
                            }
                        }
                        // "Values": closed list declared by newvalues.
                        if let Some(p) = sym.params.last_mut() {
                            if !list.contains('/') {
                                p.ty = Some(format!("Values[{}]", values.join(", ")));
                            } else {
                                p.ty = None;
                            }
                        }
                    }
                }
            } else if let Some((at, name)) = arg(line, "create_function").or_else(|| arg(line, "newfunction")) {
                out.push(new(DefKind::Function, name, offset + at));
            } else if let Some(sym) = out.last_mut() {
                if t.starts_with("dispatch ") {
                    sym.sigs.push(Vec::new());
                } else if let Some(sig) = sym.sigs.last_mut() {
                    let kind = [
                        ("param ", 0),
                        ("required_param ", 0),
                        ("optional_param ", 1),
                        ("repeated_param ", 2),
                        ("optional_repeated_param ", 2),
                        ("required_repeated_param ", 2),
                    ]
                    .iter()
                    .find(|k| t.starts_with(k.0));
                    if let Some((call, kind)) = kind {
                        let rest = t[call.len()..].trim_start();
                        if let Some(q) = rest.chars().next().filter(|c| matches!(c, '\'' | '"')) {
                            let ty = rest[1..].split(q).next().unwrap_or("Any");
                            sig.push((ty.to_string(), *kind));
                        }
                    }
                }
            }
        }
        offset += line.len();
    }
    out
}
