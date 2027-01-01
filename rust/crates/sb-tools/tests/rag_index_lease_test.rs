//! `src/agents/tools/rag-index-lease.test.ts`
//!
//! `WorkspaceLeaseManager` and `RAGPipeline` are not ported. The lease is staged as the manager
//! leaves a temp copy (the files and the owner file naming the checkout), and the index is
//! `misc_support::StandInRag`.

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use common::{object, text};
use misc_support::{Reply, StandInRag, call, context, matches, project, write};
use sb_contracts::rag::rag_interface::{IRAGPipeline, SearchOptions};
use sb_js::JsString;
use sb_js::json::stringify;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::rag_index::RAGIndexTool;

// An invented project: an orchard with bee hives.
const RULES_REL: &str = "Assets/Scripts/Hives/HiveRules.cs";
const PRESS_REL: &str = "Assets/Scripts/Production/HoneyPress.cs";
/// Published to the checkout after the lease was taken: only the checkout has it.
const KEEPER_REL: &str = "Assets/Scripts/Hives/BeeKeeper.cs";
/// Written in the lease only.
const QUEEN_REL: &str = "Assets/Scripts/Hives/QueenCell.cs";
/// A line only the lease's copy of HiveRules.cs has.
const LEASE_MARK: &str = "LeaseOnlyWaxLimit";

fn cs_class(ns: &str, name: &str, body: &str) -> String {
    format!(
        "namespace Orchard.{ns}\n{{\n    public static class {name}\n    {{\n{body}\n    }}\n}}\n"
    )
}

fn rules() -> String {
    cs_class(
        "Hives",
        "HiveRules",
        "        // How many hives one plot may hold.\n        public const int MaxHivesPerPlot = 5;",
    )
}

fn press() -> String {
    cs_class(
        "Production",
        "HoneyPress",
        "        // Units of nectar per jar of honey.\n        public const float NectarPerJar = 3.5f;",
    )
}

fn keeper() -> String {
    cs_class(
        "Hives",
        "BeeKeeper",
        "        // One keeper tends each hive plot.\n        public const int HivesPerKeeper = 4;",
    )
}

fn queen() -> String {
    cs_class(
        "Hives",
        "QueenCell",
        "        // A hive raises one queen cell at a time.\n        public const int CellsPerHive = 1;",
    )
}

/// One dimension per domain word, so a query lands on the hive files.
const VOCAB: [&str; 5] = ["hive", "plot", "nectar", "honey", "jar"];

fn embed(said: &str) -> Vec<f64> {
    let lower = said.to_lowercase();
    let mut vector: Vec<f64> = VOCAB
        .iter()
        .map(|word| lower.matches(word).count() as f64)
        .collect();
    vector.push(0.1);
    vector
}

#[derive(Clone)]
struct World {
    project: String,
    lease_root: String,
    lease: String,
    rag: Rc<StandInRag>,
}

impl World {
    fn release(&self) {
        fs::remove_dir_all(&self.lease).unwrap();
    }

    fn indexed_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self
            .rag
            .store
            .list_indexed_files()
            .into_iter()
            .map(|file| file.file_path)
            .collect();
        paths.sort();
        paths
    }

    fn checkout_paths(&self, rels: &[&str]) -> Vec<String> {
        let mut paths: Vec<String> = rels
            .iter()
            .map(|rel| sb_js::path::join(&[&self.project, rel]))
            .collect();
        paths.sort();
        paths
    }

    fn under_lease(&self, path: &str) -> bool {
        let root = sb_js::path::join(&[&self.lease_root]);
        path.starts_with(&format!("{root}{}", sb_js::path::SEP))
    }

    async fn indexed_text(&self) -> String {
        let options = SearchOptions {
            top_k: Some(100.0),
            min_score: Some(-1.0),
            ..SearchOptions::default()
        };
        let query = JsString::from("hive plot nectar honey jar");
        let hits = self.rag.search(&query, Some(options)).await.unwrap();
        hits.iter()
            .map(|hit| hit.chunk.base.content.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn index(&self, file_path: Option<&str>, root: &str) -> Reply {
        let tool = RAGIndexTool::new(Rc::clone(&self.rag) as Rc<dyn IRAGPipeline>);
        let input = file_path.map_or(Vec::new(), |p| vec![("file_path", text(p))]);
        call(&tool, input, context(root)).await
    }

    async fn search(&self, root: &str) -> Reply {
        let tool = CodeSearchTool::new(Rc::clone(&self.rag) as Rc<dyn IRAGPipeline>);
        call(&tool, vec![("query", text("hive plot"))], context(root)).await
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The checkout indexed as bootstrap does it, then a lease of it that differs.
fn keeps_the_shared_index<F: Future<Output = ()> + 'static>(
    case: impl FnOnce(World) -> F + 'static,
) {
    let (_dir, tmp) = project();
    let checkout = format!("{tmp}/orchard");
    let lease_root = format!("{tmp}/leases");
    let lease = format!("{lease_root}/lease-1");
    write(&checkout, RULES_REL, rules());
    write(&checkout, PRESS_REL, press());
    let store = format!("{tmp}/vectors");
    sb_rt::run(async move {
        let rag = Rc::new(StandInRag::new(&store, VOCAB.len() + 1, embed));
        rag.index_project(&checkout, None).await.unwrap();

        copy_tree(Path::new(&checkout), Path::new(&lease));
        let owner = object(vec![("projectRoot", text(&checkout))]);
        write(
            &lease,
            ".strada-lease-owner.json",
            stringify(&owner).unwrap(),
        );

        write(&checkout, KEEPER_REL, keeper());
        write(&lease, QUEEN_REL, queen());
        let marked = rules().replace(
            "    }\n}",
            &format!("        public const int {LEASE_MARK} = 9;\n    }}\n}}"),
        );
        write(&lease, RULES_REL, marked);

        let world = World {
            project: checkout,
            lease_root,
            lease,
            rag,
        };
        case(world.clone()).await;
        world.rag.shutdown().await.unwrap();
    })
    .unwrap();
}

const FROM_THE_CHECKOUT: &str = "indexed from the project this workspace lease was copied from";
const ON_PUBLICATION: &str =
    "become searchable when the lease publishes them into that project, which updates the index";

#[test]
fn a_full_rag_index_in_a_lease_indexes_the_checkout_it_was_copied_from_and_code_search_maps_those_paths_into_the_lease()
 {
    keeps_the_shared_index(async |w| {
        let result = w.index(None, &w.lease).await;

        assert_eq!(result.is_error, None);
        assert!(
            matches(&result.content, r"^Indexed project: 3 file\(s\)"),
            "{}",
            result.content
        );
        assert!(result.content.contains(FROM_THE_CHECKOUT));
        // A lease's publication updates the index: the report says when its edits are
        // searchable.
        assert!(result.content.contains(ON_PUBLICATION));
        // The checkout's files, BeeKeeper.cs included (the lease never had it); not the lease's.
        assert_eq!(
            w.indexed_paths(),
            w.checkout_paths(&[RULES_REL, PRESS_REL, KEEPER_REL])
        );
        assert!(!w.indexed_paths().iter().any(|p| w.under_lease(p)));
        assert!(!w.indexed_text().await.contains(LEASE_MARK));

        // The lease is shown its own relative path, the root the checkout's.
        let in_lease = w.search(&w.lease).await;
        assert!(
            in_lease
                .content
                .contains(&format!("### [CLASS] {RULES_REL}:L")),
            "{}",
            in_lease.content
        );
        assert!(!in_lease.content.contains(&w.lease_root));
        let in_root = w.search(&w.project).await;
        assert!(
            in_root
                .content
                .contains(&format!(
                    "### [CLASS] {}:L",
                    sb_js::path::join(&[&w.project, RULES_REL])
                ))
        );
        assert!(!in_root.content.contains(&w.lease_root));

        // Once the lease is gone, every file the index names still exists.
        w.release();
        let missing: Vec<String> = w
            .indexed_paths()
            .into_iter()
            .filter(|p| !Path::new(p).exists())
            .collect();
        assert_eq!(missing, Vec::<String>::new());
    });
}

#[test]
fn a_single_file_rag_index_in_a_lease_indexes_the_checkouts_copy_under_the_checkouts_path_in_any_spelling_of_the_path()
 {
    keeps_the_shared_index(async |w| {
        // The checkout's file changed after the lease was taken (another run published it).
        write(
            &w.project,
            RULES_REL,
            rules().replace("MaxHivesPerPlot = 5", "MaxHivesPerPlot = 6"),
        );

        for spelling in [
            RULES_REL.to_owned(),
            format!("{}/{RULES_REL}", w.lease),
            format!("{}/{RULES_REL}", w.project),
        ] {
            let result = w.index(Some(&spelling), &w.lease).await;
            assert_eq!(result.is_error, None, "{spelling}: {}", result.content);
            assert!(result.content.contains(FROM_THE_CHECKOUT));
            assert_eq!(w.indexed_paths(), w.checkout_paths(&[RULES_REL, PRESS_REL]));
        }
        let indexed = w.indexed_text().await;
        assert!(indexed.contains("MaxHivesPerPlot = 6"));
        assert!(!indexed.contains(LEASE_MARK));
    });
}

#[test]
fn a_file_only_the_lease_has_is_not_indexed_and_the_tool_says_why() {
    keeps_the_shared_index(async |w| {
        let result = w.index(Some(QUEEN_REL), &w.lease).await;

        assert_eq!(result.is_error, None);
        assert!(result.content.contains(&format!(
            "Not indexed: {QUEEN_REL} is in this workspace lease but not yet in the project it was copied from"
        )));
        assert!(result.content.contains(ON_PUBLICATION));
        assert_eq!(w.indexed_paths(), w.checkout_paths(&[RULES_REL, PRESS_REL]));
    });
}

#[test]
fn a_run_rooted_in_the_checkout_no_lease_indexes_it_and_reports_as_before() {
    keeps_the_shared_index(async |w| {
        let full = w.index(None, &w.project).await;
        assert_eq!(full.is_error, None);
        assert!(
            matches(
                &full.content,
                r"^Indexed project: 3 file\(s\) \(1 changed\), \d+ chunk\(s\) in \d+\.\ds$"
            ),
            "{}",
            full.content
        );
        let all = w.checkout_paths(&[RULES_REL, PRESS_REL, KEEPER_REL]);
        assert_eq!(w.indexed_paths(), all);

        write(&w.project, PRESS_REL, press().replace("3.5f", "4.0f"));
        let single = w.index(Some(PRESS_REL), &w.project).await;
        assert!(matches(
            &single.content,
            &format!(r"^Indexed \d+ chunk\(s\) from {PRESS_REL}$")
        ));
        assert_eq!(w.indexed_paths(), all);
        assert!(w.indexed_text().await.contains("4.0f"));
    });
}
