# W12-REAL1: real neighbours

- Start: Sat Jan  2 11:49:32 UTC 2027

The .NET SDK and the three public checkouts, on Linux (SDK 8.0.134, Node 26.15.0) and on a GitHub
macOS runner. Checkouts, read only, at: Strada.Core 0e19ebf, Strada.Modules 9033fc7, Strada.MCP
e68e89d. The unit's own runs found no porting error. The check found one, repaired: with an empty
`LOG_LEVEL`, `strada sync` ends at the first line the extraction logs, as the original's does
(`sb-app/tests/w12_real1_sync_level.rs`, `sb-log/tests/logger_empty_level.rs`).

## Items

| id | ended | proof |
|---|---|---|
| W10-ITG2.1 | already closes when run | `LOCAL_DOTNET_TESTS=1 cargo test -p sb-app --test w10_itg2_flows file_build_flow`: 11 passed, the four real `dotnet_build` cases among them; the original's file: 11 passed. Without the variable the four still return early and show as passed, as the original's do |
| W6-TOOL2.8 | test added | `tests/w12_real1_dotnet.rs`: original and port on one xunit project (pass, fail, skip; filter; no match; broken build; `no_build` after it; Release), same text, error flags and counts. Recorded: `fixtures/sb-app/W12-REAL1/dotnet.json` |
| F63.3 | test added | `tests/w12_real1_neighbours.rs`: `strada sync` (json, text, strict, and two other packages in Core's place), same status, stdout and stderr. No user project was at hand: an invented one with the real packages in it |
| W3-CI2.6 | test added; one difference left open (list order, below) | the same test: two daemon starts (the second after an edit of Core), stored tables and framework log lines equal but for the order named below; the port's prompt section over the original's database is byte-equal. Recorded: `neighbours.json` |
| F82.3 | already closed by running | the original's `strada-core-api-fidelity.test.ts` against the checkout: 17 passed; `cargo test -p sb-unity --test strada_core_api_fidelity` with `STRADA_CORE_PATH`: 3 passed |
| F122.2 | already closed by running | the same two runs; the two texts are byte-equal (sb-prompt W6-PRM case "static") |
| M6.2 | test added; part not possible here | `the_port_serves_the_real_strada_mcp_as_the_original_does`: 113 tools registered, 22 shadowed, the same tools offered, and the same results of `batch_execute` and single calls that need no editor. Recorded: `mcp.json`. Left: see below |

## Differences that stay

- **Order of a snapshot's lists.** The original's `await glob(...)` answers in another order on every
  call (40 orders in 40 calls on Strada.Core); the port's order is fixed. There is no order of the
  original's to port. What a user sees: on a restart with nothing changed, the original stores Core
  and Strada.MCP again ("stored", "Framework Knowledge Layer synced" naming them, one more history
  row, and the uncut and cut length of the prompt section move); the port logs "skipped" and names
  nothing. The contents, as sets, are the same.
- **Where the startup notices stand in the log** against the framework sync's lines is a race in the
  original between reading files and the provider's health check (with a provider answering after
  1.5 s the original logs them in the port's order). No change.
- **After the line that ends a sync** under an empty `LOG_LEVEL`, the original's stderr goes on with Node's own stack
  traces; the port prints the message alone. Same stdout and status.

## Not possible here

M6.2 with a Unity editor: on a machine with Unity 6000.x and the `com.strada.mcp` package in an
open project, `STRADA_ENGINE=rust strada start --channel cli` with `STRADA_MCP_PATH` set, then a
`batch_execute` of `unity_*` tools that need the bridge, and the same under Node.

## How to run again

Put the three checkouts side by side in a folder `<n>` (`npm ci` in `<n>/Strada.MCP`), then from
`rust/`: `STRADA_NEIGHBOURS=<n> cargo test -p sb-app --test w12_real1_neighbours -- --ignored`.
For `w12_real1_dotnet` see its head. Both are `ignored` by default, so no run skips them quietly.

## Recordings

From the repository's root, with Node 26.15.0:

- `dotnet.json`: `node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-REAL1/dotnet.ts
  rust/fixtures/sb-app/W12-REAL1/dotnet.json`
- `neighbours.json`: `node rust/fixtures/sb-app/W12-REAL1/neighbours.mjs <n> <strada binary>
  rust/fixtures/sb-app/W12-REAL1/neighbours.json`
- `mcp.json`: `node rust/fixtures/sb-app/W12-REAL1/mcp.mjs <n>/Strada.MCP <strada binary>
  rust/fixtures/sb-app/W12-REAL1/mcp.json`

The last two do not go through `record.mjs`: they start both products as processes over real
checkouts and write what the original did. `dotnet.json` is compared with .NET SDK 8, the other two
when the checkouts are at the commits above. None is read with `load_here`: the same files held on
Linux and on macOS (on Linux also under a load of 40 on 4 cores). No case was run on Windows: none
of the items asks for it.

The two cases that need the checkouts and the SDK stay `ignored` and run on demand; nothing was
added to the repository's permanent workflows.

## Checks

- macOS (a temporary workflow of this branch, now removed): two green runs in a row on the same
  code, 53306205874 and 53317329324 (second attempt; the first got no runner). Both ran the four
  dotnet flows, both fidelity runs, and this unit's tests, the `ignored` ones among them.
  After them one test file changed: `w12_real1_neighbours.rs` now reads through `sb_replay`
  (run again on Linux: 2 passed).
- Independent check: 68 dotnet steps, 65 `strada sync` command lines, 62 MCP calls and daemon sync
  variants with inputs of its own; one porting error, repaired.
- Gates, after the merge of `feat/rust-next` (ba438516): `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` clean; `npx vitest run
  src/tests/provider-key-literals.test.ts` 4 passed; `pack.mjs` changed nothing.
- `python3 ci/shard.py <k> 4`: shard 1, 5226 passed; shard 2, 4670 passed; shard 3, 4109 passed and
  the one known program below; shard 0, not met (below).
- Known here: `xtask --test fix_guarded_rewrite_test` (3 tests, shard 3) and
  `src/tests/fix-guarded.test.ts` need git 2.44.
- **Not met here: shard 0 of 4** (4089 passed). Two programs of other units fail twice:
  `sb-app` `w10_back1` and `w10_cmp2_shadow`, with the same counts on a clean checkout of
  `feat/rust-next` and of this unit's starting commit 71ef97b1. Neither test was touched.
  - `w10_cmp2_shadow` (`timers`, 212 differences): its recording (628eeeb3) was made without the
    masks `owner-host`, `run-day` and `<the body's>`, which the shared `w10_cmp1/normal.rs` got with
    W10-CMP3 (49faa935, 7d247fee, bd9287a3); the merged branch was not recorded again. The sampled
    differences are those three. With `SB_CMP2_LIVE=1`, which runs the original beside the port,
    all 18 scenarios end "same". Left to do: record W10-CMP2 again (`SB_CMP2_RECORD=1`).
  - `w10_back1` (step 1, 20 differences: campaigns numbered 21 and 19): cause not found.

Base tested: `feat/rust-next` at ba438516.

- End: Sat Jan  2 17:20:01 UTC 2027
