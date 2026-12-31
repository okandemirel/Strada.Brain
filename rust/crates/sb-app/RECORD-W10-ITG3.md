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

feat/rust-next with claude/rust-composition-root-avtnql (W10-BOOT2, unfinished) merged; nothing of
that unit was changed here.
