- Start: Sat Dec 26 19:54:07 UTC 2026

## Files

| original (`src/daemon/`) | lines | port (`crates/sb-daemon/src/daemon/`) | lines |
|---|---|---|---|
| real-tree-guardian.ts | 787 | real_tree_guardian.rs | 1095 |
| reporting/digest-formatter.ts | 268 | reporting/digest_formatter.rs | 365 |
| reporting/digest-reporter.ts | 367 | reporting/digest_reporter.rs | 429 |
| reporting/notification-router.ts | 632 | reporting/notification_router.rs | 905 |
| reporting/quiet-hours.ts | 117 | reporting/quiet_hours.rs | 115 |

Recorded cases (`rust/fixtures/sb-daemon/W9-DMN2/`): `guardian.json` (690 guardian lives) and
`reporting.json` (1480 cases: formatting, truncation, quiet hours, router and reporter lives).
Added by the check: `guardian-late.json` (265 lives: answers that come late, overlapping
looks), `reporting-late.json` (386 cases: late chats, overlapping calls, restarts), and
`digest-new-york.json` and `digest-lord-howe.json` (40 digest lives each, recorded from
`reporting-late.ts` with `--tz`).
The V8 stack of a logged error is not recorded: the port has none.

## Lower crates (additive)

`sb-contracts`, `traits.rs`: `TaskControl::cancel`, a provided method that answers `Ok(())`. An
implementer over a real task manager has to override it. None exists yet outside test fakes.

Dev-dependencies added: `async-trait` (for the fakes of the async contracts) and `sb-channels`,
which is not on the unit's list of workspace dependencies: one router test routes through the
real `HubChannel`.

## W9-DMN1's croner, changed

`croner/mod.rs` gained `Cron::ms_to_next`: the original measures the wait from now as the
process's wall clock reads it. `croner/date.rs` reads a zone-less time as `Date` does, the
earlier of a repeated one (they differed on a half-hour clock change). `noteWriteBack`'s source
is a Rust `String`; its only caller passes a task id.

## Left out

W9-05: `getLastDigestTime`, `fallbackChatId`. The proof was run again:
`grep -rnwE "getLastDigestTime|fallbackChatId" src --include=*.ts | grep -v test` shows the two
definitions only.

## Owner list

The digest sections for errors, triggers, goals and promotions (W9-04) are ported; their parts
are between `// BEGIN W9-04` and `// END W9-04`.

## Wiring notes

Nothing here is wired into the binary. The unit that wires the daemon bootstrap has to:

- pass the channel's name to the router (`channel_name`), which the original reads off the sender;
- unsubscribe the guardian from the committed-lease listener before it calls `stop()`, as
  `bootstrap.ts` does, so that a late lease commit does not rearm it;
- give the guardian a `TaskControl` whose `cancel` reaches the task manager;
- give the file watcher its production `FileWatchBackend` (not one of this unit's files; W9-DMN1's
  record shows the mapping). No unit of the slim plan is named for that wiring.

## Await points

- `RealTreeGuardian::tick`: the look. `look`: the verifier; then, by verdict, the blind-tick note,
  the messages and the playthrough. `maybe_play`: the playthrough and its messages.
  `note_blind_tick`: its message. `tell`: the send, and one `yield_now` for the original's
  `.catch`.
- The guardian's timer callback: the tick, its failure handled detached.
- `DigestReporter::send_digest`: the channel send, only with a sender and a chat id. The cron
  callback starts it and does not await it.
- `NotificationRouter::notify`: the flush of expired groups, then `deliver` (one `yield_now` when
  it had already settled, for the returned promise). `deliver`: the channel send.
- `run_maintenance`: the group flush, then the quiet-hours transition.
  `flush_expired_groups`: each summary's delivery. `drain_buffered_notifications`: each owner's
  send.
- The router's timer and bus listeners: maintenance and `notify`, failures handled detached.

No other function of the five files is async in the original.

## Original tests

`rust/fixtures/sb-daemon/W9-DMN2/ported-tests.txt` names each case: the five files of the unit,
`notification-router.test.ts` (not on the unit's list) and the two heartbeat-loop files W9-DMN1
left. Two cases are left: one only reads `getLastDigestTime`, one walks the `strada daemon`
command tree, which is not on the base.

The shipped-triggers test builds the triggers itself, since the original's loader is not ported;
it knows cron triggers only and panics on another kind.
- End: Wed Dec 30 06:22:28 UTC 2026
