- Start: Fri Dec 25 15:46:30 UTC 2026

# W7-SPCH: speech to text

Toolchain: `rust/rust-toolchain.toml`; recordings with Node 26.15.0 after `npm ci`, on Linux.

## Files

| Original | Lines | Rust (`sb_speech::`) |
|---|---|---|
| `src/core/local-stt-engine.ts` | 359 | `core::local_stt_engine` |
| `src/core/incoming-audio-transcription.ts` | 238 | `core::incoming_audio_transcription` |
| `src/agents/tools/speech-to-text.ts` | 192 | `agents::tools::speech_to_text` |

No lower crate changed. `rust/Cargo.lock` gained the crate. `sb-net` and `sb-proc` are path
dependencies; `async-trait` and `getrandom` are already used by other crates.

## Left out (W7-13c)

`isLocalSttAvailable` (lines 342-347) and `disposeLocalStt` (lines 349-359).
`grep -rnw isLocalSttAvailable src` and `grep -rnw disposeLocalStt src` find only the definitions
and `local-stt-engine.test.ts`. No test hook was needed: the engine is a value, so a test makes a
new one.

## What the original reaches by import

| Original | Here |
|---|---|
| module variables | `LocalSttEngine` (one in the program) |
| `await import("@huggingface/transformers")`, `await import("wavefile")` | trait `SttModules` |
| `execFile`, `process.env`, `process.platform` | `sb_proc::host::Host` |
| global `fetch`, `fetchWithPolicy`'s transport and resolver | `SpeechNet` |

`FormData` is written as undici writes it, anew for every attempt, by a `Fetch` around the given
one.

## Await points (original / Rust, same order)

| Function | Points |
|---|---|
| `doDetectFfmpeg` | 1 `execFileAsync` |
| `doLoadDependencies` | 2 the two imports |
| `doCreatePipeline` | 1 `pipelineFactory` |
| `convertWithFfmpeg` | 6 `detectFfmpeg`, `mkdtemp`, `writeFile`, `execFileAsync`, `readFile`, `rm` |
| `audioToFloat32` | 0; returns a promise on the FFmpeg path (one tick more, kept) |
| `transcribeLocal` | 4 `loadDependencies`, `audioToFloat32`, `getOrCreatePipeline`, the race with its `.finally` |
| `transcribeWithLocalEngine` | 1 `transcribeLocal` |
| `transcribeWithCloudApi` | 2 `tool.transcribe`, `tool.execute` |
| `transcribeAudioAttachment` | 2 local, cloud |
| `transcribeIncomingAudioMessage` | 1 `Promise.all`; its callback 1 |
| `readBodyWithin` | 1 `reader.read` |
| `execute` | 2 `fetchAudio`, `transcribe` |
| `transcribe` | 2 `fetchWithRetry`, `response.json` |
| `fetchAudio`, remote | 3 `fetchWithPolicy`, `readBodyWithin`, `dispose` |
| `fetchAudio`, local | 4 the two `node:` imports, `stat`, `readFile` |

The file calls are done at the call, and each answers a turn of the event loop later
(`set_immediate`). `await import("node:...")` takes six microtasks.

## Where the types cannot hold the original's value

- `ITool::execute`: the API's `data.text` that is no string becomes `String(text)` in `content`.
  `execute_value` keeps the value, which incoming transcription uses.
- A lone surrogate in a local `audio_url` is U+FFFD in the path given to the system. Error texts
  keep it, except where the same path holds a character of U+10D800-U+10DFFF, or a NUL message
  is cut right beside it.

## Proof

- `rust/fixtures/sb-speech/W7-SPCH/record.ts` -> `cases.json`, replayed by `tests/replay.rs`:
  results, error text, log lines, `fetch` requests (headers and multipart bytes), FFmpeg's
  arguments and input, and the order of all of these.
- Held-out: `heldout.json`, 525 cases from `SB_SEED=7001` and `heldout-cases.ts`, written by the
  independent checker after the port.
- `tests/no_logger.rs`: the entry points before a logger exists.
- Ported tests: `ported-tests.txt` beside the fixtures.

## Not done

- No speech model and no live provider: real audio is not transcribed, and no real FFmpeg ran.
- Nothing implements `SttModules` for the product: running Whisper and `wavefile`'s conversion
  are those packages' work, not ported here. Where the original transcribes on this machine when
  the packages are installed, the Rust crate needs an implementation from whoever wires it.
- Not run on macOS.
- Not in the replay: a redirect refused by the original's real transport. The order of calls
  around a real `fetch` and an unreadable file are in `tests/w12_net1_speech.rs`.
- The order around `await import("node:...")` is compared, not its microtask count.
- `sb_net`'s `Response::text()` cuts one byte order mark where undici cuts two. `transcribe`
  cuts the second itself; the error text of a refused request keeps it.
- End: Fri Dec 25 17:03:23 UTC 2026
