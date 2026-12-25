//! Configuration: the system presets, the `preset` command and the merge-and-save of `.env`
//! (`config/presets.ts`, `config/preset-cli.ts`, `common/setup-env-persistence.ts`).

pub mod config;
pub mod dotenv;
pub mod env_file;
pub mod preset_cli;
pub mod presets;
