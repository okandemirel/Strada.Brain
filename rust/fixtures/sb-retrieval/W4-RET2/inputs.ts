// The inputs: fixed ones that reach the named branches, and seeded random ones.
type Case = [string, string, any];
type Rnd = () => number;

const pkg = { name: "strada.core", path: "/pkgs/core", version: "1.2.3" };

const pick = <T>(r: Rnd, list: T[]): T => list[Math.floor(r() * list.length)]!;
const int = (r: Rnd, n: number) => Math.floor(r() * n);
const many = <T>(r: Rnd, max: number, make: (i: number) => T) => Array.from({ length: int(r, max + 1) }, (_, i) => make(i));

const WORDS = ["pool", "System", "IComponent", "damage", "the", "a", "é", "İstanbul", "😀", "straße", "Kelvin K", "x_1", "42", "-", "::", "\t", "ſ"];
const words = (r: Rnd, max: number) => many(r, max, () => pick(r, WORDS)).join(pick(r, [" ", " ", ".", ""]));

const MARKS = ["# ", "## ", "### ", "#### ", "##### ", "#", " # ", "#\t", "#\u00a0", "", "", "", "\n", "\n\n", "```", "- "];
const markdown = (r: Rnd) => many(r, 24, () => pick(r, MARKS) + words(r, 9)).join(pick(r, ["\n", "\n", "\r\n", "\n\n"]));

const XML = [
  "/// <summary>", "/// </summary>", "///", "  /// Pools objects for reuse across scenes.", '/// <param name="size">how many</param>',
  "/// <returns>the pool</returns>", "/// <remarks>Thread safe.</remarks>", '/// See <see cref="ObjectPool{T}"/> and <see cref="X" />.',
  "public class ObjectPool", "  public static async Task<int> Rent(int n)", "protected override void OnDestroy()", "internal struct Slot",
  "public Dictionary<string, int> Map => map;", "private int count;", "public enum Kind", "public event Action Changed;", "", "// plain", "[Serializable]", "public abstract class Base<T>",
];
const xml = (r: Rnd) => many(r, 18, () => pick(r, XML)).join(pick(r, ["\n", "\r\n"]));

const EXAMPLE = [
  "[Test]", "[TestCase(1, 2)]", "[UnityTest]", "[Test, Category(\"slow\")]", "[SetUp]", "public void Spawns_one()", "    public async Task Loads()",
  "public IEnumerator Waits()", "{", "}", "    var pool = new ObjectPool();", "", "private void Helper()", "// 😀 note",
];
const example = (r: Rnd) => many(r, 20, () => pick(r, EXAMPLE)).join(pick(r, ["\n", "\r\n", "\n\n"]));

const code = (r: Rnd, id: string, content = words(r, 30)) => ({
  chunk: { id, filePath: `/game/Assets/${id}.cs`, content, contentHash: "h", indexedAt: 1, kind: pick(r, ["class", "method", "struct", "file_header"]), startLine: 1 + int(r, 9), endLine: 20, language: "csharp", ...(r() < 0.6 ? { symbol: pick(r, ["PoolSystem", "Damage", "", "é"]) } : {}) },
  vectorScore: r(), finalScore: r(),
});
const doc = (r: Rnd, id: string, content = words(r, 30)) => {
  const framework = r() < 0.7;
  return {
    chunk: {
      id, content, contentHash: "h", filePath: `/pkgs/${id}.md`, indexedAt: 1, kind: pick(r, ["markdown", "readme", "changelog", "xml_doc", "api_doc", "license"]),
      ...(r() < 0.7 ? { title: pick(r, ["Pooling", "Damage System", "", "İ"]) } : {}),
      ...(r() < 0.5 ? { hierarchy: many(r, 3, () => pick(r, ["Pool", "Guide", "The Damage"])) } : {}),
      ...(framework ? { packageName: "strada.core", packageVersion: "1.0.0", docSource: pick(r, ["framework_readme", "framework_docs", "xml_doc_comment", "framework_example", "framework_changelog", "api_summary", "project_readme", "project_docs", "other"]) } : {}),
    },
    vectorScore: r(), finalScore: r(),
  };
};
const results = (r: Rnd, contentMax: number) =>
  many(r, 5, (i) => (r() < 0.5 ? code : doc)(r, `c${i}`, "x".repeat(int(r, contentMax)) + words(r, 6)));

const rerankInput = (r: Rnd) => ({ query: words(r, 5), hits: many(r, 6, (i) => { const made = (r() < 0.5 ? code : doc)(r, `h${i}`); return { id: made.chunk.id, chunk: made.chunk, score: pick(r, [r(), 1.4, 0, -0.2]) }; }) });

const budget = (r: Rnd) => (r() < 0.25 ? undefined : { maxTokens: pick(r, [0, 1, 3, 12, 40, 80, 150, 151, 300, 302, 600, 4000, -5, 2.5]), truncationStrategy: pick(r, ["drop_lowest", "truncate_content", "none"]), contextLines: 2 });
const formatInput = (r: Rnd) => ({ results: results(r, pick(r, [5, 80, 700, 2500])), budget: budget(r), ...(r() < 0.4 ? { contextMaxTokens: pick(r, [1, 50, 200, 9000]) } : {}) });

const KEYS = ["anthropicApiKey", "openaiApiKey", "deepseekApiKey", "qwenApiKey", "kimiApiKey", "minimaxApiKey", "groqApiKey", "mistralApiKey", "togetherApiKey", "fireworksApiKey", "geminiApiKey"];
const CHAIN = ["openai", " Gemini ", "OLLAMA", "kimi", "claude", "deepseek", "mistral", "together", "fireworks", "qwen", "groq", "nope", "constructor", "", " "];
const resolveInput = (r: Rnd) => {
  const input: any = { rag: { provider: pick(r, ["auto", "auto", "auto", "openai", "gemini", "mistral", "ollama", "deepseek", "qwen", "together", "fireworks"]) } };
  for (const key of KEYS) if (r() < 0.25) input[key] = r() < 0.1 ? "" : `key-${key}`;
  if (r() < 0.6) input.providerChain = many(r, 4, () => pick(r, CHAIN)).join(",");
  if (r() < 0.4) input.rag.model = pick(r, ["text-embedding-3-large", "TEXT-EMBEDDING-3-small", "bge-m3:latest", "custom-model", ""]);
  if (r() < 0.4) input.rag.dimensions = pick(r, [256, 512, 768, 1536, 3072, 100, 0]);
  if (r() < 0.2) input.rag.baseUrl = "http://127.0.0.1:9/v1";
  return input;
};

const codecPayload = (r: Rnd) => {
  const dimensions = int(r, 4);
  return {
    providerName: pick(r, ["OpenAI:m", "ollama:é", "", "😀"]),
    dimensions,
    entries: many(r, 4, (i) => ({ key: pick(r, ["", "k", "é😀", "0".repeat(64)]) + i, embedding: Array.from({ length: r() < 0.08 ? dimensions + 1 : dimensions }, () => pick(r, [r() - 0.5, 0, 1e300, -1.5])) })),
  };
};

const le = (n: number) => { const b = Buffer.alloc(4); b.writeUInt32LE(n >>> 0); return b.toString("hex"); };
const header = (dims: number, count: number, name: number) => "31424345" + le(1) + le(dims) + le(count) + le(name);

export function fixedPure(): Case[] {
  const out: Case[] = [
    ["encode-empty", "encodeCache", { providerName: "p", dimensions: 3, entries: [] }],
    ["encode-short-row", "encodeCache", { providerName: "p", dimensions: 3, entries: [{ key: "k", embedding: [1, 2] }] }],
    ["encode-negative-size", "encodeCache", { providerName: "p", dimensions: -100, entries: [{ key: "k", embedding: [] }] }],
    ["decode-short", "decodeCache", { hex: "3142" }],
    ["decode-magic", "decodeCache", { hex: "00".repeat(20) }],
    ["decode-version", "decodeCache", { hex: "31424345" + le(2) + le(1) + le(0) + le(0) }],
    ["decode-name-past-end", "decodeCache", { hex: header(1, 0, 4) + "70" }],
    ["decode-truncated", "decodeCache", { hex: header(2, 1, 0) + le(1) + "6b" + "00".repeat(15) }],
    ["decode-huge", "decodeCache", { hex: header(4294967295, 4294967295, 0) + le(4294967295) }],
    ["decode-trailing", "decodeCache", { hex: header(1, 0, 1) + "70" + "ffff" }],
    ["decode-bad-utf8", "decodeCache", { hex: header(0, 1, 2) + "c328" + le(2) + "f09f" }],
    ["hash-basic", "hashEmbed", { options: {}, texts: ["public class Foo_bar {}", "", "  ++  ", "İstanbul Kelvin K ſ 😀"] }],
    ["hash-dims", "hashEmbed", { options: { dimensions: 8 }, texts: ["a a a", "b"] }],
    ["hash-bad-dims", "hashEmbed", { options: { dimensions: 2.5 }, texts: ["a"] }],
    ["hash-zero-dims", "hashEmbed", { options: { dimensions: 0 }, texts: [] }],
    ["md-sections", "chunkMarkdown", { content: "intro\n# A\none\n## B\ntwo\n### C\n\n#### D\nfour\n## E\n##### no\n# \u00a0\nz", path: "/p/README.md", pkg, source: "framework_readme" }],
    ["md-split", "chunkMarkdown", { content: `# Big\n\n${"a".repeat(30)}\n\n\n\n${"b".repeat(30)}\n\n${"c".repeat(90)}\n\nd`, path: "/p/CHANGELOG.md", pkg, source: "framework_changelog", max: 40 }],
    ["md-crlf", "chunkMarkdown", { content: "# T\r\nbody\r\n\r\n## U\u2028V\nx", path: "/p/a.md", pkg, source: "framework_docs" }],
    ["md-empty", "chunkMarkdown", { content: "\n\n# only\n", path: "/p/a.md", pkg, source: "project_readme" }],
    ["xml-all", "chunkXml", { content: XML.join("\n") + "\n/// trailing comment without a declaration", path: "/p/A.cs", pkg }],
    ["xml-short", "chunkXml", { content: "/// short\npublic class A\n/// a much longer comment here\n\nint x;", path: "/p/A.cs", pkg }],
    ["example-small", "chunkExample", { content: "class A {}", path: "/p/Examples/A.cs.cs", pkg }],
    ["example-methods", "chunkExample", { content: "using X;\n[Test]\n  public void One() {}\n[UnityTest]\n\n\n  public IEnumerator Two() {}\n[TestCase(1)] public void Three() {}\n[Test]\n public async Task Four() {}\n", path: "/p/Samples/B.cs", pkg, max: 10 }],
    ["example-none", "chunkExample", { content: "ab😀cd".repeat(9), path: "/p/Samples/C.cs", pkg, max: 3 }],
    ["rerank-empty", "rerankFramework", { query: "pool", hits: [] }],
    ["format-empty", "formatCode", { results: [] }],
    ["composite-empty", "formatComposite", { results: [] }],
    ["resolve-none", "resolve", { rag: { provider: "auto" } }],
    ["resolve-chain", "resolve", { rag: { provider: "auto" }, providerChain: "kimi,deepseek,openai", openaiApiKey: "o" }],
    ["resolve-unsupported", "resolve", { rag: { provider: "deepseek" }, deepseekApiKey: "d" }],
    ["resolve-ollama", "resolve", { rag: { provider: "ollama", model: "text-embedding-3-small", baseUrl: "http://h" } }],
    ["resolve-missing", "resolve", { rag: { provider: "openai" } }],
    ["resolve-large", "resolve", { rag: { provider: "openai", model: "text-embedding-3-large", dimensions: 512 }, openaiApiKey: "o" }],
    ["resolve-missing-in-chain", "resolve", { rag: { provider: "auto", model: "m" }, providerChain: "openai,mistral,ollama" }],
  ];
  return out;
}

export function randomPure(r: Rnd, each: number): Case[] {
  const out: Case[] = [];
  const add = (op: string, make: () => any, count = each) => {
    for (let i = 0; i < count; i++) out.push([`${op}-${i}`, op, make()]);
  };
  add("encodeCache", () => codecPayload(r));
  add("decodeCache", () => {
    const hex = header(int(r, 3), int(r, 3), int(r, 3)) + many(r, 40, () => pick(r, ["00", "01", "02", "41", "ff"])).join("");
    return { hex: r() < 0.3 ? hex.slice(0, int(r, hex.length) & ~1) : hex };
  });
  add("hashEmbed", () => ({ options: { dimensions: pick(r, [1, 7, 256, 3]) }, texts: many(r, 3, () => words(r, 12)) }));
  add("chunkMarkdown", () => ({ content: markdown(r), path: "/p/x.md", pkg, source: pick(r, ["framework_readme", "framework_changelog", "framework_docs", "project_docs"]), ...(r() < 0.7 ? { max: pick(r, [1, 10, 40, 200, 2000]) } : {}) }));
  add("chunkXml", () => ({ content: xml(r), path: "/p/é.cs", pkg }));
  add("chunkExample", () => ({ content: example(r), path: pick(r, ["/p/Examples/A.cs", "B.cs", "/p/.cs/C", "/p/d/"]), pkg, ...(r() < 0.9 ? { max: pick(r, [0, 5, 60, 400]) } : {}) }));
  add("rerankFramework", () => rerankInput(r));
  add("formatCode", () => { const input = formatInput(r); input.results = input.results.filter((x: any) => x.chunk.startLine !== undefined || r() < 0.7); return input; });
  add("formatComposite", () => formatInput(r), each * 2);
  add("resolve", () => resolveInput(r), each * 2);
  return out;
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}) => ({ status, body: JSON.stringify(body), headers: { "content-type": "application/json", ...headers } });
const data = (...rows: [number, number[]][]) => ({ data: rows.map(([index, embedding]) => ({ index, embedding })), usage: { prompt_tokens: 3, total_tokens: 7 } });

export function fixedProviders(): Case[] {
  const openai = (name: string, texts: string[], replies: any[], options: any = {}): Case => [name, "provider", { kind: "openai", options: { apiKey: "test-key", ...options }, texts, replies }];
  const ollama = (name: string, texts: string[], replies: any[], options: any = {}): Case => [name, "provider", { kind: "ollama", options, texts, replies }];
  const cached = ([name, op, input]: Case, again: string[][]): Case => [name, op, { ...input, again }];
  return [
    openai("openai-empty", [], [json(200, {})]),
    openai("openai-order", ["a", "b", "é😀"], [json(200, data([2, [3]], [0, [1]], [1, [2]]))]),
    openai("openai-batches", ["a", "b", "c"], [json(200, data([0, [1]], [1, [2]])), json(200, { data: [{ index: 0, embedding: [3] }] })], { batchSize: 2, requestDimensions: 512, label: "Gemini", model: "g", baseUrl: "http://127.0.0.1:1/x" }),
    openai("openai-401", ["a"], [json(401, { error: { message: "bad key" } })]),
    openai("openai-retry", ["a"], [json(500, { error: "later" }, { "retry-after": "0" }), json(200, data([0, [0.5]]))], { dimensions: 9 }),
    openai("openai-not-json", ["a"], [{ status: 200, body: "<html>", headers: {} }]),
    openai("openai-no-data", ["a"], [json(200, { nope: 1 })]),
    openai("openai-null", ["a"], [json(200, null)]),
    openai("openai-data-object", ["a"], [json(200, { data: {} })]),
    ollama("ollama-empty", [], [json(200, {})]),
    ollama("ollama-batch", ["a", "b"], [json(200, { embeddings: [[1], [2]], prompt_eval_count: 5 })], { model: "bge-m3:latest" }),
    ollama("ollama-fallback", ["a", "b"], [json(404, { error: "no" }), json(200, { embedding: [1] }), json(200, { embedding: [2] })], { baseUrl: "http://127.0.0.1:2" }),
    ollama("ollama-both-fail", ["a", "b"], [{ status: 500, body: "boom — é", headers: {} }]),
    ollama("ollama-second-fails", ["a", "b"], [json(400, {}), json(200, { embedding: [1] }), { status: 503, body: "", headers: {} }]),
    ollama("ollama-unreachable", ["a"], [{ throw: "fetch failed" }], { model: "all-minilm" }),
    ollama("ollama-null", ["a"], [json(200, null), json(200, null)]),
    // Asked through the cache, which tells a vector that is missing from an empty one.
    cached(openai("openai-cached-no-vector", ["a", "b"], [json(200, { data: [{ index: 0, embedding: [1] }, { index: 1 }] }), json(200, data([0, [2]]))]), [["a"], ["b"], ["a", "b"]]),
    cached(openai("openai-cached-empty-vector", ["a"], [json(200, data([0, []]))]), [["a"]]),
    cached(ollama("ollama-cached-no-list", ["a"], [json(200, {}), json(200, { embeddings: null }), json(200, { embeddings: [[1]] })]), [["a"], ["a"]]),
    cached(ollama("ollama-cached-no-vector", ["a"], [json(404, {}), json(200, { error: "loading" })]), [["a"]]),
    ...cacheCases(),
    ...versionCases(),
  ];
}

function cacheCases(): Case[] {
  const make = (name: string, extra: any, steps: any[]): Case => [name, "cache", { name: "stub:m", dimensions: 3, ...extra, steps }];
  const legacy = (value: unknown) => ({ "embedding-cache.json": { text: typeof value === "string" ? value : JSON.stringify(value) } });
  const good = { version: 1, providerName: "stub:m", dimensions: 3, entries: [{ key: "k1", embedding: [1, 2, 3] }, { key: "k2", embedding: [4, null, "5"] }] };
  const load: any[] = [["initialize"], ["embed", ["a"]], ["shutdown"], ["file"]];
  return [
    make("cache-roundtrip", {}, [["initialize"], ["embed", []], ["embed", ["a", "bb", "a"]], ["embed", ["bb", "é😀"]], ["shutdown"], ["file"], ["reopen"], ["initialize"], ["embed", ["a", "bb", "new"]], ["shutdown"], ["file"]]),
    make("cache-evicts", { max: 2 }, [["embed", ["a", "b"]], ["embed", ["a", "c", "d"]], ["embed", ["b", "a"]], ["shutdown"], ["file"], ["reopen"], ["initialize"], ["embed", ["b", "a"]]]),
    make("cache-clean-shutdown", {}, [["initialize"], ["shutdown"], ["file"]]),
    make("cache-no-path", { persist: false }, [["initialize"], ["embed", ["a"]], ["shutdown"], ["file"]]),
    make("cache-errors", {}, [["embed", ["FAIL"]], ["embed", ["SHORT", "x"]], ["adopt", 0], ["dimensions"], ["adopt", 2.5], ["dimensions"], ["adopt", 5], ["dimensions"], ["embed", ["a"]], ["shutdown"], ["file"]]),
    make("cache-mismatched-row", { dimensions: 3 }, [["adopt", 7], ["embed", ["a"]], ["shutdown"]]),
    make("cache-garbage-binary", { files: { "embedding-cache.bin": { text: "garbage" } } }, load),
    make("cache-other-provider", { files: { "embedding-cache.bin": { hex: header(3, 0, 1) + "71" } } }, load),
    make("cache-legacy", { files: legacy(good) }, [["initialize"], ["shutdown"], ["file"]]),
    make("cache-legacy-other", { files: legacy({ ...good, dimensions: 4 }) }, load),
    make("cache-legacy-missing", { files: legacy({}) }, load),
    make("cache-legacy-null", { files: legacy("null") }, load),
    make("cache-legacy-number", { files: legacy("5") }, load),
    make("cache-legacy-broken", { files: legacy("{") }, load),
    make("cache-legacy-no-entries", { files: legacy({ providerName: "stub:m", dimensions: 3 }) }, load),
    make("cache-legacy-null-entry", { files: legacy({ providerName: "stub:m", dimensions: 3, entries: [null] }) }, load),
    make("cache-legacy-no-embedding", { files: legacy({ providerName: "stub:m", dimensions: 3, entries: [{ key: "k" }] }) }, [["initialize"], ["shutdown"], ["file"]]),
    make("cache-legacy-number-key", { files: legacy({ providerName: "stub:m", dimensions: 3, entries: [{ key: 5, embedding: [1, 2, 3] }] }) }, [["initialize"], ["shutdown"], ["file"]]),
    // An entry without a key keeps its place.
    make("cache-legacy-no-key", { max: 2, files: legacy({ ...good, entries: [good.entries[0], { embedding: [1, 2, 3] }] }) }, [["initialize"], ["embed", ["a", "b"]], ["embed", ["a", "b", "c"]], ["initialize"], ["shutdown"]]),
    make("cache-legacy-short-row-first", { files: legacy({ ...good, entries: [{ key: "k", embedding: [1, 2] }, { key: "z" }] }) }, [["initialize"], ["shutdown"], ["file"]]),
    make("cache-folder-as-file", { dirs: ["embedding-cache.bin"] }, load),
    make("cache-together", { max: 2 }, [["together", [["embed", ["a", "b"]], ["embed", ["b", "c"]], ["embed", ["a"]]]], ["embed", ["b", "c"]]]),
    make("cache-dir-in-the-way", { dirInTheWay: true }, [["initialize"], ["embed", ["a"]], ["shutdown"]]),
  ];
}

function versionCases(): Case[] {
  const files = {
    "core/package.json": '{"version":"2.0.1"}', "modules/package.json": "{ not json", "mcp/package.json": '{"version":7}',
    "none/readme": "x", "null/package.json": "null", "nover/package.json": "{}", "bom/package.json": '\ufeff{"version":"1"}',
    "obj/package.json": '{"version":{"a":1}}', "dir/package.json/x": "y",
  };
  const read = ["core", "modules", "mcp", "none", "null", "nover", "bom", "obj", "dir", "absent"];
  const deps = (more: any) => ({ coreInstalled: true, corePath: "core", modulesInstalled: true, modulesPath: "modules", mcpInstalled: true, mcpPath: "mcp", mcpVersion: null, ...more });
  return [
    ["versions-all", "versions", { files, read, deps: deps({}) }],
    ["versions-mcp-stated", "versions", { files, read: [], deps: deps({ mcpVersion: "9.9.9", modulesPath: "nover" }) }],
    ["versions-none", "versions", { files, read: [], deps: deps({ coreInstalled: false, modulesPath: "", mcpPath: null }) }],
  ];
}

// ─── worlds ──────────────────────────────────────────────────────────────────

const cs = (name: string, body: string) => `namespace G\n{\n    public class ${name}\n    {\n${body}\n    }\n}\n`;
const TRAY = cs("SeedTray", "        public int TraysPerShelf = 24;");
const WATER = cs("Watering", "        public int LitresPerDay = 3; // water");
const DAMAGE = cs("DamageSystem", "        public void Damage(IComponent pool) { }");
const BIG = cs("Trellis", Array.from({ length: 30 }, (_, i) => `        public void Vine${i}(int a)\n        {\n            var x = a * ${i} + 12345;\n        }`).join("\n"));

export function fixedWorlds(): Case[] {
  const world = (name: string, extra: any, steps: any[]): Case => [name, "pipeline", { config: { useHNSW: false }, store: "memory", ...extra, steps }];
  const project = [["write", "project/Assets/Tray.cs", TRAY], ["write", "project/Assets/Water.cs", WATER], ["write", "project/Library/Skip.cs", DAMAGE], ["write", "project/notes.md", "# n"]];
  const searches = [["search", "seed tray"], ["search", "water litre", { topK: 1 }], ["search", "seed", { minScore: -1, kinds: [] }], ["search", "seed", { minScore: -1, kinds: ["class"], topK: -1 }],
    ["search", "seed", { minScore: -1, topK: 2.5, candidateMultiplier: 1 }], ["search", "water", { filePattern: "**/Water.cs", filePatternRoot: "project" }], ["search", "water", { filePattern: "" }],
    ["search", "x", { queryEmbedding: [] }], ["search", "FAILEMBED"], ["search", "NOVEC"], ["search", "water", { filePattern: "a/**/**/**/**/**/**/**/**/**/x" }]];
  const core = [["write", "pkg/strada.core/README.md", "# Strada\npool and damage\n## Vine\nvine trellis"], ["write", "pkg/strada.core/CHANGELOG.md", "# 1.0\nseed"],
    ["write", "pkg/strada.core/src/Pool.cs", "/// <summary>A pool of water objects.</summary>\npublic class Pool {}"],
    ["write", "pkg/strada.core/Samples/Use.cs", "class Use { /* compost */ }"], ["write", "pkg/strada.core/Tests/T.cs", "/// <summary>Not indexed as docs here.</summary>\npublic class T {}"]];
  return [
    world("index-project", {}, [...project, ["initialize"], ["indexProject"], ...searches, ["format", "seed water", { minScore: -1 }], ["format", "seed water", { minScore: -1 }, { maxTokens: 10, truncationStrategy: "drop_lowest", contextLines: 2 }],
      ["indexProject"], ["delete", "project/Assets/Water.cs"], ["indexProject"], ["write", "project/Assets/Tray.cs", "// gone\n"], ["indexProject"], ["shutdown"]]),
    world("index-file", {}, [["initialize"], ["indexFile", "p/A.cs", TRAY], ["indexFile", "p/A.cs", TRAY], ["indexFile", "p/A.cs", DAMAGE], ["indexFile", "p/a.txt", TRAY], ["indexFile", "p/B.cs", ""], ["indexFile", "p/C.CS", BIG],
      ["removeFile", "p/A.cs"], ["removeFile", "p/never.cs"], ["indexFile", "p/A.cs", DAMAGE], ["indexFile", "p/D.cs", cs("NOVEC", "")], ["indexFile", "p/E.cs", cs("FAILEMBED", "")],
      ["indexFile", "p/F.cs", "using NOVEC;\n" + TRAY]]),
    world("project-errors", {}, [...project, ["write", "project/Bad.cs", cs("FAILEMBED", "")], ["write", "project/Empty.cs", cs("NOVEC", "")], ["indexProject"], ["indexProject"]]),
    world("restart", {}, [...project, ["initialize"], ["indexProject"], ["reopen"], ["initialize"], ["delete", "project/Assets/Water.cs"], ["indexProject"], ["reopen"], ["initialize"], ["indexFile", "project/Assets/Tray.cs", TRAY]]),
    world("no-listing", { listing: false }, [...project, ["initialize"], ["indexProject"], ["reopen"], ["initialize"], ["indexProject"]]),
    world("together", {}, [["initialize"], ["together", [["indexFile", "p/A.cs", TRAY], ["indexFile", "p/A.cs", DAMAGE], ["indexFile", "p/B.cs", WATER], ["removeFile", "p/A.cs"]]],
      ["together", [["indexFile", "p/A.cs", TRAY], ["removeFile", "p/A.cs"], ["indexFile", "p/A.cs", WATER]]]]),
    world("together-walk", {}, [...project, ["initialize"], ["together", [["indexProject"], ["indexFile", "project/Assets/Tray.cs", DAMAGE], ["removeFile", "project/Assets/Water.cs"]]], ["search", "damage water tray", { minScore: -1 }]]),
    world("file-store", { store: "file" }, [...project, ["initialize"], ["usingHnsw"], ["indexProject"], ["search", "water"], ["shutdown"], ["reopen"], ["initialize"], ["indexProject"], ["format", "tray", { minScore: -1 }]]),
    world("hnsw-new", { store: "file", config: {} }, [...project, ["initialize"], ["usingHnsw"], ["indexProject"], ["search", "water"], ["shutdown"], ["reopen"], ["initialize"], ["indexProject"], ["delete", "project/Assets/Water.cs"], ["indexProject"], ["search", "tray", { minScore: -1 }], ["shutdown"]]),
    world("hnsw-migrate", { store: "file", config: {} }, [["write", "vectors/vectors.bin", ""], ["write", "vectors/chunks.json", "[]"], ["initialize"], ["usingHnsw"], ["shutdown"]]),
    world("hnsw-blocked", { store: "file", config: { hnswConfig: { M: 4 } } }, [["write", "vectors/hnsw", "in the way"], ["initialize"], ["usingHnsw"], ["indexFile", "p/A.cs", TRAY], ["search", "seed tray"], ["shutdown"]]),
    world("odd-files", {}, [["write", "project/Assets/Tray.cs", TRAY], ["write", "project/Assets/.Hidden.cs", WATER], ["mkdir", "project/Assets/Folder.cs"], ["link", "project/Assets/Gone.cs", "nowhere"], ["write", "outside/Pool.cs", DAMAGE],
      ["link", "project/Assets/Linked.cs", "../../outside/Pool.cs"], ["link", "project/Assets/linked", "../../outside"], ["write", "project/Assets/Text.cs", ""], ["bytes", "project/Assets/Text.cs", "efbbbf636c61737320412c20ff207b7d"],
      ["initialize"], ["indexProject"], ["indexProject", "project/Assets/"], ["indexProject", "nowhere"], ["search", "pool", { minScore: -1 }]]),
    world("store-fails", { composite: true, packages: [{ name: "strada.core", version: "1.0.0" }] }, [["write", "project/Tray.cs", TRAY], ...core, ["fail", ["code.initialize", "docs.initialize"]], ["initialize"], ["fail", ["code.upsert", "docs.upsert"]], ["indexProject"],
      ["fail", []], ["indexProject"], ["delete", "project/Tray.cs"], ["delete", "pkg/strada.core/README.md"], ["fail", ["code.removeByFile", "docs.remove"]], ["indexProject"], ["indexPackage", 0], ["fail", ["docs.listIndexedFiles"]], ["indexPackage", 0],
      ["fail", ["docs.search"]], ["search", "pool"], ["fail", ["code.search"]], ["search", "pool"], ["fail", ["code.shutdown"]], ["indexProject"], ["indexPackage", 0], ["shutdown"], ["reopen"], ["fail", ["code.listIndexedFiles"]], ["initialize"], ["search", "pool"]]),
    world("composite", { composite: true, packages: [{ name: "strada.core", version: "1.0.0" }] }, [...project, ...core, ["initialize"], ["indexProject"], ["search", "pool damage vine"], ["search", "pool", { topK: 2 }],
      ["search", "water", { filePattern: "**/Assets/**", filePatternRoot: "project" }], ["search", "FAILEMBED"], ["search", "NOVEC"], ["search", "seed", { queryEmbedding: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0] }],
      ["format", "pool damage vine seed water"], ["format", "pool damage vine seed water", undefined, { maxTokens: 200, truncationStrategy: "drop_lowest", contextLines: 2 }],
      ["indexFile", "p/A.cs", TRAY], ["removeFile", "p/A.cs"], ["indexProject"], ["version", "2.0.0"], ["indexPackage", 0], ["version", "1.0.0"], ["indexPackage", 0],
      ["write", "pkg/strada.core/README.md", "# Strada\nonly one section"], ["delete", "pkg/strada.core/CHANGELOG.md"], ["write", "pkg/strada.core/src/Pool.cs", "public class Pool {}"], ["indexProject"],
      ["write", "pkg/strada.core/bad.md", "# x\nFAILEMBED"], ["indexPackage", 0], ["indexPackage", 0], ["write", "pkg/strada.core/bad.md", "# x\nfine now"], ["indexPackage", 0], ["shutdown"]]),
    world("composite-missing-package", { composite: true, packages: [{ name: "absent", version: "1" }] }, [["initialize"], ["indexProject"], ["search", "pool"], ["format", "pool"]]),
  ];
}

export function randomWorlds(r: Rnd, count: number): Case[] {
  const bodies = [TRAY, WATER, DAMAGE, "", "// only a comment", cs("Pool", "        public int vine, compost;"), cs("FAILEMBED", ""), cs("NOVEC", "")];
  const files = ["project/A.cs", "project/sub/B.cs", "project/C.cs"];
  return Array.from({ length: count }, (_, n) => {
    const composite = r() < 0.5;
    const change = (): any[] => {
      const file = pick(r, files);
      return pick(r, [["indexFile", file, pick(r, bodies)], ["indexFile", file, pick(r, bodies)], ["removeFile", file], ["indexProject"]]);
    };
    const step = (): any[] => {
      const file = pick(r, files);
      return pick(r, [
        ["write", file, pick(r, bodies)], ["delete", file], ["indexProject"], change(),
        // Two walks at once read the disk in whatever order it answers, in the original too.
        ["together", many(r, 4, change).filter((c, i, all) => c[0] !== "indexProject" || all.findIndex((o) => o[0] === "indexProject") === i)],
        ["search", words(r, 4) + " water", { minScore: pick(r, [-1, 0.15, 0.5]), topK: pick(r, [1, 3, 8]) }],
        ["format", "seed tray damage", { minScore: -1 }, budget(r)],
        ["reopen"],
      ]);
    };
    const docs = composite ? [["write", "pkg/strada.core/README.md", markdown(r)], ["write", "pkg/strada.core/S.cs", xml(r)], ["write", "pkg/strada.core/Examples/E.cs", example(r)]] : [];
    return [`random-${n}`, "pipeline", { config: { useHNSW: false, ...(r() < 0.3 ? { contextMaxTokens: pick(r, [30, 100, 500]) } : {}) }, store: "memory", composite, packages: composite ? [{ name: "strada.core", version: "1.0.0" }] : [], steps: [...docs, ["initialize"], ...Array.from({ length: 4 + int(r, 12) }, step)] }] as Case;
  });
}
