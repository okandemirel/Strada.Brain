- Start: Sat Dec 26 03:55:52 UTC 2026

# W10-VLT1: the 36 files under `tests/vault`

A unit of tests. It ports the cases to the crates that hold the code under test and runs them on
the merged crates. No porting error showed.

## Files

| File under `crates/` | Lines | Originals |
|---|---|---|
| `sb-retrieval/tests/w10_vault_pure_test.rs` | 414 | chunker, chunker.cap, canvas-generator, ppr, query-pipeline, write-hook, discovery |
| `sb-retrieval/tests/w10_vault_adapter_test.rs` | 215 | embedding-adapter, embedding-adapter.batch |
| `sb-retrieval/tests/w10_vault_store_test.rs` | 96 | two sqlite-vault-store cases |
| `sb-retrieval/tests/w10_vault_policy_test.rs` | 136 | path-policy.binary |
| `sb-retrieval/tests/w10_vault_watcher_test.rs` | 117 | watcher.integration, watcher.symlink |
| `sb-retrieval/tests/w10_vault_registry_test.rs` | 72 | one vault-registry case |
| `sb-retrieval/tests/w10_vault_unity_test.rs` | 594 | unity-project-vault.*, self-vault, phase2.acceptance |
| `sb-retrieval/tests/w10_vault_obsidian_test.rs` | 531 | obsidian-vault, obsidian-vault.hardening |
| `sb-retrieval/tests/w10/mod.rs` | 26 | a child process with its own environment |
| `sb-config/tests/w10_vault_config_test.rs` | 34 | config |
| `sb-codeintel/tests/w10_vault_extractors_test.rs` | 235 | symbol-extractor.*, framework-types-compat |
| `sb-prompt/tests/w10_vault_context_test.rs` | 230 | acceptance, strada-knowledge-vault-path |
| `sb-tools/tests/w10_vault_file_read_test.rs` | 319 | file-read-vault-first, vault-hit-miss-telemetry |

`fixtures/sb-retrieval/W10-VLT1/`: `ported-tests.txt` (175 cases) and copies of
`tests/fixtures/{ts-mini,unity-mini}`.

## Changes outside tests, all additive

- `sb-retrieval`, `unity_project_vault/canvas_projection.rs` (+18) and `mod.rs` (+2):
  `fail_canvas_writes`, under `test-hooks` only. The original mocks `writeFileAtomic`; three
  hardening cases need the next canvas write to fail while the old file stays.
- `sb-prompt/Cargo.toml` (+1): `sb-retrieval` as a dev-dependency, so that the context cases run
  over a real project vault.

## Covered by earlier units

The vault tool cases (`vault-search-tool`, `.scoping`, `vault-tools`; the originals use fake
vaults) are in `sb-tools/tests/w6t2_vault_tools_outer_test.rs`. `hash` and most
`sqlite-vault-store` cases are in the W4-RET3 tests. W6-TOOL1 had run the file-read and telemetry
cases over a stand-in vault; they now also run over the real one.

## Left, with proof (10 cases here, 2 from W4-RET3)

| Code | Cases | Proof: `grep -rnE <x> src scripts web-portal/src`, tests excluded |
|---|---|---|
| object form of `buildProjectContext` [W6-04] | 5 | `buildProjectContext\(`: one caller, `orchestrator.ts:2054`, with a string |
| `VaultRegistry.query` [W4-11] | 1 + 2 | `(registry\|Registry)[!?]*\.query\(`: no hit |
| `markWikilinkResolved` [W4-11] | 1 | the definition only |
| `ObsidianVault.deleteNote` [W4-11] | 1 | `\.deleteNote\(`: only its own call of the client |
| `resetVaultFileReadStats` [W6-09a] | 1 | the definition only |
| `LegacyFrameworkPackageId` | 1 | a type-only case; the port has no such type |

For three of the five `buildProjectContext` cases (the flag on, a file added after `startWatch`,
and "asks the vault") the same assertion also runs on the live `build_vault_project_context`. The
other two test the `vault.enabled` flag and the legacy fallback, which exist only in the left form.

## Test counterparts that differ in method

- Parser loader: the port makes and drops its parser inside `sb_grammars::parse`, so "a fresh
  parser per call" is three parses, one of them of broken text, that do not disturb each other.
- `redactError`: private in both; reached through a write the file system refuses.
- Spies on `fullIndex` and `reindexFile`: the existing `before_reindex_file` hook.
- `listSymbolsForTest`: `find_symbols_by_name`.
- `VAULT_MAX_CHUNKS_PER_FILE`, `VAULT_EMBED_BATCH_SIZE`: read from the process environment by the
  port, so those cases run in a child process.

## Recordings and held-out inputs

No new recording: the unit asks for nothing beyond what a case needs, and every case states its
own expected values. Held-out inputs: see "Independent check".

## Await points

No async function was added or changed in product code. `publish` gained a branch under
`test-hooks` that returns before its one await, `write_file_atomic`.

## To run again elsewhere

Run on Linux only. To run on macOS: `w10_vault_watcher_test`, `w10_vault_unity_test`,
`w10_vault_context_test`, and the other `w10_*` files (links and temporary paths). Windows: the
watcher cases wait; the files that use links are `cfg(unix)`. `ported-tests.txt` lists the watcher
cases per platform.

## Independent check

Done by someone who did not write the unit. New inputs, drawn after the port, run on both sides:

| What | Compared | Differ |
|---|---|---|
| Unity, Self, DevKnowledge and Obsidian vaults over an invented tree (CRLF, byte order marks, other letters, broken sources, files over the chunk size): every result, event and log line | 392 scenarios (8 seeds of 49) | 0 |
| `src/vault`'s pure functions: chunker, ppr, fusion, packing, canvas, globs, path policy, redaction | 5130 | 0 |
| File checks, vault roots, discovery, write preparation, over a new tree (bytes around the binary limits, a character over the end of the sample, chained and looping links, folder names in other case, partial Unity roots) | 503 | 0 |
| Write hook, embedding adapter, summarizer, registry, scripted watcher | 440 (2 seeds) | 0 |
| Symbol extractors and the C# parsers beside them | 11742 | 0 |
| SQLite store | 90 scenarios (2 seeds) | 0 |
| `VAULT_MAX_CHUNKS_PER_FILE`, `VAULT_EMBED_BATCH_SIZE`: 20 values each, in child processes | 40 | 0 |
| `file_read` and `vault_file_read` over a real vault, with files that change in between | 1040 steps (2 seeds) | 0 |
| `build_vault_project_context` over none to six real vaults, exact text | 504 (2 seeds) | 0 |

All 175 cases (and the 2 of `src/vault/vault-registry.test.ts`) were read against their Rust tests,
the 38 credited to earlier units included; each left case's proof was searched again and holds.
The checker was stopped before reading the originals of `hash`; the writer read them: the three
properties are asserted by the W4-RET3 tests, "differs for different inputs" on other inputs.
Nothing in product code changed. `fail_canvas_writes` stays: a write that fails while the old file
stays needs it (permissions do not bind root), and no normal dependency turns `test-hooks` on.

Changed in the tests (only the first has a mutation that the old test missed; the others put back
what the original case states):

- `w10_vault_obsidian_test`: the `obsidian-vault.test.ts` cases use a store that is not semantic, as
  the original's. With a semantic one the query case passed on vector hits alone: with `search_fts`
  made to find nothing, the old test passed and the new one fails.
- The same file: `PRAGMA foreign_keys` is asserted again, the second round of syncs must succeed,
  the query that fills the edge cache has the original's default `topK`, and the home folder comes
  from `home_dir`.
- `w10_vault_file_read_test`: the read without a registry passes `offset` too, as the original.

Left as they are, as no assertion depends on them: the vector stores of the phase 2 cases (they do
not query) and the score the store of the ppr cases gives, the model name and size of the adapter
cases' provider, and the name of the file outside the vault in the telemetry cases. Not run on macOS.

## Gates

On Linux with Node 26.15.0, after merging `origin/feat/rust-port` (merge 18fdc0d56), debug
information and incremental builds off (the disk allowance does not hold the full build):

- `cargo fmt --all --check`: passes.
- `cargo clippy --all-targets -- -D warnings`: passes.
- `cargo test --workspace --no-fail-fast`: 4886 passed, 0 failed, 7 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

Commits that reached `origin/feat/rust-port` while these ran are not merged.

- End: Sat Dec 26 06:38:08 UTC 2026
