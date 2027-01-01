//! What flows where in one file, as the walk of `wall_clock_assertions_taint` records it, and the
//! reading of which values come from a clock.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub(super) type Id = usize;

pub(super) enum Node {
    Clock,
    Any(Vec<Id>),
    Var(usize),
    Member(Id, String),
    Struct(Vec<(String, Id)>, Option<Id>),
    /// A call of a plain name: its arguments, and what functions of that name return.
    Call(String, Vec<Id>),
    /// A call of a name the scope holds: what the closure it is declared from returns.
    CallVar(usize, Vec<Id>),
    /// A closure: what it returns, and every node of its body.
    Closure(Vec<Id>, Range<Id>),
    /// Every node walked in a stretch of the source.
    Body(Range<Id>),
    /// `.await`, `?`, `&`, parentheses: the same value.
    Same(Id),
    /// `x.clone()`, `Arc::clone(&x)`: the same value, and a handle on the same object.
    Shared(Id),
}

#[derive(Default)]
pub(super) struct Symbol {
    /// What it is declared from.
    pub(super) init: Vec<Id>,
    /// `let R { key, .. } = init`.
    pub(super) field_of: Option<(Id, String)>,
    /// The value of `let x = <init>`, for aliases and `property_of`.
    pub(super) declared: Option<Id>,
    pub(super) writes: Vec<Id>,
    pub(super) keyed: BTreeMap<String, Vec<Id>>,
}

/// An `assert!` found: its sides, where it is and whether it is test code.
pub(super) struct Assertion {
    pub(super) left: Vec<Id>,
    pub(super) right: Vec<Id>,
    pub(super) line: usize,
    pub(super) range: Range<usize>,
}

#[derive(Default)]
pub(super) struct Program {
    pub(super) nodes: Vec<Node>,
    pub(super) symbols: Vec<Symbol>,
    pub(super) returns: BTreeMap<String, Vec<Id>>,
    pub(super) assertions: Vec<Assertion>,
}

impl Program {
    pub(super) fn node(&mut self, node: Node) -> Id {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// What the closure a name is declared from returns; `None` when it is declared from none.
    fn closure_returns(&self, symbol: usize) -> Option<&[Id]> {
        let mut id = self.symbols.get(symbol)?.declared?;
        loop {
            match self.nodes.get(id)? {
                Node::Same(inner) => id = *inner,
                Node::Closure(returned, _) => return Some(returned),
                _ => return None,
            }
        }
    }
}

/// Taint reading for one program; every answer is kept per node or symbol.
pub(super) struct Analysis<'a> {
    program: &'a Program,
    nodes: Vec<Option<bool>>,
    symbols: Vec<Option<bool>>,
}

impl<'a> Analysis<'a> {
    pub(super) fn new(program: &'a Program) -> Self {
        Analysis {
            program,
            nodes: vec![None; program.nodes.len()],
            symbols: vec![None; program.symbols.len()],
        }
    }

    pub(super) fn any(&mut self, ids: &[Id]) -> bool {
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
            Node::Same(inner) | Node::Shared(inner) => self.property_of(*inner, key, seen),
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
            Node::Call(..) | Node::CallVar(..) => {
                let returned = match program.nodes.get(holder)? {
                    Node::Call(name, _) => program.returns.get(name)?,
                    Node::CallVar(symbol, _) => program.closure_returns(*symbol)?,
                    _ => return None,
                };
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
            Some(Node::Same(inner) | Node::Shared(inner)) => self.tainted(*inner),
            Some(Node::CallVar(symbol, args)) => {
                let returned = program.closure_returns(*symbol).unwrap_or_default();
                self.any(returned) | self.any(args)
            }
            Some(Node::Closure(_, body) | Node::Body(body)) => {
                let all: Vec<Id> = body.clone().collect();
                self.any(&all)
            }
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
