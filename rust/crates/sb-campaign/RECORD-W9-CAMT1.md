# Port record: W9-CAMT1 (`campaign-manager.test.ts`, first third)

- Start: Thu Dec 31 00:03:46 UTC 2026

Ported: lines 1-4004 of `src/campaign/campaign-manager.test.ts` (111 declarations, 121 cases with the
11 layouts) onto the manager in `sb_campaign::campaign::campaign_manager`. No product code changed:
no case showed a porting error.

## Files (lines at the time of writing), under `src/campaign/campaign_manager/`

| file | lines | what |
|---|---|---|
| `tests_camt1_support.rs` | 1252 | the original's lines 1-460: fake task manager, planner, outside world, waits |
| `tests_camt1_a.rs` | 118 | cases 1-3 and 5 of the suite |
| `tests_camt1_b.rs` | 1260 | case 4, and lines 570-1499 |
| `tests_camt1_c.rs` | 1582 | lines 1500-2673 |
| `tests_camt1_d.rs` | 1945 | lines 2674-4004 |
| `tests_camt1_heldout.rs` | 505 | the checker's 17 campaigns |

Fixtures, under `rust/fixtures/sb-campaign/W9-CAMT1/`: `ported-tests.txt`, `record-held-out.ts`
(its header says how to run it) and `held-out.json`. Units that port the other thirds take
`tests_camt1_support.rs`. `mod.rs` gained the module lines.

The clock is the real one, as in the original; a case waits for a state (up to 60 s).

## Cases

None is left and none needs the evidence builder of the boot stage. The 11 envelope-commit layouts
were already replayed by W9-CAM4 (`part3.json`, "git: test: the envelope commit, ..."). Compared with
the original, that replay does not assert that the capture frame was never hashed, that the one commit
is `HEAD`, or that the ledger and old frame stay on disk, so the case is also ported here.

Platform: `dispose() resolves once the git probes ...` is `cfg(unix)` (module `probes` of
`tests_camt1_d.rs`). The original patches Node's process start; here a recording `git` script stands
first on `PATH` and the test runs itself again in a child. `held-out.json` is read with
`sb_replay::load_here`; it runs a real `git`.

## Independent check

A checker that did not write the port read it against the original and ran 17 campaigns of its own on
both sides: all equal. It made 15 temporary breaks of the product, each undone. Repairs, all in test
code: the fake planner reported a ladder range of 0-0 where the original's mock leaves it out (the
manager then uses the ladder's length); four waits the original does not have were removed; duplicate
helpers were merged into the support file; an unneeded `dead_code` allowance and an unread record were
removed.

Not checked: macOS, a case-folding file system.

## Await points

No async function of the product was ported or changed. The async helpers of the test code await only
the state they wait for (`wait_for`, a 50 ms sleep between looks, one yield once it holds) and
`dispose` of each manager when a case ends; the fake planner's async methods await nothing.

## Changes outside this unit's files

- `mod.rs`: the module lines.
- `tests/replay_modules.rs`: the merge of `feat/rust-next` with W9-CAM3 (`find_latest_lineage_task`
  returns a `Result` there, and `Task` gained `estimated_cost_usd`).

## Left out, with the proof

Nothing.

## Gates

On the tree with `feat/rust-next` at `cdc11496d` merged, and W9-CAM3 as its branch stood when merged
(`claude/campaign-manager-rust-port-p2sduq`; it was not yet on `feat/rust-next` then). Both moved
while the gates ran; `git merge-tree` shows no conflict of this branch with `feat/rust-next`. A trial merge of
`feat/rust-next` at `9707a58b1` (not committed) passed clippy and the tests of `sb-campaign`.

- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py N 4`: 3817, 4541, 3924 and 3908 tests passed, none failed. Part 4 ran with git
  2.47.1 on `PATH`: with this machine's git 2.43 the three cases of
  `xtask/tests/fix_guarded_rewrite_test.rs` fail, as `rust/xtask/RECORD-W11-GATE1.md` states of the original.
- `npx vitest run src/tests/provider-key-literals.test.ts`: passed.
- With `TMPDIR` behind a link and no global git configuration: the `camt1` tests passed.
- Under heavy load: `held-out.json` recorded again with the same bytes; the `camt1` tests passed.

- End: Thu Dec 31 02:40:59 UTC 2026
