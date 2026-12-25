//! The shared-instance management model of `instance-access.ts`: an identity sees and controls
//! its own traffic; only the instance owner configures or controls the instance itself; an
//! unattributed request is granted only where there is nobody to be separated from. Pure:
//! callers enforce.

pub mod commands;
pub mod model;
pub mod routes;
