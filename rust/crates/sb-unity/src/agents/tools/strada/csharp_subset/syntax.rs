//! `Parser`, `matching`, `paramList` and `declarations` of `module-templates.ts`.

use std::rc::Rc;

use sb_js::DepthGuard;

use super::lexer::{Kind, Part, Text, Token, is};
use super::{Failure, fail, fail_parts, units};

/// How deeply a method body may nest before the stack of the original is taken to run out.
const DEPTH: usize = 700;

#[derive(Debug)]
pub(crate) enum Literal {
    Str(Text),
    Num(f64),
    Bool(bool),
    Null,
}

#[derive(Debug)]
pub(crate) enum IstrPart {
    Text(Text),
    Expr(Expr),
}

#[derive(Debug)]
pub(crate) enum Body {
    Block(Vec<Stmt>),
    Expr(Box<Expr>),
}

#[derive(Debug)]
pub(crate) enum Expr {
    Lit(Literal),
    Istr(Vec<IstrPart>),
    Name(Text),
    Member {
        obj: Box<Expr>,
        id: Text,
    },
    Call {
        func: Box<Expr>,
        args: Vec<Expr>,
    },
    New {
        ty: Text,
        args: Vec<Expr>,
        items: Option<Vec<Expr>>,
    },
    Unary {
        op: Text,
        e: Box<Expr>,
    },
    Bin {
        op: &'static str,
        l: Box<Expr>,
        r: Box<Expr>,
    },
    Cond {
        c: Box<Expr>,
        a: Box<Expr>,
        b: Box<Expr>,
    },
    Assign {
        target: Box<Expr>,
        e: Box<Expr>,
    },
    Lambda {
        params: Rc<[Text]>,
        body: Rc<Body>,
    },
}

#[derive(Debug)]
pub(crate) enum Stmt {
    Expr(Expr),
    Var {
        id: Text,
        e: Expr,
    },
    Fn {
        id: Text,
        params: Rc<[Text]>,
        body: Rc<Body>,
    },
    If {
        c: Expr,
        then: Vec<Stmt>,
        otherwise: Option<Vec<Stmt>>,
    },
    Foreach {
        id: Text,
        e: Expr,
        body: Vec<Stmt>,
    },
    Return(Option<Expr>),
}

const KEYWORDS: [&str; 19] = [
    "if", "else", "foreach", "for", "while", "do", "switch", "return", "new", "var", "in", "using",
    "throw", "try", "catch", "lock", "nameof", "typeof", "sizeof",
];

fn keyword(id: &[u16]) -> bool {
    KEYWORDS.iter().any(|k| is(id, k))
}

#[derive(Debug)]
pub(crate) struct Param {
    pub(crate) name: Text,
    pub(crate) ty: Vec<u16>,
    /// The default's tokens, when there is one.
    pub(crate) def: Option<Vec<Token>>,
}

/// A method found in the file: its parameters and the tokens of its body.
#[derive(Debug)]
pub(crate) struct MethodDecl {
    pub(crate) name: Text,
    pub(crate) params: Vec<Param>,
    /// Block tokens including braces, or the expression of an `=>` body.
    body: Vec<Token>,
    expression_bodied: bool,
    parsed: Option<Rc<Body>>,
}

impl MethodDecl {
    /// `Program.parsed`.
    pub(crate) fn parsed(&mut self) -> Result<Rc<Body>, Failure> {
        if let Some(parsed) = &self.parsed {
            return Ok(parsed.clone());
        }
        let name = String::from_utf16_lossy(&self.name);
        let mut parser = Parser::new(&self.body, format!("{name}()"));
        let mut depth = DepthGuard::new(DEPTH);
        let parsed = if self.expression_bodied {
            Body::Expr(Box::new(parser.expr(&mut depth)?))
        } else {
            Body::Block(parser.block(&mut depth)?)
        };
        if !parser.at_end() {
            return fail(format!("{name}(): unexpected tokens after its body"));
        }
        let parsed = Rc::new(parsed);
        self.parsed = Some(parsed.clone());
        Ok(parsed)
    }
}

struct Parser<'a> {
    i: usize,
    toks: &'a [Token],
    place: String,
}

struct TypeText {
    end: usize,
    text: Vec<u16>,
}

fn push(text: &mut Vec<u16>, s: &str) {
    text.extend(s.encode_utf16());
}

/// The result of a nested level, the depth error folded into the failure.
fn nested<T>(
    depth: &mut DepthGuard,
    level: impl FnOnce(&mut DepthGuard) -> Result<T, Failure>,
) -> Result<T, Failure> {
    depth.enter(level)?
}

impl<'a> Parser<'a> {
    fn new(toks: &'a [Token], place: String) -> Self {
        Parser { i: 0, toks, place }
    }

    fn peek(&self, o: usize) -> Option<&'a Token> {
        self.toks.get(self.i + o)
    }

    fn is_p(&self, v: &str, o: usize) -> bool {
        self.peek(o).is_some_and(|t| t.is_punct(v))
    }

    fn is_id(&self, v: &str) -> bool {
        self.peek(0).is_some_and(|t| t.is_id(v))
    }

    fn peek_id(&self, o: usize) -> Option<&'a Text> {
        self.peek(o).and_then(Token::id)
    }

    fn fail<T>(&self, what: &str) -> Result<T, Failure> {
        let at: Vec<u16> = match self.peek(0) {
            None => units("end"),
            Some(t) => match t.id().map(|v| &v[..]).or_else(|| t.punct()) {
                Some(v) => [&[u16::from(b'\'')], v, &[u16::from(b'\'')]].concat(),
                None => units(t.kind_name()),
            },
        };
        let head = units(&format!("{}: {what} at ", self.place));
        fail_parts(&[&head, &at])
    }

    fn expect_p(&mut self, v: &str) -> Result<(), Failure> {
        if !self.is_p(v, 0) {
            return self.fail(&format!("expected '{v}'"));
        }
        self.i += 1;
        Ok(())
    }

    fn ident(&mut self) -> Result<Text, Failure> {
        let Some(id) = self.peek_id(0) else {
            return self.fail("expected a name");
        };
        self.i += 1;
        Ok(id.clone())
    }

    fn at_end(&self) -> bool {
        self.i >= self.toks.len()
    }

    /// Skips a type (`a.b<c, d>[]?`) if one starts at `from`, without moving.
    fn try_type(&self, from: usize, depth: &mut DepthGuard) -> Result<Option<TypeText>, Failure> {
        let mut j = from;
        let mut text = Vec::new();
        if !self.one_type(&mut j, &mut text, depth)? {
            return Ok(None);
        }
        Ok(Some(TypeText { end: j, text }))
    }

    fn one_type(
        &self,
        j: &mut usize,
        text: &mut Vec<u16>,
        depth: &mut DepthGuard,
    ) -> Result<bool, Failure> {
        let toks = self.toks;
        let punct = |at: usize, v: &str| toks.get(at).is_some_and(|t| t.is_punct(v));
        let id = |at: usize| toks.get(at).and_then(Token::id);
        let Some(first) = id(*j).filter(|v| !keyword(v)) else {
            return Ok(false);
        };
        text.extend_from_slice(first);
        *j += 1;
        while punct(*j, ".") {
            let Some(next) = id(*j + 1) else { break };
            push(text, ".");
            text.extend_from_slice(next);
            *j += 2;
        }
        if punct(*j, "<") {
            // Not every `<` after a name opens type arguments; on a miss, the type ends at
            // the name.
            let save = *j;
            let save_text = text.len();
            *j += 1;
            push(text, "<");
            loop {
                if !nested(depth, |depth| self.one_type(j, text, depth))? {
                    *j = save;
                    text.truncate(save_text);
                    return Ok(true);
                }
                if punct(*j, ",") {
                    push(text, ",");
                    *j += 1;
                    continue;
                }
                if punct(*j, ">") {
                    push(text, ">");
                    *j += 1;
                    break;
                }
                *j = save;
                text.truncate(save_text);
                return Ok(true);
            }
        }
        loop {
            if punct(*j, "[") && punct(*j + 1, "]") {
                push(text, "[]");
                *j += 2;
                continue;
            }
            if punct(*j, "?") && id(*j + 1).is_some() {
                push(text, "?");
                *j += 1;
                continue;
            }
            break;
        }
        Ok(true)
    }

    fn block(&mut self, depth: &mut DepthGuard) -> Result<Vec<Stmt>, Failure> {
        self.expect_p("{")?;
        let mut out = Vec::new();
        while !self.is_p("}", 0) {
            if self.at_end() {
                return self.fail("unterminated block");
            }
            out.push(nested(depth, |depth| self.statement(depth))?);
        }
        self.i += 1;
        Ok(out)
    }

    /// A statement, or a braced block as a list.
    fn body(&mut self, depth: &mut DepthGuard) -> Result<Vec<Stmt>, Failure> {
        if self.is_p("{", 0) {
            self.block(depth)
        } else {
            Ok(vec![nested(depth, |depth| self.statement(depth))?])
        }
    }

    fn statement(&mut self, depth: &mut DepthGuard) -> Result<Stmt, Failure> {
        if self.is_id("if") {
            self.i += 1;
            self.expect_p("(")?;
            let c = self.expr(depth)?;
            self.expect_p(")")?;
            let then = self.body(depth)?;
            let mut otherwise = None;
            if self.is_id("else") {
                self.i += 1;
                otherwise = Some(self.body(depth)?);
            }
            return Ok(Stmt::If { c, then, otherwise });
        }
        if self.is_id("foreach") {
            self.i += 1;
            self.expect_p("(")?;
            if self.is_id("var") {
                self.i += 1;
            } else {
                let Some(ty) = self.try_type(self.i, depth)? else {
                    return self.fail("expected a type");
                };
                self.i = ty.end;
            }
            let id = self.ident()?;
            if !self.is_id("in") {
                return self.fail("expected 'in'");
            }
            self.i += 1;
            let e = self.expr(depth)?;
            self.expect_p(")")?;
            let body = self.body(depth)?;
            return Ok(Stmt::Foreach { id, e, body });
        }
        if self.is_id("return") {
            self.i += 1;
            if self.is_p(";", 0) {
                self.i += 1;
                return Ok(Stmt::Return(None));
            }
            let e = self.expr(depth)?;
            self.expect_p(";")?;
            return Ok(Stmt::Return(Some(e)));
        }
        if self.is_id("var") && self.peek_id(1).is_some() && self.is_p("=", 2) {
            self.i += 1;
            let id = self.ident()?;
            self.i += 1;
            let e = self.expr(depth)?;
            self.expect_p(";")?;
            return Ok(Stmt::Var { id, e });
        }
        if self.peek_id(0).is_some_and(|v| !keyword(v)) {
            let ty = self.try_type(self.i, depth)?;
            if let Some(end) = ty.map(|ty| ty.end)
                && let Some(name) = self.toks.get(end).and_then(Token::id)
            {
                let after = self.toks.get(end + 1);
                if after.is_some_and(|t| t.is_punct("=") || t.is_punct(";")) {
                    self.i = end + 1;
                    let id = name.clone();
                    if self.is_p(";", 0) {
                        self.i += 1;
                        return Ok(Stmt::Var {
                            id,
                            e: Expr::Lit(Literal::Null),
                        });
                    }
                    self.i += 1;
                    let e = self.expr(depth)?;
                    self.expect_p(";")?;
                    return Ok(Stmt::Var { id, e });
                }
                if after.is_some_and(|t| t.is_punct("(")) {
                    // A local function: `void Add(bool enabled, …) { … }`.
                    let close = matching(self.toks, end + 1)?;
                    if self.toks.get(close + 1).is_some_and(|t| t.is_punct("{")) {
                        let id = name.clone();
                        let inner = self.toks.get(end + 2..close).unwrap_or_default();
                        let params: Rc<[Text]> =
                            param_list(inner)?.into_iter().map(|p| p.name).collect();
                        self.i = close + 1;
                        let body = Rc::new(Body::Block(self.block(depth)?));
                        return Ok(Stmt::Fn { id, params, body });
                    }
                }
            }
        }
        let e = self.expr(depth)?;
        self.expect_p(";")?;
        Ok(Stmt::Expr(e))
    }

    fn expr(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        nested(depth, |depth| self.expression(depth))
    }

    fn lambda_body(&mut self, depth: &mut DepthGuard) -> Result<Rc<Body>, Failure> {
        Ok(Rc::new(if self.is_p("{", 0) {
            Body::Block(self.block(depth)?)
        } else {
            Body::Expr(Box::new(self.expr(depth)?))
        }))
    }

    fn expression(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        // Lambdas: `x => …`, `(a, b) => …`, `() => …`.
        if self.peek_id(0).is_some() && self.is_p("=>", 1) {
            let p = self.ident()?;
            self.i += 1;
            let body = self.lambda_body(depth)?;
            return Ok(Expr::Lambda {
                params: [p].into(),
                body,
            });
        }
        if self.is_p("(", 0) {
            let close = matching(self.toks, self.i)?;
            if self.toks.get(close + 1).is_some_and(|t| t.is_punct("=>")) {
                let inner = self.toks.get(self.i + 1..close).unwrap_or_default();
                let params: Rc<[Text]> = inner.iter().filter_map(|t| t.id().cloned()).collect();
                let commas = inner.iter().filter(|t| t.is_punct(",")).count();
                if inner.iter().any(|t| t.id().is_none() && !t.is_punct(","))
                    || (!params.is_empty() && params.len() != commas + 1)
                {
                    return self.fail("typed lambda parameters");
                }
                self.i = close + 2;
                let body = self.lambda_body(depth)?;
                return Ok(Expr::Lambda { params, body });
            }
        }
        let lhs = self.conditional(depth)?;
        if self.is_p("=", 0) {
            self.i += 1;
            let e = self.expr(depth)?;
            return Ok(Expr::Assign {
                target: Box::new(lhs),
                e: Box::new(e),
            });
        }
        Ok(lhs)
    }

    fn conditional(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        let c = self.binary(0, depth)?;
        if !self.is_p("?", 0) {
            return Ok(c);
        }
        self.i += 1;
        let a = self.expr(depth)?;
        self.expect_p(":")?;
        let b = self.expr(depth)?;
        Ok(Expr::Cond {
            c: Box::new(c),
            a: Box::new(a),
            b: Box::new(b),
        })
    }

    fn binary(&mut self, level: usize, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        const LEVELS: [&[&str]; 7] = [
            &["??"],
            &["||"],
            &["&&"],
            &["==", "!="],
            &["<", ">", "<=", ">="],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        let Some(ops) = LEVELS.get(level) else {
            return self.unary(depth);
        };
        let mut l = self.binary(level + 1, depth)?;
        let mut links = 0;
        loop {
            let Some(op) = ops.iter().find(|op| self.is_p(op, 0)) else {
                return Ok(l);
            };
            // A long chain nests to the left, which evaluating it walks down.
            links += 1;
            if links > CHAIN {
                return Err(sb_js::jsre::JsError {
                    kind: sb_js::ErrorKind::RangeError,
                    message: "Maximum call stack size exceeded".to_owned(),
                }
                .into());
            }
            self.i += 1;
            l = Expr::Bin {
                op,
                l: Box::new(l),
                r: Box::new(self.binary(level + 1, depth)?),
            };
        }
    }

    fn unary(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        let op = self
            .peek(0)
            .and_then(Token::punct)
            .filter(|p| is(p, "!") || is(p, "-"));
        if let Some(op) = op {
            let op: Text = op.into();
            self.i += 1;
            let e = nested(depth, |depth| self.unary(depth))?;
            return Ok(Expr::Unary { op, e: Box::new(e) });
        }
        let primary = self.primary(depth)?;
        self.postfix(primary, depth)
    }

    /// Generic arguments before a call (`Empty<string>(`): skipped, the call ignores types.
    fn skip_generic_call(&mut self, depth: &mut DepthGuard) -> Result<(), Failure> {
        if !self.is_p("<", 0) {
            return Ok(());
        }
        let save = self.i;
        self.i += 1;
        loop {
            let Some(ty) = self.try_type(self.i, depth)? else {
                self.i = save;
                return Ok(());
            };
            self.i = ty.end;
            if self.is_p(",", 0) {
                self.i += 1;
                continue;
            }
            if self.is_p(">", 0) && self.is_p("(", 1) {
                self.i += 1;
                return Ok(());
            }
            self.i = save;
            return Ok(());
        }
    }

    fn postfix(&mut self, mut e: Expr, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        let mut links = 0;
        loop {
            links += 1;
            if links > CHAIN {
                return Err(sb_js::jsre::JsError {
                    kind: sb_js::ErrorKind::RangeError,
                    message: "Maximum call stack size exceeded".to_owned(),
                }
                .into());
            }
            if self.is_p(".", 0) {
                self.i += 1;
                e = Expr::Member {
                    obj: Box::new(e),
                    id: self.ident()?,
                };
                self.skip_generic_call(depth)?;
                continue;
            }
            if self.is_p("(", 0) {
                e = Expr::Call {
                    func: Box::new(e),
                    args: self.args(depth)?,
                };
                continue;
            }
            if self.is_p("[", 0) {
                return self.fail("indexing");
            }
            return Ok(e);
        }
    }

    fn args(&mut self, depth: &mut DepthGuard) -> Result<Vec<Expr>, Failure> {
        self.expect_p("(")?;
        let mut out = Vec::new();
        while !self.is_p(")", 0) {
            if self.peek_id(0).is_some() && self.is_p(":", 1) {
                return self.fail("named arguments");
            }
            out.push(self.expr(depth)?);
            if self.is_p(",", 0) {
                self.i += 1;
            } else if !self.is_p(")", 0) {
                return self.fail("expected ',' or ')'");
            }
        }
        self.i += 1;
        Ok(out)
    }

    fn items(&mut self, depth: &mut DepthGuard) -> Result<Vec<Expr>, Failure> {
        self.expect_p("{")?;
        let mut out = Vec::new();
        while !self.is_p("}", 0) {
            out.push(self.expr(depth)?);
            if self.is_p(",", 0) {
                self.i += 1;
            } else if !self.is_p("}", 0) {
                return self.fail("expected ',' or '}'");
            }
        }
        self.i += 1;
        Ok(out)
    }

    fn primary(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        let Some(t) = self.peek(0) else {
            return self.fail("unexpected end");
        };
        match &*t.0 {
            Kind::Str(v) | Kind::Chr(v) => {
                self.i += 1;
                Ok(Expr::Lit(Literal::Str(v.clone())))
            }
            Kind::Num(v) => {
                self.i += 1;
                Ok(Expr::Lit(Literal::Num(*v)))
            }
            Kind::Istr(parts) => {
                self.i += 1;
                let mut out = Vec::new();
                for part in parts {
                    out.push(match part {
                        Part::Text(text) => IstrPart::Text(text.clone()),
                        Part::Hole(hole) => {
                            let mut sub = Parser::new(hole, self.place.clone());
                            let e = sub.expr(depth)?;
                            if !sub.at_end() {
                                return sub.fail("unexpected token in an interpolation hole");
                            }
                            IstrPart::Expr(e)
                        }
                    });
                }
                Ok(Expr::Istr(out))
            }
            Kind::Punct(v) if is(v, "(") => {
                self.i += 1;
                let e = self.expr(depth)?;
                self.expect_p(")")?;
                Ok(e)
            }
            Kind::Punct(_) => self.fail("unexpected token"),
            Kind::Id(v) => {
                if is(v, "true") || is(v, "false") {
                    self.i += 1;
                    return Ok(Expr::Lit(Literal::Bool(is(v, "true"))));
                }
                if is(v, "null") {
                    self.i += 1;
                    return Ok(Expr::Lit(Literal::Null));
                }
                if is(v, "new") {
                    self.i += 1;
                    return self.creation(depth);
                }
                if keyword(v) {
                    return self.fail(&format!(
                        "'{}' in an expression",
                        String::from_utf16_lossy(v)
                    ));
                }
                self.i += 1;
                self.skip_generic_call(depth)?;
                Ok(Expr::Name(v.clone()))
            }
        }
    }

    /// What follows `new`.
    fn creation(&mut self, depth: &mut DepthGuard) -> Result<Expr, Failure> {
        if self.is_p("[", 0) {
            self.expect_p("[")?;
            self.expect_p("]")?;
            let items = self.items(depth)?;
            return Ok(Expr::New {
                ty: units("[]").into(),
                args: Vec::new(),
                items: Some(items),
            });
        }
        let mut ty = Vec::new();
        if !self.is_p("(", 0) {
            let Some(found) = self.try_type(self.i, depth)? else {
                return self.fail("expected a type after 'new'");
            };
            ty = found.text;
            self.i = found.end;
        }
        let args = if self.is_p("(", 0) {
            self.args(depth)?
        } else {
            Vec::new()
        };
        let items = if self.is_p("{", 0) {
            Some(self.items(depth)?)
        } else {
            None
        };
        Ok(Expr::New {
            ty: ty.into(),
            args,
            items,
        })
    }
}

/// How long a chain of binary or postfix operators may be.
const CHAIN: usize = 4000;

/// The index of the bracket closing the one at `open`.
pub(crate) fn matching(toks: &[Token], open: usize) -> Result<usize, Failure> {
    let first = toks.get(open).and_then(Token::punct).unwrap_or_default();
    let close = match () {
        () if is(first, "(") => ")",
        () if is(first, "{") => "}",
        () => "]",
    };
    let mut depth = 0_i64;
    for (j, t) in toks.iter().enumerate().skip(open) {
        let Some(v) = t.punct() else { continue };
        if v == first {
            depth += 1;
        } else if is(v, close) {
            depth -= 1;
            if depth == 0 {
                return Ok(j);
            }
        }
    }
    let head = units("unbalanced '");
    fail_parts(&[&head, first, &units("'")])
}

/// `String(t.v)` of a token that has one; an interpolated string has none.
fn value_text(t: &Token) -> Vec<u16> {
    match &*t.0 {
        Kind::Id(v) | Kind::Str(v) | Kind::Chr(v) | Kind::Punct(v) => v.to_vec(),
        Kind::Num(n) => units(&sb_js::number::number_to_string(*n)),
        Kind::Istr(_) => Vec::new(),
    }
}

/// `bool a = false, Action<StringBuilder> b` → names, types and default tokens.
fn param_list(toks: &[Token]) -> Result<Vec<Param>, Failure> {
    let mut out = Vec::new();
    let mut depth = 0_i64;
    let mut current: Vec<Token> = Vec::new();
    for t in toks {
        if ["<", "(", "["].iter().any(|p| t.is_punct(p)) {
            depth += 1;
        }
        if [">", ")", "]"].iter().any(|p| t.is_punct(p)) {
            depth -= 1;
        }
        if t.is_punct(",") && depth == 0 {
            flush(&mut current, &mut out)?;
            continue;
        }
        current.push(t.clone());
    }
    flush(&mut current, &mut out)?;
    Ok(out)
}

fn flush(current: &mut Vec<Token>, out: &mut Vec<Param>) -> Result<(), Failure> {
    if current.is_empty() {
        return Ok(());
    }
    let eq = current.iter().position(|t| t.is_punct("="));
    let head = current
        .get(..eq.unwrap_or(current.len()))
        .unwrap_or_default();
    let Some((at, name)) = head
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, t)| Some((at, t.id()?.clone())))
    else {
        return fail("a parameter without a name");
    };
    let ty = head.iter().take(at).flat_map(value_text).collect();
    let def = eq.map(|eq| current.get(eq + 1..).unwrap_or_default().to_vec());
    out.push(Param { name, ty, def });
    current.clear();
    Ok(())
}

/// Every method and constructor declared at type level, by name.
pub(crate) fn declarations(toks: &[Token]) -> Result<Vec<MethodDecl>, Failure> {
    const NOT_A_RETURN: [&str; 6] = ["new", "return", "throw", "else", "in", "case"];
    let mut out = Vec::new();
    let mut i = 1;
    while i + 1 < toks.len() {
        let at = i;
        i += 1;
        let (Some(t), Some(next), Some(prev)) = (toks.get(at), toks.get(at + 1), toks.get(at - 1))
        else {
            continue;
        };
        let Some(name) = t.id().filter(|v| !keyword(v)) else {
            continue;
        };
        if !next.is_punct("(") {
            continue;
        }
        let prev_ok = prev
            .id()
            .is_some_and(|v| !NOT_A_RETURN.iter().any(|k| is(v, k)))
            || prev.is_punct(">")
            || prev.is_punct("]");
        if !prev_ok {
            continue;
        }
        let close = matching(toks, at + 1)?;
        let Some(after) = toks
            .get(close + 1)
            .filter(|t| t.is_punct("{") || t.is_punct("=>"))
        else {
            continue;
        };
        let params = param_list(toks.get(at + 2..close).unwrap_or_default())?;
        let (body, end) = if after.is_punct("{") {
            let end = matching(toks, close + 1)?;
            (toks.get(close + 1..=end), end)
        } else {
            let mut end = close + 2;
            while toks.get(end).is_some_and(|t| !t.is_punct(";")) {
                end += 1;
            }
            (toks.get(close + 2..end.min(toks.len())), end)
        };
        out.push(MethodDecl {
            name: name.clone(),
            params,
            body: body.unwrap_or_default().to_vec(),
            expression_bodied: after.is_punct("=>"),
            parsed: None,
        });
        i = end + 1;
    }
    Ok(out)
}
