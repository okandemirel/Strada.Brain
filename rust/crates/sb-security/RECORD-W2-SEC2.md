- Start: Fri Dec 25 05:28:34 UTC 2026

# W2-SEC2: network policy and web identity

## Files and line counts

| Original | lines |
| --- | ---: |
| src/security/browser-security.ts | 944 |
| src/security/host-validation.ts | 127 |
| src/security/origin-validation.ts | 150 |
| src/channels/web/instance-access.ts | 668 |
| src/channels/web/instance-authorization.ts | 301 |
| src/channels/web/web-identity-store.ts | 372 |
| total | 2562 |

| Port, rust/crates/sb-security/src | lines |
| --- | ---: |
| security/browser_security/mod.rs | 16 |
| security/browser_security/ip_class.rs | 265 |
| security/browser_security/url_policy.rs | 172 |
| security/browser_security/browser_limits.rs | 161 |
| security/browser_security/target_policy.rs | 165 |
| security/browser_security/pinned_transport.rs | 441 |
| security/browser_security/system_lookup.rs | 234 |
| security/host_validation.rs | 138 |
| security/origin_validation.rs | 82 |
| channels/web/mod.rs | 6 |
| channels/web/instance_access.rs | 7 |
| channels/web/authz/mod.rs | 8 |
| channels/web/authz/model.rs | 354 |
| channels/web/authz/routes.rs | 94 |
| channels/web/authz/commands.rs | 115 |
| channels/web/instance_authorization.rs | 412 |
| channels/web/web_identity_store.rs | 545 |

| New in sb-js, rust/crates/sb-js/src | lines |
| --- | ---: |
| whatwg_url.rs | 772 |
| whatwg_url/domain.rs | 413 |
| whatwg_url/tables.rs | 329 |

`InstanceFacts` and `InstanceRole` come from sb-contracts and are re-exported.

## Left out

Nothing.

## Behind a trait

- HTTP transport: the original calls undici with an `Agent` whose `connect.lookup` is pinned.
  This unit has no HTTP client. `PinnedTransport` is given the pinned lookup and makes the
  requests; the socket-level implementation belongs to whoever wires in a client.
- The DNS lookup of `defaultTargetResolver` is `getaddrinfo` on its own thread
  (`system_lookup.rs`, the one place with `unsafe`). What Node does around it is there too:
  an address is answered with itself, an empty name is `ERR_INVALID_ARG_VALUE`, a name over
  255 bytes is `EINVAL`, and codes and IPv6 addresses are written as libuv writes them.
- `randomUUID` and `randomBytes` of the identity store are an `IdentitySource`.

## Changes to lower crates (additive)

- sb-js: new `whatwg_url` (`new URL(input, base)`). It is the URL standard's parser written
  out, with Node's own steps and tables for international hosts (`whatwg_url/domain.rs`,
  `whatwg_url/tables.rs`, over the `icu` crates): the `url` crate differs from Node on file URLs
  with extra slashes, spaces in opaque paths, backslashes against a non-special base and
  several international host names. `uri.rs` is as on the base.
- sb-sqlite: `query::Param` and `query::run_bound` (binding a blob).
- sb-log: `node_fs::make_dirs_with_mode` now always ends.
- Workspace manifest: `icu_properties` (already in the lock file) is now a direct dependency,
  of sb-js.

sb-security depends on sb-js, sb-rt, sb-log, sb-values, sb-contracts, sb-config and sb-sqlite,
and outside the workspace on `getrandom`, `sha2`, `libc` and `tokio` (the `sync` feature, for
the channel the lookup thread answers on; sb-sqlite hands work to a thread of its own likewise).

## make_dirs_with_mode

`mkdirSync(path, { recursive: true })` of Node 26.15.0 on Linux, as root:

| path | answer |
| --- | --- |
| `/proc/nope`, `/proc/nope/x`, `/proc/self/nope/x` | ENOENT |
| `/sys/nope`, `/sys/nope/x` | EPERM |
| a file | EEXIST |
| under a file | ENOTDIR |
| a dangling link, or under one | ENOENT |
| a link to itself, or under one | ELOOP |
| `/`, `.`, `..`, an existing directory or a link to one | success |
| empty string | ENOENT |

The Rust loop asked for the parent of a directory again each time it said `ENOENT`. Each path
now asks once, and a second `ENOENT` is returned. Tests: `sb-log/tests/make_dirs.rs`; the
`/proc` cases are Linux only.

## Await points

| function | original | port |
| --- | --- | --- |
| defaultTargetResolver | `dnsLookup` | `start(lookup_all)` |
| assertPublicTarget | `resolver(hostname)` | `resolver(&hostname)` |
| discardBody | `body?.cancel()` (of nothing: one turn) | `body.cancel()`, else `yield_now` |
| closeAgent | `Promise.race`; `agent.destroy()` on timeout; `destroy().catch()` after a failure | `race`; `destroy()`; `start(destroy)` |
| dispose | `Promise.all` of `closeAgent().catch()` | `all` of the same |
| fetchWithPolicy | `assertPublicTarget`, `hopHeaders?.()`, `undiciFetch`, `onSetCookie()`, `discardBody`; `dispose()` in the catch | the same six, in that order; `yield_now` where there is no `hopHeaders` |

The replay records 200 turns of a ticking task beside `fetchWithPolicy`, so a turn added or
lost shows as a trace difference.

A `hopHeaders` or `onSetCookie` that throws at the call, rather than rejecting, is a rejected
`Task` here: the signature has no other way to throw.

The catch in `instanceIdentityState` for a configuration that cannot be read has no
counterpart: `get_cached_config` of sb-config cannot fail. The file store that stands in when
none is injected runs on its own database thread, started when first needed.

## Recorded and replayed

Recorder: `rust/fixtures/sb-security/W2-SEC2/record.ts`, Node 26.15.0. Fixtures there:
`cases.json` (11802 cases) and `heldout.json` (another seed, 11807 cases, made after the
port). Test: `tests/w2_sec2_replay.rs`; `SB_SECURITY_W2_SEC2_FIXTURE` replays another file.

Differential fuzz beyond the fixtures: seeds 1-9 at the fixture's size and seeds 11-13 at 20
times it (about 700 000 cases) replay equal.

Host names: `fixtures/sb-js/record-host.ts` records a digest of every block of 512 code points
in eight places of a name, 3000 drawn names and the length limit (`host.json`, 3531 cases);
`sb-js/tests/host.rs` replays it.

Platform: the replay and `make_dirs.rs` are unix only (links). Where the answer is the
system's own it is kept apart: the `/proc` test of `make_dirs.rs` (Linux only) and the tests
in `system_lookup.rs`. `EAI_ADDRFAMILY` is written by hand off Linux. Nothing was run on
macOS.

- End: Fri Dec 25 07:32:19 UTC 2026
