- Start: Fri Dec 25 00:56:15 UTC 2026

## Files and line counts

Paths are under `src/` (original) and `rust/crates/sb-contracts/src/` (port).

| Original | lines | Port | lines |
| --- | ---: | --- | ---: |
| config/subsystem-config-types.ts | 276 | config/subsystem_config_types.rs | 249 |
| core/event-bus.ts | 446 | core/event_bus.rs | 298 |
| daemon/daemon-events.ts | 311 | daemon/daemon_events.rs | 322 |
| daemon/daemon-types.ts | 223 | daemon/daemon_types.rs | 206 |
| daemon/reporting/notification-types.ts | 104 | daemon/reporting/notification_types.rs | 76 |
| dashboard/workspace-bus.ts | 8 | dashboard/workspace_bus.rs | 5 |
| dashboard/workspace-events.ts | 309 | dashboard/workspace_events.rs | 669 |
| goals/execution-result.ts | 17 | goals/execution_result.rs | 22 |
| goals/goal-validator.ts | 298 | goals/goal_validator.rs | 297 |
| goals/tree-shape.ts | 46 | goals/tree_shape.rs | 23 |
| goals/types.ts | 333 | goals/types.rs | 544 |
| learning/chains/chain-dag.ts | 173 | learning/chains/chain_dag.rs | 105 |

Types only, for files of a later unit: `learning/chains/chain_types.rs` (ChainStepNode,
RollbackReport and what they refer to) and `learning/types.rs` (the four instinct events and
InstinctId; they refer to Instinct and InstinctStatus of the generated `learning_types`).

The generated `goals_types` and `daemon_daemon_types` are gone; `traits.rs`, `tasks/types.rs` and
`supervisor/supervisor_types.rs` have their paths changed. `error.rs` gains
`ContractError::InvalidChainDag`. No lower crate changed.

## Left out, with the proof

- B1: `validateChainDAG` and `validateDAG` differ, after renaming, only in signature, casts and a
  comment (`diff` of the two bodies, checked again by the reviewer). `validate_dag` serves both;
  both callers have their own recorded cases.
- C2c: the two `export type ... from` lines are not re-exported. They are type-only and name
  declarations of `config/subsystem-config-types.ts`. Production files do import through them
  (heartbeat-loop, daemon-cli, budget-tracker, quiet-hours, notification-router,
  digest-reporter); their ports import from `config::subsystem_config_types`.
- C5: `WorkspaceBus` is an alias of `sb_rt::Bus<WorkspaceEvent>`. `createWorkspaceBus` has one
  caller outside tests (core/bootstrap.ts), which builds with `typed_event_bus`.
- `TypedEventBus` is `sb_rt::Bus`, `IEventEmitter` is `sb_rt::Emit`, and `IEventBus` is the bus.

## How values are carried

- Text of a model, a tool or a user is `sb_js::JsString`, plan ids and chain step ids included.
- `GoalTree.nodes` is `GoalNodes`, which has the order and overwrite rule of `Map`.
- An event map is an enum (`LearningEvent`, `DaemonEvent`, `WorkspaceEvent`) whose
  `sb_rt::Event::name` is the key. A name outside the map cannot be emitted through it; the unit
  that ports such an emitter adds the variant.
- `typed_event_bus` adds what `sb_rt::Bus` leaves to its owner: the "TypedEventBus: listener
  error" line, warn or debug (see the differences below).
- `computeChainWaves` fails as Node does on chains too deep or too wide.

## Differences from the original

- The listener-error line: the original writes it after a dynamic import of the logger, so never
  inside `emit`; the port writes it at the report. The replay settles after each emit and does
  not see this.
- In that line a lone surrogate of the thrown text is U+FFFD (`sb_rt::Thrown` holds a `String`).
- The depth at which `computeChainWaves` stops is not one number in Node (2318 to over 3000 were
  seen); the port stops at 2343. Synthesized chains hold at most 10 steps.
- The limit on values spread into `Math.max` is lower in Node inside a deep recursion; the port
  does not model that.

## Exported names

The 12 files declare 132 exported names (`export ... from` lines not counted). A script looked for
each in the crate and in sb-rt's emitter. Six have no name of their own: `LearningEventMap`,
`DaemonEventMap`, `WorkspaceEventMap` (the three enums), `IEventEmitter`, `IEventBus` and
`createWorkspaceBus` (above).

## Await points

None of the ported lines holds an async function or an await. The one async method of
`core/event-bus.ts`, `shutdown`, is in `sb_rt::Bus`. `ITrigger.dispose` is a signature.

## Tests and fixtures

- `rust/fixtures/sb-contracts/W1-CT3/`: record.ts, cases.json and heldout.json (7481 cases each,
  Node 26.15.0; heldout with `SB_SEED=88213`, drawn after the port was written),
  ported-tests.txt. Goal ids are renamed by order of appearance and node times checked to equal
  the tree's, since the original draws both. No case depends on the system.
- One test binary per test file: goal_validator_test, tree_shape_test, goal_types_test,
  chain_dag_test, workspace_events_test. 83 cases ported; 8 are left (3 of goals/types.test.ts,
  which run GoalStorage, and the 5 of error-pattern-count.test.ts, which run the
  learning pipeline and storage). Neither has a trait here to stand a mock behind.

## Independent review

By a second reader (Opus), who did not write the port: 40,974 cases from a generator of its own,
3 x 9,731 from this one under new seeds, 1,000 hand-aimed goal trees; every interface field,
literal union, event name and regular expression compared with the source.

Repaired: very wide chains (more than about 125,160 steps, or dependencies of one step) throw as
`Math.max(...)` does (chain_dag_spread_test).

Not repaired: the last two of the differences above.

## Gates, after merging feat/rust-port

Linux, rustc from rust-toolchain.toml, Node 26.15.0.

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: passes.
- `cargo test --workspace --no-fail-fast`: 925 pass, 0 fail.
- Workspace check: the whole workspace compiles and tests against the hand-written types; the
  generated `goals_types` and `daemon_daemon_types` are gone.

- End: Fri Dec 25 01:35:26 UTC 2026
