- Start: Thu Dec 24 23:51:34 UTC 2026

## Files and line counts

Paths are under `src/` (original) and `rust/crates/sb-contracts/src/` (port).

| Original | lines | Port | lines |
| --- | ---: | --- | ---: |
| agent-core/events/agent-event.ts | 286 | agent_core/events/agent_event.rs | 213 |
| agent-core/routing/routing-types.ts | 219 | agent_core/routing/routing_types.rs | 269 |
| agents/agent-state.ts | 144 | agents/agent_state.rs | 146 |
| agents/multi/agent-types.ts | 80 | agents/multi/agent_types.rs | 71 |
| agents/multi/delegation/delegation-types.ts | 144 | agents/multi/delegation/delegation_types.rs | 131 |
| agents/providers/provider-core.interface.ts | 428 | agents/providers/provider_core_interface.rs | 215 |
| agents/providers/provider-types.ts | 73 | agents/providers/provider_types.rs | 67 |
| agents/providers/provider.interface.ts | 232 | agents/providers/provider_interface.rs | 163 |
| agents/supervisor/supervisor-types.ts | 173 | agents/supervisor/supervisor_types.rs | 179 |
| agents/tools/tool-core.interface.ts | 354 | agents/tools/tool_core_interface.rs | 158 |
| agents/tools/tool-input.ts | 85 | agents/tools/tool_input.rs | 143 |
| agents/tools/tool.interface.ts | 141 | agents/tools/tool_interface.rs | 105 |
| channels/attachment-rejection.ts | 28 | channels/attachment_rejection.rs | 37 |
| channels/channel-core.interface.ts | 204 | channels/channel_core_interface.rs | 139 |
| channels/channel-messages.interface.ts | 127 | channels/channel_messages_interface.rs | 91 |
| channels/channel.interface.ts | 111 | channels/channel_interface.rs | 77 |
| channels/confirmation-payload.ts | 58 | channels/confirmation_payload.rs | 71 |
| core/tool-registry-types.ts | 47 | core/tool_registry_types.rs | 61 |
| types/index.ts | 632 | types/index/{mod,ids,json}.rs | 94 |
| tasks/orchestrator-contract.ts | 129 | tasks/orchestrator_contract.rs | 123 |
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
- `step_input_signature` recurses under `sb_js::DepthGuard` with a limit of 3126, the depth Node
  26 reached for nested arrays. Node stopped earlier for nested objects (2343); that second
  threshold is not reproduced, so an input nested between the two is signed here and throws there.
- `integer_arg` and `require_string` describe a member of Object.prototype as the original does.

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

- `rust/fixtures/sb-contracts/W1-CT1/`: record.ts, cases.json and heldout.json (2550 cases each,
  recorded with Node 26.15.0; heldout with `SB_SEED=4177`, made after the port was written),
  ported-tests.txt. Ids in the inputs are well-formed text. No case depends on the system.
- Test files of the unit: agent_state_test, agent_types_test, delegation_types_test,
  provider_interface_test, tool_input_test, channel_messages_interface_test,
  confirmation_payload_test.
- Left, each with its reason in ported-tests.txt: the DelegationStatus case, nine cases of the
  config schema, one Slack blocks case, and the 26 cases of the seven learning files, which test
  storage and pipeline code of a later unit.
