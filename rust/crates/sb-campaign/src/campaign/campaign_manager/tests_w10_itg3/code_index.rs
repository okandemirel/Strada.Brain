//! `src/campaign/acceptance-code-index.test.ts`: the campaign's acceptance checks reach the
//! shared code index. The manager, the pipeline over a file store, the lease manager that
//! registers it and `code_search` are the real ones; a vocabulary embedder stands in for the
//! embedding provider.

use std::cell::RefCell;
use std::collections::HashSet;
use std::process::Command;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_checkout::{
    StoredAcceptance, restore_committed_acceptance,
};
use sb_acceptance::campaign::acceptance_files::{
    AcceptanceHarness, AcceptanceMaterializeMode, materialize,
};
use sb_acceptance::campaign::acceptance_gate::{
    AcceptanceBatch, AcceptanceMeasureRequest, RunBatch, measure_acceptance,
};
use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::scope_types::{
    AcceptanceSource, AcceptanceWriter, WriterIndependence,
};
use sb_acceptance::campaign::scope_verdict::ExpectedAcceptanceTest;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage, SearchOptions};
use sb_js::JsString;
use sb_js::json::Object;
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions,
};

use super::super::CampaignManager;
use super::super::tests_camt4::{Rig, cell, lossy, run_test, write};

const GAME_REL: &str = "Assets/Scripts/Harbor/LighthouseRules.cs";
const CHECK_REL: &str = "Assets/StradaAcceptance/HarborM1Acceptance.cs";
/// A check the store no longer holds (its milestone was waived).
const WAIVED_REL: &str = "Assets/StradaAcceptance/HarborM9Acceptance.cs";
const CAMPAIGN: &str = "camp-harbor";

fn cs_class(namespace: &str, name: &str, body: &str) -> String {
    format!(
        "namespace {namespace}\n{{\n    public static class {name}\n    {{\n{body}\n    }}\n}}\n"
    )
}

fn check() -> String {
    cs_class(
        "Strada.Acceptance",
        "HarborM1Acceptance",
        "        // The beacon of the lighthouse turns once per tide.\n        public const int BeaconTurnsPerTide = 1;",
    )
}

/// A worker's edit of the check: what the restore puts right.
fn tampered() -> String {
    check().replace(
        "BeaconTurnsPerTide = 1;",
        "BeaconTurnsPerTide = 1;\n        public const int TamperedBeacon = 7;",
    )
}

const VOCAB: [&str; 5] = ["lighthouse", "beacon", "harbor", "ferry", "tide"];

struct Vocab;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Vocab {
    fn name(&self) -> String {
        "vocab".to_owned()
    }

    fn dimensions(&self) -> f64 {
        6.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let embeddings = texts
            .iter()
            .map(|text| {
                let text = sb_js::to_lower_case(&lossy(text));
                #[allow(clippy::cast_precision_loss)] // counts of a few words
                let mut vector: Vec<f64> = VOCAB
                    .iter()
                    .map(|word| text.matches(word).count() as f64)
                    .collect();
                vector.push(0.1);
                vector
            })
            .collect();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn stored() -> AcceptanceSource {
    let source = check();
    AcceptanceSource {
        milestone_id: "m1".to_owned(),
        path: CHECK_REL.to_owned(),
        sha256: sha256(&source),
        source: source.into(),
        writer: AcceptanceWriter {
            provider: "test".to_owned(),
            model: "test".to_owned(),
            independence: WriterIndependence::DifferentModel,
        },
        revisions: 0.0,
        tests: Vec::new(),
    }
}

fn sha256(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn git(cwd: &str, args: &[&str]) {
    let mut command = Command::new("git");
    command.current_dir(cwd).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    assert!(command.output().unwrap().status.success(), "git {args:?}");
}

struct World {
    rig: Rig,
    store: FileVectorStore,
    rag: RAGPipeline,
    leases: WorkspaceLeaseManager,
    manager: Rc<CampaignManager>,
}

impl World {
    async fn new() -> World {
        let rig = Rig::new("harbor");
        sb_log::create_logger("error", &format!("{}/test.log", rig.dir.path())).unwrap();
        let project = rig.project.clone();
        let lease_root = format!("{}/leases", rig.dir.path());
        std::fs::create_dir_all(&lease_root).unwrap();
        std::fs::create_dir_all(rig.path("ProjectSettings")).unwrap();
        write(
            rig.path("Packages/manifest.json"),
            r#"{"dependencies":{"com.strada.core":"file:Submodules/Strada.Core"}}"#,
        );
        write(
            rig.path(GAME_REL),
            &cs_class(
                "Harbor",
                "LighthouseRules",
                "        // The ferry leaves the harbor on every tide.\n        public const int FerriesPerTide = 2;",
            ),
        );
        // Built on a vendored Strada.Core, so the gate can plan its assembly.
        write(
            rig.path("Assets/Plugins/StradaCore/Runtime/Strada.Core.asmdef"),
            r#"{"name":"Strada.Core","references":[]}"#,
        );
        write(
            rig.path("Assets/Scripts/Harbor/Harbor.asmdef"),
            r#"{"name":"Harbor","references":["Strada.Core"]}"#,
        );
        git(&project, &["init", "-q"]);
        git(
            &project,
            &["config", "user.email", "keeper@example.invalid"],
        );
        git(&project, &["config", "user.name", "keeper"]);
        git(&project, &["config", "commit.gpgsign", "false"]);
        git(&project, &["add", "-A"]);
        git(&project, &["commit", "-q", "-m", "harbor"]);

        let store = FileVectorStore::new(&format!("{}/vectors", rig.dir.path()), 6.0);
        let rag = RAGPipeline::new(
            Rc::new(Vocab),
            CodeStore::File(store.clone()),
            RAGPipelineConfig {
                use_hnsw: Some(false),
                ..RAGPipelineConfig::default()
            },
        );
        rag.initialize().await.unwrap();
        rag.index_project(&project, None).await.unwrap();
        // As production wires it: the lease manager registers the index for its checkout.
        let leases = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: project.clone(),
            lease_root: Some(lease_root),
            prefer_git_worktree: Some(false),
            code_index: Some(Rc::new(rag.clone())),
            ..WorkspaceLeaseManagerOptions::default()
        })
        .unwrap();

        rig.storage
            .put_acceptance(CAMPAIGN, &stored(), 1.0)
            .unwrap();
        let mut options = rig.options();
        options.scope_gate_mode = Some(ScopeGateMode::On);
        let manager = CampaignManager::new(options);
        World {
            rig,
            store,
            rag,
            leases,
            manager,
        }
    }

    async fn close(self) {
        let _ = self.manager.dispose();
        self.leases.dispose().await;
        self.rag.shutdown().await.unwrap();
    }

    fn indexed_checks(&self) -> Vec<String> {
        let folder = self.rig.path("Assets/StradaAcceptance");
        let mut paths: Vec<String> = self
            .store
            .list_indexed_files()
            .into_iter()
            .map(|file| file.file_path)
            .filter(|path| path.contains(&folder))
            .collect();
        paths.sort();
        paths
    }

    async fn indexed_text(&self) -> String {
        let options = SearchOptions {
            top_k: Some(100.0),
            min_score: Some(-1.0),
            ..SearchOptions::default()
        };
        let hits = self
            .rag
            .search(&"lighthouse beacon harbor ferry tide".into(), Some(options))
            .await
            .unwrap();
        let texts: Vec<String> = hits
            .iter()
            .map(|hit| lossy(&hit.chunk.base.content))
            .collect();
        texts.join("\n")
    }

    /// A full index taken while the folder holds what it holds now: bootstrap's, or rag_index's.
    async fn full_index(&self) {
        self.rag
            .index_project(&self.rig.project, None)
            .await
            .unwrap();
    }

    fn check_is_committed(&self) {
        materialize(
            &self.rig.project,
            &[stored()],
            AcceptanceMaterializeMode::Committed,
            &AcceptanceHarness::default(),
        )
        .unwrap();
    }
}

#[test]
fn a_check_the_campaign_commits_is_in_the_root_run_s_code_search_when_commit_acceptance_returns_a_check_the_store_no_longer_holds_is_dropped()
 {
    run_test(async {
        let w = World::new().await;
        let waived = cs_class(
            "Strada.Acceptance",
            "HarborM9Acceptance",
            "        // The beacon of the waived milestone.\n        public const int WaivedBeacon = 9;",
        );
        write(w.rig.path(WAIVED_REL), &waived);
        w.full_index().await;
        assert!(w.indexed_checks().contains(&w.rig.path(WAIVED_REL)));

        let campaign = cell(w.rig.campaign(CAMPAIGN, CampaignState::Executing));
        w.manager.commit_acceptance(&campaign, "m1").await.unwrap();

        assert!(std::path::Path::new(&w.rig.path(CHECK_REL)).exists());
        assert!(!std::path::Path::new(&w.rig.path(WAIVED_REL)).exists());
        let search = CodeSearchTool::new(Rc::new(w.rag.clone()));
        let mut input = Object::new();
        input.insert("query", "beacon lighthouse tide");
        let context = ToolContext {
            project_path: w.rig.project.clone(),
            working_directory: w.rig.project.clone(),
            ..ToolContext::default()
        };
        let found = search.execute(input, context).await.unwrap();
        let found = lossy(&found.content);
        assert!(
            found.contains(&format!("{}:L", w.rig.path(CHECK_REL))),
            "{found}"
        );
        assert!(w.indexed_checks().contains(&w.rig.path(CHECK_REL)));
        assert!(!w.indexed_checks().contains(&w.rig.path(WAIVED_REL)));
        assert!(!w.indexed_text().await.contains("WaivedBeacon"));
        w.close().await;
    });
}

/// One measurement with the manager's own gate, the batch standing in.
async fn measure(
    w: &World,
    mode: AcceptanceMaterializeMode,
    during: RunBatch,
) -> (bool, Vec<String>) {
    let campaign = cell(w.rig.campaign(CAMPAIGN, CampaignState::Executing));
    let mut deps = w.manager.acceptance_gate_deps(&campaign, "m1");
    deps.revision = Rc::new(|| Box::pin(async { Ok("rev-1".to_owned()) }));
    deps.run_batch = Some(during);
    let sources = [stored()];
    let expected = [ExpectedAcceptanceTest {
        test_name: "Strada.Acceptance.HarborM1Acceptance.Beacon".into(),
        path: CHECK_REL.into(),
    }];
    let compiled_before = HashSet::new();
    let measured = measure_acceptance(
        deps,
        &AcceptanceMeasureRequest {
            sources: &sources,
            expected: &expected,
            mode,
            compiled_before: &compiled_before,
        },
    )
    .await
    .unwrap();
    (measured.run.admitted, measured.run.tamper)
}

fn batch() -> AcceptanceBatch {
    AcceptanceBatch {
        run_id: Some("run-1".to_owned()),
        record: Default::default(),
        content: None,
        refused: None,
    }
}

#[test]
fn the_gate_s_ephemeral_checks_indexed_while_the_run_ran_are_gone_from_the_index_when_the_measurement_returns()
 {
    run_test(async {
        let w = Rc::new(World::new().await);
        let held = Rc::new(RefCell::new(Vec::new()));
        let (world, seen) = (w.clone(), held.clone());
        let during: RunBatch = Rc::new(move |_| {
            let (world, seen) = (world.clone(), seen.clone());
            Box::pin(async move {
                // A full index while the checks are in the folder.
                world.full_index().await;
                *seen.borrow_mut() = world.indexed_checks();
                Ok(batch())
            })
        });

        let (admitted, _) = measure(&w, AcceptanceMaterializeMode::Ephemeral, during).await;

        assert!(!admitted);
        assert!(held.borrow().contains(&w.rig.path(CHECK_REL)));
        assert!(!std::path::Path::new(&w.rig.path("Assets/StradaAcceptance")).exists());
        assert!(w.indexed_checks().is_empty());
        assert!(!w.indexed_text().await.contains("BeaconTurnsPerTide"));
        Rc::into_inner(w).unwrap().close().await;
    });
}

#[test]
fn the_gate_s_committed_restore_a_worker_s_edit_of_a_check_no_longer_answers_once_the_measurement_returns()
 {
    run_test(async {
        let w = World::new().await;
        w.check_is_committed();
        write(w.rig.path(CHECK_REL), &tampered());
        w.full_index().await;
        assert!(w.indexed_text().await.contains("TamperedBeacon"));

        let during: RunBatch = Rc::new(|_| Box::pin(async { Ok(batch()) }));
        let (_, tamper) = measure(&w, AcceptanceMaterializeMode::Committed, during).await;

        assert!(tamper.contains(&CHECK_REL.to_owned()), "{tamper:?}");
        let text = w.indexed_text().await;
        assert!(text.contains("BeaconTurnsPerTide = 1"));
        assert!(!text.contains("TamperedBeacon"));
        w.close().await;
    });
}

#[test]
fn the_restore_before_the_envelope_commit_a_worker_s_edit_of_a_committed_check_no_longer_answers_once_it_returns()
 {
    run_test(async {
        let w = World::new().await;
        w.check_is_committed();
        git(&w.rig.project, &["add", "-A"]);
        git(
            &w.rig.project,
            &[
                "commit",
                "-q",
                "-m",
                "campaign: acceptance checks for m1 (system-owned)",
            ],
        );
        write(w.rig.path(CHECK_REL), &tampered());
        w.full_index().await;
        assert!(w.indexed_text().await.contains("TamperedBeacon"));

        let sources = [stored()];
        let tamper = restore_committed_acceptance(
            &w.rig.project,
            CAMPAIGN,
            StoredAcceptance {
                sources: &sources,
                error: None,
            },
        )
        .await;

        assert!(tamper.contains(&CHECK_REL.to_owned()), "{tamper:?}");
        let text = w.indexed_text().await;
        assert!(text.contains("BeaconTurnsPerTide = 1"));
        assert!(!text.contains("TamperedBeacon"));
        w.close().await;
    });
}
