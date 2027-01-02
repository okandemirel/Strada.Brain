//! `chain-readiness.test.ts`: one preflight result, injected into setup save, `strada doctor`
//! and boot, must give one verdict. No program is started and no request leaves the process.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]
#![cfg(unix)]

mod w10_boot1_support;
mod w10_set1_world;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_providers::{ProviderBootDeps, initialize_ai_provider};
use sb_app::core::chain_readiness::{
    ChainReadinessState, ChainReadinessVerdict, evaluate_chain_readiness,
};
use sb_app::core::response_provider_preflight::{
    ResponseProviderPreflightFailure, ResponseProviderPreflightResult,
};
use sb_app::core::setup_doctor::{DoctorCheck, DoctorOptions, DoctorStatus, collect_doctor_report};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::OpenAiAuthMode;
use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_log::logger::create_logger;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use w10_boot1_support::{Log, base_config, resolved};
use w10_set1_world::{Mock, NoPrograms, Reply, World, free_port, serve, write};

const OPENAI_DOWN: &str =
    "OpenAI health check failed. Verify the configured API key or subscription session.";
const PRIMARY_DOWN_FALLBACK_UP: (&[&str], &[(&str, &str, &str)]) =
    (&["kimi"], &[("openai", "OpenAI", OPENAI_DOWN)]);
const NOTHING_UP: (&[&str], &[(&str, &str, &str)]) = (
    &[],
    &[
        ("openai", "OpenAI", "HTTP 429"),
        ("kimi", "Kimi", "invalid key"),
    ],
);

fn result(of: (&[&str], &[(&str, &str, &str)])) -> ResponseProviderPreflightResult {
    ResponseProviderPreflightResult {
        passed_provider_ids: of.0.iter().map(|p| (*p).to_owned()).collect(),
        failures: of
            .1
            .iter()
            .map(|(id, name, detail)| ResponseProviderPreflightFailure {
                provider_id: (*id).to_owned(),
                provider_name: (*name).to_owned(),
                detail: (*detail).to_owned(),
            })
            .collect(),
    }
}

fn evaluate(of: (&[&str], &[(&str, &str, &str)])) -> ChainReadinessVerdict {
    evaluate_chain_readiness(&result(of), &["openai".to_owned(), "kimi".to_owned()])
}

#[test]
fn evaluate_chain_readiness_is_ready_when_every_provider_passed() {
    let verdict = evaluate((&["openai", "kimi"], &[]));
    assert_eq!(verdict.state, ChainReadinessState::Ready);
    assert!(!verdict.primary_failed);
    assert_eq!(verdict.active_provider_id.as_deref(), Some("openai"));
    assert_eq!((verdict.warning, verdict.error), (None, None));
}

#[test]
fn evaluate_chain_readiness_is_degraded_naming_the_demoted_primary_when_a_fallback_carries_the_chain()
 {
    let verdict = evaluate(PRIMARY_DOWN_FALLBACK_UP);
    assert_eq!(verdict.state, ChainReadinessState::Degraded);
    assert!(verdict.primary_failed);
    assert_eq!(verdict.active_provider_id.as_deref(), Some("kimi"));
    assert_eq!(
        verdict.warning.as_deref(),
        Some(
            "Primary AI provider \"openai\" failed preflight; running on \"kimi\" instead. \
             OpenAI: OpenAI health check failed. Verify the configured API key or subscription \
             session."
        )
    );
}

#[test]
fn evaluate_chain_readiness_is_degraded_without_a_primary_demotion_when_only_a_fallback_failed() {
    let verdict = evaluate((&["openai"], &[("kimi", "Kimi", "bad key")]));
    assert_eq!(verdict.state, ChainReadinessState::Degraded);
    assert!(!verdict.primary_failed);
    assert_eq!(verdict.active_provider_id.as_deref(), Some("openai"));
    assert_eq!(
        verdict.warning.as_deref(),
        Some("Some configured AI providers failed preflight and were skipped: Kimi: bad key")
    );
}

#[test]
fn evaluate_chain_readiness_is_unavailable_when_nothing_passed() {
    let verdict = evaluate(NOTHING_UP);
    assert_eq!(verdict.state, ChainReadinessState::Unavailable);
    assert_eq!((verdict.active_provider_id, verdict.warning), (None, None));
    assert_eq!(
        verdict.error.as_deref(),
        Some("Configured AI providers failed preflight. OpenAI: HTTP 429 Kimi: invalid key")
    );
}

// ─── one readiness verdict through setup, doctor and boot ───────────────────

fn keys() -> (String, String) {
    (["s", "k-openai"].concat(), ["s", "k-kimi"].concat())
}

struct Suite {
    world: World,
    preflight: Mock,
    memory: TempDir,
}

impl Suite {
    fn new(of: (&[&str], &[(&str, &str, &str)])) -> Self {
        static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
        let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
        create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
        let world = World::new();
        world.configuration_folder();
        let preflight = Mock::default();
        preflight.answer(of.0, of.1);
        Self {
            world,
            preflight,
            memory: TempDir::new().unwrap(),
        }
    }

    fn config_root(&self) -> String {
        format!("{}/.strada", self.world.home)
    }

    /// `makeConfig()`.
    fn config(&self) -> Config {
        let (openai, kimi) = keys();
        let mut config = base_config(&resolved(&self.memory));
        config.openai_api_key = Some(openai);
        config.kimi_api_key = Some(kimi);
        config.openai_auth_mode = OpenAiAuthMode::ApiKey;
        config.provider_chain = Some("openai,kimi".to_owned());
        config.web.port = 3000.0;
        config.dashboard.enabled = true;
        config.dashboard.port = 3100.0;
        config.websocket_dashboard.enabled = false;
        config.prometheus.enabled = false;
        config.agent.enabled = false;
        config.delegation.enabled = false;
        config.vault.enabled = false;
        config.streaming_enabled = true;
        config
    }

    fn save_through_setup(&self) -> Reply {
        let mut deps = self.world.deps();
        deps.preflight = self.preflight.preflight();
        let port = free_port();
        let wizard = self.world.wizard(deps, port);
        let (openai, kimi) = keys();
        let home = self.world.home.clone();
        let out = serve(&wizard, port, move |browser| async move {
            let answers = [
                ("UNITY_PROJECT_PATH", home.as_str()),
                ("PROVIDER_CHAIN", "openai,kimi"),
                ("OPENAI_API_KEY", openai.as_str()),
                ("KIMI_API_KEY", kimi.as_str()),
                ("RAG_ENABLED", "false"),
            ];
            Rc::new(browser.save(&answers).await)
        });
        Rc::into_inner(out).unwrap()
    }

    fn doctor(&self) -> DoctorCheck {
        let mut deps = self.world.doctor_deps("22.0.0", Rc::default());
        deps.preflight = self.preflight.preflight();
        let options = DoctorOptions {
            install_root: Some(self.config_root()),
            config_root: Some(self.config_root()),
            config_result: Some(Ok(Rc::new(self.config()))),
            ..DoctorOptions::default()
        };
        let out = Rc::new(RefCell::new(None));
        let slot = out.clone();
        sb_rt::run(async move {
            let report = collect_doctor_report(options, &deps).await.unwrap();
            *slot.borrow_mut() = report.checks.into_iter().find(|c| c.id == "providers");
        })
        .unwrap();
        out.borrow_mut().take().unwrap()
    }

    /// The verdict and the notices of a boot.
    fn boot(&self) -> Result<(Option<ChainReadinessVerdict>, Vec<String>), AppError> {
        let deps = ProviderBootDeps {
            providers: ProviderDeps {
                http: self.world.sink.clone(),
                env: self.world.env.clone().into(),
                spawn_sync: Rc::new(NoPrograms),
            },
            health: ProviderHealthRegistry::new(
                PartialHealthConfig::default(),
                self.world.env.clone(),
            ),
            db: sb_sqlite::Db::spawn().unwrap(),
            preflight: self.preflight.preflight(),
        };
        let config = self.config();
        let logger = Log::new().logger;
        sb_rt::run(async move {
            let boot = initialize_ai_provider(&config, &deps, logger).await?;
            if let Some(served) = &boot.served {
                served.catalog.stop_auto_refresh();
            }
            Ok((boot.chain_readiness, boot.notices))
        })
        .unwrap()
    }
}

fn warnings(of: (&[&str], &[(&str, &str, &str)])) -> Value {
    Value::Array(
        of.1.iter()
            .map(|(id, name, detail)| {
                Value::Object(Object::from_iter([
                    ("providerId", Value::from(*id)),
                    ("providerName", Value::from(*name)),
                    ("detail", Value::from(*detail)),
                ]))
            })
            .collect(),
    )
}

#[test]
fn one_readiness_verdict_through_setup_doctor_and_boot_2_2_d26_d27_a_failed_primary_with_a_healthy_fallback_is_the_same_degraded_verdict_and_warning_everywhere()
 {
    let suite = Suite::new(PRIMARY_DOWN_FALLBACK_UP);
    let expected = evaluate(PRIMARY_DOWN_FALLBACK_UP);
    assert_eq!(expected.state, ChainReadinessState::Degraded);
    let warning = expected.warning.clone().unwrap();

    // Setup: saves (used to refuse when the primary failed) and returns the verdict.
    let setup = suite.save_through_setup();
    assert_eq!(setup.status, 200);
    let body = setup.json();
    assert_eq!(body.get("readiness"), Some(&expected.to_value()));
    assert_eq!(
        body.get("providerWarnings"),
        Some(&warnings(PRIMARY_DOWN_FALLBACK_UP))
    );

    // Doctor: WARN (used to be FAIL) carrying the same verdict and warning text.
    let check = suite.doctor();
    assert_eq!(check.status, DoctorStatus::Warn);
    assert_eq!(check.readiness.as_ref(), Some(&expected));
    assert!(check.detail.to_string_lossy().contains(&warning));

    // Boot: runs on the fallback, prints the same warning, exposes the same verdict.
    let (readiness, notices) = suite.boot().unwrap();
    assert_eq!(readiness.as_ref(), Some(&expected));
    assert!(notices.contains(&warning));
}

#[test]
fn one_readiness_verdict_through_setup_doctor_and_boot_2_2_d26_d27_nothing_healthy_is_unavailable_on_all_three_surfaces()
 {
    let suite = Suite::new(NOTHING_UP);
    let expected = evaluate(NOTHING_UP);

    let setup = suite.save_through_setup();
    assert_eq!(setup.status, 400);
    assert_eq!(setup.json().get("readiness"), Some(&expected.to_value()));

    // Setup refused to write, so give the doctor a file to find; the config it evaluates is
    // the injected one.
    write(
        format!("{}/.env", suite.config_root()),
        "PROVIDER_CHAIN=openai,kimi\n",
    );

    let check = suite.doctor();
    assert_eq!(check.status, DoctorStatus::Fail);
    assert_eq!(check.readiness.as_ref(), Some(&expected));
    assert!(
        check
            .detail
            .to_string_lossy()
            .contains(expected.error.as_deref().unwrap())
    );

    let error = suite.boot().unwrap_err();
    assert_eq!(error.code.as_deref(), Some("NO_HEALTHY_AI_PROVIDER"));
}
