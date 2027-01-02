- Start: Sat Jan  2 11:50:47 UTC 2027

# W12-LIVE1: local models and FFmpeg for real

Toolchain: `rust/rust-toolchain.toml`; recordings with Node 26.15.0 after `npm ci`, on Linux; macOS's own on a `macos-26` runner.

## What was run

`rust/crates/sb-app/tests/w12_live1_shadow.rs` starts the original daemon (`src/index.ts`) and the
port (`STRADA_ENGINE=rust`, the test binary) on the same invented home and project, talks to both
through the web channel and compares frames, provider requests, logs, files and database rows with
the normalisation of W10-CMP1. The scripts run with `INTERACTION_MODE=standard`: the default
sends a progress note 1.5 s into a turn, so a slow machine's side would send one the other does not.

| script | what happens |
|---|---|
| index-search | the project is indexed; `code_search`; `memory_search` |
| voice-disabled, voice-cloud-without-a-key | a voice message with and without words, `STT_MODE` disabled and cloud |
| voice-local | real speech as wav, mp3, ogg (Opus), webm (Opus) and m4a, two in one message, and one FFmpeg cannot read, with local Whisper |
| learning | a learning store made by the original's `LearningStorage` (`seed-learning.ts`): retrieval through the embedder, the insight in the prompt, the confidence update, the notes of the vault writer |

Without services (the shards) a local sink answers the provider and the embeddings, and the port is
held against the recorded original; `voice-local` says `NOT RUN` and why. With
`SB_LIVE1_OLLAMA`, `SB_LIVE1_AUDIO` and `SB_LIVE1_STT_CACHE` both engines run side by side on a
real Ollama (`all-minilm`), FFmpeg and `onnx-community/whisper-tiny.en`.

## Items

| id | how it ended | proof |
|---|---|---|
| F143.1 | test added; no porting error found | `w12_live1_shadow` `index-search`, live: workflow run 53322468589, attempts 1 and 2, Linux and `macos-26` |
| F95.2 | test added (local transcription, real FFmpeg and model); no porting error found; a live remote provider is not possible here | `voice-local`, live: same runs. Remote request bytes: `sb-speech/tests/replay.rs` (W7-SPCH) |
| F125.1 | test added; no porting error found | `learning`, live: same runs |
| F95.2, live remote transcription | NOT RUN: needs an account and a key | command below |
| F143.1, live remote embedding provider | NOT RUN: needs an account and a key | command below |
| `voice-local` without services | NOT RUN in the shards: needs a model, FFmpeg and Ollama; the test says so | live runs above |
| every script on Windows | NOT RUN: the reused comparison stops the daemons with Unix signals; the test says so | `w12_live1_shadow.rs` |

Live remote transcription and a live remote embedding provider need an account and a key. On a
system with one: `STRADA_ENGINE=rust STT_MODE=cloud OPENAI_API_KEY=<key> strada start --channel web`
(or `GROQ_API_KEY`), then send a voice message; for embeddings `EMBEDDING_PROVIDER=openai` with the
same key. Not tried: a real store of a user's (the store used is invented). Windows: not run;
`w12_live1_shadow` prints `NOT RUN` there, as the comparison it reuses (`w10_cmp1/world.rs`) stops
the daemons with Unix signals.

## What the comparison does not hold equal

All are in `tests/w12_live1/run.rs`; none changes a request to the provider.

| what | why | what a user sees |
|---|---|---|
| place of the lines of the jobs beside the boot (index, compaction, vaults, plugins, framework sync) | goes with disk and boot speed; the original's own runs differ | log lines in another order |
| "Framework knowledge section trimmed" said once or twice | whether the framework sync ends before the prompt is first written; the port boots faster | one log line fewer; the prompt is the same |
| hnswlib's graph file and its name in the metadata | W4-RET1: the port has the one exact vector index | another index file |
| row numbers of the note vault's full-text table, order of retrieval-metric rows | which note the file watch meets first; rows sorted by a measured time | nothing |
| FFmpeg's temporary folder and decoder addresses, the nanoseconds in ONNX runtime's warnings | random or clock in both | nothing |
| a note chunk's id where thirteen of its digits read as a time | the time's mask took them first | nothing |
| macOS, `voice-local`: how the original's process ends after local transcription, and the ONNX runtime's line with it | native code of the runtime, which the original loads in its own process and the port in a helper | the exit status can differ |

The order in which the project index holds the chunks of files in different folders differs
between runs of the original itself (its walk reads folders side by side), so the project of
`index-search` keeps its C# files in one folder.

## Proof

- `rust/fixtures/sb-speech/W12-LIVE1/`: `record.ts` and the recordings of `index-search`,
  `voice-disabled`, `voice-cloud-without-a-key`, `learning`, each with a `.macos.json` of its own
  (the real path of `/tmp` there changes prompt lengths and vault ids; read with
  `sb_replay::load_here`); `seed-learning.ts`. `voice-local` has no recording: it is live only, and
  the standing workflows' shards say `NOT RUN`.
- No line of any `ported-tests.txt` said "left" for something this unit ports.
- No product code changed.

## Live runs

On GitHub's runners, by a temporary workflow that is removed again. Run 53322468589 passed twice
in a row on `ubuntu-latest` and `macos-26`, all five scripts the same. With the final test code and
recordings, runs 53329258962 and 53332067718 passed in a row; the second passed on
both with the same live comparison followed by the replay of the committed recordings under the
time zone the standing macOS workflow sets. Made again under a load of four busy loops a core, the
four Linux recordings came out identical.

## Gates

Linux, on `feat/rust-next` at `ba438516` merged in.

| command | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| `python3 ci/shard.py 0 4` | 2 programs fail: `sb-app` `w10_back1`, `w10_cmp2_shadow` |
| `python3 ci/shard.py 1 4` | 1 program fails: `xtask` `fix_guarded_rewrite_test` (3 tests; git here is older than 2.44) |
| `python3 ci/shard.py 2 4`, `3 4` | pass |
| `npx vitest run src/tests/provider-key-literals.test.ts` | pass |

`w10_back1` and `w10_cmp2_shadow` fail the same way on a clean checkout of `ba438516`, without
anything of this unit (`cargo test -p sb-app --test <name>`). They belong to those units and were
left as they are.

The shards ran before the last changes, which are all in this unit's own test files and
recordings. Run again at the final code: the provider-key test, `cargo fmt --check`, the
workspace-wide clippy, `cargo test -p xtask` (only `fix_guarded_rewrite_test` fails) and
`w12_live1_shadow`.

- End: Sat Jan  2 17:52:34 UTC 2027
