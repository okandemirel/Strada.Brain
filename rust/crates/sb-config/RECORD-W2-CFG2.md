# W2-CFG2 port record: dependencies, setup state, catalog

- Start: Fri Dec 25 05:01:24 UTC 2026

## Files and lines

| Original | lines | Port (rust/crates/sb-config/src) | lines |
| --- | ---: | --- | ---: |
| src/common/setup-state.ts | 314 | common/setup_state.rs (+ setup_state_welcome/*.md) | 213 |
| src/common/web-static-dir.ts | 46 | common/web_static_dir.rs | 34 |
| src/config/config-catalog.ts | 371 | config/config_catalog/{mod,rules}.rs | 361 |
| src/config/package-checkout.ts | 28 | config/package_checkout.rs | 18 |
| src/config/strada-deps.ts | 1472 | config/strada_deps/{mod,detect,manifest,mcp,install}.rs, matrix/{mod,spec,rows,report}.rs | 2503 |
| src/core/bind-host.ts | 9 | core/bind_host.rs (folded, C1) | 3 |
| src/core/setup-env-persistence.ts | 29 | core/setup_env_persistence.rs (folded, C2) | 3 |
| src/core/setup-env-reload.ts | 34 | core/setup_env_reload.rs | 68 |

The welcome texts and the catalog rules were generated from the TypeScript by script.

## Left out or folded

- C1, `core/bind-host.ts`: the file is one `export ... from "../config/bind-host.js"`.
- C2, `core/setup-env-persistence.ts`: the file is one `export ... from "../common/setup-env-persistence.js"`,
  which sb-config already had; `core/setup-env-persistence.test.ts` was already ported.

## Changes outside this unit's files

- sb-contracts (not additive; the task asked for it): `DelegationTypeConfig.system_prompt` is
  `Option<JsString>`, so a lone surrogate survives. `tests/delegation_types_test.rs` follows.
- sb-config, W2-CFG1 files: `dotenv.rs` (`EncryptedVault`, `check_vault`), `config/config/loader.rs`
  and `assemble/mod.rs` (the vault stop), `assemble/agents.rs` and `config_types/dump.rs` (the field
  above), `config/config/paths.rs` and `mod.rs` (`realpath_sync` is crate-visible and takes the cwd).
- sb-app: `overlay_dotenv` asks about the vault; `prepare` returns `PrepareError`.

## Differences and limits

- Encrypted `.env.vault`: the dotenv library's decryption is not ported. With `DOTENV_KEY` set and
  the vault present, startup stops with a message naming the file (required by the task).
- `describe_config_entry` and `build_post_setup_welcome_message`: for a key or language that is a
  member of `Object.prototype` (`constructor`, `toString`, ...) the original returns that member,
  which these types cannot hold; the port answers with the default. The catalog's keys are the
  members of a loaded config, and the one caller of the welcome message passes the language of a
  bootstrap `buildPostSetupBootstrap` made, which is one of eight codes.
- Text that holds half of a surrogate pair: V8's `JSON.parse` message about a `manifest.json` with
  a stray character above U+FFFF names half of it, and a catalog key can hold one. `JsError.message`
  and `ConfigCatalogEntry.key` are UTF-8, so both show U+FFFD here.
- A `version` of a `package.json` made of more than 1000 nested arrays is refused as V8 refuses one
  that is deeper still; 3000 pass in Node.
- `run_exec_file`: the original runs `npm.cmd` through a shell on Windows. sb-proc has no shell
  option, so `installer_invocation` says so and the runner does not. Paths are posix.
- A `manifest.json` nested deeply enough to overflow Node's `JSON.stringify` is written here
  (the port's stringify is iterative).
- `git` calls that the original makes with `execFileSync` go through a blocking runner in
  `strada_deps/detect.rs` with the same 3 s bound and 1 MiB buffer.

## Async functions and their await points

| Original | awaits | Port | awaits |
| --- | --- | --- | --- |
| `installStradaDep` | 1: `runExecFile("git", submodule add)` | `install_strada_dep` | 1: the same |
| `installStradaMcpSubmodule` | 2: `git submodule add`, then `npm install` | `install_strada_mcp_submodule` | 2: the same, in order |
| `runExecFile` | not async; returns a promise | `run_exec_file` | not async; returns a `Task` |

The other files of the unit have no async function and no await.

## Proof

- Recorded with Node v26.15.0 from the original: `rust/fixtures/sb-config/W2-CFG2/record.ts` writes
  `cases.json` (setup state, static dir, catalog, env reload, version parsing, invocations,
  checkouts, matrix worlds, install worlds with recorded collaborator calls) and
  `case_sensitive.json` (worlds with capitalised folder names). `tests/w2_cfg2_replay.rs` replays
  them; the second runs on Linux only, because a folding file system changes the original's answer.
  Strings over 5000 units are kept as their ends and length on both sides.
- Held-out recordings made after the port was written (`SB_SEED=7` and `SB_SEED=991234`) replayed
  equal through `SB_CASES`.
- `ported-tests.txt` names a counterpart for every `it` of the five test files; none is left.
- A second comparison: about 800 cases drawn apart from `record.ts` (project path spellings, links
  and folders in place of files, commands that fail in other ways, invalid manifests,
  `localeCompare` near-ties, `.env` paths), and 1220 of its random worlds on new seeds, all with the
  `git` and `which` calls of the scans in order. It found that the installers took an empty project
  path for the working directory; Node cannot start `git` there. Repaired, held by
  `strada_deps_test::an_empty_project_path_is_no_git_repo`. The rest replayed equal, but for keys and
  messages named under "Differences and limits".
- The warning of a `DOTENV_KEY` without a vault is compared with the original's by sb-app's
  `shadow_preset::a_dotenv_key_without_a_vault_is_said_as_the_original_says_it`.
- Not exercised: a real remote clone, a real Unity editor, macOS and Windows.
