//! `src/core/bootstrap-stages/stage-runtime-scope-wiring.test.ts`: the scope gate's parts reach
//! the `CampaignManager` the daemon actually builds, so the manager here is built by
//! `initialize_task_runtime_stage` itself.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance::writer_select::WriterProviderSource;
use sb_acceptance::campaign::scope_types::{AcceptanceWriter, SuiteFilter, WriterIndependence};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::TaskRuntimeStageDeps;
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_config::config::campaign_settings::AcceptanceWriter as WriterSetting;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_providers::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use stage::{Boot, Booted, boot};
use w10_boot3_support::{Fake, run, shared};

/// What the case sets of the campaign section.
#[derive(Clone, Copy)]
struct Section {
    mode: ScopeGateMode,
    writer: bool,
    rows: f64,
}

const SHADOW: Section = Section {
    mode: ScopeGateMode::Shadow,
    writer: false,
    rows: 400.0,
};

/// The provider manager the writer picks from, recording what it was asked.
struct Source {
    inner: Rc<dyn WriterProviderSource>,
    asked: Rc<RefCell<Vec<String>>>,
}

impl PickedProviders for Source {
    fn chooses_models(&self) -> Option<bool> {
        None
    }
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(None)
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
    fn can_build_picked(&self) -> bool {
        false
    }
    fn build_picked_provider(
        &self,
        _: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }
}

impl WriterProviderSource for Source {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.asked.borrow_mut().push("list".to_owned());
        Ok(vec![AvailableProvider {
            name: "invented-writer".to_owned(),
            default_model: Some("quill-1".to_owned()),
        }])
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.asked.borrow_mut().push(format!("get {name} {model}"));
        // Any provider object: only the asking is read.
        self.inner.get_provider_by_name("kimi", "kimi-for-coding")
    }
}

struct Wired {
    booted: Booted,
    tools: Option<Rc<Fake>>,
    asked: Rc<RefCell<Vec<String>>>,
}

async fn wire(section: Section, registry: bool, streaming_off: bool) -> Wired {
    let (tools, offered) = if registry {
        let (fake, tools) = shared(Fake::says(
            &["unity_playmode_verify"],
            "PlayMode verification passed: 1 of 1 tests passed",
            false,
        ));
        (Some(fake), Some(tools as Rc<dyn StageTools>))
    } else {
        (None, None)
    };
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let recorded = asked.clone();
    let booted = boot(Boot {
        tools: offered,
        streaming_off,
        configure: Some(Box::new(move |config, _| {
            config.campaign.scope_gate = section.mode;
            config.campaign.acceptance_writer = section.writer.then(|| WriterSetting {
                provider: "invented-writer".to_owned(),
                model: Some("quill-1".to_owned()),
            });
            config.campaign.max_requirement_rows = section.rows;
        })),
        deps: TaskRuntimeStageDeps {
            wrap_writer_source: Some(Box::new(move |inner| {
                Rc::new(Source {
                    inner,
                    asked: recorded.clone(),
                })
            })),
            ..TaskRuntimeStageDeps::default()
        },
        ..Boot::default()
    })
    .await;
    // A campaign layer that failed to come up is logged and swallowed by the stage.
    assert!(
        !booted
            .warnings()
            .iter()
            .any(|w| w.starts_with("Campaign layer disabled")),
        "{:?}",
        booted.warnings()
    );
    assert!(booted.result.campaign_manager.is_some());
    Wired {
        booted,
        tools,
        asked,
    }
}

/// Boots the stage and runs `case` over what it built.
fn wired(
    section: Section,
    registry: bool,
    streaming_off: bool,
    case: impl AsyncFnOnce(&Wired) + 'static,
) {
    run(async move {
        let wired = wire(section, registry, streaming_off).await;
        case(&wired).await;
        wired.booted.close().await;
    });
}

/// What each model caller the stage builds for the campaign was told about streaming.
fn streaming_flags(booted: &Booted) -> (Option<bool>, Option<bool>, Option<bool>) {
    let parts = booted.built();
    (
        parts.acceptance_author.streaming(),
        parts.planner.wired_streaming(),
        parts.style_analysis.wired_streaming(),
    )
}

#[test]
fn passes_campaign_scope_gate_s_mode_the_writer_the_acceptance_run_and_the_row_cap() {
    let section = Section {
        writer: true,
        rows: 321.0,
        ..SHADOW
    };
    wired(section, true, false, async |w| {
        let wiring = w.booted.built().manager.scope_gate_wiring();
        assert_eq!(wiring.mode, ScopeGateMode::Shadow);
        assert_eq!(
            wiring.writer.as_deref(),
            Some("invented-writer:quill-1 (configured)")
        );
        assert!(wiring.runner);
        assert_eq!(w.booted.built().max_requirement_rows, Some(321.0));
    });
}

#[test]
fn the_gate_reads_the_mode_it_was_configured_with_on_as_well_as_shadow() {
    let section = Section {
        mode: ScopeGateMode::On,
        ..SHADOW
    };
    wired(section, true, false, async |w| {
        let wiring = w.booted.built().manager.scope_gate_wiring();
        assert_eq!(wiring.mode, ScopeGateMode::On);
        // A second value, so a row cap pinned to a constant at the site fails too.
        assert_eq!(w.booted.built().max_requirement_rows, Some(400.0));
        // No writer configured is auto, not no writer.
        assert_eq!(
            wiring.writer.as_deref(),
            Some("auto (the first healthy model that did not work on the milestone)")
        );
    });
}

#[test]
fn the_writer_is_w06_s_acceptance_author_over_the_daemon_s_own_provider_manager_streaming_as_configured()
 {
    let section = Section {
        writer: true,
        ..SHADOW
    };
    wired(section, true, false, async |w| {
        assert_eq!(
            streaming_flags(&w.booted),
            (Some(true), Some(true), Some(true))
        );
        let picked = w
            .booted
            .built()
            .acceptance_author
            .pick_writer(&["a-worker-model".to_owned()])
            .unwrap()
            .unwrap();
        assert!(w.asked.borrow().contains(&"list".to_owned()));
        assert!(
            w.asked
                .borrow()
                .contains(&"get invented-writer quill-1".to_owned())
        );
        assert_eq!(
            picked.writer,
            AcceptanceWriter {
                provider: "invented-writer".to_owned(),
                model: "quill-1".to_owned(),
                independence: WriterIndependence::DifferentModel,
            }
        );
    });
}

#[test]
fn the_campaign_streams_only_when_the_daemon_does_streaming_enabled_false_reaches_the_writer_the_planner_and_the_style_analysis()
 {
    wired(SHADOW, true, true, async |w| {
        assert_eq!(
            streaming_flags(&w.booted),
            (Some(false), Some(false), Some(false))
        );
    });
}

#[test]
fn the_acceptance_run_is_w08_s_filtered_unity_playmode_verify_call_through_the_daemon_s_tool_registry()
 {
    wired(SHADOW, true, false, async |w| {
        let suite = w.booted.built().run_acceptance_suite.clone().unwrap();
        let filter = "Strada.Acceptance.M1.Acceptance_M1.R1_aaaaaa;Strada.Acceptance.M1.Acceptance_M1.R2_bbbbbb";
        let out = suite(
            w.booted.root.clone(),
            "run-invented-1".to_owned(),
            SuiteFilter {
                test_filter: Some(filter.to_owned()),
                categories: None,
            },
        )
        .await
        .unwrap();
        let calls = w.tools.as_ref().unwrap().calls.borrow();
        let call = calls.last().unwrap();
        assert_eq!(call.name, "unity_playmode_verify");
        assert_eq!(
            call.json(),
            format!(r#"{{"evidenceRunId":"run-invented-1","testFilter":"{filter}"}}"#)
        );
        assert_eq!(call.context.project_path, w.booted.root);
        assert!(
            out.content
                .unwrap()
                .to_string_lossy()
                .contains("1 of 1 tests passed")
        );
    });
}

#[test]
fn no_tool_registry_means_no_acceptance_runner_not_admitted_never_a_pass() {
    wired(SHADOW, false, false, async |w| {
        assert!(!w.booted.built().manager.scope_gate_wiring().runner);
        assert!(w.booted.built().run_acceptance_suite.is_none());
    });
}

#[test]
fn the_stored_checks_and_verdicts_live_in_the_campaign_store_under_the_memory_directory_w03() {
    wired(SHADOW, false, false, async |w| {
        let storage = &w.booted.built().storage;
        assert_eq!(
            storage.database_file().unwrap(),
            sb_js::path::join(&[&w.booted.config.memory.db_path, "campaigns.db"])
        );
        assert!(
            storage
                .list_judgements("no-such-campaign", None)
                .unwrap()
                .is_empty()
        );
        assert!(
            storage
                .list_acceptance("no-such-campaign", None)
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn off_mode_the_parts_are_built_but_nothing_is_called_no_provider_is_listed_no_tool_runs() {
    let section = Section {
        mode: ScopeGateMode::Off,
        ..SHADOW
    };
    wired(section, true, false, async |w| {
        assert_eq!(
            w.booted.built().manager.scope_gate_wiring().mode,
            ScopeGateMode::Off
        );
        assert_eq!(*w.asked.borrow(), Vec::<String>::new());
        assert!(w.tools.as_ref().unwrap().calls.borrow().is_empty());
    });
}

#[test]
fn a_config_with_the_campaign_section_raises_no_missing_section_warning() {
    let section = Section {
        mode: ScopeGateMode::Off,
        ..SHADOW
    };
    wired(section, true, false, async |w| {
        assert!(
            !w.booted
                .warnings()
                .iter()
                .any(|line| line.to_lowercase().contains("no campaign section"))
        );
    });
}
