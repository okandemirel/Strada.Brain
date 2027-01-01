//! `glob(pattern, options)` of `glob` 11 over `path-scurry`: which paths come back, and in
//! which order, since a caller takes the first fifty.
//!
//! The original walks with callbacks, and what it finds comes back in the order its reads
//! finish. Here every read happens at once but its answer is queued, and the queue is run first
//! come, first served: the order the original has when its reads finish in the order they were
//! asked for.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use crate::dir::Kind;
use crate::unicode::{Form, normalize};
use crate::{ErrorKind, JsError};

use super::{Minimatch, Options, Part, Platform};

/// What is left out of a walk.
pub enum Ignore<'a> {
    Nothing,
    /// `ignore: [...]`.
    Patterns(&'a [&'a str]),
    /// `ignore: { ignored: f, childrenIgnored: f }`, asked with the full path.
    Paths(&'a dyn Fn(&str) -> bool),
}

/// The options the app passes.
pub struct Glob<'a> {
    pub cwd: &'a Path,
    /// Whose matching rules: the running system's, unless a caller says otherwise.
    pub platform: Platform,
    /// `absolute: true`.
    pub absolute: bool,
    pub nodir: bool,
    pub max_depth: Option<usize>,
    pub ignore: Ignore<'a>,
}

impl<'a> Glob<'a> {
    pub fn new(cwd: &'a Path) -> Self {
        Glob {
            cwd,
            platform: Platform::current(),
            absolute: false,
            nodir: false,
            max_depth: None,
            ignore: Ignore::Nothing,
        }
    }
}

// --- The tree of paths, after `path-scurry` ----------------------------------------------------

const TYPE: u16 = 15;
const UNKNOWN: u16 = 0;
const FIFO: u16 = 1;
const DIRECTORY: u16 = 4;
const FILE: u16 = 8;
const LINK: u16 = 10;
const READDIR_CALLED: u16 = 16;
const LSTAT_CALLED: u16 = 32;
const NOT_DIRECTORY: u16 = 64;
const MISSING: u16 = 128;
const NO_CHILDREN: u16 = NOT_DIRECTORY | MISSING;

type Id = usize;

#[derive(Default)]
struct Children {
    list: VecDeque<Id>,
    /// How many at the front were read from disk; the rest were only named by a pattern.
    provisional: usize,
}

struct Node {
    name: String,
    match_name: String,
    parent: Option<Id>,
    kind: u16,
    children: Option<Children>,
    depth: usize,
    /// The full path, made when first asked for and kept from then on: a later rename does not
    /// reach it. So which spelling a path has depends on what asked before the parent was listed.
    full: OnceCell<String>,
    /// The path relative to the walk's directory, held only for that directory and the ones
    /// above it, short of the root. Every other is made anew, from the names of the moment.
    held_relative: Option<String>,
}

fn file_type_bits(file_type: std::fs::FileType) -> u16 {
    if file_type.is_file() {
        FILE
    } else if file_type.is_dir() {
        DIRECTORY
    } else if file_type.is_symlink() {
        LINK
    } else {
        // Devices, sockets and pipes: all the walk asks is that they are no directory.
        FIFO
    }
}

struct Tree {
    nodes: Vec<Node>,
    nocase: bool,
    separator: char,
    cwd: Id,
}

impl Tree {
    fn match_name(&self, name: &str) -> String {
        if self.nocase {
            normalize(&name.to_lowercase(), Form::Nfkd)
        } else {
            normalize(name, Form::Nfkd)
        }
    }

    fn node(&self, id: Id) -> &Node {
        // Every id was handed out by `add`, and nothing is removed.
        &self.nodes[id]
    }

    fn node_mut(&mut self, id: Id) -> &mut Node {
        &mut self.nodes[id]
    }

    fn add(&mut self, name: &str, kind: u16, parent: Option<Id>) -> Id {
        let node = Node {
            name: name.to_owned(),
            match_name: self.match_name(name),
            parent,
            kind,
            children: None,
            depth: parent.map_or(0, |p| self.node(p).depth + 1),
            full: OnceCell::new(),
            held_relative: None,
        };
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// `name` under the path `base` of the node `parent`.
    fn join(&self, base: &str, parent: Id, name: &str) -> String {
        // The root already ends in a separator.
        if base.is_empty() || self.node(parent).parent.is_none() {
            format!("{base}{name}")
        } else {
            format!("{base}{}{name}", self.separator)
        }
    }

    /// `.fullpath()`.
    fn full(&self, id: Id) -> &str {
        let node = self.node(id);
        node.full.get_or_init(|| match node.parent {
            None => node.name.clone(),
            Some(parent) => self.join(self.full(parent), parent, &node.name),
        })
    }

    /// `.relative()`.
    fn relative(&self, id: Id) -> String {
        let node = self.node(id);
        match (&node.held_relative, node.parent) {
            (Some(held), _) => held.clone(),
            (None, None) => node.name.clone(),
            (None, Some(parent)) => self.join(&self.relative(parent), parent, &node.name),
        }
    }

    fn children(&mut self, id: Id) -> &mut Children {
        let node = self.node_mut(id);
        if node.children.is_none() {
            node.kind &= !READDIR_CALLED;
        }
        node.children.get_or_insert_default()
    }

    fn can_read(&self, id: Id) -> bool {
        let kind = self.node(id).kind;
        kind & NO_CHILDREN == 0 && matches!(kind & TYPE, UNKNOWN | DIRECTORY | LINK)
    }

    fn is_link(&self, id: Id) -> bool {
        self.node(id).kind & LINK == LINK
    }

    fn is_directory(&self, id: Id) -> bool {
        self.node(id).kind & TYPE == DIRECTORY
    }

    fn child(&mut self, id: Id, name: &str) -> Id {
        // `resolve` splits what it is given at either separator there.
        if cfg!(windows) && name.contains('\\') {
            return name
                .split(['/', '\\'])
                .fold(id, |at, part| self.child(at, part));
        }
        if name.is_empty() || name == "." {
            return id;
        }
        if name == ".." {
            return self.node(id).parent.unwrap_or(id);
        }
        let wanted = self.match_name(name);
        let held = self.node(id).children.iter().flat_map(|c| c.list.iter());
        if let Some(&found) = held.clone().find(|&&c| self.node(c).match_name == wanted) {
            return found;
        }
        let missing = if self.can_read(id) { UNKNOWN } else { MISSING };
        let child = self.add(name, missing, Some(id));
        // Under a directory whose path is made, a name a pattern gives gets its path at once.
        if let Some(full) = self.node(id).full.get() {
            let made = self.join(full, id, name);
            // The node is new: nothing has set it.
            let _ = self.node(child).full.set(made);
        }
        self.children(id).list.push_back(child);
        child
    }

    fn is_named(&self, id: Id, name: &str) -> bool {
        self.node(id).match_name == self.match_name(name)
    }

    fn read_entries(&mut self, id: Id) -> Vec<Id> {
        let children = self.children(id);
        children
            .list
            .iter()
            .take(children.provisional)
            .copied()
            .collect()
    }

    fn mark_missing(&mut self, id: Id) {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let node = self.node_mut(id);
            if node.kind & MISSING != 0 {
                continue;
            }
            node.kind = (node.kind | MISSING) & !TYPE;
            let children = self.children(id);
            children.provisional = 0;
            pending.extend(children.list.iter().copied());
        }
    }

    fn mark_not_directory(&mut self, id: Id) {
        let node = self.node_mut(id);
        if node.kind & NOT_DIRECTORY != 0 {
            return;
        }
        if node.kind & TYPE == DIRECTORY {
            node.kind &= !TYPE;
        }
        node.kind |= NOT_DIRECTORY;
        let children = self.children(id);
        children.provisional = 0;
        for child in children.list.clone() {
            self.mark_missing(child);
        }
    }

    /// Takes one directory entry into the children, ahead of the names a pattern put there.
    fn add_entry(&mut self, parent: Id, name: &str, kind: u16) {
        let wanted = self.match_name(name);
        let children = self.children(parent);
        // Only the names a pattern put there are left past the ones read, and they are few.
        let named: Vec<(usize, Id)> = children
            .list
            .iter()
            .copied()
            .enumerate()
            .skip(children.provisional)
            .collect();
        let known = named
            .into_iter()
            .find(|&(_, c)| self.node(c).match_name == wanted);
        match known {
            Some((at, child)) => {
                let node = self.node_mut(child);
                node.kind = (node.kind & !TYPE) | kind;
                if node.name != name {
                    self.rename(child, name);
                }
                let children = self.children(parent);
                if at != children.provisional {
                    children.list.remove(at);
                    children.list.push_front(child);
                }
                children.provisional += 1;
            }
            None => {
                let child = self.add(name, kind, Some(parent));
                if !matches!(kind, DIRECTORY | LINK | UNKNOWN) {
                    self.node_mut(child).kind |= NOT_DIRECTORY;
                }
                let children = self.children(parent);
                children.list.push_front(child);
                children.provisional += 1;
            }
        }
    }

    /// Gives a node the name the disk has. Its full path, if already made, keeps the old one.
    fn rename(&mut self, id: Id, name: &str) {
        name.clone_into(&mut self.node_mut(id).name);
    }

    fn read_directory(&mut self, id: Id) {
        let path = PathBuf::from(self.full(id));
        match crate::dir::read_dir_sorted(crate::path::named(&path)) {
            Ok(entries) => {
                for entry in entries {
                    let kind = match entry.kind {
                        Kind::File => FILE,
                        Kind::Directory => DIRECTORY,
                        Kind::Symlink => LINK,
                        Kind::Other => FIFO,
                    };
                    self.add_entry(id, &entry.name, kind);
                }
                self.node_mut(id).kind |= READDIR_CALLED;
                let children = self.children(id);
                let unread: Vec<Id> = children
                    .list
                    .iter()
                    .skip(children.provisional)
                    .copied()
                    .collect();
                for child in unread {
                    self.mark_missing(child);
                }
            }
            Err(error) => {
                use std::io::ErrorKind;
                match error.kind() {
                    ErrorKind::NotADirectory => self.mark_not_directory(id),
                    ErrorKind::NotFound => self.mark_missing(id),
                    // EPERM counts as not a directory; EACCES does not.
                    _ if error.raw_os_error() == Some(1) && cfg!(unix) => {
                        self.mark_not_directory(id)
                    }
                    _ => {}
                }
                self.children(id).provisional = 0;
            }
        }
    }

    /// The answer of an `lstat` already asked: whether the node was thought to exist is
    /// decided by who asks, and a listing of its parent since then does not stop it.
    fn lstat(&mut self, id: Id) -> bool {
        match std::fs::symlink_metadata(crate::path::named(&self.full(id))) {
            Ok(metadata) => {
                let kind = file_type_bits(metadata.file_type());
                let node = self.node_mut(id);
                node.kind = (node.kind & !TYPE) | kind | LSTAT_CALLED;
                if !matches!(kind, UNKNOWN | DIRECTORY | LINK) {
                    node.kind |= NOT_DIRECTORY;
                }
                true
            }
            Err(error) => {
                use std::io::ErrorKind;
                match error.kind() {
                    ErrorKind::NotADirectory => {
                        if let Some(parent) = self.node(id).parent {
                            self.mark_not_directory(parent);
                        }
                    }
                    ErrorKind::NotFound => self.mark_missing(id),
                    _ => {}
                }
                false
            }
        }
    }
}

// --- Patterns ----------------------------------------------------------------------------------

struct Alternative {
    parts: Vec<Part>,
    globs: Vec<String>,
    absolute: bool,
}

/// Where a walk stands in one alternative.
#[derive(Clone, Copy)]
struct At {
    alternative: usize,
    index: usize,
}

struct Patterns {
    alternatives: Vec<Alternative>,
    /// `#followGlobstar`, one per place: the original keeps it on an object that every branch of
    /// the walk shares, so the first link to use it uses it up for all of them.
    follow: HashSet<(usize, usize)>,
}

impl Alternative {
    /// `new Pattern(...)`: an absolute pattern's root becomes its first part.
    fn new(mut parts: Vec<Part>, mut globs: Vec<String>, platform: Platform) -> Option<Self> {
        if parts.is_empty() || globs.len() != parts.len() {
            return None;
        }
        let literal = |p: &Part| match p {
            Part::Literal(s) => Some(s.clone()),
            _ => None,
        };
        let drive = platform == Platform::Win32
            && parts.len() > 1
            && parts
                .first()
                .and_then(literal)
                .is_some_and(|p| matches!(p.as_bytes(), [c, b':'] if c.is_ascii_alphabetic()));
        let absolute = drive
            || (parts.len() > 1 && matches!(parts.first(), Some(Part::Literal(s)) if s.is_empty()));
        if absolute {
            let root = format!("{}/", parts.first().and_then(literal).unwrap_or_default());
            if matches!(parts.get(1), Some(Part::Literal(s)) if s.is_empty()) {
                parts.remove(1);
                globs.remove(1);
            }
            if let Some(first) = parts.first_mut() {
                *first = Part::Literal(root);
            }
            if let Some(first) = globs.first_mut() {
                first.push('/');
            }
        }
        Some(Alternative {
            parts,
            globs,
            absolute,
        })
    }

    fn glob_string(&self, index: usize) -> String {
        if index == 0 && self.absolute {
            let mut out = self.globs.first().cloned().unwrap_or_default();
            out.push_str(&self.globs.get(1..).unwrap_or_default().join("/"));
            out
        } else {
            self.globs.get(index..).unwrap_or_default().join("/")
        }
    }
}

impl Patterns {
    fn part(&self, at: At) -> Option<&Part> {
        self.alternatives.get(at.alternative)?.parts.get(at.index)
    }

    fn rest(&self, at: At) -> Option<At> {
        let next = At {
            index: at.index + 1,
            ..at
        };
        self.part(next).map(|_| next)
    }

    fn literal(&self, at: At) -> Option<&str> {
        match self.part(at) {
            Some(Part::Literal(s)) => Some(s),
            _ => None,
        }
    }

    fn is_globstar(&self, at: At) -> bool {
        matches!(self.part(at), Some(Part::GlobStar))
    }

    fn glob_string(&self, at: At) -> String {
        self.alternatives
            .get(at.alternative)
            .map_or_else(String::new, |a| a.glob_string(at.index))
    }

    fn absolute(&self, at: At) -> bool {
        self.alternatives
            .get(at.alternative)
            .is_some_and(|a| a.absolute)
    }

    fn check_follow(&self, at: At) -> bool {
        at.index != 0 && self.is_globstar(at) && !self.follow.contains(&(at.alternative, at.index))
    }

    fn mark_follow(&mut self, at: At) -> bool {
        self.check_follow(at) && self.follow.insert((at.alternative, at.index))
    }
}

// --- What one level of the walk has found ------------------------------------------------------

/// A `Map` that keeps the order keys came in.
struct Ordered<V> {
    keys: Vec<(Id, V)>,
    at: HashMap<Id, usize>,
}

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Ordered {
            keys: Vec::new(),
            at: HashMap::new(),
        }
    }
}

impl<V> Ordered<V> {
    fn get_mut(&mut self, key: Id) -> Option<&mut V> {
        let at = *self.at.get(&key)?;
        self.keys.get_mut(at).map(|(_, v)| v)
    }

    fn insert(&mut self, key: Id, value: V) {
        self.at.insert(key, self.keys.len());
        self.keys.push((key, value));
    }
}

/// What `**` and the other parts have already been walked for, by path. The original copies the
/// map and not the sets in it, so a child's addition to a path its parent knows is seen by all.
type Walked = HashMap<String, Rc<RefCell<HashSet<String>>>>;

#[derive(Default)]
struct Processor {
    walked: Walked,
    matches: Ordered<(bool, bool)>,
    subwalks: Ordered<Vec<At>>,
}

impl Processor {
    fn child(&self) -> Processor {
        Processor {
            walked: self.walked.clone(),
            ..Processor::default()
        }
    }
}

// --- The walk ----------------------------------------------------------------------------------

enum Task {
    /// The answer of a `readdir`: every walk that waited for it.
    Read(Id),
    /// The answer of an `lstat` a match waited for.
    Stat {
        node: Id,
        absolute: bool,
        if_directory: bool,
    },
}

enum Ignored<'a> {
    Nothing,
    Patterns(Box<IgnoreLists>),
    Paths(&'a dyn Fn(&str) -> bool),
}

#[derive(Default)]
struct IgnoreLists {
    relative: Vec<Minimatch>,
    absolute: Vec<Minimatch>,
    relative_children: Vec<Minimatch>,
    absolute_children: Vec<Minimatch>,
}

struct Walker<'a> {
    tree: Tree,
    patterns: Patterns,
    ignore: Ignored<'a>,
    absolute: bool,
    nodir: bool,
    max_depth: usize,
    tasks: VecDeque<Task>,
    /// Matches that need no more reading, emitted before the next answer is looked at.
    ready: VecDeque<(Id, bool)>,
    /// Walks waiting for a directory, in the order they asked.
    waiting: HashMap<Id, Vec<Processor>>,
    /// The nodes already given, which count as ignored from then on.
    seen: HashSet<Id>,
    /// The paths already given: two nodes can spell one.
    emitted: HashSet<String>,
    out: Vec<String>,
}

impl Walker<'_> {
    /// `relative() || "."`.
    fn relative_of(&self, id: Id) -> String {
        let relative = self.tree.relative(id);
        if relative.is_empty() {
            ".".to_owned()
        } else {
            relative
        }
    }

    /// The full path is asked for before anything is matched, and so is made here if not yet.
    fn ignored(&self, id: Id) -> bool {
        if self.seen.contains(&id) {
            return true;
        }
        match &self.ignore {
            Ignored::Nothing => false,
            Ignored::Paths(outside) => outside(self.tree.full(id)),
            Ignored::Patterns(lists) => {
                let full = self.tree.full(id);
                let relative = self.relative_of(id);
                let either =
                    |m: &Minimatch, path: &str| m.matches(path) || m.matches(&format!("{path}/"));
                lists.relative.iter().any(|m| either(m, &relative))
                    || lists.absolute.iter().any(|m| either(m, full))
            }
        }
    }

    fn children_ignored(&self, id: Id) -> bool {
        match &self.ignore {
            Ignored::Nothing => false,
            Ignored::Paths(outside) => outside(self.tree.full(id)),
            Ignored::Patterns(lists) => {
                let full = format!("{}/", self.tree.full(id));
                let relative = format!("{}/", self.relative_of(id));
                lists.relative_children.iter().any(|m| m.matches(&relative))
                    || lists.absolute_children.iter().any(|m| m.matches(&full))
            }
        }
    }

    fn passes(&self, id: Id, if_directory: bool) -> bool {
        self.tree.node(id).depth <= self.max_depth
            && (!if_directory || self.tree.can_read(id))
            && (!self.nodir || !self.tree.is_directory(id))
            && !self.ignored(id)
    }

    fn start_match(&mut self, node: Id, absolute: bool, if_directory: bool) {
        if if_directory && self.nodir {
            return;
        }
        if self.tree.node(node).kind & TYPE == UNKNOWN {
            if self.tree.node(node).kind & MISSING == 0 {
                self.tasks.push_back(Task::Stat {
                    node,
                    absolute,
                    if_directory,
                });
            }
        } else if self.passes(node, if_directory) {
            self.ready.push_back((node, absolute));
        }
    }

    fn emit(&mut self, node: Id, absolute: bool) {
        if self.ignored(node) {
            return;
        }
        self.seen.insert(node);
        let text = if self.absolute || absolute {
            self.tree.full(node).to_owned()
        } else {
            self.relative_of(node)
        };
        if self.emitted.insert(text.clone()) {
            self.out.push(text);
        }
    }

    fn start_matches(&mut self, matches: &Ordered<(bool, bool)>) {
        for &(node, (absolute, if_directory)) in &matches.keys {
            if !self.ignored(node) {
                self.start_match(node, absolute, if_directory);
            }
        }
    }

    fn add_match(found: &mut Processor, node: Id, absolute: bool, if_directory: bool) {
        match found.matches.get_mut(node) {
            Some(held) => {
                held.0 &= absolute;
                held.1 &= if_directory;
            }
            None => found.matches.insert(node, (absolute, if_directory)),
        }
    }

    fn add_subwalk(&self, found: &mut Processor, node: Id, at: At) {
        if !self.tree.can_read(node) {
            return;
        }
        let glob = self.patterns.glob_string(at);
        match found.subwalks.get_mut(node) {
            Some(held) => {
                if !held.iter().any(|&h| self.patterns.glob_string(h) == glob) {
                    held.push(at);
                }
            }
            None => found.subwalks.insert(node, vec![at]),
        }
    }

    fn has_walked(&self, found: &Processor, node: Id, at: At) -> bool {
        found
            .walked
            .get(self.tree.full(node))
            .is_some_and(|set| set.borrow().contains(&self.patterns.glob_string(at)))
    }

    fn store_walked(&self, found: &mut Processor, node: Id, at: At) {
        found
            .walked
            .entry(self.tree.full(node).to_owned())
            .or_default()
            .borrow_mut()
            .insert(self.patterns.glob_string(at));
    }

    /// `processPatterns`: what the patterns say about a directory before it is read.
    fn process(&mut self, found: &mut Processor, target: Id, patterns: &[At]) {
        for &start in patterns {
            let mut node = target;
            let mut at = start;
            self.store_walked(found, node, at);
            let absolute = self.patterns.absolute(at);
            if absolute && at.index == 0 {
                // The root part: "/" on POSIX.
                node = 0;
                match self.patterns.rest(at) {
                    Some(rest) => at = rest,
                    None => {
                        Self::add_match(found, node, true, false);
                        continue;
                    }
                }
            }
            if self.tree.node(node).kind & MISSING != 0 {
                continue;
            }
            let mut changed = false;
            while let Some(name) = self.patterns.literal(at).map(str::to_owned)
                && let Some(rest) = self.patterns.rest(at)
            {
                node = self.tree.child(node, &name);
                at = rest;
                changed = true;
            }
            if changed {
                if self.has_walked(found, node, at) {
                    continue;
                }
                self.store_walked(found, node, at);
            }
            if let Some(name) = self.patterns.literal(at).map(str::to_owned) {
                let if_directory = matches!(name.as_str(), ".." | "" | ".");
                let last = self.tree.child(node, &name);
                Self::add_match(found, last, absolute, if_directory);
            } else if self.patterns.is_globstar(at) {
                if !self.tree.is_link(node) || self.patterns.check_follow(at) {
                    self.add_subwalk(found, node, at);
                }
                let rest = self.patterns.rest(at);
                let next = rest.and_then(|r| self.patterns.literal(r));
                let after = rest.and_then(|r| self.patterns.rest(r));
                let ends = matches!(next, Some("" | ".")) && after.is_none();
                if rest.is_none() || ends {
                    let dot = matches!(next, Some("" | "."));
                    Self::add_match(found, node, absolute, dot);
                } else if next == Some("..") {
                    let parent = self.tree.node(node).parent.unwrap_or(node);
                    match after {
                        None => Self::add_match(found, parent, absolute, true),
                        Some(after) => {
                            if !self.has_walked(found, parent, after) {
                                self.add_subwalk(found, parent, after);
                            }
                        }
                    }
                }
            } else if self.patterns.part(at).is_some() {
                self.add_subwalk(found, node, at);
            }
        }
    }

    /// `walkCB2`.
    fn walk(&mut self, target: Id, patterns: &[At], mut found: Processor, depth: usize) {
        if self.children_ignored(target) {
            return;
        }
        self.process(&mut found, target, patterns);
        self.start_matches(&found.matches);
        // Which targets can be read is settled before the first of them is walked.
        let targets: Vec<(Id, Vec<At>)> = std::mem::take(&mut found.subwalks.keys)
            .into_iter()
            .filter(|&(id, _)| self.tree.can_read(id))
            .collect();
        for (id, patterns) in targets {
            if self.tree.node(id).depth >= self.max_depth {
                continue;
            }
            let mut waiter = found.child();
            waiter.subwalks.insert(id, patterns);
            if self.tree.node(id).kind & READDIR_CALLED != 0 {
                let entries = self.tree.read_entries(id);
                self.walk_entries(id, &entries, waiter, depth + 1);
            } else {
                let waiting = self.waiting.entry(id).or_default();
                if waiting.is_empty() {
                    self.tasks.push_back(Task::Read(id));
                }
                waiting.push(waiter);
            }
        }
    }

    /// `walkCB3`: what the entries of a directory do to the patterns waiting on it.
    fn walk_entries(&mut self, parent: Id, entries: &[Id], mut found: Processor, depth: usize) {
        let patterns = found
            .subwalks
            .get_mut(parent)
            .map(|p| p.clone())
            .unwrap_or_default();
        let mut results = found.child();
        for &entry in entries {
            for &at in &patterns {
                let absolute = self.patterns.absolute(at);
                match self.patterns.part(at) {
                    Some(Part::GlobStar) => self.test_globstar(&mut results, entry, at, absolute),
                    Some(Part::Literal(_)) => self.test_literal(&mut results, entry, at, absolute),
                    Some(Part::Magic(_)) => self.test_magic(&mut results, entry, at, absolute),
                    None => {}
                }
            }
        }
        self.start_matches(&results.matches);
        let subwalks: Vec<(Id, Vec<At>)> = std::mem::take(&mut results.subwalks.keys)
            .into_iter()
            .filter(|&(id, _)| self.tree.can_read(id))
            .collect();
        // A directory read earlier is walked from here; the depth of the tree bounds this.
        for (node, patterns) in subwalks {
            if depth < MAX_NESTING {
                self.walk(node, &patterns, results.child(), depth + 1);
            }
        }
    }

    fn test_globstar(&mut self, found: &mut Processor, entry: Id, at: At, absolute: bool) {
        let rest = self.patterns.rest(at);
        if !self.tree.node(entry).name.starts_with('.') {
            if rest.is_none() {
                Self::add_match(found, entry, absolute, false);
            }
            if self.tree.can_read(entry) {
                if !self.tree.is_link(entry) {
                    self.add_subwalk(found, entry, at);
                } else if let Some(rest) = rest
                    && self.patterns.check_follow(at)
                {
                    self.add_subwalk(found, entry, rest);
                } else if self.patterns.mark_follow(at) {
                    self.add_subwalk(found, entry, at);
                }
            }
        }
        let Some(rest) = rest else {
            return;
        };
        match self.patterns.part(rest) {
            Some(Part::Literal(name)) if name == ".." => {
                let parent = self.tree.node(entry).parent.unwrap_or(entry);
                self.add_subwalk(found, parent, rest);
            }
            Some(Part::Literal(name)) if !name.is_empty() && name != "." => {
                self.test_literal(found, entry, rest, absolute);
            }
            Some(Part::Magic(_)) => self.test_magic(found, entry, rest, absolute),
            _ => {}
        }
    }

    fn take(&self, found: &mut Processor, entry: Id, at: At, absolute: bool) {
        match self.patterns.rest(at) {
            None => Self::add_match(found, entry, absolute, false),
            Some(rest) => self.add_subwalk(found, entry, rest),
        }
    }

    fn test_magic(&self, found: &mut Processor, entry: Id, at: At, absolute: bool) {
        if let Some(Part::Magic(magic)) = self.patterns.part(at)
            && magic.test(&self.tree.node(entry).name)
        {
            self.take(found, entry, at, absolute);
        }
    }

    fn test_literal(&self, found: &mut Processor, entry: Id, at: At, absolute: bool) {
        if let Some(name) = self.patterns.literal(at)
            && self.tree.is_named(entry, name)
        {
            self.take(found, entry, at, absolute);
        }
    }

    fn run(&mut self) {
        loop {
            while let Some((node, absolute)) = self.ready.pop_front() {
                self.emit(node, absolute);
            }
            match self.tasks.pop_front() {
                None => break,
                Some(Task::Stat {
                    node,
                    absolute,
                    if_directory,
                }) => {
                    if self.tree.lstat(node) && self.passes(node, if_directory) {
                        self.ready.push_back((node, absolute));
                    }
                }
                Some(Task::Read(id)) => {
                    // Asked when it could be read; what the parent's listing has said of it
                    // since does not take the answer away.
                    self.tree.read_directory(id);
                    let waiting = self.waiting.remove(&id).unwrap_or_default();
                    let entries = self.tree.read_entries(id);
                    for found in waiting {
                        self.walk_entries(id, &entries, found, 0);
                    }
                }
            }
        }
    }
}

/// How deep one chain of already-read directories may go before the walk stops following it.
const MAX_NESTING: usize = 512;

fn nobrace_options(platform: Platform, nocase_magic_only: bool, dot: bool) -> Options {
    Options {
        nobrace: false,
        nocase: platform.nocase(),
        dot,
        nocase_magic_only,
        optimization_level: 2,
        platform,
    }
}

fn ignore_lists(patterns: &[&str], platform: Platform) -> Result<IgnoreLists, JsError> {
    let options = nobrace_options(platform, false, true);
    let mut lists = IgnoreLists::default();
    for ignored in patterns {
        let matcher = Minimatch::new(ignored, options)?;
        for (parts, globs) in matcher.set().iter().zip(matcher.glob_parts()) {
            let dots = parts
                .iter()
                .zip(globs)
                .take_while(|(p, g)| matches!(p, Part::Literal(s) if s == ".") && *g == ".")
                .count();
            let alternative = Alternative::new(
                parts.get(dots..).unwrap_or_default().to_vec(),
                globs.get(dots..).unwrap_or_default().to_vec(),
                platform,
            )
            .ok_or_else(|| type_error("empty pattern list".to_owned()))?;
            let again = Minimatch::new(&alternative.glob_string(0), options)?;
            let children = alternative.globs.last().is_some_and(|g| g == "**");
            if alternative.absolute {
                if children {
                    lists.absolute_children.push(again.clone());
                }
                lists.absolute.push(again);
            } else {
                if children {
                    lists.relative_children.push(again.clone());
                }
                lists.relative.push(again);
            }
        }
    }
    Ok(lists)
}

fn type_error(message: String) -> JsError {
    JsError {
        kind: ErrorKind::TypeError,
        message,
    }
}

/// The tree with the walk's directory in it, its ancestors named from it as `..`.
fn tree_at(cwd: &Path, nocase: bool) -> Result<Tree, JsError> {
    let cwd = std::path::absolute(cwd).map_err(|e| type_error(e.to_string()))?;
    let mut root = String::new();
    let mut parts: Vec<String> = Vec::new();
    for component in cwd.components() {
        match component {
            Component::Prefix(prefix) => {
                root.push_str(&prefix.as_os_str().to_string_lossy().to_uppercase());
            }
            Component::RootDir => root.push(std::path::MAIN_SEPARATOR),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
        }
    }
    let mut tree = Tree {
        nodes: Vec::new(),
        nocase,
        separator: std::path::MAIN_SEPARATOR,
        cwd: 0,
    };
    let mut node = tree.add(&root, DIRECTORY, None);
    let count = parts.len();
    for (i, part) in parts.iter().enumerate() {
        let child = tree.add(part, UNKNOWN, Some(node));
        tree.node_mut(child).held_relative =
            Some(vec![".."; count - 1 - i].join(std::path::MAIN_SEPARATOR_STR));
        tree.children(node).list.push_back(child);
        node = child;
    }
    tree.cwd = node;
    Ok(tree)
}

/// `await glob(patterns, options)`. It reads the file system on the calling thread: an async
/// caller runs it as blocking work.
pub fn glob(patterns: &[&str], options: &Glob<'_>) -> Result<Vec<String>, JsError> {
    let platform = options.platform;
    let matching = nobrace_options(platform, platform.nocase(), false);
    let mut alternatives = Vec::new();
    for pattern in patterns {
        let matcher = Minimatch::new(pattern, matching)?;
        for (parts, globs) in matcher.set().iter().zip(matcher.glob_parts()) {
            let alternative = Alternative::new(parts.clone(), globs.clone(), platform)
                .ok_or_else(|| type_error("empty pattern list".to_owned()))?;
            alternatives.push(alternative);
        }
    }
    let ignore = match options.ignore {
        Ignore::Nothing => Ignored::Nothing,
        Ignore::Patterns(list) => Ignored::Patterns(Box::new(ignore_lists(list, platform)?)),
        Ignore::Paths(outside) => Ignored::Paths(outside),
    };
    let mut tree = tree_at(options.cwd, platform.nocase())?;
    let cwd = tree.cwd;
    if tree.node(cwd).kind & TYPE == UNKNOWN {
        tree.lstat(cwd);
    }
    let start: Vec<At> = (0..alternatives.len())
        .map(|alternative| At {
            alternative,
            index: 0,
        })
        .collect();
    // The depth is counted from the root of the file system.
    let max_depth = match options.max_depth {
        Some(depth) => depth + tree.node(cwd).depth,
        None => usize::MAX,
    };
    let mut walker = Walker {
        tree,
        patterns: Patterns {
            alternatives,
            follow: HashSet::new(),
        },
        ignore,
        absolute: options.absolute,
        nodir: options.nodir,
        max_depth,
        tasks: VecDeque::new(),
        ready: VecDeque::new(),
        waiting: HashMap::new(),
        seen: HashSet::new(),
        emitted: HashSet::new(),
        out: Vec::new(),
    };
    walker.walk(cwd, &start, Processor::default(), 0);
    walker.run();
    Ok(walker.out)
}
