//! `tests/wall-clock-assertions-taint.ts`: the clock-taint analysis behind
//! docs/contracts/wall-clock-assertions.md, rule no-new-wall-clock-bound, over Rust sources.
//!
//! A value is clock-tainted when it comes from a real clock read: `Instant::now()`,
//! `SystemTime::now()` (also `Utc`, `Local`, `OffsetDateTime`), `.elapsed()`, and a call of
//! `date_now`, `now_ms`, `now_ns`, `now_iso`, `now_secs`, `performance_now`, `hrtime` or
//! `uptime` by name or path. A method of another object (`clock.now()`) is an injected clock.
//! The taint follows what the file itself spells: names (also assigned again, destructured,
//! bound by `for`, `if let` or `match`), any expression built from a tainted part, the arguments
//! and the receiver of a call, the parameter of a closure handed to a tainted object, what a
//! function the file declares returns, the fields of a struct literal, what is written into a
//! field later, and what is pushed, inserted or extended onto a name.
//!
//! An ordering assertion is an `assert!` or `debug_assert!` whose condition compares with `<`,
//! `<=`, `>` or `>=`, or asks a range whether it `contains` a value, alone or joined by `&&`,
//! `||` and `!`. It counts when either side is tainted. The one way out is a line comment
//! `// wall-clock-frozen: <why>` on the line right above it.
//!
//! When in doubt it counts: this is a ratchet.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Span, TokenStream, TokenTree};
use sb_js::jsre;
use sb_js::path;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// A clock-tainted ordering assertion: where it is, how it reads, and which side holds the taint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub file: String,
    pub line: usize,
    pub text: String,
    pub form: Form,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Target,
    Bound,
    Both,
}

impl std::fmt::Display for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Form::Target => "target",
            Form::Bound => "bound",
            Form::Both => "both",
        })
    }
}

/// A `// wall-clock-frozen: <why>` mark, where it is and the reason it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub file: String,
    pub line: usize,
    pub reason: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Measure {
    pub bounds: Vec<Bound>,
    pub marked: Vec<(Bound, String)>,
    pub stray: Vec<Mark>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Read(String),
    #[error("{0}")]
    Parse(String),
}

const SPELLS_CLOCK: &str = r"now|elapsed|uptime|hrtime";
const SPELLS_ORDERING: &str = r"\b(?:debug_)?assert\b";
const MARK: &str = r"^\s*\/\/\s*wall-clock-frozen:(.*)$";
const MIN_REASON: usize = 8;

const CLOCK_TYPES: [&str; 5] = ["Instant", "SystemTime", "Utc", "Local", "OffsetDateTime"];
const CLOCK_FUNCTIONS: [&str; 8] = [
    "date_now",
    "now_ms",
    "now_ns",
    "now_iso",
    "now_secs",
    "performance_now",
    "hrtime",
    "uptime",
];
/// Methods that put their arguments into the object they are called on.
const FILLS: [&str; 10] = [
    "push",
    "push_back",
    "push_front",
    "push_str",
    "insert",
    "extend",
    "append",
    "set",
    "add",
    "splice",
];

type Id = usize;

enum Node {
    Clock,
    Any(Vec<Id>),
    Var(usize),
    Member(Id, String),
    Struct(Vec<(String, Id)>, Option<Id>),
    /// A call of a plain name: its arguments, and what functions of that name return.
    Call(String, Vec<Id>),
    /// `.await`, `?`, `&`, parentheses: the same value.
    Same(Id),
}

#[derive(Default)]
struct Symbol {
    /// What it is declared from.
    init: Vec<Id>,
    /// `let R { key, .. } = init`.
    field_of: Option<(Id, String)>,
    /// The value of `let x = <init>`, for aliases and `property_of`.
    declared: Option<Id>,
    writes: Vec<Id>,
    keyed: BTreeMap<String, Vec<Id>>,
}

/// An `assert!` found: its sides, where it is and whether it is test code.
struct Assertion {
    left: Vec<Id>,
    right: Vec<Id>,
    line: usize,
    range: std::ops::Range<usize>,
}

#[derive(Default)]
struct Program {
    nodes: Vec<Node>,
    symbols: Vec<Symbol>,
    returns: BTreeMap<String, Vec<Id>>,
    assertions: Vec<Assertion>,
}

impl Program {
    fn node(&mut self, node: Node) -> Id {
        self.nodes.push(node);
        self.nodes.len() - 1
    }
}

/// The walk that resolves names in their scopes and records what flows where.
struct Binder {
    program: Program,
    scopes: Vec<BTreeMap<String, usize>>,
    /// The functions being walked, for `return`.
    functions: Vec<Vec<Id>>,
    in_test: bool,
}

fn ident_of(path: &syn::Path) -> Option<String> {
    (path.segments.len() == 1 && path.leading_colon.is_none())
        .then(|| path.segments.first().map(|s| s.ident.to_string()))
        .flatten()
}

fn is_test_attribute(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let last = a.path().segments.last().map(|s| s.ident.to_string());
        if last.as_deref() == Some("test") {
            return true;
        }
        last.as_deref() == Some("cfg")
            && matches!(&a.meta, syn::Meta::List(l) if {
                let text = l.tokens.to_string();
                text == "test" || text.starts_with("all (test")
            })
    })
}

fn member_name(member: &syn::Member) -> String {
    match member {
        syn::Member::Named(i) => i.to_string(),
        syn::Member::Unnamed(i) => i.index.to_string(),
    }
}

impl Binder {
    fn resolve(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn declare(&mut self, name: &str) -> usize {
        self.program.symbols.push(Symbol::default());
        let id = self.program.symbols.len() - 1;
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_owned(), id);
        }
        id
    }

    /// Binds every name of `pattern` to the value `source`.
    fn bind(&mut self, pattern: &syn::Pat, source: Option<Id>, whole: bool) {
        match pattern {
            syn::Pat::Ident(p) => {
                let name = p.ident.to_string();
                // A capital is a constant or a variant in a pattern, not a binding.
                if name.starts_with(char::is_uppercase) {
                    return;
                }
                let id = self.declare(&name);
                if let (Some(source), Some(symbol)) = (source, self.program.symbols.get_mut(id)) {
                    symbol.init.push(source);
                    if whole {
                        symbol.declared = Some(source);
                    }
                }
                if let Some((_, sub)) = &p.subpat {
                    self.bind(sub, source, false);
                }
            }
            syn::Pat::Struct(p) => {
                for field in &p.fields {
                    let key = member_name(&field.member);
                    match (&*field.pat, source) {
                        (syn::Pat::Ident(i), Some(source)) if whole => {
                            let id = self.declare(&i.ident.to_string());
                            if let Some(symbol) = self.program.symbols.get_mut(id) {
                                symbol.field_of = Some((source, key));
                            }
                        }
                        (pat, _) => self.bind(pat, source, false),
                    }
                }
            }
            syn::Pat::Tuple(p) => p.elems.iter().for_each(|e| self.bind(e, source, false)),
            syn::Pat::TupleStruct(p) => p.elems.iter().for_each(|e| self.bind(e, source, false)),
            syn::Pat::Slice(p) => p.elems.iter().for_each(|e| self.bind(e, source, false)),
            syn::Pat::Or(p) => p.cases.iter().for_each(|e| self.bind(e, source, false)),
            syn::Pat::Paren(p) => self.bind(&p.pat, source, whole),
            syn::Pat::Reference(p) => self.bind(&p.pat, source, false),
            syn::Pat::Type(p) => self.bind(&p.pat, source, whole),
            _ => {}
        }
    }

    fn scoped<T>(&mut self, walk: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(BTreeMap::new());
        let out = walk(self);
        self.scopes.pop();
        out
    }

    /// The value of the block's tail, after every statement.
    fn block(&mut self, block: &syn::Block) -> Id {
        self.scoped(|b| {
            let mut tail = None;
            let mut all = Vec::new();
            for (i, statement) in block.stmts.iter().enumerate() {
                let last = i + 1 == block.stmts.len();
                match statement {
                    syn::Stmt::Local(local) => b.local(local),
                    syn::Stmt::Item(item) => b.item(item),
                    syn::Stmt::Expr(e, semi) => {
                        let value = b.expr(e);
                        all.push(value);
                        if last && semi.is_none() {
                            tail = Some(value);
                        }
                    }
                    syn::Stmt::Macro(m) => {
                        let value = b.macro_call(&m.mac);
                        all.push(value);
                        if last && m.semi_token.is_none() {
                            tail = Some(value);
                        }
                    }
                }
            }
            match tail {
                Some(tail) => tail,
                None => b.program.node(Node::Any(Vec::new())),
            }
        })
    }

    fn local(&mut self, local: &syn::Local) {
        let source = local.init.as_ref().map(|i| self.expr(&i.expr));
        if let Some((_, diverge)) = local.init.as_ref().and_then(|i| i.diverge.as_ref()) {
            self.expr(diverge);
        }
        self.bind(&local.pat, source, true);
    }

    fn function(&mut self, name: Option<&str>, signature: &syn::Signature, body: &syn::Block) {
        // A function item captures no local.
        let outer = self.scopes.split_off(1.min(self.scopes.len()));
        self.functions.push(Vec::new());
        let tail = self.scoped(|b| {
            for input in &signature.inputs {
                match input {
                    syn::FnArg::Typed(t) => b.bind(&t.pat, None, false),
                    syn::FnArg::Receiver(_) => {
                        b.declare("self");
                    }
                }
            }
            b.block(body)
        });
        let mut returned = self.functions.pop().unwrap_or_default();
        returned.push(tail);
        if let Some(name) = name {
            self.program
                .returns
                .entry(name.to_owned())
                .or_default()
                .extend(returned);
        }
        self.scopes.extend(outer);
    }

    fn item(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Fn(f) => {
                let was = self.in_test;
                self.in_test = was || is_test_attribute(&f.attrs);
                self.function(Some(&f.sig.ident.to_string()), &f.sig, &f.block);
                self.in_test = was;
            }
            syn::Item::Const(c) => {
                let value = self.expr(&c.expr);
                let id = self.declare(&c.ident.to_string());
                if let Some(symbol) = self.program.symbols.get_mut(id) {
                    symbol.init.push(value);
                }
            }
            syn::Item::Static(c) => {
                let value = self.expr(&c.expr);
                let id = self.declare(&c.ident.to_string());
                if let Some(symbol) = self.program.symbols.get_mut(id) {
                    symbol.init.push(value);
                }
            }
            syn::Item::Mod(m) => {
                let was = self.in_test;
                self.in_test = was || is_test_attribute(&m.attrs);
                if let Some((_, items)) = &m.content {
                    self.scoped(|b| items.iter().for_each(|i| b.item(i)));
                }
                self.in_test = was;
            }
            syn::Item::Impl(i) => {
                let was = self.in_test;
                self.in_test = was || is_test_attribute(&i.attrs);
                for member in &i.items {
                    if let syn::ImplItem::Fn(f) = member {
                        self.function(None, &f.sig, &f.block);
                    }
                }
                self.in_test = was;
            }
            syn::Item::Trait(t) => {
                for member in &t.items {
                    if let syn::TraitItem::Fn(f) = member
                        && let Some(body) = &f.default
                    {
                        self.function(None, &f.sig, body);
                    }
                }
            }
            syn::Item::Macro(m) if !m.mac.path.is_ident("macro_rules") => {
                self.macro_call(&m.mac);
            }
            _ => {}
        }
    }

    /// The name at the root of `x`, `x.p.q` or `x[k]`, and the first key after it.
    fn root_of(&self, e: &syn::Expr) -> Option<(usize, Option<String>)> {
        let mut e = e;
        let mut key = None;
        loop {
            match e {
                syn::Expr::Field(f) => {
                    key = Some(member_name(&f.member));
                    e = &f.base;
                }
                syn::Expr::Index(i) => {
                    key = Some(match &*i.index {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(s),
                            ..
                        }) => s.value(),
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Int(n),
                            ..
                        }) => n.base10_digits().to_owned(),
                        _ => String::new(),
                    });
                    e = &i.expr;
                }
                syn::Expr::Paren(p) => e = &p.expr,
                syn::Expr::Reference(r) => e = &r.expr,
                syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => e = &u.expr,
                syn::Expr::Path(p) => {
                    return self.resolve(&ident_of(&p.path)?).map(|s| (s, key));
                }
                _ => return None,
            }
        }
    }

    /// Records a write. Rebinding a bare name touches that name only; a mutation also reaches
    /// the object an alias was declared from.
    fn record(&mut self, symbol: usize, key: Option<String>, values: &[Id], mutation: bool) {
        let mut seen = BTreeSet::new();
        let (mut symbol, mut key) = (symbol, key);
        loop {
            if !seen.insert(symbol) {
                return;
            }
            let Some(entry) = self.program.symbols.get_mut(symbol) else {
                return;
            };
            match &key {
                None => entry.writes.extend_from_slice(values),
                Some(k) => entry
                    .keyed
                    .entry(k.clone())
                    .or_default()
                    .extend_from_slice(values),
            }
            if !mutation {
                return;
            }
            // `let t = stats.times; t.push(v)` writes into stats.times.
            let Some((origin, origin_key)) = entry.declared.and_then(|d| self.origin(d)) else {
                return;
            };
            if let Some(k) = origin_key.or(key) {
                if let Some(entry) = self.program.symbols.get_mut(origin) {
                    entry.keyed.entry(k).or_default().extend_from_slice(values);
                }
                return;
            }
            symbol = origin;
            key = None;
        }
    }

    /// The name and first key a value is read from, when it is a name or a field of one.
    fn origin(&self, mut id: Id) -> Option<(usize, Option<String>)> {
        let mut key = None;
        loop {
            match self.program.nodes.get(id)? {
                Node::Var(s) => return Some((*s, key)),
                Node::Member(base, k) => {
                    key = Some(k.clone());
                    id = *base;
                }
                Node::Same(inner) => id = *inner,
                _ => return None,
            }
        }
    }

    fn expr(&mut self, e: &syn::Expr) -> Id {
        use syn::Expr;
        let node = match e {
            Expr::Path(p) => match ident_of(&p.path).and_then(|n| self.resolve(&n)) {
                Some(symbol) => Node::Var(symbol),
                None => Node::Any(Vec::new()),
            },
            Expr::Paren(p) => Node::Same(self.expr(&p.expr)),
            Expr::Group(p) => Node::Same(self.expr(&p.expr)),
            Expr::Reference(p) => Node::Same(self.expr(&p.expr)),
            Expr::Try(p) => Node::Same(self.expr(&p.expr)),
            Expr::Await(p) => Node::Same(self.expr(&p.base)),
            Expr::Cast(p) => Node::Same(self.expr(&p.expr)),
            Expr::Unary(p) => Node::Same(self.expr(&p.expr)),
            Expr::Field(f) => {
                let base = self.expr(&f.base);
                Node::Member(base, member_name(&f.member))
            }
            Expr::Struct(s) => {
                let fields = s
                    .fields
                    .iter()
                    .map(|f| (member_name(&f.member), self.expr(&f.expr)))
                    .collect();
                let rest = s.rest.as_ref().map(|r| self.expr(r));
                Node::Struct(fields, rest)
            }
            Expr::Call(c) => {
                let args: Vec<Id> = self.arguments(None, &c.args);
                let path = match &*c.func {
                    Expr::Path(p) => Some(&p.path),
                    _ => None,
                };
                let name = path.and_then(ident_of);
                if path.is_some_and(|p| self.reads_clock(p)) {
                    Node::Clock
                } else if let Some(name) = name {
                    match self.resolve(&name) {
                        // A closure held in a name: what it returns is what it is declared from.
                        Some(symbol) => {
                            let held = self.program.node(Node::Var(symbol));
                            Node::Any([vec![held], args].concat())
                        }
                        None => Node::Call(name, args),
                    }
                } else {
                    let func = self.expr(&c.func);
                    Node::Any([vec![func], args].concat())
                }
            }
            Expr::MethodCall(m) => {
                let receiver = self.expr(&m.receiver);
                let args = self.arguments(Some(receiver), &m.args);
                let name = m.method.to_string();
                if FILLS.contains(&name.as_str())
                    && let Some((symbol, key)) = self.root_of(&m.receiver)
                {
                    self.record(symbol, key, &args, true);
                }
                if name == "elapsed" && args.is_empty() {
                    Node::Clock
                } else {
                    Node::Any([vec![receiver], args].concat())
                }
            }
            Expr::Assign(a) => {
                let value = self.expr(&a.right);
                let bare = matches!(&*a.left, Expr::Path(_));
                if let Some((symbol, key)) = self.root_of(&a.left) {
                    self.record(symbol, key, &[value], !bare);
                }
                Node::Any(vec![value])
            }
            Expr::Binary(b) => {
                let left = self.expr(&b.left);
                let right = self.expr(&b.right);
                use syn::BinOp;
                if matches!(
                    b.op,
                    BinOp::AddAssign(_)
                        | BinOp::SubAssign(_)
                        | BinOp::MulAssign(_)
                        | BinOp::DivAssign(_)
                ) && let Some((symbol, key)) = self.root_of(&b.left)
                {
                    let bare = matches!(&*b.left, Expr::Path(_));
                    self.record(symbol, key, &[right], !bare);
                }
                Node::Any(vec![left, right])
            }
            Expr::Closure(c) => return self.closure(c, None),
            Expr::Block(b) => return self.block(&b.block),
            Expr::Unsafe(b) => return self.block(&b.block),
            Expr::Async(b) => return self.block(&b.block),
            Expr::Const(b) => return self.block(&b.block),
            Expr::Loop(l) => return self.block(&l.body),
            Expr::While(w) => {
                let condition = self.scoped(|b| {
                    let condition = b.expr(&w.cond);
                    let body = b.block(&w.body);
                    Node::Any(vec![condition, body])
                });
                condition
            }
            Expr::If(i) => self.scoped(|b| {
                let condition = b.expr(&i.cond);
                let then = b.block(&i.then_branch);
                let other = i.else_branch.as_ref().map(|(_, e)| b.expr(e));
                Node::Any([vec![condition, then], other.into_iter().collect()].concat())
            }),
            Expr::Let(l) => {
                let source = self.expr(&l.expr);
                self.bind(&l.pat, Some(source), false);
                Node::Any(vec![source])
            }
            Expr::Match(m) => {
                let scrutinee = self.expr(&m.expr);
                let mut all = vec![scrutinee];
                for arm in &m.arms {
                    let value = self.scoped(|b| {
                        b.bind(&arm.pat, Some(scrutinee), false);
                        let guard = arm.guard.as_ref().map(|(_, g)| b.expr(g));
                        let body = b.expr(&arm.body);
                        b.program
                            .node(Node::Any(guard.into_iter().chain([body]).collect()))
                    });
                    all.push(value);
                }
                Node::Any(all)
            }
            Expr::ForLoop(f) => {
                let source = self.expr(&f.expr);
                self.scoped(|b| {
                    b.bind(&f.pat, Some(source), false);
                    b.block(&f.body);
                });
                Node::Any(Vec::new())
            }
            Expr::Return(r) => {
                let value = r.expr.as_ref().map(|e| self.expr(e));
                if let (Some(value), Some(function)) = (value, self.functions.last_mut()) {
                    function.push(value);
                }
                Node::Any(value.into_iter().collect())
            }
            Expr::Break(r) => {
                Node::Any(r.expr.as_ref().map(|e| self.expr(e)).into_iter().collect())
            }
            Expr::Tuple(t) => Node::Any(t.elems.iter().map(|e| self.expr(e)).collect()),
            Expr::Array(t) => Node::Any(t.elems.iter().map(|e| self.expr(e)).collect()),
            Expr::Repeat(r) => Node::Any(vec![self.expr(&r.expr), self.expr(&r.len)]),
            Expr::Range(r) => Node::Any(
                r.start
                    .iter()
                    .chain(r.end.iter())
                    .map(|e| self.expr(e))
                    .collect(),
            ),
            Expr::Index(i) => {
                let base = self.expr(&i.expr);
                let index = self.expr(&i.index);
                match &*i.index {
                    Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }) => Node::Member(base, s.value()),
                    _ => Node::Any(vec![base, index]),
                }
            }
            Expr::Macro(m) => return self.macro_call(&m.mac),
            _ => Node::Any(Vec::new()),
        };
        self.program.node(node)
    }

    /// A closure's parameters take the taint of the object whose method it is handed to, and of
    /// the other arguments.
    fn closure(&mut self, closure: &syn::ExprClosure, source: Option<Id>) -> Id {
        self.functions.push(Vec::new());
        let value = self.scoped(|b| {
            for input in &closure.inputs {
                b.bind(input, source, false);
            }
            b.expr(&closure.body)
        });
        let mut returned = self.functions.pop().unwrap_or_default();
        returned.push(value);
        self.program.node(Node::Any(returned))
    }

    fn arguments(
        &mut self,
        receiver: Option<Id>,
        args: &Punctuated<syn::Expr, syn::Token![,]>,
    ) -> Vec<Id> {
        let mut out: Vec<Id> = args
            .iter()
            .filter(|a| !matches!(a, syn::Expr::Closure(_)))
            .map(|a| self.expr(a))
            .collect();
        let others: Vec<Id> = receiver.into_iter().chain(out.iter().copied()).collect();
        let source = self.program.node(Node::Any(others));
        for a in args {
            if let syn::Expr::Closure(c) = a {
                out.push(self.closure(c, Some(source)));
            }
        }
        out
    }

    fn reads_clock(&self, path: &syn::Path) -> bool {
        let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let Some(last) = names.last() else {
            return false;
        };
        if last == "now" {
            return names
                .iter()
                .rev()
                .nth(1)
                .is_some_and(|t| CLOCK_TYPES.contains(&t.as_str()));
        }
        CLOCK_FUNCTIONS.contains(&last.as_str())
            && !(names.len() == 1 && self.resolve(last).is_some())
    }

    fn macro_call(&mut self, mac: &syn::Macro) -> Id {
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        if let Ok(args) =
            Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(mac.tokens.clone())
        {
            let mut values = Vec::new();
            if (name == "assert" || name == "debug_assert")
                && let Some(condition) = args.first()
            {
                let (mut left, mut right) = (Vec::new(), Vec::new());
                self.comparisons(condition, &mut left, &mut right);
                if self.in_test && (!left.is_empty() || !right.is_empty()) {
                    let span: Span = mac
                        .path
                        .segments
                        .first()
                        .map_or_else(Span::call_site, |s| s.ident.span());
                    let end = mac.delimiter.span().close().byte_range().end;
                    self.program.assertions.push(Assertion {
                        left,
                        right,
                        line: span.start().line,
                        range: span.byte_range().start..end,
                    });
                }
            }
            for a in &args {
                values.push(self.expr(a));
            }
            return self.program.node(Node::Any(values));
        }
        if let Ok(statements) = syn::Block::parse_within.parse2(mac.tokens.clone()) {
            return self.block(&syn::Block {
                brace_token: Default::default(),
                stmts: statements,
            });
        }
        // Tokens that are no Rust: every name and clock read they spell.
        let mut values = Vec::new();
        self.tokens(mac.tokens.clone(), &mut values);
        self.program.node(Node::Any(values))
    }

    fn tokens(&mut self, stream: TokenStream, out: &mut Vec<Id>) {
        for token in stream {
            match token {
                TokenTree::Group(g) => self.tokens(g.stream(), out),
                TokenTree::Ident(i) => {
                    let name = i.to_string();
                    if name == "elapsed" || CLOCK_FUNCTIONS.contains(&name.as_str()) {
                        out.push(self.program.node(Node::Clock));
                    } else if let Some(symbol) = self.resolve(&name) {
                        out.push(self.program.node(Node::Var(symbol)));
                    }
                }
                _ => {}
            }
        }
    }

    /// The two sides of every ordering comparison a condition is made of.
    fn comparisons(&mut self, e: &syn::Expr, left: &mut Vec<Id>, right: &mut Vec<Id>) {
        use syn::{BinOp, Expr};
        match e {
            Expr::Paren(p) => self.comparisons(&p.expr, left, right),
            Expr::Group(p) => self.comparisons(&p.expr, left, right),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
                self.comparisons(&u.expr, left, right);
            }
            Expr::Binary(b) => match b.op {
                BinOp::And(_) | BinOp::Or(_) => {
                    self.comparisons(&b.left, left, right);
                    self.comparisons(&b.right, left, right);
                }
                BinOp::Lt(_) | BinOp::Le(_) | BinOp::Gt(_) | BinOp::Ge(_) => {
                    left.push(self.expr(&b.left));
                    right.push(self.expr(&b.right));
                }
                _ => {}
            },
            Expr::MethodCall(m) if m.method == "contains" => {
                let mut receiver = &*m.receiver;
                while let Expr::Paren(p) = receiver {
                    receiver = &p.expr;
                }
                if matches!(receiver, Expr::Range(_)) {
                    right.push(self.expr(receiver));
                    for a in &m.args {
                        left.push(self.expr(a));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Taint reading for one program; every answer is kept per node or symbol.
struct Analysis<'a> {
    program: &'a Program,
    nodes: Vec<Option<bool>>,
    symbols: Vec<Option<bool>>,
}

impl<'a> Analysis<'a> {
    fn new(program: &'a Program) -> Self {
        Analysis {
            program,
            nodes: vec![None; program.nodes.len()],
            symbols: vec![None; program.symbols.len()],
        }
    }

    fn any(&mut self, ids: &[Id]) -> bool {
        // Every one is read: the answers kept must not depend on where the first taint was.
        ids.iter().fold(false, |m, &id| self.tainted(id) | m)
    }

    /// A name as declared and rebound, without what is written into its fields.
    fn name(&mut self, symbol: usize) -> bool {
        if let Some(Some(known)) = self.symbols.get(symbol) {
            return *known;
        }
        if let Some(slot) = self.symbols.get_mut(symbol) {
            *slot = Some(false);
        }
        let program = self.program;
        let Some(s) = program.symbols.get(symbol) else {
            return false;
        };
        let mut m = self.any(&s.init) | self.any(&s.writes);
        if let Some((source, key)) = &s.field_of {
            m |= match self.property_of(*source, key, &mut BTreeSet::new()) {
                Some(values) => self.any(&values),
                None => self.tainted(*source),
            };
        }
        if let Some(slot) = self.symbols.get_mut(symbol) {
            *slot = Some(m);
        }
        m
    }

    fn keyed(&self, symbol: usize, key: Option<&str>) -> Vec<Id> {
        let Some(s) = self.program.symbols.get(symbol) else {
            return Vec::new();
        };
        match key {
            None => s.keyed.values().flatten().copied().collect(),
            Some(key) => [key, ""]
                .iter()
                .filter_map(|k| s.keyed.get(*k))
                .flatten()
                .copied()
                .collect(),
        }
    }

    /// Field `key` of the struct literals `holder` stands for; `None` when any of them is no
    /// literal holding it, or the name is rebound later.
    fn property_of(&mut self, holder: Id, key: &str, seen: &mut BTreeSet<Id>) -> Option<Vec<Id>> {
        if !seen.insert(holder) {
            return None;
        }
        let program = self.program;
        match program.nodes.get(holder)? {
            Node::Same(inner) => self.property_of(*inner, key, seen),
            Node::Var(symbol) => {
                let s = program.symbols.get(*symbol)?;
                let declared = s.declared?;
                if !s.writes.is_empty() {
                    return None;
                }
                let mut inner = self.property_of(declared, key, seen)?;
                inner.extend(self.keyed(*symbol, Some(key)));
                Some(inner)
            }
            Node::Call(name, _) => {
                let returned = program.returns.get(name)?;
                let mut all = Vec::new();
                for r in returned {
                    all.extend(self.property_of(*r, key, seen)?);
                }
                (!all.is_empty()).then_some(all)
            }
            Node::Struct(fields, _) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| vec![*value]),
            _ => None,
        }
    }

    fn tainted(&mut self, id: Id) -> bool {
        if let Some(Some(known)) = self.nodes.get(id) {
            return *known;
        }
        if let Some(slot) = self.nodes.get_mut(id) {
            *slot = Some(false);
        }
        let program = self.program;
        let m = match program.nodes.get(id) {
            None => false,
            Some(Node::Clock) => true,
            Some(Node::Any(all)) => self.any(all),
            Some(Node::Same(inner)) => self.tainted(*inner),
            Some(Node::Var(symbol)) => {
                let keyed = self.keyed(*symbol, None);
                self.name(*symbol) | self.any(&keyed)
            }
            Some(Node::Member(base, key)) => {
                match self.property_of(*base, key, &mut BTreeSet::new()) {
                    Some(values) => self.any(&values),
                    None => match program.nodes.get(*base) {
                        Some(Node::Var(symbol)) => {
                            let keyed = self.keyed(*symbol, Some(key));
                            self.name(*symbol) | self.any(&keyed)
                        }
                        _ => self.tainted(*base),
                    },
                }
            }
            Some(Node::Struct(fields, rest)) => {
                let values: Vec<Id> = fields.iter().map(|(_, v)| *v).chain(*rest).collect();
                self.any(&values)
            }
            Some(Node::Call(name, args)) => {
                let returned = program.returns.get(name).map_or(&[][..], Vec::as_slice);
                self.any(returned) | self.any(args)
            }
        };
        if let Some(slot) = self.nodes.get_mut(id) {
            *slot = Some(m);
        }
        m
    }
}

/// A test file as a whole: under a `tests/` directory, or named as one.
fn whole_file_is_test(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    rel.starts_with("tests/")
        || rel.contains("/tests/")
        || rel.contains("/tests_support/")
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name == "tests.rs"
}

struct IsTestModule(bool);

impl<'ast> Visit<'ast> for IsTestModule {
    fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
        self.0 |= is_test_attribute(std::slice::from_ref(a));
    }
}

fn bounds_of(rel: &str, text: &str) -> Result<Vec<Bound>, Error> {
    let file = syn::parse_file(text).map_err(|e| Error::Parse(format!("{rel}: {e}")))?;
    let whole = whole_file_is_test(rel) || {
        // `#![cfg(test)]` at the top of a file.
        let mut seen = IsTestModule(false);
        file.attrs.iter().for_each(|a| seen.visit_attribute(a));
        seen.0
    };
    let mut binder = Binder {
        program: Program::default(),
        scopes: vec![BTreeMap::new()],
        functions: Vec::new(),
        in_test: whole,
    };
    for item in &file.items {
        binder.item(item);
    }
    let program = binder.program;
    let mut analysis = Analysis::new(&program);
    let mut bounds = Vec::new();
    let mut space = jsre::fixed(r"\s+", "g");
    // `byte_range` counts from after a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for a in &program.assertions {
        let in_target = analysis.any(&a.left);
        let in_bound = analysis.any(&a.right);
        if !in_target && !in_bound {
            continue;
        }
        let written: Vec<u16> = text
            .get(a.range.clone())
            .unwrap_or_default()
            .encode_utf16()
            .collect();
        bounds.push(Bound {
            file: rel.to_owned(),
            line: a.line,
            text: String::from_utf16_lossy(&jsre::replace(&written, &mut space, &[32])),
            form: match (in_target, in_bound) {
                (true, true) => Form::Both,
                (true, false) => Form::Target,
                _ => Form::Bound,
            },
        });
    }
    bounds.sort_by_key(|b| b.line);
    Ok(bounds)
}

/// Every clock-tainted ordering assertion in the test code of `root` (repo-relative names),
/// split into the counted ones and the ones under a mark, and every mark that sits above no
/// counted assertion or gives no reason.
pub fn measure_wall_clock<S: AsRef<str>>(root: &str, rels: &[S]) -> Result<Measure, Error> {
    let mut mark = jsre::fixed(MARK, "");
    let mut clock = jsre::fixed(SPELLS_CLOCK, "");
    let mut ordering = jsre::fixed(SPELLS_ORDERING, "");
    // By `file:line` of the line it marks, in the order first seen.
    let mut marks: Vec<(String, Mark)> = Vec::new();
    let mut out = Measure::default();
    let mut used = BTreeSet::new();
    for rel in rels {
        let rel = rel.as_ref();
        let full = path::resolve(&[root, rel], || "/".to_owned());
        let bytes = std::fs::read(&full).map_err(|e| Error::Read(format!("{e}: {full}")))?;
        let text = String::from_utf8_lossy(&bytes);
        let units: Vec<u16> = text.encode_utf16().collect();
        for (i, line) in units.split(|&c| c == u16::from(b'\n')).enumerate() {
            if let Some(m) = mark.exec(line) {
                let reason = m.group(line, 1).unwrap_or_default();
                let found = Mark {
                    file: rel.to_owned(),
                    line: i + 1,
                    reason: String::from_utf16_lossy(sb_js::trim_units(reason)),
                };
                marks.push((format!("{rel}:{}", i + 2), found));
            }
        }
        if !clock.test(&units) || !ordering.test(&units) {
            continue;
        }
        for bound in bounds_of(rel, &text)? {
            let key = format!("{}:{}", bound.file, bound.line);
            match marks.iter().find(|(k, _)| *k == key) {
                Some((_, m)) if sb_js::len16(&m.reason) >= MIN_REASON => {
                    used.insert(key);
                    out.marked.push((bound, m.reason.clone()));
                }
                _ => out.bounds.push(bound),
            }
        }
    }
    out.stray = marks
        .into_iter()
        .filter(|(key, _)| !used.contains(key))
        .map(|(_, m)| m)
        .collect();
    Ok(out)
}

/// The counted bounds alone.
pub fn wall_clock_bounds<S: AsRef<str>>(root: &str, rels: &[S]) -> Result<Vec<Bound>, Error> {
    Ok(measure_wall_clock(root, rels)?.bounds)
}

/// The bounds per file, in the order the files first appear.
#[must_use]
pub fn count_by_file(bounds: &[Bound]) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for b in bounds {
        match counts.iter_mut().find(|(f, _)| *f == b.file) {
            Some((_, n)) => *n += 1,
            None => counts.push((b.file.clone(), 1)),
        }
    }
    counts
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Judgement {
    pub added: Vec<String>,
    pub stale: Vec<String>,
}

/// What the ratchet says about a measurement: bounds over the baseline, and baseline lines left
/// too high.
#[must_use]
pub fn judge_bounds<S: AsRef<str>>(bounds: &[Bound], baseline: &[(S, usize)]) -> Judgement {
    let counts = count_by_file(bounds);
    let mut out = Judgement::default();
    for (file, n) in &counts {
        let allowed = baseline
            .iter()
            .find(|(f, _)| f.as_ref() == file)
            .map_or(0, |(_, a)| *a);
        if *n <= allowed {
            continue;
        }
        let here: Vec<String> = bounds
            .iter()
            .filter(|b| &b.file == file)
            .map(|b| format!("  {}:{}  {}", b.file, b.line, b.text))
            .collect();
        out.added.push(format!(
            "{file}: {n} wall-clock bound(s), baseline {allowed}\n{}",
            here.join("\n")
        ));
    }
    for (file, allowed) in baseline {
        let file = file.as_ref();
        let now = counts.iter().find(|(f, _)| f == file).map_or(0, |(_, n)| *n);
        if now < *allowed {
            out.stale
                .push(format!("{file}: baseline {allowed}, now {now}"));
        }
    }
    out
}
