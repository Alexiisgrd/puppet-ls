//! Complétion : on déduit le contexte à partir des jetons situés avant le curseur.

use crate::builtins::{Builtins, DATA_TYPES, FACTS, KEYWORDS};
use crate::index::{Index, Symbol};
use crate::lexer::{lex, Kind, Token};
use crate::parser::{parse, DefKind, Parsed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Keyword,
    Class,
    Resource,
    Function,
    Variable,
    Param,
    Value,
    Type,
}

#[derive(Debug, Clone)]
pub struct Item {
    /// Texte proposé à partir de `start`.
    pub word: String,
    pub full: String,
    pub kind: ItemKind,
    pub detail: String,
    pub doc: String,
    /// Début (octet) du texte remplacé.
    pub start: usize,
    /// Texte à ajouter devant `start` (espace de noms manquant).
    pub prefix: Option<(usize, String)>,
    pub snippet: Option<String>,
    rank: u8,
}

struct Ctx<'a> {
    src: &'a str,
    /// Jetons significatifs avant le mot en cours.
    toks: Vec<Token>,
    /// Indices des ouvrants non refermés.
    stack: Vec<usize>,
    /// Début du mot en cours (espace de noms compris).
    word_start: usize,
    cursor: usize,
}

impl<'a> Ctx<'a> {
    fn text(&self, i: usize) -> &'a str {
        self.toks[i].text(self.src)
    }
    fn is(&self, i: usize, s: &str) -> bool {
        self.toks[i].is(self.src, s)
    }
    fn last(&self) -> Option<usize> {
        self.toks.len().checked_sub(1)
    }
}

fn brackets(src: &str, toks: &[Token]) -> Vec<usize> {
    let mut st: Vec<usize> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if t.kind != Kind::Op {
            continue;
        }
        match t.text(src) {
            "{" | "[" | "(" => st.push(i),
            "}" | "]" | ")" => {
                let open = match t.text(src) {
                    "}" => "{",
                    "]" => "[",
                    _ => "(",
                };
                if let Some(p) = st.iter().rposition(|&k| toks[k].text(src) == open) {
                    st.truncate(p);
                }
            }
            _ => {}
        }
    }
    st
}

struct Builder<'a> {
    items: Vec<Item>,
    ns: &'a str,
    leaf: String,
    ns_start: usize,
    leaf_start: usize,
}

impl Builder<'_> {
    /// Ajoute `full` s'il correspond à ce qui est tapé. Le mot proposé commence toujours
    /// par le dernier segment tapé : c'est ce qu'exigent ALE et la plupart des clients.
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, full: &str, kind: ItemKind, detail: &str, doc: &str, rank: u8) {
        let lower = full.to_lowercase();
        let ns = self.ns.to_lowercase();
        if !lower.starts_with(&ns) {
            return;
        }
        let rest = &full[ns.len()..];
        let low_rest = &lower[ns.len()..];
        let (word, prefix, extra) = if low_rest.starts_with(&self.leaf) {
            (rest.to_string(), None, 0)
        } else if self.ns.is_empty() && !self.leaf.is_empty() {
            // « expl » doit trouver « foo::explosion ».
            let hit = full.match_indices("::").map(|(p, _)| p + 2).find(|&p| lower[p..].starts_with(&self.leaf));
            match hit {
                Some(p) => (full[p..].to_string(), Some((self.ns_start, full[..p].to_string())), 1),
                None => return,
            }
        } else {
            return;
        };
        self.items.push(Item {
            word,
            full: full.to_string(),
            kind,
            detail: detail.to_string(),
            doc: doc.to_string(),
            start: self.leaf_start,
            prefix,
            snippet: None,
            rank: rank * 2 + extra,
        });
    }
}

fn signature(s: &Symbol) -> String {
    let params: Vec<String> = s
        .params
        .iter()
        .map(|p| match &p.ty {
            Some(t) => format!("{t} ${}", p.name),
            None => format!("${}", p.name),
        })
        .collect();
    format!("({})", params.join(", "))
}

pub fn describe(s: &Symbol) -> String {
    let what = match s.kind {
        DefKind::Class => "class",
        DefKind::Define if s.native => "type natif",
        DefKind::Define => "define",
        DefKind::Function => "function",
        DefKind::Plan => "plan",
        DefKind::TypeAlias => "type",
        DefKind::Node => "node",
    };
    format!("{what} {}", s.name)
}

pub struct Request<'a> {
    pub src: &'a str,
    pub cursor: usize,
    pub builtins: &'a Builtins,
    pub index: &'a Index,
}

pub fn complete(r: &Request) -> Vec<Item> {
    let before = &r.src[..r.cursor];
    let mut all = lex(before);
    // Dans un commentaire : rien.
    if all.last().is_some_and(|t| t.kind == Kind::Comment && t.end == r.cursor) {
        let t = all[all.len() - 1];
        if t.text(before).starts_with('#') || t.unterminated {
            return Vec::new();
        }
    }
    let parsed = parse(r.src);

    // Le mot en cours : lettres, chiffres, « _ », « : » et « $ » juste avant le curseur.
    let bytes = before.as_bytes();
    let mut ws = r.cursor;
    while ws > 0 && (bytes[ws - 1].is_ascii_alphanumeric() || matches!(bytes[ws - 1], b'_' | b':')) {
        ws -= 1;
    }
    // Le « : » qui suit un titre de ressource ne fait pas partie du mot.
    while ws < r.cursor && bytes[ws] == b':' && !before[ws..].starts_with("::") {
        ws += 1;
    }
    let dollar = ws > 0 && bytes[ws - 1] == b'$';
    let brace_var = bytes[..ws].ends_with(b"${");
    let typed = &before[ws..r.cursor];
    let leaf_at = typed.rfind("::").map_or(0, |p| p + 2);
    let (ns, leaf) = typed.split_at(leaf_at);
    let mut b = Builder {
        items: Vec::new(),
        ns,
        leaf: leaf.to_lowercase(),
        ns_start: ws,
        leaf_start: ws + leaf_at,
    };

    // Chaîne en cours de frappe.
    let open_string = all
        .last()
        .copied()
        .filter(|t| t.end == r.cursor && matches!(t.kind, Kind::SStr | Kind::DStr) && t.unterminated);

    if dollar || brace_var {
        if open_string.is_some_and(|t| t.kind == Kind::SStr) {
            return Vec::new();
        }
        variables(r, &parsed, &mut b, dollar);
        return finish(b);
    }

    let limit = open_string.map_or(ws, |t| t.start);
    all.retain(|t| t.kind != Kind::Comment && t.end <= limit);
    let stack = brackets(before, &all);
    let c = Ctx { src: before, toks: all, stack, word_start: ws, cursor: r.cursor };

    if open_string.is_some() {
        in_string(r, &c, &mut b);
    } else {
        in_code(r, &parsed, &c, &mut b);
    }
    finish(b)
}

fn finish(b: Builder) -> Vec<Item> {
    let mut items = b.items;
    items.sort_by(|a, b| (a.rank, &a.full, &a.word).cmp(&(b.rank, &b.full, &b.word)));
    items.dedup_by(|a, b| a.full == b.full && a.kind == b.kind);
    items
}

fn classes(r: &Request, b: &mut Builder, rank: u8) {
    for s in r.index.symbols().filter(|s| s.kind == DefKind::Class) {
        let doc = format!("{}{}\n{}", describe(s), signature(s), s.doc);
        b.add(&s.name, ItemKind::Class, &format!("class {}", s.name), &doc, rank);
    }
}

fn expects_class(c: &Ctx) -> bool {
    let Some(mut i) = c.last() else { return false };
    // include a, b, |
    loop {
        match c.text(i) {
            "include" | "require" | "contain" => {
                return i + 1 >= c.toks.len() || !matches!(c.text(i + 1), "=>");
            }
            "inherits" => return true,
            "(" | "[" if i > 0 => return matches!(c.text(i - 1), "include" | "require" | "contain" | "Class"),
            "," if i >= 2 => i -= 2,
            _ => return false,
        }
    }
}

fn in_string(r: &Request, c: &Ctx, b: &mut Builder) {
    let Some(i) = c.last() else { return };
    if expects_class(c) {
        return classes(r, b, 0);
    }
    if c.is(i, "{") && i > 0 && c.is(i - 1, "class") {
        return classes(r, b, 0);
    }
    if c.is(i, "[") && i > 0 {
        match c.text(i - 1) {
            "$facts" => {
                for f in FACTS {
                    b.add(f, ItemKind::Value, "fact", "", 0);
                }
            }
            "$trusted" => {
                for f in ["authenticated", "certname", "domain", "extensions", "hostname", "external"] {
                    b.add(f, ItemKind::Value, "$trusted", "", 0);
                }
            }
            _ => {}
        }
    }
}

fn variables(r: &Request, parsed: &Parsed, b: &mut Builder, dollar: bool) {
    // ALE considère « $ » comme partie du mot : il faut donc le reprendre dans la proposition.
    let shift = usize::from(dollar && b.ns.is_empty());
    let sigil = if shift == 1 { "$" } else { "" };
    let mut found: Vec<(String, String, u8)> = Vec::new();
    for v in &parsed.vars {
        if v.scope.0 <= r.cursor && r.cursor <= v.scope.1 && v.offset + v.name.len() + 1 < r.cursor {
            found.push((v.name.clone(), if v.param { "paramètre" } else { "variable locale" }.into(), 0));
        }
    }
    // Paramètres hérités de la classe parente.
    let current = parsed.defs.iter().find(|d| d.start <= r.cursor && r.cursor <= d.end);
    if let Some(parent) = current.and_then(|d| d.inherits.as_deref())
        && let Some(s) = r.index.find(parent, &[DefKind::Class]) {
            for p in &s.params {
                found.push((p.name.clone(), format!("hérité de {parent}"), 1));
            }
        }
    for name in ["facts", "trusted", "server_facts", "title", "name", "module_name", "environment"] {
        found.push((name.into(), "OpenVox".into(), 2));
    }
    if !b.ns.is_empty() {
        for s in r.index.symbols().filter(|s| s.kind == DefKind::Class) {
            for p in &s.params {
                found.push((format!("{}::{}", s.name, p.name), format!("paramètre de {}", s.name), 1));
            }
        }
    }
    found.sort_by_key(|x| x.2);
    let mut seen = std::collections::HashSet::new();
    for (name, detail, rank) in found {
        if !seen.insert(name.clone()) {
            continue;
        }
        let ns = b.ns.to_lowercase();
        if name.to_lowercase().starts_with(&format!("{ns}{}", b.leaf)) {
            let word = format!("{sigil}{}", &name[ns.len()..]);
            b.items.push(Item {
                word,
                full: format!("${name}"),
                kind: ItemKind::Variable,
                detail,
                doc: String::new(),
                start: b.leaf_start - shift,
                prefix: None,
                snippet: None,
                rank,
            });
        }
    }
}

/// La ressource ou la liste de paramètres qui entoure le curseur.
enum Enclosing {
    /// Corps de ressource : type, titre de classe éventuel, indice de l'accolade.
    Resource { ty: String, class: Option<String>, open: usize },
    ParamList,
    Other,
}

fn enclosing(c: &Ctx) -> Enclosing {
    let Some(&open) = c.stack.last() else { return Enclosing::Other };
    if open == 0 {
        return Enclosing::Other;
    }
    let p = open - 1;
    if c.is(open, "(") {
        let is_def = p >= 1 && matches!(c.text(p - 1), "class" | "define" | "function" | "plan");
        return if is_def { Enclosing::ParamList } else { Enclosing::Other };
    }
    if !c.is(open, "{") {
        return Enclosing::Other;
    }
    let starts_statement = |i: usize| {
        i == 0 || c.toks[i].bol || matches!(c.text(i - 1), "{" | "}" | ";" | "->" | "~>" | "<-" | "<~" | "@" | "@@")
    };
    let t = c.toks[p];
    if c.is(p, "class") {
        let title = c.toks.get(open + 1).map(|t| t.text(c.src).trim_matches(['\'', '"']).to_string());
        let has_title = c.toks.get(open + 2).is_some_and(|t| t.text(c.src) == ":");
        return Enclosing::Resource { ty: "class".into(), class: title.filter(|_| has_title), open };
    }
    let keyword = KEYWORDS.iter().any(|k| k.0 == c.text(p));
    if t.kind == Kind::Name && !keyword && starts_statement(p) {
        return Enclosing::Resource { ty: c.text(p).to_string(), class: None, open };
    }
    if t.kind == Kind::TypeName && starts_statement(p) {
        return Enclosing::Resource { ty: c.text(p).to_lowercase(), class: None, open };
    }
    if c.is(p, "]") {
        // File['x'] { ... }
        let mut depth = 0;
        for i in (0..p).rev() {
            if c.is(i, "]") {
                depth += 1;
            } else if c.is(i, "[") {
                if depth == 0 {
                    if i > 0 && c.toks[i - 1].kind == Kind::TypeName && starts_statement(i - 1) {
                        return Enclosing::Resource { ty: c.text(i - 1).to_lowercase(), class: None, open };
                    }
                    break;
                }
                depth -= 1;
            }
        }
    }
    Enclosing::Other
}

/// (nom, détail, documentation) des paramètres d'un type, d'un define ou d'une classe.
fn params_of(r: &Request, ty: &str, class: Option<&str>) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    if let Some(t) = r.builtins.types.get(ty) {
        for (n, p) in &t.params {
            let detail = if p.namevar { "namevar".into() } else { p.values.join("|") };
            out.push((n.clone(), detail, p.doc.clone()));
        }
    } else {
        let sym = match class {
            Some(c) if ty == "class" => r.index.find(c, &[DefKind::Class]),
            _ => r.index.find(ty, &[DefKind::Define]),
        };
        if let Some(s) = sym {
            for p in &s.params {
                let mut detail = p.ty.clone().unwrap_or_default();
                match &p.default {
                    Some(d) => detail = format!("{detail} = {d}"),
                    None if !s.native && !p.ty.as_deref().is_some_and(|t| t.starts_with("Optional")) => {
                        detail = format!("{detail} (requis)")
                    }
                    None => {}
                }
                out.push((p.name.clone(), detail.trim().to_string(), p.doc.clone()));
            }
        }
    }
    out
}

fn in_code(r: &Request, parsed: &Parsed, c: &Ctx, b: &mut Builder) {
    if expects_class(c) {
        return classes(r, b, 0);
    }
    let prev = c.last();
    let enc = enclosing(c);

    if let Some(i) = prev {
        // class nom| : proposer le nom imposé par l'autoloader est inutile ici.
        if matches!(c.text(i), "class" | "define" | "function" | "node") && !c.is(i, "{") {
            return;
        }
        // nom => |
        if c.is(i, "=>") && i > 0 {
            if let Enclosing::Resource { ty, class, .. } = &enc {
                let attr = c.text(i - 1);
                if let Some(t) = r.builtins.types.get(ty.as_str()) {
                    if let Some(p) = t.params.get(attr) {
                        for v in &p.values {
                            b.add(v, ItemKind::Value, &format!("{ty}.{attr}"), "", 0);
                        }
                    }
                } else if let Some((_, detail, _)) = params_of(r, ty, class.as_deref()).iter().find(|p| p.0 == attr)
                    && (detail.starts_with("Boolean") || detail.starts_with("Optional[Boolean")) {
                        for v in ["true", "false"] {
                            b.add(v, ItemKind::Value, "Boolean", "", 0);
                        }
                    }
            }
            if matches!(c.text(i - 1), "require" | "before" | "subscribe" | "notify") {
                for t in r.builtins.types.keys() {
                    b.add(&capitalize(t), ItemKind::Type, "référence", "", 1);
                }
                b.add("Class", ItemKind::Type, "référence", "", 0);
            }
        }
    }

    // Nom d'attribut dans un corps de ressource.
    if let (Enclosing::Resource { ty, class, open }, Some(i)) = (&enc, prev) {
        let first_in_default = i == *open && *open > 0 && c.toks[*open - 1].kind == Kind::TypeName;
        if c.is(i, ":") || (c.is(i, ",") && c.stack.last() == Some(open)) || first_in_default {
            let used: Vec<&str> = (*open..=i)
                .rev()
                .take_while(|&k| !c.is(k, ";"))
                .filter(|&k| c.is(k, "=>") && k > 0)
                .map(|k| c.text(k - 1))
                .collect();
            let line_end = r.src[c.cursor..].split('\n').next().unwrap_or("");
            let arrow = !line_end.contains("=>");
            let mut add = |name: &str, detail: &str, doc: &str, rank: u8| {
                if used.contains(&name) {
                    return;
                }
                let n = b.items.len();
                b.add(name, ItemKind::Param, detail, doc, rank);
                if arrow && b.items.len() > n {
                    b.items[n].word = format!("{name} => ");
                }
            };
            for (n, d, doc) in params_of(r, ty, class.as_deref()) {
                let rank = u8::from(n != "ensure");
                add(&n, &d, &doc, rank);
            }
            for (n, p) in &r.builtins.metaparams {
                add(n, "métaparamètre", &p.doc, 2);
            }
            return;
        }
        if c.is(i, "{") {
            // « class { | » ou « file { | » : on attend un titre.
            if ty == "class" {
                classes(r, b, 0);
            }
            return;
        }
    }

    let type_position = matches!(enc, Enclosing::ParamList)
        && prev.is_some_and(|i| matches!(c.text(i), "(" | ","))
        || c.stack.last().is_some_and(|&o| o > 0 && c.is(o, "[") && c.toks[o - 1].kind == Kind::TypeName);
    let upper = r.src[c.word_start..c.cursor].starts_with(|ch: char| ch.is_ascii_uppercase());

    if type_position || upper {
        for t in DATA_TYPES {
            b.add(t, ItemKind::Type, "type de données", "", 0);
        }
        for s in r.index.symbols().filter(|s| s.kind == DefKind::TypeAlias) {
            b.add(&s.name, ItemKind::Type, "alias de type", &s.doc, 0);
        }
        if !type_position {
            for t in r.builtins.types.keys() {
                b.add(&capitalize(t), ItemKind::Type, "référence", "", 1);
            }
        }
        return;
    }
    if matches!(enc, Enclosing::ParamList) {
        return;
    }

    // Position d'instruction ou d'expression.
    let statement = prev.is_none_or(|i| c.toks.get(i).is_some_and(|_| {
        matches!(c.text(i), "{" | "}" | ";") || r.src[c.toks[i].end..c.word_start].contains('\n')
    }));
    if statement {
        for (k, snippet) in KEYWORDS {
            let n = b.items.len();
            b.add(k, ItemKind::Keyword, "mot-clé", "", 0);
            if b.items.len() > n {
                b.items[n].snippet = Some(snippet.to_string());
            }
        }
        for k in ["include", "contain", "require"] {
            b.add(k, ItemKind::Keyword, "instruction", "", 0);
        }
        for (name, t) in &r.builtins.types {
            b.add(name, ItemKind::Resource, "ressource", &t.doc, 1);
        }
        for s in r.index.symbols().filter(|s| s.kind == DefKind::Define) {
            let doc = format!("{}{}\n{}", describe(s), signature(s), s.doc);
            b.add(&s.name, ItemKind::Resource, &describe(s), &doc, 1);
        }
    } else {
        for k in ["true", "false", "undef", "default"] {
            b.add(k, ItemKind::Keyword, "mot-clé", "", 0);
        }
    }
    for (name, doc) in &r.builtins.functions {
        b.add(name, ItemKind::Function, "fonction", doc, 2);
    }
    let _ = parsed;
    for s in r.index.symbols().filter(|s| s.kind == DefKind::Function) {
        b.add(&s.name, ItemKind::Function, "fonction du projet", &s.doc, 1);
    }
    // Sans lettre tapée, inutile de noyer la liste avec toutes les classes.
    if !b.leaf.is_empty() || !b.ns.is_empty() {
        classes(r, b, 0);
    }
}

pub fn capitalize(name: &str) -> String {
    name.split("::")
        .map(|s| {
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("::")
}
