- Start: Wed Dec 30 08:53:00 UTC 2026

# W10-SET2: terminal setup wizard

## Files (`src/core/terminal_wizard/`, original `src/core/terminal-wizard.ts`, 1672 lines)

| Rust | Lines |
|---|---|
| `mod.rs` | 167 |
| `prompt.rs` | 61 |
| `system.rs` | 216 |
| `web_launch.rs` | 313 |
| `catalog.rs` | 215 |
| `answers.rs` | 350 |
| `env_render.rs` | 203 |
| `interview.rs` | 758 |

Tests: `tests/w10_set2_cases.rs` (879), `w10_set2_heldout.rs` (249), `w10_set2_replay.rs` (560).

Kept for `setup --web`: `mod.rs` (method choice, web branch), `web_launch.rs`, `prompt.rs`,
`system.rs`.

On the owner list [W10-01]: `catalog.rs`, `answers.rs`, `env_render.rs`, `interview.rs`. To
remove them: the four files, their `mod` and `pub use` lines and the `interview::run` call at the
end of `run` in `mod.rs`. Nothing the web path uses is in them.

## Already ported code used

The terminal and `readline` are `sb_channels`' (`Terminal`, `StdTerminal`); the dependencies of
the wizard are the web wizard's `WizardDeps`; `dir_has_built_assets`, the preflight, chain
readiness, `persist_setup`, the Strada dependency functions and the launcher guidance.
The original imports `setup-env-persistence` from `core/`, so the port is
`sb_config::core::setup_env_persistence`.

## Changes to lower crates

None. `sb-app` now depends on `sb-channels` (`Cargo.lock` gains that line).

## Left out

- [W10-07] the Node upgrade flow: `nodeSupportsWebPortalBuild`, `resolveNvmDir`, `commandExists`,
  `NodeUpgradeStrategy`, `shellEscape`, `buildShellCommand`, `getSuggestedNodeUpgradeCommand`,
  `resolveNodeUpgradeStrategy`, `buildWebSetupUpgradeShellScript`, `promptForWebSetupUpgrade`, the
  `needsNodeUpgrade` answer and its branch. Also `continueWebSetupAfterNodeUpgrade` (928-964),
  which the unit text does not list: `grep -n continueWebSetupAfterNodeUpgrade
  src/core/terminal-wizard.ts` shows its one call inside the left-out branch, and it runs the
  left-out script builder. Proof run again: `sed -n 9,18p src/index.ts` is the same version rule;
  `grep -rn "core/terminal-wizard" src scripts package.json | grep -v test` names `index.ts` only.
- [W10-27] `detectProvider`, `OPENCODE_PLATFORM_CHOICES`: `grep -rnw
  "detectProvider\|OPENCODE_PLATFORM_CHOICES" src` finds the definitions and tests only.

`codeRoot` is kept: npm runs in the install folder.

## Not wired

`strada setup` still goes to Node (`sb-door`). `run_terminal_wizard` with
`TerminalWizardDeps::process` is what composition calls, then starts the app with the wizard it
returns.

## Await points of the async functions

- `run_terminal_wizard`, `run`: the method question; the fallback question; the launch
  (`start`); the interview.
- `interview::run` and its parts (split off one original function, awaited directly): each
  question; the MCP install (`start`); the preflight (`start`); the overwrite question;
  `persist_setup` (`start`).
- `ask_with_retry`: each question.
- `launch_web_setup_wizard`: the port search, `create_wizard`, `listen`, `wait_for_url_ready`,
  `wait_for_completion`.
- `find_available_setup_wizard_port`: each `can_use_port`. `can_bind_localhost_port`: the bind.
- `wait_for_setup_url_ready`: both fetches together, the body, the 150 ms sleep.
  `response.json()` is `text()` then a parse.

## Differences from the original that remain

- At a terminal the line discipline edits the line; `readline` puts the terminal in raw mode. No
  cursor keys or history, Ctrl+D on a line that has text does not delete, Ctrl+C echoes `^C`.
  Ctrl+C closes the interface as there, checked on a pseudo-terminal.
- While `npm` runs, the thread that reads standard input still reads; Node's does not, so input
  typed then may not reach `npm`.
- A name of `Object.prototype` handed straight to an exported lookup is an unknown name here. No
  setup run reaches it: every answer is checked against a list first.
- `ensure_web_setup_assets_ready` passes the wizard's environment to `npm`.

## Proof

- Recorded from the original with Node 26.15.0 (`rust/fixtures/sb-app/W10-SET2/`): `wizard.json`,
  28 `strada setup` runs driven over a pipe, one answer per prompt: the output, the exit code, the
  `.env`, the programs started (fake `npm`, `git`, browser opener on `PATH`) and the provider
  calls. `w10_set2_replay.rs` runs the same over the real terminal reader and `process.exit`.
  The recording needs `listen`, which `record.mjs` forbids, so `record.sh` runs it.
- Recorded again under a load of about 40 on 4 cores: both files came out byte for byte the same.
- Original cases: 54, 42 ported, 12 left with their left-out code (`ported-tests.txt`). No earlier
  unit had left a case for this file.
- Independent check (another writer, its own inputs): 19 more runs (`heldout-wizard.json`), odd
  inputs of the exported functions (`pure/`, `w10_set2_heldout.rs`), Ctrl+C and Ctrl+D on a Linux
  pseudo-terminal. It repaired: a project path with `..` (walked as `realpathSync` of Node 26.15.0
  walks it), and Ctrl+C when input is a terminal but output is not (the process dies by the
  signal).

## Waiting for macOS and Windows

A real terminal (line editing, Ctrl+C, Ctrl+D) and a real browser on both; on Windows the
`cmd /c start` line, `npm.cmd` through the shell and drive-letter paths. The replay is
`cfg(unix)`, recorded on Linux, and runs again on macOS.

## Gates

On Linux with Node 26.15.0, after merging `origin/feat/rust-next` (`47deafd7b`, W10-WEB2):

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass.
- `cargo test --no-fail-fast`, whole workspace: 13719 passed, 1 failed, 13 ignored (none in this
  unit). The failure is `sb-budget`'s `no_file_outside_the_allowlist_calls_a_provider_directly`,
  which names `sb-engine/src/agent_core/engine/review.rs` lines 273 and 529. It fails the same
  way on a clean checkout of `47deafd7b`; neither file is this unit's.
- `npx vitest run src/tests/provider-key-literals.test.ts`: pass.
- The workspace run came before the last changes, which are in `sb-app` only; no other crate
  depends on it (`cargo tree -i sb-app`). After them: fmt, clippy of `sb-app`, `cargo test -p
  sb-app` (391 passed, 0 failed) and the key-literal test pass.

- End: Wed Dec 30 11:56:01 UTC 2026
