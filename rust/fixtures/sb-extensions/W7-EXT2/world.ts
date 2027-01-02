// Runs one case of each kind against the original. Everything outside the tools is scripted:
// `gh` and `df` are fakes first on PATH, `node:os` answers from the case, and DNS, undici and
// `fetch` are replaced, so nothing is started or sent.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import os from "node:os";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve, sep } from "node:path";
import { maskDir } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";

const require = createRequire(import.meta.url);

// ── The network ─────────────────────────────────────────────────────────────

let trace: unknown[] = [];
let web: any = {};
let taken = 0;

const aborted = (signal: AbortSignal) =>
  new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new DOMException("This operation was aborted", "AbortError"))));

export const chunkBytes = (chunk: any): Uint8Array => {
  if (typeof chunk === "string") return new TextEncoder().encode(chunk);
  if (Array.isArray(chunk.bytes)) return Uint8Array.from(chunk.bytes);
  const unit = new TextEncoder().encode(chunk.repeat);
  const out = new Uint8Array(unit.length * chunk.times);
  for (let i = 0; i < chunk.times; i++) out.set(unit, i * unit.length);
  return out;
};

const undici = require("undici");
undici.Agent = class {
  constructor() { trace.push(["agent"]); }
  async close() { trace.push(["close"]); }
  async destroy() { trace.push(["destroy"]); }
};
undici.fetch = async (url: string, init: any) => {
  trace.push(["fetch", url, init.method, init.redirect, init.headers]);
  const script = web.responses[taken++] ?? { error: "no more responses" };
  if (script.stall) return aborted(init.signal);
  if (script.error !== undefined) throw new Error(script.error);
  const headers = new Headers(script.location === undefined ? {} : { location: script.location });
  let at = 0;
  const body = script.chunks === null ? null : {
    cancel: async () => { trace.push(["cancel-body"]); },
    getReader: () => ({
      read: async () => {
        trace.push(["read"]);
        if (at < script.chunks.length) return { done: false, value: chunkBytes(script.chunks[at++]) };
        if (script.then === "stall") return aborted(init.signal);
        if (script.then !== undefined) throw new Error(script.then);
        return { done: true, value: undefined };
      },
      cancel: async () => { trace.push(["cancel-reader"]); },
    }),
  };
  return { ok: script.status >= 200 && script.status < 300, status: script.status, statusText: script.statusText, headers, body };
};
const dns = require("node:dns/promises");
dns.lookup = async (hostname: string) => {
  trace.push(["resolve", hostname]);
  const found = web.dns?.[hostname] ?? [["93.184.216.34", 4]];
  if (typeof found === "string") throw new Error(found);
  return found.map(([address, family]: [string, number]) => ({ address, family }));
};
syncBuiltinESMExports();
globalThis.fetch = (async (url: string, init: any) => {
  trace.push(["plain-fetch", url, init.headers]);
  const script = web.responses[taken++] ?? { error: "no more responses" };
  if (script.stall) return aborted(init.signal);
  if (script.error !== undefined) throw new Error(script.error);
  return {
    ok: script.status >= 200 && script.status < 300,
    status: script.status,
    text: async () => {
      trace.push(["text"]);
      if (script.then === "stall") return aborted(init.signal);
      if (script.then !== undefined) throw new Error(script.then);
      return new TextDecoder().decode(Buffer.concat((script.chunks ?? []).map(chunkBytes)));
    },
  };
}) as typeof fetch;

// ── The tools ───────────────────────────────────────────────────────────────

const root = "../../../../src";
const load = async (path: string) => (await import(`${root}/${path}`)).tools as any[];
const skills = {
  "file-utils": await load("skills/bundled/file-utils/index.js"),
  "github-utils": await load("skills/bundled/github-utils/index.js"),
  "hello-world": await load("skills/bundled/hello-world/index.js"),
  "json-utils": await load("skills/bundled/json-utils/index.js"),
  "system-info": await load("skills/bundled/system-info/index.js"),
  "unity-helpers": await load("skills/bundled/unity-helpers/index.js"),
  "web-search": await load("skills/bundled/web-search/index.js"),
};
const { CreateSkillTool } = await import(`${root}/agents/tools/dynamic/create-skill.js`);
const { createLogger } = await import(`${root}/utils/logger.js`);
createLogger("error", join(tmpdir(), "sb-w7-ext2.log"));

const all = [...Object.values(skills).flat(), new CreateSkillTool()];
const tool = (name: string) => all.find((t) => t.name === name)!;

export const declarations = () =>
  Object.fromEntries(Object.entries(skills).map(([skill, tools]) => [skill, tools.map(({ name, description, inputSchema }) => ({ name, description, inputSchema }))])
    .concat([["create-skill", [(({ name, description, inputSchema }) => ({ name, description, inputSchema }))(new CreateSkillTool())]]]));

// ── A world on disk ─────────────────────────────────────────────────────────

const fill = (text: string, t: string) => text.split("$T").join(t);

/** `$T` for the case's folder, in every string of a value. */
function placed(value: any, t: string): any {
  if (typeof value === "string") return fill(value, t);
  if (Array.isArray(value)) return value.map((v) => placed(v, t));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, placed(v, t)]));
  return value;
}

function lay(t: string, files: [string, any][]) {
  for (const [path, content] of files) {
    const at = join(t, path);
    if (content === null) { mkdirSync(at, { recursive: true }); continue; }
    mkdirSync(dirname(at), { recursive: true });
    if (typeof content === "string") writeFileSync(at, content);
    else if (content.link !== undefined) {
      const target = fill(content.link, t);
      // Windows gives a link the kind its target has when it is made.
      const folder = resolve(dirname(at), target);
      if (process.platform === "win32" && files.some(([under]) => join(t, under).startsWith(folder + sep))) mkdirSync(folder, { recursive: true });
      symlinkSync(target, at);
    }
    else writeFileSync(at, chunkBytes(content));
  }
}

async function inWorld<T>(files: [string, any][], run: (t: string) => Promise<T>): Promise<T> {
  const t = realpathSync(mkdtempSync(join(tmpdir(), "sb-w-")));
  const saved = { ...process.env };
  try {
    mkdirSync(join(t, "project"));
    mkdirSync(join(t, "home"));
    lay(t, files);
    process.env.HOME = join(t, "home");
    process.env.STRADA_HOME = join(t, "home", ".strada");
    return await run(t);
  } finally {
    for (const key of Object.keys(process.env)) if (!(key in saved)) delete process.env[key];
    Object.assign(process.env, saved);
    rmSync(t, { recursive: true, force: true });
  }
}

const mask = (value: unknown, t: string) =>
  JSON.parse(maskDir(maskDir(JSON.stringify(value), t), realpathSync(process.cwd()), "$CWD"));

const shape = (result: any) => ({ content: result.content, isError: result.isError ?? false });

const attempt = async (run: () => Promise<any>) => {
  try {
    return shape(await run());
  } catch (error: any) {
    return { threw: [error.name, error.message] };
  }
};

export const run: Record<string, (input: any) => Promise<unknown>> = {
  declarations: async () => declarations(),

  plain: (c) => attempt(() => tool(c.tool).execute(c.input, {})),

  files: (c) => inWorld(c.files, async (t) => {
    const context = { projectPath: c.project === undefined ? join(t, "project") : fill(c.project, t), workingDirectory: t, readOnly: false };
    return mask(await attempt(() => tool(c.tool).execute(placed(c.input, t), context)), t);
  }),

  gh: (c) => inWorld(c.files ?? [], async (t) => {
    const bin = join(t, "bin");
    mkdirSync(bin);
    if (c.gh !== null) {
      standIn(bin, "gh", GH.slice("#!/bin/sh\n".length));
      writeFileSync(join(bin, "stdout"), c.gh.stdout);
      writeFileSync(join(bin, "stderr"), c.gh.stderr);
      writeFileSync(join(bin, "exit"), String(c.gh.exit));
    }
    process.env.PATH = bin;
    process.env.SB_FAKE = bin;
    const context = c.project === null ? {} : { projectPath: fill(c.project, t) };
    const result = await attempt(() => tool(c.tool).execute(c.input, context));
    const calls = existsSync(join(bin, "calls")) ? readFileSync(join(bin, "calls"), "utf8").split("\n--\n").filter(Boolean).map((call) => call.split("\0").slice(0, -1)) : [];
    return mask({ result, calls }, t);
  }),

  system: (c) => inWorld([], async (t) => {
    const bin = join(t, "bin");
    mkdirSync(bin);
    if (c.df !== null) {
      standIn(bin, "df", DF.slice("#!/bin/sh\n".length));
      writeFileSync(join(bin, "stdout"), c.df.stdout);
      writeFileSync(join(bin, "exit"), String(c.df.exit));
    }
    process.env.PATH = bin;
    process.env.SB_FAKE = bin;
    const saved = Object.fromEntries(["uptime", "loadavg", "cpus", "totalmem", "freemem", "networkInterfaces"].map((n) => [n, (os as any)[n]]));
    const answers = (name: string, value: () => unknown) => {
      (os as any)[name] = () => {
        if (c.facts.throws?.[0] === name) throw new Error(c.facts.throws[1]);
        return value();
      };
    };
    answers("uptime", () => c.facts.uptime);
    answers("loadavg", () => c.facts.loadavg);
    answers("cpus", () => c.facts.cpus.map((model: string) => ({ model })));
    answers("totalmem", () => c.facts.total);
    answers("freemem", () => c.facts.free);
    answers("networkInterfaces", () => Object.fromEntries(c.facts.interfaces.map(([name, list]: [string, any[]]) =>
      [name, list.map(([family, address, internal]) => ({ family, address, internal }))])));
    try {
      const result = await attempt(() => tool(c.tool).execute({}, {}));
      const calls = existsSync(join(bin, "calls")) ? readFileSync(join(bin, "calls"), "utf8").split("\n--\n").filter(Boolean).map((call) => call.split("\0").slice(0, -1).slice(1)) : [];
      return { result, calls };
    } finally {
      Object.assign(os, saved);
    }
  }),

  web: async (c) => {
    trace = [];
    web = c;
    taken = 0;
    const result = await attempt(() => tool(c.tool).execute(c.input, {}));
    return { result, trace: JSON.parse(JSON.stringify(trace)) };
  },

  create: (c) => inWorld(c.files, async (t) => {
    const calls: string[] = [];
    const context: any = { projectPath: c.project === undefined ? join(t, "project") : fill(c.project, t), readOnly: c.readOnly ?? false };
    if (c.hot !== null) {
      context.onSkillCreated = async (path: string) => {
        calls.push(path);
        const hot = placed(c.hot, t);
        if (hot.throws !== undefined) throw new Error(hot.throws);
        if (hot.entry === null) return null;
        return {
          status: hot.entry.status,
          path: hot.entry.path,
          ...(hot.entry.gateReason === undefined ? {} : { gateReason: hot.entry.gateReason }),
          ...(hot.entry.tools === undefined ? {} : { tools: hot.entry.tools.map((name: string) => ({ name })) }),
        };
      };
    }
    const result = await attempt(() => tool("create_skill").execute(c.input, context));
    const files = (c.read ?? []).map((path: string) => (existsSync(join(t, path)) ? readFileSync(join(t, path), "utf8") : null));
    return mask({ result, calls, files }, t);
  }),
};

const GH = `#!/bin/sh
{ printf '%s\\0' "$(pwd -P)"; for a in "$@"; do printf '%s\\0' "$a"; done; printf '\\n--\\n'; } >> "$SB_FAKE/calls"
/bin/cat "$SB_FAKE/stdout"
/bin/cat "$SB_FAKE/stderr" >&2
exit "$(/bin/cat "$SB_FAKE/exit")"
`;
const DF = `#!/bin/sh
{ printf '%s\\0' "$(pwd -P)"; for a in "$@"; do printf '%s\\0' "$a"; done; printf '\\n--\\n'; } >> "$SB_FAKE/calls"
/bin/cat "$SB_FAKE/stdout"
exit "$(/bin/cat "$SB_FAKE/exit")"
`;
