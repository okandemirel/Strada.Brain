// Records the tool of `src/agents/tools/browser-automation.ts` driving a real Chromium against
// `server.mjs`: each input of `steps.json`, what the tool returned and what reached the server.
// A step `{ together: [[chatId, input], ...] }` is several calls at once.
// Only the resolver (every host is a public one), the transport's destination (the local
// server) and the browser's executable and host map are replaced.
//
//   SB_BROWSER_EXECUTABLE=<chrome-headless-shell> node --import tsx live.ts live.json
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { serve } from "./server.mjs";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const server = await serve();
const port = (server.address() as { port: number }).port;
(globalThis as any).__live = {
  executablePath: process.env["SB_BROWSER_EXECUTABLE"],
  args: [`--host-resolver-rules=MAP *.example 127.0.0.1:${port}`, "--no-proxy-server"],
  port,
};
const fakes: Record<string, string> = {
  playwright:
    'import { createRequire } from "node:module";\n' +
    `const real = createRequire(${JSON.stringify(import.meta.url)})("playwright").chromium;\n` +
    "export const chromium = { launch: (o) => real.launch({ ...o, executablePath: globalThis.__live.executablePath, args: globalThis.__live.args }) };",
  undici:
    "export class Agent { async close() {} async destroy() {} }\n" +
    "export const fetch = (u, { dispatcher, headers, ...o }) => { const url = new URL(u);\n" +
    "  return globalThis.fetch(`http://127.0.0.1:${globalThis.__live.port}${url.pathname}${url.search}`, { ...o, headers: { ...headers, 'x-host': url.host } }); };",
  "node:dns/promises": "export const lookup = async () => [{ address: '93.184.216.34', family: 4 }];",
};
registerHooks({
  resolve(specifier, context, next) {
    if (specifier in fakes && context.parentURL?.includes("/src/")) return { url: `fake:${specifier}`, shortCircuit: true };
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith("fake:")) return { format: "module", source: fakes[url.slice(5)]!, shortCircuit: true };
    return next(url, context);
  },
});

const out = resolve(process.argv[2]!);
const root = realpathSync(mkdtempSync(join(tmpdir(), "brw-live-")));
const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(root, "..", `brw-live-${process.pid}.log`));
const { BrowserAutomationTool } = await import("../../../../src/agents/tools/browser-automation.js");
const tool = new BrowserAutomationTool();
const cases: string[] = [];
const made: number[] = [];
const steps = JSON.parse(readFixtureText(new URL("./steps.json", import.meta.url)));
for (const [at, input] of steps.entries()) {
  const calls: [string, any][] = input.together ?? [["live", input]];
  // The tool refuses a 61st call of a minute: a quick machine waits, as the port's test does.
  for (let i = 0; i < calls.length; i++) {
    if (made.length >= 60) {
      const left = made.shift()! + 61_000 - Date.now();
      if (left > 0) await new Promise((r) => setTimeout(r, left));
    }
    made.push(Date.now());
  }
  const all = await Promise.all(calls.map(([chatId, one]) =>
    tool.execute(one, { projectPath: root, workingDirectory: root, readOnly: false, chatId } as never)));
  await new Promise((r) => setTimeout(r, 300));
  const served = await (await fetch(`http://127.0.0.1:${port}/__log`)).json();
  const results = all.map((got) => {
    // A result `JSON` cannot write (a BigInt, a cycle) is left out of the metadata.
    const metadata: any = got.metadata && { ...got.metadata };
    try {
      JSON.stringify(metadata);
    } catch {
      delete metadata.result;
    }
    const result = JSON.stringify({ content: got.content, isError: got.isError, metadata })
      .replaceAll(root, "$P")
      .replace(/screenshot-\d+/g, "screenshot-$T");
    return JSON.parse(result);
  });
  const result = input.together ? results : results[0];
  cases.push(JSON.stringify({ name: `${at} ${input.action ?? "together"}`, op: "live", in: input, ok: { result, served } }));
}
await tool.dispose();
server.close();
rmSync(root, { recursive: true, force: true });
writeFileSync(out, `{"unit":"sb-browser/live","cases":[\n${cases.join(",\n")}\n]}\n`);
console.log(`${cases.length} cases -> ${out}`);
process.exit(0);
