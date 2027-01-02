- Start: Sat Jan  2 11:47:50 UTC 2027
# W12-WIN4 record

Windows: launcher, providers, git, extensions, log. Windows runs on GitHub's `windows-latest`
through a temporary workflow that ran these tests and then broke, one at a time, what each new
test guards (a test that still passed, or failed without a test result, counted as a failure).
Last runs of it, both green: 53314154647 (95141d88), 53316537334 (merged head 6bb5c633).
The workflow is removed again; the tests are in crates that `ci/windows-crates.txt` already lists,
so `rust-windows.yml` keeps running them.

## Items

| id | ended | proof |
| --- | --- | --- |
| W2-LAUNCH.7 | test added; passed against nodejs.org | `sb-launcher/tests/windows_scripts_test.rs` `the_portable_node_is_fetched_from_nodejs_org` (`#[ignore]`, run with `--ignored`; run 53298372443) |
| W2-LAUNCH.8 | test added | `tests/launcher_test.rs` `runs_the_generated_windows_wrappers_with_a_node_path_containing_a_space`; ported-tests.txt line 9 |
| W2-LAUNCH.9 | test added | `windows_scripts_test.rs` `strada_ps1_and_the_generated_wrapper_parse_windows`; ported-tests.txt line 43 |
| W2-LAUNCH.10 | test added | `windows_scripts_test.rs` `the_cmd_download_verifies_the_zip_and_refuses_a_mismatch_windows`; ported-tests.txt line 42 |
| W10-WIN1.1 | test added; one porting error repaired | `sb-providers/tests/windows_live_checker.rs`, and `codex_spawn_live.rs`, where the original's `makeCodexSpawn` and the port run the same 9 children |
| W10-WIN1.2 | test added; two porting errors repaired | `sb-codeintel/tests/real_git_test.rs`; `git_fallback_test.rs`, `api_sync_test.rs`, `replay_{framework,pipeline,sync}.rs` run on Windows over a compiled git stand-in (`tests/win_git`) |
| W10-WIN1.3 | repaired (tests) | `sb-extensions/tests/ext2/stand_in.rs` is gh and df on Windows; `w7_ext2_replay.rs` |
| W10-WIN1.5 | measured; difference written below | next section |
| W10-WIN1.13 | test added; passes, no code change | `sb-log/tests/patient_windows_test.rs` |
| W10-WIN1.18 | repaired (tests, recorders) | `check-a.windows.json`, `fs.windows.json.zst`, `check_world.windows.json`, recorded from the original on Windows and compared in full by `replay_w6a.rs`, `replay_fs.rs`, `replay_framework.rs` |

## Porting errors found and repaired

Each failed on Windows before its repair, and the temporary workflow put each back and saw the
test fail.

- `sb-proc/src/host/windows.rs`: a child still alive when its run ended ended the whole process
  with a stack overflow; the waiting thread had 64 KiB, now 1 MiB. Test: the deadline cases of
  `windows_live_checker.rs`.
- `sb-codeintel/.../framework_files.rs`: removing a folder below an endless link gave an error
  where the original says nothing; a cached clone that is a link to a folder was never replaced.
  Test: `replay_pipeline.rs`.

## W10-WIN1.5, the measurement

The health-500 case of the boot smoke, on Windows, counting runs that left the temporary folder
behind: original 0 of 20 and 0 of 150, port 1 of 20 and 0 of 150. Both remove the folder right
after killing the daemon, and neither waits for it to be gone, so both are a race. The test keeps
not comparing what is left for this case on Windows.

A difference that stays: the port's `remove_all` (sb-devtools) ignores an error where the
original's `rmSync` throws. In the boot smoke on Windows a daemon ended by `SIGTERM` has no exit
code, so the run has already failed when the folder is removed: both exit 1, and a user would
miss only the original's stack trace about the folder. The success path, where the exit code
would differ, needs a daemon that leaves with code 0 by itself and still holds the folder.

## Results that depend on the system

- `sb-codeintel/W3-CI2/pipeline.windows.json`, `check_pipeline.windows.json` (git's and NTFS'
  own answers), and the three recordings of W10-WIN1.18.
- A gh case whose working folder is a file expects `ENOENT` on Windows. This answer is derived,
  not recorded; `codex_spawn_live.rs` shows the same spawn error from both sides.
- Cases of `w7_ext2_replay.rs` that stay Unix only: `create-225`, `files-1729`.

## Recordings

No item needs a recording of the launcher, so there is no `fixtures/sb-launcher/W12-WIN4/`; the
new recordings lie beside the tests that read them.

## Outside the items

`sb-replay/src/shadow/{mod,live}.rs`: the base did not compile for Windows (`PATIENCE` existed
only on Unix); the constant moved up one module.

## Gates
