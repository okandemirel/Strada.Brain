- Start: Fri Dec 25 11:39:17 UTC 2026

Port record of unit W7-EXT1: skills, the trust store and the plugin registry, into `sb_extensions`.

## Files

| Original (`src/`) | Lines | Rust (`src/` of this crate) | Lines |
|---|---|---|---|
| skills/frontmatter-parser.ts | 154 | skills/frontmatter_parser.rs | 171 |
| skills/project-files.ts | 241 | skills/project_files.rs | 341 |
| skills/skill-config.ts | 113 | skills/skill_config.rs | 281 |
| skills/skill-entry-point.ts | 41 | skills/skill_entry_point.rs | 49 |
| skills/skill-env-injector.ts | 95 | skills/skill_env_injector.rs | 93 |
| skills/skill-gating.ts | 157 | skills/skill_gating.rs | 292 |
| skills/skill-import-scan.ts | 433 | skills/skill_import_scan.rs | 777 |
| skills/skill-installer.ts | 133 | skills/skill_installer.rs | 144 |
| skills/skill-loader.ts | 290 | skills/skill_loader.rs | 303 |
| skills/skill-manager.ts | 653 | skills/skill_manager.rs, manager/{shadowing,admission,deps,lifecycle}.rs, manifest.rs | 1252 |
| skills/skill-pin.ts | 121 | skills/skill_pin.rs | 153 |
| skills/skill-registry-client.ts | 134 | skills/skill_registry_client.rs | 231 |
| skills/skill-trust.ts | 826 | skills/skill_trust.rs, trust/{store,identity,scan,policy,approval}.rs | 1056 |
| plugins/registry.ts | 494 (file and notes) | plugins/registry.rs, plugins/console.rs | 532 |
| plugins/README.md | | module docs of plugins/mod.rs | |

Also `env.rs`, `error.rs` and `skills/mod.rs` (what reaches the world).

## Left out

`PluginRegistry`: `unregister`, `get`, `has`, `size`, `getByCapability`, `resolveDependencies`,
`clear`, `topologicalSort` (src/plugins/registry.ts lines 131-161, 163-168, 177-182, 201-206,
208-219, 221-250, 332-340, 361-373). Proof: `grep -n "registry\." src/skills/skill-manager.ts` shows
`register`, `initializeAll`, `isInitialized`, `getInitializationError`, `getAll`, `disposeAll` and
nothing else; skill-manager is the only importer outside tests. `partitionByDependencies` stays.

## Seams

What the original takes from the process is passed in, so that tests set it and the product build
has no switches:

- `process.env`: `env::ProcessEnv`, the overlay children get through `env::EnvHost`. A change the
  injector makes is seen by this crate and its children, not by the OS environment of the process:
  a later unit that reads a skill's variables has to read this value.
- `import()` of a tool module: `skill_loader::ToolModuleImporter`. No product implementation:
  `sb-nodehost` is not on the base, so no tool module loads until a later unit gives one.
- `fetch`: `skill_registry_client::RegistryFetch`. No HTTP client is given here
  (`sb-net` is not among this unit's dependencies): a later unit gives one.
- the package's `bundled` folder: `LoaderWorld::bundled_dir`.
- the tool registry: `ToolRegistrar` and `ToolRemover`.
- the manager's collaborators: `SkillCollaborators`.

## Changes to lower crates

`sb-js`, additive: `jsre::set_thread_interrupt` (shared with W6-TOOL1) lets a thread be told to give up a match;
`jsre/vm.rs` looks at the flag every 1024 backtracks and then fails the match as an overflow does.
Without the call nothing changes. The line search of `project-files.ts` needs it where the original
terminates its worker.

## Threads

`search_lines_in_worker` runs on a `std::thread` of its own, as the original runs a worker; its
timer and its answer are settled on the logic thread.

## Await points

Counted as points where other work can run: an `await` of the crate's or a collaborator's async
function is `start(f()).await` (or a collaborator's `Task`), an `await` of `fs/promises` is a ready
value, which gives up no turn.

| Function | Original | Port |
|---|---|---|
| readSkillConfig | readIfPresent | start(read_if_present) |
| writeSkillConfig | mkdir, writeFile, rename; unlink on failure | ready(make_dirs), ready(write_text), ready(rename); ready(remove_file) on failure |
| setSkillEnabled | readSkillConfig, writeSkillConfig | start(read_skill_config), start(write_skill_config) |
| readCurrentGitSha | execFile | the exec task |
| writePin, readPin | writeFile; readFile | ready(write_text); ready(read_text) |
| recordPinnedCommit | readCurrentGitSha; writePin if a sha | start(read_current_git_sha); start(write_pin) if a sha |
| describePinDrift | readPin, readCurrentGitSha | start(read_pin), start(read_current_git_sha) |
| installSkillFromRepo | git --version; stat; git clone; rm on failure; stat SKILL.md; rm on failure; recordPinnedCommit; setSkillEnabled; rm on failure | exec task; ready(stat); exec task; ready(remove_all); ready(stat); ready(remove_all); start(record_pinned_commit); start(set_skill_enabled); ready(remove_all) |
| fetchRegistry | readCache; fetch; response.json; writeCache | start(read_cache); the fetch task; (body already held); start(write_cache) |
| readCache | Promise.all of readFile, stat | one ready of both |
| writeCache | mkdir, writeFile | ready(make_dirs), ready(write_text) |
| discoverSkills | per dir stat, readdir; per skill lstat (stat for a link), readFile | the same calls, each ready |
| loadSkillTools | resolveEntryPoint; describePinDrift (workspace); import | start(resolve_entry_point); start(describe_pin_drift); the importer task |
| resolveEntryPoint | readdir, stat | ready(read_dir_sorted), ready(metadata) |
| checkGates | Promise.all of one `which` per binary | try_all of one started task per binary |
| initializeAll | the running promise; or doInitializeAll | the running task, then two yield_now (the ticks an async function takes to hand on an awaited promise); or start(do_initialize_all) |
| doInitializeAll | initialize per plugin, in order | the initialize task per plugin, in order |
| disposeAll | dispose per plugin, in order | the dispose task per plugin, in order |
| loadAll | readSkillConfig; discoverSkills; resolveShadowedSkills; per skill checkGates, assessWorkspaceSkillTrust, withheldInjectReason; per ordered name loadSkillTools; initializeAll | read_config; discover; start(resolve_shadowed_skills); per skill check_gates, start(assess), start(withheld_inject_reason); load_tools per name; start(initialize_all). The per-skill part is a plain .await of an inline function, which takes no turn of its own |
| loadSingle | readFile; readSkillConfig; checkGates; assessWorkspaceSkillTrust; withheldInjectReason; loadSkillTools | ready(read_text); read_config; check_gates; start(assess); start(withheld_inject_reason); load_tools |
| dispose (manager) | registry.disposeAll | start(dispose_all) |
| resolveShadowedSkills | assessWorkspaceSkillTrust per shadowing name | start(assess) per shadowing name |
| withheldInjectReason | assessWorkspaceSkillInjection | start(assess_workspace_skill_injection) |
| projectIdentity, skillKey | realpath | ready(real) |
| scanSkillContent | walk; per directory readdir, per child walk; per file open, read in pieces, close | start(walk); ready(read_dir_sorted), start(walk) per child; ready open, ready per piece, ready close |
| hashSkillContent | scanSkillContent | start(scan_skill_content) |
| assessWorkspaceSkillTrust, assessWorkspaceSkillInjection | scanSkillContent; projectIdentity; skillKey | start(scan), start(project_identity), start(skill_key) |
| approveWorkspaceSkill | scan; declaresInjectAlways; recordBodyOnlyApproval or recordApproval | start(scan), start(declares_inject_always), start(record_body_only_approval) or start(record_approval) |
| approveWorkspaceSkillInjection | scan; declaresInjectAlways; recordBodyOnlyApproval | start(scan), start(declares_inject_always), start(record_body_only_approval) |
| recordApproval, revokeWorkspaceSkill | projectIdentity, skillKey | start(project_identity), start(skill_key) |
| resolveProjectPath | validatePath | start(validate_path) |
| walkProjectFiles | opendir per directory; one await per entry | ready(read_dir); ready per entry |
| readRegularFile | openNoFollow, stat, read in pieces, close | start(open_no_follow), ready(metadata), ready(read), ready close |
| searchLinesInWorker | a promise of the worker message or the timer | a task settled by the thread answer or the timer |

## Proof

- `tests/replay.rs`: `fixtures/sb-extensions/W7-EXT1/cases.json` (1783 cases recorded from the
  original: pure functions, gates, configuration files and whole worlds with their order of
  registrar calls, log lines and git commands) and `heldout.json` (1766 cases of seed 7919, drawn
  after the port was written). Recorded with Node 26.15.0.
- `checker.json` (113 cases, script `checker.ts`), from the independent check of the port: inherited
  names as variables and config path steps, odd names and lists in `skills.json`, lone surrogates and
  words of millions of characters in the import scan, shared reasons of dependency cycles, hot-loaded
  names that are no text, variables the system refuses, pins with odd stamps, trust tables of another
  shape, and the console lines of a registry without a logger. Every repair of the check has a case
  here that fails without it.
- `tests/trust_interop_test.rs`: `trusted-skills.db` and the content hash, original and port, both ways.
- `fixtures/sb-extensions/W7-EXT1/ported-tests.txt`: the original's test cases by name.
- The replay found one difference, since repaired: a name found twice moved to the end of the
  discovery order, which changed the order tools were registered in.
- `fixtures/sb-extensions/W7-EXT1/checker.json` (113 cases, script `checker.ts`): an independent
  check with inputs of its own. It repaired twelve differences, in `skills.json` shapes, the env
  and config gates, the process env, the import scan, the manager's dependency reasons and hot load,
  pins, the legacy trust import, the registry's console lines and `Cargo.toml`.
- Not checked: the order of concurrent `loadAll`, `loadSingle` and `initializeAll` calls (read
  only), FIFOs, file names that are not UTF-8, the line search's timeout, and macOS itself.

## Platform

`tests/skill_pin_git_test.rs` runs the system's git on local repositories (init, commit, clone, a
refused pull) and asserts git's own words; its three cases are the system-dependent ones.

The replay worlds use symbolic links, `chmod` and `/bin/sh` stand-ins for `git` and `which`; no
case depends on a file system that tells names apart by case.

## Ported cases checked by a stand-in

- app-home-state: `unityLinkFilePath` (W7-UNI3) and `stradaGitCacheRoot` (W3-CI2) are not ported;
  what the 2nd and 4th cases say about them runs against a trait in the test and closes with those
  units.
- skill-shadowing: `selectSkillKnowledge` (W5-LRN2) is a stand-in in the two `inject: always` cases.
- plugins/registry: `resolveDependencies` is left out, so its case runs `partitionByDependencies`.
- skill-installer, skill-gating: `git` and the command runner are stand-ins (a script or a `Host`).
- skill-config, installer, loader, registry-client: where the original fakes EACCES or EPERM, a
  directory at the path gives EISDIR, which fails for root too.
- skill-loader and the manager: `import()` is a stand-in; bundled tools come from the recording.
- skill-manager: the app config is compared by value, not by identity; "waited on nothing" is read
  from the virtual clock and `Host::kill`.
- root-readme-contract: the auto-update variable names come from `sb-config`'s `ENV_NAMES`.

The port of the cases added `code()` to database errors (`SkillError::Db`), as better-sqlite3's
errors have one, and `sb-config` as a dev-dependency.

## Known differences

Not ported as the original has it:

- A trust row whose columns another program filled with a type of its own (a BLOB as the hash, a text
  as the file count) is listed as an empty text or no count; verdicts are the same.
- `skills.json` giving a variable an object with a `toString` of its own: both throw; the original
  keeps that value among the variable's overlays, the port does not.
- V8 gives up a word of more than about 1.1 million `\u0061` escapes; the scan here reads it.
- A console line with more than six capabilities is laid out by UTF-16 units, not by the width of wide
  characters.
- Error texts hold U+FFFD where the original's string holds a lone surrogate.

## Gates

On commit 743dda7 (`feat/rust-port` at 97e1df2 merged), Linux, Node 26.15.0 after `npm ci`:
`cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings` clean,
`cargo test --workspace` 4862 passed, 0 failed, 4 ignored; `src/tests/provider-key-literals.test.ts`
3 passed.

- Run on macOS afterwards: one case holds the system's own order of a folder's names there (`cases.macos.json`, recorded with the original); all others are the same.
- End: Fri Dec 25 13:55:00 UTC 2026
