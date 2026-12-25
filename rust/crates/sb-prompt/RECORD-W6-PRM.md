- Start: Fri Dec 25 20:43:37 UTC 2026

# W6-PRM: prompt text

## Ported

| Original (`src/`) | Rust (`rust/crates/sb-prompt/src/`) |
|---|---|
| `agents/context/strada-knowledge.ts` | `agents/context/strada_knowledge/`: `prompts/static`, `prompt_sections/{identity,vault,project,deps}` |
| `agents/orchestrator-context-builder.ts` | `agents/orchestrator_context_builder/`: `context/{layers,assembler,artifact_ledger}`, `collaborators` |
| `agents/orchestrator-text-utils.ts` | `agents/orchestrator_text_utils/` (`stripVisibleProviderArtifacts` re-exported from sb-values) |
| `agents/orchestrator-trajectory-replay.ts` | `agents/orchestrator_trajectory_replay.rs` |
| `agents/paor-prompts.ts` | `agents/paor_prompts.rs` |
| `agents/soul/soul-loader.ts`, `soul/index.ts` | `agents/soul/` |
| `agents/tool-schema-budget.ts`, `unknown-tool-hint.ts` | the files of the same names |

`js.rs` holds the crate's helpers over sb-js. The static texts in `prompts/static.rs` were written
out from the evaluated TypeScript constants.

## Left out or folded, with the proof's search

- W6-03 `SoulLoader.switchProfile`, `switchInFlight`: `grep -rn switchProfile src` finds the
  definition and an interface member in `dashboard/server-types.ts:160`; `grep -rn "\.switchProfile"`
  finds no caller outside tests. `get_active_profile` stays. `delete_profile` keeps the branch for the
  active profile, which nothing can reach now.
- W6-04 the vault-aware `buildProjectContext`: the one production call (`orchestrator.ts`) passes a string.
- W6-19b the builder's `embeddingProvider` (declared, never read) and the boolean form of
  `buildToolUsageHints` (the one caller passes `describeVaultAvailability()`). The decomposer's part
  is W6-GOAL's.
- W6-15 one `build_project_world_memory_layer`, used by the builder and by the replay.
- W6-23 the replay's "nothing to replay" branch. The function still returns a `TrajectoryReplayContext`.

## Await points

Each row: the original's awaits in order, which the Rust function makes in the same order. A function
of the original that is not listed awaits nothing and is a plain `fn` here.

| Function | Awaits |
|---|---|
| `SoulLoader.initialize` | `loadFile(default)`, `loadFile` per override, `readdir(profiles)`, `readdir(custom)` (`mkdirSync` before it is not awaited) |
| `validateFilePath` | `realpath(base)`, `realpath(file)` |
| `loadFile` | `validateFilePath`, `readFile` |
| `getProfileContent` | `validateFilePath`, `readFile` |
| `saveProfile` | `validateCustomProfilePath`, `writeFile` |
| `deleteProfile` | `validateCustomProfilePath`, `unlink`, `loadFile(default)` in the active branch |
| `buildVaultProjectContext` | `Promise.allSettled` over every vault's `query` |
| `buildProjectWorldMemoryLayer` | `getCachedAnalysis` |
| `buildContextLayers` | `Promise.all` of the project/world layer and `retrieve(..).catch` |
| `buildSystemPromptWithContext` | `buildContextLayers`, `ragPipeline.search` |
| `buildTrajectoryReplayContext` | `buildProjectWorldMemoryLayer` |

## Choices, stand-ins and limits

- Collaborators are traits in `collaborators.rs` (`TaskExecutionReader`, `TrajectoryInsights`,
  `RuntimeArtifactMatcher`, `AutonomyGate`, `SoulContent`), implemented for the lower crates' types;
  `ExecutionRecords`, `IdentityLinkResolver` and `ProjectVault` likewise. `runtimeArtifactMatches` is
  `ArtifactLedger`, an ordered map.
- `fs.watchFile` has no sb-rt counterpart: the soul loader polls with `set_interval` and compares
  what libuv's poller compares (errno for a failed `stat`). Outside Unix only the time and size are
  compared.
- Types of lower crates are narrower than JavaScript's values, so a lone surrogate cannot reach a
  `ToolDefinition` description or a `TaskExecutionMemory` summary. SQLite keeps UTF-8, so the store
  gives none back. The project/world fingerprint, cut at 220 units, can end in half a pair; the
  replay context and the insight query hold it as UTF-8, so there the half is U+FFFD.
- The original asks `typeof memoryManager.retrieve === "function"`; `IMemoryManager` always has it.
- In the original a logger call that threw inside the `try` of `saveProfile` or `deleteProfile` would
  be answered as a failed save or delete; here the error goes to the caller. No input found makes the
  logger throw on those lines.
- `sb-sqlite` is a dev-dependency (not in the unit's list): the artifact-ownership cases drive a real
  `LearningStorage`.
- Changed outside the unit's files: `rust/Cargo.lock`.

## Proof

- `tests/replay.rs`: 1343 recorded cases (`scenarios.json`) and 733 held-out ones (`heldout.json`,
  `SB_SEED=918273`, recorded after the port was committed) from `record.ts` in
  `rust/fixtures/sb-prompt/W6-PRM/`: results, error text, collaborator calls in order, log lines.
  The soul cases run on real files; the prompt and replay cases on stand-in collaborators.
- `tests/ported.rs`: the original's cases by name, listed in `ported-tests.txt`.
- Recorded log lines are taken at the call, not from winston's ring, which lags in a tight loop.

## Checker

- Read each original beside its port; checked the left-out list against the callers in `src/`.
- `checker.json` (340 cases, from `checker.ts`): directives in upper case, Turkish upper case, NFD and
  with long s and the Kelvin sign, odd spaces, lone surrogates and cuts at any unit; tool names
  likewise; the soul loader with folders, files, links in, out, nowhere and to themselves where a file
  or folder should stand, the project behind a link, and the errors of saving into those.
- Not committed: about 100 000 mutated cases of every operation of `record.ts` (NaN, negative,
  fractional and huge numbers among them), texts of one repeated piece up to 3000 units, and the
  number of microtask ticks of the vault context, the system prompt and the replay context. No
  difference.
- Repaired: a watch interval that is no uint32 (fractional, negative, NaN, too large) watches nothing,
  as `fs.watchFile` throws for it, and one longer than a timer can wait no longer polls at once
  (`tests/checker.rs`). An unused slot of the watched `stat` is gone.
- The recordings need the pinned Node 26: an older one sorts short lists with NaN timestamps otherwise.
- Gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and
  `npx vitest run src/tests/provider-key-literals.test.ts` pass; `origin/feat/rust-port` had nothing new to merge.
- End: Fri Dec 25 21:59:20 UTC 2026
