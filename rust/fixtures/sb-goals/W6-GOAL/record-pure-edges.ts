// Records value edges of the text-building surface that record-pure.ts does not draw: odd numbers,
// cycles, deep chains, halves of surrogate pairs at a cut, and case folding. Run through record.mjs.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { renderGoalTree, summarizeTree } from "../../../../src/goals/goal-renderer.js";
import { calculateProgress, renderProgressBar } from "../../../../src/goals/goal-progress.js";
import { buildGoalNarrativeFeedback, formatGoalPlanMarkdown } from "../../../../src/goals/goal-feedback.js";
import { formatResumePrompt, isTreeStale, prepareTreeForResume, prepareTreeForRetry } from "../../../../src/goals/goal-resume.js";
import { getMermaidInkUrl, renderChainMermaid, renderGoalTreeMermaid, wrapMermaidForWeb } from "../../../../src/visualization/mermaid-renderer.js";
import { buildTaskProgressSummary } from "../../../../src/tasks/progress-signals.js";
import { buildBatchedPrompt, buildBurstOrQueueNotice } from "../../../../src/tasks/message-bursting.js";
import { detectCommand } from "../../../../src/tasks/command-detector.js";
import { formatCheckpointStage, truncate } from "../../../../src/tasks/checkpoint-replay.js";
import * as feedback from "../../../../src/supervisor/supervisor-feedback.js";

const NOW = 1_790_000_000_000;
pin({ now: NOW });
const rand = random(Number(process.env.SB_SEED ?? 77));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));
const record = recorder("W6-GOAL pure edges");
let serial = 0;
const call = (op: string, input: unknown, run: () => unknown) => record.case(`${op} ${serial++}`, op, input, run);

type Input = { rootId: string; sessionId: string; task: string; createdAt: number; nodes: any[] };
const built = (t: Input): any => ({
  rootId: t.rootId, sessionId: t.sessionId, taskDescription: t.task, createdAt: NOW + t.createdAt,
  nodes: new Map(t.nodes.map((n) => [n.id, { ...n, createdAt: NOW + n.createdAt, updatedAt: NOW + n.updatedAt }])),
});
const shown = (t: any) => [...t.nodes.values()].map((n: any) => ({
  id: n.id, status: n.status, result: n.result ?? null, error: n.error ?? null,
  startedAt: n.startedAt ?? null, completedAt: n.completedAt ?? null, updatedAt: n.updatedAt - NOW,
  reviewStatus: n.reviewStatus ?? null, reviewIterations: n.reviewIterations ?? null,
}));
const STATUS = ["pending", "executing", "completed", "failed", "skipped"] as const;
const EDGE = [0, -0, -1, 0.5, -0.5, 1.5, 999.5, 999.9999, 1000, 1049.9999, 1050, 1e21, 1e24, NaN, Infinity, -Infinity, 5e-324];

/** Every surface that takes a tree. */
function all(input: Input, plans: any[] = [{ seed: null, updated: false, max: null }], ids: (string | null)[] = [null]) {
  Date.now = () => NOW;
  for (const annotate of [true, false]) {
    call("render", { tree: input, options: { annotate, format: "ascii", channel: null }, spin: 0 }, () => renderGoalTree(built(input), { annotateParallelizable: annotate }));
  }
  call("summary", { tree: input }, () => summarizeTree(built(input)));
  call("progress", { tree: input }, () => calculateProgress(built(input)));
  call("narrative", { tree: input, seed: null }, () => {
    const f = buildGoalNarrativeFeedback(built(input));
    return { language: f.language, narrative: f.narrative, current: f.milestone.current, total: f.milestone.total, label: f.milestone.label, focus: f.focusTasks };
  });
  for (const plan of plans) {
    call("markdown", { tree: input, plan }, () =>
      formatGoalPlanMarkdown(built(input), { ...(plan.seed === null ? {} : { seedText: plan.seed }), updated: plan.updated, ...(plan.max === null ? {} : { maxSteps: plan.max }) }));
  }
  call("resume", { tree: input }, () => shown(prepareTreeForResume(built(input))));
  for (const nodeId of ids) call("retry", { tree: input, nodeId }, () => shown(prepareTreeForRetry(built(input), (nodeId ?? undefined) as never)));
  call("stale", { tree: input }, () => isTreeStale(built(input)));
  call("prompt", { trees: [input] }, () => formatResumePrompt([built(input)]));
  call("mermaid", { tree: input }, () => {
    const code = renderGoalTreeMermaid(built(input));
    return { code, url: getMermaidInkUrl(code), web: wrapMermaidForWeb(code) };
  });
}
const node = (id: string, parentId: string | null, more: object = {}) => ({ id, parentId, task: `do ${id}`, dependsOn: [], depth: 1, status: "pending", createdAt: 0, updatedAt: 0, ...more });
const tree = (nodes: any[], more: object = {}): Input => ({ rootId: "r", sessionId: "s", task: "a goal", createdAt: 0, nodes, ...more });

// Graphs a planner never writes: cycles among parents, a node under itself, a root that is a child.
const PARENTS = ["r", "a", "b", "c", "d", "", "gone", null];
for (let i = 0; i < 25; i++) {
  const ids = ["r", "a", "b", "c", "d", ""].filter((id) => id === "r" ? !chance(12) : !chance(4));
  const nodes = ids.map((id) => node(id, pick(id === "r" ? [null, null, null, "", "a", "r"] : PARENTS), {
    task: pick(["do it", "", " \u0085x", "için", "ſu", "\u212a", "VE", "İ", "I", "ı"]),
    dependsOn: many(2, () => pick(["r", "a", "b", "c", "d", "", "gone"])),
    status: pick(STATUS), createdAt: pick([0, 0, 1, -1, NaN, Infinity, -Infinity]), updatedAt: pick([0, -86_400_000, -86_400_001, NaN, Infinity]),
    startedAt: pick(EDGE), completedAt: pick(EDGE),
  }));
  all(tree(nodes, { task: pick(["goal", "", "  ", "GÜNCELLE", "x için"]), createdAt: pick([0, -86_400_000, -86_400_001, NaN]) }),
    [{ seed: "", updated: true, max: pick([NaN, Infinity, -Infinity, -0.5, 0.9, 1, -1.9]) }], [null, "", pick(["a", "b", "gone", "r"])]);
}
for (const startedAt of EDGE) for (const completedAt of EDGE) {
  const input = tree([node("r", null), node("a", "r", { status: "completed", startedAt, completedAt })]);
  call("render", { tree: input, options: null, spin: 0 }, () => renderGoalTree(built(input)));
}
// Cuts at 40, 60, 72, 84, 100, 110, 120, 3000 through pairs, entities and lines.
for (const at of [39, 59, 60, 83, 99, 109, 119]) {
  for (const tail of ["😀 tail", "&", "\u2003\u2003end"]) {
    const task = "y".repeat(at) + tail;
    all(tree([node("r", null, { task }), node("a", "r", { task }), node("b", "a", { task, status: "executing" }), node("c", "r", { task })], { task }));
  }
}
for (const last of [2899, 2900, 2995, 2996, 3000]) {
  for (const unit of ["z", "😀"]) {
    const input = tree([node("r", null, { task: unit.repeat(Math.floor(last / unit.length)) }), node("a", "r", { task: "é😀".repeat(40) })]);
    call("render", { tree: input, options: null, spin: 0 }, () => renderGoalTree(built(input)));
    const alone = tree([node("r", null, { task: unit.repeat(Math.floor(last / unit.length)) + "\n" })]);
    call("render", { tree: alone, options: null, spin: 0 }, () => renderGoalTree(built(alone)));
  }
}
for (const completed of [0, 1, -1, 0.5, 2.5, 5, NaN, Infinity]) for (const total of [0, -0, 1, 3, 0.1, -2, NaN, Infinity]) for (const width of [0, 1, 10, 0.4, 3.5, 7.5, -0.5, -1.5, NaN, Infinity]) {
  call("bar", { completed, total, width }, () => renderProgressBar(completed, total, width));
}
for (const width of [536_870_889, 1e10, 2 ** 53, 1e300]) {
  call("bar", { completed: 0, total: 0, width }, () => renderProgressBar(0, 0, width));
}
for (const duration of [...EDGE, 0.49999999999999994, 2.5, -2.5, -0.2, 1e300]) {
  for (const status of ["completed", "Completed", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "__defineGetter__", "__defineSetter__", "__lookupSetter__", "\u0000"]) {
    const steps = [{ name: "n".repeat(50), status, duration }, { name: "", status, duration }];
    call("chain", { steps }, () => renderChainMermaid(steps));
  }
}

// Word edges and case folding around every hint word.
const HINTS = ["ve", "için", "şu", "hata", "düzelt", "incele", "bak", "çöz", "dosya", "ekle", "güncelle", "mesaj", "görev", "dağıt"];
const PLAIN = ["ve", "hata", "incele", "bak", "dosya", "ekle", "mesaj"];
const CASES = [(w: string) => w, (w: string) => w.toUpperCase(), (w: string) => w.toLocaleUpperCase("tr"), (w: string) => w.replace(/s/g, "ſ").replace(/k/g, "\u212a"), (w: string) => w.normalize("NFD")];
const AROUND = ["", " ", "_", "é", "ſ", "\u212a", "\u0301", "-", "1", "😀", "\ud800", "\udc00", "\u200d", "ß", "I"];
const texts = [
  ...HINTS.flatMap((w) => CASES.map((c) => c(w))),
  ...PLAIN.flatMap((w) => AROUND.flatMap((a) => [a + w, w + a])),
  ...[..."ğüşöçıİĞÜŞÖÇIi", "g\u0306", "u\u0308", "i\u0307", "ẞ", "\u1e9e"].map((c) => `x${c}x`),
];
for (const text of texts) {
  call("activation", { task: text }, () => feedback.buildSupervisorActivationNarrative(text));
  call("notice", { messages: [text], queued: true }, () => buildBurstOrQueueNotice([{ text }], true));
  call("signal", { task: { title: "t", prompt: text }, update: null, language: null, progress: null }, () => buildTaskProgressSummary({ title: "t", prompt: text }, undefined));
}

const SPACE = [" ", "\t", "\n", "\r\n", "\v", "\f", "\u00a0", "\u1680", "\u180e", "\u2000", "\u200b", "\u2028", "\u2029", "\u202f", "\u205f", "\u3000", "\ufeff", "\u0085", "\u001c"];
const COMMANDS = ["/status", "/İnşa", "/INŞA", "/İNSA", "/ÇALIŞTIR", "/çaliştir", "/ÖLÇ", "/bekçi", "/bekc\u0327i", "/ris\u212a", "/tas\u212as", "/taſks", "/Σ", "//status", "/status/", "/status@bot", "constructor", "CONSTRUCTOR", "__proto__", "tostring", "valueof",
  "iptal et", "İPTAL ET", "ıptal et", "IPTAL et", "i\u0307ptal et", "cancel task", "CANCEL TAS\u212a", "cancel this taſk", "pauſe it", "pause that task", "cancel the current task", "cancel task_ab", "cancel it task_ab", "cancel task task_ab", "cancel task task_ab task_cd",
  "duraklat", "DURAKLAT", "DURA\u212aLAT", "devam et", "DEVAM ET", "resume task_x", "resume", "resume it task_ş", "durum", "durumda", "durumdasın", "DURUMDASIN", "durumdasIn", "durumu  ne", "ne durumda mısın", "ne\u00a0durum", "görevleri listele", "GÖREVLERİ GÖSTER", "GÖREVLERI GÖSTER", "görevlermi göster", "whatſ the status", "what's the status?", "task\u2028status", "show my taſks", "LIST TASKS now", "duruml", "görevim göster"];
const ENDS = ["", ".", " ! ", "..!!", " please", ", lütfen", " LÜTFEN", " LUTFEN", " şimdi", " ŞİMDİ", " ŞIMDI", " simdilik", " Şimdilik", " bu işi", " BU İŞİ", " bu iſi", " o görevi task_é", " task_a-b.", " TASK_AB", " tas\u212a_ab", " task_ſ", " task_", " task_a now task_b", " right  now", " rightnow", " thanks!thanks", ",", "?", " artIk", " artık"];
for (const text of COMMANDS) for (const end of ENDS) add(text + end);
for (const s of SPACE) for (const text of [`/status${s}a${s}${s}b`, `${s}/tasks${s}`, `iptal${s}et${s}bunu`, `cancel${s}task${s}task_1${s}.`, `task${s}status${s}x${s}y`]) add(text);
for (const text of ["/run a\ud83d b", "/run \ud83d\ude00 \udc00x", "durum \ud800", "cancel it \ud800", "\ud800/run", ""]) add(text);
function add(text: string) {
  call("command", { text }, () => {
    const found = detectCommand(text) as any;
    if (found.type !== "command") return found;
    if (typeof found.command !== "string") return { type: "member", member: found.command === Object.prototype.constructor ? "constructor" : "__proto__", args: found.args };
    // The port's arguments are UTF-8.
    return { ...found, args: found.args.map((a: string) => a.toWellFormed()) };
  });
}
for (const s of SPACE) {
  call("batch", { messages: [`${s}a${s}`, s] }, () => buildBatchedPrompt([{ text: `${s}a${s}` }, { text: s }]));
  for (const title of [`${s}a${s}${s}b`, s, "t".repeat(79) + "😀", "t".repeat(79) + s + "b", "t".repeat(80) + s + "b"]) {
    call("signal", { task: { title, prompt: "p" }, update: { kind: "other", message: "", userSummary: s }, language: "tr", progress: { current: NaN, total: -0, unit: s } }, () =>
      buildTaskProgressSummary({ title, prompt: "p" }, { kind: "other", message: "", userSummary: s }, "tr", { current: NaN, total: -0, unit: s }));
  }
  const task = `**a**${s}${s}- b${s}*** - c${s}-${s}-${s}d`;
  call("normalize", { task }, () => feedback.normalizeSupervisorProgressMarkdown(task + "\n  - " + task + "\n-\n- x"));
}
for (const files of [["a//", "//", "///a", "."], ["/a/..", "a\\b", " ", "a/ /"], ["x/a", "", "y/a", "/", "z/b", "c", "d"], []]) {
  for (const kind of ["editing", "analysis"] as const) for (const language of ["en", "tr"] as const) {
    call("signal", { task: { title: "", prompt: "" }, update: { kind, message: "", files }, language, progress: null }, () => buildTaskProgressSummary({ title: "", prompt: "" }, { kind, message: "", files }, language));
  }
}
for (const s of ["😀😀😀", "abcdef", "\ud800abc"]) for (const max of [...EDGE, 2, 3, 4, 5, -3, -100, 3.9, 1e300, -1e300]) call("truncate", { s, max }, () => truncate(s, max));
for (const stage of ["constructor", "\ud800", "Budget_exceeded"]) call("stage", { stage }, () => formatCheckpointStage(stage));

const PROVIDERS = [null, "", "constructor", "__proto__", "p".repeat(90), "😀", "a", "b", "10", "2"];
for (let i = 0; i < 25; i++) {
  const nodes = Array.from({ length: int(9) }, (_, k) => ({ id: pick([`g${k}`, ""]), task: "\ufeff" + "w".repeat(pick([0, 37, 38, 39, 40, 68, 70, 71, 72, 80, 82, 83])) + pick(["😀😀", "", " \u2029"]), preference: pick(["speed", "cost", "quality"]), provider: pick(PROVIDERS) }));
  const asNode = (n: any) => ({ id: n.id, task: n.task, capabilityProfile: { preference: n.preference }, ...(n.provider === null ? {} : { assignedProvider: n.provider }) }) as any;
  const task = pick(["plan", "görev", ""]);
  const plan = { task, nodeCount: pick(EDGE), nodes, totalWaves: pick(EDGE), fallback: chance(2) };
  call("plan", plan, () => feedback.buildSupervisorPlanNarrative({ ...plan, nodes: nodes.map(asNode) }));
  const wave = { task, waveIndex: pick(EDGE), totalWaves: pick(EDGE), nodes };
  call("wave", wave, () => feedback.buildSupervisorWaveNarrative({ ...wave, nodes: nodes.map(asNode) }));
  call("canvasPlan", { rootId: "", nodes, summary: "\ud800" }, () => feedback.buildSupervisorCanvasPlan({ rootId: "", task, nodes: nodes.map(asNode), summary: "\ud800" }));
  const result = { succeeded: pick(EDGE), failed: pick(EDGE), skipped: pick(EDGE), totalNodes: pick(EDGE) };
  const verification = { verified: pick(EDGE), candidates: pick(EDGE), scopeLabel: pick(["critical nodes", "Critical nodes", "\ud800"]) };
  call("completion", { task, result, verification }, () => feedback.buildSupervisorCompletionNarrative({ task, result: result as never, verification }));
  const reason = " " + "r".repeat(pick([98, 99, 100, 138, 139, 140])) + pick(["😀", "", "\n"]);
  call("abort", { task, reason }, () => feedback.buildSupervisorAbortNarrative({ task, reason }));
  if (nodes[0]) {
    const status = pick(["failed", "failed", "done", "running", "pending"] as const);
    call("node", { task, node: nodes[0], status, reason }, () => feedback.buildSupervisorNodeNarrative({ task, node: asNode(nodes[0]), status, reason }));
  }
}
for (const message of ["\r\nx", "\n", "\u2028a", "a\rb\nc", "m".repeat(199) + "😀", "m".repeat(198) + "😀", "\ud800", "password=" + "hunter2hunter2\nnext", "Bearer " + "abcdef0123456789".repeat(3) + "\nx", "k=" + "sk-" + "Q7w".repeat(16) + "m".repeat(200)]) {
  for (const task of ["t", "şu"]) call("fallback", { task, message }, () => feedback.buildSupervisorFallbackNotice(task, new Error(message)));
}
record.write();
