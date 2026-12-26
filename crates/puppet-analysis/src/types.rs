//! Valeurs littérales et vérification des types Puppet. Tout ce qui est
//! incertain est accepté : un faux positif coûte plus qu'un oubli.

use crate::index::Index;
use crate::parser::{parse, DefKind, Node, K};

#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Undef,
    Array(Vec<Val>),
    Hash(Vec<(Val, Val)>),
    Sensitive,
    Unknown,
}

pub fn literal(n: &Node) -> Val {
    match &n.k {
        K::Str { text: Some(t), .. } => Val::Str(t.clone()),
        K::Num(t) => {
            let l = t.to_lowercase();
            if let Some(h) = l.strip_prefix("0x") {
                i64::from_str_radix(h, 16).map_or(Val::Unknown, Val::Int)
            } else if l.contains(['.', 'e']) {
                l.parse().map_or(Val::Unknown, Val::Float)
            } else if l.len() > 1 && l.starts_with('0') {
                i64::from_str_radix(&l[1..], 8).map_or(Val::Unknown, Val::Int)
            } else {
                l.parse().map_or(Val::Unknown, Val::Int)
            }
        }
        K::Unary(op, x) if op == "-" => match literal(x) {
            Val::Int(i) => i.checked_neg().map_or(Val::Unknown, Val::Int),
            Val::Float(f) => Val::Float(-f),
            _ => Val::Unknown,
        },
        K::Name(x) => match x.as_str() {
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            "undef" => Val::Undef,
            "default" => Val::Unknown,
            _ => Val::Str(x.clone()),
        },
        K::Array(a) => {
            if a.iter().any(|x| matches!(&x.k, K::Unary(o, _) if o == "*")) {
                Val::Unknown
            } else {
                Val::Array(a.iter().map(literal).collect())
            }
        }
        K::Hash(p) => Val::Hash(p.iter().map(|(k, v)| (literal(k), literal(v))).collect()),
        K::Call { name, .. } if matches!(&name.k, K::Type(t) if t == "Sensitive") => Val::Sensitive,
        _ => Val::Unknown,
    }
}

fn bound(n: Option<&Node>, open: f64) -> f64 {
    match n.map(literal) {
        Some(Val::Int(i)) => i as f64,
        Some(Val::Float(f)) => f,
        _ => open,
    }
}

fn size_ok(len: usize, args: &[Node]) -> bool {
    (len as f64) >= bound(args.first(), 0.0) && (len as f64) <= bound(args.get(1), f64::INFINITY)
}

/// La valeur est-elle acceptée par l'expression de type ?
pub fn accepts(ty: &Node, v: &Val, index: &Index, depth: usize) -> bool {
    if depth > 20 || *v == Val::Unknown {
        return true;
    }
    let (name, args): (&str, &[Node]) = match &ty.k {
        K::Type(n) => (n, &[]),
        K::Access(b, a) => match &b.k {
            K::Type(n) => (n, a),
            _ => return true,
        },
        _ => return true,
    };
    let sub = |t: &Node, v: &Val| accepts(t, v, index, depth + 1);
    match name.trim_start_matches("::") {
        "String" => matches!(v, Val::Str(s) if size_ok(s.chars().count(), args)),
        "Integer" => matches!(v, Val::Int(i) if *i as f64 >= bound(args.first(), f64::NEG_INFINITY) && *i as f64 <= bound(args.get(1), f64::INFINITY)),
        "Float" => matches!(v, Val::Float(f) if *f >= bound(args.first(), f64::NEG_INFINITY) && *f <= bound(args.get(1), f64::INFINITY)),
        "Numeric" => matches!(v, Val::Int(_) | Val::Float(_)),
        "Boolean" => matches!(v, Val::Bool(_)),
        "Undef" => *v == Val::Undef,
        "Enum" | "Values" => match v {
            Val::Str(s) => args.iter().any(|a| matches!(literal(a), Val::Str(x) if x == *s)) || args.is_empty(),
            Val::Bool(b) if name == "Values" => args.iter().any(|a| matches!(literal(a), Val::Str(x) if x == b.to_string())),
            _ => name == "Values",
        },
        "Pattern" => matches!(v, Val::Str(_)),
        "Optional" => *v == Val::Undef || args.first().is_none_or(|t| match &t.k {
            K::Str { text: Some(s), .. } => *v == Val::Str(s.clone()),
            _ => sub(t, v),
        }),
        "NotUndef" => *v != Val::Undef && args.first().is_none_or(|t| sub(t, v)),
        "Variant" => args.is_empty() || args.iter().any(|t| sub(t, v)),
        "Array" => match v {
            Val::Array(a) => args.first().is_none_or(|t| a.iter().all(|x| sub(t, x))) && size_ok(a.len(), args.get(1..).unwrap_or(&[])),
            _ => false,
        },
        "Hash" => match v {
            Val::Hash(h) => {
                args.len() < 2 || h.iter().all(|(k, x)| sub(&args[0], k) && sub(&args[1], x)) && size_ok(h.len(), &args[2..])
            }
            _ => false,
        },
        "Struct" => match (v, args.first().map(|a| &a.k)) {
            (Val::Hash(h), Some(K::Hash(fields))) => {
                let field = |n: &Node| -> (Option<String>, bool) {
                    match &n.k {
                        K::Access(b, a) => {
                            let optional = matches!(&b.k, K::Type(t) if t == "Optional");
                            let name = a.first().map(literal);
                            (if let Some(Val::Str(s)) = name { Some(s) } else { None }, optional)
                        }
                        _ => match literal(n) {
                            Val::Str(s) => (Some(s), false),
                            _ => (None, false),
                        },
                    }
                };
                let known: Vec<_> = fields.iter().map(|(k, t)| (field(k), t)).collect();
                if known.iter().any(|k| k.0 .0.is_none()) || h.iter().any(|(k, _)| *k == Val::Unknown) {
                    return true;
                }
                h.iter().all(|(k, x)| known.iter().any(|f| Val::Str(f.0 .0.clone().unwrap()) == *k && sub(f.1, x)))
                    && known.iter().all(|((n, optional), t)| {
                        *optional || h.iter().any(|(k, _)| *k == Val::Str(n.clone().unwrap())) || sub(t, &Val::Undef)
                    })
            }
            (Val::Hash(_), _) => true,
            _ => false,
        },
        "Sensitive" => *v == Val::Sensitive,
        "Data" | "Scalar" | "ScalarData" | "RichData" => !matches!(v, Val::Sensitive) || name == "RichData",
        other => match index.find(other, &[DefKind::TypeAlias]).and_then(|s| s.alias.as_deref()) {
            Some(def) => parse(def).ast.first().is_none_or(|t| sub(t, v)),
            None => true,
        },
    }
}

/// Même chose pour un type écrit sous forme de texte.
pub fn accepts_text(ty: &str, v: &Val, index: &Index) -> bool {
    parse(ty).ast.first().is_none_or(|t| accepts(t, v, index, 0))
}
