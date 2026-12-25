//! `Program` of `module-templates.ts`: runs `Files(name, ns, options)`.
//!
//! What the original makes on its heap (lists, builders, closures, scopes) lives in vectors here
//! and is named by index, so identity is the index and nothing is dropped level by level.

use std::collections::HashMap;
use std::rc::Rc;

use sb_js::JsString;
use sb_js::number::number_to_string;

use super::lexer::{Text, is};
use super::syntax::{Body, Expr, IstrPart, Literal, MethodDecl, Stmt};
use super::{Failure, fail, fail_parts, units};

const STEP_BUDGET: u32 = 500_000;
const DEPTH_LIMIT: u32 = 64;
/// The longest string V8 makes, in code units.
const MAX_STRING_LENGTH: usize = 0x1fff_ffe8;
/// How deeply evaluation may recurse; a template is far below it.
const EVAL_DEPTH: usize = 20_000;

#[derive(Clone)]
enum Value {
    Str(Text),
    Num(f64),
    Bool(bool),
    Null,
    List(usize),
    Builder(usize),
    Closure(usize),
    /// The one `ModuleTemplateOptions` of a run.
    Options,
    Generated(usize),
    Qualified(Rc<[Text]>),
}

#[derive(Clone)]
struct Closure {
    params: Rc<[Text]>,
    body: Rc<Body>,
    env: usize,
    self_options: bool,
}

struct Env {
    vars: HashMap<Text, Value>,
    parent: Option<usize>,
}

/// One file `Files()` returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateFile {
    /// The `ComponentType` it belongs to, which decides its folder.
    pub component: String,
    pub file_name: JsString,
    pub source: JsString,
}

#[derive(Default)]
struct Heap {
    lists: Vec<Vec<Value>>,
    builders: Vec<Vec<u16>>,
    closures: Vec<Closure>,
    envs: Vec<Env>,
    generated: Vec<TemplateFile>,
    options: Vec<(Text, bool)>,
    steps: u32,
    depth: u32,
}

impl Heap {
    fn step(&mut self) -> Result<(), Failure> {
        self.steps += 1;
        if self.steps > STEP_BUDGET {
            return fail("runs longer than a template does");
        }
        Ok(())
    }

    fn env(&mut self, parent: Option<usize>) -> usize {
        self.envs.push(Env {
            vars: HashMap::new(),
            parent,
        });
        self.envs.len() - 1
    }

    fn define(&mut self, env: usize, id: Text, v: Value) {
        if let Some(env) = self.envs.get_mut(env) {
            env.vars.insert(id, v);
        }
    }

    fn lookup(&self, mut env: usize, id: &[u16]) -> Option<Value> {
        loop {
            let scope = self.envs.get(env)?;
            if let Some(v) = scope.vars.get(id) {
                return Some(v.clone());
            }
            env = scope.parent?;
        }
    }

    fn assign(&mut self, mut env: usize, id: &[u16], v: Value) -> bool {
        loop {
            let Some(scope) = self.envs.get_mut(env) else {
                return false;
            };
            if let Some(slot) = scope.vars.get_mut(id) {
                *slot = v;
                return true;
            }
            match scope.parent {
                Some(parent) => env = parent,
                None => return false,
            }
        }
    }

    fn list(&mut self, items: Vec<Value>) -> Value {
        self.lists.push(items);
        Value::List(self.lists.len() - 1)
    }

    fn items(&self, list: usize) -> &[Value] {
        self.lists.get(list).map_or(&[], Vec::as_slice)
    }

    fn option(&self, id: &[u16]) -> Option<bool> {
        self.options
            .iter()
            .find(|(name, _)| **name == *id)
            .map(|(_, on)| *on)
    }
}

fn too_long() -> Failure {
    Failure(JsString::from("Invalid string length"))
}

fn join(mut head: Vec<u16>, tail: &[u16]) -> Result<Vec<u16>, Failure> {
    if head.len() + tail.len() > MAX_STRING_LENGTH {
        return Err(too_long());
    }
    head.extend_from_slice(tail);
    Ok(head)
}

fn dotted(parts: &[Text]) -> Vec<u16> {
    parts.join(&u16::from(b'.'))
}

/// How C# prints a value into a string.
fn show(v: &Value) -> Result<Vec<u16>, Failure> {
    Ok(match v {
        Value::Null => Vec::new(),
        Value::Str(s) => s.to_vec(),
        Value::Num(n) => units(&number_to_string(*n)),
        Value::Bool(b) => units(if *b { "True" } else { "False" }),
        // An enum member prints its name in C#, but string.Empty does not: which qualified
        // name is which is the part this reader does not model.
        Value::Qualified(parts) => {
            return fail_parts(&[
                &units("prints "),
                &dotted(parts),
                &units(", which this reader does not model"),
            ]);
        }
        _ => return fail("a non-text value printed into a string"),
    })
}

fn truth(v: &Value) -> Result<bool, Failure> {
    match v {
        Value::Bool(b) => Ok(*b),
        _ => fail("a condition that is not a bool"),
    }
}

/// `===`.
fn same(l: &Value, r: &Value) -> bool {
    match (l, r) {
        (Value::Str(a), Value::Str(b)) => a == b,
        (Value::Num(a), Value::Num(b)) => a == b,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Null, Value::Null) | (Value::Options, Value::Options) => true,
        (Value::List(a), Value::List(b))
        | (Value::Builder(a), Value::Builder(b))
        | (Value::Closure(a), Value::Closure(b))
        | (Value::Generated(a), Value::Generated(b)) => a == b,
        _ => false,
    }
}

/// The `ComponentType` a `GeneratedFile` is filed under.
fn component_of(v: &Value) -> Option<String> {
    let Value::Qualified(parts) = v else {
        return None;
    };
    let [.., before, last] = &parts[..] else {
        return None;
    };
    is(before, "ComponentType").then(|| String::from_utf16_lossy(last))
}

pub(crate) struct Program {
    methods: Vec<MethodDecl>,
}

/// What the scope of an evaluation is: its variables, and whether the options are `self`.
#[derive(Clone, Copy)]
struct Scope {
    env: usize,
    self_options: bool,
}

struct Run<'a> {
    program: &'a mut Program,
    heap: Heap,
    level: usize,
}

impl Program {
    pub(crate) fn new(methods: Vec<MethodDecl>) -> Result<Self, Failure> {
        if !methods.iter().any(|m| is(&m.name, "Files")) {
            return fail("declares no Files(name, ns, options)");
        }
        Ok(Program { methods })
    }

    /// `ModuleTemplateOptions`' fields and their defaults, read from its constructor.
    pub(crate) fn option_defaults(&mut self) -> Result<Vec<(Text, bool)>, Failure> {
        let Some(ctor) = self
            .methods
            .iter_mut()
            .find(|m| is(&m.name, "ModuleTemplateOptions"))
        else {
            return fail("declares no ModuleTemplateOptions constructor");
        };
        let body = ctor.parsed()?;
        let Body::Block(stmts) = &*body else {
            return fail("this.parsed is not a function or its return value is not iterable");
        };
        let mut defaults: Vec<(Text, bool)> = Vec::new();
        for stmt in stmts {
            let copy = match stmt {
                Stmt::Expr(Expr::Assign { target, e }) => match (&**target, &**e) {
                    (Expr::Name(target), Expr::Name(source)) => Some((target, source)),
                    _ => None,
                },
                _ => None,
            };
            let Some((target, source)) = copy else {
                return fail(
                    "ModuleTemplateOptions constructor does more than copy its parameters",
                );
            };
            let param = ctor.params.iter().rev().find(|p| p.name == *source);
            let Some(param) = param.filter(|p| is(&p.ty, "bool")) else {
                return fail_parts(&[
                    &units("ModuleTemplateOptions."),
                    target,
                    &units(" is not a bool parameter"),
                ]);
            };
            let on = param
                .def
                .as_ref()
                .and_then(|def| def.first())
                .is_some_and(|t| t.is_id("true"));
            match defaults.iter_mut().find(|(name, _)| name == target) {
                Some(entry) => entry.1 = on,
                None => defaults.push((target.clone(), on)),
            }
        }
        Ok(defaults)
    }

    /// `Files(name, ns, options)` with a selection of the options.
    pub(crate) fn files(
        &mut self,
        name: &str,
        namespace: &str,
        selection: &[(&str, bool)],
    ) -> Result<Vec<TemplateFile>, Failure> {
        let mut fields = self.option_defaults()?;
        // An option asked for that Core does not declare would render without it and say
        // nothing; one turned off asks for nothing it could lack.
        for (key, on) in selection {
            match fields.iter_mut().find(|(field, _)| is(field, key)) {
                Some(field) => field.1 = *on,
                None if *on => {
                    return fail(format!(
                        "selects {key}, which ModuleTemplateOptions does not declare"
                    ));
                }
                None => {}
            }
        }
        let mut run = Run {
            program: self,
            heap: Heap {
                options: fields,
                ..Heap::default()
            },
            level: 0,
        };
        let args = vec![
            Value::Str(units(name).into()),
            Value::Str(units(namespace).into()),
            Value::Options,
        ];
        let Value::List(result) = run.invoke(&units("Files"), args, false)? else {
            return fail("Files() did not return a list");
        };
        let heap = &run.heap;
        heap.items(result)
            .iter()
            .map(|f| match f {
                Value::Generated(at) => heap.generated.get(*at).cloned(),
                _ => None,
            })
            .map(|f| match f {
                Some(f) => Ok(f),
                None => fail("Files() returned something other than GeneratedFile"),
            })
            .collect()
    }
}

impl Run<'_> {
    fn invoke(
        &mut self,
        name: &[u16],
        args: Vec<Value>,
        self_options: bool,
    ) -> Result<Value, Failure> {
        let found = self
            .program
            .methods
            .iter_mut()
            .find(|m| *m.name == *name && m.params.len() == args.len());
        let Some(decl) = found else {
            return fail_parts(&[
                &units("calls "),
                name,
                &units(&format!(
                    "() with {} argument(s), which it does not declare",
                    args.len()
                )),
            ]);
        };
        let env = self.heap.env(None);
        for (param, arg) in decl.params.iter().zip(args) {
            self.heap.define(env, param.name.clone(), arg);
        }
        let body = decl.parsed()?;
        let closure = Closure {
            params: Rc::from([]),
            body,
            env,
            self_options,
        };
        self.run(&closure, Vec::new())
    }

    fn run(&mut self, f: &Closure, args: Vec<Value>) -> Result<Value, Failure> {
        self.heap.depth += 1;
        if self.heap.depth > DEPTH_LIMIT {
            return fail("calls nest deeper than a template does");
        }
        let env = self.heap.env(Some(f.env));
        let mut args = args.into_iter();
        for param in f.params.iter() {
            let arg = args.next().unwrap_or(Value::Null);
            self.heap.define(env, param.clone(), arg);
        }
        let scope = Scope {
            env,
            self_options: f.self_options,
        };
        let out = match &*f.body {
            Body::Expr(e) => self.eval(e, scope),
            Body::Block(stmts) => self
                .exec(stmts, scope)
                .map(|out| out.unwrap_or(Value::Null)),
        };
        self.heap.depth -= 1;
        out
    }

    /// `Some` is a `return` on the way up.
    fn exec(&mut self, stmts: &[Stmt], scope: Scope) -> Result<Option<Value>, Failure> {
        for s in stmts {
            self.heap.step()?;
            match s {
                Stmt::Expr(e) => {
                    self.eval(e, scope)?;
                }
                Stmt::Var { id, e } => {
                    let v = self.eval(e, scope)?;
                    self.heap.define(scope.env, id.clone(), v);
                }
                Stmt::Fn { id, params, body } => {
                    self.heap.closures.push(Closure {
                        params: params.clone(),
                        body: body.clone(),
                        env: scope.env,
                        self_options: scope.self_options,
                    });
                    let v = Value::Closure(self.heap.closures.len() - 1);
                    self.heap.define(scope.env, id.clone(), v);
                }
                Stmt::If { c, then, otherwise } => {
                    let c = self.eval(c, scope)?;
                    let branch = if truth(&c)? {
                        Some(then)
                    } else {
                        otherwise.as_ref()
                    };
                    if let Some(branch) = branch {
                        let env = self.heap.env(Some(scope.env));
                        if let Some(out) =
                            self.deeper(|run| run.exec(branch, Scope { env, ..scope }))?
                        {
                            return Ok(Some(out));
                        }
                    }
                }
                Stmt::Foreach { id, e, body } => {
                    let Value::List(list) = self.eval(e, scope)? else {
                        return fail("foreach over something that is not a list");
                    };
                    // The list as it is now: what the body adds is walked too.
                    let mut at = 0;
                    while let Some(item) = self.heap.items(list).get(at).cloned() {
                        at += 1;
                        let env = self.heap.env(Some(scope.env));
                        self.heap.define(env, id.clone(), item);
                        if let Some(out) =
                            self.deeper(|run| run.exec(body, Scope { env, ..scope }))?
                        {
                            return Ok(Some(out));
                        }
                    }
                }
                Stmt::Return(e) => {
                    return Ok(Some(match e {
                        Some(e) => self.eval(e, scope)?,
                        None => Value::Null,
                    }));
                }
            }
        }
        Ok(None)
    }

    /// One level deeper, on a new piece of stack when little is left.
    fn deeper<T>(
        &mut self,
        level: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if self.level == EVAL_DEPTH {
            return fail("Maximum call stack size exceeded");
        }
        self.level += 1;
        let out = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || level(self));
        self.level -= 1;
        out
    }

    fn eval(&mut self, e: &Expr, scope: Scope) -> Result<Value, Failure> {
        self.heap.step()?;
        self.deeper(|run| run.value(e, scope))
    }

    fn all(&mut self, es: &[Expr], scope: Scope) -> Result<Vec<Value>, Failure> {
        es.iter().map(|e| self.eval(e, scope)).collect()
    }

    fn value(&mut self, e: &Expr, scope: Scope) -> Result<Value, Failure> {
        match e {
            Expr::Lit(lit) => Ok(match lit {
                Literal::Str(s) => Value::Str(s.clone()),
                Literal::Num(n) => Value::Num(*n),
                Literal::Bool(b) => Value::Bool(*b),
                Literal::Null => Value::Null,
            }),
            Expr::Istr(parts) => {
                let mut out = Vec::new();
                for part in parts {
                    out = match part {
                        IstrPart::Text(text) => join(out, text)?,
                        IstrPart::Expr(e) => {
                            let v = self.eval(e, scope)?;
                            join(out, &show(&v)?)?
                        }
                    };
                }
                Ok(Value::Str(out.into()))
            }
            Expr::Name(id) => {
                if let Some(local) = self.heap.lookup(scope.env, id) {
                    return Ok(local);
                }
                if scope.self_options
                    && let Some(on) = self.heap.option(id)
                {
                    return Ok(Value::Bool(on));
                }
                // A name that is not a local, a parameter or an option field is one of these
                // types or something this reader does not model.
                if !["Config", "Array", "string"].iter().any(|t| is(id, t)) {
                    return fail_parts(&[
                        &units("reads "),
                        id,
                        &units(
                            ", which is not a local, a parameter or an option this reader models",
                        ),
                    ]);
                }
                Ok(Value::Qualified(Rc::from([id.clone()])))
            }
            Expr::Member { obj, id } => {
                let obj = self.eval(obj, scope)?;
                match obj {
                    Value::Options => match self.heap.option(id) {
                        Some(on) => Ok(Value::Bool(on)),
                        None => fail_parts(&[
                            &units("reads ModuleTemplateOptions."),
                            id,
                            &units(", which it does not declare"),
                        ]),
                    },
                    Value::List(list) if is(id, "Length") || is(id, "Count") => {
                        Ok(Value::Num(self.heap.items(list).len() as f64))
                    }
                    Value::Str(s) if is(id, "Length") => Ok(Value::Num(s.len() as f64)),
                    Value::Qualified(parts) => Ok(Value::Qualified(
                        parts.iter().cloned().chain([id.clone()]).collect(),
                    )),
                    _ => fail_parts(&[
                        &units("reads ."),
                        id,
                        &units(" of a value this reader does not model"),
                    ]),
                }
            }
            Expr::Call { func, args } => self.call(func, args, scope),
            Expr::New { ty, args, items } => self.create(ty, args, items.as_deref(), scope),
            Expr::Unary { op, e } => {
                let v = self.eval(e, scope)?;
                if is(op, "!") {
                    return Ok(Value::Bool(!truth(&v)?));
                }
                match v {
                    Value::Num(n) => Ok(Value::Num(-n)),
                    _ => fail("negating something that is not a number"),
                }
            }
            Expr::Bin { op, l, r } => self.binary(op, l, r, scope),
            Expr::Cond { c, a, b } => {
                let c = self.eval(c, scope)?;
                if truth(&c)? {
                    self.eval(a, scope)
                } else {
                    self.eval(b, scope)
                }
            }
            Expr::Assign { target, e } => {
                let Expr::Name(id) = &**target else {
                    return fail("assigns to something other than a local");
                };
                let v = self.eval(e, scope)?;
                if !self.heap.assign(scope.env, id, v.clone()) {
                    return fail_parts(&[
                        &units("assigns to "),
                        id,
                        &units(", which is not a local"),
                    ]);
                }
                Ok(v)
            }
            Expr::Lambda { params, body } => {
                self.heap.closures.push(Closure {
                    params: params.clone(),
                    body: body.clone(),
                    env: scope.env,
                    self_options: scope.self_options,
                });
                Ok(Value::Closure(self.heap.closures.len() - 1))
            }
        }
    }

    fn binary(&mut self, op: &str, l: &Expr, r: &Expr, scope: Scope) -> Result<Value, Failure> {
        if op == "&&" || op == "||" {
            let l = self.eval(l, scope)?;
            let l = truth(&l)?;
            if l == (op == "||") {
                return Ok(Value::Bool(l));
            }
            let r = self.eval(r, scope)?;
            return Ok(Value::Bool(truth(&r)?));
        }
        let l = self.eval(l, scope)?;
        if op == "??" {
            return match l {
                Value::Null => self.eval(r, scope),
                other => Ok(other),
            };
        }
        let r = self.eval(r, scope)?;
        if op == "==" || op == "!=" {
            // Each read of an enum member is a new object, so identity would answer false for
            // two reads of the same member.
            for side in [&l, &r] {
                if let Value::Qualified(parts) = side {
                    return fail_parts(&[
                        &units("compares "),
                        &dotted(parts),
                        &units(", which this reader does not model"),
                    ]);
                }
            }
            return Ok(Value::Bool(same(&l, &r) == (op == "==")));
        }
        if op == "+" && (matches!(l, Value::Str(_)) || matches!(r, Value::Str(_))) {
            let head = show(&l)?;
            return Ok(Value::Str(join(head, &show(&r)?)?.into()));
        }
        let (Value::Num(l), Value::Num(r)) = (l, r) else {
            return fail(format!("'{op}' on values that are not numbers"));
        };
        Ok(match op {
            "+" => Value::Num(l + r),
            "-" => Value::Num(l - r),
            "*" => Value::Num(l * r),
            "/" => Value::Num((l / r).trunc()),
            "%" => Value::Num(l % r),
            "<" => Value::Bool(l < r),
            ">" => Value::Bool(l > r),
            "<=" => Value::Bool(l <= r),
            ">=" => Value::Bool(l >= r),
            _ => return fail(format!("operator '{op}'")),
        })
    }

    fn create(
        &mut self,
        ty: &[u16],
        args: &[Expr],
        items: Option<&[Expr]>,
        scope: Scope,
    ) -> Result<Value, Failure> {
        let args = self.all(args, scope)?;
        let items = items.map(|items| self.all(items, scope)).transpose()?;
        // A capacity changes nothing; a list to copy would have been dropped.
        let list_of = ty.starts_with(&units("List<")) && ty.last() == Some(&u16::from(b'>'));
        if is(ty, "[]") || (list_of && args.iter().all(|a| matches!(a, Value::Num(_)))) {
            return Ok(self.heap.list(items.unwrap_or_default()));
        }
        if is(ty, "StringBuilder") && args.is_empty() && items.is_none() {
            self.heap.builders.push(Vec::new());
            return Ok(Value::Builder(self.heap.builders.len() - 1));
        }
        if is(ty, "string")
            && let [Value::Str(text), Value::Num(count)] = &args[..]
        {
            return repeat(text, *count);
        }
        if is(ty, "GeneratedFile")
            && let [component, file_name, source] = &args[..]
        {
            let (Some(component), Value::Str(file_name), Value::Str(source)) =
                (component_of(component), file_name, source)
            else {
                return fail("new GeneratedFile(...) with arguments of an unexpected kind");
            };
            self.heap.generated.push(TemplateFile {
                component,
                file_name: JsString::from_units(file_name.to_vec()),
                source: JsString::from_units(source.to_vec()),
            });
            return Ok(Value::Generated(self.heap.generated.len() - 1));
        }
        let named = if ty.is_empty() {
            units("(...)")
        } else {
            ty.to_vec()
        };
        fail_parts(&[&units("new "), &named, &units("(...)")])
    }

    fn call(&mut self, func: &Expr, args: &[Expr], scope: Scope) -> Result<Value, Failure> {
        let (obj, method) = match func {
            Expr::Name(id) => {
                let Some(local) = self.heap.lookup(scope.env, id) else {
                    let args = self.all(args, scope)?;
                    return self.invoke(id, args, false);
                };
                let Value::Closure(at) = local else {
                    return fail_parts(&[
                        &units("calls "),
                        id,
                        &units(", which is not a function"),
                    ]);
                };
                let args = self.all(args, scope)?;
                let Some(closure) = self.heap.closures.get(at).cloned() else {
                    return fail("calls something that is not a name");
                };
                return self.run(&closure, args);
            }
            Expr::Member { obj, id } => (obj, id),
            _ => return fail("calls something that is not a name"),
        };
        let obj = self.eval(obj, scope)?;
        let a = self.all(args, scope)?;
        match &obj {
            Value::Builder(at) => {
                let line = is(method, "AppendLine") && a.len() <= 1;
                if line || (is(method, "Append") && a.len() == 1) {
                    let mut text = match a.first() {
                        Some(v) => show(v)?,
                        None => Vec::new(),
                    };
                    if line {
                        text.push(u16::from(b'\n'));
                    }
                    if let Some(builder) = self.heap.builders.get_mut(*at) {
                        if builder.len() + text.len() > MAX_STRING_LENGTH {
                            return Err(too_long());
                        }
                        builder.append(&mut text);
                    }
                    return Ok(obj);
                }
                if is(method, "ToString") && a.is_empty() {
                    let text = self.heap.builders.get(*at).cloned().unwrap_or_default();
                    return Ok(Value::Str(text.into()));
                }
            }
            Value::List(list) => {
                if is(method, "Add")
                    && let [item] = &a[..]
                {
                    if let Some(list) = self.heap.lists.get_mut(*list) {
                        list.push(item.clone());
                    }
                    return Ok(Value::Null);
                }
                if is(method, "Insert")
                    && let [Value::Num(at), item] = &a[..]
                {
                    if let Some(list) = self.heap.lists.get_mut(*list) {
                        list.insert(splice_start(*at, list.len()), item.clone());
                    }
                    return Ok(Value::Null);
                }
                if is(method, "ToArray") && a.is_empty() {
                    let copy = self.heap.items(*list).to_vec();
                    return Ok(self.heap.list(copy));
                }
            }
            _ => {}
        }
        match &obj {
            Value::Options => return self.invoke(method, a, true),
            Value::Qualified(parts) => {
                let qualified = [&dotted(parts)[..], &units("."), method].concat();
                if is(&qualified, "Array.Empty") && a.is_empty() {
                    return Ok(self.heap.list(Vec::new()));
                }
                if is(&qualified, "string.IsNullOrEmpty")
                    && let [v] = &a[..]
                {
                    let empty =
                        matches!(v, Value::Null) || matches!(v, Value::Str(s) if s.is_empty());
                    return Ok(Value::Bool(empty));
                }
            }
            _ => {}
        }
        fail_parts(&[
            &units("calls ."),
            method,
            &units("() on a value this reader does not model"),
        ])
    }
}

/// Where `splice` starts for a `start` of any number.
fn splice_start(start: f64, len: usize) -> usize {
    let at = if start.is_nan() { 0.0 } else { start.trunc() };
    let at = if at < 0.0 {
        (len as f64 + at).max(0.0)
    } else {
        at.min(len as f64)
    };
    at as usize
}

/// `text.repeat(count)`.
fn repeat(text: &Text, count: f64) -> Result<Value, Failure> {
    let n = if count.is_nan() { 0.0 } else { count.trunc() };
    if n < 0.0 || n.is_infinite() {
        return fail(format!("Invalid count value: {}", number_to_string(count)));
    }
    if text.is_empty() || n == 0.0 {
        return Ok(Value::Str(Rc::from([])));
    }
    if n * text.len() as f64 > MAX_STRING_LENGTH as f64 {
        return Err(too_long());
    }
    Ok(Value::Str(text.repeat(n as usize).into()))
}
