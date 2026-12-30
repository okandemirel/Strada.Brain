//! Automatic deployment (`src/daemon/deployment/`), off by default. On the owner list: this
//! directory, the two deploy files under `triggers` and `propose_deployment.rs` go together.

pub mod deployment_executor;
pub mod deployment_types;
pub mod logger;
pub mod readiness_checker;
pub mod validate_script_path;
