- Start: Sat Dec 26 03:10:21 UTC 2026

# W7-SET: the built-in catalogue and registry

## Files and lines

`src/core/tool-registry.ts` (1129 lines) is ported as `sb_toolset::core::tool_registry`:

| Port, src/core/tool_registry | lines | holds |
| --- | ---: | --- |
| mod.rs | 18 | exports |
| host.rs | 82 | what the original reaches by `import` and through the process |
| registry.rs | 679 | constructor, initialize, register, registerOrUpdate, unregister, get, has, count, execute, waitForRegistrations, clear, shutdown, the `ToolCatalog` impl |
| builtin_catalog.rs | 492 | registerBuiltinTools, isDotnetCliAvailable |
| policy.rs | 84 | classifyRuntimeToolMetadata, getMetadata, getMetadataMap, getAvailableToolNames |
| sources.rs | 86 | getAllTools, getToolInventory, getStradaMcpRuntimeStatus, getStradaMcpLoadFailure, tryStradaMcpReconnect |

The line counts include comments and two unit tests. The crate is not wired into the binary.

## Left out (W7-05)

The static name lists, `getToolsByCategory`, `getDangerousTools`, `getReadOnlyTools`,
`getToolNames`, `createFiltered` and the categories index with its upkeep in `unregister` and
`clear`: lines 161, 346-352, 374-382, 404-413, 415-423, 425-433, 453-458, 505-518, 599,
1073-1129.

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
| waitForRegistrations | `await Promise.allSettled` | `all(tasks).await`: as many ticks as the original's, whatever the number of tasks |
| tryStradaMcpReconnect | one `await` | `try_lazy_reconnect(..).await`, or `yield_now` with no runtime |
| browser registration | `await import` | `yield_now` |
| speech registration | `await import` | `yield_now` |
| (none: the runtime's unhandled-rejection rule) | | the watcher of `defer` awaits the task, then `set_immediate`, before it reports a failure |
| ToolCatalog::execute | (trait glue) | forwards to `execute` |

Measured in the original under tsx and under a tsc build, cold and warm: the browser and speech
tools register before the Strada.MCP and plugin tools. The port keeps that order.

## Changes in lower crates (additive)

- sb-contracts `agents/tools/tool_interface.rs`: `ITool::read_only_undeclared()`, default
  `false`; `NamespacedTool` forwards it. It says that a tool has metadata without a boolean
  `isReadOnly`, which the typed metadata cannot express.
- sb-nodehost `helper/plugins.rs`: sets that flag for plugin tools.
- sb-nodehost `core/strada_mcp_tool_loader/types.rs`: `McpRawTool::set_tool_resolver`, default
  `Ok(false)`, and the traits `ToolResolver` and `ToolWatcher`.
- sb-nodehost `helper/brain.rs` (new), `helper/strada.rs`, `helper/client.rs` and
  `nodehost/host.mjs`: `setToolResolver` for a tool that runs in the Node helper (below).
- sb-rt `ambient.rs`: `Ambient::snapshot` and `Ambient::run` (`AsyncLocalStorage.snapshot()`).
- `fixtures/sb-nodehost/strada-mcp/lib/bootstrap.js`: a tool marked `batch`.

## The batch resolver

`get(name)` answers at once, in the helper, so the helper keeps a copy of the registry's tools by
name. The registry tells of each change when it makes it, on the one ordered pipe: what a batch
does after a change sees it. `execute` of such a tool is a request back into Rust, where the tool
of the registry runs with the context of the batch call: its data as the helper passed them, its
function and object members, signal and `AsyncLocalStorage` chain from the call itself. The
result or the error goes back. A helper that is started anew is given the tools again.

## Where the port differs, or cannot follow

- The copy a batch resolves with has a tool's `name`, `description`, `inputSchema`, `metadata`,
  `isPlugin` and `execute`, no other member. A tool that was unregistered no longer runs through
  a copy a module kept from before. A module cannot take a function member out of the context it
  passes on.
- A deferred registration that fails is an unhandled rejection when nothing has called
  `waitForRegistrations` by the next turn of the loop; the original's rule is the runtime's own.
- The closures given to `AgentStatusTool` hold the registry weakly, to avoid a cycle: a tool kept
  after its registry was dropped lists no tools.
- `isDotnetCliAvailable` sends SIGTERM through `libc` on unix.

## Proof

- `fixtures/sb-toolset/W7-SET/record.ts` records 110 cases from the original (Node 26.15.0):
  33 configurations of the registry, 60 random call sequences, the tool definitions (names,
  order, descriptions, schemas, metadata, byte for byte) and 16 "lives": several calls on one
  registry, with a second `initialize`, two at once, the introspection tools' answers, batches
  through the resolver and the ticks of `waitForRegistrations`. `tests/replay_test.rs` replays them.
- Held out after the port: the recorder run again with `SB_SEED=7919` and `SB_SEED=424242`,
  replayed with `SB_CASES`; all cases equal.
- The 56 cases of the four test files: 49 ported by name, 7 left out as above.
- `tests/batch_resolver_test.rs`: the resolver under `AsyncLocalStorage`, after a lost helper,
  after the registry is dropped, and the case of `strada-mcp-lease-bridge.test.ts` that goes
  through a registry.
- Not run on macOS.

## Independent check

Compared line by line with the original, and tested with held-out calls that are now part of the
recording (the lives and "plugins that declare oddly"). Repaired:

- `waitForRegistrations` took one tick for each registration; it takes the original's number.
- `setToolResolver` did not reach a tool in the Node helper, so a batch ran Strada.MCP's own
  tools; see "The batch resolver".
- The replay read the log by its length, which stops growing at 500 lines.

The recorder run again with `SB_SEED=31337`: all cases equal. The leave-out proofs hold, and the
seven cases that are not ported assert nothing but what is left out.

- End: Sat Dec 26 05:17:22 UTC 2026
