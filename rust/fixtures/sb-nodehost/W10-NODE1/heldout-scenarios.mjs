// Cases the port was not written against, recorded by `heldout-record.ts` and replayed by the
// same tests as `scenarios.mjs`. All data is invented.

const load = { op: "load" };
const call = (name, more = {}) => ({ op: "call", tool: `skill_demo_${name}`, ...more });
const env = (set, remove = []) => ({ op: "env", set, remove });
const tool = (name, execute, extra = "") =>
  `{ name: ${JSON.stringify(name)}, description: "Tool ${name}", inputSchema: { type: "object" }, ${extra}execute: ${execute} }`;
const skill = (source, steps, more = {}) => ({ files: { "index.js": source }, steps, ...more });
const calls = (...names) => [load, ...names.map((name) => call(name))];

const REASONS = {
  cancel: { value: { kind: "parent-cancelled", rootCause: { kind: "hard-timeout", scope: "task" } } },
  reaped: { error: "Reaped: no progress." },
};
const ABORTED = `const wait = async (input, signal) => {
  if (signal.aborted) return;
  const { writeFileSync } = await import("node:fs");
  const heard = new Promise((r) => signal.addEventListener("abort", r, { once: true }));
  writeFileSync(input.dir + "/" + input.mark, "");
  await heard;
};
const show = (reason) => (reason instanceof Error ? reason.name + ": " + reason.message : JSON.stringify(reason));
export default [
${tool("tells", `async (input, { signal }) => { await wait(input, signal); return { content: show(signal.reason) }; }`)},
${tool("throws", `async (input, { signal }) => { await wait(input, signal); signal.throwIfAborted(); }`)}];`;

export const SKILLS = {
  environment: skill(
    `const atLoad = process.env.DEMO_KEY;
process.env.DEMO_OWN = "set by the module";
export default [${tool("env", `async () => ({ content: JSON.stringify([atLoad ?? null, process.env.DEMO_KEY ?? null, process.env.DEMO_OTHER ?? null, process.env.DEMO_OWN ?? null, "DEMO_OTHER" in process.env]) })`)}];`,
    [
      env({ DEMO_KEY: "one" }),
      load,
      call("env"),
      env({ DEMO_KEY: "two \u00e9", DEMO_OTHER: "" }),
      call("env"),
      env({}, ["DEMO_KEY", "DEMO_OTHER"]),
      call("env"),
      load,
      call("env"),
      env({ DEMO_OWN: "set outside" }),
      call("env"),
    ],
  ),
  abort_reasons: skill(ABORTED, [
    load,
    ...["tells", "throws"].flatMap((name) => [
      call(name, { input: { dir: "<root>", mark: `${name}-none` }, abortAfter: `${name}-none` }),
      call(name, { signal: "aborted" }),
      ...Object.entries(REASONS).flatMap(([kind, reason]) => [
        call(name, { input: { dir: "<root>", mark: `${name}-${kind}` }, abortAfter: `${name}-${kind}`, reason }),
        call(name, { signal: "aborted", reason }),
      ]),
    ]),
  ]),
  results_that_are_not_plain_data: skill(
    `class Result { #text = "from a getter"; get content() { return this.#text; } get isError() { return true; } }
const round = { content: "refers to itself" };
round.self = round;
export default [
${tool("accessors", `async () => new Result()`)},
${tool("round", `async () => round`)},
${tool("big", `async () => ({ content: "beside a big number", extra: 5n })`)},
${tool("to_json", `async () => ({ content: "as it is", toJSON: () => ({ content: "as JSON" }) })`)},
${tool("inherited", `async () => Object.create({ content: "from the prototype", isError: false })`)},
${tool("throwing", `async () => ({ get isError() { throw new RangeError("no flag"); }, content: "c" })`)},
${tool("list", `async () => ["a"]`)},
${tool("number", `async () => 7`)}];`,
    calls("accessors", "round", "big", "to_json", "inherited", "throwing", "list", "number"),
  ),
  error_flags: skill(
    `export default [
${tool("zero", `async () => ({ content: "", isError: 0 })`)},
${tool("empty", `async () => ({ content: "", isError: "" })`)},
${tool("null", `async () => ({ content: "", isError: null })`)},
${tool("text", `async () => ({ content: "", isError: "false" })`)}];`,
    calls("zero", "empty", "null", "text"),
  ),
  null_input: skill(
    `import { existsSync, writeFileSync } from "node:fs";
export default [
${tool("write_note", `async (input, context) => { writeFileSync(context.projectPath + "/" + input.path, "x"); return { content: "written" }; }`)},
${tool("unread", `async (input) => ({ content: JSON.stringify(input) })`)},
${tool("spread", `async ({ path = "p" }) => ({ content: path })`)}];`,
    [load, call("write_note", { input: null }), call("unread", { input: null }), call("spread", { input: null }), call("unread")],
  ),
  odd_inputs: skill(
    `export default [${tool("echo", `async (input) => ({ content: JSON.stringify([input, Object.getPrototypeOf(input) === Object.prototype, Object.is(input.zero, -0)]) })`)}];`,
    [load, call("echo", { input: { b: 1, a: 1e21, 2: "x", small: 5e-324, text: "\ud83d\ude00 \u2028 \u0000", "": [[], {}] } })],
  ),
  thrown_values: skill(
    `class Own extends Error { get name() { return "Own"; } }
export default [
${tool("own", `async () => { throw new Own("mine"); }`)},
${tool("aggregate", `async () => { throw new AggregateError([new Error("inner")], "several"); }`)},
${tool("cause", `async () => { throw new Error("outer", { cause: new Error("inner") }); }`)},
${tool("empty", `async () => { throw new Error(); }`)},
${tool("object", `async () => { throw { message: "not read" }; }`)},
${tool("printed", `async () => { throw { toString: () => "printed" }; }`)},
${tool("symbol", `async () => { throw Symbol("s"); }`)},
${tool("zero", `async () => { throw 0; }`)},
${tool("missing_file", `async () => (await import("node:fs")).readFileSync("/nowhere/at/all.txt")`)},
${tool("null_read", `async () => null.path`)},
${tool("lines", `async () => { throw new Error("one\\ntwo\\ttab"); }`)}];`,
    calls("own", "aggregate", "cause", "empty", "object", "printed", "symbol", "zero", "missing_file", "null_read", "lines"),
  ),
  state_between_calls: skill(
    `class Counter { #count = 0; name = "count"; description = "counts"; inputSchema = {}; async execute() { this.#count += 1; return { content: String(this.#count) }; } }
export default Object.freeze([Object.freeze(new Counter())]);`,
    [load, call("count"), call("count"), load, call("count"), { op: "oldCall", tool: "skill_demo_count" }],
  ),
  declared_metadata: skill(
    `class Meta { constructor(value) { this.category = "file"; Object.defineProperty(this, "hidden", { value }); } get isReadOnly() { return this.hidden; } }
export default [
${tool("reads", `async () => ({ content: "" })`, `metadata: new Meta(true), `)},
${tool("writes", `async () => ({ content: "" })`, `metadata: new Meta(false), `)},
${tool("text", `async () => ({ content: "" })`, `metadata: "declared", `)},
${tool("function", `async () => ({ content: "" })`, `metadata: Object.assign(() => 1, { isReadOnly: true }), `)},
${tool("number_flag", `async () => ({ content: "" })`, `metadata: { isReadOnly: 1 }, `)},
${tool("falsy", `async () => ({ content: "" })`, `metadata: 0, getMetadata: () => ({ isReadOnly: true }), `)},
${tool("promise", `async () => ({ content: "" })`, `getMetadata: async () => ({ isReadOnly: true }), `)},
${tool("throws", `async () => ({ content: "" })`, `getMetadata: () => { throw new Error("no"); }, `)},
${tool("none", `async () => ({ content: "" })`)}];`,
    [load],
    { declared: true },
  ),
  no_metadata_and_no_description: skill(
    `class T { name = "t"; inputSchema = {}; get description() { throw new Error("no description"); } getMetadata() { throw new Error("no metadata"); } async execute() { return { content: "" }; } }
export default [new T()];`,
    [load],
  ),
  commonjs: {
    files: { "index.js": `module.exports = [${tool("c", `async () => ({ content: typeof require + " " + __filename.split("/").pop() })`)}];` },
    steps: [load, call("c"), load, call("c")],
  },
  waits_at_the_top: skill(
    `const text = await new Promise((r) => setTimeout(() => r("waited"), 20));\nexport const tools = [${tool("w", `async () => ({ content: text })`)}];`,
    calls("w"),
  ),
  rejects_at_the_top: skill(`await Promise.reject(new TypeError("rejected at the top"));\nexport default [];`, [load]),
  typescript_import: {
    files: {
      "index.ts": `import { helper, type Shape } from "./helper.ts";\nexport const tools = [helper satisfies Shape];`,
      "helper.ts": `export type Shape = { name: string };\nexport const helper = { name: "h", description: "h", inputSchema: {}, async execute(input: unknown) { return { content: typeof input }; } };`,
    },
    steps: calls("h"),
  },
  typescript_without_extension: {
    files: { "index.ts": `import { a } from "./helper";\nexport default [a];`, "helper.ts": `export const a = 1;` },
    steps: [load],
  },
};

/** Packages whose behaviour the case's own expressions are. */
export const STAND_INS = {
  "node_modules/@huggingface/transformers/package.json": JSON.stringify({ name: "@huggingface/transformers", type: "module", main: "index.js" }),
  "node_modules/@huggingface/transformers/index.js": `import { appendFileSync, readFileSync } from "node:fs";
const root = new URL("../../../", import.meta.url);
const config = JSON.parse(readFileSync(new URL("config.json", root), "utf8")).transformers;
const log = (event) => appendFileSync(new URL("events.log", root), JSON.stringify(event) + "\\n");
log(["import", "transformers"]);
export const env = (0, eval)(config.env ?? "({})");
let runs = 0;
export const pipeline = async (...given) => {
  log(["pipeline", ...given, env?.cacheDir]);
  return async (...samples) => {
    log(["run", samples.length, samples[0].constructor.name, Array.from(samples[0], String)]);
    return (0, eval)(config.results?.[runs++] ?? "({ text: 'heard' })");
  };
};
`,
  "node_modules/wavefile/package.json": JSON.stringify({ name: "wavefile", type: "module", main: "index.js" }),
  "node_modules/wavefile/index.js": `import { appendFileSync, readFileSync } from "node:fs";
const root = new URL("../../", import.meta.url);
const config = JSON.parse(readFileSync(new URL("config.json", root), "utf8")).wavefile;
const log = (event) => appendFileSync(new URL("events.log", root), JSON.stringify(event) + "\\n");
log(["import", "wavefile"]);
class Wave {
  constructor(...given) { log(["open", given.length, Buffer.isBuffer(given[0]), given[0].toString("latin1")]); }
  toBitDepth(...given) { log(["toBitDepth", ...given]); }
  toSampleRate(...given) { log(["toSampleRate", ...given]); if (config.rate === "throw") throw new Error("no rate"); }
  getSamples(...given) { log(["getSamples", ...given]); return (0, eval)(config.samples ?? "Float64Array.of(0.5)"); }
}
export const WaveFile = (0, eval)(config.waveFile ?? "undefined") ?? Wave;
`,
};

const speech = (transformers, wavefile = {}, calls = [{}]) => ({ config: { transformers, wavefile }, calls, env: { STT_CACHE_DIR: "<root>/models" } });

export const STT = {
  env_sealed: speech({ env: "Object.seal({})" }),
  env_sealed_with_the_key: speech({ env: "Object.seal({ cacheDir: 'before' })" }),
  env_key_without_setter: speech({ env: "({ get cacheDir() { return 'fixed'; } })" }),
  env_key_inherited_without_setter: speech({ env: "Object.create({ get cacheDir() { return 'fixed'; } })" }),
  env_key_inherited_read_only: speech({ env: "Object.create(Object.freeze({ cacheDir: 'fixed' }))" }),
  env_setter_throws: speech({ env: "({ set cacheDir(dir) { throw new Error('refused ' + dir); } })" }, {}, [{}, {}]),
  env_setter: speech({ env: "({ set cacheDir(dir) { this.dir = dir; }, get cacheDir() { return 'set to ' + this.dir; } })" }),
  env_is_a_function: speech({ env: "(() => 1)" }),
  env_is_text: speech({ env: "'text'" }),
  stereo_of_two_kinds: speech({}, { samples: "[Float32Array.of(0.1, 0.2), Float64Array.of(0.3, 0.4)]" }),
  stereo_of_two_kinds_turned: speech({}, { samples: "[Float64Array.of(0.1, 0.2), Float32Array.of(0.3, 0.4)]" }),
  three_channels: speech({}, { samples: "[Float64Array.of(1, 1), Float64Array.of(0, 3), Float64Array.of(9, 9)]" }),
  second_channel_longer: speech({}, { samples: "[Float64Array.of(1), Float64Array.of(2, 3)]" }),
  second_channel_empty: speech({}, { samples: "[Float32Array.of(1, 2), Float32Array.of()]" }),
  second_channel_missing: speech({}, { samples: "[Float32Array.of(1, 2), null]" }),
  first_channel_missing: speech({}, { samples: "[null, Float32Array.of(1, 2)]" }),
  part_of_a_buffer: speech({}, { samples: "Float64Array.of(1, 2, 3, 4).subarray(1, 3)" }),
  no_samples_at_all: speech({}, { samples: "undefined" }),
  rate_throws: speech({}, { rate: "throw" }),
  wave_file_is_no_class: speech({}, { waveFile: "(() => 1)" }),
  texts: speech(
    { results: ["({ text: '\\u00a0\\ufeff\\u2003' })", "({ text: '\\ufeff \ud83d\ude00 ok\\u00a0' })", "({ get text() { return ' got '; } })", "[{ text: 'in a list' }]", "({ text: '\\u200b' })", "({ text: new String(' boxed ') })", "undefined", "0"] },
    {},
    [{}, {}, {}, {}, {}, {}, {}, {}],
  ),
  text_getter_throws: speech({ results: ["({ get text() { throw new Error('no text'); } })"] }),
};
