## Area "author": acceptance-author, acceptance-checkout, acceptance-gate

| original | lines | Rust (`sb_acceptance::campaign::`) | lines |
|---|---|---|---|
| `campaign/acceptance-author.ts` | 682 | `acceptance_author` (re-exports), `acceptance/{author, writer_prompt, writer_reply, writer_select}` | 24 + 571 + 293 + 236 + 289 |
| `campaign/acceptance-checkout.ts` | 107 | `acceptance_checkout` | 204 |
| `campaign/acceptance-gate.ts` | 354 | `acceptance_gate` | 687 |

Proof: `record-author.ts` → `cases-author.json` and, with `SB_SEED=58213`, `heldout-author.json`
(2536 cases each), replayed by `tests/replay_author.rs`: results, error texts, log lines, billed
rows, and every collaborator call with the microtask it was made in. The 49 tests of the four
TypeScript test files are in `ported-author.txt` (48 ported, 1 left); `acceptance-checkout.ts` has no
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
