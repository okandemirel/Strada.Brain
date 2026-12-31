- Start: Thu Dec 31 06:47:27 UTC 2026

## Constructors

- `sb_nodehost::helper::NodeToolModuleImporter::new(helper: Helper, bundled_dir: &str, host: Rc<dyn Host>)`
  is the `ToolModuleImporter`. `bundled_dir` is `LoaderWorld::bundled_dir`; `host` runs the programs of
  the shipped skills (`gh`, `df`). The `web-search` collaborators are made here
  (`src/bundled_world.rs`, over `sb-net`). **`host.env()` must be the whole `process.env` of the
  application, `PATH` included**: the helper takes it over at each skill import and call, and plugins
  and Strada.MCP share that helper.
- `sb_nodehost::helper::NodeSttModules::new(helper: Helper)` is the `SttModules`. The two packages are
  those `import()` finds from the helper's script, so `nodehost/host.mjs` has to sit where the
  application's `node_modules` is found.

Both take the `Helper` the composition gives plugins and Strada.MCP. It starts with the first use
that needs it.

## What crosses the pipe

- Samples and audio: base64 of the raw little-endian bytes, with `f32` or `f64` for samples. Every bit
  is kept (the recorded SHA-256 of NaN, infinities, -0 and subnormals agree). One minute at 16 kHz
  (960000 `f64` samples), out of `wavefile` in the helper, to Rust and back into the pipeline: 0.66 s
  in a debug build.
- A skill's tools are read once, at the import, in the order `loadSkillTools` reads them. `execute`
  is `skillExecute`; an abort (with its reason) and a lost helper go the way of the plugins' calls.
- A `null` argument is handed to the skill's own JavaScript (`ITool::execute_null`), which answers it;
  lists and scalars are `{}`.
- A module's `console` output comes through two pipes of the helper's own, which this process copies
  to its stdout and stderr (`helper/client.rs`). This also holds for plugins and Strada.MCP.
- A helper started later imports the skills that are still held, and makes a pipeline again at its
  next run.

## Where the result differs from the original

- A tool gets the data members of the tool context and the signal. The channel, the parent run, the
  vault and the functions on the context cannot cross (as for plugins, W3-NODE).
- A `content` that is no text becomes its JSON; `isError` is its truth; `metadata` that is no object
  is dropped; a `description` that is no text reads as `""` and an `inputSchema` that is no object as
  `{}`; a declared `metadata` keeps the members the registry's type has.
- A changed environment reaches the helper with the next skill import or call; what a module writes
  to `process.env` stays in the helper. `NodeSttModules` and plugins send none of their own.
- A change a tool makes to its `input` is not seen by the caller; `process.exit` in a tool ends the
  helper only.
- A thrown value that is no `Error` is logged by the orchestrator with its text, not "Unknown error".
- A tool that resolves to nothing fails inside `execute`, so what the caller records between the
  return and its first read of the result is not recorded.
- `null` to a plugin tool is still `{}` (W3-NODE, not this unit).
- A helper's module sees no terminal (`process.stdout.isTTY` is false), and its lines are not ordered
  against this process's own.
- A numeric `message` of a thrown error becomes text.
- A tool name that holds a lone surrogate loses it, so such names can fall together.
- The declaration that stands in for metadata that throws can have an empty description where the
  original's has the prototype's text.
- Samples reach the pipeline in a buffer of their own: `byteOffset` is 0.
  The held-out cases leave out the numeric `message` and the `byteOffset`.
- `disposeLocalStt` is not ported: nothing in `src` calls it.

## Changes to lower crates

- `sb-contracts`: `ITool::load_error` (what copying a tool throws) and `ITool::execute_null`, both
  `None` unless overridden.
- `sb-speech`, **not additive**: `Transformers::set_cache_dir` returns a `Result`, so that an
  assignment that throws turns local speech off. Its implementors are `NodeTransformers` and the fake
  in `sb-speech/tests/support/mod.rs`; `local_stt_engine.rs` handles the error.
- `sb-extensions`: `load_skill_tools` returns that error where the original's loop throws; the
  `index.ts` of each shipped skill is in `bundled/`, unchanged, because the loader looks for an entry
  file before it imports. The importer never reads them.
- `sb-nodehost` now depends on `sb-extensions`, `sb-speech`, `sb-net`, `sb-security` and `base64`.

## Changes to another unit's file

`sb-agent/src/agents/orchestrator/tool_execution.rs`, five lines where a tool is called: a `null`
argument goes to `execute_null` where the tool has one. Its test is in
`sb-agent/tests/ported_agt3_null_input.rs`.

## Recording

`fixtures/sb-nodehost/W10-NODE1/`: the original is the `tsc` build (`dist/`) under plain Node, as the
product runs it. `tsx` differs for a `.ts` entry (it takes an `enum`, and words syntax errors
otherwise). The speech packages are stand-ins in a temporary `node_modules`. No recorded case
depends on the system. `heldout.json` holds the independent check's cases, from
`heldout-record.ts`; the same two replay tests run both files.

    npx tsc -p tsconfig.json --outDir dist
    node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-nodehost/W10-NODE1/record.ts \
      rust/fixtures/sb-nodehost/W10-NODE1/cases.json

## Seen in code of another unit, not changed

`sb-speech` runs `which` and FFmpeg without naming an environment, so they get the operating
system's and not the `Env` map of `sb_app`. The replay test gives its own `which` through the `Host`.

## Gates (Linux, Node 26.15.0, fake `gh`, `claude` and `codex` first on `PATH`)

Base: `origin/feat/rust-next` at `bde3a35a`, contained in the branch. Code tested at `aeb2941e`. macOS not run.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `python3 ci/shard.py 0 4` | 4360 passed, 0 failed |
| `python3 ci/shard.py 1 4` | 4216 passed, 0 failed |
| `python3 ci/shard.py 2 4` | 4919 passed; one program fails twice (below) |
| `python3 ci/shard.py 3 4` | 3797 passed, 0 failed |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

The failing program is `xtask` `fix_guarded_rewrite_test` (3 cases): this machine's git is 2.43, older
than the 2.44 they need.

Under load (30 busy loops on 4 cores) both recordings, made again from the original, equal the
committed ones apart from the clock, and the three `w10_node1_*` test programs pass.

Not covered by a test of its own: `src/bundled_world.rs`; the shipped skills through
`load_skill_tools` (the importer and the entry files are tested apart).

- End: Thu Dec 31 08:59:50 UTC 2026
