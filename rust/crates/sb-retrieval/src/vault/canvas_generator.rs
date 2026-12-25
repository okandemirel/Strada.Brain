//! `vault/canvas-generator.ts`: the index drawn as a JSON Canvas.

use std::collections::{HashMap, HashSet};

use hashlink::LinkedHashMap;
use sb_contracts::vault::vault_interface::{VaultEdge, VaultFile, VaultSymbol, VaultWikilink};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{Regex, cmp16, to_lower_case};

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasNode {
    pub id: String,
    /// `"text"` or `"file"`.
    pub node_type: &'static str,
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Absent, a colour, or what a plain object holds under an inherited name.
    pub color: Option<Value>,
    pub file: String,
    pub kind: String,
    /// The share of the most connections, 0 to 1.
    pub weight: f64,
    pub group: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasEdge {
    pub id: String,
    pub from_node: String,
    pub to_node: String,
    pub from_side: &'static str,
    pub to_side: &'static str,
    pub color: Option<Value>,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Canvas {
    pub nodes: Vec<CanvasNode>,
    pub edges: Vec<CanvasEdge>,
}

impl CanvasNode {
    /// The object in the order the original writes its members.
    pub fn to_value(&self) -> Value {
        let mut o = Object::new();
        o.insert("id", self.id.as_str());
        o.insert("type", self.node_type);
        o.insert("text", self.text.as_str());
        o.insert("x", self.x);
        o.insert("y", self.y);
        o.insert("width", self.width);
        o.insert("height", self.height);
        if let Some(color) = &self.color {
            o.insert("color", color.clone());
        }
        o.insert("file", self.file.as_str());
        o.insert("kind", self.kind.as_str());
        o.insert("weight", self.weight);
        o.insert("group", self.group.as_str());
        Value::Object(o)
    }
}

impl CanvasEdge {
    pub fn to_value(&self) -> Value {
        let mut o = Object::new();
        o.insert("id", self.id.as_str());
        o.insert("fromNode", self.from_node.as_str());
        o.insert("toNode", self.to_node.as_str());
        o.insert("fromSide", self.from_side);
        o.insert("toSide", self.to_side);
        if let Some(color) = &self.color {
            o.insert("color", color.clone());
        }
        o.insert("label", self.label.as_str());
        Value::Object(o)
    }
}

impl Canvas {
    pub fn to_value(&self) -> Value {
        let mut o = Object::new();
        o.insert(
            "nodes",
            self.nodes
                .iter()
                .map(CanvasNode::to_value)
                .collect::<Vec<_>>(),
        );
        o.insert(
            "edges",
            self.edges
                .iter()
                .map(CanvasEdge::to_value)
                .collect::<Vec<_>>(),
        );
        Value::Object(o)
    }
}

/// What `table[key]` finds on a plain object that does not have `key` of its own.
enum Looked {
    Own(&'static str),
    /// A function of `Object.prototype`, which `JSON.stringify` leaves out.
    Function,
    /// `__proto__`, which it writes as `{}`.
    Prototype,
    Missing,
}

impl Looked {
    fn value(&self) -> Option<Value> {
        match self {
            Looked::Own(color) => Some(Value::from(*color)),
            Looked::Prototype => Some(Value::Object(Object::new())),
            Looked::Function | Looked::Missing => None,
        }
    }
}

const INHERITED: [&str; 11] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];

fn look(table: &[(&str, &'static str)], key: &str) -> Looked {
    if let Some((_, color)) = table.iter().find(|(k, _)| *k == key) {
        return Looked::Own(color);
    }
    match key {
        "__proto__" => Looked::Prototype,
        _ if INHERITED.contains(&key) => Looked::Function,
        _ => Looked::Missing,
    }
}

const LANG_COLORS: [(&str, &str); 6] = [
    ("csharp", "#6A5ACD"),
    ("typescript", "#3178C6"),
    ("markdown", "#10B981"),
    ("json", "#F59E0B"),
    ("hlsl", "#EC4899"),
    ("unknown", "#6B7280"),
];

/// For dark themes. The order is that of the folder palette.
const PASTEL_LANG_COLORS: [(&str, &str); 6] = [
    ("csharp", "#8B7AB8"),
    ("typescript", "#5B8DB8"),
    ("markdown", "#7AB88B"),
    ("json", "#B8A87A"),
    ("hlsl", "#B87A9B"),
    ("unknown", "#888888"),
];

const EDGE_KIND_COLORS: [(&str, &str); 7] = [
    ("calls", "#6B7280"),
    ("references", "#9CA3AF"),
    ("inherits", "#6A5ACD"),
    ("implements", "#3178C6"),
    ("imports", "#F59E0B"),
    ("embeds", "#10B981"),
    ("wikilink", "#10B981"),
];

/// Always right to left, so that the file is the same from run to run.
const EDGE_FROM_SIDE: &str = "right";
const EDGE_TO_SIDE: &str = "left";

/// Width and height by the number of connections.
fn node_size(connections: f64) -> (f64, f64) {
    if connections >= 20.0 {
        (280.0, 80.0)
    } else if connections >= 10.0 {
        (240.0, 70.0)
    } else if connections >= 5.0 {
        (200.0, 60.0)
    } else if connections >= 2.0 {
        (180.0, 50.0)
    } else {
        (160.0, 40.0)
    }
}

/// The folder of a path, `/` for none.
fn folder(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.to_owned(),
        _ => "/".to_owned(),
    }
}

#[derive(Default)]
struct Counts<'a>(HashMap<&'a str, f64>);

impl<'a> Counts<'a> {
    fn count(&mut self, id: &'a str) {
        *self.0.entry(id).or_insert(0.0) += 1.0;
    }

    fn of(&self, id: &str) -> f64 {
        self.0.get(id).copied().unwrap_or(0.0)
    }

    fn max(&self) -> f64 {
        self.0.values().fold(1.0, |a, b| a.max(*b))
    }

    fn wikilinks(&mut self, wikilinks: &'a [VaultWikilink]) {
        for w in wikilinks.iter().filter(|w| w.resolved) {
            self.count(&w.from_note);
            self.count(&w.target);
        }
    }
}

/// `buildCanvas`: a graph of symbols, or of files once there are more than 500 symbols.
pub fn build_canvas(
    symbols: &[VaultSymbol],
    edges: &[VaultEdge],
    files: &[VaultFile],
    wikilinks: &[VaultWikilink],
) -> Canvas {
    let symbol_ids: HashSet<&str> = symbols.iter().map(|s| s.symbol_id.as_str()).collect();
    let resolved: Vec<&VaultEdge> = edges
        .iter()
        .filter(|e| {
            symbol_ids.contains(e.from_symbol.as_str()) && symbol_ids.contains(e.to_symbol.as_str())
        })
        .collect();
    let mut counts = Counts::default();

    if !files.is_empty() && symbols.len() > 500 {
        let symbol_to_file = symbol_files(symbols);
        for e in edges {
            let from = symbol_to_file.get(e.from_symbol.as_str()).copied();
            let to = symbol_to_file.get(e.to_symbol.as_str()).copied();
            if let (Some(from), Some(to)) = (from, to)
                && !from.is_empty()
                && !to.is_empty()
                && from != to
            {
                counts.count(from);
                counts.count(to);
            }
        }
        counts.wikilinks(wikilinks);
        return build_file_graph(files, edges, wikilinks, &symbol_to_file, &counts);
    }

    for e in &resolved {
        counts.count(&e.from_symbol);
        counts.count(&e.to_symbol);
    }
    counts.wikilinks(wikilinks);
    build_symbol_graph(symbols, &resolved, wikilinks, &counts)
}

fn symbol_files(symbols: &[VaultSymbol]) -> HashMap<&str, &str> {
    symbols
        .iter()
        .map(|s| (s.symbol_id.as_str(), s.path.as_str()))
        .collect()
}

fn build_symbol_graph(
    symbols: &[VaultSymbol],
    edges: &[&VaultEdge],
    wikilinks: &[VaultWikilink],
    counts: &Counts<'_>,
) -> Canvas {
    let ids: HashSet<&str> = symbols.iter().map(|s| s.symbol_id.as_str()).collect();
    let max_connections = counts.max();

    let mut by_file: LinkedHashMap<&str, Vec<&VaultSymbol>> = LinkedHashMap::new();
    for s in symbols {
        by_file
            .entry(s.path.as_str())
            .or_insert_with(Vec::new)
            .push(s);
    }
    let mut files: Vec<&str> = by_file.keys().copied().collect();
    files.sort_by(|a, b| cmp16(a, b));

    let mut nodes = Vec::new();
    for (col, file) in files.iter().enumerate() {
        let mut syms = by_file.get(file).cloned().unwrap_or_default();
        sb_js::sort_by(&mut syms, |a, b| a.start_line - b.start_line);
        let kind = syms.first().map_or("unknown", |s| s.kind.as_str());
        let color = match look(&LANG_COLORS, kind) {
            Looked::Missing => look(&LANG_COLORS, "unknown"),
            found => found,
        };
        for (row, s) in syms.iter().enumerate() {
            let connections = counts.of(&s.symbol_id);
            let (width, height) = node_size(connections);
            nodes.push(CanvasNode {
                id: s.symbol_id.clone(),
                node_type: "text",
                text: format!(
                    "**{}** {}\n\n*{file}:{}*",
                    s.kind.as_str(),
                    s.name,
                    number_to_string(s.start_line)
                ),
                x: col as f64 * 320.0,
                y: row as f64 * 100.0,
                width,
                height,
                color: color.value(),
                file: (*file).to_owned(),
                kind: s.kind.as_str().to_owned(),
                weight: connections / max_connections,
                group: folder(file),
            });
        }
    }

    let mut out = Vec::new();
    let edge = |id: String, from: &str, to: &str, kind: &str, label: &str| CanvasEdge {
        id,
        from_node: from.to_owned(),
        to_node: to.to_owned(),
        from_side: EDGE_FROM_SIDE,
        to_side: EDGE_TO_SIDE,
        color: look(&EDGE_KIND_COLORS, kind).value(),
        label: label.to_owned(),
    };
    for e in edges {
        let id = format!("e{}", out.len() + 1);
        let kind = e.kind.as_str();
        out.push(edge(id, &e.from_symbol, &e.to_symbol, kind, kind));
    }
    for w in wikilinks {
        if w.resolved && ids.contains(w.from_note.as_str()) && ids.contains(w.target.as_str()) {
            let id = format!("wiki-{}", out.len() + 1);
            out.push(edge(id, &w.from_note, &w.target, "wikilink", "wikilink"));
        }
    }
    Canvas { nodes, edges: out }
}

struct FileEdge {
    from: String,
    to: String,
    kind: String,
    count: f64,
}

fn build_file_graph(
    files: &[VaultFile],
    symbol_edges: &[VaultEdge],
    wikilinks: &[VaultWikilink],
    symbol_to_file: &HashMap<&str, &str>,
    counts: &Counts<'_>,
) -> Canvas {
    let paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    // One edge between two files, whatever the direction of the edges under it, with the ends in
    // the order of the key.
    let mut file_edges: LinkedHashMap<String, FileEdge> = LinkedHashMap::new();
    let mut add = |from: &str, to: &str, kind: &str| {
        if !paths.contains(from) || !paths.contains(to) || from == to {
            return;
        }
        let (a, b) = if cmp16(from, to).is_lt() {
            (from, to)
        } else {
            (to, from)
        };
        let key = format!("{a}|{b}");
        if let Some(existing) = file_edges.get_mut(&key) {
            existing.count += 1.0;
            if !existing.kind.contains(kind) {
                existing.kind.push(',');
                existing.kind.push_str(kind);
            }
        } else {
            file_edges.insert(
                key,
                FileEdge {
                    from: a.to_owned(),
                    to: b.to_owned(),
                    kind: kind.to_owned(),
                    count: 1.0,
                },
            );
        }
    };

    // Once per canvas: a scan of the files for every edge takes minutes on a large project.
    let by_basename = index_files_by_basename(files);
    for e in symbol_edges {
        let from = symbol_to_file.get(e.from_symbol.as_str()).copied();
        let to = symbol_to_file
            .get(e.to_symbol.as_str())
            .copied()
            .or_else(|| guess_file_from_unresolved(&e.to_symbol, &by_basename));
        if let (Some(from), Some(to)) = (from, to)
            && !from.is_empty()
            && !to.is_empty()
            && from != to
        {
            add(from, to, e.kind.as_str());
        }
    }
    for w in wikilinks {
        if w.resolved && paths.contains(w.from_note.as_str()) && paths.contains(w.target.as_str()) {
            add(&w.from_note, &w.target, "wikilink");
        }
    }

    let max_connections = counts.max();
    let mut dir_colors: HashMap<String, &'static str> = HashMap::new();
    let mut nodes = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let connections = counts.of(&f.path);
        let (width, height) = node_size(connections);
        let dir = folder(&f.path);
        let color = match look(&PASTEL_LANG_COLORS, f.lang.as_str()) {
            Looked::Missing => {
                let next = PASTEL_LANG_COLORS
                    .get(dir_colors.len() % PASTEL_LANG_COLORS.len())
                    .map_or("", |(_, c)| *c);
                Some(Value::from(*dir_colors.entry(dir.clone()).or_insert(next)))
            }
            found => found.value(),
        };
        nodes.push(CanvasNode {
            id: f.path.clone(),
            node_type: "file",
            text: f.path.rsplit('/').next().unwrap_or(&f.path).to_owned(),
            x: (i % 10) as f64 * 250.0,
            y: (i / 10) as f64 * 120.0,
            width,
            height,
            color,
            file: f.path.clone(),
            kind: f.lang.as_str().to_owned(),
            weight: connections / max_connections,
            group: dir,
        });
    }

    let edges = file_edges
        .iter()
        .enumerate()
        .map(|(at, (_, e))| {
            let primary = e.kind.split(',').next().unwrap_or(&e.kind);
            CanvasEdge {
                id: format!("f{}", at + 1),
                from_node: e.from.clone(),
                to_node: e.to.clone(),
                from_side: EDGE_FROM_SIDE,
                to_side: EDGE_TO_SIDE,
                color: look(&EDGE_KIND_COLORS, primary).value(),
                label: if e.count > 1.0 {
                    format!("{} ({})", e.kind, number_to_string(e.count))
                } else {
                    e.kind.clone()
                },
            }
        })
        .collect();
    Canvas { nodes, edges }
}

/// Lower-cased name without test, `.d` and extension suffixes, to the first file that has it.
fn index_files_by_basename(files: &[VaultFile]) -> HashMap<String, &str> {
    let mut suffixes: Vec<Regex> = [r"\.(test|spec)\.[^.]+$", r"\.d\.ts$", r"\.[^.]+$"]
        .iter()
        .filter_map(|p| Regex::new(p, "").ok())
        .collect();
    let mut by_basename = HashMap::new();
    for f in files {
        let mut base = f.path.rsplit('/').next().unwrap_or(&f.path).to_owned();
        for suffix in &mut suffixes {
            if let Ok(replaced) = suffix.replace(&base, "") {
                base = replaced;
            }
        }
        by_basename
            .entry(to_lower_case(&base))
            .or_insert(f.path.as_str());
    }
    by_basename
}

/// The file whose name is the tail of an unresolved id (`csharp::unresolved::SomeClass`).
fn guess_file_from_unresolved<'a>(
    unresolved_id: &str,
    by_basename: &HashMap<String, &'a str>,
) -> Option<&'a str> {
    // Cut from the left: the tail of `a:::b` is `:b`.
    let name = unresolved_id.split("::").last().unwrap_or(unresolved_id);
    by_basename.get(&to_lower_case(name)).copied()
}
