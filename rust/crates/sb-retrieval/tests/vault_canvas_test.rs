//! `src/vault/canvas-generator.test.ts`.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

use sb_contracts::vault::vault_interface::{
    EdgeKind, SymbolKind, VaultEdge, VaultFile, VaultFileKind, VaultFileLang, VaultSymbol,
    VaultWikilink,
};
use sb_js::json::stringify;
use sb_js::{Regex, to_lower_case};
use sb_retrieval::vault::canvas_generator::{Canvas, CanvasEdge, build_canvas};

fn file(path: &str) -> VaultFile {
    VaultFile {
        path: path.to_owned(),
        blob_hash: "h".to_owned(),
        mtime_ms: 0.0,
        size: 1.0,
        lang: VaultFileLang::Markdown,
        kind: VaultFileKind::Doc,
        indexed_at: 0.0,
    }
}

fn symbol(i: usize, path: &str) -> VaultSymbol {
    VaultSymbol {
        symbol_id: format!("s{i}"),
        path: path.to_owned(),
        kind: SymbolKind::Note,
        name: format!("s{i}"),
        display: format!("s{i}"),
        start_line: 1.0,
        end_line: 1.0,
        doc: None,
    }
}

fn edge(from: &str, to: &str, kind: EdgeKind) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: to.to_owned(),
        kind,
        at_line: 1.0,
        resolved: None,
    }
}

fn link(from: &str, target: &str) -> VaultWikilink {
    VaultWikilink {
        from_note: from.to_owned(),
        target: target.to_owned(),
        resolved: true,
        original_target: None,
    }
}

fn between<'a>(canvas: &'a Canvas, from: &str, to: &str) -> Option<&'a CanvasEdge> {
    canvas
        .edges
        .iter()
        .find(|e| e.from_node == from && e.to_node == to)
}

fn color_of(edge: &CanvasEdge) -> Option<String> {
    edge.color.as_ref().map(stringify_value)
}

fn stringify_value(value: &sb_js::json::Value) -> String {
    stringify(value).unwrap()
}

fn over_the_file_graph_limit() -> Canvas {
    let symbols: Vec<VaultSymbol> = (0..501).map(|i| symbol(i, "A.md")).collect();
    let files = [file("A.md"), file("B.md")];
    let wikilinks = [link("B.md", "A.md")];
    build_canvas(&symbols, &[], &files, &wikilinks)
}

#[test]
fn file_edges_are_stored_in_canonical_order() {
    let canvas = over_the_file_graph_limit();
    let ends = |id: &str| id == "A.md" || id == "B.md";
    let file_edges: Vec<&CanvasEdge> = canvas
        .edges
        .iter()
        .filter(|e| ends(&e.from_node) && ends(&e.to_node))
        .collect();
    assert_eq!(file_edges.len(), 1);
    assert_eq!(file_edges[0].from_node, "A.md");
    assert_eq!(file_edges[0].to_node, "B.md");
}

#[test]
fn file_graph_nodes_are_files_and_edges_carry_sides_and_color() {
    let canvas = over_the_file_graph_limit();
    assert!(!canvas.nodes.is_empty());
    assert!(canvas.nodes.iter().all(|n| n.node_type == "file"));

    let edge = between(&canvas, "A.md", "B.md").unwrap();
    assert_eq!(edge.from_side, "right");
    assert_eq!(edge.to_side, "left");
    assert_eq!(color_of(edge).as_deref(), Some("\"#10B981\""));
}

fn two_symbols(edges: &[VaultEdge]) -> Canvas {
    let symbols = [symbol(0, "A.md"), symbol(1, "B.md")];
    build_canvas(&symbols, edges, &[file("A.md"), file("B.md")], &[])
}

#[test]
fn symbol_graph_nodes_stay_text_and_edges_carry_sides_and_kind_color() {
    let canvas = two_symbols(&[edge("s0", "s1", EdgeKind::Calls)]);
    assert!(canvas.nodes.iter().all(|n| n.node_type == "text"));
    let edge = between(&canvas, "s0", "s1").unwrap();
    assert_eq!(edge.from_side, "right");
    assert_eq!(edge.to_side, "left");
    assert_eq!(color_of(edge).as_deref(), Some("\"#6B7280\""));
}

#[test]
fn unknown_edge_kinds_have_no_color() {
    let canvas = two_symbols(&[edge("s0", "s1", EdgeKind::from("mystery"))]);
    let edge = between(&canvas, "s0", "s1").unwrap();
    assert!(edge.color.is_none());
    assert!(!stringify_value(&edge.to_value()).contains("color"));
}

#[test]
fn is_deterministic_across_builds() {
    let edges = [edge("s0", "s1", EdgeKind::Calls)];
    assert_eq!(
        stringify_value(&two_symbols(&edges).to_value()),
        stringify_value(&two_symbols(&edges).to_value())
    );
}

const FILES: usize = 3000;
const EDGES: usize = 20000;

fn corpus() -> (Vec<VaultFile>, Vec<VaultSymbol>, Vec<VaultEdge>) {
    let files: Vec<VaultFile> = (0..FILES)
        .map(|i| {
            let stem = match i % 3 {
                0 => format!("Foo{i}.ts"),
                1 => format!("foo{i}.test.ts"),
                _ => format!("Foo{i}.d.ts"),
            };
            VaultFile {
                lang: VaultFileLang::Typescript,
                kind: VaultFileKind::Source,
                ..file(&format!("src/dir{}/{stem}", i % 40))
            }
        })
        .collect();
    let symbols = files
        .iter()
        .enumerate()
        .map(|(i, f)| VaultSymbol {
            kind: SymbolKind::Class,
            ..symbol(i, &f.path)
        })
        .collect();
    let edges = (0..EDGES)
        .map(|i| {
            let target = (i * 7919) % FILES;
            edge(
                &format!("s{}", i % FILES),
                &format!("typescript::unresolved::foo{target}"),
                EdgeKind::Calls,
            )
        })
        .collect();
    (files, symbols, edges)
}

/// First file (in input order) whose normalised basename matches, case-insensitively.
fn reference_file_edges(
    files: &[VaultFile],
    symbols: &[VaultSymbol],
    edges: &[VaultEdge],
) -> BTreeSet<String> {
    let symbol_to_file: HashMap<&str, &str> = symbols
        .iter()
        .map(|s| (s.symbol_id.as_str(), s.path.as_str()))
        .collect();
    let mut suffixes: Vec<Regex> = [r"\.(test|spec)\.[^.]+$", r"\.d\.ts$", r"\.[^.]+$"]
        .iter()
        .map(|p| Regex::new(p, "").unwrap())
        .collect();
    let normalised: Vec<String> = files
        .iter()
        .map(|f| {
            let mut base = f.path.rsplit('/').next().unwrap_or(&f.path).to_owned();
            for suffix in &mut suffixes {
                base = suffix.replace(&base, "").unwrap();
            }
            to_lower_case(&base)
        })
        .collect();
    let mut out = BTreeSet::new();
    for e in edges {
        let from = symbol_to_file[e.from_symbol.as_str()];
        let name = to_lower_case(e.to_symbol.rsplit("::").next().unwrap());
        let mut to = None;
        for i in 0..files.len() {
            if normalised[i] == name {
                to = Some(files[i].path.as_str());
                break;
            }
        }
        if let Some(to) = to
            && to != from
        {
            out.insert(if from < to {
                format!("{from}|{to}")
            } else {
                format!("{to}|{from}")
            });
        }
    }
    out
}

#[test]
fn unresolved_edges_resolve_like_a_per_edge_scan_in_bounded_time() {
    let (files, symbols, edges) = corpus();
    let expected = reference_file_edges(&files, &symbols, &edges);
    assert!(expected.len() > 1000);

    let started = Instant::now();
    let canvas = build_canvas(&symbols, &edges, &files, &[]);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    let got: BTreeSet<String> = canvas
        .edges
        .iter()
        .map(|e| format!("{}|{}", e.from_node, e.to_node))
        .collect();
    assert_eq!(got, expected);
    assert!(elapsed_ms < 1000.0, "took {elapsed_ms} ms");
}

#[test]
fn symbol_graph_group_is_the_full_parent_dir() {
    let symbols = [symbol(0, "a/b/c/Foo.cs"), symbol(1, "a/b/c/Bar.cs")];
    let files = [file("a/b/c/Foo.cs"), file("a/b/c/Bar.cs")];
    let canvas = build_canvas(&symbols, &[], &files, &[]);
    assert!(canvas.nodes.iter().all(|n| n.group == "a/b/c"));
}

// -- found by comparing with the original --------------------------------------------------------

#[test]
fn an_unresolved_id_is_cut_from_the_left() {
    let mut symbols: Vec<VaultSymbol> = (0..501).map(|i| symbol(i, "src/a.cs")).collect();
    symbols.push(symbol(501, "src/b.cs"));
    let edges = [
        edge("s0", "csharp::unresolved:::Foo", EdgeKind::Calls),
        edge("s501", "csharp::unresolved::Foo", EdgeKind::Calls),
    ];
    let files = [file("src/a.cs"), file("src/b.cs"), file("lib/Foo.cs")];
    let canvas = build_canvas(&symbols, &edges, &files, &[]);
    // The tail of the first id is `:Foo`, which no file is named after.
    let ends: Vec<_> = canvas
        .edges
        .iter()
        .map(|e| (e.from_node.as_str(), e.to_node.as_str()))
        .collect();
    assert_eq!(ends, [("lib/Foo.cs", "src/b.cs")]);
}
