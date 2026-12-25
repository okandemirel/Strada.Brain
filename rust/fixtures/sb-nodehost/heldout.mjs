// Inputs drawn from a seed, written after the port was: what `record.ts` records with SB_SEED.
import { random } from "../../crates/sb-replay/node/recorder.mjs";

export function drawn(seed) {
  const next = random(seed);
  const pick = (list) => list[Math.floor(next() * list.length)];
  const many = (most, make) => Array.from({ length: Math.floor(next() * (most + 1)) }, make);
  const chars = ["a", "B", "7", "_", "-", ".", " ", "/", "@", "é", "ß", "İ", "本", "🚀", ":", "\t"];
  const word = (most) => many(most, () => pick(chars)).join("");
  const stem = () => (next() < 0.3 ? "x".repeat(50 + Math.floor(next() * 30)) : "") + word(12);
  const scalar = () => pick(["1", "-2.5", "1_000", "0b11", " 7\n", "+3", ".5", "5.", "1e400", "true", "false", "True", "null", "[1,2]", "{\"a\":1}", "[", "{}", "", "[]", "\"s\"", "12abc", 4, true, null]);
  const declared = () => pick(["number", "integer", "boolean", "object", "array", "string", "null", ["object", "null"], ["string", "object"], ["integer", "string"]]);
  const names = Array.from({ length: 80 }, (_, i) => [word(10) + (i % 3), many(6, stem).concat(next() < 0.5 ? ["a.b", "a_b"] : [])]);
  const coercions = Array.from({ length: 60 }, () => ({
    schema: { type: "object", properties: { a: { type: declared() }, b: { type: declared() }, c: {} } },
    inputs: Array.from({ length: 4 }, () => ({ a: scalar(), b: scalar(), c: scalar() })),
  }));
  const segment = () => pick(["w", "p", "..", ".", "", "P", "x y"]);
  const path = () => (next() < 0.8 ? "/" : "") + Array.from({ length: 1 + Math.floor(next() * 4) }, segment).join("/");
  const allowedPaths = Array.from({ length: 120 }, () => [many(3, path), path() || "p"]);
  const block = () => pick([
    { type: "text", text: word(8) },
    { type: "text", text: 4 },
    { type: "image", mimeType: pick(["image/png", ""]), data: pick(["AAAA", "AA==", "A", "AA AA", "@@@@", ""]) },
    { type: "audio", data: "AAAA" },
    { type: "resource_link", uri: "file:///r", name: pick(["n", 3]) },
    { type: "resource", resource: pick([{ uri: "u", text: "t" }, { uri: "u", blob: "??" }, { uri: "u" }]) },
    { type: "text", text: "t", annotations: pick([{ priority: 2 }, { audience: ["user", "robot"] }, { lastModified: "2025-02-30T00:00:00Z" }, { lastModified: "2024-02-29T10:00:00+03:00" }, 5]) },
    { type: pick(["video", 7]) },
    pick([null, "x", []]),
  ]);
  const answer = () => {
    const result = { content: many(3, block) };
    if (next() < 0.3) result.isError = pick([true, false, "no", null]);
    if (next() < 0.1) result.content = pick([null, {}, "x"]);
    if (next() < 0.1) result.structuredContent = pick([[], 3, { a: 1 }]);
    if (next() < 0.1) result._meta = pick([{ progressToken: 1.5 }, { progressToken: "t" }, 4]);
    return { result };
  };
  const listed = () => {
    const bad = pick([
      { inputSchema: { type: "object", properties: { a: 1 } } },
      { inputSchema: { type: "object", required: [1] } },
      { inputSchema: null },
      { name: 5 },
      { description: 5 },
      { execution: { taskSupport: "maybe" } },
      { outputSchema: { type: "array" } },
      { annotations: { readOnlyHint: "y" } },
      { icons: [{}] },
      { inputSchema: { type: "object", properties: { a: {}, b: [] }, additionalProperties: false } },
    ]);
    return { result: { tools: [{ name: "ok", inputSchema: { type: "object" } }, { name: "t", inputSchema: { type: "object" }, ...bad }] } };
  };
  const calls = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`t${i}`, answer()]));
  const servers = {
    answers: {
      list: { result: { tools: Object.keys(calls).map((name) => ({ name, inputSchema: { type: "object" } })) } },
      calls,
      invoke: Object.keys(calls).map((name) => [name, { v: scalar() }]),
    },
    ...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`list${i}`, { list: listed() }])),
  };
  const adapter = Array.from({ length: 60 }, (_, i) => {
    const throwing = next() < 0.4;
    const inside = () => pick(["/nonexistent-sb/lease", "/nonexistent-sb/lease/a", "/nonexistent-sb/Game", "/nonexistent-sb/Game/b/..", "/nonexistent-sb/else", "rel", ""]);
    return [`drawn ${i}`, {
      schema: { type: "object", properties: { a: { type: declared() } } },
      metadata: { category: pick(["file", "search", "shell", "git", "browser", "unity", "dotnet", "analysis", "strata", "advanced", "x"]), requiresBridge: false, dangerous: next() < 0.5, readOnly: next() < 0.5 },
      input: next() < 0.5 ? { a: scalar(), projectPath: inside() } : { a: scalar(), big: word(3).repeat(Math.floor(next() * 300)) },
      context: next() < 0.7 ? { projectPath: "/nonexistent-sb/lease", sourceProjectPath: "/nonexistent-sb/Game" } : { projectPath: "/nonexistent-sb/Game" },
      behave: throwing
        ? { kind: "throw", message: pick(["boom", "ZodError: x", word(20)]), ...(next() < 0.4 ? { issues: many(3, () => ({ code: pick(["a", "invalid_type"]), path: many(2, () => word(4)), message: word(6), ...(next() < 0.5 ? { expected: "string", received: "number" } : {}) })) } : {}) }
        : { kind: "return", result: { content: word(20), ...(next() < 0.5 ? { isError: next() < 0.5 } : {}) } },
    }];
  });
  return { names, coercions, allowedPaths, servers, adapter, alternatives: [], plugins: [] };
}
