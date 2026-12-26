//! Résolution des noms pour aller à la définition, lister les références et
//! renommer : chaque fichier produit la liste de ses « occurrences ».

use crate::builtins::Builtins;
use crate::epp::parse_epp;
use crate::index::Index;
use crate::parser::{children, parse, DefKind, NParam, Node, ResKind, K};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    /// Paramètre ou variable d'une classe ou d'un define.
    Member(String, String),
    /// Variable propre à un fichier : (fichier, début de la portée, nom).
    Local(PathBuf, usize, String),
    /// Classe ou define.
    Class(String),
    Function(String),
    TypeAlias(String),
    Resource(String, String),
    File(PathBuf),
}

#[derive(Debug)]
pub struct Occ {
    pub key: Key,
    pub s: usize,
    pub e: usize,
    pub def: bool,
}

const SYSTEM: &[&str] = &[
    "facts", "trusted", "server_facts", "title", "name", "module_name", "caller_module_name", "environment",
    "settings", "clientcert", "clientversion", "clientnoop", "servername", "serverip", "serverversion",
];

/// Variables déclarées par une classe ou un define (paramètres et affectations).
fn declared(params: &[NParam], body: &[Node]) -> HashSet<String> {
    let mut set: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
    fn go(n: &Node, set: &mut HashSet<String>) {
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
            K::Lambda { .. } => return,
            _ => {}
        }
        children(n, &mut |c| go(c, set));
    }
    body.iter().for_each(|n| go(n, &mut set));
    set
}

struct Walk<'a> {
    src: &'a str,
    path: &'a Path,
    index: &'a Index,
    builtins: &'a Builtins,
    out: Vec<Occ>,
    /// Classe ou define courant, avec ses variables.
    owner: Option<(String, HashSet<String>)>,
    parent: Option<String>,
    /// Portées locales (node, lambdas) : (début, variables).
    scopes: Vec<(usize, HashSet<String>)>,
    seen: HashSet<Key>,
}

impl Walk<'_> {
    fn add(&mut self, key: Key, s: usize, e: usize, def: bool) {
        self.out.push(Occ { key, s, e, def });
    }

    /// Plage du dernier segment `name` dans `s..e`.
    fn find(&self, s: usize, e: usize, name: &str) -> Option<(usize, usize)> {
        let text = self.src.get(s..e)?;
        let at = s + text.rfind(name)?;
        Some((at, at + name.len()))
    }

    fn inherited(&self, class: &str, var: &str, depth: usize) -> Option<String> {
        let sym = self.index.find(class, &[DefKind::Class])?;
        if sym.params.iter().any(|p| p.name == var) {
            return Some(class.to_string());
        }
        let text = std::fs::read_to_string(&sym.path).ok()?;
        for n in &parse(&text).ast {
            if let K::Def { name, params, body, .. } = &n.k {
                if name == class && declared(params, body).contains(var) {
                    return Some(class.to_string());
                }
            }
        }
        (depth < 5).then(|| self.inherited(sym.inherits.as_deref()?, var, depth + 1)).flatten()
    }

    fn key_of(&self, name: &str) -> Option<Key> {
        if SYSTEM.contains(&name) || name.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if let Some((s, _)) = self.scopes.iter().rev().find(|s| s.1.contains(name)) {
            return Some(Key::Local(self.path.into(), *s, name.into()));
        }
        if let Some((owner, vars)) = &self.owner {
            if vars.contains(name) {
                return Some(Key::Member(owner.clone(), name.into()));
            }
            if let Some(class) = self.parent.as_deref().and_then(|p| self.inherited(p, name, 0)) {
                return Some(Key::Member(class, name.into()));
            }
        }
        Some(Key::Local(self.path.into(), 0, name.into()))
    }

    fn variable(&mut self, name: &str, s: usize, e: usize, def: bool) {
        let bare = name.trim_start_matches("::");
        if let Some((class, var)) = bare.rsplit_once("::") {
            if class == "settings" {
                return;
            }
            if let Some((a, b)) = self.find(s, e, var) {
                // La variable peut être héritée d'une classe parente.
                let owner = self.inherited(class, var, 0).unwrap_or_else(|| class.to_string());
                self.add(Key::Member(owner, var.into()), a, b, false);
                if let Some((x, y)) = self.find(s, a, class) {
                    self.add(Key::Class(class.into()), x, y, false);
                }
            }
            return;
        }
        let key = if name.starts_with("::") { Some(Key::Local(self.path.into(), 0, bare.into())) } else { self.key_of(bare) };
        if let (Some(key), Some((a, b))) = (key, self.find(s, e, bare)) {
            let first = def && self.seen.insert(key.clone());
            self.add(key, a, b, first);
        }
    }

    /// Nom de classe écrit dans une chaîne ou un mot nu.
    fn class_name(&mut self, n: &Node) {
        match &n.k {
            K::Array(a) => a.iter().for_each(|x| self.class_name(x)),
            K::Name(x) | K::Str { text: Some(x), .. } => {
                let bare = x.trim_start_matches("::");
                if let Some((a, b)) = self.find(n.s, n.e, bare) {
                    self.add(Key::Class(bare.into()), a, b, false);
                }
            }
            _ => self.walk(n),
        }
    }

    fn file(&mut self, n: &Node, path: Option<PathBuf>) {
        if let Some(p) = path.filter(|p| p.is_file()) {
            self.add(Key::File(p), n.s, n.e, false);
        }
    }

    fn param(&mut self, p: &NParam, key: Key) {
        self.add(key, p.s + 1, p.s + 1 + p.name.len(), true);
        if let Some(d) = &p.default {
            self.walk(d);
        }
        if let Some(t) = &p.ty {
            self.walk(t);
        }
    }

    /// Étiquettes « @param » du commentaire qui précède la définition.
    fn doc_tags(&mut self, start: usize, owner: &str) {
        let mut end = self.src[..start].rfind('\n').map_or(0, |p| p + 1);
        while end > 0 {
            let from = self.src[..end - 1].rfind('\n').map_or(0, |p| p + 1);
            let line = &self.src[from..end - 1];
            if !line.trim_start().starts_with('#') {
                break;
            }
            if let Some(at) = line.find("@param ") {
                let rest = &line[at + 7..];
                // « @param [Type] nom » ou « @param nom ».
                let skip = if rest.starts_with('[') { rest.find("] ").map_or(0, |p| p + 2) } else { 0 };
                let name: String = rest[skip..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                if !name.is_empty() {
                    let s = from + at + 7 + skip;
                    self.add(Key::Member(owner.into(), name.clone()), s, s + name.len(), false);
                }
            }
            end = from;
        }
    }

    fn walk(&mut self, n: &Node) {
        match &n.k {
            K::Var(name) => self.variable(name, n.s, n.e, false),
            K::Assign(l, r) => {
                self.walk(r);
                match &l.k {
                    K::Var(v) => self.variable(v, l.s, l.e, true),
                    K::Array(a) => a.iter().for_each(|x| match &x.k {
                        K::Var(v) => self.variable(v, x.s, x.e, true),
                        _ => self.walk(x),
                    }),
                    _ => self.walk(l),
                }
            }
            K::Def { kind, name, name_s, params, parent, body, .. } => {
                let e = *name_s + name.len();
                let key = match kind {
                    DefKind::Function => Key::Function(name.clone()),
                    _ => Key::Class(name.clone()),
                };
                if let Some((a, b)) = self.find(*name_s, e + 2, name) {
                    self.add(key, a, b, true);
                }
                self.doc_tags(n.s, name);
                let old = (self.owner.take(), self.parent.take(), std::mem::take(&mut self.scopes));
                self.parent = parent.as_ref().map(|p| p.0.trim_start_matches("::").to_string());
                if let Some((p, s)) = parent {
                    let bare = p.trim_start_matches("::");
                    if let Some((a, b)) = self.find(*s, *s + p.len(), bare) {
                        self.add(Key::Class(bare.into()), a, b, false);
                    }
                }
                if matches!(kind, DefKind::Class | DefKind::Define) {
                    self.owner = Some((name.clone(), declared(params, body)));
                    for p in params {
                        self.param(p, Key::Member(name.clone(), p.name.clone()));
                    }
                } else {
                    self.scopes.push((n.s, declared(params, body)));
                    for p in params {
                        self.param(p, Key::Local(self.path.into(), n.s, p.name.clone()));
                    }
                }
                body.iter().for_each(|c| self.walk(c));
                (self.owner, self.parent, self.scopes) = old;
            }
            K::TypeAlias(name, name_s, value) => {
                self.add(Key::TypeAlias(name.clone()), *name_s, *name_s + name.len(), true);
                self.walk(value);
            }
            K::NodeDef(_, body) => {
                self.scopes.push((n.s, declared(&[], body)));
                body.iter().for_each(|c| self.walk(c));
                self.scopes.pop();
            }
            K::Lambda { params, body } => {
                // Les variables déjà visibles restent celles de la portée englobante.
                let mut vars: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
                let outer: HashSet<String> = self.owner.iter().flat_map(|o| o.1.iter().cloned()).chain(self.scopes.iter().flat_map(|s| s.1.iter().cloned())).collect();
                vars.extend(declared(&[], body).into_iter().filter(|v| !outer.contains(v)));
                self.scopes.push((n.s, vars));
                for p in params {
                    self.param(p, Key::Local(self.path.into(), n.s, p.name.clone()));
                }
                body.iter().for_each(|c| self.walk(c));
                self.scopes.pop();
            }
            K::Call { name, args, lambda } => {
                match &name.k {
                    K::Name(f) => {
                        let f = f.as_str();
                        if self.index.find(f, &[DefKind::Function]).is_some() {
                            self.add(Key::Function(f.into()), name.s, name.e, false);
                        }
                        self.call(f, args);
                    }
                    _ => {
                        self.walk(name);
                        args.iter().for_each(|a| self.walk(a));
                    }
                }
                if let Some(l) = lambda {
                    self.walk(l);
                }
            }
            K::Method { recv, args, lambda, .. } => {
                self.walk(recv);
                args.iter().for_each(|a| self.walk(a));
                if let Some(l) = lambda {
                    self.walk(l);
                }
            }
            K::Resource { ty, kind, bodies, .. } => self.resource(ty, *kind, bodies),
            K::Access(base, items) => {
                let K::Type(t) = &base.k else {
                    self.walk(base);
                    items.iter().for_each(|i| self.walk(i));
                    return;
                };
                let lower = t.to_lowercase();
                if t == "Class" {
                    items.iter().for_each(|i| self.class_name(i));
                } else if self.builtins.types.contains_key(&lower) || self.index.find(&lower, &[DefKind::Define]).is_some() {
                    if !self.builtins.types.contains_key(&lower) {
                        self.add(Key::Class(lower.clone()), base.s, base.e, false);
                    }
                    for i in items {
                        match &i.k {
                            K::Name(x) | K::Str { text: Some(x), .. } => self.add(Key::Resource(lower.clone(), x.clone()), i.s, i.e, false),
                            _ => self.walk(i),
                        }
                    }
                } else {
                    self.walk(base);
                    items.iter().for_each(|i| self.walk(i));
                }
            }
            K::Type(t) => {
                if self.index.find(t, &[DefKind::TypeAlias]).is_some() {
                    self.add(Key::TypeAlias(t.clone()), n.s, n.e, false);
                } else if self.index.find(&t.to_lowercase(), &[DefKind::Define]).is_some() {
                    self.add(Key::Class(t.to_lowercase()), n.s, n.e, false);
                }
            }
            _ => children(n, &mut |c| self.walk(c)),
        }
    }

    fn call(&mut self, f: &str, args: &[Node]) {
        let text = |n: &Node| match &n.k {
            K::Str { text: Some(t), .. } => Some(t.clone()),
            _ => None,
        };
        match f {
            "include" | "require" | "contain" => return args.iter().for_each(|a| self.class_name(a)),
            "epp" | "template" | "file" => {
                if let Some(spec) = args.first().and_then(text) {
                    let sub = if f == "file" { "files" } else { "templates" };
                    let path = self.index.module_file(&spec, sub);
                    self.file(&args[0], path.clone());
                    // Les clés passées à epp() désignent les paramètres du gabarit.
                    if let (Some(path), Some(K::Hash(pairs))) = (path.filter(|_| f == "epp"), args.get(1).map(|a| &a.k)) {
                        for (k, _) in pairs {
                            if let Some(name) = text(k) {
                                if let Some((a, b)) = self.find(k.s, k.e, &name) {
                                    self.add(Key::Local(path.clone(), 0, name), a, b, false);
                                }
                            }
                        }
                    }
                }
            }
            "defined" | "getvar" => {
                for a in args {
                    let Some(value) = text(a) else { continue };
                    let name = value.trim_start_matches('$').trim_start_matches("::");
                    if f == "getvar" || value.starts_with('$') {
                        if let Some((class, var)) = name.split('.').next().unwrap_or(name).rsplit_once("::") {
                            if let Some(at) = self.src.get(a.s..a.e).and_then(|t| t.find(name)).map(|p| a.s + p) {
                                let v = at + class.len() + 2;
                                self.add(Key::Class(class.into()), at, at + class.len(), false);
                                let owner = self.inherited(class, var, 0).unwrap_or_else(|| class.to_string());
                                self.add(Key::Member(owner, var.into()), v, v + var.len(), false);
                            }
                        }
                    } else if self.index.find(name, &[DefKind::Class]).is_some() {
                        self.class_name(a);
                    }
                }
            }
            _ => {}
        }
        args.iter().for_each(|a| self.walk(a));
    }

    fn resource(&mut self, ty: &Node, kind: ResKind, bodies: &[crate::parser::NBody]) {
        let name = match &ty.k {
            K::Name(x) => x.trim_start_matches("::").to_string(),
            K::Type(x) => x.to_lowercase(),
            K::Access(b, _) => {
                self.walk(ty);
                match &b.k {
                    K::Type(x) => x.to_lowercase(),
                    _ => return,
                }
            }
            _ => return self.walk(ty),
        };
        let builtin = self.builtins.types.contains_key(&name);
        if !builtin && name != "class" && !matches!(ty.k, K::Access(..)) {
            if let Some((a, b)) = self.find(ty.s, ty.e, ty.e.checked_sub(ty.s).and(self.src.get(ty.s..ty.e)).unwrap_or(&name).trim_start_matches("::")) {
                self.add(Key::Class(name.clone()), a, b, false);
            }
        }
        for body in bodies {
            let mut owner = (!builtin).then(|| name.clone());
            if let Some(t) = &body.title {
                if name == "class" {
                    owner = match &t.k {
                        K::Name(x) | K::Str { text: Some(x), .. } => Some(x.trim_start_matches("::").to_string()),
                        _ => None,
                    };
                    self.class_name(t);
                } else {
                    if let (true, ResKind::Normal, K::Name(x) | K::Str { text: Some(x), .. }) = (kind == ResKind::Normal, kind, &t.k) {
                        self.add(Key::Resource(name.clone(), x.clone()), t.s, t.e, true);
                    }
                    self.walk(t);
                }
            }
            for a in &body.attrs {
                if let Some(owner) = owner.as_ref().filter(|o| *o != "class" && a.name != "*") {
                    if !self.builtins.metaparams.contains_key(&a.name) {
                        self.add(Key::Member(owner.clone(), a.name.clone()), a.s, a.s + a.name.len(), false);
                    }
                }
                if a.name == "source" {
                    if let K::Str { text: Some(u), .. } = &a.value.k {
                        let path = u.strip_prefix("puppet:///modules/").and_then(|s| self.index.module_file(s, "files"));
                        self.file(&a.value, path);
                    }
                }
                self.walk(&a.value);
            }
        }
    }
}

/// Dans un gabarit ERB, « @x » désigne la variable x de chaque classe qui l'appelle.
fn erb(w: &mut Walk) {
    let t = crate::erb::parse_erb(w.src);
    let callers: Vec<_> = w.index.callers(w.path).into_iter().cloned().collect();
    let assigned: HashSet<&str> = t.refs.iter().filter(|r| r.assigned).map(|r| r.name.as_str()).collect();
    for r in &t.refs {
        if let Some((class, var)) = r.name.rsplit_once("::") {
            let owner = w.inherited(class, var, 0).unwrap_or_else(|| class.to_string());
            let v = r.end - var.len();
            w.add(Key::Class(class.into()), r.start, r.start + class.len(), false);
            w.add(Key::Member(owner, var.into()), v, r.end, false);
            continue;
        }
        let mut keys: Vec<Key> = Vec::new();
        if !assigned.contains(r.name.as_str()) {
            for c in &callers {
                let owner = if c.owner.is_empty() {
                    None
                } else if c.vars.contains(&r.name) {
                    Some(c.owner.clone())
                } else {
                    w.inherited(&c.owner, &r.name, 0)
                };
                let key = match owner {
                    Some(o) => Key::Member(o, r.name.clone()),
                    None if c.vars.contains(&r.name) => Key::Local(w.path.into(), 0, r.name.clone()),
                    None => continue,
                };
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        if keys.is_empty() {
            keys.push(Key::Local(w.path.into(), 0, r.name.clone()));
        }
        for key in keys {
            w.add(key, r.start, r.end, false);
        }
    }
}

/// Clés Hiera `classe::param:` d'un fichier de données.
fn hiera(src: &str, out: &mut Vec<Occ>) {
    let mut at = 0;
    for line in src.split_inclusive('\n') {
        let key = line.trim_start_matches(['"', '\'']);
        let quote = line.len() - key.len();
        let name: String = key.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == ':').collect();
        let name = name.trim_end_matches(':');
        if let Some((class, param)) = name.rsplit_once("::") {
            let s = at + quote;
            out.push(Occ { key: Key::Class(class.into()), s, e: s + class.len(), def: false });
            let p = s + class.len() + 2;
            out.push(Occ { key: Key::Member(class.into(), param.into()), s: p, e: p + param.len(), def: false });
        }
        at += line.len();
    }
}

pub fn occurrences(path: &Path, src: &str, index: &Index, builtins: &Builtins) -> Vec<Occ> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut w = Walk { src, path, index, builtins, out: Vec::new(), owner: None, parent: None, scopes: Vec::new(), seen: HashSet::new() };
    match ext {
        "yaml" | "yml" | "eyaml" => hiera(src, &mut w.out),
        "erb" => erb(&mut w),
        "epp" => {
            let t = parse_epp(src);
            for p in t.params.iter().flatten() {
                w.param(p, Key::Local(path.into(), 0, p.name.clone()));
                w.seen.insert(Key::Local(path.into(), 0, p.name.clone()));
            }
            t.parsed.ast.iter().for_each(|n| w.walk(n));
        }
        _ => parse(src).ast.iter().for_each(|n| w.walk(n)),
    }
    w.out
}

/// Fichiers du projet susceptibles de contenir des références.
pub fn workspace_files(index: &Index) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = index.roots.iter().map(|r| (r.clone(), 0)).collect();
    let mut seen = HashSet::new();
    while let Some((dir, depth)) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if depth < 10 && !name.starts_with('.') && !matches!(name.as_str(), "vendor" | "pkg" | "spec" | "fixtures" | "node_modules") {
                    stack.push((path, depth + 1));
                }
            } else if path.extension().is_some_and(|x| ["pp", "epp", "erb", "yaml", "yml", "eyaml"].iter().any(|k| x == *k))
                && e.metadata().is_ok_and(|m| m.len() < 1_000_000)
                && seen.insert(path.clone())
                && out.len() < 5000
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}
