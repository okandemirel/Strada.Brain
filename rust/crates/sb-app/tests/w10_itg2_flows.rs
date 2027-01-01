//! W10-ITG2: the integration flows of `src/tests/integration`, one module for each original.

#![allow(clippy::unwrap_used, clippy::large_futures)]

#[path = "w10_itg2_flows_support/mod.rs"]
mod support;

#[path = "w10_itg2_flows/auto_updater_flow.rs"]
mod auto_updater_flow;
#[path = "w10_itg2_flows/bootstrap_rows.rs"]
mod bootstrap_rows;
#[path = "w10_itg2_flows/error_recovery.rs"]
mod error_recovery;
#[path = "w10_itg2_flows/file_build_flow.rs"]
mod file_build_flow;
#[path = "w10_itg2_flows/multi_channel.rs"]
mod multi_channel;
#[path = "w10_itg2_flows/node_gate_run.rs"]
mod node_gate_run;
#[path = "w10_itg2_flows/rag_search.rs"]
mod rag_search;
#[path = "w10_itg2_flows/strada_unity_fixture.rs"]
mod strada_unity_fixture;
#[path = "w10_itg2_flows/telegram_flow.rs"]
mod telegram_flow;
#[path = "updater_common/mod.rs"]
mod updater_common;
