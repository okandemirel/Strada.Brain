- Start: Fri Jan  1 15:51:25 UTC 2027

# W10-TMS1: the Teams channel leaves the Rust code, as it left the original

Original: `ce19aa93a` (channel removed) and `4a458ce63` (ws, js-yaml), merged from `origin/main`.
Branch `claude/teams-channel-removal-cna8bi`, on `feat/rust-next` at `135acccf0`.

## What changed in Rust

| Original | Rust |
| --- | --- |
| `common/constants.ts`, `channel-messages.interface.ts`: the type is gone | `sb-values` `SupportedChannelType`, `sb-contracts` `ChannelType` (a stored `teams` is now an unknown name) |
| `channel-spec.ts`: label gone, `namesRemovedChannel` | `sb-values/src/channels/channel_spec.rs` |
| `config*.ts`, `config-catalog.ts`: settings, defaults, catalog prefix | `sb-config` (schema, env names, types, assembly, dump, catalog rules) |
| `launcher.ts`: `refuseRemoved` | `sb-app` `get_launch_default_channel`; `--teams` field gone |
| `index.ts`: `--teams`, quick action resolved before the default, two refusing calls | `sb-app/src/index/{args,launcher,process}.rs`, `sb-door` root flags |
| `runtime-lifecycle.ts`: a removed channel is inferred as started | `sb-instance` |
| `bootstrap-channels.ts`, `boot-report.ts`, `command-handler.ts` | `sb-app/src/core`, `sb-tasks` `access.rs` |

The `teams` arm of `bootstrap_channels` ("not available in this build") left with the original's
arm. Dependency updates of `4a458ce63`: nothing in Rust. It changes only `package-lock.json` and
`web-portal/package-lock.json`.

## `git grep -il teams -- 'rust/**/*.rs'`

| File | Why it stays |
| --- | --- |
| sb-acceptance `requirement_rows/words.rs`, `tests/requirement_rows.rs` | a heading word of a design document, kept in `requirement-rows.ts` and its test (the brief places this heading in sb-tasks; sb-tasks names Teams nowhere now) |
| sb-values `channel_spec.rs` | `REMOVED_CHANNELS`, as the original |
| sb-instance `runtime_lifecycle.rs` and its test | the old `--teams` command line, as the original |
| sb-app `unit_launcher.rs`, sb-config `config_test.rs` | the original's removal tests |
| sb-app `w10_swt1_cli.rs`, sb-contracts `channel_type_test.rs`, sb-door `tests/route.rs` | Rust tests of the removal |

## Recordings

Every file below was recorded again with its own recorder on the merged original and compared,
decoded, with the committed one.

| File | Differences |
| --- | --- |
| sb-values/values, values-heldout (seed 918273) | channel constants and specs that name `teams`; the `formatSpec` input is `web, slack` now |
| sb-config/W2-CFG1/cases | the `teams` block, the `sweep TEAMS_*` outcomes, Teams errors of `validateConfig`, and the Teams line gone from 4 error messages |
| sb-config/W2-CFG2/cases | `describe 21` and `describe below 21` (the `teams.` prefix) |
| sb-app/W10-UPD1/around | cases whose input names `teams` |
| sb-app/W10-SWT1/root | the help texts: `--teams` line and `teams` in the channel list |
| sb-app/preset | the input of "every root flag before preset" loses `--teams`; outputs unchanged |
| sb-grammars/grammars | the hashes of the source files the merge changed; three Teams files gone. Not a Teams value, but its replay failed as "changed: record again" |

Recorders changed so that the drawn inputs stay where they were: W2-CFG1 keeps the seven
`TEAMS_*` names and fields in its draw lists, as leftovers of an old `.env`; W2-CFG2 keeps the
`teams.` key; record-values keeps `teams` among its words.

Not changed, because a new recording is equal: sb-daemon/W9-DMN2/reporting and reporting-late,
sb-tasks/W8-TSK3 (all four; `teams` there is a free channel name), sb-app/W10-SET1/heldout-wizard,
xtask/W11-GATE1/cases. There is no macOS or Windows file beside any of these.

Left as they are although a new recording would differ in text: `sb-js/zod.json` embeds the config
schema as test input for the zod port, which replays by itself; `sb-js/regex.json` likewise holds
strings from the removed files. `sb-campaign/W9-CAM1/capture.config.ts` still lists the removed
test files.

## For macOS

No case of this unit depends on the system.

## Gates

Tested base: `feat/rust-next` at 135acccf0, merged into the branch; it had not moved when the
gates ended. Node 26.15.0, git 2.43.

| Command | Result |
|---|---|
| `npx vitest run src/config src/channels src/core/launcher.test.ts` | 58 files, 1154 passed |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 4 passed |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `node rust/crates/sb-replay/node/pack.mjs` | no file changed form |
| `python3 ci/shard.py 0 4` | 3826 passed, 0 run again, 0 failed |
| `python3 ci/shard.py 1 4` | 5461 passed, 0 failed |
| `python3 ci/shard.py 2 4` | 4829 passed, 0 failed |
| `python3 ci/shard.py 3 4` | 3879 passed; 1 program run again and failed for good |

The failure in part 3 is `xtask --test fix_guarded_rewrite_test` (3 tests), the known result of
git 2.43 being older than 2.44. `src/tests/fix-guarded.test.ts` has the same known cause and was
not run here.

### Recordings under load

Replayed by the original with 50 busy loops on 3 of 4 cores, each compared with the committed file.

- No difference: values, values-heldout, W2-CFG1, W2-CFG2, W10-UPD1/around, W10-SWT1/root.
- `sb-app/preset`: one case of 276 differed, `set with a lock held by a host with a lone surrogate`
  (load average above 50, a case taking about 20 s). The original waits 15 s for the `.env` lock and
  treats a lock older than 30 s as stale, so a slow enough start breaks the lock and the save
  succeeds. A second replay without load had no difference. The unit did not change this case, and
  the recorder is left as it is.
- `sb-grammars/grammars`: no difference. It had 12 s of processor time after 12 minutes, so most
  of the busy loops were then stopped, and it finished under the lighter load.

### Checker

An independent checker ran 212 command cases and 20 booting cases on both sides and found no
porting error. It added two tests in `w10_swt1_cli.rs` and a case in sb-door `route.rs`.

## Not done

- Nothing was run on macOS.
- `sb-app/preset` does not agree with itself under heavy load in the case above.

- End: Fri Jan  1 20:22:18 UTC 2027
