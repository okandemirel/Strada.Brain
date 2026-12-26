# sb-session port record, W6-SESS

- Start: Sat Dec 26 03:10:14 UTC 2026

## Files

| original (`src/agents/`) | lines | port (`src/agents/`) |
|---|---|---|
| `conversation-normalizer.ts` | 160 | `conversation_normalizer.rs` |
| `memory-refresher.ts` | 458 | `memory_refresher.rs` |
| `orchestrator-session-manager.ts` | 1532 | `orchestrator_session_manager/{mod, shell_write_inference, write_rejection, codec, disk_repository, store, memory_persistence, visible_messaging, interaction_texts}.rs` |
| `orchestrator-session-manager-last-user.ts` | 53 | `orchestrator_session_manager_last_user.rs` |
| `orchestrator-session-manager-task-turn.ts` | 76 | `orchestrator_session_manager_task_turn.rs` |
| `orchestrator-session-manager-trim.ts` | 135 | `orchestrator_session_manager_trim.rs` |
| `recall-ledger.ts` | 181 | `recall_ledger.rs` |
| `session-compaction.ts` | 863 | `session_compaction/{mod, model, repair, shrink, summary, policy, stages/*}.rs` |
| `session-memory-transcript.ts` | 42 | `session_memory_transcript.rs` |
| `turn-context.ts` | 67 | `turn_context.rs` |

The original files hold 3567 lines; the crate's sources hold 5584 and its tests 9557.

Shared helpers: `message.rs` (a message is the ordered JSON object the original holds, so marks,
unknown members and key order survive), `log.rs`, `src/error.rs`.

## Left out, with proof

- `__resetSessionPersistenceNotices` and `MemoryRefresher.reset`: test-only hooks.
  `grep -rnE "__resetSessionPersistenceNotices|Refresher\.reset" src` finds only the definition of
  the first outside test files. The notices keep a `test-hooks` seam
  (`reset_session_persistence_notices`).
- The sliding-window compaction stage. `grep -rn "compactSession(" src` finds three callers outside
  tests: `orchestrator.ts` (maxGroups 20, preserveRecent 4), `session-compaction.ts`
  `compactForRetry` (20, 2) and `compaction-replay/replay.ts` (20, 4). `max_groups` is still
  accepted.

The per-session `reflectionOverrideCount` is ported as it is.

## Changes outside the crate

- `sb-learning`: `append_warning_footer_js`, `append_warning_footer` on UTF-16 text (additive).
- Dev-dependency of `sb-session` on `sb-sqlite`, for the three refresher cases that need a real
  learning storage.

## Interface differences that callers see

- `get_visible_transcript` returns a copy of the list. A later unit that replaces an entry writes
  through `session.borrow_mut().visible_messages`.
- `send_visible_assistant_notice` keeps the original's unused session argument.
- A session is a shared handle, `Rc<RefCell<Session>>`.
- `persist_session_to_memory` returns `Result<Write, _>`: the original can throw before it returns a
  promise, and `cleanupSessions` passes that on.

## Known difference

- A tool call whose `id` is an object or a list, in a session file that is restored and then written
  by the same process. The answer the normalizer puts in on restore shares that `id` with its call;
  the original knows it again by identity, while `sb_js::json::Value` has none, so the port's second
  pass adds another answer and turns the first into text. String ids are not affected.

## Cases that cannot close here

Ported, marked `partial` in `ported-tests.txt`:

- The two "never reaches a provider's request" cases check the typed `to_contract` result, which
  has no field for the mark. The request builders are private to `sb-providers`.
- The `session-compaction.task-turn.live` case runs against a stand-in for the orchestrator, with
  a copy of the continuation gate's text.
- A hard-cap case whose original also asserts that the list is trimmed in place: the Rust test
  cannot compare list identity; callers hold the shared session.

The two leave-out candidates were both re-pointed, not dropped: the `reset` case of
`memory-refresher.test.ts` uses a new refresher, and the once-per-process notice case of
`orchestrator-session-manager.test.ts` uses the `test-hooks` seam, in a test binary of its own.

## Depends on the system

- `manager_disk_test::a_write_that_fails_part_way_leaves_the_previous_file_intact` runs a child
  under `sh` with `ulimit -f` (unix only).
- `life.json` holds the system's `ENOTDIR: not a directory` text.
- The depth at which a chain of shell wrappers overflows (`MAX_WRAPPER_DEPTH`, 1310) is measured on
  the original; runs varied between 1306 and 1311.

## Await points

A collaborator call is `start(..).await`, so that it yields as the original's `await` does.

| async function | original | port |
|---|---|---|
| `flushPendingWrites` | `allSettled` of the pending writes, in a loop | `all` of the same, in a loop |
| `persistSessionToDisk` | `mkdir` (when the folder is missing), `writeFileAtomic` | the same two |
| `storeSessionInMemory` | `storeConversation` | `store_conversation` |
| `sendVisibleAssistantText` | `sendText` | `send_text` |
| `sendVisibleAssistantMarkdown` | `sendMarkdown` (one of two branches) | `send_markdown` (one helper for both) |
| `sendVisibleAssistantNotice` | `sendSystemMessage` or `sendMarkdown` | the same |
| `shouldRefresh` | `embed` | `embed` |
| `refresh` | `race` of the retrieval and the timeout | `race` |
| `doRefresh` | `allSettled` of memory, RAG, insights | `all` of the same three |

`sendVisibleAssistantMarkdown`, `sendVisibleAssistantNotice` go through a private `send_markdown`,
which adds one `async fn` frame between the method and the call and no microtask. `life.ts` records
how many microtasks the sends, `persistSessionToMemory`, `dispose`, `shouldRefresh` and `refresh`
take to settle, all without a sessions folder: with one, the disk decides.

## Proof

- `fixtures/sb-session/W6-SESS/record.ts` → `pure.json` (2506 cases: normalizer, compaction, trim,
  recall ledger, turn context, transcript, session file both ways, write rejection and shell
  inference), replayed by `tests/replay_pure.rs`.
- `scenarios.ts` → `scenarios.json` (240 cases: collaborator calls, log lines and session files in
  order), replayed by `tests/replay_scenarios.rs`.
- `odd.ts` → `odd.json` (369 cases: what a session file can bring back, members of any JSON type,
  recalls cut inside a list of blocks, surrogate pairs where texts are cut), replayed by
  `tests/replay_pure.rs`.
- `life.ts` → `life.json` (141 cases: resume trees, goal trees and locks around eviction and
  cleanup, collaborators that throw, folders that cannot be written, retrieval with entries and a
  timeout, topic shifts, microtask counts), replayed by `tests/replay_life.rs`.
- All recorded with Node 26.15.0; `SB_SEED` draws other inputs and `SB_FIXTURE`, `SB_ODD_FIXTURE`
  and `SB_LIFE_FIXTURE` replay them.
- `ported-tests.txt`: each test of the unit's test files with its Rust counterpart, or why it has none.

## Gates

On Linux, after the last merge of `origin/feat/rust-port` (74eb620a), with Node 26.15.0 and `npm ci`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace --no-fail-fast`: 10345 passed, none failed. Built without debug
  information and incremental state, for disk space. Changes made after that run are confined to
  this crate, where `fmt`, `clippy` and its tests (243 passed) were run again.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

Nothing was run on macOS.

- End: Sat Dec 26 06:39:19 UTC 2026
