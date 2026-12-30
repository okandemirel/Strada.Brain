# W10-WEBT2 port record: the canvas and change review route tests

- Start: Wed Dec 30 22:11:04 UTC 2026

## Files

| Rust file | lines | ports |
|---|---|---|
| tests/w10_webt2_canvas_routes_test.rs | 1395 | dashboard/canvas-routes.test.ts (61), tests/unit/canvas-routes.test.ts (16), dashboard/canvas-routes.ownership.test.ts (12) |
| tests/w10_webt2_canvas_storage_test.rs | 760 | dashboard/canvas-storage.test.ts (42), tests/unit/canvas-storage.test.ts (15) |
| tests/w10_webt2_support/mod.rs | 95 | the real store the tests put into the mocked states |

dashboard/change-review-routes.test.ts (36) was ported by W10-WEB3
(tests/w10_web3_routes_change_review.rs). Each case was read against the original here: none
lacks an assertion, so nothing was added. `fixtures/sb-web/W10-WEBT2/ported-tests.txt` lists all
182 cases.

## Left out

- No case is left. No case reads TypeScript source text.
- The one earlier "left" line that names a canvas (W10-WEB1's `canvas:save` frame) is of the web
  channel's tests, not of these files.
- "returns 413 for oversized request body": the original reads the 413 off a response whose
  `destroy` does nothing. On a socket the request is destroyed first, so the port asserts that
  no answer arrives and no row is written, as W10-WEB2 does for the body reader.
- No recording of its own for the ported cases: W10-WEB2 and W10-WEB3 recorded these routes.
  The check's held-out recording is under "Check".

## Product code and await points

Porting the cases needed no product change. The check found porting errors and repaired them in
`canvas_storage.rs`, `canvas_routes/`, `change_review_routes.rs` and `server/` (see "Check");
no lower crate changed. No async function was added and no await was added or removed. The tests
reach the mocked storage outcomes through the database: a dropped table, a `BEFORE INSERT` or
`BEFORE DELETE` trigger, and for "the version of its own write" an `AFTER UPDATE` trigger,
which `RETURNING` does not see.

No platform-dependent case.

## Check

- Recording: `fixtures/sb-web/W10-WEBT2/record-held-out.ts` with the inputs of
  `held-out-cases.ts` drives the original handlers behind a real node:http server (Node 26.15.0,
  no network, clock and ids pinned) into `held-out.json`: 5422 canvas and 736 change review
  requests and 15 tables a store is opened over. `tests/w10_webt2_held_out.rs` replays them and
  compares the whole answer (status, headers, bytes), the rows or files left and the log lines.
  A second recording beside 40 busy processes was byte for byte the same, and the replay passed
  there. Five other seeds with 1500 random requests each passed too (not committed).
- Ported tests: all 182 cases read against the originals; none is weakened, skipped or missing.
- "returns 413 for oversized request body": checked with the original handler on a listening
  node:http server and real sockets, with the body in one write, 100 bytes over, with a late last
  byte, chunked and never finished. Each connection closed with 0 bytes and no row was written; a
  body of exactly the limit was answered 200. The port's assertion is the original's behaviour.
- Repaired, each seen failing in the replay before the repair:
  1. A store opened over a table that the original's prepared statements refuse
     (`canvas_storage.rs`, `initialize`).
  2. A blob or a number that is no JSON in `shapes`, `connections` or `viewport` was not exported
     as the text the original parses (`canvas_routes/listing.rs`).
  3. A row whose primary key is a blob could not be saved (`canvas_storage.rs`, `by_id`).
  4. A `user_id` that is not text let the request through; the original throws, so the server
     answers its 500 and the project listing its own (`canvas_routes/mod.rs`, `listing.rs`).
  5. A NULL version after an unconditional save was a 409 where the original answers 200 with
     `"version":null` (`canvas_storage.rs`, `written_version`).
  6. A repeated decision for a recorded path with a lone surrogate was compared by its replaced
     text (`change_review_routes.rs`, `replayed_outcome`).
- Not repaired, log lines only, their steps marked `unlogged` in the inputs (the answers are
  still compared): the listing's refusal line for a session id that is not text, and the logged
  error for a recorded review id with a lone surrogate, which sb-workspace holds as a Rust string.
- Not repaired and not recorded, from reading only: a change path with a lone surrogate in a
  hand-written `review.json` is shown with U+FFFD, since sb-workspace's `ReviewedChange.path` is a
  Rust string too. A path a run records never holds one.
- No Rust code in the three modules is without a use.

## Gates

Tested base: `feat/rust-next` at f9d40ec36, with `claude/dashboard-server-rust-port-3ua5o3` at
41b38c1e (W10-WEB3) merged in; the tree at 9270f13fe. `feat/rust-next` moved to 215fbcb19 while
the tests ran; it was not merged. A trial merge has no conflict, and in sb-web its W10-WEB3 adds
only lines to that unit's record.

Linux, Node 26.15.0:

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`, whole workspace: clean.
- `python3 ci/shard.py 0..3 4`: 4246, 3633, 3611 and 4222 tests passed at first; no program run
  again, none failed.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
