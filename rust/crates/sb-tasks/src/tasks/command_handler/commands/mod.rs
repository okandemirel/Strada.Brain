//! One handler per command group.

mod autonomy;
mod campaign;
mod dispatch;
mod model_routing;
mod persona;
mod tasks;
mod vault_shell;

pub use dispatch::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
pub(super) use dispatch::{joined, lossy};
