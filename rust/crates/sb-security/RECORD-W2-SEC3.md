- Start: Sat Dec 26 14:13:25 UTC 2026

# W2-SEC3: hardened auth and communication security

Base: `feat/rust-next` at `c8db7d7b`. Recorded with Node 26.15.0 (OpenSSL 3.5.10).

## Files

| Original | lines |
| --- | ---: |
| src/security/auth-hardened.ts | 1236 |
| src/security/communication.ts | 814 |
| total | 2050 |

| Port, rust/crates/sb-security/src/security | original |
| --- | --- |
| auth_hardened/brute_force.rs | `BruteForceProtection` |
| auth_hardened/totp.rs | base32, `generateTotpCode` |
| auth_hardened/password.rs | `PasswordHasher` |
| auth_hardened/jwt.rs | `JwtManager` |
| auth_hardened/mfa.rs | `MfaManager` |
| auth_hardened/session.rs | `SessionManager` |
| auth_hardened/rbac.rs | types, the permission matrix, the RBAC functions |
| auth_hardened/auth_service.rs | `HardenedAuthManager`, the singleton |
| auth_hardened/config.rs | `AuthConfig`, the configured defaults (not in the unit's list of parts) |
| communication/tls_config.rs | `TlsSecurityManager`, the cipher lists |
| communication/cert_pinning.rs | pins, `verifyCertificate`, the two pin functions |
| communication/cert_chain.rs | `validateCertificateChain` |
| communication/openssl_calls.rs | the two OpenSSL calls with no safe binding (`unsafe`, only here) |
| communication/ws_session.rs | `SecureWebSocketManager` |
| communication/tokens.rs | token functions |
| entropy.rs, bytes.rs | the clock and random source; `Buffer` encodings, HMAC |

## Left out

Nothing.

## Shapes that differ

- Objects the original hands out live (`User`, `Session`, permission arrays, the role matrix) are
  `Rc<RefCell<..>>`, so writing on one changes what the manager holds, as in the original.
- So are the objects a caller hands in and may write on later: a pin, `allowedOrigins`,
  `cipherSuites`. A caller lets go of its borrow of a `User` or `Session` before it calls the
  manager (`let id = s.borrow().id.clone();` on a line of its own): the manager writes on it.
- `SecureWebSocketManager` takes `&self`, so a validator can call the manager that asks it, as in
  the original. The validator only reads the request.
- `AuthResult.user` is an enum: the whole user, or the four fields of an MFA-pending answer.
- `authManager`, the deprecated proxy, is `get_auth_manager()`. `tlsSecurity` and `wsSecurity`
  are `tls_security()` and `ws_security()`, made at the first use (the original makes them at
  import, which fails there without a logger).
- Clock and randomness are replaceable under `test-hooks` only (`security::entropy::hooks`).
- A `Partial<..>` config field is an `Option`; a field given as an explicit `undefined` cannot be
  written. The one caller (`bootstrap.ts`) can do that only with `jwtSecret`, where it and an
  absent field give the same refusal.
- Text is `&str`: a lone surrogate reads as U+FFFD, as in the original's own UTF-8 encoding.
  A lone surrogate in a user name or email cannot be held.
- An error in a log line has no `stack`: the original's names engine frames and local folders.
- Payloads that only a holder of the JWT secret could sign (an object as `jti`, objects with
  their own `toString`) follow the original as far as `Number()` and `Map` keys go.

## Await points

| async function | original | port |
| --- | --- | --- |
| `PasswordHasher.hash` | none | none: settled `Task` |
| `PasswordHasher.verify` | none | none: settled `Task` (rejects through it) |
| `HardenedAuthManager.registerUser` | 1: `passwordHasher.hash` | 1: the same |
| `HardenedAuthManager.authenticate` | 1: `passwordHasher.verify` | 1: the same |

`communication.ts` has no `async` function.

## Changes outside the unit's own files (additive)

- Workspace manifest: `openssl` 0.10.79 (vendored), `openssl-sys` 0.9.115, `foreign-types` 0.3.
  The lock file holds `openssl-src` 300.5.5 (OpenSSL 3.5.5). These are the newest versions that
  build a 3.5: later `openssl-sys` requires OpenSSL 4. Node 26.15.0 has 3.5.10. Building needs
  `perl` and `make`.
- sb-security: `Cargo.toml` (those three), `security/mod.rs`, new variants in `error.rs`.
- No lower crate changed.

## Proof

- `tests/w2_sec3_shared_test.rs`: later changes of what a caller handed in, a validator that calls
  its manager, and a path with a NUL.
- `rust/fixtures/sb-security/W2-SEC3/record.ts` records `cases.json` (727 cases) and, with
  `SB_SEED=887766` after the port was written, `heldout.json` (727). Both replay equal
  (`tests/w2_sec3_replay.rs`). Each step keeps its result or error and the log lines and random
  draws in order; the clock steps at every read.
- `certs.json`: certificates made with the openssl command for this unit (no keys kept). One
  letter of two of them is a `\u` escape for the key-literal check.
- `ported-tests.txt`: all 94 `it` cases, 88 in `w2_sec3_auth_hardened_test.rs`, 6 in
  `w2_sec3_communication_test.rs`.
- Gates on Linux (Node 26.15.0): `cargo fmt --all --check` and `cargo clippy --workspace
  --all-targets -- -D warnings` pass. `cargo test --workspace --no-fail-fast`, run without debug
  info or incremental files to fit the disk: 498 test binaries, 5960 passed, 11 failed, 8 ignored.
  The 11 were in `sb-launcher` and came from a stand-in `npm` on PATH that refused
  `npm --version`; with one that answers it, `cargo test -p sb-launcher` passes.
  `src/tests/provider-key-literals.test.ts` passes. macOS was not run.
- End: Sat Dec 26 15:53:33 UTC 2026
