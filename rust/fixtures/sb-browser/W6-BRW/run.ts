// Runs scenarios of tool calls on `src/agents/tools/browser-automation.ts` against the world of
// `world.ts`, and records the calls made on it in order, what each call of the tool returned, what
// was logged and what was left on disk. `$P` stands for the project folder.
import { realpathSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { count, files, project, trace, world, type Exec, type Scenario } from "./world.js";
import * as clock from "./clock.js";

const fakes: Record<string, string> = {
  playwright: "export const chromium = { launch: (o) => globalThis.__world.chromium.launch(o) };",
  undici:
    "export class Agent { constructor(o) { return new globalThis.__world.Agent(o); } }\n" +
    "export const fetch = (u, o) => globalThis.__world.fetch(u, o);",
  "node:dns/promises": "export const lookup = (h, o) => globalThis.__world.lookup(h, o);",
};
registerHooks({
  resolve(specifier, context, next) {
    if (specifier in fakes && context.parentURL?.includes("/src/")) {
      return { url: `fake:${specifier}`, shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith("fake:")) {
      return { format: "module", source: fakes[url.slice(5)]!, shortCircuit: true };
    }
    return next(url, context);
  },
});

const { createLogger, getLogRingBuffer } = await import("../../../../src/utils/logger.js");
const logDir = project();
createLogger("debug", join(logDir.root, "log")).silent = false;
const { BrowserAutomationTool } = await import("../../../../src/agents/tools/browser-automation.js");

/** Records the scenarios and ends the process. */
export async function record(unit: string, scenarios: [string, Scenario][]) {
  const cases = recorder(unit);
  for (const [name, scenario] of scenarios) {
    await cases.caseAsync(name, "scenario", scenario, () => run(scenario));
  }
  cases.write();
  logDir.end();
  process.exit(0);
}

async function run(scenario: Scenario) {
  const here = project();
  const root = realpathSync(here.root);
  trace.length = 0;
  count(scenario.counted ?? false);
  (globalThis as any).__world = world(scenario);
  const last = getLogRingBuffer().at(-1);
  Object.assign(process.env, scenario.env);
  if (scenario.timed) clock.install();
  const tool = new BrowserAutomationTool();
  const call = async (step: Exec) => {
    const input = JSON.parse(JSON.stringify(step.exec).replaceAll("$P", JSON.stringify(root).slice(1, -1)));
    const got = await tool.execute(input, {
      projectPath: root,
      workingDirectory: root,
      readOnly: step.readOnly ?? false,
      chatId: step.chat,
      userId: step.user,
      sessionId: step.session,
    } as never);
    // The result's keys in one order: the port's result is a struct.
    return { content: got.content, isError: got.isError, metadata: got.metadata };
  };
  const results: unknown[] = [];
  for (const step of scenario.steps) {
    const from = trace.length;
    let result: unknown = null;
    try {
      if ("exec" in step) {
        result = await clock.reach(call(step));
      } else if ("together" in step) {
        result = await clock.reach(Promise.all(step.together.map(call)));
      } else if ("sleep" in step) {
        await clock.reach(new Promise<void>((done) => setTimeout(done, step.sleep)));
      } else if ("close" in step) {
        result = (await clock.reach(tool.closeSession(step.close))) ?? null;
      } else {
        result = (await clock.reach(tool.dispose())) ?? null;
      }
    } catch (error) {
      result = { threw: (error as Error).message };
    }
    for (let i = 0; i < 50; i++) await new Promise((r) => setImmediate(r));
    results.push({ result, calls: trace.slice(from) });
  }
  await clock.reach(tool.dispose()).catch(() => undefined);
  clock.remove();
  for (const name of Object.keys(scenario.env ?? {})) delete process.env[name];
  const ring = getLogRingBuffer();
  const logs = ring
    .slice(last ? ring.lastIndexOf(last) + 1 : 0)
    .map((entry: any) => [entry.level, entry.message, entry.meta ?? null]);
    // Two screenshots within one millisecond share a name, so how many are left is the clock's.
  const left = files(root)
    .map((entry) => JSON.stringify(entry).replace(/screenshot-\d+/, "screenshot-$T"))
    .filter((entry, i, all) => entry !== all[i - 1])
    .map((entry) => JSON.parse(entry));
  const out = scenario.loose
    ? { results: results.map((step: any) => ({ result: step.result })), files: left }
    : { results, logs, files: left };
  here.end();
  // A thrown error's `stack` names this machine's files.
  const text = JSON.stringify(out, (key, value) => (key === "stack" ? undefined : value)).replaceAll(JSON.stringify(root).slice(1, -1), "$P").replace(/strada-browser-[A-Za-z0-9]+/g, "$SPOOL").replace(/screenshot-\d+/g, "screenshot-$T");
  return JSON.parse(text);
}
