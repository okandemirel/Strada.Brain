# W3-NODE port record

- Start: Fri Dec 25 15:46:28 UTC 2026

## Files and line counts

| Original | lines |
| --- | ---: |
| src/agents/plugins/plugin-loader.ts | 282 |
| src/core/strada-mcp-lease-bridge.ts | 70 |
| src/core/strada-mcp-project-boundary.ts | 98 |
| src/core/strada-mcp-router-watch.ts | 120 |
| src/core/strada-mcp-tool-loader.ts | 1484 |
| src/core/strada-mcp-version-guard.ts | 26 |
| src/mcp/mcp-client.ts | 258 |
| total | 2338 |

| Port, rust/crates/sb-nodehost | lines |
| --- | ---: |
| src/agents/mod.rs | 1 |
| src/agents/plugins/mod.rs | 1 |
| src/agents/plugins/plugin_loader.rs | 447 |
| src/core/mod.rs | 5 |
| src/core/strada_mcp_lease_bridge.rs | 80 |
| src/core/strada_mcp_project_boundary.rs | 139 |
| src/core/strada_mcp_router_watch.rs | 212 |
| src/core/strada_mcp_tool_loader/adapter.rs | 680 |
| src/core/strada_mcp_tool_loader/availability.rs | 246 |
| src/core/strada_mcp_tool_loader/bridge.rs | 687 |
| src/core/strada_mcp_tool_loader/loader.rs | 235 |
| src/core/strada_mcp_tool_loader/mod.rs | 29 |
| src/core/strada_mcp_tool_loader/path_guard.rs | 29 |
| src/core/strada_mcp_tool_loader/registration.rs | 98 |
| src/core/strada_mcp_tool_loader/types.rs | 149 |
| src/core/strada_mcp_version_guard.rs | 64 |
| src/helper/client.rs | 480 |
| src/helper/frame.rs | 65 |
| src/helper/mod.rs | 11 |
| src/helper/plugins.rs | 242 |
| src/helper/schemas.rs | 34 |
| src/helper/strada.rs | 668 |
| src/lib.rs | 7 |
| src/mcp/mcp_client/mod.rs | 618 |
| src/mcp/mcp_client/names.rs | 52 |
| src/mcp/mcp_client/process.rs | 329 |
| src/mcp/mcp_client/result_schemas.rs | 221 |
| src/mcp/mod.rs | 1 |
| nodehost/host.mjs | 412 |
| total | 6242 |

Tests and recorders: 3567 lines of Rust, TypeScript and JavaScript, plus the two fixtures.

The port is longer than the original: the helper protocol, its Node side and the Rust side of each
in-process value are new, and SDK behaviour the original got from `@modelcontextprotocol/sdk`
(default environment, request timeout, close sequence, result schemas) is written out.

## Left out

[A17c] `__testResolveAllowedPaths` and `loadInstalledStradaMcpTools`
(strada-mcp-tool-loader.ts 298-300, 1071-1084). Proof: a search of the repository for both names
finds, beside the definitions, only strada-mcp-tool-loader.test.ts, mcp-allowed-paths.test.ts and
this unit's recorder. The ported cases go through `load_installed_strada_mcp_runtime` and the
allowed-paths function.

`reloadPlugin`, `reloadAll` and `getLoadedPlugins` (owner list) are ported as they are.

## Shape

Rust holds all state, text, ordering and policy. `nodehost/host.mjs` only evaluates live
JavaScript (imports Strada.MCP and plugins, runs their functions, and runs the SDK's Ajv validator
for a tool's `outputSchema`). Frames are a big-endian u32 length and JSON on fd 3.
`mcp::mcp_client` uses rmcp =3.16.0 over its own line transport.

## Changed outside the crate

- sb-rt `task.rs`: `Task::react` (additive).
- sb-js `zod`: `Schema::iso_datetime_offset` and the wording `Invalid ISO datetime` (additive).
- rust/Cargo.lock.

## Await points

Each async function of the original, its awaits in order, and the port's.

| Original (awaits) | Port |
| --- | --- |
| resolvePluginEntryPaths: realpath root, realpath entry (2) | resolve_entry: the same (2) |
| importPluginModule (0) | the helper's `import` future (0) |
| loadAll (0, returns the scan's promise) | load_all: awaits the started scan |
| scanPluginDirs: stat, readdir, realpath, loadPlugin (4) | scan: the same (4) |
| loadPlugin: readFile, resolvePluginEntryPaths, importPluginModule (3) | load_plugin: the same (3); a fourth `realpath` is on the refusal of a non-string entry, where the original awaits resolvePluginEntryPaths and that throws |
| reloadPlugin: loadPlugin (1) | the same (1) |
| reloadAll: loadPlugin, scanPluginDirs (2) | the same (2) |
| router watch attempt: retarget or initialize (1) | attempt: the same (1) |
| runtime start: router initialize, refresh, bridge connect, refresh (4) | start: the same (4) |
| reconnect timer: connect, refresh (2) | reconnect: the same (2) |
| dormant probe: connect, refresh (2) | dormant_probe: the same (2) |
| tryLazyReconnect: watch check, refresh, connect, refresh (4) | try_lazy_reconnect: the same (4) |
| refreshBridgeCapabilities: one of getCapabilities, ensureCapabilities, request (1 of 3) | one `capabilities()`; the helper picks the method |
| importModuleFile, importFirstAvailable, importOptionalFirstAvailable | inside the helper |
| loadInstalledStradaMcpRuntime: Promise.all of imports, runtime.start (2) | the same: one `import` request, start (2) |
| McpToolAdapter execute: tryLazyReconnect, race (2) | run and call: the same (2) |
| McpTool execute: callTool (1) | call_tool: the same (1) |
| connectMcpServer: connect race, listTools race; close on failure (3) | the same (3); a failed spawn races and awaits its own close |
| connection close: client.close (1) | the same (1) |
| connectMcpServers: allSettled (1) | all (1) |

strada-mcp-lease-bridge.ts, strada-mcp-project-boundary.ts and strada-mcp-version-guard.ts have
no async functions.

## Recorded and replayed

`rust/fixtures/sb-nodehost/record.ts`, Node 26.15.0, against a fake MCP server
(fake-mcp-server.mjs) and fixture plugins.

- cases.json: 102 cases, all equal (names, coercion, allowed paths, alternatives, adapter, MCP
  wire and results, plugins).
- heldout.json: 513 cases drawn from seed 4187 after the port was written, all equal
  (heldout.mjs).

## Differences and limits

- The batch resolver (`setToolResolver`) and the function and object members of `ToolContext` do
  not cross to the helper.
- A metadata flag that is no boolean crosses as its truthiness. Plugin manifest members that are
  missing read as falsy.
- A plugin result `content` that is no string becomes its JSON text.
- A tool `inputSchema` that is no object becomes empty (the SDK refuses such a list first).
- A server with an `outputSchema` starts the Node helper for Ajv; a connection made with no
  `OutputSchemas` skips that validation.
- A restarted helper replays the setup requests, the manager's connect among them.
- getLoggerSafe's console fallback before the logger is created is not reproduced.
- The helper's pipe is Unix only.

## Waits

Loading a real Strada.MCP checkout and a Unity Editor: not run here.
