// Records sb-toolset's cases from the original: what a registry holds, says and logs after
// `initialize` in each configuration, and random sequences of its calls.
import { execFileSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { classifyRuntimeToolMetadata, ToolRegistry } from "../../../../src/core/tool-registry.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { lives, scenarios, sequences } from "./scenarios.mjs";

const record = recorder("sb-toolset/W7-SET");
const temp = realpathSync(mkdtempSync(join(tmpdir(), "sb-toolset-")));
createLogger("debug", join(temp, "log"));
const here = dirname(fileURLToPath(import.meta.url));
const settled = () => new Promise((done) => setTimeout(done, 80));
const json = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const failure = (error: any) => ({ name: String(error?.name), message: String(error?.message) });

// No program of the recording machine: `which` finds nothing, `dotnet` is there when asked.
const bin = join(temp, "bin");
const dotnetBin = join(temp, "dotnet-bin");
for (const dir of [bin, dotnetBin]) mkdirSync(dir);
const script = (dir: string, name: string, body: string) => {
  writeFileSync(join(dir, name), `#!/bin/sh\n${body}\n`);
  chmodSync(join(dir, name), 0o755);
};
script(bin, "which", "exit 1");
script(bin, "npm", "exit 1");
script(dotnetBin, "dotnet", "echo 9.0.100");
if (process.platform === "win32") {
  // A program started by a bare name is an `.exe` there.
  const source = join(temp, "dotnet.rs");
  writeFileSync(source, 'fn main() { println!("9.0.100"); }\n');
  execFileSync("rustc", ["--edition", "2021", source, "-o", join(dotnetBin, "dotnet.exe")]);
}
process.env.STRADA_INSTALL_ROOT = join(temp, "none", "Strada.Brain");

let seen = new Set<unknown>(getLogRingBuffer());
/** Also as it stands in JSON and in JSON inside JSON: Windows' separator is escaped there. */
const spellings = (path: string): string[] => {
  const escaped = (s: string) => JSON.stringify(s).slice(1, -1);
  return [escaped(escaped(escaped(path))), escaped(escaped(path)), escaped(path), path];
};
const masking = (root: string) => (text: string) =>
  [
    ...spellings(root).map((s) => [s, "<root>"] as const),
    ...spellings(temp).map((s) => [s, "<temp>"] as const),
  ].reduce((out, [from, to]) => out.replaceAll(from, to), text);

function logged(mask: (text: string) => string) {
  const out = getLogRingBuffer()
    .filter((entry) => !seen.has(entry))
    .map(({ level, message, meta }) => JSON.parse(mask(JSON.stringify({ level, message, meta: meta ?? null }))));
  seen = new Set(getLogRingBuffer());
  return out;
}

const vaultRegistry = { get: () => undefined, list: () => [], resolveVaultForPath: () => undefined } as never;
const memoryManager = { getStats: () => ({ totalEntries: 7, hasAnalysisCache: true }) } as never;
const ragPipeline = {} as never;
const metricsCollector = { getSnapshot: () => { throw new Error("no snapshot"); } } as never;

/** Strada.MCP's stand-in at `pkg`, playing `mcp`. */
function install(pkg: string, mcp: any, root: string) {
  mkdirSync(dirname(pkg), { recursive: true });
  cpSync(join(here, "..", "..", "sb-nodehost", "strada-mcp"), pkg, { recursive: true });
  renameSync(join(pkg, "lib"), join(pkg, "dist"));
  writeFileSync(join(pkg, "scenario.json"), JSON.stringify(mcp).replaceAll("<root>", JSON.stringify(root).slice(1, -1)));
  writeFileSync(join(pkg, "trace"), "");
  writeFileSync(join(pkg, "package.json"), JSON.stringify({ name: "strada-mcp", type: "module", version: "9.0.0" }));
  for (const file of mcp.without ?? []) rmSync(join(pkg, file));
}

/** One description and schema per name, the same in every configuration. */
const definitions: Record<string, string> = {};

let number = 0;
// Through JSON: a member that is `undefined` is one that is not there, on both sides.
for (const [name, scenario] of Object.entries(JSON.parse(JSON.stringify(scenarios)) as Record<string, any>)) {
  await record.caseAsync(`scenario ${name}`, "scenario", scenario, async () => {
    logged((t) => t);
    const root = join(temp, `s${++number}`);
    const mask = masking(root);
    const project = join(root, "Game");
    mkdirSync(join(project, "Assets"), { recursive: true });
    const pkg = scenario.inProject ? join(project, "Packages", "Submodules", "Strada.MCP") : join(root, "mcp");
    if (scenario.mcp) install(pkg, scenario.mcp, root);
    let pluginDirs: string[] | undefined;
    if (scenario.plugins) {
      const dir = join(root, "plugins");
      if (!scenario.noFolder) {
        mkdirSync(dir);
        for (const [file, content] of Object.entries(scenario.plugins)) {
          mkdirSync(dirname(join(dir, file)), { recursive: true });
          writeFileSync(join(dir, file), content as string);
        }
      }
      pluginDirs = [dir];
    }
    process.env.PATH = scenario.dotnet ? `${bin}${delimiter}${dotnetBin}` : bin;
    if (scenario.key === undefined) delete process.env.OPENAI_API_KEY;
    else process.env.OPENAI_API_KEY = scenario.key;

    const config = {
      shellEnabled: scenario.shell ?? true,
      security: { readOnlyMode: scenario.readOnly ?? false },
      unityProjectPath: project,
      logLevel: "debug",
      strada: {
        mcpPath: scenario.mcp ? pkg : undefined,
        unityBridgePort: 7691,
        unityBridgeAutoConnect: scenario.mcp?.autoConnect ?? true,
        unityBridgeTimeout: 5_000,
        scriptExecuteEnabled: false,
        reflectionInvokeEnabled: false,
      },
    } as never;
    const notices: string[] = [];
    const options = {
      vaultRegistry: scenario.vault ? vaultRegistry : undefined,
      memoryManager: scenario.memory ? memoryManager : undefined,
      ragPipeline: scenario.rag ? ragPipeline : undefined,
      metricsCollector: scenario.metrics ? metricsCollector : undefined,
      onDegraded: (notice: string) => {
        notices.push(mask(notice));
        if (scenario.noticeThrows) throw new Error(scenario.noticeThrows);
      },
    };
    const registry = new ToolRegistry(pluginDirs);
    const stand = (tool: string) => ({ name: tool, description: "mine", inputSchema: { type: "object" }, execute: async () => ({ content: "mine" }) });
    if (scenario.preRegister) registry.register(stand(scenario.preRegister), { readOnly: true });
    let init: unknown = null;
    try {
      await registry.initialize(config, options);
    } catch (error) {
      init = failure(error);
    }
    if (scenario.twice) await registry.initialize(config, options);
    const initLogs = logged(mask);
    await registry.waitForRegistrations();
    await settled();
    const waitLogs = logged(mask);

    const tools = (registry as any).tools as Map<string, any>;
    for (const [key, tool] of tools) {
      const definition = JSON.stringify({ description: tool.description, inputSchema: tool.inputSchema });
      const own = tool.description === "mine" || tool.isPlugin ? `${name}: ${key}` : key;
      // A Strada.MCP tool is the scenario's own.
      const id = registry.getMetadata(key)?.dependencies ? `mcp: ${key}` : own;
      if (definitions[id] !== undefined && definitions[id] !== definition) throw new Error(`two definitions of ${id}`);
      definitions[id] = definition;
    }
    const list = [...tools.keys()].map((key) => {
      const tool = tools.get(key);
      const own = tool.description === "mine" || tool.isPlugin ? `${name}: ${key}` : key;
      return registry.getMetadata(key)?.dependencies ? `mcp: ${key}` : own;
    });

    const calls: unknown[] = [];
    const context = { projectPath: project, workingDirectory: project, readOnly: false } as never;
    for (const [tool, input] of [["nothing_here", {}], ["file_write", { path: "x", content: "y" }], ["dotnet_build", {}], ["agent_status", {}]] as const) {
      if (tool === "file_write" && !scenario.readOnly) continue;
      if (tool === "dotnet_build" && !scenario.readOnly) continue;
      if (tool === "agent_status" && !(scenario.metrics && !scenario.readOnly)) continue;
      try {
        const result = await registry.execute(tool, input, context);
        calls.push([tool, result.content, result.isError ?? null]);
      } catch (error) {
        calls.push([tool, failure(error)]);
      }
    }
    const reconnect = await registry.tryStradaMcpReconnect().catch(failure);
    let status: unknown;
    try {
      status = JSON.parse(mask(JSON.stringify(registry.getStradaMcpRuntimeStatus())));
    } catch (error) {
      status = failure(error);
    }
    const out = {
      init,
      list,
      count: registry.count,
      available: registry.getAvailableToolNames(),
      metadata: mask(JSON.stringify([...registry.getMetadataMap()].map(([, value]) => value))),
      inventory: mask(JSON.stringify(registry.getToolInventory())),
      notices,
      loadFailure: JSON.parse(mask(JSON.stringify(registry.getStradaMcpLoadFailure()))),
      initLogs,
      waitLogs,
      calls,
      reconnect,
      status,
    };
    logged(mask);
    registry.clear();
    const cleared = { count: registry.count, has: registry.has("file_read"), status: json(registry.getStradaMcpRuntimeStatus()), failure: JSON.parse(mask(JSON.stringify(registry.getStradaMcpLoadFailure()))) };
    return { ...out, cleared };
  });
}

record.case("definitions", "definitions", null, () => definitions);

process.env.PATH = bin;
for (const [name, sequence] of Object.entries(sequences(random(Number(process.env.SB_SEED ?? 1)), 60))) {
  await record.caseAsync(name, "sequence", sequence, async () => {
    const registry = new ToolRegistry();
    if (sequence.readOnly) (registry as any).readOnlyMode = true;
    const out: unknown[] = [];
    let made = 0;
    for (const [op, tool, ...rest] of sequence.steps as any[]) {
      const mock = () => {
        const n = ++made;
        return { name: tool, description: `${tool} ${n}`, inputSchema: { type: "object", properties: {} }, execute: async () => ({ content: `${tool} ran ${n}` }) };
      };
      try {
        if (op === "register") registry.register(mock(), rest[0] ?? undefined), out.push("ok");
        else if (op === "registerOrUpdate") registry.registerOrUpdate(mock(), rest[0] ?? undefined), out.push("ok");
        else if (op === "unregister") out.push(registry.unregister(tool));
        else if (op === "execute") {
          const result = await registry.execute(tool, {}, {} as never);
          out.push([result.content, result.isError ?? null]);
        } else if (op === "inventory") out.push(JSON.stringify([registry.getToolInventory(), [...registry.getMetadataMap().values()], registry.count, registry.has("a"), registry.get("a")?.description ?? null]));
        else if (op === "available") out.push(registry.getAvailableToolNames());
        else if (op === "clear") registry.clear(), out.push("ok");
        else {
          const [declared, parameters, category] = rest as [any, string[], any];
          const probe = { ...mock(), inputSchema: { type: "object", properties: Object.fromEntries(parameters.map((p) => [p, {}])) }, ...(declared === null ? {} : { metadata: declared }) };
          out.push(JSON.stringify(classifyRuntimeToolMetadata(probe as never, category)));
        }
      } catch (error) {
        out.push(failure(error));
      }
    }
    return out;
  });
}

const snapshot = { uptime: 185_000, totalMessages: 12, activeSessions: 2, readOnlyMode: true };
const identity = { agentName: "Ada", bootCount: 4, cumulativeUptimeMs: 7_260_000, firstBootTs: 1_700_000_000_000, totalMessages: 31, totalTasks: 5 };
const daemon = { running: true, intervalMs: 45_000, triggerCount: 3, lastTick: new Date(1_700_000_100_000), budgetUsage: { usedUsd: 1.5, limitUsd: 6, pct: 0.25 } };
const learned = { instinctCount: 9, activeInstinctCount: 8, runtimeArtifactCount: 7, activeRuntimeArtifactCount: 6, trajectoryCount: 5, errorPatternCount: 4, observationCount: 3, unprocessedObservationCount: 2 };
const aggregation = { totalTasks: 8, successCount: 6, failureCount: 1, partialCount: 1, completionRate: 0.75, avgIterations: 3, avgToolCalls: 11, instinctReusePct: 50 };
for (const [name, life] of Object.entries(JSON.parse(JSON.stringify(lives)) as Record<string, any>)) {
  await record.caseAsync(`life ${name}`, "life", life, async () => {
    logged((t) => t);
    const root = join(temp, `l${++number}`);
    const mask = masking(root);
    const project = join(root, "Game");
    mkdirSync(join(project, "Assets"), { recursive: true });
    for (const [at, mcp] of Object.entries(life.mcps ?? {})) install(join(root, at), mcp, root);
    process.env.PATH = life.dotnet ? `${bin}${delimiter}${dotnetBin}` : bin;
    if (life.key === undefined) delete process.env.OPENAI_API_KEY;
    else process.env.OPENAI_API_KEY = life.key;
    const registry = new ToolRegistry();
    const notices: string[] = [];
    const initialize = (on: any) =>
      registry
        .initialize(
          {
            shellEnabled: on.shell ?? true,
            security: { readOnlyMode: on.readOnly ?? false },
            unityProjectPath: project,
            logLevel: "debug",
            strada: {
              mcpPath: on.mcp ? join(root, on.mcp) : undefined,
              unityBridgePort: 7691,
              unityBridgeAutoConnect: false,
              unityBridgeTimeout: 5_000,
              scriptExecuteEnabled: false,
              reflectionInvokeEnabled: false,
            },
          } as never,
          {
            vaultRegistry: on.vault ? vaultRegistry : undefined,
            memoryManager: on.memory ? memoryManager : undefined,
            ragPipeline: on.rag ? ragPipeline : undefined,
            metricsCollector: on.metrics ? ({ getSnapshot: () => snapshot } as never) : undefined,
            learningStorage: on.stores || on.learning ? ({ getStats: () => learned } as never) : undefined,
            metricsStorage: on.stores || on.stored ? ({ getAggregation: () => aggregation } as never) : undefined,
            getIdentityState: on.identity ? () => identity as never : undefined,
            getDaemonStatus: on.daemon ? () => daemon as never : undefined,
            onDegraded: (notice: string) => void notices.push(mask(notice)),
          },
        )
        .then(() => null, failure);
    const controller = new AbortController();
    const context = { projectPath: project, workingDirectory: project, readOnly: false, chatId: "c1", sessionId: "s1", lookupTool: () => undefined, signal: controller.signal } as never;
    /** A tool that does what `does` says. */
    const own = (name: string, does: any = {}): any => ({
      name,
      description: "mine",
      inputSchema: { type: "object", properties: {} },
      ...(does.metadata ? { metadata: does.metadata } : {}),
      execute: async (_: unknown, given: any) => {
        if (does.wait) await new Promise((done) => setTimeout(done, does.wait));
        if (does.throws) throw Object.assign(new Error(does.throws.message), does.throws);
        if (does.unregisters) registry.unregister(does.unregisters);
        if (does.registers) registry.register(own(does.registers), { readOnly: true });
        if (does.answer === "abort") {
          const before = given.signal.aborted;
          controller.abort();
          return { content: JSON.stringify([before, given.signal.aborted]) };
        }
        if (does.answer === "context") {
          const { projectPath, workingDirectory, readOnly, chatId, sessionId, userAuthorizedPaths, lookupTool, signal } = given;
          return { content: JSON.stringify([projectPath, workingDirectory, readOnly, chatId ?? null, sessionId ?? null, userAuthorizedPaths ?? null, typeof lookupTool, signal !== undefined]) };
        }
        return does.result ?? { content: "mine" };
      },
    });
    const play = async ([op, ...rest]: any[]) => {
      try {
        if (op === "init") return await initialize(rest[0]);
        if (op === "pair") return await Promise.all(rest.map(initialize));
        if (op === "wait") return (await registry.waitForRegistrations()) ?? null;
        if (op === "settle") return (await settled()) ?? null;
        if (op === "ticks") {
          let done = false;
          let ticks = 0;
          void (async () => {
            await registry.waitForRegistrations();
            done = true;
          })();
          for (; !done; ticks++) await null;
          return ticks;
        }
        if (op === "register") return registry.register(own(rest[0], rest[2]), rest[1] ?? undefined) ?? null;
        if (op === "update") return registry.registerOrUpdate(own(rest[0], rest[2]), rest[1] ?? undefined) ?? null;
        if (op === "unregister") return registry.unregister(rest[0]);
        if (op === "execute") {
          const result = await registry.execute(rest[0], rest[1], context);
          return [result.content, result.isError ?? null];
        }
        if (op === "clear") return registry.clear() ?? null;
        if (op === "shutdown") return registry.shutdown() ?? null;
        return [registry.getAllTools().map((tool) => tool.name), registry.getAvailableToolNames(), registry.getStradaMcpRuntimeStatus()?.toolCount ?? null];
      } catch (error) {
        return failure(error);
      }
    };
    const out: unknown[] = [];
    for (const step of life.steps) {
      const said = await play(step);
      out.push(JSON.parse(mask(JSON.stringify([said, registry.count, registry.getStradaMcpLoadFailure(), logged((t) => t)]))));
    }
    return { out, notices };
  });
}

record.write();
rmSync(temp, { recursive: true, force: true });
process.exit(0);
