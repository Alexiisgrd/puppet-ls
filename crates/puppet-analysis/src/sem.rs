//! Semantic analysis: checks of the compiler, scopes, names and types.

use crate::epp::parse_epp;
use crate::index::Index;
use crate::lint::{Options, Out, Severity};
use crate::parser::{DefKind, K, NBody, NParam, Node, Parsed, ResKind, children};
use crate::types::{Val, accepts, accepts_text, literal};
use Severity::{Error, Hint, Warning};
use std::collections::{HashMap, HashSet};

/// Variables always defined.
const SYSTEM: &[&str] = &[
    "facts",
    "trusted",
    "server_facts",
    "title",
    "name",
    "module_name",
    "caller_module_name",
    "environment",
    "settings",
    "clientcert",
    "clientversion",
    "clientnoop",
    "servername",
    "serverip",
    "serverversion",
];
/// Types given by the modules shipped with the agent: their attributes are not checked.
const AGENT_TYPES: &[&str] = &[
    "augeas",
    "cron",
    "host",
    "k5login",
    "mailalias",
    "maillist",
    "mount",
    "scheduled_task",
    "selboolean",
    "selmodule",
    "ssh_authorized_key",
    "sshkey",
    "yumrepo",
    "zfs",
    "zpool",
    "zone",
    "zoneinfo",
    "router",
    "interface",
    "vlan",
    "macauthorization",
    "mcx",
    "computer",
];
/// Functions with a fixed number of arguments (min, max).
const ARITY: &[(&str, usize, usize)] = &[
    ("abs", 1, 1),
    ("camelcase", 1, 1),
    ("capitalize", 1, 1),
    ("ceiling", 1, 1),
    ("chomp", 1, 1),
    ("chop", 1, 1),
    ("downcase", 1, 1),
    ("empty", 1, 1),
    ("floor", 1, 1),
    ("keys", 1, 1),
    ("lstrip", 1, 1),
    ("round", 1, 1),
    ("rstrip", 1, 1),
    ("size", 1, 1),
    ("length", 1, 1),
    ("strip", 1, 1),
    ("upcase", 1, 1),
    ("values", 1, 1),
    ("split", 2, 2),
    ("join", 1, 2),
    ("versioncmp", 2, 3),
    ("unwrap", 1, 1),
];
const RESERVED_NAMES: &[&str] = &[
    "main",
    "settings",
    "class",
    "define",
    "node",
    "function",
    "type",
    "application",
    "consumes",
    "produces",
    "site",
    "default",
    "undef",
    "true",
    "false",
    "and",
    "or",
    "in",
    "if",
    "case",
    "else",
    "elsif",
    "unless",
    "inherits",
    "regexp",
    "string",
    "integer",
    "float",
    "boolean",
    "array",
    "hash",
    "any",
    "resource",
];

struct Scope {
    kind: Option<DefKind>,
    class: Option<String>,
    vars: HashMap<String, Val>,
}

struct Sem<'a, 'b> {
    o: &'a Options<'b>,
    out: &'a mut Out,
    scopes: Vec<Scope>,
    /// Declared resources, one table per conditional branch.
    declared: Vec<HashSet<(String, String)>>,
    included: HashSet<String>,
    /// True when missing symbols are really missing.
    complete: bool,
    /// Classes defined in this file.
    local_classes: HashSet<String>,
    /// All the resources of a standalone manifest, else None.
    catalog: Option<HashSet<(String, String)>>,
    /// Classes of this file: parameters without a default value.
    required: HashMap<String, Vec<String>>,
    reads: HashSet<String>,
    /// In a branch guarded by defined().
    guarded: usize,
    defined: HashSet<(bool, String)>,
}

pub fn check(parsed: &Parsed, o: &Options, out: &mut Out) {
    let complete = o.index.described && o.index.missing.is_empty();
    let local_classes = parsed.defs.iter().filter(|d| d.kind == DefKind::Class).map(|d| d.name.clone()).collect();
    let mut s = Sem {
        o,
        out,
        scopes: Vec::new(),
        declared: vec![HashSet::new()],
        included: HashSet::new(),
        complete,
        local_classes,
        catalog: standalone(parsed),
        required: parsed
            .defs
            .iter()
            .filter(|d| d.kind == DefKind::Class)
            .map(|d| (d.name.clone(), d.params.iter().filter(|p| p.default.is_none()).map(|p| p.name.clone()).collect()))
            .collect(),
        reads: HashSet::new(),
        guarded: 0,
        defined: HashSet::new(),
    };
    s.scopes.push(s.scope(None, None, &parsed.ast));
    for n in &parsed.ast {
        s.walk(n);
    }
}

fn standalone(p: &Parsed) -> Option<HashSet<(String, String)>> {
    if !p.class_refs.is_empty() || p.defs.iter().any(|d| d.kind != DefKind::Node) {
        return None;
    }
    let mut set = HashSet::new();
    let mut ok = true;
    fn go(n: &Node, set: &mut HashSet<(String, String)>, ok: &mut bool) {
        match &n.k {
            K::Resource { ty, kind: ResKind::Normal, bodies, .. } => {
                if let K::Name(t) = &ty.k {
                    for b in bodies {
                        match b.title.as_ref().map(literal) {
                            Some(Val::Str(x)) => {
                                set.insert((t.clone(), x));
                            }
                            _ => *ok = false,
                        }
                        for a in b.attrs.iter().filter(|a| a.name == "name" || a.name == "path" || a.name == "alias") {
                            if let Val::Str(x) = literal(&a.value) {
                                set.insert((t.clone(), x));
                            }
                        }
                    }
                }
            }
            K::Collector(..) => *ok = false,
            K::Call { name, .. } if matches!(&name.k, K::Name(f) if f.starts_with("ensure_") || f.starts_with("create_")) => *ok = false,
            _ => {}
        }
        children(n, &mut |c| go(c, set, ok));
    }
    p.ast.iter().for_each(|n| go(n, &mut set, &mut ok));
    ok.then_some(set)
}

fn uses_defined(n: &Node) -> bool {
    if matches!(&n.k, K::Call { name, .. } if matches!(&name.k, K::Name(f) if f == "defined")) {
        return true;
    }
    let mut found = false;
    children(n, &mut |c| found |= uses_defined(c));
    found
}

/// Does the class (or a parent class) define the variable? None when unknown.
pub fn class_var(index: &Index, class: &str, var: &str, depth: usize) -> Option<bool> {
    let sym = index.find(class, &[DefKind::Class, DefKind::Define])?;
    if sym.params.iter().any(|p| p.name == var) {
        return Some(true);
    }
    let text = std::fs::read_to_string(&sym.path).ok()?;
    let parsed = crate::parser::parse(&text);
    if parsed.error.is_some() {
        return None;
    }
    if parsed.vars.iter().any(|v| v.name == var) {
        return Some(true);
    }
    match &sym.inherits {
        Some(p) if depth < 5 => class_var(index, p, var, depth + 1),
        _ => Some(false),
    }
}

/// Variables assigned directly in a scope ("if" does not create one).
fn assigned<'n>(nodes: &'n [Node], top: bool, out: &mut Vec<(String, &'n Node, bool)>) {
    for n in nodes {
        match &n.k {
            K::Assign(l, r) => {
                match &l.k {
                    K::Var(v) => out.push((v.clone(), r, top)),
                    K::Array(a) => {
                        for x in a {
                            if let K::Var(v) = &x.k {
                                out.push((v.clone(), r, false));
                            }
                        }
                    }
                    K::Hash(_) => {}
                    _ => {}
                }
                assigned(std::slice::from_ref(&**r), false, out);
            }
            K::Def { .. } | K::NodeDef(..) | K::Lambda { .. } => {}
            _ => children(n, &mut |c| assigned(std::slice::from_ref(c), false, out)),
        }
    }
}

impl Sem<'_, '_> {
    fn scope(&self, kind: Option<DefKind>, class: Option<String>, body: &[Node]) -> Scope {
        let mut list = Vec::new();
        assigned(body, true, &mut list);
        let mut vars = HashMap::new();
        for (name, value, top) in list {
            let v = if top && !vars.contains_key(&name) { literal(value) } else { Val::Unknown };
            // A bare name ("$x = foo") stays a string; calls stay unknown.
            vars.insert(name, v);
        }
        Scope { kind, class, vars }
    }

    fn err(&mut self, code: &'static str, n: &Node, msg: impl Into<String>) {
        self.out.push(code, Error, n.s, n.e, msg);
    }

    /// Missing symbol: an error when the modulepath is complete, else a mere suggestion.
    fn unknown(&mut self, code: &'static str, s: usize, e: usize, msg: String) {
        if self.guarded > 0 {
            return;
        }
        let severity = if self.complete { Error } else { Hint };
        self.out.push(code, severity, s, e, msg);
    }

    fn lookup(&self, name: &str) -> Option<Val> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.vars.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn variable(&mut self, name: &str, n: &Node) {
        if self.guarded > 0 {
            return;
        }
        let bare = name.trim_start_matches("::");
        self.reads.insert(bare.to_string());
        if name.starts_with("::") && !bare.contains("::") {
            return;
        }
        if let Some((class, var)) = bare.rsplit_once("::") {
            if class == "settings" {
                return;
            }
            let here = self.scopes.iter().any(|s| s.class.as_deref() == Some(class));
            let at_top = self.scopes.len() == 1;
            if at_top && self.local_classes.contains(class) && !self.included.contains(class) {
                self.err(
                    "unknown-variable",
                    n,
                    trf!("${name}: class {class} is not evaluated yet here", "${name} : la classe {class} n'est pas encore évaluée ici"),
                );
            } else if !here && class_var(self.o.index, class, var, 0) == Some(false) {
                self.err("unknown-variable", n, trf!("Class {class} does not define ${var}", "La classe {class} ne définit pas ${var}"));
            }
            return;
        }
        if SYSTEM.contains(&bare) || bare.bytes().all(|c| c.is_ascii_digit()) || self.lookup(bare).is_some() {
            return;
        }
        if crate::builtins::LEGACY_FACTS.iter().any(|f| f.0 == bare) {
            return;
        }
        // The variables of a parent class are visible.
        let parent = self.scopes.iter().rev().find_map(|s| s.class.clone());
        if let Some(parent) = parent.and_then(|c| self.o.index.find(&c, &[DefKind::Class]).and_then(|s| s.inherits.clone())) {
            if class_var(self.o.index, &parent, bare, 0) != Some(false) {
                return;
            }
        }
        let local_scope = self.scopes.iter().any(|s| matches!(s.kind, Some(DefKind::Class | DefKind::Define)));
        if local_scope {
            // It may come from a node or from the top scope of another file.
            self.out.push("variable_scope", Warning, n.s, n.e, trf!("${bare} is not local: qualify it", "${bare} n'est pas locale : la qualifier"));
        } else {
            self.err("unknown-variable", n, trf!("Unknown variable: ${bare}", "Variable inconnue : ${bare}"));
        }
    }

    fn walk_all(&mut self, nodes: &[Node]) {
        for n in nodes {
            self.walk(n);
        }
    }

    fn branch(&mut self, f: impl FnOnce(&mut Self)) {
        self.declared.push(HashSet::new());
        let included = self.included.clone();
        f(self);
        self.declared.pop();
        self.included = included;
    }

    fn walk(&mut self, n: &Node) {
        match &n.k {
            K::Var(name) => self.variable(name, n),
            K::Assign(l, r) => {
                self.walk(r);
                if !matches!(l.k, K::Var(_) | K::Array(_) | K::Hash(_)) {
                    self.walk(l);
                }
            }
            K::Def { .. } => self.definition(n),
            K::NodeDef(_, body) => {
                let scope = self.scope(Some(DefKind::Node), None, body);
                self.scopes.push(scope);
                self.branch(|s| s.walk_all(body));
                self.scopes.pop();
            }
            K::Lambda { params, body } => {
                let mut scope = self.scope(None, None, body);
                for p in params {
                    scope.vars.insert(p.name.clone(), Val::Unknown);
                }
                self.scopes.push(scope);
                // A lambda may run several times: its resources have variable titles.
                self.branch(|s| s.walk_all(body));
                self.scopes.pop();
            }
            K::If { branches, other, .. } => {
                for (c, body) in branches {
                    let guard = usize::from(uses_defined(c));
                    self.guarded += guard;
                    self.walk(c);
                    self.branch(|s| s.walk_all(body));
                    self.guarded -= guard;
                }
                if let Some(body) = other {
                    self.branch(|s| s.walk_all(body));
                }
            }
            K::Case(test, items) => {
                self.walk(test);
                for (values, body) in items {
                    self.walk_all(values);
                    self.branch(|s| s.walk_all(body));
                }
            }
            K::Binary(op, a, b) => {
                self.walk(a);
                self.walk(b);
                self.arithmetic(n, op, a, b);
            }
            K::Access(base, items) => {
                self.walk(base);
                self.walk_all(items);
                if let K::Var(v) = &base.k {
                    if self.lookup(v) == Some(Val::Undef) {
                        self.err("evaluation-error", n, trf!("${v} is undef: it cannot be indexed", "${v} vaut undef : impossible de l'indexer"));
                    }
                    if v == "facts" && items.first().map(literal) == Some(Val::Str("pe_serverversion".into())) {
                        let severity = if self.o.builtins.version.starts_with('8') { Hint } else { Warning };
                        self.out.push(
                            "removed-fact",
                            severity,
                            n.s,
                            n.e,
                            tr!("The pe_serverversion fact is gone in OpenVox 9", "Le fact pe_serverversion a disparu dans OpenVox 9"),
                        );
                    }
                }
            }
            K::Relation(a, _, _, b) => {
                self.walk(a);
                self.walk(b);
                for side in [a, b] {
                    if matches!(literal(side), Val::Int(_) | Val::Float(_) | Val::Bool(_)) {
                        self.err(
                            "illegal-relationship",
                            side,
                            tr!("A relationship links resources, not values", "Une relation relie des ressources, pas des valeurs"),
                        );
                    }
                }
            }
            K::Call { name, args, lambda } => {
                self.walk_all(args);
                match &name.k {
                    K::Name(f) => self.call(n, name, f, args, 0, lambda.is_some()),
                    _ => self.walk(name),
                }
                if let Some(l) = lambda {
                    self.walk(l);
                }
            }
            K::Method { recv, name, args, lambda } => {
                self.walk(recv);
                self.walk_all(args);
                let mut all = vec![(**recv).clone()];
                all.extend(args.iter().cloned());
                self.call(n, n, name, &all, 1, lambda.is_some());
                if let Some(l) = lambda {
                    self.walk(l);
                }
            }
            K::Resource { ty, kind, virt, bodies } => self.resource(n, ty, *kind, *virt, bodies),
            K::Collector(_, query, attrs) => {
                // In a query, bare names are attributes.
                if let Some(q) = query {
                    self.walk(q);
                }
                for a in attrs {
                    self.walk(&a.value);
                }
            }
            K::TypeAlias(..) => {}
            _ => children(n, &mut |c| self.walk(c)),
        }
    }

    fn arithmetic(&mut self, n: &Node, op: &str, a: &Node, b: &Node) {
        if !matches!(op, "+" | "-" | "*" | "/" | "%") {
            return;
        }
        let value = |s: &Self, x: &Node| match &x.k {
            K::Var(v) => s.lookup(v).unwrap_or(Val::Unknown),
            K::Name(_) => Val::Unknown,
            _ => literal(x),
        };
        let (l, r) = (value(self, a), value(self, b));
        if l == Val::Sensitive || r == Val::Sensitive {
            self.err(
                "evaluation-error",
                n,
                tr!("Operation not possible on a Sensitive value (use unwrap)", "Opération impossible sur une valeur Sensitive (utiliser unwrap)"),
            );
        } else if matches!(l, Val::Str(_) | Val::Bool(_)) || matches!(l, Val::Int(_) | Val::Float(_)) && matches!(r, Val::Str(_) | Val::Bool(_)) {
            self.err(
                "type-mismatch",
                n,
                trf!("\"{op}\" expects numbers: no automatic conversion", "« {op} » attend des nombres : pas de conversion automatique"),
            );
        } else if matches!(op, "/" | "%") && r == Val::Int(0) {
            self.err("evaluation-error", n, tr!("Division by zero", "Division par zéro"));
        }
    }

    fn definition(&mut self, n: &Node) {
        let K::Def { kind, name, name_s, params, parent, returns, body } = &n.k else { return };
        let (kind, name_s) = (*kind, *name_s);
        let at = Node { s: name_s, e: name_s + name.len(), k: K::Error };
        if kind == DefKind::Plan && !self.o.path.is_some_and(|p| p.components().any(|c| c.as_os_str() == "plans")) {
            self.err("syntax", &at, tr!("\"plan\" is only allowed in a plans/ directory", "« plan » n'est autorisé que dans un dossier plans/"));
        }
        if matches!(kind, DefKind::Class | DefKind::Define) {
            if name.chars().any(|c| c.is_ascii_uppercase()) {
                self.err(
                    "names_containing_uppercase",
                    &at,
                    trf!("Uppercase letter not allowed in the name: {name}", "Majuscule interdite dans le nom : {name}"),
                );
            } else if name.split("::").any(|s| s.starts_with(|c: char| !c.is_ascii_lowercase())) {
                self.err("illegal-name", &at, trf!("Illegal name: {name} (lowercase only)", "Nom illégal : {name} (minuscules uniquement)"));
            }
            if name.contains('-') {
                self.err("names_containing_dash", &at, tr!("Dashes are not allowed in names", "Les tirets sont interdits dans les noms"));
            }
            if RESERVED_NAMES.contains(&name.as_str()) {
                self.err("reserved-name", &at, trf!("\"{name}\" is a reserved name", "« {name} » est un nom réservé"));
            }
        }
        let space: &[DefKind] = match kind {
            DefKind::Class | DefKind::Define => &[DefKind::Class, DefKind::Define],
            DefKind::Function => &[DefKind::Function],
            DefKind::Plan => &[DefKind::Plan],
            _ => &[DefKind::TypeAlias],
        };
        let twice = !self.defined.insert((space[0] == DefKind::Class, name.to_lowercase()));
        if twice || self.o.index.duplicate(name, space, self.o.path) {
            self.err("duplicate-definition", &at, trf!("{name} is already defined elsewhere", "{name} est déjà défini ailleurs"));
        }
        let outer_bad = self.declared.len() > 1;
        let inside_define = self.scopes.iter().any(|s| matches!(s.kind, Some(DefKind::Define | DefKind::Function)));
        if outer_bad || inside_define {
            self.err(
                "illegal-definition",
                &at,
                tr!("A definition cannot be inside a condition or a define", "Une définition ne peut pas se trouver dans une condition ni dans un define"),
            );
        }
        if matches!(kind, DefKind::Class | DefKind::Define) {
            // The last statement of a class body must have an effect.
            if let Some(last) = body.last() {
                if matches!(last.k, K::Var(_) | K::Num(_) | K::Str { .. } | K::Array(_) | K::Hash(_)) {
                    self.err(
                        "syntax",
                        last,
                        tr!("A class or define cannot end with a value", "Une classe ou un define ne peut pas se terminer par une valeur"),
                    );
                }
                if matches!(&last.k, K::Case(_, items) if items.iter().all(|i| i.1.is_empty())) {
                    self.err("syntax", last, tr!("Empty \"case\"", "« case » vide"));
                }
            }
        }

        // Scope: top-level variables stay visible.
        let class = matches!(kind, DefKind::Class).then(|| name.clone());
        let mut scope = self.scope(Some(kind), class, body);
        let mut seen = HashSet::new();
        for p in params {
            let pn = Node { s: p.s, e: p.s + p.name.len() + 1, k: K::Error };
            if !seen.insert(&p.name) {
                self.err("duplicate_params", &pn, trf!("Parameter ${} declared twice", "Paramètre ${} déclaré deux fois", p.name));
            }
            if matches!(kind, DefKind::Class | DefKind::Define) && matches!(p.name.as_str(), "title" | "name") {
                self.err("reserved-name", &pn, trf!("${} is reserved", "${} est réservé", p.name));
            }
            if p.rest && kind != DefKind::Function {
                self.err(
                    "illegal-definition",
                    &pn,
                    tr!(
                        "A variadic parameter is only allowed in a function or a lambda",
                        "Un paramètre variadique n'est permis que dans une fonction ou une lambda"
                    ),
                );
            }
            scope.vars.insert(p.name.clone(), Val::Unknown);
        }
        let outer = std::mem::replace(&mut self.declared, vec![HashSet::new()]);
        let top: Vec<Scope> = self.scopes.drain(1..).collect();
        self.scopes.push(scope);
        for p in params {
            self.param(p);
        }
        if let Some((parent, s)) = parent {
            self.known_class(parent, *s, *s + parent.len());
        }
        let reads = std::mem::take(&mut self.reads);
        self.walk_all(body);
        self.unused(params, body, kind);
        self.reads.extend(reads);
        if let (Some(ty), Some(last)) = (returns, body.last()) {
            if !accepts(ty, &literal(last), self.o.index, 0) && !matches!(last.k, K::Name(_)) {
                self.err(
                    "type-mismatch",
                    last,
                    tr!("The returned value does not match the declared type", "La valeur retournée ne respecte pas le type annoncé"),
                );
            }
        }
        self.scopes.truncate(1);
        self.scopes.extend(top);
        self.declared = outer;
    }

    fn param(&mut self, p: &NParam) {
        if let Some(d) = &p.default {
            self.walk(d);
            if let Some(ty) = &p.ty {
                let v = literal(d);
                // "Type $x = undef" is common with Hiera data.
                if v != Val::Undef && !matches!(d.k, K::Name(_) if v != Val::Bool(true) && v != Val::Bool(false)) && !accepts(ty, &v, self.o.index, 0) {
                    self.err(
                        "type-mismatch",
                        d,
                        trf!("The default value of ${} does not match its type", "La valeur par défaut de ${} ne respecte pas son type", p.name),
                    );
                }
            }
        }
    }

    fn unused(&mut self, params: &[NParam], body: &[Node], kind: DefKind) {
        // An ERB template reads the variables with "@name", which cannot be seen here.
        fn erb(n: &Node) -> bool {
            if matches!(&n.k, K::Call { name, .. } if matches!(&name.k, K::Name(f) if f == "template" || f == "inline_template")) {
                return true;
            }
            let mut found = false;
            children(n, &mut |c| found |= erb(c));
            found
        }
        if !matches!(kind, DefKind::Class | DefKind::Define) || body.iter().any(erb) {
            return;
        }
        let mut list = Vec::new();
        assigned(body, true, &mut list);
        for (name, value, _) in list {
            if !self.reads.contains(&name) && !params.iter().any(|p| p.name == name) {
                // Position of the assignment: right before the value.
                self.out.push(
                    "unused-variable",
                    Hint,
                    value.s,
                    value.e,
                    trf!("${name} is never read in this file", "${name} n'est jamais lue dans ce fichier"),
                );
            }
        }
    }

    fn known_class(&mut self, name: &str, s: usize, e: usize) {
        let name = name.trim_start_matches("::");
        if !name.is_empty() && self.o.index.find(name, &[DefKind::Class]).is_none() && !self.local_classes.contains(name) {
            self.unknown("unknown-class", s, e, trf!("Class not found: {name}", "Classe introuvable : {name}"));
        }
    }

    /// Parameters that should be given: no default value, no Hiera key.
    fn missing(&self, class: &str, given: &[&str]) -> Vec<String> {
        let required: Vec<String> = match self.required.get(class) {
            Some(r) => r.clone(),
            None => match self.o.index.find(class, &[DefKind::Class]) {
                Some(s) => s.params.iter().filter(|p| p.default.is_none()).map(|p| p.name.clone()).collect(),
                None => Vec::new(),
            },
        };
        required
            .into_iter()
            .filter(|p| !given.contains(&p.as_str()) && !self.o.index.hiera.contains_key(&format!("{class}::{p}")))
            .map(|p| format!("${p}"))
            .collect()
    }

    fn require_params(&mut self, class: &str, given: &[&str], at: &Node) {
        let missing = self.missing(class, given);
        if !missing.is_empty() {
            let msg =
                trf!("Required parameter(s) without a value or Hiera data: {}", "Paramètre(s) requis sans valeur ni donnée Hiera : {}", missing.join(", "));
            self.unknown("missing-required-parameter", at.s, at.e, msg);
        }
    }

    fn include(&mut self, arg: &Node) {
        match &arg.k {
            K::Array(a) => a.iter().for_each(|x| self.include(x)),
            K::Name(x) | K::Str { text: Some(x), .. } => {
                self.known_class(x, arg.s, arg.e);
                let class = x.trim_start_matches("::");
                if !self.included.contains(class) {
                    self.require_params(class, &[], arg);
                }
                self.included.insert(x.trim_start_matches("::").to_string());
            }
            _ => {}
        }
    }

    fn call(&mut self, n: &Node, at: &Node, f: &str, args: &[Node], receiver: usize, block: bool) {
        match f {
            "include" | "require" | "contain" => args.iter().for_each(|a| self.include(a)),
            "regsubst" if args.len() > 4 => {
                let severity = if self.o.builtins.version.starts_with('8') { Hint } else { Error };
                self.out.push(
                    "regsubst-encoding",
                    severity,
                    n.s,
                    n.e,
                    tr!(
                        "The 5th argument of regsubst (encoding) no longer exists in OpenVox 9",
                        "Le 5e argument de regsubst (encodage) n'existe plus dans OpenVox 9"
                    ),
                );
            }
            "epp" => self.epp(n, args),
            "file" | "template" => {
                if let [only] = args {
                    if let Val::Str(spec) = literal(only) {
                        let sub = if f == "file" { "files" } else { "templates" };
                        self.require_file(only, &spec, sub);
                    }
                }
            }
            _ => {}
        }
        let user = self.o.index.find(f, &[DefKind::Function]);
        if user.is_none() && !self.o.builtins.functions.contains_key(f) {
            if !matches!(f, "include" | "require" | "contain") {
                self.unknown("unknown-function", at.s, at.e, trf!("Unknown function: {f}()", "Fonction inconnue : {f}()"));
            }
            return;
        }
        if args.iter().any(|a| matches!(&a.k, K::Unary(o, _) if o == "*")) {
            return;
        }
        if let Some(sym) = user {
            let values: Vec<Val> = args.iter().map(|a| if matches!(a.k, K::Name(_)) { Val::Unknown } else { literal(a) }).collect();
            let fits = |sig: &Vec<(String, u8)>| {
                let min = sig.iter().filter(|p| p.1 == 0).count();
                let rest = sig.iter().any(|p| p.1 == 2);
                args.len() >= min
                    && (rest || args.len() <= sig.len())
                    && values.iter().enumerate().all(|(i, v)| {
                        let p = sig.get(i).or_else(|| sig.last().filter(|p| p.1 == 2));
                        p.is_none_or(|p| accepts_text(&p.0, v, self.o.index))
                    })
            };
            if !sym.sigs.is_empty() && !sym.sigs.iter().any(fits) {
                self.err("argument-mismatch", n, trf!("Arguments do not match the signature of {f}()", "Arguments incompatibles avec la signature de {f}()"));
            }
        } else if let Some((_, min, max)) = ARITY.iter().find(|a| a.0 == f) {
            let _ = receiver;
            if !block && (args.len() < *min || args.len() > *max) {
                let expected = if min == max { min.to_string() } else { trf!("{min} to {max}", "de {min} à {max}") };
                self.err("argument-mismatch", n, trf!("{f}() expects {expected} argument(s)", "{f}() attend {expected} argument(s)"));
            }
        }
    }

    fn require_file(&mut self, at: &Node, spec: &str, sub: &str) -> Option<std::path::PathBuf> {
        let path = self.o.index.module_file(spec, sub)?;
        if path.is_file() {
            Some(path)
        } else {
            self.err("missing-file", at, trf!("File not found: {spec}", "Fichier introuvable : {spec}"));
            None
        }
    }

    fn epp(&mut self, n: &Node, args: &[Node]) {
        let Some(first) = args.first() else { return };
        let Val::Str(spec) = literal(first) else { return };
        let Some(path) = self.require_file(first, &spec, "templates") else { return };
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let t = parse_epp(&text);
        let Some(params) = t.params else { return };
        if t.parsed.error.is_some() {
            return;
        }
        let given: Vec<(String, &Node)> = match args.get(1).map(|a| &a.k) {
            None => Vec::new(),
            Some(K::Hash(pairs)) => {
                let keys: Vec<_> = pairs
                    .iter()
                    .filter_map(|(k, v)| match literal(k) {
                        Val::Str(s) => Some((s, v)),
                        _ => None,
                    })
                    .collect();
                if keys.len() != pairs.len() {
                    return;
                }
                keys
            }
            Some(_) => return,
        };
        let at = args.get(1).unwrap_or(n);
        for (key, value) in &given {
            match params.iter().find(|p| p.name == *key) {
                None => self.err("epp-unknown-parameter", at, trf!("The template has no parameter ${key}", "Le gabarit n'a pas de paramètre ${key}")),
                Some(p) => {
                    let v = if matches!(value.k, K::Name(_)) { Val::Unknown } else { literal(value) };
                    if p.ty.as_ref().is_some_and(|ty| !accepts(ty, &v, self.o.index, 0)) {
                        self.err(
                            "type-mismatch",
                            value,
                            trf!("Wrong type for the parameter ${key} of the template", "Type incorrect pour le paramètre ${key} du gabarit"),
                        );
                    }
                }
            }
        }
        for p in &params {
            if p.default.is_none() && !given.iter().any(|g| g.0 == p.name) {
                self.err("epp-missing-parameter", n, trf!("Parameter ${} required by the template", "Paramètre ${} requis par le gabarit", p.name));
            }
        }
    }

    fn resource(&mut self, n: &Node, ty: &Node, kind: ResKind, virt: u8, bodies: &[NBody]) {
        self.walk(ty);
        for b in bodies {
            if let Some(t) = &b.title {
                self.walk(t);
            }
            for a in &b.attrs {
                self.walk(&a.value);
            }
        }
        let name = match &ty.k {
            K::Name(x) => x.trim_start_matches("::").to_string(),
            K::Type(x) => x.to_lowercase(),
            K::Access(b, _) => match &b.k {
                K::Type(x) => x.to_lowercase(),
                _ => return,
            },
            _ => return,
        };
        let index = self.o.index;
        let builtin = self.o.builtins.types.get(&name);
        let define = if builtin.is_none() && name != "class" { index.find(&name, &[DefKind::Define]) } else { None };
        let local = self.o.path.is_none() && define.is_none();
        if name != "class" && builtin.is_none() && define.is_none() && !AGENT_TYPES.contains(&name.as_str()) && kind == ResKind::Normal && !local {
            self.unknown("unknown-resource-type", ty.s, ty.e, trf!("Unknown resource type: {name}", "Type de ressource inconnu : {name}"));
        }
        for b in bodies {
            let titles: Vec<&Node> = match b.title.as_ref().map(|t| (&t.k, t)) {
                Some((K::Array(a), _)) => a.iter().collect(),
                Some((_, t)) => vec![t],
                None => vec![],
            };
            // Typed parameters of a class, define or native type.
            let class = if name == "class" {
                match titles.first().map(|t| literal(t)) {
                    Some(Val::Str(c)) => {
                        let t = titles[0];
                        self.known_class(&c, t.s, t.e);
                        let c = c.trim_start_matches("::").to_string();
                        if self.included.contains(&c) || !self.declared.iter().all(|d| !d.contains(&("class".into(), c.clone()))) {
                            self.err("duplicate-declaration", t, trf!("Class {c} is already declared", "La classe {c} est déjà déclarée"));
                        }
                        self.declared.last_mut().unwrap().insert(("class".into(), c.clone()));
                        if !b.attrs.iter().any(|a| a.name == "*") && kind == ResKind::Normal {
                            let given: Vec<&str> = b.attrs.iter().map(|a| a.name.as_str()).collect();
                            self.require_params(&c, &given, t);
                        }
                        self.included.insert(c.clone());
                        index.find(&c, &[DefKind::Class])
                    }
                    _ => None,
                }
            } else {
                define
            };
            if let Some(sym) = class {
                for a in &b.attrs {
                    let Some(p) = sym.params.iter().find(|p| p.name == a.name) else { continue };
                    let Some(t) = &p.ty else { continue };
                    let v = if matches!(a.value.k, K::Name(_)) && !sym.native { Val::Unknown } else { literal(&a.value) };
                    if v != Val::Undef && !accepts_text(t, &v, index) {
                        let code = if t.starts_with("Values[") { "invalid-value" } else { "type-mismatch" };
                        self.err(code, &a.value, trf!("Value does not match \"{}\": {t}", "Valeur incompatible avec « {} » : {t}", a.name));
                    }
                }
            }
            if kind != ResKind::Normal || name == "class" {
                continue;
            }
            for a in b.attrs.iter().filter(|a| matches!(a.name.as_str(), "require" | "before" | "notify" | "subscribe")) {
                self.reference(&a.value);
            }
            if name == "file" {
                for a in b.attrs.iter().filter(|a| a.name == "source") {
                    if let Val::Str(u) = literal(&a.value) {
                        if let Some(spec) = u.strip_prefix("puppet:///modules/") {
                            if index.module_file(spec, "files").is_some_and(|p| !p.exists()) {
                                self.err("missing-file", &a.value, trf!("File not found: {u}", "Fichier introuvable : {u}"));
                            }
                        }
                    }
                }
            }
            // Duplicates: the title and, for isomorphic types, the namevar.
            for t in titles {
                let Val::Str(title) = literal(t) else { continue };
                if matches!(t.k, K::Name(ref x) if x == "default") {
                    continue;
                }
                let namevar = if name == "file" { "path" } else { "name" };
                let mut key = b
                    .attrs
                    .iter()
                    .find(|a| (a.name == namevar) && name != "exec" && name != "package")
                    .map(|a| literal(&a.value))
                    .and_then(|v| if let Val::Str(s) = v { Some(s) } else { None })
                    .unwrap_or_else(|| title.clone());
                if name == "file" && key.len() > 1 {
                    key = key.trim_end_matches('/').to_string();
                }
                let mut ids = vec![(name.clone(), key)];
                if ids[0].1 != title {
                    ids.push((name.clone(), format!("\u{0}{title}")));
                }
                if ids.iter().any(|id| self.declared.iter().any(|d| d.contains(id))) {
                    self.err("duplicate-declaration", t, trf!("{name} '{title}' is already declared", "{name} '{title}' est déjà déclarée"));
                }
                self.declared.last_mut().unwrap().extend(ids);
            }
        }
        let _ = (n, virt);
    }

    fn reference(&mut self, v: &Node) {
        match &v.k {
            K::Array(a) => a.iter().for_each(|x| self.reference(x)),
            K::Access(base, items) => {
                let (K::Type(t), Some(catalog)) = (&base.k, &self.catalog) else { return };
                let ty = t.to_lowercase();
                if ty == "class" || !self.o.builtins.types.contains_key(&ty) {
                    return;
                }
                let missing: Vec<&Node> = items.iter().filter(|i| matches!(literal(i), Val::Str(x) if !catalog.contains(&(ty.clone(), x.clone())))).collect();
                for i in missing {
                    self.err("unknown-reference", i, trf!("{t}[...] is not a declared resource", "{t}[...] ne désigne aucune ressource déclarée"));
                }
            }
            _ => {}
        }
    }
}
