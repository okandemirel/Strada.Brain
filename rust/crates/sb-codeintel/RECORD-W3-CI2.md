# sb-codeintel port record, unit W3-CI2

- Start: Fri Dec 25 10:04:24 UTC 2026

## Files and line counts

| Original, src/intelligence | lines |
| --- | ---: |
| framework/*.ts (the eleven ported files and index.ts) | 3205 |
| strada-analyzer.ts, strada-api-sync.ts, strada-core-extractor.ts, strada-drift-validator.ts | 1441 |

| Port, src/intelligence | lines |
| --- | ---: |
| framework/ drift, extractor*, package_configs, types, mod | 1345 |
| framework/ prompt_generator, schema_provider, sync_pipeline | 1350 |
| framework/ files, process, text (helpers) | 232 |
| framework/framework_store/ (schema.sql and the migration SQL included) | 1371 |
| analyzer/ | 942 |
| strada_api_sync.rs, strada_drift_validator.rs | 587 |

`framework_types` keeps the exported types; the symbols of `strada-analyzer.ts` come from
`sb-contracts`. No lower crate changed. `sb-codeintel` gained the dependencies sb-config, sb-proc,
sb-sqlite, sb-values, libc and sha2.

## Left out or folded

| What | Proof |
| --- | --- |
| schema provider `getUpdatePhases`, `getSystemAttributes`, `getStaticAPI` | [A14] no caller by name in src, scripts, web-portal/src outside tests and the defining files |
| store `getProjectLiveSourcePath`, `getPreviousSnapshot`, `getLiveSnapshot`, `deletePackage`, `getStoredPackageIds` | [A14] same search |
| pipeline `createFrameworkSourceBinding`, `getProjectId` | [A14] same search; the first is only re-exported by index.ts |
| framework/index.ts | [C4] one importer, `core/bootstrap.ts` |
| strada-core-extractor.ts | [C5] the legacy path of `sync` runs the C# extractor with the Core configuration |
| strada-drift-validator.ts 53-80 | [C5] in `framework_drift`; the legacy report keeps `coreValue`, has no package or version fields, and prints `none -> unknown` |

The database schema is unchanged.

## Differences from the original

- chokidar has no port here. `FrameworkSyncPipeline::new` takes a `WatchFactory`; whoever builds
  the pipeline must pass one that watches as chokidar does.
- `strada-api-sync`'s `process.exitCode = 1` is the `true` that `run_sync_command` returns, and
  `console` is passed in.
- A stored snapshot JSON holding another type than a field's reads as the empty value of the
  field. Fingerprints then differ (for `namespaces`, `classes`, `interfaces`, `enums`, `tools`,
  `baseClasses`, a numeric `packageName`), the prompt text differs for `namespaces` that are not a
  list of texts and for numeric class names, and where the original throws (null or numeric
  classes, interfaces without `methods`, enums without `values`) the port answers. Only a row
  that something else wrote holds such JSON.
- A `file_count` column that is not a number reads as 0.
- The analysis types of `sb-contracts` hold text: an asmdef `name`, `rootNamespace` or reference
  that is not a string is converted as a template literal converts it, so a `rootNamespace` of
  `[]` prints no `Namespace:` line where the original prints an empty one. A lone surrogate in an
  analyzed name becomes U+FFFD (found by reading, not run).
- A git HEAD cut in the middle of a surrogate pair prints U+FFFD in the line that skips a sync.
- The asmdef, prefab and scene scans run side by side and their loops take turns once per file.
  In the original the turns depend on how long each read takes, so which "Failed to parse" line
  comes first can differ. The replay compares those lines in one order.
- The stack limit of `${value}` on nested arrays is a fixed depth of 1000.
- A file system error carries Node's message; its constructor name is not Node's `Error`, and
  nothing prints it.

## Proof

Fixtures recorded from the original with Node 26.15.0, under `fixtures/sb-codeintel/W3-CI2/`:
`drift.json` (drift reports, the legacy report, scores), `world.json` (extractors, stored rows and
fingerprints, prompt, schema provider), `upgrade.json` (older databases), `pipeline.json`,
`analyzer.json`, `sync.json`, `nodedb.json` (a database file Node wrote, opened and read by the
port). git is a fake on PATH. These files have no symbol ids; the goldens
are the reports and the content fingerprints.

`check_world.json`, `check_pipeline.json`, `check_sync.json` and `check_analyzer.json` hold
hand-written worlds of the independent check. Each comes from the `.ts` of its name, which hands
its worlds to the recorder without the prefix.

Held-out inputs, generated after the port was written (`SB_SEED` 9001, 31337, 555, 4242 for
`drift`, `world` and `analyzer`), replay equal.

Tests of the test files: 211 have a Rust counterpart, 19 are left with the reason in
`ported-tests.txt`. Where a Rust test observes something else than the original's:

- the two "event outside every package" pipeline cases check that nothing was stored or notified,
  where the original spies on `syncPackage`;
- the mid-flush edit case makes the edit from a snapshot listener instead of a spy;
- "returns null before init" reads the provider of its own thread.

Results that are the system's own, to be looked at first on macOS: the unreadable-file case of
`analyzer_test` (as root it falls back to a link into `/proc`, Linux only), the symbolic link loop
of `check_pipeline.json`, and the `rmSync` messages of the check worlds. The tests that make
symbolic links or run the fake git need a Unix shell and Unix links.

## Not done

- Wrong-typed stored snapshot JSON behaves differently (above).
- No file watcher: the builder of the pipeline passes one.
- The `rmSync` "permission denied" message has no test (the suite runs as root).
- Not run on macOS.
- Not run against a real Strada.Core, Strada.Modules or Strada.MCP checkout.

## Await points

`ready` is a `node:fs/promises` or `glob` call that the port makes at once and then awaits.

| async function | original | port |
| --- | --- | --- |
| C# and MCP `extract` | realpath, detectVersion, glob, readFile per file | `ready`, `start(ready(..))`, `ready`, `ready` per file |
| `detectVersion` | none | a ready value, started |
| `StradaCoreExtractor.extract` | the C# `extract` | folded: one await fewer |
| `createExtractor` | `import()` | `yield_now` |
| `bootSync` | gitFallbackClone, createExtractor, extract | `start`, `start`, `start` |
| `startWatcher` | `import("chokidar")` | `yield_now` |
| flush from the debounce | `flushChain.then(flushPendingSync)` | the previous flush or one tick, then `start` |
| `flushPendingSync` | syncPackage per package | `start` per package |
| `syncPackage` | createExtractor, extract | `start`, `start` |
| `stop` | watcher.close, flushChain | `close`, the chain or one tick |
| pipeline `gitFallbackClone` | runGit | the `Task` of `exec_file` |
| `analyze` | findCSharpFiles, readFile per file, `Promise.all` of three | `start`, `ready` per file, `try_all` of three |
| `findAsmdefFiles`, `findPrefabFiles`, `findSceneFiles` | glob, readFile per file | `ready`, `ready` per file |
| `runSyncCommand` | runMultiPackageSync, stat, extract | `start`, `ready`, `start` |
| `runMultiPackageSync` | gitFallbackClone, createExtractor, extract, `import()` for Core | `start`, `start`, `start`, `yield_now` |
| `gitFallbackClone` of `sync` | mkdir | `ready` |

- End: Fri Dec 25 11:31:54 UTC 2026
