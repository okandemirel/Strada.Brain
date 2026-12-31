# W11-FIX1: the test data and test code of the port, made small

- Start: Thu Dec 31 04:54:08 UTC 2026

## Part 1: recorded cases are stored compressed

- A `.json` under `rust/fixtures` over 100 KB (102,400 bytes) lies there as `<name>.json.zst`
  (zstd level 19). 334 files are packed. Smaller ones, and the `.txt` and `.db` files over the
  limit, are unchanged.
- One command: `node rust/crates/sb-replay/node/pack.mjs` brings every fixture into its form
  (run it again after another unit adds fixtures), `--unpack <file>` writes one file's text to
  stdout, `--list` gives hash and case count of every file's unpacked bytes. Node is the only
  packer; Rust only reads.
- `sb_replay::load`, `load_here` and the new `read`, `read_to_string`, `exists`, `list` and
  `fixture_str!` find either form. Both forms at once is an error. `load_here` now also looks for
  `<name>.windows.json` on Windows (there is none yet).
- The decompressor is behind the `fixtures` feature of `sb-replay`. The two normal dependents
  (`sb-app` test-hooks, `sb-devtools`) take the crate without it.
- Readers changed: the `include_str!` and `fs::read` sites of fixtures, every `.exists()` on a
  held-out fixture (it would have skipped the cases without a word), one folder scan
  (`sb-app/tests/w10_set2_replay.rs`), and the recorder scripts that read a sibling `.json`.
  `W9-CAMT3/record-held-out.ts` patched `fs.readFileSync` to hand W9-CAM3's recorder its own
  scenarios; it now passes the path in `globalThis.cam3Scenarios`.
- `provider-key-literals` and `universality` read `.zst` files through
  `src/tests/helpers/publishable-files.ts`; a made-up key in a packed file is found. A Node
  without zstd (older than 22.15) fails these two guards instead of passing unseen.
  `no-tracked-secrets` already leaves `/fixtures/` out. The xtask gates read no fixture
  themselves: they run the detectors above.
- `.gitattributes`: `*.json.zst binary`.
- No case was recorded again: the committed bytes were packed as they were, so the replay under
  load does not apply.

### Sizes

| | before | after |
|---|---|---|
| `rust/fixtures`, bytes in files | 631,098,509 | 37,411,645 |
| `rust/fixtures`, `du -sh` | 605 MB | 39 MB |

The history of the port branch still holds the unpacked files. They reach the main branch only if
it is merged with that history; a squash merge does not carry them.

### Cases before and after

`W11-FIX1-fixtures.txt` holds, for all 1,118 files before the change, the sha256 of the bytes,
the case count and the path (474,531 cases in 402 files that have a `cases` array).
`pack.mjs --list` after the change differs only in the recorder scripts edited above; every
`.json` line is the same.
