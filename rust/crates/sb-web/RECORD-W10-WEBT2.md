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

## Product code and await points

No product code was added or changed, so there are no new async functions. The tests reach the
mocked storage outcomes through the database: a dropped table, a `BEFORE INSERT` or
`BEFORE DELETE` trigger, and for "the version of its own write" an `AFTER UPDATE` trigger,
which `RETURNING` does not see.

No platform-dependent case.
