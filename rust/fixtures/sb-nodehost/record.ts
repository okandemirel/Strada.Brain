// Records sb-nodehost's cases from the original.
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { connectMcpServer, namespacedToolNames } from "../../../src/mcp/mcp-client.js";
import {
  coerceDeclaredTypes,
  fileBasedAlternative,
  registerStradaMcpTools,
} from "../../../src/core/strada-mcp-tool-loader.js";
import * as loader from "../../../src/core/strada-mcp-tool-loader.js";
import { PluginLoader } from "../../../src/agents/plugins/plugin-loader.js";
import { createLogger, getLogRingBuffer } from "../../../src/utils/logger.js";
import * as listed from "./scenarios.mjs";
import { drawn } from "./heldout.mjs";

const seed = process.env["SB_SEED"];
const { adapter, allowedPaths, alternatives, coercions, names, plugins, servers } =
  seed === undefined ? listed : drawn(Number(seed));

const record = recorder("sb-nodehost/cases");
const temp = realpathSync(mkdtempSync(join(tmpdir(), "sb-nodehost-")));
createLogger("debug", join(temp, "log"));
const here = dirname(fileURLToPath(import.meta.url));

/** The log lines since `mark` that `keep` picks, without their time. */
let seen = new Set<unknown>();
function logged(keep: (message: string) => boolean, mask: (text: string) => string = (t) => t) {
  const out = getLogRingBuffer()
    .filter((entry) => !seen.has(entry) && keep(entry.message))
    .map(({ level, message, meta }) => JSON.parse(mask(JSON.stringify({ level, message, meta: meta ?? null }))));
  seen = new Set(getLogRingBuffer());
  return out;
}

names.forEach(([server, tools], i) => {
  record.case(`names ${i}`, "names", { server, tools }, () => namespacedToolNames(server as string, tools as string[]));
});
coercions.forEach(({ schema, inputs }, i) => {
  inputs.forEach((input, j) => {
    record.case(`coerce ${i}.${j}`, "coerce", { schema, input }, () => {
      const out = coerceDeclaredTypes(input as never, schema as never);
      return { same: out === input, out };
    });
  });
});
allowedPaths.forEach(([configured, projectPath], i) => {
  record.case(`allowed paths ${i}`, "allowedPaths", { configured: configured ?? null, projectPath }, () =>
    (loader as never as { __testResolveAllowedPaths: (a: unknown, b: unknown) => unknown }).__testResolveAllowedPaths(configured, projectPath) ?? null);
});
for (const name of alternatives) {
  record.case(`alternative ${name}`, "alternative", { name }, () => fileBasedAlternative(name));
}

for (const [name, spec] of adapter as Array<[string, any]>) {
  const input = {
    name: "unity_probe",
    schema: spec.schema ?? { type: "object", properties: {} },
    metadata: spec.metadata ?? { category: "unity-scene", requiresBridge: false, dangerous: false, readOnly: true },
    taken: spec.taken ?? false,
    behave: spec.behave,
    input: spec.input ?? {},
    context: spec.context ?? { projectPath: "/nonexistent-sb/p" },
  };
  await record.caseAsync(`adapter ${name}`, "adapter", input, async () => {
    const calls: unknown[] = [];
    let registered: any;
    let metadata: unknown;
    const result = registerStradaMcpTools(
      { has: () => input.taken, register: (tool: unknown, meta: unknown) => { registered = tool; metadata = meta; } } as never,
      [{
        name: input.name,
        description: "probe",
        inputSchema: input.schema,
        metadata: input.metadata,
        execute: async (given: unknown, context: any) => {
          calls.push({ input: given, projectPath: context.projectPath, connected: context.unityBridgeConnected, allowedPaths: context.allowedPaths });
          if (input.behave.kind === "throw") {
            throw Object.assign(new Error(input.behave.message), input.behave.issues ? { issues: input.behave.issues } : {});
          }
          return input.behave.result;
        },
      }] as never,
    );
    const out: any = { result: { ...result }, metadata: metadata === undefined ? null : JSON.parse(JSON.stringify(metadata)) };
    if (registered) {
      const said = await registered.execute(input.input, { workingDirectory: input.context.projectPath, readOnly: false, ...input.context });
      const shown = JSON.parse(JSON.stringify(said));
      shown.content = shown.content.replace(/elapsed=\d+ms/, "elapsed=0ms");
      out.said = shown;
      out.calls = JSON.parse(JSON.stringify(calls));
    }
    return out;
  });
}

for (const [name, script] of Object.entries(servers as Record<string, any>)) {
  await record.caseAsync(`mcp ${name}`, "mcp", { script }, async () => {
    const scriptPath = join(temp, `${name}.json`);
    const wire = join(temp, `${name}.wire`);
    writeFileSync(scriptPath, JSON.stringify(script));
    writeFileSync(wire, "");
    const out: any = {};
    try {
      const connection = await connectMcpServer({
        name: "fake",
        command: process.execPath,
        args: [join(here, "fake-mcp-server.mjs"), scriptPath, wire],
        startupTimeoutMs: script.timeoutMs ?? 20_000,
      });
      out.tools = connection.tools.map((t) => ({ name: t.name, description: t.description, inputSchema: t.inputSchema, isPlugin: t.isPlugin }));
      out.results = [];
      for (const [remote, args] of script.invoke ?? []) {
        const at = connection.tools.findIndex((t) => t.name === namespacedToolNames("fake", script.list.result.tools.map((l: any) => l.name))[script.list.result.tools.findIndex((l: any) => l.name === remote)]);
        const said = await connection.tools[at]!.execute(args, { projectPath: "/p", workingDirectory: "/p", readOnly: false });
        const { metadata, ...rest } = said;
        out.results.push(JSON.parse(JSON.stringify({ ...rest, timed: typeof metadata?.executionTimeMs })));
      }
      await connection.close();
    } catch (error) {
      out.failed = (error as Error).message;
    }
    // The server writes what it reads before it answers; a last notification may still be on its way.
    await new Promise((done) => setTimeout(done, 200));
    out.wire = readFileSync(wire, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
    out.logs = logged((m) => m.startsWith("[MCP]") && !m.includes("withheld"));
    return out;
  });
}

for (const [name, files] of plugins as Array<[string, Record<string, string>]>) {
  await record.caseAsync(`plugins ${name}`, "plugins", { files }, async () => {
    const root = join(temp, "plugins", name.replaceAll(" ", "-"));
    for (const [file, content] of Object.entries(files)) {
      mkdirSync(dirname(join(root, file)), { recursive: true });
      writeFileSync(join(root, file), content);
    }
    const mask = (text: string) => text.replaceAll(root, "<root>");
    const host = new PluginLoader([root]);
    const tools = await host.loadAll();
    return {
      tools: tools.map((t) => t.name),
      loaded: host.getLoadedPlugins().map((p) => ({ name: p.manifest.name, path: mask(p.path), tools: p.tools.map((t) => t.name) })),
      logs: logged((m) => /plugin/i.test(m), mask),
    };
  });
}

rmSync(temp, { recursive: true, force: true });
record.write();
process.exit(0);
