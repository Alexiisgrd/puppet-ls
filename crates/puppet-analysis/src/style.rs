//! Style rules of puppet-lint that work on the tree and the tokens.

use crate::lexer::{Kind, Token};
use crate::lint::{Options, Out, Severity};
use crate::parser::{DefKind, K, Node, Parsed, children};
use Severity::{Error, Warning};

/// Rules turned off by default (`--xxx-check` turns them on).
pub const OPT_IN: &[&str] = &["80chars", "quoted_booleans", "class_inherits_from_params_class", "code_on_top_scope"];

pub fn tokens(src: &str, toks: &[Token], _o: &Options, out: &mut Out) {
    let mut last: Option<Token> = None;
    let code: Vec<Token> = toks.iter().copied().filter(|t| t.kind != Kind::Comment).collect();
    for (i, t) in code.iter().enumerate() {
        let text = t.text(src);
        match t.kind {
            Kind::Op => {
                if matches!(text, "<-" | "<~") {
                    out.push(
                        "right_to_left_relationship",
                        Warning,
                        t.start,
                        t.end,
                        tr!("Write the relationship from left to right", "Écrire la relation de gauche à droite"),
                    );
                }
                if matches!(text, "->" | "~>" | "<-" | "<~") && code.get(i + 1).is_some_and(|n| src[t.end..n.start].contains('\n')) {
                    out.push(
                        "arrow_on_right_operand_line",
                        Warning,
                        t.start,
                        t.end,
                        tr!("The arrow should be on the line of the right operand", "La flèche doit être sur la ligne de l'opérande droit"),
                    );
                }
                if text == "=>" && last.is_some_and(|p| p.end == t.start) {
                    out.push("space_before_arrow", Warning, t.start, t.end, tr!("A space is needed before \"=>\"", "Il faut un espace avant « => »"));
                }
            }
            Kind::SStr | Kind::DStr if !t.unterminated && text.len() >= 2 => {
                let body = &text[1..text.len() - 1];
                if body.starts_with("puppet:///") && !body.starts_with("puppet:///modules/") && !body.starts_with("puppet:///$") {
                    out.push(
                        "puppet_url_without_modules",
                        Warning,
                        t.start,
                        t.end,
                        tr!("Use puppet:///modules/<module>/...", "Utiliser puppet:///modules/<module>/..."),
                    );
                }
                if t.kind == Kind::DStr {
                    not_enclosed(body, t.start + 1, out);
                }
            }
            _ => {}
        }
        last = Some(*t);
    }
    // Indentation, and "//" which is not a comment.
    let inside = |at: usize| toks.iter().any(|t| matches!(t.kind, Kind::SStr | Kind::DStr | Kind::Comment) && t.start < at && at < t.end);
    let heredoc = toks.iter().any(|t| t.kind == Kind::Heredoc);
    let mut offset = 0;
    for raw in src.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        let body = line.trim_start_matches([' ', '\t']);
        let indent = &line[..line.len() - body.len()];
        if !body.is_empty() && !inside(offset) {
            if !heredoc && (indent.contains('\t') || indent.len() % 2 != 0) {
                out.push(
                    "2sp_soft_tabs",
                    Warning,
                    offset,
                    offset + indent.len(),
                    tr!("Indentation: multiples of 2 spaces", "Indentation : multiples de 2 espaces"),
                );
            }
            if body.starts_with("//") && !inside(offset + indent.len()) && !heredoc {
                out.push(
                    "slash_comments",
                    Warning,
                    offset + indent.len(),
                    offset + line.len(),
                    tr!("\"//\" is not a Puppet comment: use \"#\"", "« // » n'est pas un commentaire Puppet : utiliser « # »"),
                );
            }
        }
        if line.chars().count() > 80 && !line.contains("://") {
            out.push("80chars", Warning, offset, offset + line.len(), tr!("Line longer than 80 characters", "Ligne de plus de 80 caractères"));
        }
        offset += raw.len();
    }
}

/// `"$a"`: the variable should be written `${a}`.
fn not_enclosed(body: &str, start: usize, out: &mut Out) {
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'$' if b.get(i + 1).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b':') => {
                let len = b[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b':').count();
                out.push(
                    "variables_not_enclosed",
                    Warning,
                    start + i,
                    start + i + 1 + len,
                    tr!("Enclose the variable in braces: ${...}", "Entourer la variable d'accolades : ${...}"),
                );
                i += len;
            }
            b'$' if b.get(i + 1) == Some(&b'{') => {
                // The interpolated code may itself hold strings: it is skipped.
                let mut depth = 0;
                while i < b.len() {
                    match b[i] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

pub fn check(src: &str, p: &Parsed, o: &Options, out: &mut Out) {
    let in_manifests = o.path.is_some_and(|p| p.components().any(|c| c.as_os_str() == "manifests"));
    for n in &p.ast {
        walk(src, n, false, out);
        let harmless = matches!(n.k, K::Def { .. } | K::NodeDef(..) | K::TypeAlias(..));
        if in_manifests && !harmless && !o.path.is_some_and(|p| p.ends_with("site.pp")) {
            out.push("code_on_top_scope", Warning, n.s, n.e, tr!("Code outside of any class", "Code hors de toute classe"));
        }
    }
    for v in p.vars.iter().filter(|v| v.name.chars().any(|c| c.is_ascii_uppercase())) {
        out.push("variable_is_lowercase", Warning, v.offset, v.offset + v.name.len() + 1, format!("${} : minuscules uniquement", v.name));
    }
}

fn walk(src: &str, n: &Node, in_def: bool, out: &mut Out) {
    let mut inner = in_def;
    match &n.k {
        K::Def { kind: DefKind::Class | DefKind::Define, name, name_s, parent, .. } => {
            let (s, e) = (*name_s, *name_s + name.len());
            if in_def {
                out.push("nested_classes_or_defines", Warning, s, e, tr!("Do not nest classes and defines", "Ne pas imbriquer les classes et les defines"));
            }
            if let Some((parent, ps)) = parent {
                let root = |x: &str| x.trim_start_matches("::").split("::").next().unwrap_or("").to_string();
                if root(parent) != root(name) {
                    out.push(
                        "inherits_across_namespaces",
                        Warning,
                        *ps,
                        *ps + parent.len(),
                        tr!("Inheritance across module namespaces", "Héritage hors du namespace du module"),
                    );
                }
                if parent.ends_with("::params") {
                    out.push(
                        "class_inherits_from_params_class",
                        Warning,
                        *ps,
                        *ps + parent.len(),
                        tr!("Prefer Hiera data to a params class", "Préférer les données Hiera à une classe params"),
                    );
                }
            }
            inner = true;
        }
        K::NodeDef(names, _) => {
            for x in names {
                if matches!(&x.k, K::Name(w) if w != "default") {
                    out.push("unquoted_node_name", Warning, x.s, x.e, tr!("Unquoted node name", "Nom de node sans guillemets"));
                }
            }
        }
        K::Case(_, items) => {
            for v in items.iter().flat_map(|i| &i.0) {
                let bare = match &v.k {
                    K::Name(w) => !matches!(w.as_str(), "default" | "true" | "false" | "undef"),
                    // "Debian" looks like a type, but is not one.
                    K::Type(w) => !crate::builtins::DATA_TYPES.iter().any(|d| *d == w),
                    _ => false,
                };
                if bare {
                    out.push("unquoted_string_in_case", Warning, v.s, v.e, tr!("Unquoted string in \"case\"", "Chaîne sans guillemets dans « case »"));
                }
            }
        }
        K::Resource { ty, bodies, .. } => {
            let ty = match &ty.k {
                K::Name(x) => x.as_str(),
                _ => "",
            };
            for a in bodies.iter().flat_map(|b| &b.attrs) {
                if matches!(a.value.k, K::Selector(..)) {
                    out.push(
                        "selector_inside_resource",
                        Warning,
                        a.value.s,
                        a.value.e,
                        tr!("Move the selector out of the resource", "Sortir le sélecteur de la ressource"),
                    );
                }
                if ty == "file" && a.name == "ensure" && matches!(&a.value.k, K::Str { text: Some(t), .. } if t.starts_with('/')) {
                    out.push(
                        "ensure_not_symlink_target",
                        Warning,
                        a.value.s,
                        a.value.e,
                        tr!("Use ensure => link and target => ...", "Utiliser ensure => link et target => ..."),
                    );
                }
                if matches!(ty, "file" | "concat") && a.name == "mode" {
                    mode(src, &a.value, out);
                }
            }
        }
        _ => {}
    }
    children(n, &mut |c| walk(src, c, inner, out));
}

fn mode(src: &str, v: &Node, out: &mut Out) {
    let text = match &v.k {
        K::Num(_) => {
            out.push("unquoted_file_mode", Warning, v.s, v.e, tr!("The file mode should be a string", "Le mode de fichier doit être une chaîne"));
            &src[v.s..v.e]
        }
        K::Str { text: Some(t), .. } => t.as_str(),
        _ => return,
    };
    if text.len() == 3 && text.chars().all(|c| ('0'..='7').contains(&c)) {
        out.push("file_mode", Error, v.s, v.e, trf!("Write the mode with 4 digits: '0{text}'", "Écrire le mode sur 4 chiffres : '0{text}'"));
    }
}
