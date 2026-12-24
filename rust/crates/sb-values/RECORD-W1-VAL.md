# W1-VAL: pure values and functions

- Start: Thu Dec 24 22:31:12 UTC 2026

## Files and line counts

| Original | lines | Port, rust/crates/sb-values/src | lines |
| --- | ---: | --- | ---: |
| src/agents/autonomy/terminal-key.ts | 108 | agents/autonomy/terminal_key.rs | 155 |
| src/agents/autonomy/terminal-outcome.ts | 216 | agents/autonomy/terminal_outcome.rs | 263 |
| src/agents/context/strada-api-reference.ts | 292 | agents/context/strada_api_reference.rs | 18 |
| src/agents/context/strada-work-division.ts | 15 | agents/context/strada_work_division.rs | 3 |
| src/agents/leaked-reasoning.ts | 27 | agents/leaked_reasoning.rs | 34 |
| src/agents/multi/workspace-lease-sidecar-files.ts | 11 | agents/multi/workspace_lease_sidecar_files.rs | 4 |
| src/agents/resilience-messages.ts | 125 | agents/resilience_messages.rs | 217 |
| src/campaign/negation-scope.ts | 127 | campaign/negation_scope.rs | 239 |
| src/channels/channel-spec.ts | 54 | channels/channel_spec.rs | 58 |
| src/common/attachment-placeholders.ts | 15 | common/attachment_placeholders.rs | 13 |
| src/common/capability-contract.ts | 54 | common/capability_contract.rs | 93 |
| src/common/constants.ts | 315 | common/constants.rs | 300 |
| src/common/cost-model.ts | 231 | common/cost_model.rs | 283 |
| src/common/errors.ts | 564 | common/errors.rs | 259 |
| src/common/launcher-guidance.ts | 86 | common/launcher_guidance.rs | 78 |
| src/common/setup-contract.ts | 144 | common/setup_contract.rs | 118 |
| src/common/token-estimator.ts | 73 | common/token_estimator.rs | 56 |
| src/tasks/interruption.ts | 32 | tasks/interruption.rs | 33 |
| src/utils/error-messages.ts | 150 | utils/error_messages.rs | 209 |
| src/agents/autonomy/constants.ts (moved-in declarations) | - | agents/autonomy/constants.rs | 4 |
| src/agents/orchestrator-runtime-utils.ts (moved-in declarations) | - | agents/orchestrator_runtime_utils.rs | 32 |
| src/agents/orchestrator-supervisor-routing.ts (moved-in declarations) | - | agents/orchestrator_supervisor_routing.rs | 20 |
| src/agents/orchestrator-text-utils.ts (moved-in declarations) | - | agents/orchestrator_text_utils.rs | 16 |
| src/campaign/campaign-planner.ts (moved-in declarations) | - | campaign/campaign_planner.rs | 584 |
| src/campaign/producer-evidence.ts (moved-in declarations) | - | campaign/producer_evidence.rs | 3 |
| src/campaign/scope-types.ts (moved-in declarations) | - | campaign/scope_types.rs | 3 |
| src/dashboard/workspace-routes.ts (moved-in declarations) | - | dashboard/workspace_routes.rs | 66 |
| src/supervisor/supervisor-feedback.ts (moved-in declarations) | - | supervisor/supervisor_feedback.rs | 34 |

Also: agents/context/strada_api.json (`JSON.stringify(STRADA_API, null, 2)`), js_regex.rs and the
`mod.rs` files. `common/text-formatting.ts` was ported before (`sb_values::text_formatting`).

Changed outside the unit's own files: `sb-values/Cargo.toml` (sb-log), `lib.rs`, `Cargo.lock`.
Lower crate changed, additive: sb-js has `to_lower_case` (`text.rs`, over `is_unassigned` in
`jsre/mod.rs`). Rust 1.100 knows Unicode 18 and Node 26.15 knows 17, so `str::to_lowercase` maps
letters that Node leaves alone. `requirementTokens` uses it; the other `toLowerCase` calls of the
unit look a name up in a table of ASCII words, where the two cannot give different answers.

## Left out, with the proof

Each name was searched as a word in src/, scripts/, web-portal/src and the launchers, test files
and the declaring file aside.

- [A2] errors.ts: the 21 classes listed, isOperationalError, isErrorOfType, wrapError,
  asyncHandler, toUserMessage, fromZodError. Found only in common/README.md; `TimeoutError` also
  in core/daemon-dashboard-client.ts, where it is the name of a DOMException, not this class.
- [A3] constants.ts: the ten tables and the aliases of lines 309-315. Table names are found only
  in common/README.md. MAX_SESSIONS, MAX_TOOL_RESULT_LENGTH, TYPING_INTERVAL_MS, MAX_FILE_SIZE
  and MAX_LINES occur elsewhere as other files' own names; no file imports them from constants.
- [A18] getSourceUninstallCommand, formatLauncherInvocation: only common/README.md.
- [A19] getProviderCosts: only its declaration. estimateCost: security/rate-limiter.ts
  re-exports it (line 13) and agent-core/control/budget-scope.ts names it in a comment. It is
  test code here: a helper in tests/cost_model_test.rs. W2-SEC1 does not get it from this crate.

The proofs held. `tsc` with the declarations deleted was not run: src/ is read only.

## On the owner list, ported as it is

getUnpricedProvidersSeen; the STRADA_API groups (all of STRADA_API is in the JSON file).

## Async functions

None. No file or moved-in declaration of the unit has an async function or an await, apart from
asyncHandler, which is left out.

## Where the port is shaped differently

- `parent-cancelled(...)` is unwrapped by a loop, not by recursion. Node would throw RangeError
  for thousands of nested wraps; the loop answers.
- `AppError.stack` is the header line (`Name: message`); the frames are Node's text.
- A rate the original reads as `undefined` (a provider named like a member of Object.prototype)
  is NaN here; the cost that follows is NaN in both.
- `PROVIDER_COSTS["__proto__"] = ...` would change the prototype of the original's table; here
  it is an entry of that name. Nothing names a provider so.
- `requirementTokens` needs `stemWord` and IRREGULAR_STEMS of campaign/requirement-identity.ts.
  They are private copies here; that file belongs to a later unit, which should export one.
- `setupGlobalErrorHandlers` registers in a list of this module. Whoever builds the runtime must
  call `emit_unhandled_rejection` from its rejection hook. `console.error` is the `print`
  argument.
- `path.join` of launcher guidance is sb-js's POSIX one. The original on a Windows host joins
  with backslashes; the port does not.
- A regular expression that runs out of V8's backtracking stack throws a RangeError in the
  original; here a test is false and a replacement leaves the text unchanged. Measured with 20
  million units: `negationBefore` and `requirementTokens` (one run of characters outside the BMP),
  `describeToolError` and `classifyTaskErrorMessage` (one key-like run) throw. With 3 million
  units none does.
- A logger call that throws is ignored (cost model, windowGdd): its meta holds only numbers,
  booleans, strings and null.
- `splitGddSections` with a chunk size under 2 can loop until the array is full; the port throws
  the same RangeError at once. Recorded with one such case only.

## Proof

Recorded with Node 26.15.0 by `rust/fixtures/sb-values/record-values.ts`. `extractJsonObject` is
not exported, so the recorder runs its source text. The clock of the error classes is pinned and
the frames of a stack are cut. Cases run in order; the cost model's state carries over, and the
warnings of each call are compared.

- values.json: 15118 cases, all equal.
- values-heldout.json: 15121 cases from another seed (918273), made after the port, all equal.
- ported-tests.txt lists every test of the eight test files.

## Independent check

Other inputs than the recorder's, not kept: about 490 000 cases of three seeds, drawn from the word
lists and patterns of the original's own source with case folds and characters of 24 Unicode
blocks; documents of up to several hundred thousand characters at the default sizes; texts of
100 000 to 3 million units through each pattern; about 18 000 steps on the cost model with several
price lookups and on the rejection handlers with several installed at once; `toLowerCase` of
129 538 code points in context.

Found and repaired:

- `requirementTokens` lower-cased letters that only Unicode 18 has (above). Recorded: the last four
  cases of values.json and the `lower` cases of sb-js text.json.
- `RunIntegritySource` had no spelling (`spine`, `legacy-stamp`) for the stored verification.

## Gates on the finished branch

Linux, Node 26.15.0 first on PATH, after merging `origin/feat/rust-port` (dbe8096).

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets --keep-going -- -D warnings`: one error, `sb-app/tests/front_door.rs:395`
  (useless conversion), known on the base branch.
- `cargo test --workspace --no-fail-fast`: not all green. 94 test results are ok; four targets outside this unit fail:
  - `sb-grammars` `trees_replay`, 4756 of 4758 (known on the base branch);
  - `sb-app` `preset_replay`, 259 of 276;
  - `sb-config` `replay`, 4605 of 4607;
  - `sb-js` `walk`, 2192 of 2291.

The last three were also run on the base branch without this unit (before the six commits of the last merge)
and gave the same counts.

- End: Thu Dec 24 23:35:00 UTC 2026
