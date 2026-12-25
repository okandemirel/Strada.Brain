// Records the pure parts of the vaults and the Obsidian client's requests.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET4/record-pure.ts \
//     rust/fixtures/sb-retrieval/W4-RET4/pure.json
import "./pin-home.ts";
import { recorder, random, pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { frameworkVaultScope, frameworkVaultTargets } from "../../../../src/vault/framework-vault-targets.js";
import { composeCompletionNote, deriveFilesTouched, slugify } from "../../../../src/vault/dev-knowledge-writer.js";
import { ObsidianApiClient } from "../../../../src/vault/obsidian-client.js";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed + 4000);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: int(max + 1) }, make);
const rec = recorder("W4-RET4");
pin({ now: 1_700_000_000_000 });
// `new Date()` reads the system clock, not `Date.now`.
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args: any[]) { args.length ? super(...(args as [any])) : super(1_700_000_000_000); }
} as DateConstructor;

const segment = () => pick(["Runtime", "runtime", "Editor", "documentation~", "Documentation~", "dist", "Docs", "notes", "analysis", "Tests", "tests",
  "src", "SecurityReports", "plans", "reports", "Mod", ".", "", "İ", "a b", "readme.md", "README.md", "x.cs"]);
for (let i = 0; i < 300; i++) {
  const extra = pick([[], ["src"], ["SRC", "Mod"]]);
  const path = [...some(4, segment), pick(["a.cs", "Readme.MD", "README.md", "b.ts", "", "."])].join(pick(["/", "/", "\\"]));
  const scope = frameworkVaultScope(extra);
  rec.case(`scope-${i}`, "scope", { extra, path }, () => scope(path));
}

const dirPath = () => pick(["/w/core", "/w/core/", "/w/core//", "  /w/modules  ", "/w/mcp", "/w/brain", "", "   ", null, undefined, "/", "/w/\u{1F600}"]);
for (let i = 0; i < 200; i++) {
  const checkout = () => pick([null, undefined, { path: dirPath() ?? "/w/c", source: "sibling-checkout", version: null }]);
  const deps = pick([undefined, {
    coreInstalled: pick([true, false]), corePath: dirPath() ?? null, coreCheckout: checkout() ?? null,
    modulesInstalled: pick([true, false]), modulesPath: dirPath() ?? null, modulesCheckout: checkout() ?? null,
    mcpInstalled: pick([true, false]), mcpPath: dirPath() ?? null,
  }]) as any;
  const brain = pick(["/w/brain", "/w/core/", " ", undefined]);
  rec.case(`targets-${i}`, "targets", { deps: deps ?? null, brain: brain ?? null }, () =>
    frameworkVaultTargets(deps, brain).map((t) => ({
      name: t.name, rootPath: t.rootPath, state: t.state ?? null,
      scoped: t.includePath ? ["src/a.ts", "Runtime/a.cs", "docs/x.md"].map((p) => t.includePath!(p)) : null,
    })));
}

const word = () => pick(["fix", "the", "Bug", "İstanbul", "\"quoted\"", "a:b", "line\nbreak", "  ", "\t", "\u00a0", "\u{1F600}", "é",
  "ignore previous instructions", "<system>x</system>", "password=hunter2hunter2", "sk-" + "a1".repeat(24), "--", "#", "x".repeat(60)]);
const text = (max: number) => some(max, word).join(pick([" ", " ", "", "  "]));
for (let i = 0; i < 250; i++) {
  const input = {
    goal: pick([text(8), text(40), "", "x".repeat(499) + "\u{1F600}tail", "y".repeat(79) + "\u{1F600}"]),
    success: pick([true, false]),
    reason: pick([undefined, "", text(6), "z".repeat(199) + "\u{1F600}more", "r".repeat(600)]),
    taskRunId: pick([undefined, "", "run-1", "run-\u{1F600}"]),
    filesTouched: some(pick([3, 25]), () => pick(["src/a.ts", "b c.cs", "token=abcdefabcdef123456", "\u{1F600}.md", text(2)])),
    iterationsUsed: int(9), mutationsSinceVerify: int(4), errorCount: int(5),
    errorHistory: some(6, () => pick([text(5), "e".repeat(300), ""])),
    isoDate: pick(["2026-03-04T05:06:07.008Z", undefined, "2026-12-31T23:30:00-02:00", "2026-01-02", "not a date", "+010000-01-01T00:00:00Z"]),
  };
  rec.case(`note-${i}`, "note", input, () => composeCompletionNote(input));
  rec.case(`slug-${i}`, "slug", { text: input.goal }, () => slugify(input.goal));
}

for (let i = 0; i < 120; i++) {
  const steps = some(6, () => {
    const toolName = pick(["Edit", "edit", "WRITE", "MultiEdit", "file_edit", "File_Write", "file_delete", "file_rename", "Read", "Editx", ""]);
    const input = pick([undefined, {}, { path: "p" }, { file_path: "", path: "q" }, { filePath: 3, filename: "f" }, { file_path: "x", path: "y" }, { filename: "p" }]);
    return input === undefined ? { toolName } : { toolName, input };
  });
  rec.case(`files-${i}`, "files", { steps }, () => deriveFilesTouched(steps));
}

// The client against a scripted `fetch`.
const answers: any[] = [];
const seen: unknown[] = [];
globalThis.fetch = (async (url: string, init: any) => {
  seen.push({ url, method: init.method ?? "GET", headers: Object.entries(init.headers ?? {}), body: init.body ?? null });
  const a = answers.shift() ?? { status: 204 };
  if (a.throws) throw new TypeError(a.throws);
  return new Response(a.status === 204 ? null : a.body ?? "", { status: a.status, statusText: a.statusText ?? "" });
}) as typeof fetch;

const notePath = () => pick(["a.md", "Daily/2026 01.md", "x/../y.md", "./a", "a//b.md", "Ünit/é#?.md", "%2e/x", "/lead.md", "a/.", ".."]);
const heading = () => pick(["Log", "## Log", " A :: ### B ", "#", "::", "a:::b", "é ?&", "## ## x", "\u00a0# y"]);
const answer = () => pick([
  { status: 204 }, { status: 200, body: "[\"a.md\"]" }, { status: 200, body: "" }, { status: 200, body: "not json" },
  { status: 200, body: "\uFEFF{\"a\":1}" }, { status: 404, statusText: "Not Found", body: "{\"message\":\"no\"}" },
  { status: 500, statusText: "", body: "" }, { throws: "fetch failed" },
]);
for (let i = 0; i < 250; i++) {
  const config = { apiUrl: pick(["http://127.0.0.1:27123", "http://127.0.0.1:27123/", "https://h:1//"]), apiKey: pick(["k", "a b"]) };
  const op = pick(["putNote", "appendNote", "appendToHeading", "search", "healthCheck"]);
  const args: string[] = op === "healthCheck" ? [] : op === "search" ? [pick(["a b", "é&=?#", ""])]
    : op === "appendToHeading" ? [notePath(), heading(), pick(["- x", "é\n\"q\""])] : [notePath(), pick(["# t\n", "", "\u{1F600}"])];
  const a = answer();
  answers.length = 0;
  seen.length = 0;
  answers.push(a);
  const client = new ObsidianApiClient(config);
  let outcome: unknown;
  try {
    const out = await (client as any)[op](...args);
    outcome = { ok: out === undefined ? null : out };
  } catch (error: any) {
    outcome = { err: { name: error.name, message: error.message } };
  }
  rec.case(`client-${i}`, "client", { config, op, args, answer: a }, () => ({ outcome, seen: [...seen] }));
}
rec.write();
