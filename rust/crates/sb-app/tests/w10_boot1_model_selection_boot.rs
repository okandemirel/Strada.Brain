//! `src/core/model-selection-boot.test.ts`.

#![allow(clippy::unwrap_used)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::model_selection_boot::{
    ModelSelection, ModelSelectionParams, SelectionCatalog, SelectionServed, start_model_selection,
};
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_registry::{
    ProbeProvider, ProviderConfig, ProviderCredential, create_provider,
};
use sb_providers::agents::providers::selection::model_roster::{ModelRosterStore, ProbeVerdict};
use sb_providers::agents::providers::selection::probe_scheduler::ServedCatalog;
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_sqlite::Db;
use w10_boot1b_support::{TempDir, config, logger, run, until};

const MODEL: &str = "claude-unlisted-9";

#[derive(Default)]
struct Catalog {
    listeners: Cell<usize>,
}

fn served(id: &str, max_output: Option<f64>) -> ServedModel {
    ServedModel {
        id: id.to_owned(),
        r#type: None,
        created_at: None,
        context_window: None,
        max_output,
        status: None,
    }
}

impl ServedCatalog for Catalog {
    fn get_provider_models(&self, seat: &str) -> Vec<ServedModel> {
        if seat == "claude" {
            vec![served(MODEL, Some(64_000.0))]
        } else {
            vec![served("new-free", None)]
        }
    }
    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        self.listeners.set(self.listeners.get() + 1);
        Box::new(|| {})
    }
}

impl SelectionCatalog for Catalog {
    fn refresh_seat(self: Rc<Self>, _: String) {}
}

#[derive(Default)]
struct Seats {
    created: RefCell<Vec<(String, String)>>,
}

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        [("claude", MODEL), ("opencode", "base-free")]
            .map(|(seat, model)| ConfiguredSeat {
                seat: seat.to_owned(),
                configured_model: model.to_owned(),
            })
            .to_vec()
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, seat: &str, model: &str) -> Option<ProbeProvider> {
        self.created
            .borrow_mut()
            .push((seat.to_owned(), model.to_owned()));
        None
    }
}

struct Booted {
    running: ModelSelection,
    catalog: Rc<Catalog>,
    seats: Rc<Seats>,
    _dir: TempDir,
}

fn boot(mode: ModelSelectionMode) -> Booted {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    // What an earlier probe established about an OpenCode model.
    let earlier = ModelRosterStore::new(db.clone(), &dir.join("model-roster.db")).unwrap();
    earlier
        .sync("opencode", &["probed-free".to_owned()], 0.0)
        .unwrap();
    let verdict = ProbeVerdict::Passed {
        response_format: Some(true),
    };
    earlier
        .record("opencode", "probed-free", &verdict, 1.0)
        .unwrap();
    earlier.close();

    let mut c = config(&[]);
    c.model_selection.mode = mode;
    c.model_selection.pins.clear();
    c.model_selection.exclude.clear();
    c.model_selection.probes_per_day = 3.0;
    c.model_intelligence.db_path = dir.join("model-intelligence.db");

    let (catalog, seats): (Rc<Catalog>, Rc<Seats>) = Default::default();
    let running = start_model_selection(ModelSelectionParams {
        config: Rc::new(c),
        served: Some(SelectionServed {
            catalog: catalog.clone(),
            seats: seats.clone(),
        }),
        budget: None,
        price: None,
        logger: logger(),
        router: None,
        db,
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
    })
    .expect("wired");
    Booted {
        running,
        catalog,
        seats,
        _dir: dir,
    }
}

fn provider(
    name: &str,
    model: &str,
) -> sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities {
    let config = ProviderConfig {
        name: name.to_owned(),
        credential: ProviderCredential {
            api_key: Some(["test", "-key"].concat()),
            ..ProviderCredential::default()
        },
        model: Some(model.to_owned()),
        base_url: None,
        account_listed_model: None,
    };
    create_provider(&config, &ProviderDeps::default())
        .unwrap()
        .capabilities()
}

fn takes_response_format() -> Option<bool> {
    provider("opencode", "probed-free").structured_output
}

fn claude_cap() -> f64 {
    provider("claude", MODEL).max_tokens
}

#[test]
fn starting_model_selection_probes_sends_what_probes_established_and_lays_the_list_s_cap_over_a_guess()
 {
    run(async {
        let booted = boot(ModelSelectionMode::Auto);
        let asked = ("opencode".to_owned(), "new-free".to_owned());
        until("the probe", || {
            booted.seats.created.borrow().contains(&asked)
        })
        .await;
        assert_eq!(takes_response_format(), Some(true));
        assert_eq!(claude_cap(), 64_000.0);
        booted.running.stop();
        booted.running.stop();
        assert_ne!(takes_response_format(), Some(true));
        assert!(claude_cap() < 64_000.0);
    });
}

#[test]
fn starting_model_selection_with_model_selection_off_makes_no_probe_call_and_changes_no_choice_of_request_field()
 {
    run(async {
        let booted = boot(ModelSelectionMode::Off);
        sb_rt::sleep(50.0).await;
        assert!(booted.seats.created.borrow().is_empty());
        assert_eq!(booted.catalog.listeners.get(), 0);
        assert_ne!(takes_response_format(), Some(true));
        // A stated limit is a fact, not a choice.
        assert_eq!(claude_cap(), 64_000.0);
        booted.running.stop();
    });
}
