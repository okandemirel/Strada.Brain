- Start: Fri Dec 25 07:51:25 UTC 2026

# sb-net port record (unit W2-NET)

## Files and line counts

| Original | lines | Port, rust/crates/sb-net/src |
| --- | ---: | --- |
| src/common/env-proxy.ts | 380 | common/env_proxy.rs |
| src/common/fetch-with-retry.ts | 820 | common/fetch_with_retry/{mod,limiter,retry_policy,quota,body_guard,util}.rs |
| src/utils/media-processor.ts | 372 | utils/media_processor.rs |

`BackoffInfo` and `RateLimitDiagnostics` are sb-contracts'. `lib.rs` is module lines only.

`net/` holds what the original takes from Node and undici and no crate below provides: fetch
(HTTP/1.1, TLS, redirects, decoding, pooling), CONNECT and SOCKS5 tunnels, headers, bodies,
thrown values, and `net/pinned.rs`, the `PinnedTransport` of sb-security over sockets.

5876 lines of source (5070 without blank and comment lines). Tests and stubs: about 4600 lines;
recorders: 1422 lines. Fixtures: rust/fixtures/sb-net. Recorded with Node 26.15.0. `src/` and
`scripts/` are unchanged. The crate is not wired into a binary.

## Changed outside the crate (additive)

- rust/Cargo.toml: `sb-security` as a workspace dependency.
- sb-security/src/security/browser_security: `ip_family` and `lookup_all` made public.

New third-party crates: rustls (aws-lc-rs), tokio-rustls, rustls-pki-types, webpki-roots,
flate2, brotli-decompressor, zstd, base64, getrandom; rcgen for tests.

## Left out or folded

- [C5] `useRetryAfter`, `drainBody`, `sanitizeErrors` behave as always true. Proof:
  `grep -rnE "useRetryAfter|drainBody|sanitizeErrors" src` finds them in fetch-with-retry.ts only,
  where nothing but `DEFAULTS` (all true) gives them a value.

## Await points

An `await` of a task is one tick, in the port as in the original. Order as in the original.

| Function | original | port |
| --- | --- | --- |
| ConcurrencySemaphore.acquire | 1 when queued (`new Promise`), 0 otherwise | same (`admitted`) |
| paceProviderStart | 1 (`setTimeout`) when the start is in the future, else 0 | same |
| fetchWithRetry | 3: acquire, paceProviderStart, runFetchLoop | 3 |
| retryHttpAttempts | 0 (returns the promise) | 0 |
| runFetchLoop | send; network sleep; `response.text()`; rate-limit diagnostics; `body.cancel()`; status sleep | the same 6, same places |
| extractRateLimitDiagnostics | 1: `response.text()` | 1 |
| sleep | a promise, no await | a task, no await |
| attachReleaseOnBodyClose `pull` | 1: `reader.read()` | 1 |
| openTunnel / createConnection | callbacks, no await | `connect` and `open_tunnel` await the lookup, the socket, TLS and the CONNECT reply: the callbacks' places |
| downloadMedia | fetchWithPolicy; `arrayBuffer()` or each `reader.read()`; discardBody; `dispose?.()` | the same; a body without a stream and an absent `dispose` each take one tick (`yield_now`) |

## Proof

- `tests/w2_net_replay.rs`: cases.json and heldout.json (2966 each; the held-out file is seed
  424242, made after the port): reset durations, describeThrown, retry and limiter timelines on a
  virtual clock, proxy settings, installation and report, media validation, the URL check and
  downloads over a stubbed resolver and transport (the differential fuzz of the address policy).
- `tests/w2_net_wire.rs`: wire.json and wire-heldout.json (370 each): request bytes, responses,
  redirects, decoding, TLS, proxies and the pinned client against local servers. wire-edges.json
  (1337; `SB_EDGES=1`, cases of wire-edges.ts) holds what no well-behaved peer sends: malformed
  heads, chunks and compressed bodies to both undicis' parsers (Node's own is 8, the pinned
  client's npm undici 6: `Dialect`), odd statuses, stated lengths that do not fit the body, reuse of a
  connection, proxy and SOCKS replies. `SB_BENT` sets how many of them are drawn (80).
- `tests/w2_net_pacing.rs`: pacing.json, 12 spellings of PROVIDER_MIN_REQUEST_INTERVAL_MS.
- `tests/w2_net_pinned.rs`: the pinned connection goes to the checked address with no second
  lookup; TLS checks the host name; an unknown root and another host are refused.
- The six test files of the original, by name in rust/fixtures/sb-net/ported-tests.txt
  (106 cases, two left with their reasons).

Other seeds (`SB_SEED` with either recorder) replay through `SB_NET_W2_NET_FIXTURE` and
`SB_NET_W2_NET_WIRE`.

## Differences and what is not ported

- TLS offers no `h2`.
- `NODE_TLS_REJECT_UNAUTHORIZED=0`: honoured since W12-NET1 (RECORD-W12-NET1.md).
- `data:` and `blob:` URLs are not fetched.
- A body nobody holds gives its permit back when it is dropped, not when a collector finds it.
- Node's route (`setGlobalProxyFromEnv`) is the only installer; the npm undici route of older Node
  (`new EnvHttpProxyAgent`, which refuses `socks5://`) is not ported. `ProxyInstaller` is the
  seam, and whether fetch now reads the route is the installer's answer.
- TLS error texts and codes follow Node since W12-NET1 (RECORD-W12-NET1.md).
- A broken compressed body fails with the text of Node's zlib, brotli or zstd, but a fault inside a
  deflate stream always says `invalid block type`, whichever fault it is.
- When a proxy hangs up right after its 200, the agent says `Client network socket disconnected
  before secure TLS connection was established`; Node says that or `socket hang up`, by when it
  sees the end.
- `syscall` and `hostname` of a thrown error are UTF-8: a lone surrogate in them becomes U+FFFD.
- `AppError` has no cause, so an error of the pinned transport keeps name, message and a code
  that is a string (undici's DOMException codes are numbers) only.
- Retry events of independent calls are compared by time, then call: how two calls interleave
  inside one millisecond counts the ticks of Node's streams. Logs are compared in full order.
- Response headers iterate as they arrived, not sorted and combined. Nothing ported iterates them.
- After a pinned request whose body does not fit its stated `content-length`, undici 6 opens one more
  connection and sends nothing on it. The port does not.

## On macOS

`ipv6_loopback_is_dialled_as_pinned` (w2_net_pinned.rs) and
`keeps_ipv6_loopback_direct_where_the_cli_posts_its_operator_token` (env_proxy_test.rs) use `::1`;
where there is none the first returns early and the second checks only that the proxy is not
asked. The Linux run that made this record had none.
- macOS, recorded there with the original (`wire*.macos.json`): a refused connection has errno -61, and a
  connection to port 0 fails with EADDRNOTAVAIL (-49). For port 0 the original also ends the message with
  ` - Local (0.0.0.0:<a port that changes>)`; the port does not write that, and the three cases leave it out.
- End: Fri Dec 25 10:49:42 UTC 2026
