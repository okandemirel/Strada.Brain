## Area "files": acceptance files and constructs

### Files

Paths are under `rust/crates/sb-acceptance/src/campaign/`. Line counts are of the Rust files.

| Original | Port | Lines |
| --- | --- | --- |
| `acceptance-constructs.ts` (65) | `acceptance_constructs.rs` | 40 |
| `acceptance-files.ts` (2619): constants, error, re-exports | `acceptance_files.rs` | 69 |
| scanner, tokens, string writers | `acceptance_files/csharp/lexer.rs` | 636 |
| name walk, `systemAssertsRow`, `checkBodySha` | `acceptance_files/csharp/names.rs` | 384 |
| rendering, assembly plan, meta files, file set | `acceptance_files/render.rs` | 612 |
| stamps, hashes, harness faults | `acceptance_files/harness.rs` | 100 |
| the harness source | `acceptance_files/AcceptanceFixture.cs` | 551 |
| project reading, walk, input detection, assembly scan | `acceptance_files/unity_project.rs` | 442 |
| materialize, restore, remove, git exclude | `acceptance_files/store_sync.rs` | 383 |
| the lint | `acceptance_files/lint.rs` | 464 |
| foreign-namespace scan and the three readers only it uses | `acceptance_files/foreign_scan.rs` | 171 |
| public surface and the member readers it uses; harness doc | `acceptance_files/surface.rs`, `harness_api_doc.txt` | 509, 50 |

`AcceptanceFixture.cs` and `harness_api_doc.txt` were written out by node from the original's
evaluated strings, and the replay compares both byte for byte.

### Await points

None in either file or in the port: every function is synchronous.
`grep -n "^async\|async \|await " src/campaign/acceptance-files.ts src/campaign/acceptance-constructs.ts`
finds only the C# keyword list and C# text inside strings.

### Left out

`toPosix` (identity on a posix path; the port uses `sb_js::path::relative` directly) and `stripBom`
(written inline at its callers). Search: every top-level `function` and arrow `const` of the two
originals, in snake case, against every `fn` of this area's files only:

```
76 functions; without a fn of the same name: ['toPosix', 'stripBom']
```

### Placement

Some helpers sit in another submodule than the task listed, next to their only reader:

- `bracesUnderConditional`, `declaresTypeLikeName`, `identifierSpelling`: `foreign_scan.rs`, not `lint`.
- `squash`, `withoutAttributes`, `beforeInitializer`, `memberSignature`: `surface.rs`, not `lint`.
- `balanced`: `csharp/lexer.rs`, not `lint`.
- `stampCSharp`, `carriesOwnStamp`: `harness.rs`, not `render`.

### Shape differences

- Throwing functions return `Result`; `AcceptanceFilesError` shows the original's message.
- `ACCEPTANCE_FIXTURE_SOURCE` is `acceptance_fixture_source()`.
- Outside text that can hold a lone surrogate is `JsString`.
- `InputInjection::detail` is `&'static str`.
- Recursion on outside input takes a `DepthGuard`: interpolation holes 3000, the project walk and
  the foreign-file listing 4096.

### Changes to lower crates

None.

### Proof

- `cases-files.json` (1494 cases, recorded from the original by `record-files.ts`) and
  `heldout-files.json` (1470 cases, `SB_SEED=40961`) replay equal in `tests/replay_files.rs`. Tree cases hold the
  whole tree (path, mode, bytes, link target) before and after `materialize`, `restoreAcceptance`
  and `removeEphemeral`; `setEphemeralExclude` is seen through those three.
- Every `it` of the two test files: `ported-files.txt`.
- All three walks of the original sort what `readdir` returns, so no case depends on the system's
  order. The `norepo` cases need a temp folder that is in no git repository, and are their own test.
- The two ephemeral tests run the local `git` (`init`, `check-ignore`, `status`).

### Not done

No Unity editor: the C# is compared as bytes only. macOS was not run.
