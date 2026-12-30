- Start: Wed Dec 30 15:44:46 UTC 2026

`src/agents/multi/agent-manager.ts` (1,252 lines) as `agents::multi::agent_manager`.

## Files

Under `src/agents/multi/agent_manager/`:

| File | Lines | Holds |
|---|---|---|
| `lifecycle.rs` | 622 | the options, the live agent, the setters, routing, stop, start, shutdown, the cap |
| `factory.rs` | 376 | finding or making an agent, its memory and orchestrator, the usage ledger |
| `burst.rs` | 285 | batching of background messages and the notices |
| `memory_maintenance.rs` | 143 | the paced re-embed and the memory count |
| `types.rs` | 130 | errors, the orchestrator and registry seams, the memory config |
| `eviction.rs` | 135 | idle eviction, eviction to make room, the memory cap |
| `live_pool.rs` | 57 | queries over the live agents |
| `mod.rs` | 22 | the module |
| `embedding_tests.rs` | 378 | the four memory-embedding cases |

`SharedOrchestratorDeps` stays in `multi/shared_orchestrator_deps.rs` (W8-DEL1).

The options name what the original takes from the process: `env`, `provider_health`, the database
thread of the agent memories, and `create_orchestrator` (`agent_orchestrator_factory()` in the
product).

Tests and fixtures: `tests/replay_agent_manager.rs` with `tests/agent_manager_world/` (1,175),
`tests/ported_agent_manager.rs` and `_run_deps.rs` with `tests/agent_manager_support/` (about
2,300), `fixtures/sb-orchestrate/W8-DEL2/` (29 recorded scenarios and the case list).

Outside this unit's own files, all additive:

- `sb-agent`, `test_hooks.rs`: `is_parallel_safe_for_tests` and `command_gate_for_tests`, behind
  `test-hooks`.
- `sb-orchestrate`: `Cargo.toml` takes `sb-memory`, and `sb-agent` with `test-hooks` for tests
  only; `lib.rs` names itself `sb_orchestrate` in its test build, for the shared test harness.

## Left out

`memoryConfig.reEmbed` and the two `??` reads of it. No product code sets it:
`grep -rn "reEmbed" src --include=*.ts | grep -v "\.test\."` finds, for this member, only its
declaration (`agent-manager.ts:137`) and those reads (`:952-953`); every other hit is the
memory's own `reEmbedHashEntries`. The pass therefore runs at 16 rows and 250 ms.

## Where the port is not the original

- A usage event whose ledger write fails: the original's `onUsage` throws into the run; the
  port's handler returns nothing and drops the error (as W8-DEL1's does).
- Two agents opening their memories at the same moment: the original's order between the two
  comes from real file I/O, the port's from the ticks of `AgentDbMemory::initialize`, so calls
  of two different chats can interleave differently. The recording holds the same-chat race.
- `routeMessage` answers `Some(text)` for a refusal and `None` otherwise: the orchestrator's
  `handleMessage` answers nothing.

- A lone surrogate in the arguments of a prefix command becomes U+FFFD: `detect_command` and
  `CommandGate::handle` hold the arguments as `String`.

## Await points

| Function | Awaits, in order |
|---|---|
| `route_message` | the command handler, for a command (then returns); `resolve_agent`; with a submitter and no batching: the submitter, `send_burst_or_queue_notice`; without one: `handle_message` |
| `resolve_agent` | for a creation in flight: one tick and the creation; else the creation or the load |
| `create_agent`, `load_agent` | `build_agent_resources` |
| `build_agent_resources` | the memory's `initialize` |
| `stop_agent` | the dropped-message notice; when forced: `dispose`, the memory's `shutdown` |
| `start_agent` | `load_agent`, when the agent is not live |
| `shutdown` | all closings together (each `dispose`, then `shutdown`); the re-embed queue |
| `evict_agent` | the session writes of `dispose`; the memory's `shutdown` |
| `flush_background_batch` | the submitter; `send_burst_or_queue_notice` |
| `send_burst_or_queue_notice` | `send_text` |
| the queued re-embed | the pass before it; one tick (`.then` adopts the pass); the pass, which awaits `re_embed_hash_entries`; one tick (`.catch`) |

The scenarios with `ticks` count the ticks from a call to its end on both sides, for the calls
over live agents: no file is opened or closed there.

## Checks

On Linux, Node 26.15.0, after merging `feat/rust-next` at `e53f4354`:

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`, whole workspace: 15022 passed, 0 failed, 13 ignored (none in this
  unit's files).
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- The recording made again under load (16 busy processes) is byte for byte the committed one, and
  its replay passed three times under the same load.

An independent check compared the port with the original on 42 held-out scenarios of its own and
repaired what it found (commits `d2d9c93d`..`ffeb166a`).

- End: Wed Dec 30 19:51:48 UTC 2026
