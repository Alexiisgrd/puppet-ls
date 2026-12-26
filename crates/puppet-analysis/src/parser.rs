//! Recursive descent parser. It does not build a full tree: it notes what
//! completion, navigation and the linter need.

use crate::lexer::{Kind, Token, lex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefKind {
    Class,
    Define,
    Function,
    Plan,
    TypeAlias,
    Node,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: Option<String>,
    pub default: Option<String>,
    pub doc: String,
    pub rest: bool,
}

#[derive(Debug, Clone)]
pub struct Def {
    pub kind: DefKind,
    pub name: String,
    pub name_start: usize,
    pub start: usize,
    pub end: usize,
    pub params: Vec<Param>,
    pub doc: String,
    pub inherits: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VarDecl {
    pub name: String,
    pub offset: usize,
    pub scope: (usize, usize),
    pub param: bool,
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub name: String,
    pub start: usize,
    pub end: usize,
    pub arrow: usize,
    pub value: (usize, usize),
}

#[derive(Debug, Clone)]
pub struct Body {
    pub title: Option<(usize, usize)>,
    pub attrs: Vec<Attr>,
    pub splat: bool,
    pub trailing_comma: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResKind {
    Normal,
    Default,
    Override,
}

#[derive(Debug, Clone)]
pub struct Resource {
    pub ty: String,
    pub ty_start: usize,
    pub ty_end: usize,
    pub kind: ResKind,
    pub bodies: Vec<Body>,
}

#[derive(Debug, Clone)]
pub struct Ref {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub ast: Vec<Node>,
    pub defs: Vec<Def>,
    pub vars: Vec<VarDecl>,
    pub resources: Vec<Resource>,
    pub class_refs: Vec<Ref>,
    pub case_without_default: Vec<usize>,
    pub reassigned: Vec<Ref>,
    /// First syntax error (start, end, message).
    pub error: Option<(usize, usize, String)>,
}

/// Node of the syntax tree.
#[derive(Debug, Clone)]
pub struct Node {
    pub s: usize,
    pub e: usize,
    pub k: K,
}

pub type Pairs = Vec<(Node, Node)>;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct NAttr {
    pub name: String,
    pub s: usize,
    pub e: usize,
    pub value: Node,
}

#[derive(Debug, Clone)]
pub struct NBody {
    pub title: Option<Node>,
    pub attrs: Vec<NAttr>,
}

#[derive(Debug, Clone)]
pub struct NParam {
    pub name: String,
    /// Position of the "$".
    pub s: usize,
    pub ty: Option<Box<Node>>,
    pub default: Option<Box<Node>>,
    pub rest: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum K {
    Var(String),
    /// Literal text (None when interpolated) and pieces of interpolated code.
    Str {
        text: Option<String>,
        parts: Vec<Node>,
        quote: u8,
    },
    Num(String),
    Regex,
    Name(String),
    Type(String),
    Array(Vec<Node>),
    Hash(Pairs),
    Access(Box<Node>, Vec<Node>),
    Binary(String, Box<Node>, Box<Node>),
    Unary(String, Box<Node>),
    Assign(Box<Node>, Box<Node>),
    Call {
        name: Box<Node>,
        args: Vec<Node>,
        lambda: Option<Box<Node>>,
    },
    Method {
        recv: Box<Node>,
        name: String,
        args: Vec<Node>,
        lambda: Option<Box<Node>>,
    },
    Lambda {
        params: Vec<NParam>,
        body: Vec<Node>,
    },
    Selector(Box<Node>, Pairs),
    If {
        unless: bool,
        branches: Vec<(Node, Vec<Node>)>,
        other: Option<Vec<Node>>,
    },
    Case(Box<Node>, Vec<(Vec<Node>, Vec<Node>)>),
    Resource {
        ty: Box<Node>,
        kind: ResKind,
        virt: u8,
        bodies: Vec<NBody>,
    },
    Collector(Box<Node>, Option<Box<Node>>, Vec<NAttr>),
    Def {
        kind: DefKind,
        name: String,
        name_s: usize,
        params: Vec<NParam>,
        parent: Option<(String, usize)>,
        returns: Option<Box<Node>>,
        body: Vec<Node>,
    },
    NodeDef(Vec<Node>, Vec<Node>),
    TypeAlias(String, usize, Box<Node>),
    Relation(Box<Node>, String, usize, Box<Node>),
    Error,
}

const STATEMENT_CALLS: &[&str] =
    &["require", "realize", "include", "contain", "tag", "debug", "info", "notice", "warning", "err", "fail", "import", "break", "next", "return"];
const MAX_DEPTH: usize = 150;

pub fn parse(src: &str) -> Parsed {
    parse_nested(src, 0)
}

fn parse_nested(src: &str, depth: usize) -> Parsed {
    let mut p = Parser::new(src, depth);
    while p.peek().kind != Kind::Eof {
        let before = p.i;
        if let Some(n) = p.statement() {
            p.out.ast.push(n);
        }
        if p.i == before {
            p.fail(tr!("unexpected element", "élément inattendu"));
            p.i += 1;
        }
    }
    p.out
}

/// Signature of an EPP template: `| Type $a, $b = 1 |` followed by the code.
pub fn parse_epp_code(src: &str) -> (Option<Vec<NParam>>, Parsed) {
    let mut p = Parser::new(src, 0);
    p.template = true;
    p.epp_signature = true;
    let sig = p.at("|").then(|| p.params("|", "|").1);
    p.epp_signature = false;
    while p.peek().kind != Kind::Eof {
        let before = p.i;
        if let Some(n) = p.statement() {
            p.out.ast.push(n);
        }
        if p.i == before {
            p.fail(tr!("unexpected element", "élément inattendu"));
            p.i += 1;
        }
    }
    (sig, p.out)
}

struct Parser<'a> {
    src: &'a str,
    all: Vec<Token>,
    toks: Vec<Token>,
    i: usize,
    depth: usize,
    scopes: Vec<(usize, usize)>,
    assigned: Vec<Vec<String>>,
    out: Parsed,
    /// EPP template: a lone value is output there, not ignored.
    template: bool,
    /// Reading the signature of an EPP: named parameters, in any order.
    epp_signature: bool,
    /// (start of the bodies, heredoc, end of its body) of the last heredoc read.
    heredoc_end: Option<(usize, usize, usize)>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, depth: usize) -> Self {
        let all = lex(src);
        let mut toks: Vec<Token> = all.iter().copied().filter(|t| t.kind != Kind::Comment).collect();
        toks.push(Token { kind: Kind::Eof, start: src.len(), end: src.len(), space: true, bol: true, unterminated: false });
        let mut p = Parser {
            src,
            all,
            toks,
            i: 0,
            depth,
            scopes: vec![(0, usize::MAX)],
            assigned: vec![Vec::new()],
            out: Parsed::default(),
            epp_signature: false,
            heredoc_end: None,
            template: false,
        };
        if let Some(t) = p.all.iter().find(|t| t.unterminated) {
            let what = match t.kind {
                Kind::Comment => tr!("unclosed comment", "commentaire non refermé"),
                Kind::Heredoc => tr!("unclosed heredoc", "heredoc non refermé"),
                _ => tr!("unclosed string", "chaîne non refermée"),
            };
            p.out.error = Some((t.start, (t.start + 1).min(src.len()), what.into()));
        }
        p
    }
    fn node(&self, s: usize, k: K) -> Node {
        Node { s, e: self.prev_end().max(s), k }
    }
    fn peek(&self) -> Token {
        self.toks[self.i]
    }
    fn nth(&self, n: usize) -> Token {
        self.toks[(self.i + n).min(self.toks.len() - 1)]
    }
    fn text(&self, t: Token) -> &'a str {
        &self.src[t.start..t.end]
    }
    fn at(&self, s: &str) -> bool {
        self.peek().is(self.src, s)
    }
    fn bump(&mut self) -> Token {
        let t = self.peek();
        if t.kind != Kind::Eof {
            self.i += 1;
        }
        t
    }
    fn eat(&mut self, s: &str) -> bool {
        let ok = self.at(s);
        if ok {
            self.i += 1;
        }
        ok
    }
    fn prev_end(&self) -> usize {
        if self.i == 0 { 0 } else { self.toks[self.i - 1].end }
    }
    fn fail(&mut self, msg: &str) {
        if self.out.error.is_some() {
            return;
        }
        let t = self.peek();
        let found = if t.kind == Kind::Eof { tr!("the end of the file", "la fin du fichier").to_string() } else { trf!("\"{}\"", "« {} »", self.text(t)) };
        let start = if t.kind == Kind::Eof { self.src.trim_end().len().saturating_sub(1) } else { t.start };
        let mut start = start;
        while !self.src.is_char_boundary(start) {
            start -= 1;
        }
        self.out.error = Some((start, t.end.max(start), trf!("{msg} (found {found})", "{msg} (trouvé {found})")));
    }
    fn expect(&mut self, s: &str) -> bool {
        if self.eat(s) {
            return true;
        }
        self.fail(&trf!("\"{s}\" expected", "« {s} » attendu"));
        false
    }

    /// Comments right above the line holding `pos`.
    fn doc_above(&self, pos: usize) -> String {
        let head = &self.src[..pos];
        let head = &head[..head.rfind('\n').map_or(0, |p| p + 1)];
        let mut lines: Vec<&str> = head
            .lines()
            .rev()
            .take_while(|l| l.trim_start().starts_with('#'))
            .map(|l| l.trim_start().trim_start_matches('#'))
            .map(|l| l.strip_prefix(' ').unwrap_or(l))
            .collect();
        lines.reverse();
        lines.join("\n")
    }

    fn statement(&mut self) -> Option<Node> {
        if self.eat(";") {
            return None;
        }
        let mut left = self.operand()?;
        while self.at("->") || self.at("~>") || self.at("<-") || self.at("<~") {
            let op = self.bump();
            let Some(right) = self.operand() else {
                self.fail(tr!("operand expected after the arrow", "opérande attendu après la flèche"));
                break;
            };
            let s = left.s;
            left = self.node(s, K::Relation(Box::new(left), self.text(op).into(), op.start, Box::new(right)));
        }
        Some(left)
    }

    fn operand(&mut self) -> Option<Node> {
        let t = self.peek();
        let word = if t.kind == Kind::Name { self.text(t) } else { "" };
        let n1 = self.nth(1);
        match word {
            "class" if matches!(n1.kind, Kind::Name | Kind::TypeName) && !n1.is(self.src, "[") => return Some(self.definition(DefKind::Class)),
            "class" if n1.is(self.src, "{") => {
                self.i += 1;
                let ty = self.node(t.start, K::Name("class".into()));
                return Some(self.resource(ty, "class".into(), t, ResKind::Normal, 0));
            }
            "define" if matches!(n1.kind, Kind::Name | Kind::TypeName) && !n1.is(self.src, "[") => return Some(self.definition(DefKind::Define)),
            "function" if n1.kind == Kind::Name => return Some(self.definition(DefKind::Function)),
            "plan" if n1.kind == Kind::Name => return Some(self.definition(DefKind::Plan)),
            "type" if n1.kind == Kind::TypeName => return Some(self.type_alias()),
            "node" if !n1.is(self.src, "{") && !n1.is(self.src, "(") => return Some(self.node_def()),
            "site" if n1.is(self.src, "{") => self.fail(tr!("the \"site\" block was removed", "le bloc « site » a été supprimé")),
            _ => {}
        }
        let mut virt = 0;
        if t.is(self.src, "@") || t.is(self.src, "@@") {
            self.i += 1;
            virt = if self.text(t) == "@" { 1 } else { 2 };
            if self.peek().kind == Kind::Name && self.text(self.peek()) == "class" && self.nth(1).is(self.src, "{") {
                self.fail(tr!("a class cannot be virtual or exported", "une classe ne peut pas être virtuelle ni exportée"));
                self.i += 1;
                let ty = self.node(t.start, K::Name("class".into()));
                return Some(self.resource(ty, "class".into(), t, ResKind::Normal, virt));
            }
        }
        let start_i = self.i;
        let e = self.expression();
        if self.i == start_i {
            return None;
        }
        let first = self.toks[start_i];
        if self.at("{") {
            let form = match &e.k {
                K::Name(n) => Some((n.clone(), ResKind::Normal)),
                K::Type(n) => Some((n.to_lowercase(), ResKind::Default)),
                K::Access(base, _) => match &base.k {
                    K::Type(n) => Some((n.to_lowercase(), ResKind::Override)),
                    _ => None,
                },
                _ => None,
            };
            if let Some((name, kind)) = form {
                if virt > 0 && kind != ResKind::Normal {
                    self.fail(tr!("only a resource can be virtual or exported", "seule une ressource peut être virtuelle ou exportée"));
                }
                return Some(self.resource(e, name, first, kind, virt));
            }
        }
        if let K::Name(name) = &e.k {
            if STATEMENT_CALLS.contains(&name.as_str()) && self.starts_value() {
                let name = name.clone();
                let mut args = Vec::new();
                loop {
                    let a = self.expression();
                    if matches!(name.as_str(), "include" | "require" | "contain") {
                        self.class_arg(&a);
                    }
                    args.push(a);
                    if !self.eat(",") || !self.starts_value() {
                        break;
                    }
                }
                let s = e.s;
                return Some(self.node(s, K::Call { name: Box::new(e), args, lambda: None }));
            }
        }
        // A lone value has no effect, except at the end of a block or in a relationship.
        let inert = match &e.k {
            K::Name(n) => !STATEMENT_CALLS.contains(&n.as_str()),
            K::Var(_) | K::Num(_) | K::Array(_) | K::Hash(_) => true,
            K::Binary(op, ..) => matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">="),
            K::Str { parts, .. } => parts.is_empty(),
            _ => false,
        };
        if inert && !self.template {
            let arrows = ["->", "~>", "<-", "<~"];
            let related = arrows.iter().any(|a| self.at(a) || (start_i > 0 && self.toks[start_i - 1].is(self.src, a)));
            if !(related || self.at("}") || self.peek().kind == Kind::Eof) && self.out.error.is_none() {
                self.out.error = Some((e.s, e.e, trf!("\"{}\" has no effect", "« {} » n'a aucun effet", self.src[e.s..e.e].trim())));
            }
        }
        Some(e)
    }

    fn starts_value(&self) -> bool {
        let t = self.peek();
        match t.kind {
            Kind::Eof => false,
            Kind::Op => matches!(self.text(t), "[" | "(" | "!" | "-" | "{"),
            _ => true,
        }
    }

    /// Notes the class names given to include/require/contain.
    fn class_arg(&mut self, n: &Node) {
        match &n.k {
            K::Array(items) => {
                for i in items {
                    self.class_arg(i);
                }
            }
            K::Name(_) | K::Str { .. } => {
                if let Some(t) = self.toks.iter().copied().find(|t| t.start == n.s) {
                    self.class_token(t);
                }
            }
            _ => {}
        }
    }

    fn class_token(&mut self, t: Token) {
        let (mut s, mut e) = (t.start, t.end);
        match t.kind {
            Kind::Name => {}
            Kind::SStr | Kind::DStr if !t.unterminated && !self.text(t).contains('$') => {
                s += 1;
                e -= 1;
            }
            _ => return,
        }
        let name = self.src[s..e].trim_start_matches("::").to_string();
        if !name.is_empty() {
            self.out.class_refs.push(Ref { name, start: s, end: e });
        }
    }

    fn definition(&mut self, kind: DefKind) -> Node {
        let kw = self.bump();
        let name_tok = self.bump();
        let name = self.text(name_tok).trim_start_matches("::").to_string();
        let idx = self.out.defs.len();
        self.out.defs.push(Def {
            kind,
            name: name.clone(),
            name_start: name_tok.start,
            start: kw.start,
            end: self.src.len(),
            params: Vec::new(),
            doc: self.doc_above(kw.start),
            inherits: None,
        });
        self.scopes.push((kw.start, usize::MAX));
        self.assigned.push(Vec::new());
        let first_var = self.out.vars.len();
        let mut nparams = Vec::new();
        if self.at("(") {
            let (params, np) = self.params("(", ")");
            self.out.defs[idx].params = params;
            nparams = np;
        }
        let mut parent = None;
        if self.eat("inherits") {
            let t = self.bump();
            let pname = self.text(t).trim_start_matches("::").to_string();
            self.class_token(t);
            self.out.defs[idx].inherits = Some(pname.clone());
            parent = Some((pname, t.start));
        }
        let mut returns = None;
        if self.eat(">>") {
            returns = Some(Box::new(self.expression()));
        }
        let body = self.block();
        let end = self.prev_end();
        self.out.defs[idx].end = end;
        self.close_scope(kw.start, end, first_var);
        // The @param documentation of puppet-strings completes the parameters.
        let doc = self.out.defs[idx].doc.clone();
        for p in &mut self.out.defs[idx].params {
            p.doc = param_doc(&doc, &p.name);
        }
        self.node(kw.start, K::Def { kind, name, name_s: name_tok.start, params: nparams, parent, returns, body })
    }

    fn close_scope(&mut self, start: usize, end: usize, first_var: usize) {
        self.scopes.pop();
        self.assigned.pop();
        for v in &mut self.out.vars[first_var..] {
            if v.scope == (start, usize::MAX) {
                v.scope = (start, end);
            }
        }
    }

    fn params(&mut self, open: &str, close: &str) -> (Vec<Param>, Vec<NParam>) {
        let mut out = Vec::new();
        let mut nodes = Vec::new();
        if !self.expect(open) {
            return (out, nodes);
        }
        let mut optional = false;
        while !self.at(close) && self.peek().kind != Kind::Eof {
            let mut ty = None;
            let mut nty = None;
            if self.peek().kind == Kind::TypeName {
                let s = self.peek().start;
                // "String *$x" is not a multiplication.
                nty = Some(Box::new(self.postfix()));
                ty = Some(self.src[s..self.prev_end().max(s)].to_string());
            }
            let rest = self.eat("*");
            if self.peek().kind != Kind::Var {
                self.fail(tr!("parameter \"$name\" expected", "paramètre « $nom » attendu"));
                break;
            }
            let v = self.bump();
            let name = self.text(v)[1..].to_string();
            self.declare(&name, v, true);
            let mut default = None;
            let mut nd = None;
            if self.eat("=") {
                let s = self.peek().start;
                nd = Some(Box::new(self.expression()));
                default = Some(self.src[s..self.prev_end().max(s)].to_string());
            }
            // In a lambda, the required parameters come before the optional ones.
            if open == "|" && !self.epp_signature {
                if default.is_some() {
                    optional = true;
                } else if optional && !rest && self.out.error.is_none() {
                    self.out.error = Some((
                        v.start,
                        v.end,
                        tr!("required parameter after an optional parameter", "paramètre obligatoire après un paramètre optionnel").into(),
                    ));
                }
            }
            if rest && !self.at(close) && !(self.at(",") && self.nth(1).is(self.src, close)) && self.out.error.is_none() {
                self.out.error = Some((
                    v.start,
                    v.end,
                    tr!("the variadic \"*\" parameter must be the last one", "le paramètre variadique « * » doit être le dernier").into(),
                ));
            }
            out.push(Param { name: name.clone(), ty, default, doc: String::new(), rest });
            nodes.push(NParam { name, s: v.start, ty: nty, default: nd, rest });
            if !self.eat(",") {
                break;
            }
        }
        self.expect(close);
        (out, nodes)
    }

    fn declare(&mut self, name: &str, t: Token, param: bool) {
        let scope = *self.scopes.last().unwrap();
        self.out.vars.push(VarDecl { name: name.to_string(), offset: t.start, scope, param });
        if param {
            self.assigned.last_mut().unwrap().push(name.to_string());
        }
    }

    fn type_alias(&mut self) -> Node {
        let kw = self.bump();
        let name_tok = self.bump();
        let doc = self.doc_above(kw.start);
        self.expect("=");
        let s = self.peek().start;
        let mut value = self.expression();
        if self.at("{") {
            value = self.expression();
        }
        let text = self.src[s..self.prev_end().max(s)].to_string();
        let name = self.text(name_tok).to_string();
        self.out.defs.push(Def {
            kind: DefKind::TypeAlias,
            name: name.clone(),
            name_start: name_tok.start,
            start: kw.start,
            end: self.prev_end(),
            params: Vec::new(),
            doc: format!("{doc}\n{text}").trim().to_string(),
            inherits: Some(text),
        });
        self.node(kw.start, K::TypeAlias(name, name_tok.start, Box::new(value)))
    }

    fn node_def(&mut self) -> Node {
        let kw = self.bump();
        let name = self.peek();
        let mut names = Vec::new();
        while !self.at("{") && self.peek().kind != Kind::Eof {
            let t = self.bump();
            let k = match t.kind {
                Kind::SStr | Kind::DStr => K::Str { text: Some(self.src[t.start + 1..(t.end - 1).max(t.start + 1)].into()), parts: vec![], quote: b'\'' },
                Kind::Name if self.text(t) != "inherits" => K::Name(self.text(t).into()),
                _ => continue,
            };
            names.push(self.node(t.start, k));
        }
        self.out.defs.push(Def {
            kind: DefKind::Node,
            name: self.src[name.start..self.prev_end().max(name.start)].to_string(),
            name_start: name.start,
            start: kw.start,
            end: self.src.len(),
            params: Vec::new(),
            doc: String::new(),
            inherits: None,
        });
        let idx = self.out.defs.len() - 1;
        self.scopes.push((kw.start, usize::MAX));
        self.assigned.push(Vec::new());
        let first_var = self.out.vars.len();
        let body = self.block();
        let end = self.prev_end();
        self.out.defs[idx].end = end;
        self.close_scope(kw.start, end, first_var);
        self.node(kw.start, K::NodeDef(names, body))
    }

    fn block(&mut self) -> Vec<Node> {
        let mut out = Vec::new();
        if !self.expect("{") {
            return out;
        }
        self.depth += 1;
        while !self.at("}") && self.peek().kind != Kind::Eof {
            let before = self.i;
            if self.depth < MAX_DEPTH {
                out.extend(self.statement());
            }
            if self.i == before {
                self.fail(tr!("unexpected element in the block", "élément inattendu dans le bloc"));
                self.i += 1;
            }
        }
        self.depth -= 1;
        self.expect("}");
        out
    }

    fn attr_start(&self) -> bool {
        let t = self.peek();
        let n = self.nth(1);
        let arrow = n.is(self.src, "=>") || n.is(self.src, "+>");
        arrow && (matches!(t.kind, Kind::Name) || t.is(self.src, "*"))
    }

    fn resource(&mut self, ty_node: Node, ty: String, ty_tok: Token, kind: ResKind, virt: u8) -> Node {
        self.expect("{");
        let ty = ty.trim_start_matches("::").to_string();
        let mut bodies = Vec::new();
        let mut nbodies = Vec::new();
        loop {
            if self.at("}") || self.peek().kind == Kind::Eof {
                break;
            }
            let mut body = Body { title: None, attrs: Vec::new(), splat: false, trailing_comma: false };
            let mut nbody = NBody { title: None, attrs: Vec::new() };
            if !bodies.is_empty() && self.attr_start() {
                self.fail(tr!("resource title expected after \";\"", "titre de ressource attendu après « ; »"));
            }
            if !self.attr_start() {
                let e = self.expression();
                body.title = Some((e.s, e.e));
                if !self.expect(":") {
                    break;
                }
                if ty == "class" {
                    self.class_arg(&e);
                }
                nbody.title = Some(e);
            }
            if body.title.is_some() {
                self.eat(",");
            }
            while self.peek().kind == Kind::Name || self.at("*") {
                let name = self.bump();
                let arrow = self.peek();
                if !(self.eat("=>") || self.eat("+>")) {
                    self.fail(tr!("\"=>\" expected", "« => » attendu"));
                    break;
                }
                let s = self.peek().start;
                let value = self.expression();
                nbody.attrs.push(NAttr { name: self.text(name).to_string(), s: name.start, e: name.end, value });
                body.splat |= self.text(name) == "*";
                body.attrs.push(Attr {
                    name: self.text(name).to_string(),
                    start: name.start,
                    end: name.end,
                    arrow: arrow.start,
                    value: (s, self.prev_end().max(s)),
                });
                body.trailing_comma = self.eat(",");
                if !body.trailing_comma {
                    break;
                }
            }
            bodies.push(body);
            nbodies.push(nbody);
            if !self.eat(";") {
                break;
            }
        }
        self.expect("}");
        self.out.resources.push(Resource { ty, ty_start: ty_tok.start, ty_end: ty_tok.end, kind, bodies });
        let s = ty_tok.start;
        self.node(s, K::Resource { ty: Box::new(ty_node), kind, virt, bodies: nbodies })
    }

    fn expression(&mut self) -> Node {
        let at = self.peek().start;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.fail(tr!("expression nested too deep", "expression trop imbriquée"));
            self.depth -= 1;
            self.bump();
            return self.node(at, K::Error);
        }
        let lhs = self.binary(0);
        let r = if self.at("=") || self.at("+=") || self.at("-=") {
            let op = self.bump();
            if self.text(op) != "=" && self.out.error.is_none() {
                self.out.error = Some((
                    op.start,
                    op.end,
                    tr!("the += and -= operators no longer exist in Puppet", "les opérateurs += et -= n'existent plus dans Puppet").into(),
                ));
            }
            match &lhs.k {
                K::Var(name) => {
                    let bad = if name.contains("::") {
                        Some(tr!("cannot assign a variable of another namespace", "impossible d'affecter une variable d'un autre espace de noms"))
                    } else if name.bytes().all(|c| c.is_ascii_digit()) {
                        Some(tr!("numeric variables are read-only", "les variables numériques sont en lecture seule"))
                    } else if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                        Some(tr!("a variable name starts with a lowercase letter", "un nom de variable commence par une minuscule"))
                    } else {
                        None
                    };
                    if let (Some(m), None) = (bad, &self.out.error) {
                        self.out.error = Some((lhs.s, lhs.e, m.into()));
                    }
                    let v = Token { kind: Kind::Var, start: lhs.s, end: lhs.e, space: false, bol: false, unterminated: false };
                    let name = name.clone();
                    if self.assigned.last().unwrap().contains(&name) || matches!(name.as_str(), "title" | "name") {
                        self.out.reassigned.push(Ref { name: name.clone(), start: v.start, end: v.end });
                    }
                    self.declare(&name, v, false);
                    // An assignment in an if/case is not a certain reassignment.
                    if self.depth <= 2 {
                        self.assigned.last_mut().unwrap().push(name);
                    }
                }
                K::Array(_) => {}
                _ => {
                    if self.out.error.is_none() {
                        self.out.error = Some((
                            op.start,
                            op.end,
                            tr!("assignment not possible here (\"==\" to compare?)", "affectation impossible ici (« == » pour comparer ?)").into(),
                        ));
                    }
                }
            }
            let rhs = self.expression();
            self.node(at, K::Assign(Box::new(lhs), Box::new(rhs)))
        } else {
            lhs
        };
        self.depth -= 1;
        r
    }

    fn condition(&mut self) -> Node {
        let first = self.i;
        let e = self.expression();
        let has_assign = self.toks[first..self.i].iter().find(|t| t.is(self.src, "=")).copied();
        if let (Some(op), None) = (has_assign, &self.out.error) {
            self.out.error = Some((op.start, op.end, tr!("\"=\" in a condition (use \"==\")", "« = » dans une condition (utiliser « == »)").into()));
        }
        e
    }

    fn precedence(&self) -> Option<u8> {
        let t = self.peek();
        if !matches!(t.kind, Kind::Op | Kind::Name) {
            return None;
        }
        Some(match self.text(t) {
            "or" => 1,
            "and" => 2,
            "==" | "!=" => 3,
            "<" | ">" | "<=" | ">=" => 4,
            "<<" | ">>" => 5,
            "+" | "-" => 6,
            "*" | "/" | "%" => 7,
            "=~" | "!~" => 8,
            "in" => 9,
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8) -> Node {
        let mut lhs = self.unary();
        let mut links = 0;
        while let Some(p) = self.precedence() {
            if p <= min {
                break;
            }
            let op = self.bump();
            let rhs = self.binary(p);
            let s = lhs.s;
            links += 1;
            // A huge chain of operators would overflow the recursive walks.
            if links > MAX_DEPTH {
                lhs = self.node(s, K::Error);
                continue;
            }
            lhs = self.node(s, K::Binary(self.text(op).into(), Box::new(lhs), Box::new(rhs)));
        }
        lhs
    }

    fn unary(&mut self) -> Node {
        if self.at("!") || self.at("-") || self.at("*") {
            let op = self.bump();
            self.depth += 1;
            let e = if self.depth > MAX_DEPTH { self.node(op.start, K::Error) } else { self.unary() };
            self.depth -= 1;
            return self.node(op.start, K::Unary(self.text(op).into(), Box::new(e)));
        }
        self.postfix()
    }

    fn list(&mut self, close: &str) -> Vec<Node> {
        let mut out = Vec::new();
        while !self.at(close) && self.peek().kind != Kind::Eof {
            let before = self.i;
            let item = self.expression();
            if self.eat("=>") {
                let v = self.expression();
                let s = item.s;
                let h = self.node(s, K::Hash(vec![(item, v)]));
                out.push(h);
            } else {
                out.push(item);
            }
            if self.i == before || !self.eat(",") {
                break;
            }
        }
        self.expect(close);
        out
    }

    fn lambda(&mut self) -> Box<Node> {
        let start = self.peek().start;
        self.scopes.push((start, usize::MAX));
        self.assigned.push(Vec::new());
        let first_var = self.out.vars.len();
        let (_, params) = self.params("|", "|");
        if self.eat(">>") {
            self.expression();
        }
        let body = self.block();
        let end = self.prev_end();
        self.close_scope(start, end, first_var);
        Box::new(self.node(start, K::Lambda { params, body }))
    }

    fn pairs(&mut self) -> Pairs {
        let mut out = Vec::new();
        while !self.at("}") && self.peek().kind != Kind::Eof {
            let before = self.i;
            let k = self.expression();
            self.expect("=>");
            let v = self.expression();
            out.push((k, v));
            if !self.eat(",") || self.i == before {
                break;
            }
        }
        self.expect("}");
        out
    }

    fn postfix(&mut self) -> Node {
        let first = self.i;
        let mut n = self.primary();
        if self.i == first {
            return n;
        }
        let mut links = 0;
        loop {
            links += 1;
            if links > MAX_DEPTH {
                break;
            }
            let t = self.peek();
            let s = n.s;
            let typeish = match &n.k {
                K::Type(_) => true,
                K::Access(b, _) => matches!(b.k, K::Type(_)),
                _ => false,
            };
            if t.is(self.src, "[") && !t.space {
                let is_class = matches!(&n.k, K::Type(x) if x == "Class");
                self.i += 1;
                let items = self.list("]");
                if is_class {
                    for i in &items {
                        self.class_arg(i);
                    }
                }
                n = self.node(s, K::Access(Box::new(n), items));
            } else if t.is(self.src, "(") && (matches!(n.k, K::Name(_)) || typeish) {
                self.i += 1;
                let args = self.list(")");
                if matches!(&n.k, K::Name(x) if matches!(x.as_str(), "include" | "require" | "contain")) {
                    for a in &args {
                        self.class_arg(a);
                    }
                }
                let lambda = self.at("|").then(|| self.lambda());
                n = self.node(s, K::Call { name: Box::new(n), args, lambda });
            } else if t.is(self.src, ".") {
                self.i += 1;
                if self.peek().kind != Kind::Name {
                    self.fail(tr!("function name expected after \".\"", "nom de fonction attendu après « . »"));
                    break;
                }
                let name = self.bump();
                let mut args = Vec::new();
                if self.at("(") {
                    self.i += 1;
                    args = self.list(")");
                }
                let lambda = self.at("|").then(|| self.lambda());
                n = self.node(s, K::Method { recv: Box::new(n), name: self.text(name).into(), args, lambda });
            } else if t.is(self.src, "|") && matches!(&n.k, K::Name(x) if !matches!(x.as_str(), "undef" | "true" | "false" | "default")) {
                let lambda = Some(self.lambda());
                n = self.node(s, K::Call { name: Box::new(n), args: Vec::new(), lambda });
            } else if t.is(self.src, "?") {
                self.i += 1;
                let mut cases = Vec::new();
                if !self.at("{") {
                    let k = self.expression();
                    self.expect("=>");
                    cases.push((k, self.expression()));
                } else if self.expect("{") {
                    cases = self.pairs();
                }
                if cases.iter().filter(|c| matches!(&c.0.k, K::Name(x) if x == "default")).count() > 1 && self.out.error.is_none() {
                    self.out.error =
                        Some((t.start, t.end, tr!("two \"default\" branches in the selector", "deux branches « default » dans le sélecteur").into()));
                }
                n = self.node(s, K::Selector(Box::new(n), cases));
            } else if (t.is(self.src, "<|") || t.is(self.src, "<<|")) && matches!(n.k, K::Type(_)) {
                let close = if t.is(self.src, "<|") { "|>" } else { "|>>" };
                self.i += 1;
                let query = (!self.at(close)).then(|| Box::new(self.expression()));
                self.expect(close);
                let mut attrs = Vec::new();
                if self.eat("{") {
                    while self.peek().kind == Kind::Name {
                        let a = self.bump();
                        if !(self.eat("=>") || self.eat("+>")) {
                            self.fail(tr!("\"=>\" expected", "« => » attendu"));
                        }
                        let value = self.expression();
                        attrs.push(NAttr { name: self.text(a).into(), s: a.start, e: a.end, value });
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect("}");
                }
                n = self.node(s, K::Collector(Box::new(n), query, attrs));
            } else {
                break;
            }
        }
        n
    }

    fn primary(&mut self) -> Node {
        let t = self.peek();
        let s = t.start;
        let k = match t.kind {
            Kind::Var => {
                self.i += 1;
                if self.text(t) == "$" || self.text(t) == "$::" {
                    self.i -= 1;
                    self.fail(tr!("variable name expected after \"$\"", "nom de variable attendu après « $ »"));
                    self.i += 1;
                }
                K::Var(self.text(t)[1..].to_string())
            }
            Kind::SStr | Kind::DStr => {
                let q = self.src.as_bytes()[t.start];
                let body = if t.unterminated { "" } else { &self.src[t.start + 1..t.end - 1] };
                let parts = if q == b'"' && !t.unterminated { self.interpolations(t.start + 1, t.end - 1) } else { Vec::new() };
                self.i += 1;
                let text = parts.is_empty().then(|| unescape(body, q));
                K::Str { text, parts, quote: q }
            }
            Kind::Heredoc => {
                self.i += 1;
                self.heredoc(t)
            }
            Kind::Num => {
                self.i += 1;
                K::Num(self.text(t).into())
            }
            Kind::Regex => {
                self.i += 1;
                K::Regex
            }
            Kind::TypeName => {
                self.i += 1;
                K::Type(self.text(t).into())
            }
            Kind::Name => match self.text(t) {
                "if" | "unless" => {
                    let unless = self.text(t) == "unless";
                    self.i += 1;
                    let mut branches = Vec::new();
                    let c = self.condition();
                    branches.push((c, self.block()));
                    while self.at("elsif") {
                        if unless {
                            self.fail(tr!("\"unless\" does not accept \"elsif\"", "« unless » n'accepte pas « elsif »"));
                        }
                        self.i += 1;
                        let c = self.condition();
                        branches.push((c, self.block()));
                    }
                    let other = self.eat("else").then(|| self.block());
                    K::If { unless, branches, other }
                }
                "case" => return self.case(),
                "elsif" | "else" | "and" | "or" | "in" | "inherits" => {
                    self.fail(tr!("unexpected keyword", "mot-clé inattendu"));
                    K::Error
                }
                _ => {
                    self.i += 1;
                    K::Name(self.text(t).into())
                }
            },
            Kind::Op => match self.text(t) {
                "[" => {
                    self.i += 1;
                    K::Array(self.list("]"))
                }
                "{" => {
                    self.i += 1;
                    let pairs = self.pairs();
                    let mut seen = std::collections::HashSet::new();
                    for (k, _) in &pairs {
                        if let K::Str { text: Some(x), .. } | K::Name(x) | K::Num(x) = &k.k {
                            if !seen.insert(x.clone()) && self.out.error.is_none() {
                                self.out.error = Some((k.s, k.e, trf!("key \"{x}\" declared twice", "clé « {x} » déclarée deux fois")));
                            }
                        }
                    }
                    K::Hash(pairs)
                }
                "(" => {
                    self.i += 1;
                    let inner = self.expression();
                    self.expect(")");
                    return inner;
                }
                _ => {
                    self.fail("expression attendue");
                    K::Error
                }
            },
            Kind::Comment | Kind::Eof => {
                self.fail("expression attendue");
                K::Error
            }
        };
        self.node(s, k)
    }

    /// Content of a heredoc; analyses its interpolations and its JSON if any.
    fn heredoc(&mut self, t: Token) -> K {
        let spec = &self.src[t.start + 2..t.end];
        let spec = spec.trim_end_matches(')');
        let quoted = spec.trim_start().starts_with('"');
        let tag = spec.split(['/', ':']).next().unwrap_or("").trim().trim_matches('"').trim();
        // The bodies follow each other, in opening order, after the current line. The
        // end of the previous one is remembered: computing it again would be quadratic.
        let first = self.src[t.end..].find('\n').map_or(self.src.len(), |p| t.end + p + 1);
        let (mut pos, done) = match self.heredoc_end {
            Some((line, at, end)) if line == first && at < t.start => (end, at + 1),
            _ => (first, self.src[..t.start].rfind('\n').map_or(0, |p| p + 1)),
        };
        let skipped = self.all.partition_point(|o| o.start < done);
        let earlier: Vec<Token> = self.all[skipped..].iter().take_while(|o| o.start < t.start).copied().filter(|o| o.kind == Kind::Heredoc).collect();
        for o in earlier {
            let ot = self.src[o.start + 2..o.end].split(['/', ':', ')']).next().unwrap_or("").trim().trim_matches('"').trim();
            while pos < self.src.len() {
                let end = self.src[pos..].find('\n').map_or(self.src.len(), |p| pos + p + 1);
                let done = closes(&self.src[pos..end], ot);
                pos = end;
                if done {
                    break;
                }
            }
        }
        let from = pos;
        let mut to = pos;
        let mut trim = false;
        while to < self.src.len() {
            let end = self.src[to..].find('\n').map_or(self.src.len(), |p| to + p + 1);
            let line = &self.src[to..end];
            if closes(line, tag) {
                let l = line.trim_start().trim_start_matches('|').trim_start();
                trim = l.starts_with('-');
                break;
            }
            to = end;
        }
        let after = self.src[to..].find('\n').map_or(self.src.len(), |p| to + p + 1);
        self.heredoc_end = Some((first, t.start, after));
        let mut body = self.src[from..to].to_string();
        if trim && body.ends_with('\n') {
            body.pop();
        }
        let parts = if quoted { self.interpolations(from, to) } else { Vec::new() };
        let flags = spec.split_once('/').map_or("", |x| x.1);
        if spec.split('/').next().unwrap_or("").contains(":json") && parts.is_empty() && self.out.error.is_none() {
            let mut text = body.lines().map(str::trim).collect::<Vec<_>>().join("\n");
            if flags.contains('L') {
                text = text.replace("\\\n", "");
            }
            if flags.contains('t') {
                text = text.replace("\\t", "\t");
            }
            if serde_json::from_str::<serde_json::Value>(&text).is_err() {
                self.out.error =
                    Some((t.start, t.end, tr!("the \":json\" heredoc does not hold valid JSON", "le heredoc « :json » ne contient pas du JSON valide").into()));
            }
        }
        K::Str { text: parts.is_empty().then_some(body), parts, quote: b'@' }
    }

    /// Analyses the interpolated code (`$x`, `${ ... }`) of a string or heredoc.
    fn interpolations(&mut self, from: usize, to: usize) -> Vec<Node> {
        let mut out = Vec::new();
        if self.depth > MAX_DEPTH / 2 {
            return out;
        }
        let b = self.src.as_bytes();
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let mut i = from;
        while i + 1 < to {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] != b'$' {
                i += 1;
                continue;
            }
            if b[i + 1] != b'{' {
                let mut j = i + 1;
                loop {
                    if j < to && word(b[j]) {
                        j += 1;
                    } else if j + 2 < to && &b[j..j + 2] == b"::" && word(b[j + 2]) {
                        j += 2;
                    } else {
                        break;
                    }
                }
                if j > i + 1 {
                    out.push(Node { s: i, e: j, k: K::Var(self.src[i + 1..j].to_string()) });
                }
                i = j.max(i + 1);
                continue;
            }
            let start = i + 2;
            let inner = lex(&self.src[start..to]);
            let mut level = 1;
            let close = inner.iter().find(|k| {
                if k.is(&self.src[start..to], "{") {
                    level += 1;
                } else if k.is(&self.src[start..to], "}") {
                    level -= 1;
                }
                level == 0
            });
            let Some(c) = close else {
                if self.out.error.is_none() {
                    self.out.error = Some((i, i + 2, tr!("unclosed \"${\" interpolation", "interpolation « ${ » non refermée").into()));
                }
                return out;
            };
            let j = start + c.start;
            let code = &self.src[start..j];
            if !code.is_empty() && code.bytes().all(|c| word(c) || c == b':') {
                out.push(Node { s: start, e: j, k: K::Var(code.to_string()) });
            } else {
                let mut sub = parse_nested(code, self.depth);
                if let Some((a, z, m)) = sub.error.take() {
                    if self.out.error.is_none() {
                        self.out.error = Some((start + a, (start + z).min(j), trf!("in \"${{...}}\": {m}", "dans « ${{...}} » : {m}")));
                    }
                }
                for mut n in sub.ast {
                    shift(&mut n, start);
                    // "${x[0]}" and "${x.upcase}" mean the variable x.
                    name_to_var(&mut n);
                    out.push(n);
                }
            }
            i = j + 1;
        }
        out
    }

    fn case(&mut self) -> Node {
        let kw = self.bump();
        let test = self.expression();
        let mut items = Vec::new();
        if !self.expect("{") {
            return self.node(kw.start, K::Error);
        }
        let mut defaults = 0;
        while !self.at("}") && self.peek().kind != Kind::Eof {
            let before = self.i;
            let mut values = Vec::new();
            loop {
                if self.at("default") {
                    defaults += 1;
                    if defaults == 2 {
                        self.fail(tr!("two \"default\" branches in the \"case\"", "deux branches « default » dans le « case »"));
                    }
                }
                values.push(self.expression());
                if !self.eat(",") || self.at(":") {
                    break;
                }
            }
            self.expect(":");
            items.push((values, self.block()));
            if self.i == before {
                break;
            }
        }
        self.expect("}");
        if defaults == 0 {
            self.out.case_without_default.push(kw.start);
        }
        self.node(kw.start, K::Case(Box::new(test), items))
    }
}

/// True when the line is the end marker of a heredoc.
fn closes(line: &str, tag: &str) -> bool {
    let l = line.trim();
    let l = l.strip_prefix('|').unwrap_or(l).trim_start();
    l.strip_prefix('-').unwrap_or(l).trim() == tag
}

fn unescape(body: &str, quote: u8) -> String {
    let mut out = String::with_capacity(body.len());
    let mut it = body.chars().peekable();
    while let Some(c) = it.next() {
        match (c, it.peek().copied()) {
            ('\\', Some(n)) if quote == b'\'' && (n == '\'' || n == '\\') => out.push(it.next().unwrap()),
            ('\\', Some(n)) if quote == b'"' => {
                it.next();
                out.push(match n {
                    'n' => '\n',
                    't' => '\t',
                    's' => ' ',
                    o => o,
                });
            }
            _ => out.push(c),
        }
    }
    out
}

/// Walks the direct children of a node.
pub fn children<'a>(n: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    let params = |ps: &'a [NParam], f: &mut dyn FnMut(&'a Node)| {
        for p in ps {
            p.ty.iter().for_each(|x| f(x));
            p.default.iter().for_each(|x| f(x));
        }
    };
    match &n.k {
        K::Str { parts, .. } | K::Array(parts) => parts.iter().for_each(f),
        K::Hash(p) => p.iter().for_each(|(a, b)| {
            f(a);
            f(b)
        }),
        K::Access(b, items) => {
            f(b);
            items.iter().for_each(f)
        }
        K::Binary(_, a, b) | K::Assign(a, b) | K::Relation(a, _, _, b) => {
            f(a);
            f(b)
        }
        K::Unary(_, a) | K::TypeAlias(_, _, a) => f(a),
        K::Call { name, args, lambda } => {
            f(name);
            args.iter().for_each(&mut *f);
            lambda.iter().for_each(|l| f(l))
        }
        K::Method { recv, args, lambda, .. } => {
            f(recv);
            args.iter().for_each(&mut *f);
            lambda.iter().for_each(|l| f(l))
        }
        K::Lambda { params: ps, body } => {
            params(ps, f);
            body.iter().for_each(f)
        }
        K::Selector(t, cases) => {
            f(t);
            cases.iter().for_each(|(a, b)| {
                f(a);
                f(b)
            })
        }
        K::If { branches, other, .. } => {
            for (c, b) in branches {
                f(c);
                b.iter().for_each(&mut *f);
            }
            other.iter().flatten().for_each(f)
        }
        K::Case(t, items) => {
            f(t);
            for (v, b) in items {
                v.iter().for_each(&mut *f);
                b.iter().for_each(&mut *f);
            }
        }
        K::Resource { ty, bodies, .. } => {
            f(ty);
            for b in bodies {
                b.title.iter().for_each(&mut *f);
                b.attrs.iter().for_each(|a| f(&a.value));
            }
        }
        K::Collector(t, q, attrs) => {
            f(t);
            q.iter().for_each(|x| f(x));
            attrs.iter().for_each(|a| f(&a.value))
        }
        K::Def { params: ps, returns, body, .. } => {
            params(ps, f);
            returns.iter().for_each(|x| f(x));
            body.iter().for_each(f)
        }
        K::NodeDef(names, body) => {
            names.iter().for_each(&mut *f);
            body.iter().for_each(f)
        }
        K::Var(_) | K::Num(_) | K::Regex | K::Name(_) | K::Type(_) | K::Error => {}
    }
}

/// Shifts the positions of a subtree analysed apart.
fn shift(n: &mut Node, by: usize) {
    n.s += by;
    n.e += by;
    let all = |v: &mut Vec<Node>| v.iter_mut().for_each(|x| shift(x, by));
    match &mut n.k {
        K::Str { parts, .. } | K::Array(parts) => all(parts),
        K::Hash(p) => p.iter_mut().for_each(|(a, b)| {
            shift(a, by);
            shift(b, by)
        }),
        K::Access(b, items) => {
            shift(b, by);
            all(items)
        }
        K::Binary(_, a, b) | K::Assign(a, b) | K::Relation(a, _, _, b) => {
            shift(a, by);
            shift(b, by)
        }
        K::Unary(_, a) => shift(a, by),
        K::Call { name, args, lambda } => {
            shift(name, by);
            all(args);
            lambda.iter_mut().for_each(|l| shift(l, by))
        }
        K::Method { recv, args, lambda, .. } => {
            shift(recv, by);
            all(args);
            lambda.iter_mut().for_each(|l| shift(l, by))
        }
        K::Lambda { params, body } => {
            params.iter_mut().for_each(|p| p.s += by);
            all(body)
        }
        K::Selector(t, cases) => {
            shift(t, by);
            cases.iter_mut().for_each(|(a, b)| {
                shift(a, by);
                shift(b, by)
            })
        }
        _ => {}
    }
}

fn name_to_var(n: &mut Node) {
    match &mut n.k {
        K::Name(x) if !matches!(x.as_str(), "true" | "false" | "undef" | "default") => n.k = K::Var(x.clone()),
        K::Access(b, _) => name_to_var(b),
        K::Method { recv, .. } => name_to_var(recv),
        _ => {}
    }
}

/// Text of `@param name` in a puppet-strings comment.
pub fn param_doc(doc: &str, name: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for l in doc.lines() {
        if let Some(rest) = l.trim_start().strip_prefix("@param") {
            let mut rest = rest.trim_start();
            if rest.starts_with('[') {
                rest = rest.split_once(']').map_or("", |x| x.1).trim_start();
            }
            let (n, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            inside = n == name;
            if inside {
                out.push_str(tail.trim());
            }
        } else if inside {
            if l.starts_with(' ') && !l.trim().is_empty() {
                out.push(' ');
                out.push_str(l.trim());
            } else {
                inside = false;
            }
        }
    }
    out.trim().to_string()
}
