//! `tests/wall-clock-assertions-taint.ts`: the clock-taint analysis behind
//! docs/contracts/wall-clock-assertions.md, rule no-new-wall-clock-bound, over Rust sources.
//!
//! A value is clock-tainted when it comes from a real clock read: `Instant::now()`,
//! `SystemTime::now()` (also `Utc`, `Local`, `OffsetDateTime`), `.elapsed()`, and a call of
//! `date_now`, `now_ms`, `now_ns`, `now_iso`, `now_secs`, `performance_now`, `hrtime` or
//! `uptime` by name or path, under the name it is imported as. A method of another object
//! (`clock.now()`), a type of the crate's own called `Instant` and a function the file declares
//! are known by what they are: the last by what it returns.
//! The taint follows what the file itself spells: names (also assigned again, destructured,
//! bound by `for`, `if let` or `match`), any expression built from a tainted part, the arguments
//! and the receiver of a call, the parameter of a closure handed to a tainted object, what a
//! function the file declares returns, the fields of a struct literal, what is written into a
//! field later, and what is pushed, inserted, stored or extended onto a name, through a lock or a
//! clone of its handle too.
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
use sb_log::node_fs::reason;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

mod names;
mod reading;
mod test_code;

use names::Names;
use reading::{Analysis, Assertion, Id, Node, Program, Symbol};
use test_code::{is_test_attribute, whole_file_is_test};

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
const FILLS: [&str; 11] = [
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
    // An atomic's or a cell's assignment.
    "store",
];

/// Calls that hand out the object they are called on, to write to it.
const GUARDS: [&str; 9] = [
    "lock",
    "write",
    "borrow_mut",
    "get_mut",
    "as_mut",
    "as_deref_mut",
    "unwrap",
    "expect",
    "blocking_lock",
];

/// The walk that resolves names in their scopes and records what flows where.
struct Binder {
    program: Program,
    /// The functions, types and imports the file spells.
    names: Names,
    scopes: Vec<BTreeMap<String, usize>>,
    /// How many of the scopes are modules: a function item sees those and no other.
    modules: usize,
    /// The functions being walked, for `return`.
    functions: Vec<Vec<Id>>,
    in_test: bool,
}

fn ident_of(path: &syn::Path) -> Option<String> {
    (path.segments.len() == 1 && path.leading_colon.is_none())
        .then(|| path.segments.first().map(|s| s.ident.to_string()))
        .flatten()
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
            for (i, statement) in block.stmts.iter().enumerate() {
                let last = i + 1 == block.stmts.len();
                match statement {
                    syn::Stmt::Local(local) => b.local(local),
                    syn::Stmt::Item(item) => b.item(item),
                    syn::Stmt::Expr(e, semi) => {
                        let value = b.expr(e);
                        if last && semi.is_none() {
                            tail = Some(value);
                        }
                    }
                    syn::Stmt::Macro(m) => {
                        let value = b.macro_call(&m.mac);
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
        let outer = self.scopes.split_off(self.modules.min(self.scopes.len()));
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

    /// The items of a file or a module: a constant is seen above its line too.
    fn items(&mut self, items: &[syn::Item]) {
        let constant = |i: &&syn::Item| matches!(i, syn::Item::Const(_) | syn::Item::Static(_));
        items.iter().filter(constant).for_each(|i| self.item(i));
        items
            .iter()
            .filter(|i| !constant(i))
            .for_each(|i| self.item(i));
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
                    self.modules += 1;
                    self.scoped(|b| b.items(items));
                    self.modules -= 1;
                }
                self.in_test = was;
            }
            syn::Item::Impl(i) => {
                let was = self.in_test;
                self.in_test = was || is_test_attribute(&i.attrs);
                for member in &i.items {
                    if let syn::ImplItem::Fn(f) = member {
                        let outside = self.in_test;
                        self.in_test = outside || is_test_attribute(&f.attrs);
                        self.function(None, &f.sig, &f.block);
                        self.in_test = outside;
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
                // `x.lock().unwrap()` is `x`, as `x!` and `await x` are in the original.
                syn::Expr::MethodCall(m) if GUARDS.contains(&m.method.to_string().as_str()) => {
                    e = &m.receiver;
                }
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
                Node::Same(inner) | Node::Shared(inner) => id = *inner,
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
                } else if let (Some(p), [shared]) = (path, args.as_slice())
                    && names::shares(p)
                {
                    Node::Shared(*shared)
                } else if let Some(name) = name {
                    match self.resolve(&name) {
                        Some(symbol) => Node::CallVar(symbol, args),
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
                } else if name == "clone" && args.is_empty() {
                    Node::Shared(receiver)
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
            Expr::While(w) => self.scoped(|b| {
                let condition = b.expr(&w.cond);
                let body = b.block(&w.body);
                Node::Any(vec![condition, body])
            }),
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
                    Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Int(n),
                        ..
                    }) => Node::Member(base, n.base10_digits().to_owned()),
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
        let first = self.program.nodes.len();
        let value = self.scoped(|b| {
            for input in &closure.inputs {
                b.bind(input, source, false);
            }
            b.expr(&closure.body)
        });
        let body = first..self.program.nodes.len();
        let mut returned = self.functions.pop().unwrap_or_default();
        returned.push(value);
        self.program.node(Node::Closure(returned, body))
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
        let plain: Vec<Id> = receiver.into_iter().chain(out.iter().copied()).collect();
        // A place for each closure, filled once it is walked: each one's parameters see the others.
        let closures: Vec<(&syn::ExprClosure, Id)> = args
            .iter()
            .filter_map(|a| match a {
                syn::Expr::Closure(c) => Some((c, self.program.node(Node::Any(Vec::new())))),
                _ => None,
            })
            .collect();
        for (closure, place) in &closures {
            let others = closures.iter().map(|(_, p)| *p).filter(|p| p != place);
            let seen = plain.iter().copied().chain(others).collect();
            let source = self.program.node(Node::Any(seen));
            let walked = self.closure(closure, Some(source));
            if let Some(node) = self.program.nodes.get_mut(*place) {
                *node = Node::Same(walked);
            }
            out.push(*place);
        }
        out
    }

    fn reads_clock(&self, path: &syn::Path) -> bool {
        let names: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        match names.as_slice() {
            [] => false,
            // A function the file declares is read by what it returns.
            [one] => {
                self.resolve(one).is_none()
                    && !self.names.functions.contains(one)
                    && self
                        .names
                        .spelled(one)
                        .iter()
                        .filter_map(|p| p.last())
                        .any(|last| CLOCK_FUNCTIONS.contains(&last.as_str()))
            }
            [.., of, last] if last == "now" => self.names.clock_type(&names, of),
            [.., last] => CLOCK_FUNCTIONS.contains(&last.as_str()),
        }
    }

    fn macro_call(&mut self, mac: &syn::Macro) -> Id {
        let name = mac
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        if (name == "assert" || name == "debug_assert")
            && let Ok(args) =
                Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(mac.tokens.clone())
            && let Some(condition) = args.first()
        {
            let (mut left, mut right) = (Vec::new(), Vec::new());
            let found = self.program.assertions.len();
            self.comparisons(condition, &mut left, &mut right);
            // An assertion inside the condition is found by the walk of the arguments below.
            self.program.assertions.truncate(found);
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
        self.parts(mac.tokens.clone())
    }

    /// The value of a macro's arguments: every part of them.
    fn parts(&mut self, stream: TokenStream) -> Id {
        let first = self.program.nodes.len();
        if let Ok(args) =
            Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(stream.clone())
        {
            let values = args.iter().map(|a| self.expr(a)).collect();
            return self.program.node(Node::Any(values));
        }
        if let Ok(stmts) = syn::Block::parse_within.parse2(stream.clone()) {
            self.block(&syn::Block {
                brace_token: Default::default(),
                stmts,
            });
        } else {
            self.tokens(stream);
        }
        let body = first..self.program.nodes.len();
        self.program.node(Node::Body(body))
    }

    /// Tokens that are no Rust as a whole: the macros, names and clock reads they spell, and each
    /// group read as [`Binder::parts`] reads a macro's.
    fn tokens(&mut self, stream: TokenStream) {
        let all: Vec<TokenTree> = stream.into_iter().collect();
        let mut i = 0;
        while let Some(token) = all.get(i) {
            i += 1;
            match token {
                TokenTree::Group(g) => {
                    self.parts(g.stream());
                }
                TokenTree::Ident(_) => {
                    let called = all.get(i - 1..i + 2).unwrap_or_default();
                    if let Ok(mac) =
                        syn::parse2::<syn::Macro>(called.iter().cloned().collect::<TokenStream>())
                    {
                        i += 2;
                        self.macro_call(&mac);
                        continue;
                    }
                    // `a::b::c`: a name, two colons, a name.
                    let colon = |t: Option<&TokenTree>| matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == ':');
                    let start = i - 1;
                    while colon(all.get(i))
                        && colon(all.get(i + 1))
                        && matches!(all.get(i + 2), Some(TokenTree::Ident(_)))
                    {
                        i += 3;
                    }
                    let spelled = all.get(start..i).unwrap_or_default().iter().cloned();
                    let Ok(path) = syn::parse2::<syn::Path>(spelled.collect()) else {
                        continue;
                    };
                    if path.is_ident("elapsed") || self.reads_clock(&path) {
                        self.program.node(Node::Clock);
                    } else if let Some(symbol) = ident_of(&path).and_then(|n| self.resolve(&n)) {
                        self.program.node(Node::Var(symbol));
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

fn bounds_of(rel: &str, text: &str) -> Result<Vec<Bound>, Error> {
    let file = syn::parse_file(text).map_err(|e| Error::Parse(format!("{rel}: {e}")))?;
    // `#![cfg(test)]` at the top of a file.
    let whole = whole_file_is_test(rel) || is_test_attribute(&file.attrs);
    let mut names = Names::default();
    names.visit_file(&file);
    let mut binder = Binder {
        program: Program::default(),
        names,
        scopes: vec![BTreeMap::new()],
        modules: 1,
        functions: Vec::new(),
        in_test: whole,
    };
    binder.items(&file.items);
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
    bounds.sort_by_key(|b: &Bound| b.line);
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
        let bytes = std::fs::read(&full)
            .map_err(|e| Error::Read(format!("{}, open '{full}'", reason(&e))))?;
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
        let now = counts
            .iter()
            .find(|(f, _)| f == file)
            .map_or(0, |(_, n)| *n);
        if now < *allowed {
            out.stale
                .push(format!("{file}: baseline {allowed}, now {now}"));
        }
    }
    out
}
