// Records sb-nodehost's runtime cases from the original: a scripted Strada.MCP loaded and used,
// the reconnect clock, plugins loaded again, and MCP servers that misbehave.
import { cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { mock } from "node:test";
import { fileURLToPath } from "node:url";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { PluginLoader } from "../../../src/agents/plugins/plugin-loader.js";
import { loadInstalledStradaMcpRuntime, registerStradaMcpTools, StradaMcpRuntime } from "../../../src/core/strada-mcp-tool-loader.js";
import { connectMcpServer } from "../../../src/mcp/mcp-client.js";
import { createLogger, getLogRingBuffer } from "../../../src/utils/logger.js";
import { clocks, installs, reloads, servers } from "./runtime-scenarios.mjs";

const record = recorder("sb-nodehost/runtime");
const temp = realpathSync(mkdtempSync(join(tmpdir(), "sb-nodehost-")));
createLogger("debug", join(temp, "log"));
const here = dirname(fileURLToPath(import.meta.url));
const settled = (ms = 80) => new Promise((done) => setTimeout(done, ms));
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

let seen = new Set<unknown>(getLogRingBuffer());
function logged(mask: (text: string) => string) {
  const out = getLogRingBuffer()
    .filter((entry) => !seen.has(entry) && !entry.message.includes("withheld"))
    .map(({ level, message, meta }) => JSON.parse(mask(JSON.stringify({ level, message, meta: meta ?? null }))));
  seen = new Set(getLogRingBuffer());
  return out;
}
const failure = (error: unknown) => (error instanceof Error ? error.message : String(error));

function config(project: string, mcpPath: string, autoConnect: boolean) {
  return {
    unityProjectPath: project,
    logLevel: "debug",
    security: { readOnlyMode: false },
    strada: {
      mcpPath,
      unityBridgePort: 7691,
      unityBridgeAutoConnect: autoConnect,
      unityBridgeTimeout: 5_000,
      scriptExecuteEnabled: false,
      reflectionInvokeEnabled: false,
    },
  } as never;
}

let number = 0;
for (const [name, scenario] of Object.entries(installs as Record<string, any>)) {
  await record.caseAsync(`install ${name}`, "install", scenario, async () => {
    logged((t) => t);
    const root = join(temp, `install${++number}`);
    const mask = (text: string) => text.replaceAll(root, "<root>");
    const real = <T>(value: T): T => (value === undefined ? value : JSON.parse(JSON.stringify(value).replaceAll("<root>", root)));
    const pkg = join(root, "mcp");
    mkdirSync(join(root, "Game", "Assets"), { recursive: true });
    mkdirSync(join(root, "lease"));
    cpSync(join(here, "strada-mcp"), pkg, { recursive: true });
    renameSync(join(pkg, "lib"), join(pkg, "dist"));
    writeFileSync(join(pkg, "scenario.json"), JSON.stringify(real(scenario)));
    writeFileSync(join(pkg, "trace"), "");
    const version = scenario.version === null ? {} : { version: scenario.version ?? "9.0.0" };
    writeFileSync(join(pkg, "package.json"), JSON.stringify({ name: "strada-mcp", type: "module", ...version }));
    for (const [file, content] of Object.entries(scenario.files ?? {})) writeFileSync(join(pkg, file), content as string);
    for (const file of scenario.without ?? []) rmSync(join(pkg, file));
    const traced = () => {
      const lines = readFileSync(join(pkg, "trace"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(mask(line)));
      writeFileSync(join(pkg, "trace"), "");
      return lines;
    };
    const project = join(root, "Game");
    let runtime: StradaMcpRuntime | null = null;
    const metadata = new Map<string, any>();
    const registered = new Map<string, any>();
    const steps: unknown[] = [];
    // Said again only where it changed.
    const last: Record<string, string> = {};
    const changed = (key: string, value: unknown) => {
      const text = JSON.stringify(value);
      if (last[key] === text) return "same";
      last[key] = text;
      return value;
    };
    const step = async (what: unknown, act: () => unknown) => {
      let out: unknown;
      try {
        out = plain(await act());
      } catch (error) {
        out = { threw: failure(error) };
      }
      await settled();
      const offered = [...metadata].map(([tool, m]) => [tool, m.available ?? null, m.availabilityReason ?? null]);
      let status: unknown = null;
      try {
        status = plain(runtime?.getStatus());
      } catch (error) {
        status = { threw: failure(error) };
      }
      steps.push(JSON.parse(mask(JSON.stringify({ what, out, trace: traced(), logs: logged((t) => t), offered: changed("offered", offered), status: changed("status", status) }))));
    };
    await step("load", async () => {
      runtime = await loadInstalledStradaMcpRuntime(config(project, pkg, scenario.autoConnect ?? true));
      return runtime !== null;
    });
    if (runtime === null) return steps;
    const loaded = runtime as StradaMcpRuntime;
    await step("register", () => {
      const result = registerStradaMcpTools(
        {
          has: (tool) => (scenario.taken ?? []).includes(tool),
          register: (tool, meta) => {
            registered.set(tool.name, tool);
            metadata.set(tool.name, { ...meta });
          },
        } as never,
        loaded.tools,
        loaded,
      );
      return { result, metadata: [...metadata] };
    });
    await step("bind", () => loaded.bindToolMetadataMap(metadata));
    for (const [what, ...given] of scenario.steps) {
      await step(what, async () => {
        if (what === "shutdown") return loaded.shutdown();
        if (what === "reconnect") return loaded.tryLazyReconnect(given[0]);
        const context = what === "leased" ? { projectPath: join(root, "lease"), sourceProjectPath: project } : { projectPath: project };
        const said = await registered.get(given[0]).execute(real(given[1]), { workingDirectory: project, readOnly: false, ...context });
        return { ...said, content: said.content?.replace(/elapsed=\d+ms/, "elapsed=0ms") };
      });
    }
    try {
      loaded.shutdown();
    } catch {
      // It has been shown to throw above.
    }
    return steps;
  });
}

for (const [name, scenario] of Object.entries(clocks as Record<string, any>)) {
  await record.caseAsync(`clock ${name}`, "clock", scenario, async () => {
    logged((t) => t);
    mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
    const flush = () => new Promise((done) => setImmediate(done));
    let now = 0;
    const said: unknown[] = [];
    const listeners: Record<string, (value: unknown) => void> = {};
    const connects = [...scenario.connects];
    const manager = {
      client: null,
      isConnected: false,
      on: (event: string, listener: never) => void (listeners[event] = listener),
      connect: async () => {
        const error = connects.shift();
        said.push([now, "connect"]);
        if (scenario.slow) await new Promise((done) => setTimeout(done, scenario.slow));
        if (error !== null) throw new Error(error ?? "no more");
      },
      destroy: () => void said.push([now, "destroy"]),
    };
    const context = { projectPath: "/p", workingDirectory: "/p", readOnly: false, unityBridgeConnected: false };
    const parts = { tools: [], resources: [], prompts: [], bridgeAwareTools: [], bridgeAwareResources: [], editorRouterAwareTools: [], toolContext: context };
    const runtime = new StradaMcpRuntime(config("/p", "/m", true), { installed: true, path: "/m", version: "9.0.0" }, parts as never, null, manager as never);
    const note = () => {
      for (const { level, message, meta } of logged((t) => t)) said.push([now, level, message, meta]);
      const state = runtime.getStatus().bridgeState;
      const last = said.findLast((entry: any) => entry[1] === "is") as any;
      if (last?.[2] !== state) said.push([now, "is", state]);
    };
    void runtime.start();
    await flush();
    note();
    const events = [...(scenario.events ?? [])];
    while (now < scenario.until) {
      now += 100;
      mock.timers.tick(100);
      await flush();
      while (events[0]?.[0] === now) {
        const [, what, value] = events.shift();
        if (what === "state") listeners["stateChange"]!(value);
        else if (what === "error") listeners["error"]!(new Error(value));
        else if (what === "shutdown") runtime.shutdown();
        else {
          const asked = now;
          void runtime.tryLazyReconnect().then((answer) => said.push([now, "asked", asked, answer]));
        }
        await flush();
      }
      note();
    }
    runtime.shutdown();
    mock.timers.reset();
    return said;
  });
}

for (const [name, scenario] of Object.entries(reloads as Record<string, any>)) {
  await record.caseAsync(`reload ${name}`, "reload", scenario, async () => {
    const root = join(temp, "reloads", `${++number}`);
    mkdirSync(root, { recursive: true });
    const mask = (text: string) => text.replaceAll(root, "<root>");
    const loader = new PluginLoader((scenario.dirs ?? ["."]).map((dir: string) => join(root, dir)));
    const out: unknown[] = [];
    let kept: any[] = [];
    logged(mask);
    for (const { files, remove, act, name: plugin } of scenario.steps) {
      for (const file of remove ?? []) rmSync(join(root, file), { recursive: true });
      for (const [file, content] of Object.entries(files ?? {})) {
        mkdirSync(dirname(join(root, file)), { recursive: true });
        writeFileSync(join(root, file), content as string);
      }
      const answers = async (tools: readonly any[]) =>
        Promise.all(tools.map(async (tool) => [tool.name, tool.description, plain(tool.metadata), plain((await tool.execute({}, { projectPath: "/p", workingDirectory: "/p", readOnly: false })))]));
      let tools: unknown;
      try {
        const given = act === "reload" ? await loader.reloadPlugin(plugin) : act === "reloadAll" ? await loader.reloadAll() : await loader.loadAll();
        tools = await answers(given);
        const before = await answers(kept);
        kept = given;
        out.push({ tools, before });
      } catch (error) {
        out.push({ threw: mask(failure(error)) });
      }
      out.push(loader.getLoadedPlugins().map((p) => [p.manifest.name, p.manifest.version ?? null, mask(p.path), p.tools.map((t) => t.name)]));
      out.push(logged(mask));
    }
    return JSON.parse(mask(JSON.stringify(out)));
  });
}

for (const [name, script] of Object.entries(servers as Record<string, any>)) {
  await record.caseAsync(`server ${name}`, "server", { script }, async () => {
    const at = join(temp, `server${++number}`);
    writeFileSync(`${at}.json`, JSON.stringify(script));
    writeFileSync(`${at}.wire`, "");
    logged((t) => t);
    const out: any = {};
    const startedAt = Date.now();
    try {
      const connection = await connectMcpServer({
        name: "fake",
        command: process.execPath,
        args: [join(here, "fake-mcp-server.mjs"), `${at}.json`, `${at}.wire`],
        startupTimeoutMs: script.timeoutMs ?? 20_000,
      });
      out.tools = connection.tools.map((t) => t.name);
      out.results = [];
      for (const [remote, args] of script.invoke ?? []) {
        const said = await connection.tools.find((t) => t.name.endsWith(`__${remote}`))!.execute(args, { projectPath: "/p", workingDirectory: "/p", readOnly: false });
        out.results.push([said.content, said.isError ?? null]);
        // Its exit is seen a moment after the call fails.
        await settled();
      }
      await connection.close();
    } catch (error) {
      out.failed = (error as Error).message;
    }
    // Whether the caller waited for a server that will not go: in units of two seconds.
    if (script.timed) out.waited = Math.floor((Date.now() - startedAt) / 1_900);
    await settled(200);
    const wire = readFileSync(`${at}.wire`, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
    // Answers to the server's own requests come in no fixed order.
    const text = (line: any) => `${typeof line.id}${line.id}`;
    out.wire = wire.filter((line) => line.method);
    out.answered = wire.filter((line) => !line.method).sort((a, b) => (text(a) < text(b) ? -1 : 1));
    out.logs = logged((t) => t);
    return out;
  });
}

rmSync(temp, { recursive: true, force: true });
record.write();
process.exit(0);
