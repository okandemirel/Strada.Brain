# W6-BRW - browser automation

- Start: Fri Dec 25 15:45:48 UTC 2026

## Ported

`src/agents/tools/browser-automation.ts` (2457 lines) is
`sb_browser::agents::tools::browser_automation`, under `src/agents/tools/browser_automation/`:

| module | holds |
| --- | --- |
| `cookies` | `firstEntry`, `originOf`, the cookie matching and `Set-Cookie` functions, `cookieHeaderFor` |
| `credentials` | `credentialHeadersForRequest`, the two redirect errors' slot, `takeVettedDocument` |
| `error` | the errors the tool throws |
| `fetch_body` | `normalizeUrl`, `schemeOf`, `isDocumentRequest`, `readBounded`, `readForDelivery`, `relativeBaseOf` |
| `policy` | `mayFlattenRedirect`, the two fulfil functions, `installNetworkPolicy` |
| `session` | `loadConfig`, `browserSessionKey`, the session's life and its lock, `checkResolvedTarget` |
| `navigation` | `handleNavigate`, `gotoUnderPolicy`, `recoverRefusedNavigation`, `checkNavigationTarget` |
| `actions` | the other handlers, the downloads, `looksLikeExpression`, `validateScript` |
| `tool` | the class, `execute`, `executeAction` |
| `host`, `js_value` | what the tool takes from Playwright, and a value of `page.evaluate` |

`src/playwright/` is the client side of Playwright's protocol, as `playwright-core` 1.60.0 has it in
`coreBundle.js`: `connection` (messages, objects, errors), `state` (events), `objects` (the calls
and their waiters), `routes`, `stream` (a download), `protocol` (values), `driver` (the process and
its pipes). `playwright-rs` 0.22.0 only finds and starts the driver. The messages are read on the
runtime's thread, one a turn, as the original gets them in its own process.

The port is 6612 lines under `src/` (unit tests included) and 5882 under `tests/`. `host` and
`actions` hold small helpers with awaits of their own (`io`, `caught`, `check_path`, `open_inside`,
`make_directory`, `started`, `pipeline`); the table counts them as the call of the original they stand for.

## Left out

[W6-21] folded, as proven: `loadConfig` (lines 1486-1495) spreads `DEFAULT_SECURITY_CONFIG`, whose
`blockLocalhost` is `true` (`browser-security.ts:73`), and sets no `blockLocalhost`; `config` is
private; `grep -n "blockLocalhost|policyInstalled"` finds only lines 105-110, 1717-1725, 2300-2301,
2348 and 2367. So `policyInstalled`, the page-wide credential set and the "policy off" return of
`checkResolvedTarget` are gone. `setExtraHTTPHeaders` stays, called with an empty set.

## Changes to lower crates (additive)

- `sb-js`: `WhatwgUrl` has a `pathname`.
- `sb-net`: `Headers::entries`.
- `rust/Cargo.toml`: `sb-net` in `[workspace.dependencies]`.

## Await points

Original line and count, then the port's. Mutually exclusive `route.abort` calls that the original
writes in separate branches are one call in the port where one code selects the reason. An
`async` function that only returns another's promise is written `start(..).await` here.

| function (original line) | original | port |
| --- | --- | --- |
| `cookieHeaderFor` (748) | 1 | `cookie_header_for` 1 |
| `readBounded` (868) | 3 | `read_bounded` 3 |
| `readForDelivery` (935) | 9 | `read_for_delivery` 3 (the discard, the call of `deliver`, the wait of the failure path's `cleanup`) and `deliver` 7 |
| `cleanup` (952) | 2 (`close`, `rm`) | `Drop`, and the wait of its two callers |
| `fulfillCredentialedSubresource` (1104) | 8 | 7: the two `route.fulfill`, one per branch, are one call; then the spool's end (a turn, or one microtask without a spool) and `finish` |
| its `hopHeaders`, `onSetCookie` | 1, 1 | 1, 1 |
| `fulfillDocumentUnderPolicy` (1226) | 8 | 8 |
| its `hopHeaders`, `onSetCookie`, `buildDocument` | 1, 1, 1 | 1, 1, 1 |
| `installNetworkPolicy` (1344) | 2 | 2 |
| its route handler (1352) | 14 | 11: `handle_route` 9 and the kept document's block 2; four aborts are one |
| its socket handler (1439) | 1 | 1 |
| its redirect listener (1453) | 2 | 2 |
| its frame listener (1474) | 1, and `.catch` of the check | 2 |
| `execute` (1580), `executeAction` (1609) | 1, 0 | 1, 11 `start(..).await` of the returned promise |
| `handleNavigate` (1644) | 2 | 3, the third the returned `gotoUnderPolicy` |
| `gotoUnderPolicy` (1689) | 4 | 4 |
| `recoverRefusedNavigation` (1794) | 1 | 2, the second the returned `gotoUnderPolicy` |
| `handleClick` (1836) | 2 | 2 |
| `handleType`, `handleFill`, `handleSelect`, `handleScroll` | 1 each | 1 each |
| `handleScreenshot` (1906) | 3 | 3 |
| `handleEvaluate` (1981) | 1 | 1 |
| `handleWait` (2064), `handleGetContent` (2077) | 2, 2 | 2, 2 |
| `handleDownload` (2094) | 4 | 5, the fifth the returned `fallbackDownload`; `validatePath` in its block |
| `downloadViaBrowser` (2131) | 11 | 11 |
| `fallbackDownload` (2184) | 8 | 8 (the body's reads are inside `pipeline`) |
| `getOrCreateSession` (2265) | 6 | 7: `create_session` 4 and `get_or_create_session` 3, one of them the call |
| `onForbiddenRedirect`, `onForbiddenNavigation` | 1, 1 | 1, 1 |
| `checkResolvedTarget` (2366) | 1 | 1 |
| `withSessionLock` (2386) | 2 | 2 |
| `isDirectory` (2405), the cleanup timer (2414) | 1, 1 | 1, 1 |
| `closeSession` (2425), `closeSessionUnsafe` (2429), `dispose` (2445) | 1, 2, 1 | 1, 2, 1 |

## Where the port differs, and why it cannot do otherwise

- The driver is 1.65.2, which `playwright-rs` 0.22.0 pins; the original runs `playwright` 1.60.0. A
  thrown error of `evaluate` names other lines of the driver's own script. That driver announces a
  popup after its first navigation, the older one before: `state` keeps those navigations until the
  popup is known, so that the recheck sees them.
- The driver is a process. When it goes, every call in progress fails as on a closed browser and the
  next launch starts another; the original runs it in its own process.
- A spooled download is removed by `Drop`, not by two awaited calls. A file is read or written at the
  call and the answer comes one turn of the loop later (`host::io`); the original's answers take as
  long as the disk does, so the order against another call's steps in that time is not fixed there
  either. `validatePath` and `openFileInsideRoot` take one such turn as a whole.
- A path is UTF-8: a lone surrogate in `downloadPath` becomes U+FFFD in the result's text too.

## Proof

- `rust/fixtures/sb-browser/W6-BRW/scenarios.json`: 117 scenarios recorded from the original at the
  tool's surface (`record.ts`, a fake browser, network and resolver; Node 26.15.0), replayed by
  `tests/replay.rs` with every call on the collaborators in order, the results, the log lines and
  the files left.
- `heldout.json`: 117 more from another seed, drawn after the port was written; four more seeds
  were replayed once and not kept.
- `timed.json`: 132 scenarios (`timed.ts`, on the clock of `clock.ts`) of overlapping calls, held calls
  and time-outs, idle sessions, the kept document's age, the rate limit, the environment, odd input
  and drawn mixtures. Those named `microtasks` also hold the microtasks between two calls on the
  collaborators. Those marked `loose`, where files are read while other calls run, hold the results
  and the files left, not the order of calls. Other seeds were replayed once and not kept: six of 80
  drawn scenarios, then four of 150, half of those `loose`.
- `pure.json`: 920 drawn inputs to the functions that need no browser (`pure.ts`, `pure_tests.rs`);
  276,000 more from three other seeds were equal.
- `src/playwright/tests.rs`: the client against a scripted driver.
- `live.json`: 159 steps against a local page server and a real Chromium (`live.ts`, recorded
  with the original; `tests/live.rs`): popups, frames, workers, sockets, dialogs, redirects,
  downloads, pages that close, calls of several sessions at once. A second test there starts the
  real driver, kills it, launches again, and finds neither a driver nor a browser of its own left. `live.ts` runs without `record.mjs`, whose fence refuses the
  local server and the browser.
- `ported-tests.txt`: the cases of the two test files.

## What could not run here

- `playwright-rs` builds its driver by downloading it; in a cloud session that download fails on
  the proxy's certificate and the build only warns. The live test was run with
  `PLAYWRIGHT_DRIVER_PATH` naming the 1.65.2 driver unpacked from `npm pack playwright-core@1.65.2`
  beside Node 26.15.0.
- The driver's own browser build was not downloaded: the live test uses the preinstalled headless
  shell (Chrome 159) through `SB_BROWSER_EXECUTABLE`, for both sides.
- macOS was not run.

## Commands and results (Linux, Node 26.15.0, after merging `feat/rust-port`)

| command | result |
| --- | --- |
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo clippy -p sb-browser --all-targets --features test-hooks -- -D warnings` | clean |
| `cargo test --workspace` | 6589 passed, 0 failed, 11 ignored |
| `cargo test -p sb-browser --features test-hooks --test live -- --ignored` | 2 passed |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |
| `node scripts/ci/check-fix-guarded.mjs --base origin/feat/rust-port --head HEAD` | fails: five `fix(rust)` commits of this unit; their tests are Rust, which it does not count, and it takes the `.ts` recorders for source |
| `npx vitest run src/tests/fix-guarded.test.ts` | 3 of 20 fail, here and in a clean worktree of `origin/feat/rust-port` |

Of the ignored tests of this unit, five are the cases the original skips without `EXTERNAL_TESTS`
and two are the live tests above.

- End: Fri Dec 25 18:41:53 UTC 2026
