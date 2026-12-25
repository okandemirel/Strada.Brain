// Records the originals of acceptance-author.ts, acceptance-checkout.ts and acceptance-gate.ts at
// their public surface. Everything is invented. SB_SEED draws held-out inputs.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { registerCheckoutCodeIndex } from "../../../../src/agents/multi/lease-code-index.js";
import { installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";
import { AcceptanceAuthor, acceptanceWriteContext, parseWriterReply } from "../../../../src/campaign/acceptance-author.js";
import { installProviderUsageLedger } from "../../../../src/agents/providers/billed-call.js";
import { restoreCommittedAcceptance } from "../../../../src/campaign/acceptance-checkout.js";
import { renderAcceptanceFile } from "../../../../src/campaign/acceptance-files.js";
import {
  acceptanceCompileErrorsIn, acceptanceDisagreesWithReceipt, failureMessagesIn, measureAcceptance,
} from "../../../../src/campaign/acceptance-gate.js";
import { forCampaign } from "../../../../src/campaign/campaign-billing.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

pin({ now: 1_790_000_000_000 });
const record = recorder("sb-acceptance/W6-ACC3 (author)");
const seed = Number(process.env.SB_SEED ?? 7331);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
const times = (count: number, body: (i: number) => void) => { for (let i = 0; i < count; i++) body(i); };
const plain = <T>(value: T): T => (value === undefined ? (null as T) : (JSON.parse(JSON.stringify(value)) as T));
/** What JSON keeps of a result, its keys sorted: the port's structs do not keep the order of spreads. */
const sorted = <T>(value: T): T => (value === undefined ? (null as T) : (JSON.parse(JSON.stringify(value), (_, v: unknown) =>
  v !== null && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : 1))) : v) as T));
let n = 0;
const name = (op: string) => `${op} ${n++}`;

// Taken at the logger itself: winston's ring lags behind when the console is slow.
const logRoot = mkdtempSync(join(tmpdir(), "acc3-log-"));
const logger = createLogger("debug", join(logRoot, "log.txt")) as unknown as Record<string, (message: string, meta?: unknown) => void>;
let logged: unknown[] = [];
for (const level of ["error", "warn", "info", "debug"]) logger[level] = (message, meta) => void logged.push([level, message, plain(meta ?? null)]);
const takeLog = () => logged.splice(0);

/** Counts the microtasks that pass while a call runs, so where each collaborator is called is seen. */
const clock = () => {
  let at = 0;
  let running = true;
  const tick = () => {
    if (!running) return;
    at++;
    if (at < 10_000) queueMicrotask(tick);
  };
  queueMicrotask(tick);
  return { now: () => at, stop: () => { running = false; } };
};

// ---- the tool's output ----------------------------------------------------------------------------
const nameOf = (i: number) => `Strada.Acceptance.M1.Acceptance_M1.R${String(i).padStart(3, "0")}_abcdef`;
const FILE = "Assets/StradaAcceptance/Acceptance_M1.cs";
const LINES = [
  "Failed:", "Failed:  ", " Failed:", "", "   ", "\t", "PlayMode verification FAILED", "total=3 passed=1 failed=2",
  `  ${nameOf(1)}`, `  ${nameOf(2)}  `, "  Ferry Tests", "   three spaces", "    Expected: lit But was: dark", "      at\tFerry.cs  line 3 ",
  "      --- output ---", "    --- output ---", "      boot ok 😀", `    ${"x".repeat(600)}`, `      ${"y".repeat(599)}😀`, "Exceptions logged during play:",
  "  NullReferenceException", "  a\u2028b", "\u00a0\u00a0\u00a0\u00a0indented", "    \u00a0", "    İ",
  `${FILE}(14,9): error CS0103: The name 'Dock' does not exist`, "Assets/Game/Ferry.cs(3,1): error CS1002: ; expected",
  `/abs/x/assets/stradaacceptance/A.cs(7): ERROR cs0246 : missing ${"z".repeat(420)}`, `C:\\p\\Assets\\StradaAcceptance\\B.cs(2,2): error CS1: ${"q".repeat(399)}😀tail`,
  `İİ/StradaAcceptance/x/Assets/StradaAcceptance/C.cs(5,1): error CS0001: after a long İ`, `İ/Assets/StradaAcceptance/D.cs(5,1): error CS0001: shifted`,
  `StradaAcceptance/E.cs(99999999999999999999,1): error CS0002: big`, `StradaAcceptance/E.cs(0014,1): error CS0002: padded`,
  "StradaAcceptance/F.cs(1,1): error CS9: \u00a0  spaced   ", "  StradaAcceptance/G.cs(1,1): warning CS9: no", "Assets/StradaAcceptance/H.cs(1,1): error CS9:",
  "\"Assets/StradaAcceptance/I.cs(1,1): error CS9: quoted\"", "(Assets/StradaAcceptance/J.cs(1,1): error CS9: a ) error CS10: two",
];
const content = () => (chance(12) ? pick(["", "Failed:", "\n\n"]) : many(14, () => pick(LINES)).join(pick(["\n", "\n", "\r\n"])));
times(260, () => {
  const text = content();
  record.case(name("output"), "output", { content: text }, () => sorted({ failures: failureMessagesIn(text), errors: acceptanceCompileErrorsIn(text) }));
});
record.case(name("output"), "output", {}, () => sorted({ failures: failureMessagesIn(undefined), errors: acceptanceCompileErrorsIn(undefined) }));

times(220, () => {
  const count = () => pick([0, 1, 2, 3, -1, 1.5, 2 ** 53]);
  const rec = { found: true, ...(chance(8) ? {} : { total: pick([2, 3]) }), ...(chance(8) ? {} : { passed: pick([1, 2]) }), ...(chance(8) ? {} : { failed: pick([0, 1]) }), ...(chance(3) ? { skipped: pick([0, 1]) } : {}) };
  const filter = pick(["a;b", "a;b", " a;b ", "a", ""]);
  const fit = (key: string, v: number) => (chance(6) ? {} : { [key]: chance(5) ? pick([count(), "2", null]) : v });
  const payload = chance(10) ? undefined : {
    ...fit("total", pick([2, 3])), ...fit("passed", pick([1, 2])), ...fit("failed", pick([0, 1])), ...(chance(3) ? { skipped: pick([0, 1, "1"]) } : {}),
    ...(chance(5) ? {} : { filter: pick([filter, filter, ` ${filter}\n`, "other", 3]) }),
  };
  const input = { payload, record: rec, filter };
  record.case(name("receipt"), "receipt", input, () => acceptanceDisagreesWithReceipt(payload, rec as never, filter) ?? null);
});

// ---- one measurement --------------------------------------------------------------------------------
const error = (message: string) => new Error(message);
async function measure(input: any): Promise<unknown> {
  const root = mkdtempSync(join(tmpdir(), "acc3-gate-"));
  const real = realpathSync(root);
  const mask = (text: string) => text.split(real).join("<root>").split(root).join("<root>");
  const recordPath = join(root, "Recordings", "tests", "playmode-last.json");
  if (input.recordDisk === "file") { mkdirSync(dirname(recordPath), { recursive: true }); writeFileSync(recordPath, "old"); }
  if (input.recordDisk === "dir") mkdirSync(recordPath, { recursive: true });
  if (input.recordDisk === "parentFile") writeFileSync(join(root, "Recordings"), "x");
  const log: unknown[] = [];
  const time = clock();
  const note = (...what: unknown[]) => log.push([time.now(), ...what]);
  let revisions = 0;
  let runs = 0;
  const deps: any = {
    projectRoot: root,
    revision: () => {
      const value = input.revisions[Math.min(revisions++, input.revisions.length - 1)];
      note("revision");
      if (value === null) return Promise.reject(error("git is gone"));
      return input.revisionAsync ? Promise.resolve(value) : value;
    },
    restore: (sources: unknown[], mode: string) => {
      note("restore", sources.length, mode);
      if (input.restoreThrows) throw error(input.restoreThrows);
      return { tamper: input.tamper, written: [], deleted: [] };
    },
    removeEphemeral: () => {
      note("removeEphemeral");
      if (input.removeThrows) throw error("cannot remove");
    },
  };
  if (input.runner) {
    deps.runBatch = async (filter: string) => {
      note("runBatch", filter, existsSync(recordPath));
      const spec = input.batches[Math.min(runs++, input.batches.length - 1)];
      if (spec.throws !== undefined) throw error(spec.throws);
      if (input.recordDisk !== "parentFile" && input.recordDisk !== "dir") { mkdirSync(dirname(recordPath), { recursive: true }); writeFileSync(recordPath, "run"); }
      const names = filter.split(";");
      const failed = names.filter((x) => spec.failing.includes(x));
      const rec: any = {
        found: true, total: names.length, passed: names.length - failed.length, failed: failed.length, skipped: 0,
        failedNames: failed.slice(0, spec.cap ?? 50), filter, runId: "run-1",
      };
      for (const [key, value] of Object.entries(spec.over ?? {})) {
        if (value === null) delete rec[key];
        else rec[key] = value;
      }
      return { ...(spec.runId === undefined ? {} : { runId: spec.runId }), record: rec, content: spec.content, refused: spec.refused };
    };
  }
  if (input.assembly !== undefined) deps.assemblyRefusal = () => {
    note("assembly");
    if (input.assembly === "throws") throw error("no packages");
    return input.assembly ?? undefined;
  };
  if (input.lock !== undefined) deps.lock = async () => {
    note("lock");
    if (input.lock === "throws") throw error("lock failed");
    return {
      acquired: input.lock !== "busy",
      release: () => {
        note("release");
        if (input.lock === "releaseThrows") throw error("release failed");
      },
    };
  };
  if (input.after !== undefined) deps.afterRelease = async () => {
    note("afterRelease");
    if (input.after === "throws") throw error("index failed");
  };
  try {
    const m = await measureAcceptance(deps, {
      sources: [] as never, expected: input.expected.map((testName: string) => ({ testName, path: FILE })), mode: input.mode,
      compiledBefore: new Set<string>(input.compiledBefore),
    });
    note("done");
    const run = JSON.parse(mask(JSON.stringify(sorted(m.run))));
    return { run, tests: JSON.parse(mask(JSON.stringify(sorted(Object.entries(m.tests))))), log };
  } catch (err) {
    note("done");
    return { err: mask((err as Error).message), log };
  } finally {
    time.stop();
    rmSync(root, { recursive: true, force: true });
  }
}

const COMPILE = `${FILE}(14,9): error CS0103: The name 'Dock' does not exist in the current context`;
const FAILED = (names: string[]) => ["Failed:", ...names.flatMap((x) => [`  ${x}`, "      Expected: lit But was: dark"])].join("\n");
const batch = (expected: string[], odds: number) => {
  if (chance(14)) return { throws: pick(["the editor is busy", "", `${"e".repeat(399)}😀 end`]), failing: [] };
  const failing = expected.filter(() => int(odds) === 0).map((x) => x.trim());
  const over = chance(3) ? pick<Record<string, unknown>>([
    { filter: "other" }, { filter: null }, { runId: "run-0" }, { runId: null }, { skipped: 1 }, { skipped: null }, { total: 0, passed: 0 }, { total: null },
    { passed: null }, { failed: null }, { failed: 1 }, { failed: 7, passed: 0 }, { failedNames: null }, { found: false }, { found: false, stale: true },
    { found: false, malformed: true }, { failedNames: [" ", "Someone.Else", nameOf(1), ` ${nameOf(2)} `, nameOf(1)] },
  ]) : undefined;
  return {
    failing, ...(over ? { over } : {}), ...(chance(8) ? {} : { runId: pick(["run-1", "run-1", "run-1", "run-2"]) }),
    ...(chance(8) ? { cap: pick([0, 1, 2]) } : {}),
    ...(chance(3) ? { content: pick([COMPILE, FAILED(failing.slice(0, 3)), content()]) } : {}),
    ...(chance(20) ? { refused: { kind: "foreign-record", detail: "the receipt was refused" } } : {}),
  };
};
const scenario = (size: number, odds: number) => {
  const expected = Array.from({ length: size }, (_, i) => (chance(25) ? ` ${nameOf(i + 1)} ` : nameOf(chance(30) ? 1 : i + 1)));
  return {
    expected, mode: pick(["committed", "ephemeral"]), compiledBefore: expected.filter(() => chance(4)),
    runner: !chance(15), ...(chance(6) ? { assembly: pick([null, null, "throws", { kind: "no-assembly", detail: "no runtime assembly" }]) } : {}),
    ...(chance(2) ? { lock: pick(["ok", "ok", "ok", "busy", "throws", "releaseThrows"]) } : {}),
    ...(chance(2) ? { after: pick(["ok", "ok", "ok", "throws"]) } : {}),
    ...(chance(15) ? { restoreThrows: "the folder is read-only" } : {}), removeThrows: chance(8), tamper: chance(5) ? [FILE] : [],
    revisions: chance(10) ? [pick(["", null, "rev-0123456789"])] : chance(6) ? ["rev-0123456789", pick(["rev-9876543210", "", null, "12345😀789"])] : ["rev-0123456789"],
    revisionAsync: chance(2), recordDisk: chance(8) ? pick(["dir", "parentFile"]) : pick(["absent", "file"]),
    batches: many(3, () => batch(expected, odds)).concat([batch(expected, odds)]),
  };
};
for (let i = 0; i < 420; i++) {
  const input = scenario(pick([0, 1, 2, 3, 3, 4, 5]), pick([2, 3, 30]));
  await record.caseAsync(name("measure"), "measure", input, () => measure(input));
}
// Past the cap of fifty names, with chunk runs that name, do not name, or are refused.
for (let i = 0; i < 36; i++) {
  const size = pick([50, 51, 60, 101]);
  const expected = Array.from({ length: size }, (_, k) => nameOf(k + 1));
  const failing = expected.filter(() => !chance(pick([3, 12, 60])));
  const again = () => (chance(8) ? batch(expected, 1) : { failing: chance(4) ? [] : failing, runId: "run-1", ...(chance(8) ? { over: { failed: 60 } } : {}), ...(chance(3) ? { content: FAILED(failing.slice(0, 2)) } : {}) });
  const input = {
    expected, mode: "committed", compiledBefore: [], runner: true, tamper: [], removeThrows: false, revisions: ["rev-1"], revisionAsync: false, recordDisk: "absent",
    batches: [{ failing, runId: "run-1", ...(chance(6) ? { over: { failedNames: [failing[0], failing[0], ...failing.slice(1, 49)] } } : {}), ...(chance(3) ? { content: FAILED(failing.slice(0, 2)) } : {}) }, again(), again(), again(), again()],
  };
  await record.caseAsync(name("measure"), "measure", input, () => measure(input));
}

// ---- the checkout -----------------------------------------------------------------------------------
const rowFor = (rid: string, text: string, over: Record<string, unknown> = {}) => ({
  rid, encoded: text, text, section: "Lanterns", sectionNumber: "2.4", line: 31, span: { start: 400, end: 450 }, kind: "rule", source: "extracted",
  ownership: [], status: "open", checks: [], gddSha256: "e".repeat(64), gddRevision: 1, ...over,
});
const lit = "global::NUnit.Framework.Assert.That(Service<global::Glow.ILamp>().Lit, global::NUnit.Framework.Is.True);";
const sourceOf = (milestone: string, rids: string[]) => {
  const rendered = renderAcceptanceFile(milestone, rids.map((rid) => ({ row: rowFor(rid, "A lantern stays lit.") as never, check: { rid, body: lit } })));
  return { milestoneId: milestone, path: rendered.path, sha256: rendered.sha256, source: rendered.source, writer: { provider: "writer-co", model: "writer-model", independence: "different-model" }, revisions: 1, tests: rendered.tests };
};
const git = (root: string, ...args: string[]) => execFileSync("git", ["-C", root, "-c", "user.name=a", "-c", "user.email=a@example.invalid", "-c", "commit.gpgsign=false", ...args], { stdio: "ignore" });
const tree = (root: string, rel = "Assets"): [string, string][] => {
  if (!existsSync(join(root, rel))) return [];
  if (!statSync(join(root, rel)).isDirectory()) return [[rel, readFileSync(join(root, rel), "utf8")]];
  return readdirSync(join(root, rel), { withFileTypes: true })
    .sort((a, b) => (a.name < b.name ? -1 : 1))
    .flatMap((e) => (e.isDirectory() ? tree(root, `${rel}/${e.name}`) : [[`${rel}/${e.name}`, readFileSync(join(root, rel, e.name), "utf8")] as [string, string]]));
};
async function checkout(input: any): Promise<unknown> {
  const root = mkdtempSync(join(tmpdir(), "acc3-checkout-"));
  const real = realpathSync(root);
  const mask = (text: string) => text.split(real).join("<root>").split(root).join("<root>");
  const put = (rel: string, text: string) => { mkdirSync(dirname(join(root, rel)), { recursive: true }); writeFileSync(join(root, rel), text); };
  if (input.repo) git(root, "init", "-q");
  for (const [rel, text] of input.committed) put(rel, text);
  if (input.repo) { git(root, "add", "-A"); git(root, "commit", "-q", "--allow-empty", "-m", "x"); }
  for (const rel of input.removed) rmSync(join(root, rel), { recursive: true, force: true });
  for (const [rel, text] of input.after) put(rel, text);
  const calls: unknown[] = [];
  const unregister = registerCheckoutCodeIndex(root, {
    indexFile: async (path: string) => { calls.push(["index", mask(path)]); return 0 as never; },
    removeFile: async (path: string) => { calls.push(["remove", mask(path)]); },
  });
  takeLog();
  try {
    const tamper = await restoreCommittedAcceptance(root, "cmp_glow", input.stored);
    return { tamper, calls, log: JSON.parse(mask(JSON.stringify(takeLog()))), tree: tree(root) };
  } finally {
    unregister();
    rmSync(root, { recursive: true, force: true });
  }
}
const m1 = sourceOf("m1", ["req-001-aaaaaaaaaaaa"]);
const m2 = sourceOf("m2", ["req-002-bbbbbbbbbbbb", "req-003-cccccccccccc"]);
const FOLDER = "Assets/StradaAcceptance";
const pending: any[] = [];
times(56, () => {
  const sources = pick([[m1], [m1, m2], [m1], []]);
  const held: [string, string][] = [m1, m2].filter(() => chance(2)).map((s) => [s.path, chance(3) ? `${s.source}// edited\n` : s.source]);
  const extra = (): [string, string] => pick<[string, string]>([
    [`${FOLDER}/Extra.cs`, "class Extra {}"], [`${FOLDER}/Nested/Deep.cs`, "class Deep {}"], [`${FOLDER}/notes.txt`, "n"], [`${FOLDER}.meta`, "guid: 1"],
    [`${FOLDER}/a.cs`, "class A {}"], [`${FOLDER}/B.cs`, "class B {}"], ["Assets/Game/Fake.cs", "namespace Strada.Acceptance { class Fake {} }"],
  ]);
  const input = {
    repo: !chance(4), committed: [...held, ...many(3, extra), ["Assets/Game/Keep.cs", "class Keep {}"]],
    removed: chance(4) ? [pick([FOLDER, m1.path])] : [],
    after: chance(12) ? [] : many(2, extra),
    stored: { sources, ...(chance(10) ? { error: "unreadable" } : {}) },
  };
  if (chance(12)) input.committed = [["Assets", "a file, not a folder"]], input.after = [], input.removed = [];
  if (chance(10)) input.after = [[`${FOLDER}`, "x"]], input.removed = [FOLDER];
  // Committed checks and no Assets folder left: the restore throws and is warned about.
  if (chance(8)) input.repo = true, input.committed = [[m1.path, m1.source]], input.removed = ["Assets"], input.after = [], input.stored = { sources: [m1] };
  pending.push(input);
});
for (const input of pending) await record.caseAsync(name("checkout"), "checkout", input, () => checkout(input));

// ---- the writer's reply -----------------------------------------------------------------------------
const RIDS = ["req-001-aaaaaaaaaaaa", "req-002-bbbbbbbbbbbb", "req-003-cccccccccccc"];
const value = (): unknown => pick<unknown>([null, 1, true, "", "  ", "x", "Service<global::Glow.IA>().B", "😀", "\ud800", [], ["a"], {}, { rid: 1 }, -0, 1e21]);
const part = () => (chance(4) ? value() : pick(["var x = 1;", "Assert.That(1, Is.True);", "line\nbreak \u2028 \"quoted\" \\ 𝔸", ""]));
const replyCheck = () => {
  if (chance(15)) return value();
  const out: Record<string, unknown> = {};
  if (!chance(12)) out.rid = chance(8) ? value() : pick([...RIDS, ...RIDS, "req-999-ffffffffffff"]);
  for (const key of ["setup", "act", "observe", "body"]) if (chance(3)) out[key] = part();
  if (chance(10)) out[pick(["assert", "Body", "10", "2", "__x", "é"])] = value();
  if (chance(30)) out["1"] = 1;
  return out;
};
const replyUnbound = () => {
  if (chance(15)) return value();
  const out: Record<string, unknown> = {};
  if (!chance(12)) out.rid = pick(RIDS);
  if (!chance(8)) out.missingObservable = chance(3) ? value() : pick(["a public counter", "  padded \u00a0", "\ufeff"]);
  if (chance(10)) out.hint = "y";
  return out;
};
const replyText = (): string => {
  const object: Record<string, unknown> = {};
  if (!chance(8)) object.checks = chance(12) ? value() : many(3, replyCheck);
  if (!chance(4)) object.unbound = chance(12) ? value() : many(2, replyUnbound);
  if (chance(12)) object[pick(["notes", "5", "Checks", "é\n"])] = value();
  let text = JSON.stringify(chance(20) ? value() : object, null, chance(5) ? 2 : undefined);
  const wrap = pick<(t: string) => string>([
    (t) => t, (t) => t, (t) => t, (t) => `\`\`\`json\n${t}\n\`\`\``, (t) => `\`\`\`JSON \t\r\n${t}\`\`\``, (t) => `\`\`\`\n${t}\n\n\`\`\``,
    (t) => `\`\`\`json\n${t}\n\`\`\`\n\`\`\`json\n${t}\n\`\`\``, (t) => `Sure! ${t}`, (t) => `${t} done`, (t) => `  \u00a0${t}\n\n`,
    (t) => `<think>weighing</think>\n${t}`, (t) => `<thinking>\nstill ${t}`, (t) => `<reasoning>a</reasoning>`, (t) => t.slice(0, int(t.length)), () => "",
    () => "I wrote the tests in FlightTests.cs.", (t) => `\`\`\`json\n\`\`\``, (t) => `\`\`\`cs\n${t}\n\`\`\``,
  ]);
  return wrap(text);
};
times(700, () => {
  const input = { text: replyText(), asked: chance(8) ? [] : RIDS.slice(0, 1 + int(3)) };
  record.case(name("reply"), "reply", input, () => sorted(parseWriterReply(input.text, input.asked)));
});

// ---- what the writer is shown, from disk ------------------------------------------------------------
const PROJECT: [string, string][] = [
  ["Packages/manifest.json", JSON.stringify({ dependencies: { "com.strada.core": "file:Submodules/Strada.Core", "com.unity.ugui": "1.0.0" } })],
  ["Assets/Glow/Glow.asmdef", JSON.stringify({ name: "Glow", references: ["Strada.Core"] })],
  ["Assets/Glow/Flight.cs", "namespace Glow {\n  public interface IFlight { float GlideSpeed { get; } }\n  public sealed class Lamp { public bool Lit; public void MothLands() {} }\n}\n"],
  ["ProjectSettings/ProjectSettings.asset", "  activeInputHandler: 1\n"],
];
for (const [files, rows] of [[PROJECT, ["The lamp is lit when the moth lands.", "Glide speed glides. The lamp!"]], [PROJECT.slice(1), []], [[], ["x"]]] as const) {
  const input = { files, rows: rows.map((text, i) => rowFor(RIDS[i]!, text)), workers: ["worker-model"] };
  record.case(name("context"), "context", input, () => {
    const root = mkdtempSync(join(tmpdir(), "acc3-context-"));
    for (const [rel, text] of files) { mkdirSync(dirname(join(root, rel)), { recursive: true }); writeFileSync(join(root, rel), text); }
    try { return plain(acceptanceWriteContext(root, "m2", input.rows as never, input.workers)); } finally { rmSync(root, { recursive: true, force: true }); }
  });
}

// ---- who writes, and what each request spends -------------------------------------------------------
const NAMES = ["writer-co", "worker-co", "third-co", "Anthropic", "claude", "DeepSeek", "Kimi (Moonshot)", " Odd Name ", "İ-co", ""];
const MODELS = ["writer-model", "worker-model", "third-model", "opencode/Worker-Model", " spaced-model ", "", "  "];
const entry = () => ({ name: chance(3) ? pick(NAMES) : pick(NAMES.slice(0, 3)), defaultModel: chance(4) ? pick(MODELS) : pick(MODELS.slice(0, 3)) });
const WORKERS = () => many(2, () => pick(["worker-model", "Worker-Model", "p/worker-model", "writer-model", "third-model", "", "x/"]));
const world = () => {
  const candidates = many(3, entry);
  if (chance(2)) candidates.push({ name: "writer-co", defaultModel: "writer-model" });
  return {
    candidates,
    ...(chance(3) ? { available: many(3, entry) } : {}),
    ...(chance(4) ? { disallowed: [pick(NAMES)] } : {}),
    ...(chance(4) ? { unhealthy: many(3, () => pick(NAMES)) } : {}),
    primary: pick(["yes", "yes", "absent", "null", "throws"]),
    ...(chance(6) ? { unbuildable: [pick(NAMES)] } : {}),
    ...(chance(3) ? { configured: { provider: pick([...NAMES, "Claude (Anthropic)"]), ...(chance(2) ? { model: pick([...MODELS, "third-model"]) } : {}) } } : {}),
    ...(chance(4) ? { selector: { seat: pick(["writer-co", "third-co", "claude"]), model: pick(["chosen-model", "worker-model", "third-model"]), builds: !chance(6), chooses: !chance(8), throws: chance(12) } } : {}),
    streamingProvider: chance(3),
  };
};

function manager(spec: any, note: (...what: unknown[]) => void, reply: (provider: string, model: string, system: string, user: string, streamed: boolean, max: unknown) => Promise<any>) {
  const make = (providerName: string, model: string): any => {
    // Not async itself: the reply's own promise is the call's, as in the port's fake.
    const answer = (streamed: boolean) => (system: string, messages: any[], _tools: unknown, ...rest: any[]) =>
      reply(providerName, model, system, String(messages.at(-1)?.content ?? ""), streamed, (streamed ? rest[1] : rest[0])?.maxTokens);
    return {
      name: providerName,
      capabilities: { maxTokens: 8192, streaming: spec.streamingProvider, structuredStreaming: false, toolCalling: false, vision: false, systemPrompt: true },
      chat: answer(false),
      ...(spec.streamingProvider ? { chatStream: answer(true) } : {}),
    };
  };
  const built = (how: string) => (providerName: string, model: string) => {
    note(how, providerName, model);
    if (spec.unbuildable?.includes(providerName)) return null;
    return make(providerName, model);
  };
  const source: any = {
    listExecutionCandidates: () => { note("candidates"); return spec.candidates; },
    getProviderByName: built("chain"),
  };
  if (spec.available) source.listAvailable = () => { note("available"); return spec.available; };
  if (spec.disallowed) source.allowsProvider = (x: string) => { note("allows", x); return !spec.disallowed.includes(x); };
  if (spec.primary !== "absent") source.getPrimaryProviderByName = (providerName: string, model: string) => {
    note("bare", providerName, model);
    if (spec.primary === "throws") throw error("no bare provider");
    if (spec.primary === "null" || spec.unbuildable?.includes(providerName)) return null;
    return make(providerName, model);
  };
  if (spec.selector) {
    if (!spec.selector.chooses) source.choosesModels = false;
    source.buildPickedProvider = (chosen: any, baseline: any, order: unknown) => {
      note("picked", chosen.seat, chosen.model, baseline.seat, baseline.model, order);
      if (spec.selector.throws) throw error("cannot build the pick");
      return spec.selector.builds ? make(chosen.seat, chosen.model) : null;
    };
  }
  return source;
}

function writerFor(spec: any, note: (...what: unknown[]) => void, reply: Parameters<typeof manager>[2], streaming: boolean | undefined) {
  const uninstall = spec.selector
    ? installModelSelector(new ModelSelector({
        choose: (request: any) => {
          const chosen = { seat: spec.selector.seat, model: spec.selector.model };
          const allowed = request.allows?.(chosen) !== false;
          note("choose", request.kind, request.role, request.baseline.seat, request.baseline.model, allowed);
          return allowed ? { ...chosen, newcomer: false, accountListedModel: true, why: "record" } : undefined;
        },
        trial: () => undefined,
        stands: () => true,
        standing: () => ({ label: "", n: 0, price: "unknown" }) as never,
      }, () => {}, () => 0))
    : () => {};
  const author = new AcceptanceAuthor({
    providers: manager(spec, note, reply),
    ...(spec.configured ? { configured: spec.configured } : {}),
    isHealthy: (x: string) => { note("healthy", x); return !spec.unhealthy?.includes(x); },
    ...(streaming === undefined ? {} : { streaming }),
  });
  return { author, uninstall };
}

times(420, () => {
  const input = { world: world(), workers: WORKERS() };
  record.case(name("pick"), "pick", input, () => {
    const calls: unknown[] = [];
    const { author, uninstall } = writerFor(input.world, (...what) => calls.push(what), async () => ({}), false);
    takeLog();
    try {
      const picked = author.pickWriter(input.workers);
      return plain({ picked: picked && { writer: picked.writer, disclosure: picked.disclosure, name: picked.provider.name }, describe: author.describe(), calls, log: takeLog() });
    } catch (err) {
      return plain({ err: (err as Error).message, calls, log: takeLog() });
    } finally {
      uninstall();
    }
  });
});

const LONG = () => (chance(14) ? `${"w".repeat(pick([590, 599, 600, 1199, 1200, 5999, 6000]))}😀 more` : pick(["", "  ", "Thorns cost a life.\nOnly on hard. \u00a0", "😀 𝔸 İ", "\ud800 lone", "<<< >>>"]));
const BOUNDS = [
  { kind: "exact", value: 3, tolerance: 0.5 }, { kind: "exact", value: 0.1 + 0.2, tolerance: 1e-7, unit: "m/s" }, { kind: "exact", value: 1e21, tolerance: 0, unit: "" },
  { kind: "range", lo: 2, hi: 4, unit: "m/s" }, { kind: "range", lo: 2, loExclusive: true }, { kind: "range", hi: 4, hiExclusive: true, unit: "s" }, { kind: "range", lo: -0, hi: 100, loExclusive: false, hiExclusive: false },
];
const anyRow = (i: number) => {
  const kind = pick(["rule", "rule", "input", "constant", "range", "screen"]);
  return rowFor(`req-${String(i).padStart(3, "0")}-${"a".repeat(12)}`, chance(10) ? LONG() : `Lantern ${i} lights when the moth lands.`, {
    kind, line: 10 + i, ...(chance(3) ? { label: pick(["HZ-1", "", "😀"]) } : {}), ...(chance(3) ? { sectionNumber: pick(["", "7.4"]) } : {}),
    ...(kind === "constant" || kind === "range" || chance(8) ? { bounds: pick(BOUNDS) } : {}),
  });
};
const GOOD = (row: any) =>
  row.bounds && (row.kind === "range" || row.kind === "constant")
    ? { rid: row.rid, observe: "Service<global::Glow.IFlight>().GlideSpeed" }
    : row.kind === "input"
      ? { rid: row.rid, body: "yield return TapViewport(0.5f, 0.5f);\nglobal::NUnit.Framework.Assert.That(Service<global::Glow.IFlight>().Flaps, global::NUnit.Framework.Is.EqualTo(1));" }
      : { rid: row.rid, body: lit };
/** A reply for the rows a prompt names: mostly good, sometimes each way it can be wrong. */
const answer = (rows: any[], user: string, quality: number): string => {
  const asked = [...user.matchAll(/^ROW (\S+)$/gm)].map((x) => x[1]!);
  if (chance(quality * 2)) return pick(["prose", "", "<think>x", "{\"checks\":1}", "[]", `\`\`\`json\n{}\n\`\`\``]);
  const checks: unknown[] = [];
  const unbound: unknown[] = [];
  for (const rid of asked) {
    const row = rows.find((r) => r.rid === rid) ?? { rid, kind: "rule" };
    const how = chance(quality) ? pick(["omit", "unbound", "bad", "both"]) : "good";
    if (how === "good") checks.push(GOOD(row));
    if (how === "bad") checks.push(pick([{ rid, body: "var x = 1;" }, { rid, body: `typeof(global::Glow.ILives).GetInterfaces(); ${lit} // ${"c".repeat(pick([1, 7000]))}` }, { rid }, { rid, setup: "var a = new Lamp();", observe: "1", act: "x(\"😀\ud800\")" }]));
    if (how === "unbound" || how === "both") unbound.push({ rid, missingObservable: " a public counter " });
    if (how === "both") checks.push(GOOD(row));
  }
  return JSON.stringify({ checks, unbound });
};

async function request(input: any, live: ((user: string) => any) | undefined): Promise<unknown> {
  const calls: unknown[] = [];
  const time = clock();
  const note = (...what: unknown[]) => calls.push([time.now(), ...what]);
  let at = 0;
  const reply = async (providerName: string, model: string, system: string, user: string, streamed: boolean, max: unknown) => {
    note("chat", providerName, model, system, user, streamed, max);
    if (live && at >= input.replies.length) input.replies.push(plain(live(user)));
    const spec = input.replies[at++]!;
    if (spec.err !== undefined) throw error(spec.err);
    return {
      text: spec.text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
      ...(spec.servedBy ? { servedBy: spec.servedBy } : {}),
    };
  };
  const { author, uninstall } = writerFor(input.world, note, reply, input.streaming);
  installProviderUsageLedger({ record: (served, billing) => note("billed", sorted(served), sorted(billing)) } as never);
  takeLog();
  const ctx: any = {
    milestoneId: "m2", workerModels: input.workers, harnessDoc: input.harnessDoc, surfaceDigest: input.surface,
    ...(input.maxCalls === undefined ? {} : { maxCalls: input.maxCalls === "NaN" ? Number.NaN : input.maxCalls }),
    ...(input.ctxRows ? { rows: input.ctxRows } : {}),
  };
  const go = () => {
    const a = input.args;
    switch (input.method) {
      case "write": return author.write(a.rows, ctx);
      case "regenerate": return author.regenerate(a.row, a.problems, ctx);
      case "rebind": return author.rebind(a.row, a.body, a.surface, ctx);
      case "revise": return author.revise(a.row, a.body, a.reason, a.failure, ctx);
      default: return author.repairCompile(a.file, a.errors, ctx);
    }
  };
  try {
    const result = await (input.campaign ? forCampaign(input.campaign, go) : go());
    note("done");
    return plain({ result: sorted(result), calls, log: takeLog() });
  } catch (err) {
    note("done");
    return plain({ err: (err as Error).message, calls, log: takeLog() });
  } finally {
    time.stop();
    uninstall();
    installProviderUsageLedger(undefined);
  }
}

const usable = () => ({ candidates: [{ name: "writer-co", defaultModel: "writer-model" }, { name: "worker-co", defaultModel: "worker-model" }], primary: "yes", streamingProvider: chance(3) });
const METHODS = ["write", "write", "write", "regenerate", "rebind", "revise", "repair", "repair"];
for (let i = 0; i < 420; i++) {
  const method = pick(METHODS);
  const big = chance(method === "write" ? 14 : 1000);
  const count = big ? pick([15, 16, 16, 31, 31, 151]) : 1 + int(4);
  const rows = Array.from({ length: count }, (_, k) => anyRow(k + 1));
  if (chance(8)) rows.push(rows[0]!);
  const quality = big ? 40 : pick([2, 4, 30]);
  const args: any = {};
  let ctxRows: unknown;
  if (method === "write") args.rows = chance(30) ? [] : rows;
  else args.row = rows[0];
  if (method === "regenerate") args.problems = many(3, LONG);
  if (method === "rebind") args.body = LONG(), args.surface = chance(10) ? `${"s".repeat(16_000)}😀` : LONG();
  if (method === "revise") args.body = LONG(), args.reason = LONG(), args.failure = LONG();
  if (method === "repair") {
    delete args.row;
    const distinct = rows.slice(0, 4).filter((r, k) => rows.indexOf(r) === k);
    const rendered = renderAcceptanceFile("m2", distinct.map((row) => ({ row: row as never, check: GOOD(row) as never })));
    const source = chance(5) ? rendered.source.split("\n").slice(0, -6).join("\n") : chance(5) ? rendered.source.replace(/\n/g, "\r\n") : rendered.source;
    const tests = chance(6) ? [...rendered.tests, { rid: "req-999-x", testName: pick(["Strada.Acceptance.M2.Gone", rendered.tests[0]!.testName]), bodySha: "0" }] : rendered.tests;
    args.file = { milestoneId: "m2", path: rendered.path, sha256: rendered.sha256, source, writer: { provider: "writer-co", model: "writer-model", independence: "different-model" }, revisions: 1, tests };
    const length = source.split("\n").length;
    args.errors = many(3, () => ({
      path: pick([rendered.path, rendered.path, `/x/Glow/${rendered.path}`, rendered.path.toLowerCase(), "Assets/Other.cs", `.\\${rendered.path.replace(/\//g, "\\")}`]),
      ...(chance(5) ? {} : { line: chance(3) ? pick([0, 1, length, length + 5, -3, 2.5]) : 1 + int(length) }),
      ...(chance(4) ? {} : { code: pick(["CS1061", "", "CS0103"]) }),
      message: chance(10) ? "m".repeat(7000) : "no definition for 'Dimm'",
    }));
    ctxRows = chance(6) ? undefined : distinct.filter(() => !chance(5));
  }
  const input: any = {
    method, args, ctxRows, world: chance(3) ? world() : usable(), workers: chance(6) ? WORKERS() : ["worker-model"],
    harnessDoc: chance(8) ? "  padded harness \n\u00a0" : "HARNESS", surface: chance(12) ? `  ${"s".repeat(15_999)}😀  ` : "public interface global::Glow.IFlight\n",
    ...(chance(3) ? { maxCalls: pick([0, 1, 2, 3, 2.7, -1, 50, "NaN"]) } : {}),
    ...(chance(3) ? {} : { streaming: chance(2) }), ...(chance(2) ? { campaign: "cmp_glow" } : {}),
    replies: [],
  };
  const live = (user: string) => {
    if (chance(12)) return { err: pick(["the gateway refused", "", "429 slow down 😀"]) };
    const served = chance(6)
      ? { servedBy: { provider: pick(["writer-co", "worker-co", "other-co", "Writer-CO"]), ...(chance(3) ? {} : { model: pick(["worker-model", "writer-model", "other-model", "  ", ""]) }) } }
      : {};
    return { text: answer(rows, user, quality), ...served };
  };
  await record.caseAsync(name("request"), "request", input, () => request(input, live));
}

rmSync(logRoot, { recursive: true, force: true });
record.write();
