- Start: Thu Dec 24 23:51:34 UTC 2026

## Files and line counts

Paths are under `src/` (original) and `rust/crates/sb-contracts/src/` (port).

| Original | lines | Port | lines |
| --- | ---: | --- | ---: |
| agent-core/events/agent-event.ts | 286 | agent_core/events/agent_event.rs | 213 |
| agent-core/routing/routing-types.ts | 219 | agent_core/routing/routing_types.rs | 270 |
| agents/agent-state.ts | 144 | agents/agent_state.rs | 146 |
| agents/multi/agent-types.ts | 80 | agents/multi/agent_types.rs | 71 |
| agents/multi/delegation/delegation-types.ts | 144 | agents/multi/delegation/delegation_types.rs | 131 |
| agents/providers/provider-core.interface.ts | 428 | agents/providers/provider_core_interface.rs | 211 |
| agents/providers/provider-types.ts | 73 | agents/providers/provider_types.rs | 69 |
| agents/providers/provider.interface.ts | 232 | agents/providers/provider_interface.rs | 163 |
| agents/supervisor/supervisor-types.ts | 173 | agents/supervisor/supervisor_types.rs | 179 |
| agents/tools/tool-core.interface.ts | 354 | agents/tools/tool_core_interface.rs | 158 |
| agents/tools/tool-input.ts | 85 | agents/tools/tool_input.rs | 143 |
| agents/tools/tool.interface.ts | 141 | agents/tools/tool_interface.rs | 105 |
| channels/attachment-rejection.ts | 28 | channels/attachment_rejection.rs | 37 |
| channels/channel-core.interface.ts | 204 | channels/channel_core_interface.rs | 139 |
| channels/channel-messages.interface.ts | 127 | channels/channel_messages_interface.rs | 130 |
| channels/channel.interface.ts | 111 | channels/channel_interface.rs | 77 |
| channels/confirmation-payload.ts | 58 | channels/confirmation_payload.rs | 71 |
| core/tool-registry-types.ts | 47 | core/tool_registry_types.rs | 61 |
| types/index.ts | 632 | types/index/{mod,ids,json}.rs | 94 |
| tasks/orchestrator-contract.ts | 129 | tasks/orchestrator_contract.rs | 124 |
| tasks/types.ts | 261 | tasks/types.rs | 255 |

The declarations moved in from later-wave files are in the module their file maps to.
`config/subsystem_config_types.rs` holds AgentConfig, DelegationConfig, DelegationTypeConfig and
ModelTier. `str_union.rs` and `error.rs` are the crate's own.

The generated modules of these files are replaced. `agents_autonomy_terminal_key` is gone:
`sb_values` has the real TerminalKey. The modules still generated (traits, goals_types,
learning_types, daemon_daemon_types, vault_vault_interface) have only module paths edited; the
13 traits are otherwise unchanged.

Outside the crate: the workspace manifest gains `sha1` as a workspace dependency (Cargo.lock
follows). No lower crate changed. `src/` and `scripts/` are unchanged.

## How values are carried

- Free text of a model, a tool or a user is `sb_js::JsString`: message and tool-result content,
  response text, stream chunks, tool results, incoming message text, step and worker summaries,
  progress messages, task title, prompt, result and error, node and supervisor output, the name
  and reason of a rejected attachment. Ids, names and paths are `String` and cannot hold a lone
  surrogate. The signatures in traits.rs keep `String`.
- Untyped JSON is `sb_js::json::{Value, Object}`, which keeps JavaScript key order.
  ToolResultMetadata has `extra` for its index signature. Other structs keep no unknown keys.
- `undefined` and `null` are both `None`; `UpdateCheckResult.latest_revision` keeps the two apart.
- `Result`, `Option`, `ok`, `err`, `some`, `none`, `isOk`, `isSome` of types/index are Rust's
  `Result` and `Option`. The id brands are aliases, `createBrand` returns its argument, and
  `Brand` itself has no run-time value and no alias.
- The stream chunk interfaces and the agent event interfaces are variants of their enums, not
  types of their own. `assertNever` is the exhaustive match. `AgentEvent` is a base and a body;
  an event of a shape outside the union cannot be built.
- Capability guards read `Channel::{streaming, rich_messaging, interactive}`; optional sender
  methods return `None` when the channel lacks them. `supports_streaming` asks `as_streaming`.
- `namespace_runtime_tool` returns a wrapper holding name, description, input schema and
  metadata. Its `get_metadata` is `None`, and other own properties the original's spread would
  copy are not carried.
- `step_input_signature` recurses under `sb_js::DepthGuard` with a limit of 3126. Where Node 26
  stops is not one number (see the review below), so an input nested near the limit can be signed
  on one side and throw on the other. The recorded cases nest far under or far over it.
- `integer_arg` and `require_string` describe a member of Object.prototype as the original does.

## Exported names

The 21 files export 329 names (their `export ... from` lines, folded under C2a, not counted). A
script over the TypeScript syntax tree looked for each in the crate by kind (function in
snake_case, constant, type). 126 have no home of the same name:

- Left out by the unit brief (A1: the names of types/index in its spans; A8 to A14 and A17: 31
  names of the other files), with the proof below.
- types/index: `Brand`, `Result`, `Option`, as said above.
- provider-core.interface: `TextStreamChunk`, `ToolUseStartChunk`, `ToolInputChunk`,
  `StopStreamChunk`, `ErrorStreamChunk` are variants of the stream chunk enum.
- agent-event: `RunStartedEvent`, `RunEndingEvent`, `RunEndedEvent`, `StepStartedEvent`,
  `StepCompletedEvent`, `PhaseChangedEvent`, `EpochRolledEvent`, `BackoffEvent`,
  `IntentAckEvent`, `ModelCallStartedEvent`, `ModelDeltaEvent`, `ModelToolCallEvent`,
  `ModelCallFinishedEvent`, `ToolStartedEvent`, `ToolFinishedEvent`, `NarrativeEvent`,
  `HeartbeatEvent`, `AskUserEvent`, `ShowPlanEvent`, `ErrorEvent`, `CapabilityEvent` are variants
  of the event enum; `assertNever` is the exhaustive match.

## Left out, with the proof

Every span the unit brief names (A1, A8 to A14, A17), and the forward-only `export ... from`
lines (C2a). Proof: a search of the imports of all files under `src/` and `scripts/` for the
dropped names, and for `export *` of these modules. Uses found:

- delegation-types.test.ts imports DelegationStatus (A17; its case goes with it).
- memory/unified/unified-memory.interface.ts imports VectorId, as A1 says.
- memory/file-memory-manager.test.ts imports unwrap, isNone and unwrapOption. tsconfig excludes
  test files, so A1's tsc proof does not see this; the port of that test needs Rust's own
  `Option`.

`hasToolCalls`, `Vector` and `Embedding` are not in the named spans and are ported.

## Await points

| Async function | Original | Port |
| --- | --- | --- |
| streamOrChatText, streamed | 1: `await provider.chatStream` | 1: `start(chat_stream).await` |
| streamOrChatText, plain | 0, `return provider.chat(...)` | the call started, then the two adoption ticks: `yield_now`, `await` |
| namespaced tool `execute` (the bound method) | 0 of its own | delegates to the inner `execute` |

`sendChannelNotice` is not async; it returns the send's promise. In the port that send starts
when the returned future is first polled, so a caller starts it at the call. The other async
names here are trait methods and function types without a body.

## Tests and fixtures

- `rust/fixtures/sb-contracts/W1-CT1/`: record.ts, cases.json and heldout.json (2553 cases each,
  recorded with Node 26.15.0; heldout with `SB_SEED=4177`, made after the port was written),
  ported-tests.txt. Ids in the inputs are well-formed text. No case depends on the system.
- Test files of the unit: agent_state_test, agent_types_test, delegation_types_test,
  provider_interface_test, tool_input_test, channel_messages_interface_test,
  confirmation_payload_test. The review added channel_type_test, free_text_test and
  types_index_test.
- Left, each with its reason in ported-tests.txt: the DelegationStatus case, nine cases of the
  config schema, one Slack blocks case, and the 26 cases of the seven learning files, which test
  storage and pipeline code of a later unit.

## Independent review

Compared by a second reader, who did not write the port:

- Every exported name of the 21 files and of the declarations moved in: fields, optional marks,
  union members, literal strings and constants, against the Rust types. No field, member or
  literal is missing. Each name left out was searched for again in the imports of `src/` and
  `scripts/`, inline `import("...")` types included; only the uses listed above were found.
- 8019 new recorded cases (2673 for each of three seeds), all equal after the repairs. Beyond the
  generated inputs they hold: replies and failures 1, 2, 3 and 5 ticks late on both paths of
  `streamOrChatText`; U+0085, U+180E, U+FEFF and U+3000 at each place that trims; own
  `__proto__` keys; the inbound cap with a pair across it; channel names outside the six.

Repaired, each with a test:

- `ChannelType` holds any text. The channel of a stored task, checkpoint or agent row ("daemon",
  "goal") could not be given to `resolve_agent_key`, a message or an agent (channel_type_test).
- Free text cut inside a surrogate pair was lost where a field was `String`. Now `JsString`
  (free_text_test): the texts ITaskManager takes and the prompt it lists; `OriginalOutput.text`,
  `ConsensusResult.reasoning`, `PhaseOutcome.reason`, `PhaseScore.latest_reason`;
  `WorkerRunResult.reason`, `NodeResult.blocked_reason`; `TaskTestVerdict` detail and asset
  sentence; the guardian's two details; `ProviderActiveInfo.health_error`,
  `RateLimitDiagnostics.body`; `ErrorContext`, `ErrorAnalysis` and `ResolutionContext` texts;
  `FileDiff.diff`.
- The system prompt of `chat`, `chat_stream`, `chat_stream_structured` and `stream_or_chat_text`
  is `JsString` (provider_interface_test).
- `ok` and `err` give a result of the caller's own two types (types_index_test).

Not repaired:

- The generated traits.rs, goals_types and learning_types still carry free text as `String`.
- The depth at which `stepInputSignature` stops is not one number: Node 26 gave from 2501 to 3438
  for arrays and from 2500 to 8327 for objects, by what ran before. The port's 3126 stays.
- Own properties of a tool that `namespaceRuntimeTool` would copy, as stated above.
- `chatStreamStructured` cannot be reached from `IAIProvider`, while chosen-provider.ts tests for
  it. The unit that ports that file adds the way (an additive trait method).

## Gates, after merging feat/rust-port (which brought W1-RT)

Linux, rustc from rust-toolchain.toml, Node 26.15.0.

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: one error, in
  sb-app/tests/front_door.rs, as on the base branch (run with `--keep-going` for the rest).
- `cargo test --workspace --no-fail-fast`: 758 pass, 4 fail, each failing on the base branch
  already: sb-app preset_replay, sb-config replay, sb-grammars trees_replay, sb-js walk.
- The whole workspace is checked against the hand-written types: the generated modules of this
  unit's files no longer exist.

- End: Fri Dec 25 00:36:25 UTC 2026
