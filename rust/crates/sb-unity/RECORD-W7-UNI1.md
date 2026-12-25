# sb-unity port record, unit W7-UNI1

- Start: Fri Dec 25 12:58:36 UTC 2026

## Files

| Original, src/ | lines | Port, rust/crates/sb-unity/src/agents/ |
| --- | ---: | --- |
| tools/strada/analyze-project.ts | 44 | tools/strada/analyze_project.rs |
| tools/strada/component-create.ts | 168 | tools/strada/component_create.rs |
| tools/strada/generated-file.ts | 52 | tools/strada/generated_file.rs |
| tools/strada/mediator-create.ts | 171 | tools/strada/mediator_create.rs |
| tools/strada/module-create.ts | 821 | tools/strada/module_create/{tool,framework,sources,placement,builtin_templates,report}.rs |
| tools/strada/module-folders.ts | 317 | tools/strada/module_folders.rs |
| tools/strada/module-templates.ts | 974 | tools/strada/{csharp_subset/{lexer,syntax,eval},module_templates}.rs |
| tools/strada/system-create.ts | 487 | tools/strada/system_create.rs |
| style/style-analysis.ts | 198 | style/style_analysis.rs |
| style/style-profile.ts | 150 | style/style_profile.rs |
| tools/strada/core-declaration-fixture.ts | 232 | test data only: tests/data/*.cs.txt, tests/common/core.rs |
| tools/strada/core-templates-fixture.ts | 466 | test data only: tests/data/core-templates.cs.txt |

Also in the port: tools/strada/input.rs (JavaScript coercions and messages the tools share),
namespaces.rs (the parts of STRADA_API the tools read), texts/ (descriptions and input schemas,
byte for byte from a recording). The .cs.txt test data was written by running the two fixture
modules, not copied by hand.

In lines: the originals without the two fixtures are 3382, 2697 without blank and comment
lines. The port's src/ is 5932, 5188 without blank and comment lines; the C# subset reader
(2096) and the spelled-out JavaScript coercions account for much of the difference.

| Port file, src/agents/ | lines |
| --- | ---: |
| style/style_analysis.rs | 297 |
| style/style_profile.rs | 274 |
| tools/strada/analyze_project.rs | 76 |
| tools/strada/component_create.rs | 246 |
| tools/strada/csharp_subset/{mod,lexer,syntax,eval}.rs | 31 + 381 + 866 + 818 |
| tools/strada/generated_file.rs | 81 |
| tools/strada/input.rs | 257 |
| tools/strada/mediator_create.rs | 223 |
| tools/strada/module_create/{mod,tool,framework,sources,placement,builtin_templates,report}.rs | 10 + 539 + 75 + 133 + 268 + 105 + 183 |
| tools/strada/module_folders.rs | 356 |
| tools/strada/module_templates.rs | 113 |
| tools/strada/namespaces.rs | 38 |
| tools/strada/system_create.rs | 543 |
| the other mod.rs files and lib.rs | 19 |

One lower crate was changed: sb-values has first_json_object split out of extract_json_object.

## Left out or folded

- readDeclaredModuleFolders and declarationPathFor (module-folders.ts 194-205). Proof:
  `grep -rnwE "readDeclaredModuleFolders|declarationPathFor" src scripts` finds their
  definitions and tests only. The tests that used them call read_module_layout.
- The JSON-object scan of style-analysis.ts extractJsonObject is the planner's one in
  sb-values, first_json_object: the scan alone, since the reply has been stripped of leaked
  reasoning once already.

## Await points

Equal in number and order.

| async function | await points, original and port |
| --- | --- |
| createGeneratedFile | mkdir; writeFileInsideRoot |
| AnalyzeProjectTool.execute | analyze; cacheAnalysis |
| Component, Mediator, System .execute | validatePath; createGeneratedFile; indexRunFileChanges |
| ModuleCreateTool.execute | validatePath; Promise.all(mkdir); readModuleSources; placeAssembly (root); placeAssembly (each test folder); placeCoreTemplates, or place for system, interface, implementation, config; indexRunFileChanges |
| placeAssembly | place |
| place | createGeneratedFile |
| placeCoreTemplates | place, per file; place (config) |
| readModuleSources | readdir; readFile, per source and asmdef |
| StyleAnalysis.analyze | import of campaign-planner; billedStreamOrChatText |

In the port, place, place_assembly, place_core_templates and the file read are awaited as plain
futures, not through start: they borrow the call's state. Nothing else of the tool runs
between them.

## Where the port is not the original's own machinery

- module-templates.ts relies on the engine's stack for deeply nested input. The port limits
  parse depth (700), chain length (4000) and evaluation depth (20000) and reports the engine's
  message there; the exact size at which the original fails depends on the machine.
  STEP_BUDGET and DEPTH_LIMIT are the original's.
  With Node 26 on Linux the port refuses some shapes earlier than the original does: from 700
  levels of blocks, generics, lambdas, conditionals and the like, or 4000 links in one chain.
- A file path holding a lone surrogate reaches the code index with U+FFFD in its place: the
  lower crates take paths as Rust strings. The file on disk is the same.
- A template error carries its message only; the replay test names RangeError and TypeError
  from the message where the original threw one.

## Proof

- Recorded with Node 26.15.0: rust/fixtures/sb-unity/W7-UNI1/record.ts, cases.json (2961
  cases), heldout.json (3900 cases, SB_SEED=918273, recorded after the port matched cases.json;
  no port change was needed for it). The recorder waits for the event loop before reading
  files or the log. The report's wall-clock stamp is masked on both sides.
- The counterpart of every original test: rust/fixtures/sb-unity/W7-UNI1/ported-tests.txt.

## Independent check

A second reader compared all ten originals on inputs of its own and repaired two differences,
each with a test: style read its reply with the leaked reasoning removed twice, and a lone
surrogate in a kept assembly's name was lost.

## Not done

- No Unity editor here: generated C# is compared as bytes; compiling it waits.
- macOS was not run.

## Gates

On the tree with origin/feat/rust-port merged, Node 26.15.0 first on PATH: cargo fmt --all
--check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace
--no-fail-fast (4986 passed, 4 ignored); npx vitest run
src/tests/provider-key-literals.test.ts (3 passed).

- End: Fri Dec 25 14:33:37 UTC 2026
