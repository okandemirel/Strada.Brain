# W6-TOOL2, git and self-report tools

## Files and line counts

Originals under `src/agents/tools`, ports under `rust/crates/sb-tools/src/agents/tools`.

| Original | Lines | Port | Lines |
| --- | ---: | --- | ---: |
| git-tools.ts | 790 | git_tools.rs (re-exports) | 6 |
| | | git/mod.rs | 14 |
| | | git/runner.rs | 145 |
| | | git/args.rs | 35 |
| | | git/policy.rs | 110 |
| | | git/inspect.rs | 307 |
| | | git/commit.rs | 224 |
| | | git/remote_branch.rs | 281 |
| | | git/stash.rs | 223 |
| agent-status.ts | 164 | agent_status.rs | 254 |
| learning-stats.ts | 109 | learning_stats.rs | 171 |
| introspection-helpers.ts | 69 | introspection_helpers.rs | 83 |
| personality-context.ts | 48 | personality_context.rs | 52 |
| switch-personality.ts | 75 | switch_personality.rs | 114 |
| create-personality.ts | 185 | create_personality.rs | 270 |

## Left out

`resetToolRateLimit`: `grep -rnw resetToolRateLimit src` finds its definition in
`introspection-helpers.ts` and an import and a call in `agent-status.test.ts`, nothing else.
The seam in its place is `reset_rate_limits` (test-hooks).

## Proof

- `tests/w6t2_git_report_replay.rs`: 339 recorded cases and 1270 held-out (seeded) cases from
  `rust/fixtures/sb-tools/W6-TOOL2/git-report/` replay equal.
- Counterparts: `ported-tests.txt` in that folder. They run on the machine's git, on local
  repositories only.
- `w6t2_git_tools_test::runs_repository_hooks_without_this_process_s_secrets` is unix only
  (it needs an executable hook).

## Lower-crate changes (additive)

- `sb-contracts` `tool_core_interface.rs`: `ToolContext::soul_loader` and
  `user_profile_store`; traits `SoulLoaderLike`, `SoulLoaderWithPersistence`,
  `UserProfileStoreLike`. A loader with only `get_profiles` returns `None` from
  `persistence`. No struct literal in the workspace needed a change.
- `sb-memory` `user_profile_store.rs`: `impl UserProfileStoreLike for UserProfileStore`.
- `sb-tools` `Cargo.toml`: dependency `sha2`, dev-dependency `sb-sqlite`.

`SoulLoader` itself belongs to W6-PRM. The tests stand it in behind the trait
(`persona-flow` keeps its profiles as files); the user profile store there is the real one.

## Test seams

- `with_host(Rc<dyn Host>)` on each git tool: the process host.
- `set_introspection_clock`, `reset_rate_limits` (test-hooks): the process-wide limiter and the
  time it reads.
- The collaborators of `AgentStatusTool` and `LearningStatsTool` are passed in:
  `SnapshotSource` (implemented for `MetricsCollector`), `LearningStatsSource`
  (`LearningStorage`), `AggregationSource` (`MetricsStorage`).

## Differences forced by lower crates' types

- `AppError::message` is a `String`: a lone surrogate in a message a collaborator throws
  becomes U+FFFD. The held-out generator puts `?` there.
- `IdentityState::agent_name` is a `String`: the same for a lone surrogate in the name.
- `LearningStats` fields are `f64`: a source cannot omit one. The original prints `undefined`
  for a field its source omits, as the mock of `learning-stats.test.ts` does for some.
- An `Error` passed as log metadata carries no stack.
- Where the original starts the staged diff and the untracked listing together, the order of
  their two log lines is made canonical by the recorder (`git-world.ts`, `ordered`).

## Await points

`return promise` in an async function of the original is `start(..).await` here: the same one
await point, not an added one. A function that is not async and returns a promise returns the
future.

| Function | Original | Port |
| --- | --- | --- |
| runGit | runProcess | the same |
| top level of the repository | runGit | the same |
| diffNames | none (returns runGit's promise) | returns the future |
| notACommitRange | runGit, runGit (conditional) | the same |
| GitStatusTool | runGit | the same |
| GitDiffTool | notACommitRange, top level, diffNames, diffNames (recheck), runGit | the same |
| GitLogTool | runGit | the same |
| GitCommitTool | top level, all[diffNames, ls-files], check-ignore, add, diffNames (index), reset, diff --quiet, commit | the same |
| listBranches | runGit | the same |
| GitBranchListTool | returns listBranches' promise | the same |
| GitBranchTool | list: returns listBranches' promise; create: runGit; checkout: runGit | the same |
| GitPushTool | check-ref-format, remote, push | the same |
| readStash | top level, runGit | the same |
| GitStashTool | push: readStash, runGit, readStash; pop, drop: readStash, runGit; list: readStash | the same |
| AgentStatusTool, LearningStatsTool, SwitchPersonalityTool | none | none |
| CreatePersonalityTool | saveProfile, getProfileContent | the same |
