//! `agents/providers/selection/probe-seats.ts`: the configured seats, as the probe scheduler sees
//! them.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::{Meta, get_logger_safe};

use crate::agents::providers::openai::ProviderDeps;
use crate::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredSeat {
    pub seat: String,
    /// The model the seat is configured to run.
    pub configured_model: String,
}

pub trait ProbeSeats {
    /// The allowed seats.
    fn list(&self) -> Vec<ConfiguredSeat>;
    /// False for a seat whose class never sends a response schema.
    fn sends_schema(&self, seat: &str) -> bool;
    /// A new bare provider for exactly this (seat, model).
    fn create(&self, seat: &str, model: &str) -> Option<Rc<dyn IAIProvider>>;
}

/// What the seats ask of the provider manager.
pub trait SeatManager {
    /// `(name, default model)` of every available provider.
    fn available_seats(&self) -> Vec<(String, String)>;
    fn allows_provider(&self, name: &str) -> bool;
}

struct ManagerSeats<M: ?Sized> {
    manager: Rc<M>,
    credentials: Vec<(String, ProviderCredential)>,
    base_urls: Vec<(String, String)>,
    deps: ProviderDeps,
}

impl<M: SeatManager + ?Sized> ProbeSeats for ManagerSeats<M> {
    fn list(&self) -> Vec<ConfiguredSeat> {
        self.manager
            .available_seats()
            .into_iter()
            .filter(|(name, _)| self.manager.allows_provider(name))
            .map(|(seat, configured_model)| ConfiguredSeat {
                seat,
                configured_model,
            })
            .collect()
    }

    fn sends_schema(&self, seat: &str) -> bool {
        seat != "ollama"
    }

    fn create(&self, seat: &str, model: &str) -> Option<Rc<dyn IAIProvider>> {
        let lookup = |record: &[(String, String)]| {
            record
                .iter()
                .find(|(k, _)| k == seat)
                .map(|(_, v)| v.clone())
        };
        let config = ProviderConfig {
            name: seat.to_owned(),
            credential: self
                .credentials
                .iter()
                .find(|(k, _)| k == seat)
                .map(|(_, c)| c.clone())
                .unwrap_or_default(),
            model: Some(model.to_owned()),
            base_url: lookup(&self.base_urls),
            // A probe asks for a listed model by name, which a subscription sends only when told to.
            account_listed_model: Some(true),
        };
        match create_provider(&config, &self.deps) {
            Ok(provider) => Some(provider),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("seat", seat);
                meta.insert("model", model);
                meta.insert("error", error.message.as_str());
                let _ = get_logger_safe()
                    .warn("No provider could be built for a model probe", Some(meta));
                None
            }
        }
    }
}

pub fn probe_seats<M: SeatManager + ?Sized + 'static>(
    manager: Rc<M>,
    credentials: Vec<(String, ProviderCredential)>,
    base_urls: Vec<(String, String)>,
    deps: ProviderDeps,
) -> Rc<dyn ProbeSeats> {
    Rc::new(ManagerSeats {
        manager,
        credentials,
        base_urls,
        deps,
    })
}
