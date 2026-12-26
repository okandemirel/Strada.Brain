- Start: Sat Dec 26 02:28:54 UTC 2026

# W3-CH2: Discord

`sb_channels::channels::discord`, ported from `src/channels/discord/`. Recorded with Node 26.15.0.

## Files

| Original (lines) | Rust (`rust/crates/sb-channels/src/channels/discord/`) |
|---|---|
| `bot.ts` (1521) | `bot/{mod,gateway,outbound,confirmations,streaming,inbound,slash}.rs`; `bot/client.rs` is the seam for what the file reaches of `discord.js` |
| `commands.ts` (384) | `commands.rs` |
| `formatters.ts` (254) | `formatters.rs` |
| `rate-limiter.ts` (327) | `rate_limiter.rs` |
| `discord.js` 14.27.0, `@discordjs/rest`, `@discordjs/ws` (what `bot.ts` can tell of them) | `twilight/{mod,gateway,cache,objects,rest,raw}.rs` over `twilight-gateway` and `twilight-http` 0.18 |

`DiscordChannel::new(token, auth, options, deps)` is called on the spine. `DiscordDeps::process(None)` is the
product's set; `process(Some(host))` sends REST (and so learns the gateway's address) to a stand-in.

## Left out, each checked by a search of `src` and `scripts`

Only `bot.ts` and `core/bootstrap-channels.ts` import the Discord modules.

- A7: `formatters.ts` except `formatToDiscordMarkdown` and `truncateForDiscord` (the only two `bot.ts` imports).
- A8: `getAllSlashCommands`, `findCommand`, `registerSlashCommands`, `unregisterSlashCommands` and the throwing
  `execute()` stubs: no caller outside the directory; `bot.ts` registers itself and switches on `commandName`.
  `reloadCommand` is kept (owner list).
- A9: `PerChannelRateLimiter`, `tryAcquire`, `reportSuccess`, `getStatus`: no caller. The claim that the library
  keeps per-route limits holds for twilight: `twilight-http` has the rate limiter on by default and sends a
  request again after a 429 (`response/future.rs`); the frames test has one such 429.
- A10: `sendRichEmbed` (with the `embed` queue item), `getClient`, the `retryTimers` and `processMessageQueue`
  accessors: no caller. `retry_timer_count` and `process_message_queue` exist under `test-hooks` for the ported tests.
- Also not there: the `typing` queue item type (nothing enqueues it); `extractRoleIds`' shape tests, which become
  `Option<Vec<String>>` given by the client.

Ported as it is for the owner's list: `bot.ts` 310-357, 415-421, 888-892 and `reloadCommand`.

## Changes outside this unit's files

- `sb-contracts`: `ErrorClass::HttpStatus { status, retry_after_ms }` (additive).
- `sb-channels/src/channels/mod.rs`: `pub mod discord;`.
- `sb-channels/Cargo.toml`: `twilight-gateway`, `twilight-http`, `tokio-websockets` (for the TLS provider),
  `futures-util`; for tests `hyper`, `hyper-util`, `http-body-util`, `bytes`, `tokio-tungstenite`, `serde_json`.

## Await points

Numbers are lines of `bot.ts` and `rate-limiter.ts`. "=" means the Rust function has the same awaits in the same order.

| Original | Awaits there | Rust | Note |
|---|---|---|---|
| `connect` | 243 login, 247 register | `gateway::open` | = |
| `disconnect` | 290 edit per stream, 307 destroy | `gateway::close` | = |
| `processQueuedMessage` | 385, 388, 397, 407 | `outbound::process_queued_message` | = (391 and 394 left out) |
| `sendText` | 437 | `outbound::queue_text` | = |
| `sendTextImmediate` | 450, 451, 455 | `send_text_immediate`, `send_chunks_to_channel` | = |
| `sendChunksToChannel` | 465, 467, 473 | `send_chunks_to_channel` | = |
| `sendMarkdown` | 480 | `queue_markdown` | = |
| `sendMarkdownImmediate` | 503, 504, 508 | `send_markdown_immediate` | = |
| `sendTypingIndicator` | 561, 563 | `send_typing_indicator` | = |
| `requestConfirmation` | 605, returns a promise (624) | `confirmations::ask` | 624 is a yield and an await |
| `sendConfirmationPrompt` | 630, 660, 661 | `send_confirmation_prompt` | = |
| `startStreamingMessage` | 675, 676, 681; in its callbacks 690, 695, 720, 721, 732, 738 | `streaming::{place_stream, flush_stream, finalize_stream, deliver_final}` | = |
| `updateStreamingMessage`, `finalizeStreamingMessage` | 765, 775 | `stream_update_message`, `stream_finalize_message` | = |
| `createThread` | returns the queue's promise (788) | `outbound::create_thread` | a yield and an await |
| `createThreadImmediate` | 800, 801, 811 | `create_thread_immediate` | = |
| `sendInThread` | 830, 831, 839, 840 | `send_in_thread` | = |
| event callbacks | 897, 899, 914, 922, 943, 960 | `inbound::{on_message_create, message_create, on_reaction_add, reaction_add}`, `slash::on_interaction` | = |
| `handleButtonInteraction` | 981-1020 | `handle_button_interaction`, `respond` | = |
| `handleSlashCommand` | 1032-1243 | `handle_slash_command`, `defer`, `edit`, `status`, `help`, `thread` | =; each command's reply callback is an `async` function awaited in turn, as in the original |
| `isReactingUserAllowed` | 1259 | `reacting_user_allowed` | = |
| `handleRegularMessage` | 1308, 1332, 1364, 1380, 1383, 1390 | `handle_regular_message`, `reply` | = |
| `routeMessage` | 1400, 1425, 1428, 1433 | `route_message` | = |
| `registerSlashCommands` | 1493 `import`, 1499, 1505 | `slash::register_slash_commands` | the `import` of a loaded module is seven yields, the count the held-out order shows |
| `acquire` | returns a promise (75) | `DiscordRateLimiter::acquire` | a yield and an await |
| `processQueue` | 195, 200 | `process_queue` | = |

## Proof

- `fixtures/sb-channels/W3-CH2/scenarios.json`: 185 cases recorded from the original over a stand-in client
  (`record.ts`, `world.ts`, `stubs.mjs`, `scenarios.ts`), replayed by `tests/replay_w3_ch2.rs`.
- `heldout.json`: 660 cases drawn by `heldout.ts` with `SB_SEED=8383082` after the port was written. The first
  draw found differences in the order of what settles, one missing error (`/ask` with a value that is no string)
  and the ticks of `import`; all are repaired and the draw replays equal. The generator's sizes were lowered
  afterwards to keep the file small, and it was drawn again with the same seed.
- `process.uptime` is pinned to 0 by the recorder, and `DiscordDeps::uptime` is pinned the same way in replay.
- In the recordings, an `Error` in a log's `meta` is `{}`, ids of the queue's own entries have a count of their
  own, which nothing shows, and embed timestamps are `<time>`.
- Channel frames: `wire.mjs` runs the original `bot.ts` on the real `discord.js` against a fake gateway and REST
  server on loopback, outside `record.mjs`, which refuses to listen. `node --import tsx wire.mjs <name> >
  <name>.json` plays `<name>.steps.json` (`wire` without a name). `tests/wire_w3_ch2.rs` runs the port over twilight
  against the same fake in Rust, each script in a process of its own, and compares every request with its query and
  whether it carries the token, the identify and resume, the close codes, what the channel reported and, where the
  script asks for them, the log lines. Masked: confirmation ids, embed timestamps, the latency of `/status`, the
  time a session limit resets at. The scripts play in real time; the longest takes about a minute.

  | Script | What it plays |
  |---|---|
  | `wire` | messages, prompts, streams, threads, interactions, reactions, one reconnection |
  | `session` | op 7, op 9 with `false`, closes and drops: resume, new session, a fatal code |
  | `invalid` | op 9 with `true` |
  | `login`, `refused`, `sessions` | refused tokens and close codes, a refused upgrade, no sessions left |
  | `relogin` | connect, disconnect and connect again |
  | `midlogin`, `midconnect`, `backoff` | disconnect while READY is awaited, before the address is known, between two connections |
  | `timeout`, `guilds` | READY that does not come, a guild that does not come |
  | `together` | a guild that comes in the same read as READY |
  | `cache`, `echo` | what is kept of the dispatches; when a direct channel is asked for |
  | `errors` | the texts of failed requests, and which are sent again |
- `ported-tests.txt`: every case of the seven test files.

## Where the client over twilight is not `discord.js`

The channel's own code is the same whichever client it has; these are the library's edges.

- An error whose body is not JSON loses its status in `twilight-http`, a 4xx too: it is retried like a server error
  and ends as `Internal Server Error` whatever the status was.
- A request that fails below HTTP has twilight's error text, not undici's, and is not retried (`discord.js` retries
  a reset connection). A socket error of the gateway has twilight's text too.
- The `User-Agent` is twilight's; `@original` is not written as `%40original`.
- Where `discord.js` closes a connection to resume it, its code is 4200 and here 4000. The fake logs both as 4000.
- After op 9 with `true`, `discord.js` resumes on the connection it has; here a new one is opened, and the channel is
  told of neither.
- A hello that does not come is not timed out (`discord.js`: 60 s).
- An interaction without a `channel` has an empty chat id, not `null`.
- Interaction callbacks go out one after another; `discord.js` sends them side by side.
- The client events `warn` and `invalidated` are never emitted: `discord.js` raises them from its own internals.
- Only the cache the channel can observe is kept (channels and their threads, roles, members, users, messages).

## Open

- No run against a real Discord account.
- `bot.attachments.test.ts`: the assertion on `detectCampaignIntent` waits for `campaign/campaign-intake.ts`; the
  ported case asserts what that function would be given.

- End: Sat Dec 26 06:03:54 UTC 2026
