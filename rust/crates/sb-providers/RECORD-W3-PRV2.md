# sb-providers: vendor clients (unit W3-PRV2)

- Start: Fri Dec 25 11:39:16 UTC 2026

## Files and line counts

Original, all under src/agents/providers (3966 lines): claude.ts 454, openai.ts 1690, openai-compat.ts
85, gemini.ts 298, deepseek.ts 156, kimi.ts 188, minimax.ts 267, ollama.ts 228, groq.ts 60,
mistral.ts 86, together.ts 67, fireworks.ts 67, openrouter.ts 66, opencode.ts 195, qwen.ts 59.

Port, under rust/crates/sb-providers/src/agents/providers:

| Original | Port (lines) |
| --- | --- |
| claude.ts | claude/mod.rs 616 |
| @anthropic-ai/sdk 0.104.1, the parts claude.ts reached | claude/sdk.rs 560, claude/stream.rs 709 |
| openai.ts | openai/{mod 445, wire_types 56, history 299, dialect 179, chat_completions 589, responses 572, subscription_auth 174, health_catalog 349}.rs |
| openai-compat.ts | openai_compat.rs 162 |
| the vendor files | gemini.rs 135, deepseek.rs 121, kimi.rs 186, minimax.rs 193, ollama.rs 334, groq.rs 65, mistral.rs 101, together.rs 62, fireworks.rs 41, openrouter.rs 58, opencode.rs 144, qwen.rs 51 |
| (shared) | http.rs 210, jsv.rs 107, uuid.rs 20 |

The OpenAI family's vendor subclasses are `dialect.rs` hooks on one `OpenAiProvider`.
The default HTTP client that unit W3-PRV1 left to the caller is `http::default_http()`: sb-net's
`fetch`; retries are sb-net's port of fetch-with-retry.ts. There is no vendor SDK.

## Left out or folded

- [C1] The default model and base URL of the eleven vendor constructors are not repeated: the one
  construction site (`buildProvider` in provider-registry.ts) passes both from
  `PROVIDER_PRESETS` or the configuration, and a search of src/ and scripts/ for `new <Vendor>Provider(`
  outside tests finds no other. `OPENCODE_ZEN_BASE_URL` stays. An empty model string is passed on.
- [B2] Fireworks and Together share one `parseResponse`.
- [B3] Parsing tool-call arguments with the `_rawArguments` fallback is one function
  (openai/mod.rs); only that expression is shared.

## Await points

Each async function, its await points in the original and in the port. "Adopt" is the
`start(..); yield_now().await; pending.await` of an async function returning a promise.

| function | original | port |
| --- | --- | --- |
| OpenAI chat | postChatCompletion or via responses (adopt), response.json | same |
| OpenAI chatStream | postChatCompletion or via responses (adopt), reader.read per chunk | same |
| postChatCompletion | send; send again after a refused effort, schema or token | same order |
| send | buildHeaders, fetchWithRetry (adopt) | same |
| buildHeaders (base) | resolveChatGptAuth in subscription mode | same |
| buildHeaders (opencode, kimi) | super.buildHeaders | same |
| fetchWithRetry | adopts the shared one | same |
| chatViaChatGptResponses | send (buildHeaders, fetchWithRetry), tryRefresh, send again, describe failure, reader.read | same |
| resolveChatGptAuth | ensureOpenAiSubscriptionAuth | same |
| tryRefreshChatGptToken | refreshOpenAiSubscriptionToken | same |
| healthCheck (subscription) | ensure, buildHeaders, fetch, tryRefresh, cancel, buildHeaders, fetch, describe, cancel | same |
| healthCheck (models) | buildHeaders, fetch, 2 s waits | same |
| healthCheck (MiniMax) | buildHeaders, fetch, cancel | same |
| listServedModels / listModels | buildHeaders, fetch, response.json / listServedModels | same |
| describeChatGptHealthFailure | response.text | same |
| Gemini chatStream, listModels | postChatCompletion, reader.read / super.listModels | same |
| Ollama chat | fetch, response.text or response.json | same |
| Ollama healthCheck, listServedModels, listModels | fetch, response.json, listServedModels | same |
| Claude chat | messages.create | create |
| Claude chatStream | stream.finalMessage | stream |
| Claude healthCheck, listServedModels, listModels | models.list, getNextPage, listServedModels | same |

The rows are read from the code; no test counts ticks for this unit, and the replay compares what
came back. The awaits inside the SDK are not mirrored one by one: `messages.create` and the stream are each
one await of the provider, and their retries, requests and reads are in the same order.

## Differences forced by the port's contracts

- `ToolCall.input` is an object. Arguments that are another JSON value (`[1]`, `5`, `null`) become
  `{_rawArguments}`; the original passes them on. The replay test states this where it applies.
- The content of an assistant message and of a tool result is text: a `null` or an object, which
  the original can be handed, has no form here.
- A usage count or text that is not of its type is coerced (`String()`, or NaN for a count); a tool
  call with no id has the id "".
- An `OPENCODE_REASONING_EFFORT` outside the four known values is sent, but does not show in
  `capabilities.reasoning_effort`.
- `AppError` has no `status` and no `cause`: an Anthropic status is at the head of the message,
  where `httpStatusOf` reads it.
- Lone surrogates in error text become U+FFFD.
- The SDK's console lines are written to stderr: the end-of-life warning word for word, the parse
  failure of a stream event without its second "From chunk" line. `ANTHROPIC_LOG` is not read.
- The SDK's profile and credential-file resolution is not ported: a client here always has one
  credential.
- `X-Stainless-Runtime-Version` states the pinned runtime, v26.15.0.

## Reachable through sb-net (RECORD-W2-NET.md)

No `h2`; `NODE_TLS_REJECT_UNAUTHORIZED=0` not honoured; TLS and proxy hang-up texts
approximated; one text for every fault inside a deflate stream; response headers iterate as they
arrived. Found by this unit: once a body has arrived in full, sb-net no longer fails a read made
after an abort, as Node's `fetch` does; the providers' read loops check the signal themselves
(`http::read`). A `text()` or `json()` made after such an abort still succeeds.

## Recorded and replayed

`rust/fixtures/sb-providers/W3-PRV2/record.ts` runs the original against a server on 127.0.0.1
and keeps, for every vendor, the request bytes (method, target, headers in order, body), the result
or error, the chunks, log lines, backoffs and capabilities: `cases.json`, and `heldout.json` with
another seed, drawn after the port. Each has, per vendor, a timeout, an abort, a cut stream and a
429 with Retry-After.

`checks.json` (`SB_SET=checks`) holds the hand-written cases of `checks.ts`, made in a second
reading of the port: odd shapes of answers, framing and split characters, refused parameters over
two calls on one provider, the environment, the ChatGPT auth file before and after a renewal,
lists and health checks, and aborts and timeouts while streaming, in a body and in a backoff.
Values outside the contracts above are left out of it. `tests/w3_prv2_wire.rs` replays all three;
`tests/w3_prv2_checks.rs` holds what a recording cannot show.

Not proved: a live call with a real account.

## Ported tests

`rust/fixtures/sb-providers/W3-PRV2/ported-tests.txt`: 292 tests, 235 in full, 29 partial, 28 left
with the reason (26 of them claude-seat-review.test.ts, which drives no provider client).

## Changed outside this unit's files

sb-providers/Cargo.toml (async-trait moved from dev-dependencies; sb-net, sb-security, getrandom,
sha2), `agents/providers/mod.rs` (module lines), rust/Cargo.lock. Only additions
to lower crates: sb-net exports `byte_string`; sb-replay's sink answers with a paced body
(`Body::Paced`) or closes without an answer (`Body::Nothing`).
src/ and scripts/ are unchanged. The crate is not wired into the binary.

- End: Fri Dec 25 15:05:07 UTC 2026
