//! Owner list W10-32: three timing histograms that are published and never measured.

use std::rc::Rc;

use super::PrometheusMetrics;
use super::registry::{Histogram, NotANumber};

pub struct Timing {
    pub(super) request: Rc<Histogram>,
    pub(super) llm: Rc<Histogram>,
    pub(super) message: Rc<Histogram>,
}

impl Timing {
    pub fn new() -> Self {
        Self {
            request: Histogram::new(
                "strada_request_duration_seconds",
                "Request processing duration in seconds",
                &[
                    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
                ],
            ),
            llm: Histogram::new(
                "strada_llm_latency_seconds",
                "LLM API latency in seconds",
                &[0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0],
            ),
            message: Histogram::new(
                "strada_message_duration_seconds",
                "Full message processing duration in seconds",
                &[0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0],
            ),
        }
    }
}

impl PrometheusMetrics {
    pub fn record_llm_latency(
        &self,
        provider: &str,
        model: &str,
        duration_ms: f64,
    ) -> Result<(), NotANumber> {
        let labels = [("provider", provider), ("model", model)];
        self.0.timing.llm.observe(&labels, duration_ms / 1000.0)
    }

    /// `status` is `success` or `error`.
    pub fn record_message_duration(
        &self,
        status: &str,
        duration_ms: f64,
    ) -> Result<(), NotANumber> {
        let labels = [("status", status)];
        self.0.timing.message.observe(&labels, duration_ms / 1000.0)
    }

    pub fn record_request_duration(
        &self,
        method: &str,
        duration_ms: f64,
    ) -> Result<(), NotANumber> {
        let labels = [("method", method)];
        self.0.timing.request.observe(&labels, duration_ms / 1000.0)
    }
}
