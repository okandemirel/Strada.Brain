# W10-ITG3: tests that waited for the application, part 2

- Start: Thu Dec 31 06:50:09 UTC 2026

## Cases

224 names as `npx vitest list` prints them, each in
`fixtures/sb-app/W10-ITG3/ported-tests.txt`: 223 have a Rust counterpart, one is left (it reads an
export of a real campaign that is never committed, and the original skips it without it).

| Original | Cases | Rust |
|---|---|---|
| workspace-lease-commit | 65 | sb-workspace, already ported by W4-WS2 |
| acceptance-code-index | 4 | sb-campaign `tests_w10_itg3/code_index.rs` |
| campaign-cost-attribution | 1 | sb-app `tests/w10_itg3_campaign_cost.rs` |
| campaign-scope-report | 23 | 17 sb-campaign `tests_w10_itg3/scope_report.rs`, 5 W6-ACC4, 1 left |
| real-tree-verifier | 4 | sb-app `tests/w10_itg3_real_tree_test.rs` |
| cross-session | 43 | 42 sb-learning `tests/w10_itg3_cross_session.rs`, 1 W10-CLI1 |
| chat-write-confirmation | 84 | sb-app `tests/w10_itg3_chat_write_*.rs` |

None of the seven files is about notifications.

## Proof

- `fixtures/sb-app/W10-ITG3/scope-report.ts` records the original manager's words and stored rows
  for the 17 scope-report cases; the replay compares both. Times of the machine's clock are masked.
- The other cases assert what the original asserts.
- No case depends on the platform.

## Differences of the harness from the original

- real-tree-verifier pins a copy of the rule; the port runs the rung the daemon stage installs.
- Chat: the supervisor is set when the orchestrator is built, so the node cases build it switched
  off and arm it after the first run. A tool with planned operations is a `CompositeTool`. The
  checkpoint case has a real checkpoint store. A restart is a second set of objects on one thread
  after `forget_questions()`.

## Changes to product code

No behaviour change and no porting error.

- sb-campaign: `acceptance_gate_deps` is `pub(crate)`; a test module.
- sb-learning, test hooks only: the calls of `find_similar_instincts` are recorded.
- sb-agent, test hooks only: `active_run_scope_count_for_tests`, `session_locked_for_tests`.
- sb-turn, test hooks only: `forget_questions`.
- Dev-dependencies: sb-campaign takes sb-retrieval; sb-app takes sb-testkit and sb-turn with test
  hooks.

## Await points

No async function of the product was added or changed.

## Base

feat/rust-next at bde3a35a with claude/rust-composition-root-avtnql at fa2de374 (W10-BOOT2, no
"End:" line yet) merged, the last time before the gates; nothing of that unit was changed here.

## Gates

- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0..3 4` with Node 26.15.0: 4514, 4489, 5044 and 3494 tests passed at first.
  The only failures are the three `xtask --test fix_guarded_rewrite_test` tests, which need git
  2.44 (here 2.43).
- `src/tests/provider-key-literals.test.ts`: 3 passed.

## Independent check

Both sides ran on inputs the ported tests do not have; no difference was found and no product code
was changed. Each recording is in `fixtures/sb-app/W10-ITG3/` with its replay:

- `chat-write-held-out`: other tools, paths, answers, batches, large changes and trust counts, at
  the gate and over the whole route; questions, refusals and the five chat tables
  (sb-app `tests/w10_itg3_chat_write_held_out.rs`).
- `scope-held-out`: other ledgers, every row status and kind, waivers by label, id and section one
  after another, refused waivers, rejudged verdicts that do and do not agree; words and stored rows
  (sb-campaign `tests_w10_itg3/scope_held_out.rs`).
- `learning-scope-held-out`: drawn instincts with owners, ages and several scopes; what the scope
  queries return, in order, the age notices, the matcher's scores and merges
  (sb-learning `tests/w10_itg3_scope_held_out.rs`).
- `guardian-held-out`: 64 tool answers for the compile rung
  (sb-app `tests/w10_itg3_guardian_held_out.rs`).

Tests made stricter: the scope-report replay compares every table that holds rows, not only the
recorded ones; it masks only times and days of its own run; a refused waiver and a rejudge must
leave the store exactly as it was. `scope-held-out` also records the rows the manager judges, and
those that must still pass, before and after each waiver. The builders of `scope-report.ts` moved to `scope-world.ts`; its fixture
is unchanged.

Product code was broken on purpose in thirteen places of this behaviour and restored: each break fails a
test.

All five recordings give the same bytes on a second run and at a load of about 50 on 3 cores, and
hold no folder of the recording machine.

feat/rust-next moved while the gates ran (W10-NODE1); it merges without conflict and was not merged
again. The tested base is bde3a35a.

- End: Thu Dec 31 09:33:56 UTC 2026
