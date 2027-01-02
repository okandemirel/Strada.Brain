- Start: Sat Jan  2 11:43:55 UTC 2027

# W12-APP2: what is built and never used, terminal wizard, wiring tests of sb-app

## Items

| Id | Ended | Proof |
|---|---|---|
| F457.1 | repaired: watcher gone, with the watch events, the debounced flush, `sync_package`, the store's `delete_source` | removed cases named in `fixtures/sb-codeintel/W3-CI2/ported-tests.txt`; recordings made again from the original |
| W10-BOOT3.5 | repaired: `set_tier_router` and the pass-through gone | `w10_itg1_bootstrap_stages_agents.rs` asks the `TierRouter` |
| F445.1 | repaired: the ITG1 set stays, the two BOOT2 stage files are gone | `fixtures/sb-app/W10-BOOT2/ported-tests.txt` |
| F438.1 | repaired: a shipped skill is its folder; the seven `index.ts` are gone. Trust and approval only see workspace skills (`skill_manager.rs`, `tier == Workspace`; `sb-app/src/skills/skill_cli.rs` refuses the others): unchanged | `sb-nodehost/tests/w12_app2_shipped_test.rs` |
| W10-BOOT2.8 | test added | `w10_boot2_project_vault.rs::the_skill_load_gives_up_one_turn_for_each_await_of_the_original` (seen to fail with one and with two more awaits) |
| M12.1 | repaired, `sb-grammars` included | `sb-app/tests/w12_app2_console_writes.rs`, `sb-rt/tests/w12_app2_closed_pipe_test.rs` (both seen to fail before) |
