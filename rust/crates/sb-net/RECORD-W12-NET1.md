- Start: Sat Jan  2 11:43:36 UTC 2027

# sb-net W12-NET1: HTTP, TLS and the chat channels

Toolchain: `rust/rust-toolchain.toml`; recordings with Node 26.15.0 after `npm ci`, on Linux.
Fixtures and their recorders are under `rust/fixtures/sb-net/W12-NET1/`; each recorder says at
its head how it is run.

## Items

| Id | End | Proof |
| --- | --- | --- |
| F59.6, W2-NET.6 | repaired | `src/net/tls.rs`; `tests/w12_net1_tls.rs` against `tls.json`; a certificate's name and the chains that end in `NODE_EXTRA_CA_CERTS`: `tests/w12_net1_trust.rs` against `trust.json`; Slack's clients: `sb-channels/tests/w12_net1_slack_tls.rs`, Discord's `discord/twilight/handshake_test.rs` |
| F89.3, W2-NET.2 | repaired | `src/net/tls.rs` (`NODE_TLS_REJECT_UNAUTHORIZED` read at each connection, one warning), used by fetch, the pinned client, Slack, Telegram and Discord; `tests/w12_net1_tls_unchecked.rs`, and the one warning `tests/w12_net1_warning.rs` |
| W2-NET.1 | decided difference: HTTP/1.1 only | `tests/w12_net1_tls.rs`, cases `h2 or http/1.1` (reached) and `h2 only` (refused) |
| F148.3 | repaired | `sb-channels` `slack/bolt/dial.rs`; `tests/w12_net1_slack_refused.rs` (Linux) against `refused.json` |
| F513.2, W10-CMP3.8 | repaired | `sb-channels` `slack/bolt/console.rs`; `tests/w12_net1_bolt_lines.rs` against `bolt-lines.json`, `tests/w12_net1_bolt_lines_more.rs` against `bolt-lines-more.json`; the list layout in `console.rs` against `warning.json` |
| F513.3, W10-CMP3.9 | repaired | `slack/bolt/web.rs` `answer`; `tests/w12_net1_slack_compress.rs` against `compress.json` |
| F515.1 | repaired | `slack/bolt/web.rs` `post_following`; `tests/w12_net1_slack_response_url.rs` against `response-url.json` |
| F120.2, W3-CH1.2 | test repaired | `sb-channels/tests/telegram_bot_test.rs` asks `sb_goals`' `detect_command` |
| W3-CH2.8 | test added | `sb-channels/tests/discord_bot_attachments_test.rs` asks `detect_campaign_intent` |
| F89.5 | test added | `sb-providers/tests/w12_net1_ticks.rs` against `provider-ticks.json`; `default_call_sites_hardcode_only_listed_ids` reads `rust/crates/*/src` |
| F89.7 | repaired (test) | `sb-providers/tests/w3_prv2_wire.rs` plays its cases in eight processes side by side |
| F107.2 | test added | `sb-providers/tests/w12_net1_profile_persist.rs` against `profile-persist.json` |
| F141.2 | test added | `sb-providers/tests/w12_net1_feed_timeout.rs` |
| W7-SPCH.5 | test added (order only) | `sb-speech/tests/w12_net1_speech.rs` against `speech.json` |
| W7-SPCH.6 | test added (tool); item wrong for a message | the same file; a message's audio that has only a `url` is fetched, never read: `src/core/incoming-audio-transcription.ts:137` |

Outside the named crates: `sb-app/tests/w10_env1_reads.rs` looks for the read of
`NODE_EXTRA_CA_CERTS` where it now is, and `sb-devtools`' environment audit lists the two Node
variables the port reads itself.

## Differences

- No `h2` is offered (the original's `fetch` offers `h2` and `http/1.1`; its pinned transport
  `http/1.1` only, as here). A server that speaks nothing but HTTP/2 is not reached: the error is
  `ERR_SSL_TLSV1_ALERT_NO_APPLICATION_PROTOCOL`. Every provider in use answers HTTP/1.1.
- TLS: the OpenSSL thread id and source positions inside a recorded message are printed as
  constants. A handshake fault none of the recorded cases shows is coded
  `ERR_SSL_PROTOCOL_ERROR` with the library's text. The pinned client's errors carry no `cause`.
- Certificates both sides refuse, but for which Node has a name of its own: an intermediate that is
  no authority (`INVALID_PURPOSE`), too long a path (`PATH_LENGTH_EXCEEDED`), an unknown critical
  extension, a name constraint, a key too weak (`UNSPECIFIED`). Here they are called by what the
  chain looks like, mostly `SELF_SIGNED_CERT_IN_CHAIN`. Alternative names other than DNS, address,
  URI and mail are all printed `othername:<unsupported>`. Why: these names are OpenSSL's own path
  validation, which `webpki` has none of. A user sees the connection refused, as with Node, under
  another reason.
- From the source, not recorded: a certificate of X.509 version 1 is refused (`webpki` reads version 3 only); OpenSSL takes one
  that a trusted authority signed. A user of such a private server sees a certificate error and
  has to renew the certificate or set `NODE_TLS_REJECT_UNAUTHORIZED=0`.
- Slack's and Discord's clients do not look at the first bytes of an answer that is not TLS: it is
  always called `wrong version number`. Why: their HTTP and WebSocket libraries own the socket
  under TLS. Seen only where something that speaks neither TLS nor HTTP answers at their address.
- From the source, not recorded: a WebSocket frame with only the first reserved bit set is worded as one with the other two is
  (the WebSocket library does not say which was set). Slack sends no such frame.
- Slack's and Telegram's clients give the warning of `NODE_TLS_REJECT_UNAUTHORIZED=0` when they
  are built, just before their first request; Node gives it at the first connection. Why: `reqwest`
  opens the connection itself. A channel calls its service as it starts, so a user sees no other
  thing.
- A Slack address that never answers: Node goes on to the next address after 250 ms; the Web
  API's first attempt waits the system's connect timeout. The error words are the same, later.
  Why: `reqwest` dials a name's addresses itself. A user sees the failure reported later.
- Turns: a Claude call takes fewer here (chat stream 6 for the original's 73, chat 7 for 27: the
  Anthropic library's own steps), so two calls made together over answers that are already there
  can settle in the other order. OpenAI clients and Ollama agree. Why: matching it would take
  awaits the port's code does not have. No user-visible text or stored value follows from it.
- Turns from a real answer's end to the speech tool's end are not compared: the two bodies end at
  different observable points (3 in the original, 6 here). The order of two calls agrees.
- A message's audio is fetched from its `url` and never read from disk, in the original too, so a
  file that cannot be read shows only through the tool.

## What the tests need

- `w12_net1_slack_refused.rs` is Linux only: the errors are the system's own. Its `slow.invalid`
  case holds port 1 of 127.0.0.3, which takes root; without it the case says that it is skipped.
- The unreadable-file case skips itself for a user who reads a file of mode 0000. As root, build
  with `cargo test -p sb-speech --test w12_net1_speech --no-run` and run the program it names
  with `setpriv --reuid=65534 --regid=65534 --clear-groups env TMPDIR=/tmp <program> --nocapture`
  (done for this unit: passes, and fails when the error's text is changed).

## Checks

Base `feat/rust-next` at `ba438516`, merged. Linux, Node 26.15.0.

- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: pass.
- `python3 ci/shard.py 0 4`: 3532 tests pass at first; three programs of `sb-app` failed twice.
  `w10_env1_reads` was this unit's (the start-up read of the roots had moved) and passes since.
  `w10_back1` and `w10_cmp2_shadow` fail on this machine and fail at `ba438516` without this
  unit too, also with a bare environment; the differences they list at `ba438516` and on this
  branch under another host name are the same, ids apart. The first one in `w10_cmp2_shadow` is
  the owner column of `budget_owners`: `'<host>'` on the original's side, `<owner-host>` on the
  port's, that is, two masks of the test. Cause of the rest not found; not repaired here.
- `ci/shard.py 1 4`: 4622 pass; `file_size_ratchet_test` was this unit's and passes since;
  `fix_guarded_rewrite_test` (3) fails, as it does with a git older than 2.44 (here 2.43).
- `ci/shard.py 2 4`: 4545 pass; `sb-devtools` `original_cases_test` was this unit's and passes since.
- `ci/shard.py 3 4`: 5405 pass, none fails.
- The shards ran in turn while the repairs they asked for went in: 0 at `dda4d38b`, 1 at
  `711fa968`, 2 at `168a79d0`, 3 at `0be65dc9`. `sb-net` and `sb-devtools`, whose sources changed
  after their shard started, were run again whole at `8faa03c9`: 326 pass, none fails.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 4 pass.
- The recordings of this unit played again under load: the same, but for the recorder's process id
  in `bolt-lines*.json`, which is masked since.
- End: Sat Jan  2 17:49:57 UTC 2027
