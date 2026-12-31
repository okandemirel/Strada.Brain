// The worlds and scripts of W10-NODE1, run by the recorder against the original and replayed by
// `tests/w10_node1_*_test.rs` against the port. All data is invented.

const tool = (name, body, extra = "") =>
  `{ name: ${JSON.stringify(name)}, description: "Tool ${name}", inputSchema: { type: "object", properties: {} }, ${extra}execute: ${body} }`;
const reply = (text) => `async () => ({ content: ${JSON.stringify(text)} })`;
const load = { op: "load" };
const call = (name, more = {}) => ({ op: "call", tool: `skill_demo_${name}`, ...more });
const one = (source, steps = [load], more = {}) => ({ files: { "index.js": source }, steps, ...more });

const CONTEXT = {
  projectPath: "<root>/project",
  sourceProjectPath: "<root>/source",
  workingDirectory: "<root>/project",
  readOnly: false,
  userId: "user-1",
  recallUserId: "recall-1",
  chatId: "chat-1",
  sessionId: "session-1",
  userAuthorizedPaths: ["/a/b.txt"],
};

export const SKILLS = {
  default_export: one(
    `export default [${tool("a", reply("from default"))}];`,
    [load, call("a")],
  ),
  tools_export: one(`export const tools = [${tool("b", reply("from tools"))}];`, [load, call("b")]),
  both_exports: one(
    `export default [${tool("a", reply("default wins"))}];\nexport const tools = [${tool("b", reply("tools"))}];`,
    [load, call("a")],
  ),
  default_not_array: one(`export default { a: 1 };\nexport const tools = [${tool("b", reply("t"))}];`, [load, call("b")]),
  neither: one(`export const other = 1;`),
  neither_not_arrays: one(`export default "x";\nexport const tools = {};`),
  empty_array: one(`export default [];`),
  typescript: {
    files: {
      "index.ts": `interface R { content: string }\nconst run = async (): Promise<R> => ({ content: "typed" });\nexport default [${tool("t", "run")}];`,
    },
    steps: [load, call("t")],
  },
  typescript_enum: { files: { "index.ts": `enum E { A }\nexport default [E];` }, steps: [load] },
  throwing_module: one(`throw new Error("module exploded \u00e9 \ud83d\ude00");`),
  throwing_non_error: one(`throw "just a string";`),
  syntax_error: one(`export default [ {name: "a", ;`),
  missing_package: one(`import "not-a-package-anywhere";\nexport default [];`),
  null_element: one(`export default [null];`),
  undefined_element_after_good: one(`export default [${tool("a", reply("a"))}, undefined];`),
  hole_first: one(`export default [, ${tool("a", reply("a"))}];`),
  execute_missing: one(`export default [{ name: "a", description: "d", inputSchema: {} }];`),
  execute_not_function: one(`export default [{ name: "a", description: "d", inputSchema: {}, execute: 5 }];`),
  duplicate_names: one(
    `export default [${tool("a", reply("first"))}, ${tool("a", reply("second"))}, ${tool("b", reply("b"))}];`,
    [load, call("a"), call("b")],
  ),
  duplicate_then_throw: one(
    `export default [${tool("a", reply("a"))}, { name: "a" }, { name: "b" }];`,
  ),
  bad_duplicate_is_never_read: one(
    `export default [${tool("a", reply("a"))}, { name: "a", get description() { throw new Error("read"); } }];`,
  ),
  name_not_a_string: one(
    `export default [{ name: 5, description: "n", inputSchema: {}, execute: async () => ({ content: "5" }) }, { description: "u", inputSchema: {}, execute: async () => ({ content: "u" }) }, { name: { toString: () => "obj" }, description: "o", inputSchema: {}, execute: async () => ({ content: "o" }) }];`,
    [load, call("5"), call("undefined"), call("obj")],
  ),
  name_getter_throws: one(`export default [{ get name() { throw new TypeError("no name"); } }];`),
  class_tool: one(
    `class T { constructor() { this.name = "c"; this.inputSchema = { type: "object" }; }\n  get description() { return "from the prototype"; }\n  getMetadata() { return { name: "c", description: "d", category: "custom", riskLevel: "safe", isReadOnly: true, requiresConfirmation: false }; }\n  async execute() { return { content: this.name + " ran" }; } }\nexport default [new T()];`,
    [load, call("c")],
  ),
  metadata_property: one(
    `export default [${tool("m", reply("m"), `metadata: { name: "m", description: "d", category: "file", riskLevel: "caution", isReadOnly: false, requiresConfirmation: true, tags: ["x"], version: "2" }, `)}];`,
  ),
  metadata_without_read_only: one(`export default [${tool("m", reply("m"), `metadata: { category: "file" }, `)}];`),
  metadata_throws: one(
    `export default [${tool("m", reply("m"), `getMetadata() { throw new Error("no metadata"); }, `)}];`,
  ),
  throwing_tools: one(
    `export default [\n${tool("plain", `async () => { throw new Error("tool broke \u00e9"); }`)},\n${tool("typed", `async () => { throw new TypeError("bad type"); }`)},\n${tool("sync", `() => { throw new RangeError("at once"); }`)},\n${tool("text", `async () => { throw "a string"; }`)},\n${tool("code", `async () => { const e = new Error("with code"); e.code = "E_DEMO"; throw e; }`)},\n${tool("nothing", `async () => { throw undefined; }`)}];`,
    [load, call("plain"), call("typed"), call("sync"), call("text"), call("code"), call("nothing")],
  ),
  odd_values: one(
    `export default [\n${tool("undef", `async () => undefined`)},\n${tool("nul", `async () => null`)},\n${tool("str", `async () => "bare"`)},\n${tool("number_content", `async () => ({ content: 5 })`)},\n${tool("object_content", `async () => ({ content: { a: [1] } })`)},\n${tool("no_content", `async () => ({ isError: 1 })`)},\n${tool("error_flag", `async () => ({ content: "e", isError: true, metadata: { executionTimeMs: 3, itemsAffected: 2, filesAffected: ["a"], other: { b: 1 } } })`)},\n${tool("surrogate", `async () => ({ content: "\\ud800x" })`)},\n${tool("sync_value", `() => ({ content: "not a promise" })`)}];`,
    ["undef", "nul", "str", "number_content", "object_content", "no_content", "error_flag", "surrogate", "sync_value"].reduce(
      (steps, name) => [...steps, call(name)],
      [load],
    ),
  ),
  context_and_input: one(
    `export default [${tool("ctx", `async (input, context) => ({ content: JSON.stringify([input, Object.keys(context).sort().map((k) => [k, k === "signal" ? typeof context.signal.aborted : context[k]])]) })`)}];`,
    [load, call("ctx", { input: { n: 1.5, s: "x", deep: [null, { t: true }] }, context: CONTEXT }), call("ctx", { input: {}, context: { projectPath: "p", workingDirectory: "w", readOnly: true } })],
  ),
  slow_and_abort: one(
    `import { writeFileSync } from "node:fs";\nimport { join } from "node:path";\nconst wait = (ms) => new Promise((r) => setTimeout(r, ms));\nexport default [\n${tool("slow", `async () => { await wait(300); return { content: "slow done" }; }`)},\n${tool("until_abort", `async (input, context) => { writeFileSync(join(input.dir, "started"), ""); if (!context.signal.aborted) await new Promise((r) => context.signal.addEventListener("abort", r, { once: true })); return { content: "aborted " + context.signal.aborted }; }`)},\n${tool("sees", `async (input, context) => ({ content: "aborted " + context.signal?.aborted })`)}];`,
    [
      load,
      call("slow"),
      call("until_abort", { input: { dir: "<root>" }, abortAfter: "started" }),
      call("sees", { signal: "aborted" }),
      call("sees", { signal: "open" }),
      call("sees"),
    ],
  ),
  reload: {
    files: {
      "index.js": `import { count } from "./dep.js";\nexport default [${tool("v", `async () => ({ content: "one " + count + " " + new URL(import.meta.url).search.replace(/[0-9]+/, "N") })`)}];`,
      "dep.js": `globalThis.depRuns = (globalThis.depRuns ?? 0) + 1;\nexport const count = globalThis.depRuns;`,
    },
    steps: [
      load,
      call("v"),
      { op: "write", files: { "index.js": `import { count } from "./dep.js";\nexport default [${tool("v", `async () => ({ content: "two " + count })`)}, ${tool("w", reply("new tool"))}];`, "dep.js": `export const count = "not read again";` } },
      load,
      call("v"),
      call("w"),
      { op: "oldCall", tool: "skill_demo_v" },
      { op: "write", files: { "index.js": `export default [ (;` } },
      load,
    ],
  },
  console_output: one(
    `console.log("a skill says hello");\nconsole.error("and on stderr");\nexport default [${tool("p", `async () => { console.log("while running"); return { content: "printed" }; }`)}];`,
    [load, call("p")],
  ),
  no_entry: { files: { "notes.txt": "x" }, steps: [load] },
};

// ── Speech ──────────────────────────────────────────────────────────────────

/** A package of a temporary node_modules, whose behaviour `config.json` beside the world sets. */
export const STAND_INS = {
  "node_modules/@huggingface/transformers/package.json": JSON.stringify({ name: "@huggingface/transformers", type: "module", main: "index.js" }),
  "node_modules/@huggingface/transformers/index.js": `import { appendFileSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
const root = new URL("../../../", import.meta.url);
const config = () => JSON.parse(readFileSync(new URL("config.json", root), "utf8")).transformers;
const log = (event) => appendFileSync(new URL("events.log", root), JSON.stringify(event) + "\\n");
if (config().broken) throw new Error("broken install");
log(["import", "transformers"]);
const envValues = {};
export const env = config().env === "frozen" ? Object.freeze({}) : config().env === "none" ? undefined : envValues;
let loads = 0;
let runs = 0;
const pipe = async (task, model) => {
  log(["pipeline", task, model, envValues.cacheDir]);
  const step = config().loads?.[loads++];
  if (step?.reject) throw new Error(step.reject);
  if (step?.notAFunction) return { nothing: true };
  return async (samples) => {
    const bytes = Buffer.from(samples.buffer, samples.byteOffset, samples.byteLength);
    log(["run", samples.constructor.name, samples.length, createHash("sha256").update(bytes).digest("hex"), Array.from(samples.slice(0, 8), String)]);
    const run = config().runs?.[runs++] ?? { ok: { text: "  heard it  " } };
    if (run.reject) throw new Error(run.reject);
    if (run.rejectValue !== undefined) throw run.rejectValue;
    if (run.textIsFunction) return { text: () => 1 };
    return run.ok;
  };
};
export const pipeline = config().pipeline === "none" ? undefined : config().pipeline === "number" ? 7 : pipe;
`,
  "node_modules/wavefile/package.json": JSON.stringify({ name: "wavefile", type: "module", main: "index.js" }),
  "node_modules/wavefile/index.js": `import { appendFileSync, readFileSync } from "node:fs";
const root = new URL("../../", import.meta.url);
const config = () => JSON.parse(readFileSync(new URL("config.json", root), "utf8")).wavefile;
const log = (event) => appendFileSync(new URL("events.log", root), JSON.stringify(event) + "\\n");
if (config().broken) throw new Error("broken wavefile");
log(["import", "wavefile"]);
const special = [0, -0, NaN, Infinity, -Infinity, 1e-45, -1.5, 0.1, 1 / 3];
class Wave {
  constructor(buffer) {
    log(["open", buffer.length, buffer.subarray(0, 4).toString("latin1")]);
    if (config().open === "throw") throw new Error("not a wav");
  }
  toBitDepth(depth) {
    log(["toBitDepth", depth]);
    if (config().bitDepth === "throw") throw new Error("no");
  }
  toSampleRate(rate) {
    log(["toSampleRate", rate]);
  }
  getSamples() {
    const { samples } = config();
    const Type = samples.type === "f32" ? Float32Array : Float64Array;
    const of = (values) => Type.from(values === "special" ? special : values === "minute" ? { length: 960000 } : values, values === "minute" ? (_, i) => ((i * 7919) % 65521) / 65521 - 0.5 : undefined);
    if (samples.channels) return samples.channels.map(of);
    return of(samples.values);
  }
}
export const WaveFile = config().shape === "default" || config().shape === "none" ? undefined : Wave;
export default config().shape === "default" ? { WaveFile: Wave } : {};
`,
};

const wav = (samples = { values: [0.1, 0.2, 0.3] }, more = {}) => ({ samples, ...more });
const speech = (transformers, wavefile, calls = [{}], env = {}) => ({ config: { transformers, wavefile }, calls, env });
const absent = null;

export const STT = {
  present: speech({}, wav(), [{}, {}]),
  float32: speech({}, wav({ type: "f32", values: [0.25, -0.25] })),
  special_values_keep_every_bit: speech({}, wav({ values: "special" })),
  special_values_f32: speech({}, wav({ type: "f32", values: "special" })),
  stereo: speech({}, wav({ channels: [[1, 2, 3], [3, 2, 1]] })),
  stereo_f32: speech({}, wav({ type: "f32", channels: [[0.1, 0.5], [0.2]] })),
  one_channel_of_an_array: speech({}, wav({ channels: [[0.5]] })),
  no_channel: speech({}, wav({ channels: [] })),
  empty_samples: speech({}, wav({ values: [] })),
  a_minute: speech({}, wav({ values: "minute" })),
  model_and_cache_from_env: speech({}, wav(), [{}], { STT_MODEL: "  acme/tiny  ", STT_CACHE_DIR: "<root>/cache/../models" }),
  default_export_wave: speech({}, wav(undefined, { shape: "default" })),
  no_wave_file_export: speech({}, wav(undefined, { shape: "none" })),
  wave_missing: speech({}, absent),
  wave_broken: speech({}, wav(undefined, { broken: true })),
  wave_open_throws: speech({}, wav(undefined, { open: "throw" })),
  wave_depth_throws: speech({}, wav(undefined, { bitDepth: "throw" })),
  transformers_missing: speech(absent, wav(), [{}, {}]),
  transformers_broken: speech({ broken: true }, wav(), [{}, {}]),
  no_env: speech({ env: "none" }, wav()),
  frozen_env: speech({ env: "frozen" }, wav(), [{}, {}]),
  no_pipeline_export: speech({ pipeline: "none" }, wav()),
  pipeline_not_a_function: speech({ pipeline: "number" }, wav()),
  pipeline_result_not_a_function: speech({ loads: [{ notAFunction: true }] }, wav()),
  load_fails_then_succeeds: speech({ loads: [{ reject: "network blip" }] }, wav(), [{}, {}, {}]),
  run_rejects: speech({ runs: [{ reject: "model fell over" }, { rejectValue: "plain" }, { ok: { text: "again" } }] }, wav(), [{}, {}, {}]),
  odd_results: speech(
    { runs: [{ ok: null }, { ok: "a string" }, { ok: {} }, { ok: { text: null } }, { ok: { text: 5 } }, { textIsFunction: true }, { ok: { text: "   " } }, { ok: { text: "\ud800 lone" } }, {}] },
    wav(),
    [{}, {}, {}, {}, {}, {}, {}, {}],
  ),
  concurrent_calls_share_one_load: speech({}, wav(), [{ together: 3 }]),
};
