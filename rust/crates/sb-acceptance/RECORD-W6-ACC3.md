# W6-ACC3: acceptance tests

- Start: Fri Dec 25 23:12:24 UTC 2026

Ported by three writers and checked by one checker. Recorded with Node 26.15.0. Every test of the eight
listed files has a row in `fixtures/sb-acceptance/W6-ACC3/ported-tests.txt` (154 tests,
one left: the type check that needs `ProviderManager`). Every dependency unit was on the base.

## Area "files": acceptance files and constructs

### Files

Paths are under `rust/crates/sb-acceptance/src/campaign/`. Line counts are of the Rust files.

| Original | Port | Lines |
| --- | --- | --- |
| `acceptance-constructs.ts` (65) | `acceptance_constructs.rs` | 40 |
| `acceptance-files.ts` (2619): constants, error, re-exports | `acceptance_files.rs` | 69 |
| scanner, tokens, string writers | `acceptance_files/csharp/lexer.rs` | 636 |
| name walk, `systemAssertsRow`, `checkBodySha` | `acceptance_files/csharp/names.rs` | 384 |
| rendering, assembly plan, meta files, file set | `acceptance_files/render.rs` | 612 |
| stamps, hashes, harness faults | `acceptance_files/harness.rs` | 100 |
| the harness source | `acceptance_files/AcceptanceFixture.cs` | 551 |
| project reading, walk, input detection, assembly scan | `acceptance_files/unity_project.rs` | 442 |
| materialize, restore, remove, git exclude | `acceptance_files/store_sync.rs` | 383 |
| the lint | `acceptance_files/lint.rs` | 464 |
| foreign-namespace scan and the three readers only it uses | `acceptance_files/foreign_scan.rs` | 171 |
| public surface and the member readers it uses; harness doc | `acceptance_files/surface.rs`, `harness_api_doc.txt` | 509, 50 |

`AcceptanceFixture.cs` and `harness_api_doc.txt` were written out by node from the original's
evaluated strings, and the replay compares both byte for byte.

### Await points

None in either file or in the port: every function is synchronous.
`grep -n "^async\|async \|await " src/campaign/acceptance-files.ts src/campaign/acceptance-constructs.ts`
finds only the C# keyword list and C# text inside strings.

### Left out

`toPosix` (identity on a posix path; the port uses `sb_js::path::relative` directly) and `stripBom`
(written inline at its callers). Search: every top-level `function` and arrow `const` of the two
originals, in snake case, against every `fn` of this area's files only:

```
76 functions; without a fn of the same name: ['toPosix', 'stripBom']
```

### Placement

Some helpers sit in another submodule than the task listed, next to their only reader:

- `bracesUnderConditional`, `declaresTypeLikeName`, `identifierSpelling`: `foreign_scan.rs`, not `lint`.
- `squash`, `withoutAttributes`, `beforeInitializer`, `memberSignature`: `surface.rs`, not `lint`.
- `balanced`: `csharp/lexer.rs`, not `lint`.
- `stampCSharp`, `carriesOwnStamp`: `harness.rs`, not `render`.

### Shape differences

- Throwing functions return `Result`; `AcceptanceFilesError` shows the original's message.
- `ACCEPTANCE_FIXTURE_SOURCE` is `acceptance_fixture_source()`.
- Outside text that can hold a lone surrogate is `JsString`.
- `InputInjection::detail` is `&'static str`.
- Recursion on outside input takes a `DepthGuard`: interpolation holes 3000, the project walk and
  the foreign-file listing 4096.

### Changes to lower crates

None.

### Proof

- `cases-files.json` (1494 cases, recorded from the original by `record-files.ts`) and
  `heldout-files.json` (1470 cases, `SB_SEED=40961`) replay equal in `tests/replay_files.rs`. Tree cases hold the
  whole tree (path, mode, bytes, link target) before and after `materialize`, `restoreAcceptance`
  and `removeEphemeral`; `setEphemeralExclude` is seen through those three.
- Every `it` of the two test files: `ported-tests.txt`.
- All three walks of the original sort what `readdir` returns, so no case depends on the system's
  order. The `norepo` cases need a temp folder that is in no git repository, and are their own test.
- The two ephemeral tests run the local `git` (`init`, `check-ignore`, `status`).

### Not done

No Unity editor: the C# is compared as bytes only. macOS was not run.

## Area "settle": acceptance-prompt, scope-settle, playmode-run

| original | lines | Rust (`sb_acceptance::campaign::`) | lines |
|---|---|---|---|
| `campaign/acceptance-prompt.ts` | 283 | `acceptance_prompt` | 366 |
| `campaign/scope-settle.ts` | 420 | `scope_settle` | 596 |
| `campaign/playmode-run.ts` | 282 | `playmode_run` | 383 |

Proof: `record-settle.ts` → `cases-settle.json` and, with `SB_SEED=90210`, `heldout-settle.json`
(3412 cases each), replayed by `tests/replay_settle.rs`. The 40 tests of the two TypeScript test
files are listed in `ported-tests.txt`; `acceptance-prompt.ts` has no test file of its own and is
covered by the recorded cases.

### Await points
None on either side: all three originals are synchronous.

### Left out, with the search
- The two local `clip` functions (scope-settle.ts 32-35, acceptance-prompt.ts 40-43) are
  `scope_verdict::clip`. `grep -rn -A3 "function clip" src/campaign` shows the same body in both
  and in scope-verdict.ts (the latter only naming its variable `flat`). acceptance-prompt's `flat`
  is that `clip` with no length limit.

### Shape differences
- `read_playmode_run` takes the clock (`now_ms`) as a fourth argument, as `generate_campaign_id`
  does. The original calls `Date.now()` inside.
- `PLAYMODE_RUN_RECORD_REL` is written with `/`.
- `Pick<...>` arguments: the prompt functions take `&CampaignMilestone`; `promptedRequirementIds`
  and `acceptancePromptFor` take the ledger (and GDD path) instead of the campaign.
- `rows_*` return owned rows; `unbound_rows_of` returns `Vec<(rid, text)>` in insertion order;
  `acceptance_block` takes `AcceptanceBlockInput` with `unbound` as a slice (empty for none).
- `scope_bounce_text` takes a not-green verdict's `state` and `reasons`, and the failures map is
  not optional.
- `infrastructure_only` and `worker_integrity` take `sb_contracts`' `TaskRunIntegrity`;
  `ended_on_outage` takes `RunIntegrity`. Keys are typed, so the original's `isTerminalKey` filter
  and its non-array `terminalKeys` branch have nothing to remove.
- `WorkerRunRecord` is a struct, with `From<&PlaymodeRunEvidence>`. Prose verdicts are
  `TaskTestVerdict`. Type guards on non-strings in `failsOnlyOnAcceptance` are the types.
- `parse_worker_lines` returns the disputes themselves. Its pattern is a literal that spells
  `ACCEPTANCE_DISPUTE_PREFIX` with `\s+`.
- A record nested deeper than `sb_js::json`'s limit reads as malformed.

### Lower-crate additions
None.

### Not done
- `UNMEASURABLE_PROOF_RE` belongs to `campaign-manager`; one test holds a copy of it, which the
  port of that file must replace with its own.
## Area "author": acceptance-author, acceptance-checkout, acceptance-gate

| original | lines | Rust (`sb_acceptance::campaign::`) | lines |
|---|---|---|---|
| `campaign/acceptance-author.ts` | 682 | `acceptance_author` (re-exports), `acceptance/{author, writer_prompt, writer_reply, writer_select}` | 24 + 571 + 293 + 236 + 289 |
| `campaign/acceptance-checkout.ts` | 107 | `acceptance_checkout` | 204 |
| `campaign/acceptance-gate.ts` | 354 | `acceptance_gate` | 687 |

Proof: `record-author.ts` → `cases-author.json` and, with `SB_SEED=58213`, `heldout-author.json`
(2536 cases each), replayed by `tests/replay_author.rs`: results, error texts, log lines, billed
rows, and every collaborator call with the microtask it was made in. The 49 tests of the four
TypeScript test files are in `ported-tests.txt` (48 ported, 1 left); `acceptance-checkout.ts` has no
test file of its own and is carried by the recorded cases.

The `measure` cases whose run record cannot be removed (`recordDisk` `dir`, `parentFile`) hold the
operating system's own refusal. They are a test of their own
(`a_run_record_that_cannot_be_removed_matches_the_original`), recorded on Linux and run there only.

### Await points

| function | original, in order | Rust |
|---|---|---|
| `run` | one `billedStreamOrChatText` per provider call, batches then the one regeneration | the same |
| `write`, `regenerate`, `rebind`, `revise` | none: each returns `run`'s promise | await `run` in place, no task |
| `repairCompile` | `this.run(...)`, only when something is asked | `start(run(...)).await`, only then |
| `measureAcceptance` | `deps.lock()` (when given); `deps.revision()`; `runOnce` for the first run, each chunk and the re-run, each holding one `deps.runBatch()`; `deps.revision()`; `deps.afterRelease?.()` (one await whether or not given) | the same; a missing `after_release` is one `yield_now` |
| `restoreCommittedAcceptance` | `indexChangedFiles` | `start(index_changed_files(..)).await` |

Everything else is synchronous on both sides.

### Left out, with the search
- The default health check, `ProviderHealthRegistry.getInstance().isAvailable(name)`:
  `AcceptanceAuthorOptions::is_healthy` is required. The Rust registry is a value with no process
  instance: `grep -rn "get_instance\|OnceCell" rust/crates/sb-providers/src/agents/providers/provider_health`
  finds nothing, and `ProviderHealthRegistry::new` is the only constructor. Whoever wires the writer
  passes the registry's `is_available`.
- The type check that `ProviderManager` is a `WriterProviderSource`: no Rust crate declares a
  `ProviderManager` (`grep -rli "provider_manager\|ProviderManager" rust/crates/*/src` finds nothing).

### Shape differences
- `WriterProviderSource` is a trait over `PickedProviders`; the two optional methods default to
  "no bare provider" and "allowed".
- `AcceptanceAuthor` is `Clone`, so `run` can own it. Its trait is `AcceptanceAuthorLike`.
- `parse_writer_reply` returns `WriterReply::{Read, Refused}`.
- `AcceptanceGateDeps`' functions are `Rc` closures; `AcceptanceMeasurement::tests` is a list in the
  original's key order.
- `StoredAcceptance` borrows the ledger's sources and error.

### Visibility changes inside this crate
`acceptance_files`' `resolve_root` and `scope_verdict`'s `lower` are `pub(crate)`.

### Lower-crate additions
None. No dependency added or removed.

### Not done
- The process usage ledger (`createProviderUsageLedger`) is a later unit; the usage tests book through
  a stand-in, as `sb-unity`'s do.
- Nothing was run on macOS.

## Independent check

Held-out inputs of the checker's own, recorded from the original under Node 26.15.0 and kept out of the
repository: about 105,000 for names, lint, render, constructs, scans, plans and trees; 3,600 trees with
refused permissions; 49 at the size and nesting limits; 88,281 for settle, prose, prompt and the playmode
record; 58,927 for author, gate and checkout; 13 kinds of stand-in git over 12 checkouts.

Repaired, each with a test:
- A refused removal says what Node says. Two of its tests return early when run as root; they were run as
  an unprivileged user.
- git's standard error counts against `maxBuffer`.
- git past its 20 s is sent SIGTERM (`acceptance_checkout_git.rs`).

Clean-up without a change of behaviour: one `join` for this unit and `scope_verdict.rs`;
`acceptance_files` no longer re-exports `ACCEPTANCE_DIR`.

## Dependencies and lower-crate additions

Dev-dependency `sb-records`: the settle tests call `derive_test_verdict`.

`sb_codeintel::intelligence::framework::terminate`: the existing function, now public.

## Not proved

- Compiling the rendered C#: there is no Unity editor. It is compared as bytes.
- macOS: nothing was run on it.
- Lone surrogates in ids, revisions, the GDD path, test names and provider error messages: the port types
  these `String`.

## Gates

After merging `origin/feat/rust-port`, with Node 26.15.0: `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings` pass; `cargo test --workspace` 4504 passed,
0 failed, 7 ignored. After the last repair: fmt and workspace clippy again, and the tests of
`sb-acceptance` and `sb-codeintel` (964 passed, 0 failed).

The gates ran as root. `a_folder_the_system_will_not_let_go_is_worded_as_rm_words_it`
(`acceptance_files_disk`) and `a_previous_record_the_system_will_not_let_go_is_worded_as_rm_words_it`
(`acceptance_gate`) return early there; both were run and passed as an unprivileged user on the final tree.

- End: Sat Dec 26 01:36:20 UTC 2026
