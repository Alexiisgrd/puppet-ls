//! Lint rules. Their names are those of puppet-lint when the rule exists there,
//! so that "lint:ignore" comments and .puppet-lint.rc files keep working.

use crate::builtins::{Builtins, LEGACY_FACTS};
use crate::index::Index;
use crate::lexer::{Kind, Token, lex};
use crate::parser::{DefKind, Parsed, ResKind, parse};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub check: &'static str,
    pub message: String,
}

pub struct Options<'a> {
    pub builtins: &'a Builtins,
    pub index: &'a Index,
    pub path: Option<&'a Path>,
    pub disabled: &'a HashSet<String>,
}

pub struct Out(Vec<Diag>);

impl Out {
    pub fn push(&mut self, check: &'static str, severity: Severity, start: usize, end: usize, message: impl Into<String>) {
        self.0.push(Diag { start, end, severity, check, message: message.into() });
    }
}

use Severity::{Error, Info, Warning};

/// Checks turned off by .puppet-lint.rc files (`--no-xxx-check`).
pub fn rc_disabled(dir: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    let home = std::env::var_os("HOME").map(|h| Path::new(&h).join(".puppet-lint.rc"));
    let near = dir.ancestors().map(|a| a.join(".puppet-lint.rc")).find(|p| p.is_file());
    for p in home.into_iter().chain(near) {
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        for w in text.split_whitespace() {
            if let Some(n) = w.strip_prefix("--no-").and_then(|n| n.strip_suffix("-check")) {
                out.insert(n.to_string());
            }
        }
    }
    out
}

pub fn lint(src: &str, o: &Options) -> Vec<Diag> {
    let mut out = Out(Vec::new());
    if o.path.is_some_and(|p| p.extension().is_some_and(|e| e == "epp")) {
        epp(src, o, &mut out);
        out.0.retain(|d| !o.disabled.contains(d.check));
        return out.0;
    }
    let name = o.path.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    let ext = o.path.and_then(|p| p.extension()).and_then(|e| e.to_str()).unwrap_or("");
    if name == "metadata.json" {
        crate::data::lint_metadata(src, &mut out);
        return out.0;
    }
    if matches!(ext, "yaml" | "yml" | "eyaml") {
        if o.path.is_some_and(crate::data::is_hiera) {
            crate::data::lint_yaml(src, o, &mut out);
            apply_ignores(src, &[], o.disabled, &mut out.0);
        }
        return out.0;
    }
    if ext == "erb" {
        erb(src, o, &mut out);
        out.0.retain(|d| !o.disabled.contains(d.check));
        return out.0;
    }
    if src.starts_with('\u{feff}') {
        out.push("syntax", Error, 0, 3, tr!("Syntax error: Puppet refuses the UTF-8 BOM", "Erreur de syntaxe : le BOM UTF-8 est refusé par Puppet"));
        return out.0;
    }
    let parsed = parse(src);
    if let Some((s, e, m)) = &parsed.error {
        out.push("syntax", Error, *s, *e, trf!("Syntax error: {m}", "Erreur de syntaxe : {m}"));
    }
    let toks = lex(src);
    layout(src, &toks, &mut out);
    crate::style::tokens(src, &toks, o, &mut out);
    strings(src, &toks, &mut out);
    variables(src, &toks, &parsed, &mut out);
    // An incomplete tree would give false semantic warnings.
    if parsed.error.is_none() {
        definitions(src, &parsed, o, &mut out);
        resources(src, &parsed, o, &mut out);
        crate::sem::check(&parsed, o, &mut out);
        crate::style::check(src, &parsed, o, &mut out);
    }
    apply_ignores(src, &toks, o.disabled, &mut out.0);
    out.0.sort_by_key(|d| (d.start, d.check));
    out.0
}

/// Variables that always exist in a template.
const TEMPLATE_GLOBALS: &[&str] = &[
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

fn epp(src: &str, o: &Options, out: &mut Out) {
    let t = crate::epp::parse_epp(src);
    if let Some((s, e, m)) = &t.parsed.error {
        out.push("syntax", Error, *s, *e, trf!("Syntax error: {m}", "Erreur de syntaxe : {m}"));
        return;
    }
    // With a signature, only its parameters and the global variables are visible.
    let Some(params) = &t.params else { return };
    let mut known: HashSet<&str> = params.iter().map(|p| p.name.as_str()).collect();
    known.extend(t.parsed.vars.iter().map(|v| v.name.as_str()));
    let mut stack: Vec<&crate::parser::Node> = t.parsed.ast.iter().collect();
    stack.extend(params.iter().filter_map(|p| p.default.as_deref()));
    while let Some(n) = stack.pop() {
        if let crate::parser::K::Var(v) = &n.k {
            let builtin = v.contains("::") || TEMPLATE_GLOBALS.contains(&v.as_str()) || v.bytes().all(|c| c.is_ascii_digit());
            if !builtin && !known.contains(v.as_str()) && !LEGACY_FACTS.iter().any(|f| f.0 == v) {
                out.push(
                    "epp-unknown-variable",
                    Warning,
                    n.s,
                    n.e,
                    trf!("${v} is not in the signature of the template", "${v} n'est pas dans la signature du gabarit"),
                );
            }
        }
        crate::parser::children(n, &mut |c| stack.push(c));
    }
    let _ = o;
    out.0.sort_by_key(|d| (d.start, d.check));
}

fn erb(src: &str, o: &Options, out: &mut Out) {
    let t = crate::erb::parse_erb(src);
    if let Some((s, e, m)) = &t.error {
        out.push("syntax", Error, *s, *e, trf!("Syntax error: {m}", "Erreur de syntaxe : {m}"));
        return;
    }
    for (line, message) in crate::erb::ruby_check(src, &t) {
        let start: usize = src.split_inclusive('\n').take(line).map(str::len).sum();
        let start = start.min(src.len());
        let end = src[start..].find('\n').map_or(src.len(), |n| start + n);
        out.push("syntax", Error, start, end, trf!("Ruby syntax error: {message}", "Erreur de syntaxe Ruby : {message}"));
    }
    let callers = o.path.map(|p| o.index.callers(p)).unwrap_or_default();
    let assigned: HashSet<&str> = t.refs.iter().filter(|r| r.assigned).map(|r| r.name.as_str()).collect();
    let guarded = src.contains("has_variable?") || src.contains("defined?");
    for r in &t.refs {
        if r.name.contains("::") {
            let Some((class, var)) = r.name.rsplit_once("::") else { continue };
            if class != "settings" && crate::sem::class_var(o.index, class, var, 0) == Some(false) {
                out.push(
                    "erb-unknown-variable",
                    Warning,
                    r.start,
                    r.end,
                    trf!("Class {class} does not define ${var}", "La classe {class} ne définit pas ${var}"),
                );
            }
            continue;
        }
        let name = r.name.as_str();
        if let Some((_, new)) = LEGACY_FACTS.iter().find(|f| f.0 == name) {
            if !callers.iter().any(|c| c.vars.contains(name)) {
                out.push("legacy_facts", Warning, r.start - 1, r.end, trf!("Legacy fact: use @facts['{new}']", "Fact obsolète : utiliser @facts['{new}']"));
                continue;
            }
        }
        // Without a known caller, nothing to say.
        if callers.is_empty() || guarded || assigned.contains(name) || TEMPLATE_GLOBALS.contains(&name) {
            continue;
        }
        let visible =
            callers.iter().all(|c| c.vars.contains(name) || (!c.owner.is_empty() && crate::sem::class_var(o.index, &c.owner, name, 0) != Some(false)));
        if !visible {
            let by: Vec<&str> = callers.iter().map(|c| c.owner.as_str()).filter(|c| !c.is_empty()).collect();
            let by = if by.is_empty() { tr!("the calling manifest", "le manifeste appelant").to_string() } else { by.join(", ") };
            out.push(
                "erb-unknown-variable",
                Warning,
                r.start - 1,
                r.end,
                trf!("@{name} is not defined in {by}: it will be nil", "@{name} n'est pas définie dans {by} : elle vaudra nil"),
            );
        }
    }
    out.0.sort_by_key(|d| (d.start, d.check));
}

fn layout(src: &str, toks: &[Token], out: &mut Out) {
    let mut offset = 0;
    // Lines inside a heredoc or a string are content, not code.
    let strings: Vec<(usize, usize)> = toks.iter().filter(|t| matches!(t.kind, Kind::SStr | Kind::DStr)).map(|t| (t.start, t.end)).collect();
    let has_heredoc = toks.iter().any(|t| t.kind == Kind::Heredoc);
    for raw in src.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        let inside = strings.iter().any(|&(s, e)| s < offset && offset < e);
        if !inside && !has_heredoc {
            let trimmed = line.trim_end();
            if trimmed.len() < line.len() {
                out.push("trailing_whitespace", Warning, offset + trimmed.len(), offset + line.len(), tr!("Trailing whitespace", "Espaces en fin de ligne"));
            }
            let indent = &line[..line.len() - line.trim_start().len()];
            if indent.contains('\t') {
                out.push(
                    "hard_tabs",
                    Error,
                    offset,
                    offset + indent.len(),
                    tr!("Tab in the indentation (use 2 spaces)", "Tabulation dans l'indentation (utiliser 2 espaces)"),
                );
            }
        }
        if line.chars().count() > 140 && !line.contains("://") && !line.contains("template(") {
            let at = line.char_indices().nth(140).map_or(line.len(), |x| x.0);
            out.push("140chars", Warning, offset + at, offset + line.len(), tr!("Line longer than 140 characters", "Ligne de plus de 140 caractères"));
        }
        offset += raw.len();
    }
    if !src.is_empty() && !src.ends_with('\n') {
        out.push("trailing_newline", Info, src.len(), src.len(), tr!("Missing newline at the end of the file", "Saut de ligne manquant en fin de fichier"));
    }
    for t in toks.iter().filter(|t| t.kind == Kind::Comment) {
        if t.text(src).starts_with("/*") {
            out.push("star_comments", Warning, t.start, t.start + 2, tr!("Use \"#\" comments", "Utiliser des commentaires « # »"));
        }
    }
}

fn strings(src: &str, toks: &[Token], out: &mut Out) {
    let toks: Vec<Token> = toks.iter().copied().filter(|t| t.kind != Kind::Comment).collect();
    for (i, t) in toks.iter().enumerate() {
        let text = t.text(src);
        match t.kind {
            Kind::DStr if !t.unterminated && text.len() >= 2 => {
                let body = &text[1..text.len() - 1];
                let only_var = (body.starts_with("${") && body.ends_with('}') && body.matches('$').count() == 1 && body.matches('}').count() == 1)
                    || (body.starts_with('$') && body.len() > 1 && body[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':'));
                if only_var {
                    out.push(
                        "only_variable_string",
                        Warning,
                        t.start,
                        t.end,
                        tr!("String holding only a variable: remove the quotes", "Chaîne ne contenant qu'une variable : retirer les guillemets"),
                    );
                } else if !body.contains(['$', '\\', '\'']) {
                    out.push(
                        "double_quoted_strings",
                        Warning,
                        t.start,
                        t.end,
                        tr!("Double quotes without interpolation: use single quotes", "Guillemets doubles sans interpolation : utiliser des apostrophes"),
                    );
                }
            }
            Kind::SStr if !t.unterminated => {
                let body = &text[1..text.len() - 1];
                if (body == "true" || body == "false") && i > 0 && toks[i - 1].is(src, "=>") {
                    out.push("quoted_booleans", Warning, t.start, t.end, tr!("Quoted boolean", "Booléen entre guillemets"));
                }
                if let Some(p) = body.find("${") {
                    out.push(
                        "single_quote_string_with_variables",
                        Warning,
                        t.start + 1 + p,
                        t.end,
                        tr!("\"${...}\" is not interpolated in single quotes", "« ${...} » n'est pas interpolé entre apostrophes"),
                    );
                }
            }
            _ => {}
        }
    }
}

fn variables(src: &str, toks: &[Token], parsed: &Parsed, out: &mut Out) {
    for (i, t) in toks.iter().enumerate() {
        if t.kind == Kind::Name
            && matches!(t.text(src), "hiera" | "hiera_array" | "hiera_hash" | "hiera_include")
            && toks.get(i + 1).is_some_and(|n| n.is(src, "("))
        {
            out.push(
                "deprecated_function",
                Warning,
                t.start,
                t.end,
                trf!("{}() is deprecated: use lookup()", "{}() est obsolète : utiliser lookup()", t.text(src)),
            );
        }
        let (name, start, end) = match t.kind {
            Kind::Var => (&t.text(src)[1..], t.start, t.end),
            _ => continue,
        };
        let (top, bare) = match name.strip_prefix("::") {
            Some(n) => (true, n),
            None => (false, name),
        };
        if bare == "facts" {
            // $facts['osfamily']
            if toks.get(i + 1).is_some_and(|n| n.is(src, "["))
                && let Some(k) = toks.get(i + 2).filter(|k| k.kind == Kind::SStr)
            {
                let key = k.text(src).trim_matches('\'');
                if let Some((_, new)) = LEGACY_FACTS.iter().find(|f| f.0 == key) {
                    out.push("legacy_facts", Warning, k.start, k.end, trf!("Legacy fact: use $facts['{new}']", "Fact obsolète : utiliser $facts['{new}']"));
                }
            }
            continue;
        }
        let local = parsed.vars.iter().any(|v| v.name == bare && v.scope.0 <= start && start <= v.scope.1);
        if let Some((_, new)) = LEGACY_FACTS.iter().find(|f| f.0 == bare)
            && !local
        {
            out.push("legacy_facts", Warning, start, end, trf!("Legacy fact: use $facts['{new}']", "Fact obsolète : utiliser $facts['{new}']"));
            continue;
        }
        if top && !bare.contains("::") {
            out.push("top_scope_facts", Info, start, end, trf!("Prefer $facts['{bare}'] to $::{bare}", "Préférer $facts['{bare}'] à $::{bare}"));
        }
    }
}

fn definitions(src: &str, p: &Parsed, o: &Options, out: &mut Out) {
    for d in &p.defs {
        if matches!(d.kind, DefKind::Node | DefKind::TypeAlias) {
            continue;
        }
        let end = d.name_start + src[d.name_start..].find(|c: char| !(c.is_ascii_alphanumeric() || "_:-".contains(c))).unwrap_or(0);
        if d.doc.trim().is_empty() {
            out.push("documentation", Info, d.name_start, end, trf!("{} is not documented", "{} n'est pas documenté(e)", d.name));
        }
        let mut optional = false;
        for param in &d.params {
            if param.default.is_some() {
                optional = true;
            } else if optional && d.kind != DefKind::Function {
                let at = p.vars.iter().find(|v| v.param && v.name == param.name && v.offset > d.name_start).map_or(d.name_start, |v| v.offset);
                out.push(
                    "parameter_order",
                    Warning,
                    at,
                    at + param.name.len() + 1,
                    trf!("The required parameter ${} follows an optional parameter", "Le paramètre requis ${} suit un paramètre optionnel", param.name),
                );
            }
        }
        // Autoloader: module::a::b must be in module/manifests/a/b.pp
        if let (Some(path), DefKind::Class | DefKind::Define) = (o.path, d.kind) {
            let path = path.to_string_lossy().replace('\\', "/");
            if let Some((root, rel)) = path.rsplit_once("/manifests/") {
                let mut parts = d.name.split("::");
                let module = parts.next().unwrap_or("");
                let tail: Vec<&str> = parts.collect();
                let expected = if tail.is_empty() { "init".to_string() } else { tail.join("/") };
                let folder = root.rsplit('/').next().unwrap_or("");
                let folder_ok = folder == module || folder.ends_with(&format!("-{module}"));
                if rel != format!("{expected}.pp") || !folder_ok {
                    out.push(
                        "autoloader_layout",
                        Warning,
                        d.name_start,
                        end,
                        trf!("{} should be in {module}/manifests/{expected}.pp", "{} devrait être dans {module}/manifests/{expected}.pp", d.name),
                    );
                }
            }
        }
    }
    for off in &p.case_without_default {
        out.push("case_without_default", Warning, *off, *off + 4, tr!("\"case\" without a \"default\" branch", "« case » sans branche « default »"));
    }
    for r in &p.reassigned {
        out.push("reassignment", Error, r.start, r.end, trf!("${} is already defined in this block", "${} est déjà définie dans ce bloc", r.name));
    }
}

fn resources(src: &str, p: &Parsed, o: &Options, out: &mut Out) {
    for r in &p.resources {
        let builtin = o.builtins.types.get(&r.ty);
        for body in &r.bodies {
            let title = body.title.map(|(s, e)| &src[s..e]);
            let mut seen = HashSet::new();
            for a in &body.attrs {
                if a.name != "*" && !seen.insert(a.name.as_str()) {
                    out.push("duplicate_params", Error, a.start, a.end, trf!("\"{}\" is already defined", "« {} » est déjà défini", a.name));
                }
            }
            // Known arguments of the type, define or class.
            let symbol = if r.ty == "class" {
                title.and_then(|t| o.index.find(t.trim_matches(['\'', '"']), &[DefKind::Class]))
            } else if builtin.is_none() {
                o.index.find(&r.ty, &[DefKind::Define])
            } else {
                None
            };
            let known: Option<HashSet<&str>> = match (builtin, symbol) {
                (Some(t), _) => Some(t.params.keys().map(String::as_str).collect()),
                // A native type read roughly may have parameters that cannot be seen.
                (None, Some(s)) if !s.open => Some(s.params.iter().map(|p| p.name.as_str()).collect()),
                _ => None,
            };
            if let Some(known) = &known {
                for a in &body.attrs {
                    let n = a.name.as_str();
                    if n != "*" && !known.contains(n) && !o.builtins.metaparams.contains_key(n) {
                        out.push(
                            "unknown-parameter",
                            Error,
                            a.start,
                            a.end,
                            trf!("\"{n}\" is not a parameter of {}", "« {n} » n'est pas un paramètre de {}", symbol.map_or(r.ty.as_str(), |s| &s.name)),
                        );
                    }
                }
            }
            if let Some(s) = symbol.filter(|s| !s.native && s.kind == DefKind::Define)
                && r.kind == ResKind::Normal
                && !body.splat
                && body.title.is_some()
                && title != Some("default")
                && r.bodies.iter().all(|b| b.title.map(|(s, e)| &src[s..e]) != Some("default"))
            {
                let missing: Vec<String> = s
                    .params
                    .iter()
                    .filter(|p| p.default.is_none() && !p.ty.as_deref().is_some_and(|t| t.starts_with("Optional")))
                    .filter(|p| !body.attrs.iter().any(|a| a.name == p.name))
                    // Given by a resource default "My::Type { ... }" of the file.
                    .filter(|q| {
                        !p.resources
                            .iter()
                            .any(|d| d.kind == ResKind::Default && d.ty == r.ty && d.bodies.iter().any(|b| b.attrs.iter().any(|a| a.name == q.name)))
                    })
                    .map(|p| format!("${}", p.name))
                    .collect();
                if !missing.is_empty() {
                    out.push(
                        "missing-required-parameter",
                        Error,
                        r.ty_start,
                        r.ty_end,
                        trf!("Missing required parameter(s): {}", "Paramètre(s) requis manquant(s) : {}", missing.join(", ")),
                    );
                }
            }
            if let Some((s, e)) = body.title {
                let t = &src[s..e];
                let bare = t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if r.kind == ResKind::Normal && bare && t != "default" {
                    out.push("unquoted_resource_title", Warning, s, e, tr!("Unquoted resource title", "Titre de ressource sans guillemets"));
                }
            }
            if let Some(a) = body.attrs.iter().enumerate().find(|(i, a)| *i > 0 && a.name == "ensure").map(|x| x.1) {
                out.push(
                    "ensure_first_param",
                    Warning,
                    a.start,
                    a.end,
                    tr!("\"ensure\" should be the first attribute", "« ensure » devrait être le premier attribut"),
                );
            }
            // Alignment of the arrows of a block written on several lines.
            let line = |p: usize| src[..p].matches('\n').count();
            let col = |p: usize| src[src[..p].rfind('\n').map_or(0, |x| x + 1)..p].chars().count();
            if body.attrs.len() > 1 && body.attrs.windows(2).all(|w| line(w[0].start) != line(w[1].start)) {
                let max = body.attrs.iter().map(|a| col(a.start) + a.name.len() + 1).max().unwrap_or(0);
                for a in body.attrs.iter().filter(|a| line(a.start) == line(a.arrow)) {
                    if col(a.arrow) != max {
                        out.push("arrow_alignment", Warning, a.arrow, a.arrow + 2, tr!("\"=>\" arrow not aligned", "Flèche « => » non alignée"));
                    }
                }
            }
            if let Some(a) = body.attrs.last() {
                let tail = &src[a.value.1..];
                let next = tail.trim_start_matches([' ', '\t']);
                if !body.trailing_comma && (next.starts_with('\n') || next.starts_with('#')) && !src[a.value.0..a.value.1].starts_with("@(") {
                    let mut s = a.value.1 - 1;
                    while !src.is_char_boundary(s) {
                        s -= 1;
                    }
                    out.push("trailing_comma", Info, s, a.value.1, tr!("Missing trailing comma", "Virgule finale manquante"));
                }
            }
        }
    }
}

/// `# lint:ignore:check1 check2` (a line, or a block up to `# lint:endignore`).
fn apply_ignores(src: &str, toks: &[Token], disabled: &HashSet<String>, diags: &mut Vec<Diag>) {
    let line = |p: usize| src[..p.min(src.len())].matches('\n').count();
    let mut ranges: Vec<(String, usize, usize)> = Vec::new();
    let mut open: Vec<(Vec<String>, usize)> = Vec::new();
    for t in toks.iter().filter(|t| t.kind == Kind::Comment) {
        let body = t.text(src).trim_start_matches('#').trim();
        let l = line(t.start);
        if let Some(rest) = body.strip_prefix("lint:ignore:") {
            let checks: Vec<String> = rest.split_whitespace().map(|w| w.trim_start_matches("lint:ignore:").to_string()).collect();
            let own_line = src[..t.start].rsplit('\n').next().is_some_and(|h| h.trim().is_empty());
            if own_line {
                open.push((checks, l));
            } else {
                ranges.extend(checks.into_iter().map(|c| (c, l, l)));
            }
        } else if body.starts_with("lint:endignore")
            && let Some((checks, from)) = open.pop()
        {
            ranges.extend(checks.into_iter().map(|c| (c, from, l)));
        }
    }
    for (checks, from) in open {
        ranges.extend(checks.into_iter().map(|c| (c, from, usize::MAX)));
    }
    diags.retain(|d| {
        if d.check == "syntax" {
            return true;
        }
        let l = line(d.start);
        !disabled.contains(d.check) && !ranges.iter().any(|(c, a, b)| c == d.check && *a <= l && l <= *b)
    });
}
