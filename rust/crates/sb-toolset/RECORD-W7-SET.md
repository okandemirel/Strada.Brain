- Start: Sat Dec 26 03:10:21 UTC 2026

# W7-SET: the built-in catalogue and registry

## Files and lines

`src/core/tool-registry.ts` (1129 lines) is ported as `sb_toolset::core::tool_registry`:

| Port, src/core/tool_registry | lines | holds |
| --- | ---: | --- |
| mod.rs | 18 | exports |
| host.rs | 82 | what the original reaches by `import` and through the process |
| registry.rs | 653 | constructor, initialize, register, registerOrUpdate, unregister, get, has, count, execute, waitForRegistrations, clear, shutdown, the `ToolCatalog` impl |
| builtin_catalog.rs | 492 | registerBuiltinTools, isDotnetCliAvailable |
| policy.rs | 84 | classifyRuntimeToolMetadata, getMetadata, getMetadataMap, getAvailableToolNames |
| sources.rs | 86 | getAllTools, getToolInventory, getStradaMcpRuntimeStatus, getStradaMcpLoadFailure, tryStradaMcpReconnect |

The line counts include comments and two unit tests. The crate is not wired into the binary.

## Left out (W7-05)

The static name lists, `getToolsByCategory`, `getDangerousTools`, `getReadOnlyTools`,
`getToolNames`, `createFiltered` and the categories index with its upkeep in `unregister` and
`clear`: lines 161, 346-352, 404-413, 415-423, 425-433, 453-458, 505-518, 1073-1129.

Proof, run on this base:

- `grep -rnE "getToolsByCategory|getDangerousTools|getReadOnlyTools|createFiltered" src scripts`
  finds only the definitions, `src/core/README.md` and tests.
- `grep -rnE "getToolNames\b" src scripts` finds no call of the registry's method outside tests:
  the other hits are `AgentStatusTool`'s parameter (the registry passes it
  `getAvailableToolNames`) and `SkillPluginAdapter.getToolNames`.
- `grep -rnE "\b(FileTools|SearchTools|StradaTools|GitTools|DotnetTools|ShellTools|IntrospectionTools)\b" src scripts`
  finds only the definitions and the README.

Seven cases of `tool-registry.test.ts` exercise nothing but these and are not ported;
`fixtures/sb-toolset/W7-SET/ported-tests.txt` names them and the cases that were re-pointed.

## Await points

| async function | original | port |
| --- | --- | --- |
| initialize | `await import` (207), `await load…` (208), `await loadAll()` (276) | `yield_now`, `start(load).await`, `load_all().await`, the same order; the first two sit in `load_strada_mcp`, the `try` block |
| execute | none; returns `tool.execute(…)` | `tool.execute(…).await` as the tail |
| waitForRegistrations | `await Promise.allSettled` | each queued task awaited in turn, then one `yield_now` |
| tryStradaMcpReconnect | one `await` | `try_lazy_reconnect(..).await`, or `yield_now` with no runtime |
| browser registration | `await import` | `yield_now` |
| speech registration | `await import` | `yield_now` |
| ToolCatalog::execute | (trait glue) | forwards to `execute` |

Measured in the original under tsx and under a tsc build, cold and warm: the browser and speech
tools register before the Strada.MCP and plugin tools. The port keeps that order.

## Changes in lower crates (additive)

- sb-contracts `agents/tools/tool_interface.rs`: `ITool::read_only_undeclared()`, default
  `false`; `NamespacedTool` forwards it. It says that a tool has metadata without a boolean
  `isReadOnly`, which the typed metadata cannot express.
- sb-nodehost `helper/plugins.rs`: sets that flag for plugin tools.
- sb-nodehost `core/strada_mcp_tool_loader/types.rs`: `McpRawTool::set_tool_resolver`, default
  `Ok(false)`, and the `ToolResolver` trait.

## Where the port differs, or cannot follow

- `setToolResolver` does not reach a tool that runs in the Node helper: the helper protocol has
  no request from Node back into Rust. The registry offers its resolver and logs the debug line
  for a tool that accepts it, but the helper's tools do not, so their `batch_execute` runs
  Strada.MCP's own tools. No test covers a tool that accepts it.
- A deferred registration that fails is an unhandled rejection when nothing has called
  `waitForRegistrations` by the next turn of the loop; the original's rule is the runtime's own.
- The closures given to `AgentStatusTool` hold the registry weakly, to avoid a cycle.
- `isDotnetCliAvailable` sends SIGTERM through `libc` on unix.

## Proof

- `fixtures/sb-toolset/W7-SET/record.ts` records 93 cases from the original (Node 26.15.0):
  32 configurations of the registry, 60 random call sequences and the tool definitions (names,
  order, descriptions, schemas, metadata, byte for byte). `tests/replay_test.rs` replays them.
- Held out after the port: the recorder run again with `SB_SEED=7919` and `SB_SEED=424242`,
  replayed with `SB_CASES`; all cases equal.
- The 56 cases of the four test files: 49 ported by name, 7 left out as above.
- Not run on macOS.
