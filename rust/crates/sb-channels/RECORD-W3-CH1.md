# Port record W3-CH1: shared channel code, hub, CLI, Telegram

- Start: Fri Dec 25 18:44:20 UTC 2026

## Files (TypeScript -> Rust, lines)

| Original (`src/channels/`) | lines | Rust (`src/channels/`) | lines |
|---|---|---|---|
| chunk-text.ts | 62 | chunk_text.rs | 74 |
| npm-check-command.ts | 47 | npm_check_command.rs | 69 |
| streaming-buffer.ts | 105 | streaming_buffer.rs | 132 |
| message-queue.ts | 274 | message_queue.rs | 404 |
| cli/repl.ts | 364 | cli/repl.rs, cli/stdio.rs | 595, 216 |
| hub/hub-channel.ts | 385 | hub/hub_channel.rs | 783 |
| hub/owner-store.ts | 273 | hub/owner_store.rs | 380 |
| telegram/bot.ts | 893 | telegram/{channel, inbound, outbound, confirmations, media}.rs | 451, 632, 320, 213, 264 |
| (grammY 1.41.0, what the channel uses of it) | | telegram/{client, polling}.rs | 295, 313 |

## Left out

- A11, `hub/owner-store.ts` 69-84, `HubOwnerStore.load`. Proof checked by search: nothing in `src`
  calls `load()` on a `HubOwnerStore` (outside `hub/` only its default path is named); the hub calls `prune`, `loadEntries`, `bind` and `close`.
  The `SELECT` that `open()` prepares for it (outside the span) is still prepared: its failure is
  what a store over a foreign table logs ("store another table stands").

## Ported as they are

- `telegram/bot.ts` 455-462 (owner list): as written.
- `cli/repl.ts`, a question waiting when stdin ends: `readline.prompt()` on the closed interface
  returns, as on Node 22 (CI, and allowed by `engines`). Node 24 and later raise
  `ERR_USE_AFTER_CLOSE` there. The recorder's stand-in never raises, so no fixture shows that.

## Changes outside the unit's files

- `rust/Cargo.toml`: one line added to `[workspace.dependencies]`, `sb-net`.
- New crate `sb-channels`. From crates.io: reqwest, rustls, rustls-pki-types, webpki-roots,
  getrandom, hashlink, async-trait, tokio (`sync`).

## Seams, and what is not the original's

- Feature `test-hooks`, off in the product build: `MessageQueue::unshift` and
  `TelegramChannel::handle_callback_query`, for two things the original's tests do directly.
- Telegram is a thin client on reqwest: `BotApi` stands where grammY's `bot.api` does; `polling.rs`
  is grammY's poller, retries and error handler. Behind `BotApi` it follows node-fetch: no proxy,
  Mozilla's roots plus `NODE_EXTRA_CA_CERTS`.
- The media download and `crypto.randomUUID` are passed in (`TelegramDeps`).
- The terminal and the process signals are traits (`cli/repl.rs`). `cli/stdio.rs` reads lines from
  stdin and has no line editing: Node's `readline` edits a line on a TTY, this does not.
- `ProcessSignals` has no implementation for the process yet; whoever composes the daemon gives it.

## Await points

"Original" counts the `await`s of the function (those of its callbacks included). Where the Rust
body has `yield_now`, it stands for a tick an `async` function takes that a Rust future does not:
`awaited` is `await p` at the end of a function, `returned` is `return p` (two ticks for a settled
promise, one after a pending one).

| Function | Original | Rust |
|---|---|---|
| StreamingBuffer.update | onFlush | the same one |
| StreamingBuffer.finalize | onFinalize or onFlush | one, the same choice |
| MessageQueue.processQueue | processItem (skip pass), processItem (in-order pass) | the two passes, one processItem each |
| CliChannel.connect, disconnect, sendText, sendMarkdown, sendTypingIndicator, start/update/finalizeStreamingMessage | none | none; each is done at the call |
| CliChannel.requestConfirmation | none; returns a new promise | waits that promise (`answer`) |
| CliChannel.handleLine | disconnect | one `yield_now` |
| CliChannel.drainInputQueue | handler | the same one |
| HubChannel.connect | member.connect (each), allSettled of the connected | the same two, in order |
| HubChannel.disconnect | allSettled | `settled_disconnects` |
| HubChannel onMessage | handler?.(msg) | the handler, or one tick |
| sendText, sendMarkdown, editMessage, requestConfirmation (not `async`) | none; return the member's promise | the member's future as it is |
| sendMarkdownDelivered | return member's; else sendMarkdown | `returned`; else `awaited` |
| sendSystemMessage | return either | `returned` |
| sendTypingIndicator, updateStreamingMessage | the member's?.() | `awaited`, or one tick |
| sendAttachment | return member's; else sendMarkdown | `returned`; else `awaited` |
| startStreamingMessage | return member's or undefined | `returned`, or at once |
| finalizeStreamingMessage | return member's; else sendMarkdown | `returned`; else `awaited` |
| broadcastBuildStatus | allSettled | `all` of the started calls |
| TelegramChannel.connect | setMyCommands, bot.init | the same two; calls at once share one `getMe` |
| disconnect | none | none |
| sendChunkWithRetry | sendMessage, sleep | the same two |
| sendText, sendMarkdown | return enqueueSend; in the job: each chunk | the chain's task; in the job: each chunk |
| enqueueSend | `prev.then(op, op)` | previous or one tick, then `op` |
| sendMarkdownChunk | Markdown send, plain send | the same two |
| sendTypingIndicator | sendChatAction | the same one |
| requestConfirmation | sendMessage per chunk; returns a new promise | the same, then waits that promise |
| startStreamingMessage, updateStreamingMessage | one API call | the same one |
| finalizeStreamingMessage | enqueueSend; in it: editStreamPlaceholder, each chunk | the same three |
| editStreamPlaceholder | editMessageText (two forms, in a loop) | one call site in the loop |
| middleware (authorisation) | reply, next | the same two |
| callback_query | answerCallbackQuery on each branch | one call per branch, through `answer_callback` |
| start, help, other commands, feedback | reply (and routeMessage) | the same |
| routeMessage | reply (no handler), reply (rate), sendChatAction, handler, reply (error) | the same, in `route_message`, `within_rate`, `deliver` |
| routeMediaMessage | reply (no handler), reply (rate), getFile, downloadMedia (per kind), reply (refused), sendChatAction, handler, reply (error) | the same, in `route_media`, `fetch`, `deliver` |
| grammY init, start, loop, fetchUpdates, handlePollingError, handleUpdates, stop, withRetries, sleep | per `node_modules/grammy/out/bot.js` | `polling.rs`, one for one |
| the same, grammY's `callApi` | fetch, `json()` | `post`, `read_body` in `client.rs`, each abortable |

## Small differences

- A fractional user id is refused as in the original, but the logged number differs
  (`is_telegram_user_allowed` of `sb-security` takes an `i64`).
- A lone surrogate in an error message becomes U+FFFD (`AppError.message` is a `String`).
- A CLI channel connected again in one process can lose its first line to the earlier reader
  thread (from reading the code; not reproduced).
- Values of another JSON type than Telegram's are not coerced everywhere as JavaScript would; an
  array or object `retry_after` of a failed poll counts as no number.

## Open

- "advertises only commands the daemon handles" runs against a copy of the command list of
  `tasks/command-detector.ts`, a later wave's file. It stays open until that is ported.

## Gates

On the tree with `feat/rust-port` merged (conflict in `rust/Cargo.lock` only): `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` under Node
26.15.0 (7323 passed, 0 failed, 11 ignored, none of them this crate's; run without incremental
build or debug symbols, for disk space) and `npx vitest run src/tests/provider-key-literals.test.ts`.

## Proof

- Recorder: `rust/fixtures/sb-channels/W3-CH1/record.ts` (Node 26.15.0), scenarios in
  `scenarios.ts`; `scenarios.json` holds them. `heldout.ts` draws others from a seed;
  `heldout.json` is seed 918273, drawn after the port was written. Seeds 7, 4242, 31337 and 555001
  were replayed too and are not committed. Test `replay_w3_ch1`.
- Seed 260101 was replayed against the final source, after the check; not committed.
- Telegram frames against a server of the test's own: `http_bot_api_test`.
- What an answer of an odd shape, a broken body or a redirect becomes was taken from grammY and
  node-fetch 2.7.0 against a local server (`http_bot_api_test`); what the terminal prints for piped
  input, from the original under Node 26.15.0 (`cli_stdio_test`).
- The system's own result: `npm_check_cwd_test` removes the working directory (in a child).
- A real bot account: not tried; it waits.

- End: Fri Dec 25 21:18:45 UTC 2026
