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
- `import()` of a tool module: `skill_loader::ToolModuleImporter`.
- `fetch`: `skill_registry_client::RegistryFetch`. No HTTP client is given here.
- the package's `bundled` folder: `LoaderWorld::bundled_dir`.
- the tool registry: `ToolRegistrar` and `ToolRemover`.
- the manager's collaborators: `SkillCollaborators`.

## Changes to lower crates

`sb-js`, additive: `jsre::interrupt_on(Arc<AtomicBool>)` lets a thread be told to give up a match;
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
| readSkillConfig | readIfPresent | same |
| writeSkillConfig | mkdir, writeFile, rename, unlink on failure | same, all ready |
| setSkillEnabled | readSkillConfig, writeSkillConfig | same |
| readCurrentGitSha | execFile | same |
| writePin, readPin | one file call | same |
| recordPinnedCommit | readCurrentGitSha, writePin if a sha | same |
| describePinDrift | readPin, readCurrentGitSha | same |
| installSkillFromRepo | git --version, stat, git clone, rm on failure, stat, rm on failure, recordPinnedCommit, setSkillEnabled, rm on failure | same |
| fetchRegistry | readCache, fetch, response.json, writeCache | same; `json` is read from bytes already held |
| readCache, writeCache | Promise.all of two file calls; mkdir, writeFile | same, ready |
| discoverSkills | per dir stat, readdir; per skill lstat or stat, readFile | same, ready |
| loadSkillTools | resolveEntryPoint, describePinDrift (workspace), import | same |
| resolveEntryPoint | readdir, stat | same, ready |
| checkGates | Promise.all of one `which` per binary | `try_all` of one task per binary |
| initializeAll | the running promise, or doInitializeAll | same |
| doInitializeAll | initialize per plugin, in order | same |
| disposeAll | dispose per plugin, in order | same |
| loadAll | readSkillConfig, discoverSkills, resolveShadowedSkills; per skill checkGates, assessWorkspaceSkillTrust, withheldInjectReason; per ordered name loadSkillTools; initializeAll | same order. The per-skill part is a plain `.await` of an inline function, which gives up no turn of its own |
| loadSingle | readFile, readSkillConfig, checkGates, assessWorkspaceSkillTrust, withheldInjectReason, loadSkillTools | same |
| dispose (manager) | registry.disposeAll | same |
| resolveShadowedSkills | assessWorkspaceSkillTrust per shadowing name | same |
| withheldInjectReason | assessWorkspaceSkillInjection | same |
| projectIdentity, skillKey | realpath | same, ready |
| scanSkillContent | recursive walk; per directory readdir; per file open, read in pieces, close | same; a directory is one awaited `walk` |
| hashSkillContent | scanSkillContent | same |
| assessWorkspaceSkillTrust, assessWorkspaceSkillInjection | scan, projectIdentity, skillKey | same |
| approveWorkspaceSkill(Injection) | scan, declaresInjectAlways, recordBodyOnlyApproval or recordApproval | same |
| recordApproval, revokeWorkspaceSkill | projectIdentity, skillKey | same |
| resolveProjectPath | validatePath | same |
| walkProjectFiles | opendir per directory, one await per entry | same, ready |
| readRegularFile | open, stat, read, close | same |
| searchLinesInWorker | promise of the worker's message or the timer | task settled by the thread's answer or the timer |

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

The replay worlds use symbolic links, `chmod` and `/bin/sh` stand-ins for `git` and `which`; no
case depends on a file system that tells names apart by case.

## Ported cases checked by a stand-in

- app-home-state: `unityLinkFilePath` (W7-UNI3) and `stradaGitCacheRoot` (W3-CI2) are not ported;
  what the 2nd and 4th cases say about them runs against a trait in the test and closes with those
  units.
- skill-shadowing: `selectSkillKnowledge` (W5-LRN2) is a stand-in in the two `inject: always` cases.
- plugins/registry: `resolveDependencies` is left out, so its case runs `partitionByDependencies`.
  `PluginMetadata` carries no `permissions`; the two permission cases check behaviour only.
- skill-pin, skill-installer, skill-gating: `git` and the command runner are stand-ins (a script or
  a `Host`), so no case runs the system's git.
- skill-config, installer, loader, registry-client: where the original fakes EACCES or EPERM, a
  directory at the path gives EISDIR, which fails for root too.
- skill-loader and the manager: `import()` is a stand-in; bundled tools come from the recording.
- skill-manager: the app config is compared by value, not by identity; "waited on nothing" is read
  from the virtual clock and `Host::kill`.
- root-readme-contract: the auto-update variable names come from `sb-config`'s `ENV_NAMES`.

The port of the cases added `code()` to database errors (`SkillError::Db`), as better-sqlite3's
errors have one, and `sb-config` as a dev-dependency.

## Known differences

- A trust row whose columns another program filled with a type of its own (a BLOB as the hash, a text
  as the file count) is listed as an empty text or no count; verdicts are the same.
- `skills.json` giving a variable an object with a `toString` of its own: both throw, but the original
  keeps an overlay of that value, which another skill's use of the same variable can meet again.
- V8 gives up a word of more than about 1.1 million `\u0061` escapes; the scan here reads it.
- A console line with more than six capabilities is laid out by UTF-16 units, not by the width of wide
  characters.
- Error texts hold U+FFFD where the original's string holds a lone surrogate.
