# W2-SEC1 port record

- Start: Fri Dec 25 00:20:33 UTC 2026

## Files

| Original (lines) | Rust, under `src/` (lines) |
| --- | --- |
| security/access-policy.ts (71) | security/access_policy.rs (36) |
| security/auth.ts (219) | security/auth.rs (77) |
| security/dm-policy.ts (586) | security/dm_policy/{approval_policy (94), shell_risk (536)}.rs |
| security/framework-package-path.ts (122) | security/framework_package_path.rs (164) |
| security/open-no-follow.ts (58) | security/open_no_follow.rs (94) |
| security/path-guard.ts (559) | security/path_guard/{sensitive_paths (64), confinement (396), lease_redirect (92), csharp_names (32), mod (49)}.rs |
| security/prompt-injection.ts (426) | security/prompt_injection.rs (467) |
| security/rate-limiter.ts (471) | security/rate_limiter.rs (506) |
| security/read-only-guard.ts (296) | security/read_only_guard.rs (211) |
| security/shell-lexer.ts (342) | security/shell_lexer.rs (582) |
| security/user-authorized-paths.ts (139) | security/user_authorized_paths.rs (139) |
| agents/tools/file-write.ts: openFileInsideRoot, writeFileInsideRoot | agents/tools/file_write.rs (67) |
| agents/tools/shell-exec.ts: redirectSourceProjectPath, redirectSourceWorkingDirectory | agents/tools/shell_exec.rs (41) |
| vault/path-policy.ts: canonicalVaultPath | vault/path_policy.rs (11) |

Change to a lower crate, additive: `sb-js/src/path/win32.rs` gains `normalize`
(`path.win32.normalize` as Node 26.15.0 has it) and its helper `is_reserved_name`.

## Left out

Each proof was checked by searching `src/` and `scripts/` for importers and callers
outside tests.

- A1, read-only-guard.ts: `ReadOnlyGuard`, `filterToolsForReadOnly`,
  `getReadOnlyToolSummary`, `PendingConfirmation`, `READ_ONLY_TIMEOUT_MS`. Product code
  imports only `checkReadOnlyToolAccess`, `createReadOnlyToolStub`,
  `getReadOnlySystemPrompt`. The `PendingConfirmation` types in the channels are their
  own declarations. `WRITE_TOOLS` and `READ_TOOLS` are ported.
- A2, auth.ts: the Slack checks, options and sets; `hasAllowedDiscordRole`; adding and
  removing Discord users and roles; `getDiscordAuthStatus`; the five `getAllowed*`.
  access-policy.ts: `isAllowedByDualAllowlistPolicy`. No product callers.
  `isDiscordIdAllowed` is ported.
- A6, A7, dm-policy.ts: the session preference functions, `isApprovalRequired`,
  `exceedsThreshold`, `cleanupExpiredPrefs`, `isExpired`, `createDMPolicy`,
  `isDestructiveOperation`, `DESTRUCTIVE_TOOLS`. No product callers
  (`deps.createDMPolicy` in stage-runtime and `DESTRUCTIVE_TOOLS` in the task classifier
  are unrelated declarations of the same names).
- C4, rate-limiter.ts: the re-export of `estimateCost`; it is in `sb_values`.
- C7: `DMPolicy` keeps `init_from_profile` and `is_autonomous_active`, with three states
  per key (no entry, off, on) and a separate expiry map.

## Await points

`ready(x).await` stands for one `await` of an `fs/promises` call.

| Function | Original | Rust |
| --- | --- | --- |
| openNoFollow | lstat, open, Promise.all(stat, lstat), truncate (if asked), close (error path) | the same five, same order and conditions |
| openFileInsideRoot | Promise.all(realpath, realpath), then returns openNoFollow | one await, then `start(open_no_follow).await` |
| writeFileInsideRoot | openFileInsideRoot, writeFile, close | the same three |
| resolveRealRoot | stat, realpath (on a miss) | the same |
| deepestExistingAncestor | realpath once per level | the same |
| validatePath | resolveRealRoot, realpath(path), realpath(parent), deepestExistingAncestor | the same, same conditions |
| manifestWriteRefusal | readFile, only when no earlier content is given | the same |

No other ported function is `async`.

## Choices a later unit needs to know

- `DMPolicy`, the rate limiter and the caches are single-thread state (`!Send`).
- `RateLimiter::new` takes the spend ledger as `Option<&dyn SpendLedgerReader>`.
- `set_retrieval_logger` stands for `globalThis.__strada_logger__`, which only a test sets.
- A bare `toLocaleString()` in the rate limiter is ported as `en-US`; the original follows
  the process locale.
- Wrapper recursion in the shell check stops at a fixed depth (`WRAPPER_DEPTH`) with
  Node's `RangeError`. Node's own limit varies with how warm the code is, so the recorded
  depths are 100, 1000 and 10000.
- The crate is `cfg(unix)`.

## Proof

- Recorder: `rust/fixtures/sb-security/W2-SEC1/record.ts`, Node 26.15.0, clock and ids
  pinned, no network. `cases.json` (seed 20261225) and `heldout.json` (seed 777001,
  made after the port) replay through `tests/replay.rs`. A key-shaped test string is
  stored as `$KEY` and filled in by both sides.
- macOS: the original recorded there with both seeds differs in 9 of 24,474 cases, all in
  `canonicalVaultPath`: a name takes the letter case it has on disk, and `link/file/..` is
  resolved. They are in `cases.macos.json` and `heldout.macos.json`. The folders above the
  checkout are written as `$UP` and `$UP2`; 27 results held the recording machine's.
- Differential fuzz: seeds 2001-2030 (12237 cases each) recorded and replayed with
  `SB_SECURITY_FIXTURE=<file> cargo test -p sb-security --test replay`, all equal. The
  checking pass below added about 1.4 million cases of its own.
- Existing tests: `rust/fixtures/sb-security/W2-SEC1/ported-tests.txt`.

## Tests

`ported-tests.txt` lists every case. Cases that go with left-out code are marked there
with the reason; among them read-only-guard "should return empty string when disabled",
which only exercises the left-out class (the live prompt function takes no switch). The
five `estimateCost` cases run through `sb_values`' `estimate_cost_with_cache` with no
cached tokens. Eight cases of live behaviour cannot close yet:

- open-no-follow: the case that checks its own mock of `O_NOFOLLOW`, and the
  `readRegularFile` case (skills/project-files.ts).
- path-guard-credential-stores: the two command-scanning cases
  (agents/tools/shell-sensitive-paths.ts).
- path-guard-framework-packages: the four file-tool cases (file-edit.ts, file-manage.ts,
  file-write.ts tools).

Test-only observers, in the `test-hooks` build only, stand where the original tests stub a module:
`open_no_follow::observers` (run something right before the open; leave `O_NOFOLLOW`
out) and `path_guard::observers` (the owner file's times; how often it was read).
path-guard-ino-precision has no observer: ids here are always whole 64-bit numbers, and
its assertions are unchanged.

Stand-ins: the spend ledger is an in-memory list behind `SpendLedgerReader`, so the two
restart cases do not reopen a real database; the provider default models are copied from
provider-registry.ts; rate-limiter dates are in 2099 because virtual time only moves
forward.

System-dependent: the other-letter-case case in `path_guard_real_form_test` returns
early on a case-sensitive volume, so it did not assert here; `toLocaleString` as above.

## Test hooks

Everything that exists only for tests is under `#[cfg(any(test, feature = "test-hooks"))]`:
`open_no_follow::observers`, `path_guard::observers`, `path_guard_cache_sizes` and the two
counts behind it, `directive_patterns`, `model_matches`, `set_retrieval_logger` with its
type and thread-local, and the places that call them. The crate's tests turn the feature on
through a dev-dependency on itself; no other build does.

Shown on a clean `cargo build -p sb-security`: rustc is not given the feature; `nm` finds no
symbol of any hook (66 with `--features test-hooks`); a probe that imports one fails with
"found an item that was configured out". The library's metadata still holds the names of
some configured-out items, which rustc keeps for that message.

## Check

A separate pass recorded the original with generators of its own (path guard, shell
checks, prompt injection, policy, limits) and replayed them. It repaired two
differences, each with a test: a braced special parameter is listed without its braces,
and a NUL in the root is reported ahead of a missing parent. When the parent and the
root both fail to resolve for other reasons, which error Node reports depends on timing;
Rust reports the parent's.

## Gates

On Linux, after merging `origin/feat/rust-port`: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass,
the last with Node 26.15.0 first on `PATH` (under Node 22 some `sb-replay` and
`sb-records` tests fail). Last run: 169 test binaries, 1213 tests passed, none failed.

## Waiting

- Path rules on a case-insensitive file system have to be re-run on a Mac.

- End: Fri Dec 25 02:52:50 UTC 2026
