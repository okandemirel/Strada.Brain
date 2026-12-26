- Start: Fri Dec 25 22:49:05 UTC 2026

# W3-PRV5: model intelligence and catalogs

## Files and lines

| Original (`src/agents/providers/`) | Lines | Port (`rust/crates/sb-providers/src/agents/providers/`) | Lines |
| --- | ---: | --- | ---: |
| `model-intelligence.ts` | 995 | `model_intelligence/{mod,static_catalog,fetch,merge,repository,snapshots,service}.rs` | 1213 |
| `provider-knowledge.ts` | 549 | `provider_knowledge.rs` | 715 |
| `provider-model-catalog.ts` | 278 | `provider_model_catalog.rs` | 397 |
| `provider-model-catalog-store.ts` | 71 | `provider_model_catalog_store.rs` | 113 |
| `provider-source-registry.ts` | 296 | `provider_source_registry.rs` | 448 |
| `provider-sources.json` | 107 | `provider-sources.json` (same bytes), `provider_sources.rs` | 4 |
| `dynamic-profile-persistence.ts` | 94 | `dynamic_profile_persistence.rs` | 160 |
| `selection/model-feeds.ts` | 482 | `selection/model_feeds.rs` | 643 |

Added dependency of the crate: `libm` (the original's `Math.log10` is fdlibm). No lower crate
changed.

There is no `provider_names` module: `model-intelligence.ts` has no provider-name code of its
own; `feedProviderKey` is in `model-feeds.ts` and is ported there.

Signatures that differ: the HTTP client, the database thread and the abort signal are passed in
(`ModelIntelligenceServiceOptions`, `fetch_litellm`, `fetch_models_dev`, `safe_text_parse`);
`start_auto_refresh` takes `&Rc<Self>`, as the timer keeps the catalog.

## Left out or folded

- [C2], `provider-model-catalog.ts` 241-256 and 259-279. The two methods answer `undefined`. A
  search of `src/`, `scripts/` and the tests finds their only callers in `provider-manager.ts`
  lines 724 and 729, both `this.modelCatalog?.x?.(name)`: an absent method answers the same.
  Lines 259-279 are a type and a type-only assertion.
- `resolveDefaultRegistryPath`: the registry is held in the program, so there is no file to find
  beside the module, under the working folder or elsewhere. The repo-relative default path still
  means the shipped registry, as before.

## Kept as it is (owner list)

The owner list names "the parsing of the official OpenCode, Together, Fireworks and Groq model
pages" under `model-intelligence.ts`. That file only fetches the pages; what reads them is the
signal extraction of `provider-source-registry.ts`, the same for every provider, ported as it
is.

## Where the port differs from the original

All of these come from typed boundaries; none is reached by what the original itself writes.

- `get_provider_models` of the catalog answers `ServedModel`: a field of a persisted file that is
  not of the declared type, or not declared, is not in the answer (the snapshot and the file keep
  it).
- `get_provider_official_snapshot` answers the declared type: a stored value of another shape is
  dropped from the answer.
- Text stored in a numeric column of `model_info` reads as `NaN` where the original carries the
  text.
- A lone surrogate in a model id of a feed becomes U+FFFD.
- V8 quotes one UTF-16 unit of the text `JSON.parse` cannot read; when that is half of a surrogate
  pair, the logged message holds U+FFFD in its place, as an error's text is a Rust string.
- A source or feed at a `data:` address is not read: `sb-net` answers "fetch failed".
- The hand-written models are stamped at first use, not when the module loads.
- A logged error has no `stack`.
- `rankProvidersForWorkload` is not in the port (W3-PRV3); the one test that compared with it
  computes the composite from the same weights.

## Await points

| Original | Awaits | Port | Awaits |
| --- | --- | --- | --- |
| `initialize` | `refresh()` | `initialize` | `start(refresh).await` |
| deferred timer, auto-refresh timer | `refresh().catch` (not awaited) | same | `start(refresh)`, then a started task for the catch |
| `refresh` | official snapshots, `fetchLiteLLM`, `fetchModelsDev` | `refresh` | the same three, started and awaited |
| `refreshProviderOfficialSnapshots` | each source's content | `refresh_official_snapshots` + `read_official_sources` (inline) | the same one |
| `fetchOfficialSourceContent` | `fetch`, returns `safeTextParse` | `official_source_content` | `fetch`, then start + one turn + await |
| `fetchLiteLLM`, `fetchModelsDev` | `fetch`, `safeJsonParse` | `fetch_feed` | the same two |
| `safeJsonParse`, `safeTextParse` | each `reader.read()`, or `json()`/`text()` returned | `safe_json_parse`, `safe_text_parse`, `body_text` | each read; a returned promise takes its turn |
| catalog `create` | `init()` | `create` | `start(init).await` |
| catalog `init` | `persist.load()` | `init` | `persist.load().await` |
| catalog `refresh` | `load`, `persist.save` | `refresh` | the same two |
| interval tick | `refresh().finally` (not awaited) | same | started, then a started task for the finally |
| store `save` | `mkdir`, `writeFile`, `rename` | `save` | the same three |
| store `load` | `readFile` | `load` | the same one |

File operations are ready futures until `sb_rt` has blocking work, as elsewhere in `rust/`.
The profile persistence is synchronous in the original; its trait methods answer ready tasks.

## Proof

- `rust/fixtures/sb-providers/W3-PRV5/record.ts` records the original at its public surface
  under Node 26.15.0, with a fake clock and a faked `fetch`. `cases.json` (seed 20261225) and
  `heldout.json` (seed 77310219, drawn after the port was written) hold 1755 cases each:
  registry and signals, knowledge, both feeds with the facts and the merge, catalog and store,
  profile database, and the service with its logs, fetches and database dumps. Three databases
  written by the original are read by the port. `tests/w3_prv5_replay.rs` runs both.
- `record-checker.ts` and `checker.json` (1034 cases) are the checker's: odd text and JSON, bodies
  in chunks and at the size limit, odd rows, and refreshes that overlap or are cut by a shutdown.
  `tests/w3_prv5_checker_test.rs` runs them, and shows that a running refresh timer and the
  installed lookups keep their owner until it is stopped, as in the original.
- The comparison sorts object keys except where their order is behaviour (log meta, registry
  providers, catalog snapshot): the port's answers are structs. The persisted files and database
  rows are compared as they are.
- Cases whose expected text is the system's own, to watch on macOS: `store
  parent-is-a-file`, `store target-is-a-folder`, `store tmp-is-a-folder` and `registry folder`.
  The checks were run on Linux only.
- The 10-second fetch timeout and its message are not exercised: the recorder replaces
  `AbortSignal.timeout`.
- The real LiteLLM file, fetched once and not committed, was replayed the same way (feeds with
  the merge, and the service's first run and restart with its database): equal.
- The recorded feeds are invented, in the shape of the real ones. A live fetch of LiteLLM and
  models.dev by the port waits.
- `ported-tests.txt`: the 78 `it`s of the six test files, each with its counterpart.
- End: Sat Dec 26 01:38:40 UTC 2026
