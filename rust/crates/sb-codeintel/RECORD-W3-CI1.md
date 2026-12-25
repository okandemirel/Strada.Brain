# sb-codeintel port record, unit W3-CI1

- Start: Fri Dec 25 03:16:20 UTC 2026

## Files and line counts

| Original, under src/ | lines | Port, under rust/crates/sb-codeintel/src |
| --- | ---: | --- |
| agents/autonomy/csharp-source.ts | 185 | agents/autonomy/csharp_source.rs (242) |
| agents/dotnet-project-presence.ts | 66 | agents/dotnet_project_presence.rs (34) |
| agents/tools/unity/meta-file-utils.ts | 310 | agents/tools/unity/meta_file_utils.rs (347) |
| intelligence/code-quality.ts | 722 | intelligence/code_quality/{analyze, report, mod, rules/{mod, size, style, strada, architecture}} (951) |
| intelligence/csharp-deep-parser.ts | 1319 | intelligence/csharp_deep_parser/{mod, ast, lexer, query, parser/{mod, file, types, members, type_ref, skip}} (1488) |
| intelligence/csharp-parser.ts | 450 | intelligence/csharp_parser.rs (353) |
| intelligence/csharp-tokenizer.ts | 248 | intelligence/csharp_tokenizer.rs (393) |
| intelligence/unity-guid-resolver.ts | 424 | intelligence/unity_guid_resolver.rs (478) |
| vault/symbol-extractor/{csharp-extractor, index, markdown-extractor, typescript-extractor}.ts | 538 | vault/symbol_extractor/{csharp_extractor, index, loader, markdown_extractor, typescript_extractor, mod} (835) |

Totals: 4262 lines (3206 without blank and comment lines) became 5271 (4580). Also src/depth.rs
(the stack limit), src/read.rs (`readFile` with Node's size limits), intelligence/text.rs (string calls shared by two parsers) and the module files.

Lower crate, additive: `sb_js::to_upper_case` (rust/crates/sb-js/src/text.rs, exported in lib.rs)
and `DepthGuard::enter_costing` (rust/crates/sb-js/src/depth.rs; `enter` is a cost of 1).
rust/Cargo.lock changed with the new crate.

## Left out, with the search behind it

Searched with `grep -rnw <name> src scripts`, test files excluded.

- A16c, `NO_DOTNET_PROJECT_REASON`: named only where it is declared.
- A15a, `findGuidReferences`, `extractGuidFromContent`, `reuseOrMintGuid`: named only in their own
  files (`reuseOrMintGuid` also has no live caller there). `isUnityProject` of meta-file-utils.ts:
  no import; setup-wizard.ts has a member and locals of that name, not this function.
- A13, csharp-parser.ts: `ParsedField`, `ParsedUsing`, `extractUsings`, `extractFields` (properties
  included), `inheritsFrom`, `implementsInterface`. The one importer, rag/chunker.ts, reads
  `classes`, `structs`, `methods`, `constructors` and `namespace`. With them go the `usings` and
  `fields` members of `CSharpFileInfo` and the two calls that filled them.
  - The unit's line spans govern: they do not cover `ParsedAttribute` or `extractAttributes`, so
    attributes are ported.
  - `strip_generic_args` stays public: the original exports it, and two ported cases ask it.
  - The constructor dependency loop (lines 409-419) is ported, with the errors it raises.

## Async functions and their await points

The original's file reads, stats and directory listings are promises; the port does the call at
once and awaits a ready value, so it does not yield there.

| Function | Original awaits, in order | Port |
| --- | --- | --- |
| `CSharpSymbolExtractor.extract` | none (returns `withParsedTree`) | the future of `with_parsed_tree`, returned |
| `TypeScriptSymbolExtractor.extract` | none (returns `withParsedTree`) | the same |
| `MarkdownSymbolExtractor.extract` | none | none |
| `withParsedTree` | `loadLanguageParser` | `start(load_language_parser)` |
| `loadLanguageParser` | `getModule`, `getLang` | `start(get_module)`, `start(get_lang)` |
| `getLang` (first load of a language) | `getModule`, `Language.load` | `start(get_module)`, ready |
| `getModule` | the import and `Parser.init`, once | nothing to load |
| `analyzeProject` | `glob`, then `readFile` per file | the same two, ready |
| `extractGuid` | `readFile` | ready |
| `scanGuidReferences` | `realpath`, then per root `stat`, `scanDirectory` | the same three |
| `scanDirectory` | `readdir`; per entry `realpath`, `stat` for a link, `scanDirectory` or `readFile` | the same, in that order |
| `checkSafeToDelete` | `extractGuid`, `scanGuidReferences` | `start` of each |

The recursive walk is awaited directly (it borrows the walk's state); every read in it is ready.

## Stack limits

Recursions on outside input count with `sb_js::DepthGuard` and give Node's `RangeError` at the
depth Node 26.15.0 reached, found by bisecting: interpolation holes in `strip_cs_comments` 3485,
the C# extractor's visit 3125.

The deep parser's recursions share one stack, as in Node: 984 KiB, of which a level of class takes
328 bytes, struct 371, namespace 269, nested type reference 143, tuple 161 (alone they reach 3072,
2715, 3745, 7046 and 6258 levels). A nested namespace's members go to the outer one with
`push(...nested)`, 8 bytes each on the same stack, so about 125000 of them give the `RangeError`.

Another Node or stack size would reach other depths, and so would compiled code in the original:
near a limit (up to a fifth of it) the two can differ. The recorded cases keep away from the edge.

## Proof

- Recorded from the original with Node 26.15.0, replayed equal:
  fixtures/sb-codeintel/W3-CI1/parsers.json (2330 cases, record-parsers.ts) and fs.json (52 cases,
  record-fs.ts).
- Held out, generated after the port was written, all equal: SB_SEED 7 and 12345 for the parsers
  (11742 cases each), 7 and 99 for the file system (268 each). SB_CODEINTEL_PARSERS and
  SB_CODEINTEL_FS point the replay tests at another file.
- ported-tests.txt: 196 cases of the ten test files. Eight are left out with A13 (three
  `inheritsFrom`, three `implementsInterface`, two on usings); the two on generic arguments ask
  `strip_generic_args`, the same stripping the class parse does; two belong to the framework
  extractor's unit. Where a kept case also asserted a left-out member (`usings`, `fields`), the
  other assertions stay; the 1 MB class case checks the class and its line instead of the fields.

## Notes for later units and other systems

- Symbol and edge ids are `String`, as sb-contracts declares them: half a surrogate pair in a name
  becomes U+FFFD there.
- `glob` returns files in the order its directory reads finish, and equal scores keep that order.
  The port gives the order of reads that finish as asked, which record-fs.ts gets with one libuv
  thread.
- The recorded case `linux-analyze-extension-case` depends on a case-sensitive glob and is skipped
  elsewhere. The unreadable-directory test returns early when run as root, as the original does.
  The tests make Unix symlinks.

- End: Fri Dec 25 05:08:33 UTC 2026
