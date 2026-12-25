- Start: Fri Dec 25 02:38:24 UTC 2026

# W2-CFG1: config schema, types and loader

## Files

| TypeScript | Rust (`rust/crates/sb-config/src/config/`) |
|---|---|
| `config-schema.ts` (1193 lines) | `config_schema/`: `parse`, `schema/<domain>`, `validate`, `registry` |
| `config-types.ts` (986) | `config_types/`: `env_names`, `types/<domain>`, `defaults`, `app_config` (`Config`), `dump` |
| `config.ts` (1978) | `config/`: `env_source`, `mcp_file`, `paths`, `assemble/<section>`, `capacity`, `overlay`, `credentials`, `loader` |
| `campaign-settings.ts` (105) | `campaign_settings.rs` |
| `model-selection-settings.ts` (139) | `model_selection_settings.rs` |
| `retired-settings.ts` (35) | `retired_settings.rs` |
| `scope-gate-mode.ts` (38) | `scope_gate_mode.rs` |
| `bind-host.ts` (56) | `bind_host.rs` |

`Config::to_value` gives the config dump: the members in the order the original builds them,
`undefined` members included.

Outside the unit's own files: `src/lib.rs` gained `pub mod config;`, `Cargo.toml` gained
`sb-contracts` and `thiserror`. No lower crate changed.

## Left out or folded

Each proof was checked with a search of `src` and `scripts`.

- A3: `secretPatterns` and its types, `hasRequiredApiKeys`, `checkChannelConfig`,
  `ConfigValidationError`. Named only in `config.ts`, its tests and `src/config/README.md`.
- A4: the type-only unions `EnvVarName`, `EnvVarMap`, `AIProviderName`, `RawConfig`,
  `CampaignEnvVarName`, `ModelEnvVarName`. `scripts/audit-env-coverage.mjs` names `EnvVarName`
  in a comment only.
- A8: `narrativeEnabled`, `narrativeThrottleMs`. Named only in `config-types.ts`.
- C6: `rag.docRag`. Read once (`core/bootstrap.ts:812`, `?.enabled !== false`) and set nowhere,
  so the reader takes the default.

The seven settings on the owner list are parsed, validated and dumped as before.

## Async functions

None. No file of this unit has an `async` function, an `await` or a `.then`; the Rust code adds
none.

## How the process's inputs are passed

`config::Host` carries what `config.ts` takes from its process: the environment, working
directory, home, platform, time zone and the `console.warn` sink. `process_host()` fills it from
the real process. The `.env` is read on its first call, where the original reads it at import.
The Rust program's own folder stands for the folder of `import.meta.url`, as in `sb-app`.

The cache is one per thread (`ConfigCache`, behind `load_config` and its neighbours).

## Where the types differ from the original

- `DelegationTypeConfig` (`sb-contracts`) holds `String`: a lone surrogate written as an escape
  in `DELEGATION_TYPES` becomes U+FFFD.
- Where the runtime knows no time zone, the zone is `""` and the dump writes `undefined`.

## Proof

- `rust/fixtures/sb-config/W2-CFG1/record.ts` records 841 cases from the original with Node
  26.15.0 into `cases.json`; `tests/config_replay.rs` replays them. They hold full dumps, hand
  cases for loading, every variable against each of a list of values, 250 random environments,
  `validateConfig` on records of its own, and the small functions. This is the boot matrix.
- Held out: the same script with `SB_SEED=7` and `SB_SEED=991234`, both recorded after the
  port was written. All cases equal (`SB_CASES=<file> cargo test -p sb-config --test config_replay`).
- `rust/fixtures/sb-config/W2-CFG1/ported-tests.txt` lists every test by name. Left there: the
  five listener cases of `bind-host.test.ts`, whose servers a later wave ports. Dropped: the two
  A3 cases.
- No case's result is the system's own print. The tests make symbolic links and take the real
  path of their temp folder, so a linked `/tmp` does not change what they compare.
