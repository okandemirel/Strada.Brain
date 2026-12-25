- Start: Fri Dec 25 02:40:56 UTC 2026

# W2-BUD: budgets and billing

## Files

| Original | Lines | Rust (`sb_budget::`) |
| --- | --- | --- |
| `agents/providers/billed-call.ts` | 225 | `agents::providers::billed_call` |
| `agents/providers/lost-usage.ts` | 68 | `agents::providers::lost_usage` |
| `budget/budget-config-store.ts` | 129 | `budget::budget_config_store` |
| `budget/budget-types.ts` | 173 | `budget::budget_types` |
| `budget/cost-model.ts` | 7 | `budget::cost_model` (re-export) |
| `budget/unified-budget-manager.ts` | 782 | `budget::unified_budget_manager` + `owner`, `reservations`, `ledger`, `policy`, `events`, `snapshot` |
| `campaign/campaign-billing.ts` | 54 | `campaign::campaign_billing` |
| `daemon/budget/budget-tracker.ts` | 133 | `daemon::budget::budget_tracker` |

## Left out (searched in `src/` and `scripts/`, tests aside)

- `BUDGET_SOURCES`, `isBudgetSource`: the list is read only by the function, which nothing calls.
- `RESERVATION_MAX_AGE_MS`: definition only. The constant of the same name in
  `agents/multi/agent-budget-tracker.ts` is its own. Tests write the six hours out.
- `chargeReservation`, `resetWarningFlags`: definitions only. (`daemon-storage.ts` has a prepared
  statement called `chargeReservation`; it is not this method.)
- `BudgetTracker.isExceeded`, `isWarning`: nothing calls them.
- `insertBudgetEntryWithAgent` of the storage adapter is not in the trait: the manager never calls it.
  `getBudgetConfig` is not either: the config store reads `getAllBudgetConfig`.

`budget/cost-model.ts` is folded into a re-export of `sb_values::common::cost_model`.
`verificationPct` (on the owner list) is ported as it is.

## Lower crates and workspace (additive)

- `sb-contracts`: `AppError` gained `spend: Option<Box<CarriedUsage>>`, the `usage`/`usageBy` a chain
  hangs on a thrown error; `CarriedUsage` and `LostUsagePart` are new. `AppError::new` sets `None`.
  `AppError` also gained `code: Option<String>`, the `code` of a `SqliteError` or a system error: the
  log line of a refused admission carries it, so `DaemonStorage` has to fill it from `DbError::code`.
  A unit that writes `AppError { .. }` out in full must add both fields.
- Root `Cargo.toml`: `sb-contracts` entered `[workspace.dependencies]`.

## Shapes a later unit meets

- `BudgetStorage`, `BudgetConfigStorage`, `TrackerStorage`: what `DaemonStorage` has to implement.
  Optional operations of the adapter are `StorageCapabilities`.
- `BudgetEventBus` receives `BudgetEvent`; `ConfigUpdated` carries the whole config, which
  `sb-contracts`' `BudgetConfigSummary` cannot hold.
- `ProviderUsageLedger::record` returns a `Result`, as the original's can throw.
- `billed_chat` and `billed_stream_or_chat_text` take an `Rc<dyn IAIProvider>` and return the task.

`reservation_count` has no product caller, as in the original; it is kept.

## Differences

- The error in the log line of a refused admission has no `stack`.
- `BudgetEstimates.kind`, always `"estimate"`, is not a field; whoever writes the snapshot out adds it.
- The installed usage ledger is the thread's (`thread_local`), not the process's.
- `ProviderResponse.usage` in `sb-contracts` is not optional, so a reply with no usage field cannot
  reach `billed_chat`; it arrives as 0 in and 0 out and the log gives that reason.
  `report_served_usage` takes `ServedReply`, which can say "no usage field".
- `updateConfig` is typed: the original's `typeof` refusals of a non-number cannot be reached.

## Async functions and their awaits

| Original | Awaits | Rust | Awaits |
| --- | --- | --- | --- |
| `billed` | 1: `await call()` | the future `billed` starts | 1: `call.await` |
| `billedChat`, `billedStreamOrChatText` (not async) | 0 | same names | 0 |

Nothing else in these files is async or returns a promise.

## Test stand-ins

`tests/common/daemon_storage.rs` is the budget part of `DaemonStorage` (a later unit) over
`sb-sqlite`, with the original's SQL; its tables are created in their migrated form. The contention
proof runs through it, against the original's real `DaemonStorage` in Node.

## Proof

Node 26.15.0, `npm ci` run, toolchain of `rust/rust-toolchain.toml`. After `origin/feat/rust-port`
was merged in:

| Command (in `rust/`) | Result |
| --- | --- |
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast` | 1577 passed, 0 failed, 0 ignored |

- Recorded cases: `fixtures/sb-budget/record.ts` runs the original; `cases.json` and `heldout.json`
  (generated after the port, `SB_SEED=553311`) hold 1100 cases each, all equal in `tests/replay.rs`.
- Test files: `fixtures/sb-budget/ported-tests.txt` lists each case by name. 212 of 224 have a
  counterpart; 11 are dropped with left-out code and 1 (the ledger installed at boot) waits for the
  bootstrap port. Five of the 212 cover only part of their case, and cannot close here:
  - tripwire, "no file bills one call twice": the check of the task-executor call sites
  - adversarial, the registry-row migration: the migration is `DaemonStorage`'s
  - `billed-call`, "a reply with no usage field": only through `report_served_usage`, no log line
  - campaign billing, the planner and style-analysis cases: stand-ins make the calls
- Contention: `tests/contention.rs` runs the original's `DaemonStorage` and manager in Node
  (`fixtures/sb-budget/driver.ts`) and the port on one database: Node holding first, Rust holding
  first, and both admitting at once, which never commits more than the limit.
- Independent check: its own inputs against the original; the two differences it found are
  repaired, with `tests/storage_errors.rs`.

Not checked: macOS; a rollback that fails inside SQLite itself (injected instead).


- End: Fri Dec 25 04:00:08 UTC 2026
