// The inputs of the recordings. Every value here is invented.

const text = (t) => ({ type: "text", text: t });
const tool = (name, over = {}) => ({ name, inputSchema: { type: "object", properties: {} }, ...over });
const ok = (result) => ({ result });

export const names = [
  ["files", ["search", "a.b", "a_b", "a b", "c"]],
  ["@scope/my server", ["do.thing", "läuft", "🚀 go", "x".repeat(80), "x".repeat(80) + "y"]],
  ["company-internal-tools", ["synchronize_repository_metadata_now", "synchronize_repository_metadata_later"]],
  ["", ["", "-", "_"]],
  ["s".repeat(70), ["t", "t", "u"]],
];

const outputSchema = { type: "object", properties: { n: { type: "number" } }, required: ["n"] };

export const servers = {
  rich: {
    list: ok({
      tools: [
        tool("plain"),
        tool("described", { description: "Says hello", inputSchema: { type: "object", properties: { zeta: { type: "string" }, alpha: { type: "number" }, deep: { type: "object", properties: { b: {}, a: {} } } }, required: ["zeta"] } }),
        tool("empty_description", { description: "" }),
        tool("dotted.name"),
        tool("dotted_name"),
        tool("структура"),
        tool("needs_task", { execution: { taskSupport: "required" } }),
        tool("shaped", { outputSchema }),
        tool("shaped_missing", { outputSchema }),
        tool("shaped_wrong", { outputSchema }),
        tool("shaped_failed", { outputSchema }),
        tool("multi"), tool("mixed"), tool("nothing"), tool("no_content"), tool("failing"),
        tool("rpc_error"), tool("bad_content"), tool("odd_block"), tool("bad_flag"),
      ],
    }),
    calls: {
      plain: ok({ content: [text("ok")] }),
      described: ok({ content: [text("hé 🚀")] }),
      "dotted.name": ok({ content: [text("dot")] }),
      dotted_name: ok({ content: [text("underscore")] }),
      shaped: ok({ content: [text("shaped")], structuredContent: { n: 1 } }),
      shaped_missing: ok({ content: [text("none")] }),
      shaped_wrong: ok({ content: [text("wrong")], structuredContent: { n: "one" } }),
      shaped_failed: ok({ content: [text("refused")], isError: true }),
      multi: ok({ content: [text("one"), text(""), text("three")] }),
      mixed: ok({ content: [
        { type: "image", mimeType: "image/png", data: "iVBORw0KGgo=" },
        { type: "audio", mimeType: "audio/wav", data: "AAAA" },
        { type: "resource_link", uri: "file:///x", name: "x", mimeType: "text/plain" },
        { type: "resource_link", uri: "file:///y", name: "y" },
        { type: "resource", resource: { uri: "file:///z", text: "z" } },
        text("after"),
      ] }),
      nothing: ok({ content: [] }),
      no_content: ok({ isError: false }),
      failing: ok({ content: [text("it failed")], isError: true }),
      rpc_error: { error: { code: -32000, message: "server broke", data: { why: "x" } } },
      bad_content: ok({ content: "not a list" }),
      odd_block: ok({ content: [{ type: "video", url: "x" }] }),
      bad_flag: ok({ content: [], isError: "yes" }),
    },
    invoke: [
      ["plain", {}], ["described", { zeta: "z", alpha: 2, deep: { b: 1, a: [null, true, 1.5] } }],
      ["empty_description", {}], ["dotted.name", {}], ["dotted_name", {}], ["структура", { "ключ": "значение" }],
      ["needs_task", {}], ["shaped", {}], ["shaped_missing", {}], ["shaped_wrong", {}], ["shaped_failed", {}],
      ["multi", {}], ["mixed", {}], ["nothing", {}], ["no_content", {}], ["failing", {}], ["rpc_error", {}],
      ["bad_content", {}], ["odd_block", {}], ["bad_flag", {}],
    ],
  },
  olderProtocol: { protocolVersion: "2024-11-05", list: ok({ tools: [tool("a")] }) },
  oldestProtocol: { protocolVersion: "2024-10-07", list: ok({ tools: [] }) },
  unknownProtocol: { protocolVersion: "1999-01-01", list: ok({ tools: [tool("a")] }) },
  initializeError: { init: { error: { code: -32603, message: "no thanks" } } },
  initializeExit: { init: "exit" },
  initializeSilent: { init: "silent", timeoutMs: 400 },
  listError: { list: { error: { code: -32601, message: "Method not found" } } },
  listExit: { list: "exit" },
  listSilent: { list: "silent", timeoutMs: 700 },
  listNotAnObjectSchema: { list: ok({ tools: [tool("a"), tool("b", { inputSchema: { type: "string" } })] }) },
  exitAtStart: { exitAtStart: true },
};

const meta = (over = {}) => ({ category: "unity-scene", requiresBridge: false, dangerous: false, readOnly: true, ...over });
const returns = (result) => ({ kind: "return", result });
const lease = "/nonexistent-sb/lease";
const real = "/nonexistent-sb/Game";

export const adapter = [
  ["plain", { behave: returns({ content: "done" }) }],
  ["with metadata", { behave: returns({ content: "done", isError: false, metadata: { executionTimeMs: 12, filesAffected: ["a", "b"], other: 1 } }) }],
  ["error result", { behave: returns({ content: "no", isError: true }) }],
  ["no flags at all", { metadata: { category: "file" }, behave: returns({ content: "x" }) }],
  ["dangerous writer", { metadata: meta({ category: "git", dangerous: true, readOnly: false }), behave: returns({ content: "x" }) }],
  ["dangerous reader", { metadata: meta({ category: "search", dangerous: true }), behave: returns({ content: "x" }) }],
  ["shadowed", { taken: true, behave: returns({ content: "x" }) }],
  ["throws", { behave: { kind: "throw", message: "bridge exploded" }, input: { a: "é".repeat(20) } }],
  ["throws long input", { behave: { kind: "throw", message: "nope" }, input: { blob: "x".repeat(900), tail: "🚀".repeat(10) } }],
  ["throws surrogates at the cut", { behave: { kind: "throw", message: "nope" }, input: { b: "🚀".repeat(400) } }],
  ["throws invalid_type", { behave: { kind: "throw", message: "invalid_type at x" }, input: { x: 1 } }],
  ["throws zod issues", { behave: { kind: "throw", message: "bad", issues: [
    { code: "invalid_type", expected: "string", received: "number", path: ["a", "b", 0], message: "Expected string" },
    { path: [], message: "root" },
    {},
  ] }, input: { a: 1 } }],
  ["declared coercion", { schema: { type: "object", properties: { n: { type: "integer" }, o: { type: "object" }, f: { type: "boolean" } } }, input: { n: "5", o: "{\"k\":1}", f: "true", keep: "1" }, behave: returns({ content: "x" }) }],
  ["redirected", { input: { projectPath: real, k: 1 }, context: { projectPath: lease, sourceProjectPath: real }, behave: returns({ content: "ran" }) }],
  ["redirected subtree", { input: { projectPath: `${real}/Assets` }, context: { projectPath: lease, sourceProjectPath: real }, behave: returns({ content: "ran" }) }],
  ["other tree", { input: { projectPath: "/nonexistent-sb/Other" }, context: { projectPath: lease, sourceProjectPath: real }, behave: returns({ content: "ran" }) }],
  ["other tree no lease", { input: { projectPath: "/nonexistent-sb/Other" }, context: { projectPath: real }, behave: returns({ content: "ran" }) }],
  ["non-string projectPath", { input: { projectPath: 7 }, behave: returns({ content: "ran" }) }],
  ["empty projectPath", { input: { projectPath: "" }, behave: returns({ content: "ran" }) }],
];

export const coercions = [
  { schema: { type: "object", properties: { a: { type: "number" }, b: { type: ["integer", "null"] }, c: { type: "array" }, d: { type: "object" }, e: { type: "boolean" }, s: { type: ["string", "number"] } } }, inputs: [
    { a: " 1 " }, { a: "1e3" }, { a: "0x10" }, { a: "" }, { a: "  " }, { a: "Infinity" }, { a: "-0" }, { a: "NaN" }, { b: "3.0" }, { b: "null" }, { c: " [1] " }, { c: "{}" }, { d: "null" }, { d: " {\"x\":[1]} " }, { e: " true" }, { e: "TRUE" }, { s: "5" }, { a: 5, c: [1] }, { zz: "1" },
  ] },
  { schema: { type: "object", properties: [{ type: "number" }] }, inputs: [{ 0: "4" }, { 1: "4" }] },
  { schema: { type: "object", properties: "no" }, inputs: [{ a: "1" }] },
  { schema: { properties: { a: null, b: 3, c: { type: 4 } } }, inputs: [{ a: "1", b: "1", c: "1" }] },
];

export const allowedPaths = [
  [undefined, "/w/p"], [[], "/w/p"], [["/w/p"], "/w/p"], [["/w/p"], "/w/p/x/.."], [["/w/p"], "/w/pq"], [["/w/p/"], "/w/p/a"], [["/w/a", "/w/b"], "/w/b/c"], [["/"], "/w"], [["rel"], "rel/x"],
];

export const alternatives = ["unity_create_gameobject", "unity_add_component", "unity_modify_component", "unity_set_transform", "unity_create_scene", "unity_scene_build", "unity_build_pipeline", "unity_create_prefab", "unity_delete_gameobject", "file_read", ""];

const manifest = (over = {}) => JSON.stringify({ name: "p", version: "1.0.0", description: "d", entry: "index.mjs", ...over });
const entry = (tools, how = "export const tools =") => `${how} ${tools};`;
const good = "[{ name: 'go', description: 'g', inputSchema: { type: 'object' }, execute: async () => ({ content: 'x' }) }]";

export const plugins = [
  ["good", { "a/plugin.json": manifest(), "a/index.mjs": entry(good) }],
  ["default export", { "a/plugin.json": manifest({ version: 2 }), "a/index.mjs": entry(good, "export default") }],
  ["no version", { "a/plugin.json": JSON.stringify({ name: "p", entry: "index.mjs" }), "a/index.mjs": entry(good) }],
  ["two plugins in byte order", { "b/plugin.json": manifest({ name: "bee" }), "b/index.mjs": entry(good), "B/x": "", "a/plugin.json": manifest({ name: "ay" }), "a/index.mjs": entry(good) }],
  ["same name twice", { "a/plugin.json": manifest(), "a/index.mjs": entry(good), "b/plugin.json": manifest(), "b/index.mjs": entry(good) }],
  ["no manifest", { "a/index.mjs": entry(good) }],
  ["broken manifest", { "a/plugin.json": "{ nope" }],
  ["null manifest", { "a/plugin.json": "null" }],
  ["array manifest", { "a/plugin.json": "[]" }],
  ["missing name", { "a/plugin.json": manifest({ name: undefined }), "a/index.mjs": entry(good) }],
  ["empty entry", { "a/plugin.json": manifest({ entry: "" }) }],
  ["numeric name", { "a/plugin.json": manifest({ name: 7 }), "a/index.mjs": entry(good) }],
  ["bad name", { "a/plugin.json": manifest({ name: "a b" }), "a/index.mjs": entry(good) }],
  ["long name", { "a/plugin.json": manifest({ name: "n".repeat(33) }), "a/index.mjs": entry(good) }],
  ["escaping entry", { "a/plugin.json": manifest({ entry: "../x.mjs" }), "x.mjs": "" }],
  ["missing entry file", { "a/plugin.json": manifest() }],
  ["no tools", { "a/plugin.json": manifest(), "a/index.mjs": "export const nothing = 1;" }],
  ["tools not a list", { "a/plugin.json": manifest(), "a/index.mjs": entry("{}") }],
  ["incomplete tool", { "a/plugin.json": manifest(), "a/index.mjs": entry("[{ name: 'x' }]") }],
  ["null tool", { "a/plugin.json": manifest(), "a/index.mjs": entry("[null]") }],
  ["bad tool name", { "a/plugin.json": manifest(), "a/index.mjs": entry(good.replace("'go'", "'g o'")) }],
  ["import throws", { "a/plugin.json": manifest(), "a/index.mjs": "throw new Error('at import');" }],
  ["empty list", { "a/plugin.json": manifest(), "a/index.mjs": entry("[]") }],
];
