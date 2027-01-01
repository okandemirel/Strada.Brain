// Records the original's answers to the inputs of review.json, the independent check's cases:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-verify/W4-VER2/record-review.ts <out.json>
//
// Names and inputs are read from review.json and every step runs on the original again, so on the
// system the file was recorded on it comes out as it is. Another system gives its own answers.
import fs from "node:fs";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { inJson, maskDir, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const C = await import("../../../../src/agents/autonomy/constants.js");
const V = await import("../../../../src/agents/autonomy/self-verification.js");
const S = await import("../../../../src/agents/autonomy/strada-conformance.js");
const D = await import("../../../../src/agents/not-delivered-report.js");

/** The recorder's `{ "$js": ... }` back to the value it stands for. */
function decode(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(decode);
  if (v === null || typeof v !== "object") return v;
  const tag = (v as { $js?: string }).$js;
  if (tag === "undefined") return undefined;
  if (tag !== undefined) return Number(tag);
  return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, decode(x)]));
}

const given = JSON.parse(readFixtureText(new URL("./review.json", import.meta.url))) as {
  cases: { name: string; op: string; in: unknown[] }[];
};
const record = recorder("sb-verify/W4-VER2");
const realNow = Date.now;
const T0 = 1_800_000_000_000;

// ---- self-verification ----
function runVerify(steps: unknown[][]): unknown[] {
  const v = new V.SelfVerification(); const out: unknown[] = [];
  const view = () => { const g = V.getLatestGlobalBuildState(); return { ...g, pendingFiles: [...g.pendingFiles] }; };
  try {
    for (const [op, a, b, c, d, e] of steps as [string, never, never, never, never, never][]) {
      if (op === "track") { v.track(a, b, { toolCallId: "t", content: c, isError: d, metadata: e ?? undefined }); out.push([v.needsVerification(), v.getCleanVerdictCount(), v.hasUnresolvedUnityErrors(), v.buildGateExhausted()]); }
      else if (op === "ingest") v.ingestWorkerResult(a);
      else if (op === "prompt") out.push(v.getPrompt());
      else if (op === "state") { const s = v.getState(); out.push({ ...s, pendingFiles: [...s.pendingFiles], touchedFiles: [...s.touchedFiles], lastVerificationAt: s.lastVerificationAt !== null }); }
      else out.push(view());
    }
  } finally { v.dispose(); }
  return out;
}

let now = T0;
function runAging(steps: [string, number][]): unknown[] {
  now = T0; const vs = [0, 1, 2].map(() => new V.SelfVerification()), out: unknown[] = [];
  const ok = (content: string) => ({ toolCallId: "t", content, isError: false });
  for (const [op, n] of steps) {
    if (op === "wait") now += n;
    else if (op === "dispose") vs[n]!.dispose();
    else { vs[n]!.track("file_write", { path: `F${n}.cs` }, ok("ok")); vs[n]!.track("dotnet_build", {}, ok(op === "red" ? "build failed" : "Build succeeded")); }
    const g = V.getLatestGlobalBuildState(); out.push({ ...g, pendingFiles: [...g.pendingFiles] });
  }
  for (const v of vs) v.dispose();
  return out;
}

// ---- the guard, over worlds on disk ----
let reads: string[] | null = null;
const rs = fs.readFileSync, rp = fs.promises.readFile;
(fs as never as Record<string, unknown>).readFileSync = function (p: unknown, ...a: unknown[]) { if (reads && typeof p === "string") reads.push(p); return (rs as never as (...x: unknown[]) => unknown).call(this, p, ...a); };
(fs.promises as never as Record<string, unknown>).readFile = function (p: unknown, ...a: unknown[]) { if (reads && typeof p === "string") reads.push(p); return (rp as never as (...x: unknown[]) => unknown).call(this, p, ...a); };
syncBuiltinESMExports();

// Windows takes `/` and `\\` alike, and the original writes both.
const slashed = (path: string) => (process.platform === "win32" ? path.replaceAll("\\", "/") : path);

type Step = unknown[];
type Entry = [string, string, string?];
const root = () => realpathSync(mkdtempSync(join(tmpdir(), "w4rev-")));

function put(dir: string, [kind, path, content]: Entry): void {
  const full = join(dir, path);
  try {
    mkdirSync(dirname(full), { recursive: true });
    if (kind === "dir") mkdirSync(full, { recursive: true });
    else if (kind === "link") symlinkSync(content!, full);
    else if (kind === "bytes") writeFileSync(full, Buffer.from(content!, "hex"));
    else writeFileSync(full, content ?? "");
  } catch { /* already something else */ }
}
async function runGuard(deps: unknown, options: Record<string, unknown>, steps: Step[]): Promise<unknown[]> {
  const dir = root(); const born = Date.now(); let ahead = 0; Date.now = () => born + ahead;
  const out: unknown[] = []; const mask = (v: unknown): unknown => v === undefined ? null : JSON.parse(maskDir(JSON.stringify(v), dir));
  const opts: Record<string, unknown> = { ...options }; if (typeof opts.projectPath === "string") opts.projectPath = dir + opts.projectPath; else if (opts.projectPath === true) opts.projectPath = dir; else delete opts.projectPath;
  const inj = opts.injected as Record<string, unknown[]> | null; delete opts.injected;
  for (const [k, v] of Object.entries(inj ?? {})) opts[k] = (d: string) => { out.push([k, mask(d)]); return v; };
  const guard = new S.StradaConformanceGuard((deps ?? undefined) as never, opts as never); let last: unknown = null;
  const doTrack = ([, a, b, c, d, e]: Step) => guard.trackToolCall(a as never, JSON.parse(JSON.stringify(b).split("$T").join(inJson(dir))), c as never, d as never, (e == null ? undefined : JSON.parse(JSON.stringify(e).split("$T").join(inJson(dir)))) as never);
  const run = async (step: Step) => {
    const [op, a, b, c] = step as [string, never, never, never];
    if (op === "write") { put(dir, ["file", a, b]); const at = new Date(born + ((c as number | undefined) ?? 0)); try { utimesSync(join(dir, a), at, at); } catch { /* */ } }
    else if (op === "link" || op === "dir" || op === "bytes") put(dir, [op, a, b]);
    else if (op === "age") { const at = new Date(born + (b as number)); try { utimesSync(join(dir, a), at, at); } catch { /* */ } }
    else if (op === "many") for (let n = 0; n < (b as number); n++) { const f = (a as string).replace("%", String(n)); put(dir, ["file", f, String(c)]); if (step[4] !== undefined) { const at = new Date(born + (step[4] as number)); utimesSync(join(dir, f), at, at); } }
    else if (op === "rm") rmSync(join(dir, a), { recursive: true, force: true });
    else if (op === "clock") ahead += a as number;
    else if (op === "track") doTrack(step);
    else if (op === "prompt") { const p = mask(guard.getPrompt()); out.push(p !== null && p === last ? "=" : p); last = p; }
    else if (op === "unmet") out.push(mask(guard.unmetDeliveryConditions()));
    else if (op === "review") out.push(guard.needsConformanceReview());
    else if (op === "report") out.push(mask(D.notDeliveredReport(guard, a)));
    else if (op === "prepare") await guard.prepare();
    else if (op === "race") { const p = guard.prepare(); doTrack(a); await p; }
    else if (op === "reads") { if (reads) out.push(mask(reads.filter((r) => slashed(r).startsWith(slashed(dir))))); reads = []; }
    else if (op === "census") out.push(S.countSceneRenderersImpl(dir));
  };
  try { for (const step of steps) { try { await run(step); } catch (error) { out.push({ threw: maskDir(String((error as Error).message), dir) }); } } return out; }
  finally { Date.now = realNow; reads = null; rmSync(dir, { recursive: true, force: true }); }
}

for (const { name, op, in: stored } of given.cases) {
  const input = decode(stored) as never[];
  const [a, b, c] = input;
  if (op === "reports") {
    record.case(name, op, input, () => V.toolReportsVerdict(a, b ?? undefined, c ?? undefined));
  } else if (op === "generated") {
    record.case(name, op, input, () => C.generatorWrittenFiles({ output: a, isError: b }, c ?? undefined));
  } else if (op === "verify") {
    Date.now = () => T0;
    record.case(name, op, input, () => runVerify(a));
  } else if (op === "aging") {
    Date.now = () => now;
    record.case(name, op, input, () => runAging(a));
  } else if (op === "guard") {
    Date.now = realNow;
    await record.caseAsync(name, op, input, () => runGuard(a, b, c));
  } else {
    throw new Error(`record-review: no steps for ${op}`);
  }
}
Date.now = realNow;
record.write();
