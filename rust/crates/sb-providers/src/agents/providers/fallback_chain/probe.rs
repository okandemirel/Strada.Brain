//! The recovery probe of a member that just left its cooldown.

use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    AskedModel, OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::agents::providers::lost_usage::forget_billed_usage;
use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_log::{Meta, get_logger};
use sb_rt::{AbortSignal, Task, start};

use super::Inner;
use super::classify::{sanitized, threw};
use crate::agents::providers::provider_health::SuccessKind;
use crate::agents::providers::selection::chain_model_failure::is_credential_rejection;

impl Inner {
    /// Asks `prober` one small question; the verdict is recorded for the seat `seat`.
    async fn probe(
        self: Rc<Self>,
        seat: Rc<dyn IAIProvider>,
        prober: Rc<dyn IAIProvider>,
        probe_at: usize,
    ) -> Result<(), AppError> {
        let served = self.attempt_meta.get(probe_at).map(|meta| AskedModel {
            provider: meta.provider.clone(),
            model: Some(meta.model.clone()),
        });
        let asked = async {
            let budget = AbortSignal::timeout(Self::probe_budget_for(&prober)).map_err(threw)?;
            billed_chat(
                prober,
                ProviderCallBilling::Ownerless(OwnerlessBilling {
                    purpose: "provider-health-probe".to_owned(),
                    ownerless: BudgetSource::Daemon,
                    campaign_id: None,
                    served,
                }),
                JsString::from("Reply with OK"),
                vec![ConversationMessage::User(UserMessage {
                    content: UserContent::Text(JsString::from("health check")),
                })],
                Vec::new(),
                Some(ProviderCallOptions {
                    signal: Some(budget),
                    ..ProviderCallOptions::default()
                }),
            )
            .await
        };
        let name = seat.name();
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        if let Err(error) = asked.await {
            let message = error.message.clone();
            // A probe failure earns the same cooldown class a real attempt would.
            if is_credential_rejection(&error)? {
                let successor = self.health.live_successor(&self.names(), &name);
                self.health
                    .record_credential_rejected(&name, &message, Some(successor))
                    .map_err(threw)?;
            } else {
                self.record_seat_failure(&seat, &error, &message)?;
            }
            let mut meta = Meta::new();
            meta.insert("provider", name);
            meta.insert("error", sanitized(&message)?);
            let _ = logger.warn("Provider health probe failed, skipping", Some(meta));
            // It was billed by the probe call; the chain may rethrow it.
            return Err(forget_billed_usage(error));
        }
        self.health.record_success(&name, SuccessKind::Probe);
        let mut meta = Meta::new();
        meta.insert("provider", name);
        let _ = logger.info(
            "Provider health probe succeeded (probe-only recovery)",
            Some(meta),
        );
        Ok(())
    }

    /// Starts the shared probe of a seat and lists it while it runs.
    pub(super) fn begin_probe(
        self: &Rc<Self>,
        seat: Rc<dyn IAIProvider>,
        prober: Rc<dyn IAIProvider>,
        probe_at: usize,
    ) -> Task<Result<(), AppError>> {
        let name = seat.name();
        let probe = start(self.clone().probe(seat, prober, probe_at));
        let id = self.probes.get() + 1;
        self.probes.set(id);
        self.probing
            .borrow_mut()
            .insert(name.clone(), (id, probe.clone()));
        // `probe.then(clear, clear)`
        let (inner, settled) = (self.clone(), probe.clone());
        start(async move {
            let _ = settled.await;
            let mut probing = inner.probing.borrow_mut();
            if probing.get(&name).is_some_and(|(have, _)| *have == id) {
                probing.remove(&name);
            }
        });
        probe
    }

    pub(super) fn probe_in_flight(&self, name: &str) -> Option<Task<Result<(), AppError>>> {
        self.probing
            .borrow()
            .get(name)
            .map(|(_, probe)| probe.clone())
    }
}
