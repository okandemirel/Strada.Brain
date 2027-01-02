//! `verifier-pipeline-unverifiable.test.ts` over the real loop and the real `file_write`: the
//! cases of sb-verify, with the steps recorded by
//! `record_step_results_and_check_reflection` from what the tool answers.
#![allow(clippy::unwrap_used)]

#[path = "../../sb-verify/tests/verifier_pipeline_unverifiable.rs"]
mod cases;
#[path = "unverifiable_real_loop/mod.rs"]
mod the_loop;
