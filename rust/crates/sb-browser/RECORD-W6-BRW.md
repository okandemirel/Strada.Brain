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

`src/playwright/` is the adapter over `playwright-rs` 0.22.0. It sends the protocol messages the
JS client sends, and names errors as that client does.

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
| `readForDelivery` (935) | 9 | `read_for_delivery` 8: the `cleanup` of the failure path is the spool's `Drop` |
| `cleanup` (952) | 2 (`close`, `rm`) | none: `Drop`, synchronous |
| `fulfillCredentialedSubresource` (1104) | 8 | 8: six in its block, the spool's end a ready value, `finish` |
| its `hopHeaders`, `onSetCookie` | 1, 1 | 1, 1 |
| `fulfillDocumentUnderPolicy` (1226) | 8 | 8 |
| its `hopHeaders`, `onSetCookie`, `buildDocument` | 1, 1, 1 | 1, 1, 1 |
| `installNetworkPolicy` (1344) | 2 | 2 |
| its route handler (1352) | 14 | `handle_route` 10 and the kept document's block 2: four aborts are one |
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

- The driver is 1.65.2, which `playwright-rs` 0.22.0 pins; the original runs `playwright` 1.60.0.
  Seen in the live differential: the call log quotes a selector `locator("#x")` for `locator('#x')`,
  and a thrown error of `evaluate` names other lines of the driver's own script.
- A lone surrogate in a value from the page arrives as U+FFFD: the library's JSON reader. A lone
  surrogate in a script goes out as U+FFFD.
- A spooled download is removed by `Drop`, not by two awaited calls.
- `playwright-rs` types the viewport as two `u32`.
- The driver's two pumps run through `sb_rt::start`; the library itself spawns on tokio inside.

## Proof

- `rust/fixtures/sb-browser/W6-BRW/scenarios.json`: 117 scenarios recorded from the original at the
  tool's surface (`record.ts`, a fake browser, network and resolver; Node 26.15.0), replayed by
  `tests/replay.rs` with every call on the collaborators in order, the results, the log lines and
  the files left.
- `heldout.json`: 117 more from another seed, drawn after the port was written; four more seeds
  were replayed once and not kept.
- `live.json`: 74 tool inputs against a local page server and a real Chromium (`live.ts`, recorded
  with the original; `tests/live.rs`). `live.ts` runs without `record.mjs`, whose fence refuses the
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
