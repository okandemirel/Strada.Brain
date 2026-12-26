- Start: Sat Dec 26 01:12:53 UTC 2026

# W3-CH3: the Slack channel

Specification: `src/channels/slack/`. Port: `sb_channels::channels::slack`. Recorded with
Node 26.15.0 after `npm ci`. Slack has only ever been a fake here: a real workspace waits.

## Files and line counts

| Original | lines | Port, `src/channels/slack/` | lines |
| --- | ---: | --- | ---: |
| app.ts | 1197 | app/{mod,chat_id,config,auth,lifecycle,outbound,confirmations,streaming,feedback,inbound}.rs | 1990 |
| blocks.ts | 531 | blocks.rs | 273 |
| commands.ts | 542 | commands.rs | 532 |
| formatters.ts | 376 | formatters.rs | 119 |
| rate-limiter.ts | 443 | rate_limiter.rs | 266 |
| index.ts | 57 | none (A3) | 0 |
| (libraries: @slack/bolt 4.6.0, web-api 7.14.1, socket-mode 2.0.5) | | bolt/{mod,app,web,socket,http,encode,tls,value}.rs | 2408 |

`mod.rs` holds the module lines and `returned`, the tick rule of `return promise` from an
`async` function.

## Left out, with the proof

Each was searched for with `grep -rnw` over `src/` and `scripts/`, tests aside.

- **A1** (`formatters.ts` 17, 20-30, 125-376): the names occur only in the file, the barrel, and
  as separate functions of the same names in `discord/formatters.ts`. `app.ts`, `blocks.ts` and
  `commands.ts` import only what is ported.
- **A2** (the unused builders of `blocks.ts`): only the file and the barrel name them.
  `truncateBlocks`' part in `createModalView` is kept.
- **A3** (`index.ts`): nothing imports `channels/slack` or `slack/index`; the importers name
  `slack/app.js`.
- **A4** (`parseCommand`): the only other hit is a private method of `readiness-checker.ts`.
- **A5** (`sendBlockMessage`, `sendEphemeral`, `sendThreadReply`, `processMessageQueue` and the
  three queue cases): `app.ts` itself defines them and nothing calls them; `discord/bot.ts` has a
  private `processMessageQueue` of its own. The `file` case is ported.
- **A6** (in `rate-limiter.ts`): only the file and the barrel name them; `app.ts` calls `acquire`
  and `shouldUpdate` alone.
- **B1**: one body, `formatters::escape_slack_text`, used by the blocks and the commands.
- **Not on the list:** the `catch` around `feedbackPort.react` in `reportReaction`. The port
  contract's `react` returns `bool` and cannot throw, so it cannot be reached.

## Await points

Lines of the original; "same" is the same calls in the same order. A Rust `.await` of a plain
`async fn` or block runs inline and costs no turn, so a helper shared by two places is not a
point of its own.

| Original function | awaits | Port |
| --- | --- | --- |
| `processQueuedItem` callback (210) | processQueuedMessage | `make_queue`: same |
| `connect` | routed messageHandler (286), app.start (294 or 296), refreshBotUserId | `connect_steps`: same three |
| `disconnect` | receiver.stop | `close`: same |
| `processQueuedMessage` | text: acquire, post; markdown: acquire, post; file: acquire, uploadV2 | `process_queued`, `post_queued` (both text paths): same |
| `callWithRateLimitRetry` | fn(), sleep | `with_rate_limit_retry`: same |
| `sendText`, `sendMarkdown`, `uploadFile` | enqueueMessage | `send_plain`, `send_formatted`, `upload_file`: same |
| `requestConfirmation` | callWithRateLimitRetry, acquire inside it | `ask`: same; the two `returned` are `return` of a promise from an async function |
| `openModal` | acquire, views.open | `open_modal`: same |
| `sendTypingIndicator` | none | `returned` of a settled task |
| `startStreamingMessage` | retry, acquire | `stream_placeholder`: same |
| `updateStreamingMessage` | streaming acquire, retry | `stream_preview`: same |
| `finalizeStreamingMessage` | retry; retry, acquire | `stream_finish`: same |
| `refreshBotUserId`, health check | auth.test | same |
| message listener | handleIncomingMessage | `register_event_handlers`: same |
| action listener | ack, postEphemeral (either of two), chat.update | `register_confirmation_handler`, `answer_click`: same |
| `handleIncomingMessage` | say, say, downloadMedia, Promise.all, say, messageHandler, say | `receive`, `download`: same seven (`try_all`) |
| each command listener | handleCommand | `register_slash_commands`: same |
| `handleCommand` | ack, ack, handler, respond | `handle_command`: same |
| help, ask, analyze, generate, autonomous, model | as written | `help`, `ask`, `analyze`, `generate`, `routed` (the last two): same; `generate`'s first ack is written twice, one per way in |
| `openGenerateModal` | views.open | `open_generate_modal`: same |
| `SlackRateLimiter.acquire` | a `new Promise` it returns | `acquire`: `returned` |
| `StreamingRateLimiter.acquire` | a sleep | `acquire`: same |

## Seams and test hooks

- `bolt::{BoltApp, WebApi}` stand where the original's tests mock `@slack/bolt`; `SlackDeps`
  passes in the app factory, the downloader, the ids, `Math.random` and the environment.
- `SlackChannel::message_queue` is under `test-hooks`.

## Differences

- The console lines the Slack libraries print themselves are not printed.
- The `User-Agent` of the Web API names no Node version or operating system.
- A refused connection is named by its addresses as Node names them (F1-DIFF) where every address
  refuses; where they fail in different ways, each is still called refused. Through a
  proxy, where the request's host is named. Socket Mode's own socket still names the host, in a text
  that only the library's console line would show.
- A request leaves in the turn it is made in; the original's leaves some ticks later. The order
  of the requests is the same.
- A command's listener is given no `client`: no command here uses one.
- The contracts' ids are text, so a channel, thread or message id that Slack sent as another kind
  of value reaches the handler as `String(id)`.
- `StreamingMessage.accumulatedText` is written and never read; the port does not keep it.
- Jitter and ids come from the passed-in functions; in the product they are the system's.

## Lower crates and dependencies

- `sb-net`, additive: `EnvProxyAgent::proxy_href`.
- `sb-js`: `uri::form_decode` is public; `querystring.parse` decodes the same way.
- `sb-channels` adds futures-util, http-body-util, hyper, hyper-util, sha2, tokio-rustls,
  tokio-tungstenite and the tokio features io-util, net, sync.

## Proof

| What | Where | Count |
| --- | --- | ---: |
| Recorded at the Bolt boundary | `scenarios.json` (`record.ts`), `tests/replay_w3_ch3.rs` | 203 |
| Held out, generated after the port | `heldout.json` (`heldout.ts`, SB_SEED=550217) | 520 |
| On the wire, the original with the real Bolt | `frames.json` (`frames.ts`), `tests/frames_w3_ch3.rs` | 23 steps |
| Under the channel: the Web API client on planned answers, Bolt's routing of payloads of every shape | `bolt.json` (`bolt.ts`, `bolt-cases.ts`), `tests/bolt_w3_ch3.rs` | 555 |
| The HTTP receiver, the Socket Mode client and the Web API's connection by themselves | `edges.json` (`edges.ts`, `edges-cases.ts`), `tests/edges_w3_ch3.rs` | 67 |
| The original's tests by name | `ported-tests.txt`, `tests/ported_w3_ch3.rs` | 111, 63 left out |

Fixtures are under `rust/fixtures/sb-channels/W3-CH3/`. `frames.ts` and
`edges.ts` are not run by `record.mjs`, whose sandbox refuses to listen: they let connections to
loopback through and no others, and use the real clock. In the two connect steps of `frames.ts` the requests are compared as a set,
since two are in flight at once.

`edges-system.json` (`SB_SYSTEM=1` with `edges.ts`, a test of its own in `edges_w3_ch3.rs`)
holds the two reset connections, whose expected words are the system's own; recorded on Linux.
The other 65 of the 67 cases are in `edges.json`.

In the frames: 429 with Retry-After, the three requests of an upload, socket hello,
acknowledgements, a server's disconnect and the reconnection, the HTTP receiver's signature and
age checks, `url_verification`, `ssl_check` and the 404 after three seconds without an ack.

## Gates

On Linux, on the branch with `origin/feat/rust-port` merged up to b9948a18 (merge 23fb05ac):
`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
`cargo test --workspace` pass (833 results ok, none failed), and so does
`src/tests/provider-key-literals.test.ts`. The test run had incremental caches and debug info
off, for disk space. Commits that reached the base during that run (`sb-app`, `sb-memory`) are
not merged; they merge without conflicts.

- End: Sat Dec 26 04:46:24 UTC 2026
