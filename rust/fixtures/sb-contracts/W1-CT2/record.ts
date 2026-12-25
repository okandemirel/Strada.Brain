// Records the files of unit W1-CT2 at their exports.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-contracts/W1-CT2/record.ts \
//     rust/fixtures/sb-contracts/W1-CT2/cases.json
//
// `SB_SEED` draws other random inputs; `heldout.json` was made with one after the port.
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import * as sig from "../../../../src/learning/error-signature.js";
import * as chains from "../../../../src/learning/chains/chain-types.js";
import * as learning from "../../../../src/learning/types.js";
import * as memory from "../../../../src/memory/memory.interface.js";
import * as unified from "../../../../src/memory/unified/unified-memory.interface.js";
import * as rag from "../../../../src/rag/rag.interface.js";
import * as docs from "../../../../src/rag/docs/doc-rag.interface.js";

const record = recorder("sb-contracts/W1-CT2");
const rand = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: int(most) }, () => pick(items)).join(between);
const times = (n: number, make: (i: number) => void): void => {
  for (let i = 0; i < n; i++) make(i);
};
const list = <T>(most: number, make: (i: number) => T): T[] => Array.from({ length: int(most) }, (_, i) => make(i));
let serial = 0;
const add = (op: string, inp: unknown, call: () => unknown): void =>
  record.case(`${op} ${serial++}`, op, inp, call);

const ODD = ["\u0085", "\u180e", "\ufeff", "\u3000", "\u00a0", "\u2028", "\u200b", "\ud800", "\udc00", "😀", "é", "İ", "ſ", "K", "１", "\u0000"];
const SPACE = [" ", "  ", "\t", "\n", "\r\n", ...ODD.slice(0, 6)];
const text = (most = 8): string => draw(["a", "b", "Z", "0", "_", " ", ".", "/", '"', "\\", "{", "}", "`", ...ODD], most);
const scalar = (): unknown =>
  pick([null, true, false, 0, -1, 1, 1.5, 2, 3, 10, 11, 1e21, -0, "", "x", text(), [], {}, ["a"], { a: 1 }]);

// ── Constants ──────────────────────────────────────────────────────────────
add("constants", null, () => ({
  categories: sig.ERROR_SIGNATURE_CATEGORIES,
  maxFile: sig.MAX_SIGNATURE_FILE_CHARS,
  msPerDay: learning.MS_PER_DAY,
  thresholds: learning.CONFIDENCE_THRESHOLDS,
  learningConfig: learning.DEFAULT_LEARNING_CONFIG,
  resilience: chains.DEFAULT_RESILIENCE_CONFIG,
  tiers: Object.values(unified.MemoryTier),
  provenance: [unified.HISTOGRAM_PROVENANCE, unified.TFIDF_PROVENANCE, unified.DEFAULT_PROVIDER_PROVENANCE, unified.UNKNOWN_PROVENANCE],
  memoryConfig: unified.DEFAULT_MEMORY_CONFIG,
  indexable: rag.RAG_INDEXABLE_EXTENSIONS,
  docPriority: Object.entries(docs.DOC_SOURCE_PRIORITY),
}));
for (const level of ["low", "medium", "high", "critical", "", "Low", "urgent"]) {
  add("getImportanceValue", level, () => memory.getImportanceValue(level as never));
}
for (const [op, make] of [["createInstinctId", learning.createInstinctId], ["createRuntimeArtifactId", learning.createRuntimeArtifactId]] as const) {
  times(3, () => add(op, null, () => make().replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/, "<uuid>")));
}

// ── Error signatures ───────────────────────────────────────────────────────
const SEG = ["Assets", "Scripts", "..", ".", "", "a b", "é", "x.cs", "C:", "c:x", "@scope", "-", "_", "😀", "\ud800", "file:", "(1)", "Enemy.cs", "proj", "..a", "a..", "x".repeat(60), "y".repeat(199)];
const SEP = ["/", "/", "/", "\\", "//", "\\\\"];
const ROOTS = [undefined, "", "/", "/proj", "/proj/", "/proj/Assets", "/pro", "/proj/x.cs", "/a/../proj"];
const file = (): string => {
  let out = pick(["", "", "/", "/proj/", "/proj/Assets/", "\\", "\\\\", "C:\\", "d:/", "./", "../", " /proj/", "\ufeff", "\u0085"]);
  const n = rand() < 0.03 ? 30 + int(6) : 1 + int(5);
  times(n, (i) => (out += (i ? pick(SEP) : "") + (n > 20 ? pick(["a", "b", "."]) : pick(SEG))));
  if (rand() < 0.2) out += pick([...SPACE, "/", "/.", "/.."]);
  return out;
};
const fileValue = (): unknown => (rand() < 0.9 ? file() : scalar());
function signatureFile(value: unknown, root?: string): void {
  add("signatureFile", { value, root: root ?? null }, () => sig.signatureFile(value, root));
}
for (const v of ["", " ", "/proj", "/proj/", "a".repeat(200), "a".repeat(201), "a".repeat(800), "a".repeat(801), "./".repeat(399) + "ab", "./".repeat(400) + "a", Array(32).fill("a").join("/"), Array(33).fill("a").join("/")]) {
  signatureFile(v, "/proj");
  signatureFile(v);
}
times(700, () => signatureFile(fileValue(), pick(ROOTS)));

const CODES = ["CS0246", "MSB3073", "NU1101", "CS02", "cs0246", "CS0246 ", "ABCDEF123", "A123", "AB123456", "AB12345", "ABCDE123", "AB123\n", "CS０246", "CS١٢٣", "TEST_FAIL", "", 42];
const CATEGORIES = [...sig.ERROR_SIGNATURE_CATEGORIES, "missing_type", "Syntax", "", 1, null];
const LINES = [1, 2, 0, -3, 1.5, 12, 10000000, 10000001, 1e12, "12", null];
const signatureInput = (): unknown => {
  if (rand() < 0.08) return pick([null, "x", 3, true, [], ["a"], undefined]);
  const o: Record<string, unknown> = {};
  if (rand() < 0.8) o["category"] = pick(CATEGORIES);
  if (rand() < 0.7) o["code"] = pick(CODES);
  if (rand() < 0.6) o["file"] = fileValue();
  if (rand() < 0.6) o["line"] = pick(LINES);
  if (rand() < 0.3) o["message"] = text();
  return o;
};
times(500, () => {
  const input = signatureInput();
  const root = pick(ROOTS);
  const options = root === undefined ? undefined : { projectRoot: root };
  add("toErrorSignature", { input, root: root ?? null }, () => sig.toErrorSignature(input, options));
  add("toSignatureErrorDetails", { input, root: root ?? null }, () => sig.toSignatureErrorDetails(input, options));
});
for (const category of sig.ERROR_SIGNATURE_CATEGORIES) {
  for (const code of [undefined, "", "CS0246"]) {
    add("errorSignatureMessage", { category, code: code ?? null }, () =>
      sig.errorSignatureMessage(code === undefined ? { category } : { category, code }));
  }
}

// ── Chains ─────────────────────────────────────────────────────────────────
const TOOLS = ["file_read", "file_write", "git_commit", "a", "b", "", "é", "😀", "\ud800", "__proto__"];
const tool = (): string => pick(TOOLS);
const words = (): string => (rand() < 0.5 ? pick(["read_and_write", "ab", "abc", "Abc", "a".repeat(50), "a".repeat(51), "a1_", "_a", "abc\n", "ab😀"]) : text());
const description = (): string => pick(["Reads a file then writes it", "short", "x".repeat(10), "x".repeat(300), "x".repeat(301), "😀".repeat(5), "😀".repeat(151), text(20)]);
const mapping = (): Record<string, unknown> => ({
  stepIndex: pick([0, 1, 2, -1, 1.5, 9007199254740991, 9007199254740993, -0]),
  parameterName: text(),
  source: pick(["userInput", "previousOutput", "constant", "unknown", ""]),
  ...(rand() < 0.4 ? { sourceKey: rand() < 0.9 ? text() : scalar() } : {}),
  ...(rand() < 0.4 ? { defaultValue: scalar() } : {}),
});
const action = (): Record<string, unknown> => ({
  toolName: tool(),
  inputMappings: rand() < 0.85 ? Object.fromEntries(list(4, () => [pick(["path", "b", "10", "2", ""]), text()])) : pick([scalar(), { k: 1 }]),
});
const node = (i: number): Record<string, unknown> => ({
  stepId: `step_${i}`,
  toolName: tool(),
  ...(rand() < 0.6 ? { dependsOn: list(3, () => `step_${int(4)}`) } : {}),
  ...(rand() < 0.4 ? { reversible: rand() < 0.9 ? rand() < 0.5 : scalar() } : {}),
  ...(rand() < 0.3 ? { compensatingAction: action() } : {}),
});
const sizes = (): number => pick([0, 1, 2, 2, 3, 3, 4, 10, 11]);
const many = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
const chainObject = (kind: string): Record<string, unknown> => {
  const metadata = {
    toolSequence: many(sizes(), tool),
    parameterMappings: many(pick([0, 0, 1, 2]), mapping),
    successRate: pick([0, 0.5, 1, 0.85, 1.5, -0.1]),
    occurrences: pick([1, 5, 0, 1.5, 100]),
    ...(rand() < 0.4 ? { sourceTrajectoryIds: many(int(3), () => text()) } : {}),
    ...(rand() < 0.4 ? { description: text() } : {}),
  };
  const output = {
    name: words(),
    description: description(),
    parameterMappings: many(pick([0, 0, 1, 2]), mapping),
    ...(rand() < 0.3 ? { inputSchema: pick([{}, { type: "object", properties: {} }, JSON.parse('{"__proto__":1,"2":[],"1":null}'), [], "x", null]) } : {}),
  };
  switch (kind) {
    case "mapping": return mapping();
    case "metadata": return metadata;
    case "output": return output;
    case "action": return action();
    case "node": return node(int(3));
    case "metadataV2": return { version: pick([2, 2, 2, 1, "2", 2.0]), steps: many(sizes(), node), isFullyReversible: pick([true, false, "no"]), ...metadata };
    default: return { ...output, steps: many(sizes(), node), isFullyReversible: pick([true, false, 0]) };
  }
};
const KINDS = ["mapping", "metadata", "output", "action", "node", "metadataV2", "outputV2"] as const;
const SCHEMAS = {
  mapping: chains.ChainStepMappingSchema,
  metadata: chains.ChainMetadataSchema,
  output: chains.LLMChainOutputSchema,
  action: chains.CompensatingActionSchema,
  node: chains.ChainStepNodeSchema,
  metadataV2: chains.ChainMetadataV2Schema,
  outputV2: chains.LLMChainOutputV2Schema,
};
const damaged = (kind: string): unknown => {
  if (rand() < 0.04) return scalar();
  const o = chainObject(kind);
  const keys = Object.keys(o);
  if (rand() < 0.25) delete o[pick(keys)];
  if (rand() < 0.2) o[pick(keys)] = scalar();
  if (rand() < 0.15) o[pick(["extra", "name", "z"])] = scalar();
  return o;
};
times(1400, () => {
  const schema = pick(KINDS);
  const value = damaged(schema);
  add("safeParse", { schema, value }, () => {
    const result = SCHEMAS[schema].safeParse(value);
    return result.success ? { data: result.data } : { issues: result.error.issues, message: result.error.message };
  });
});
times(600, () => {
  const schema = pick(KINDS);
  let body = JSON.stringify(damaged(schema), null, pick([0, 0, 2]));
  if (rand() < 0.1) body = body.slice(0, int(body.length + 1));
  let reply = rand() < 0.6 ? pick(["```", "```json", "```json ", "``` ", "```js", "````"]) + pick(["\n", "", " \n\n"]) + body + pick(["\n", "", "\n\n  "]) + pick(["```", "```", "``", "``` x"]) : body;
  if (rand() < 0.2) reply = pick(SPACE) + reply + pick(SPACE);
  if (rand() < 0.05) reply = pick(["```\n```", "```json\n\n```", "``````", "", "null", "```\n \n```", "Here: " + reply]);
  add("parseLLMJsonOutput", { schema, text: reply }, () => chains.parseLLMJsonOutput(reply, SCHEMAS[schema] as never));
});

const names = (): string[] => list(6, () => pick(TOOLS.slice(0, 4 + int(6))));
times(150, () => {
  const sequence = names();
  const steps = rand() < 0.6 ? [...sequence].sort(() => rand() - 0.5) : names();
  add("stepsMatchSequence", { steps, sequence }, () => chains.stepsMatchSequence(steps.map((toolName) => ({ toolName })), sequence));
  const shorter = rand() < 0.5 ? sequence.slice(int(3), int(5)) : names();
  add("isContiguousSubsequence", { shorter, longer: sequence }, () => chains.isContiguousSubsequence(shorter, sequence));
});
times(100, () => {
  const toolSequence = names();
  const steps = rand() < 0.3 ? undefined : list(4, () => ({ toolName: tool(), ...(rand() < 0.5 ? { compensatingAction: { toolName: tool() } } : {}) }));
  const metadata = steps === undefined ? { toolSequence } : { toolSequence, steps };
  add("chainToolNames", metadata, () => chains.chainToolNames(metadata as never));
});
times(120, () => {
  const meta = list(4, () => (rand() < 0.2 ? null : Object.fromEntries(["dangerous", "requiresConfirmation", "controlPlaneOnly", "requiresBridge"].filter(() => rand() < 0.5).map((k) => [k, rand() < 0.3]))));
  add("computeCompositeMetadata", meta, () => chains.computeCompositeMetadata(meta.map((m) => m ?? undefined)));
});
times(60, () => {
  const candidate = { occurrences: pick([0, -1, 1, 3, 7, 0.5]), successCount: pick([0, 1, 2, 3, 10]) };
  add("computeSuccessRate", candidate, () => chains.computeSuccessRate(candidate));
});
const deep = (n: number): unknown => (n === 0 ? pick(["é", 1, null]) : rand() < 0.5 ? [deep(n - 1)] : { k: deep(n - 1) });
times(250, () => {
  const value = rand() < 0.05 ? undefined : rand() < 0.5 ? draw(["a", "😀", '"', "\\", "\ud800", "é", "\n"], 14) : rand() < 0.5 ? scalar() : deep(int(6));
  const max = rand() < 0.15 ? undefined : pick([0, 1, 2, 3, 5, 8, 9, 10, -1, -3, -100, 500, int(20)]);
  add("safeStringify", { value, max: max ?? null }, () => chains.safeStringify(value, max));
});
times(3, (i) => {
  const value = "a".repeat(496 + i);
  add("safeStringify", { value, max: null }, () => chains.safeStringify(value));
});
times(80, () => {
  const v1 = chainObject("metadata");
  const parsed = chains.ChainMetadataSchema.safeParse(v1);
  if (parsed.success) add("migrateV1toV2", parsed.data, () => chains.migrateV1toV2(parsed.data));
});

// ── RAG ────────────────────────────────────────────────────────────────────
const KIND = ["class", "struct", "interface", "enum", "method", "function", "constructor", "property", "field", "namespace", "file_header", "region", "comment_block", "unknown", "markdown", "xml_doc", "readme", "changelog", "license", "api_doc", "generic", "", "Class", "module"];
for (const kind of KIND) {
  add("isCodeChunk", kind, () => rag.isCodeChunk({ kind } as never));
  add("isDocumentationChunk", kind, () => rag.isDocumentationChunk({ kind } as never));
}
const PATHS = [".cs", "cs", "a.cs", "a.CS", "a.Cs", "a.ts", "a.cs/", "a.cs/b", "a.b\\c", ".git/x", "x\\.cs", "a.csx", "", ".", "a.", "é.cs", "a.c\u017f", "a.\u212a", "a.CS\u0130", "d.cs\\e"];
for (const path of PATHS) add("isRagIndexableFile", path, () => rag.isRagIndexableFile(path));
times(100, () => {
  const path = draw(["a", ".", "/", "\\", "cs", "CS", "C", "s", "ſ", "İ", "😀"], 8);
  add("isRagIndexableFile", path, () => rag.isRagIndexableFile(path));
});
times(150, () => {
  const value = draw(["a", "abcd", " ", "界", "あ", "ア", "한", "。", "㐀", "😀", "é", "\ud800", "\n"], 20);
  add("estimateTokens", value, () => rag.estimateTokens(value));
});
times(150, () => {
  const chunks = list(8, () => ({ filePath: pick(["a.cs", "b.cs", "c.cs", "é", ""]), ...(rand() < 0.8 ? { fileContentHash: pick(["h1", "h1", "h2", ""]) } : {}) }));
  add("collectIndexedFiles", chunks, () => rag.collectIndexedFiles(chunks as never));
});
for (const value of [null, 0, "packageName", [], {}, { packageName: 1 }, { docSource: 1 }, { packageName: null, docSource: null }, { docSource: "x", packageName: "y", extra: 1 }, ["packageName", "docSource"], true]) {
  add("isFrameworkDocChunk", value, () => docs.isFrameworkDocChunk(value));
}

record.write();
