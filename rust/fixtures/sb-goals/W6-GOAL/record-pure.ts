// Records the text-building surface of W6-GOAL from the original. Run through record.mjs.
// SB_SEED draws other random inputs than the committed fixture holds.
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { renderGoalTree, summarizeTree } from "../../../../src/goals/goal-renderer.js";
import { calculateProgress, renderProgressBar } from "../../../../src/goals/goal-progress.js";
import { buildGoalNarrativeFeedback, formatGoalPlanMarkdown } from "../../../../src/goals/goal-feedback.js";
import { formatResumePrompt, isTreeStale, prepareTreeForResume, prepareTreeForRetry } from "../../../../src/goals/goal-resume.js";
import { getMermaidInkUrl, renderChainMermaid, renderGoalTreeMermaid, wrapMermaidForWeb } from "../../../../src/visualization/mermaid-renderer.js";
import { buildTaskProgressSummary } from "../../../../src/tasks/progress-signals.js";
import { buildBatchedPrompt, buildBurstOrQueueNotice } from "../../../../src/tasks/message-bursting.js";
import { detectCommand } from "../../../../src/tasks/command-detector.js";
import { describeResumeFailure, formatCheckpointStage, stillRunningNotice, truncate } from "../../../../src/tasks/checkpoint-replay.js";
import * as feedback from "../../../../src/supervisor/supervisor-feedback.js";
import { decompositionFailureRoot } from "../../../../src/goals/decomposition-failure-archive.js";

const NOW = 1_790_000_000_000;
const seed = Number(process.env.SB_SEED ?? 1);
const rand = random(seed);
pin({ now: NOW });
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (n: number) => int(n) === 0;
const many = <T>(most: number, one: (i: number) => T): T[] => Array.from({ length: int(most + 1) }, (_, i) => one(i));

const WORDS = ["build", "the", "scene", "prefab", "ve", "için", "dosya", "düzelt", "Güncelle", "İptal", "ŞU", "çöz", "bak", "hata", "mesaj", "görev", "dağıt",
  "a<b>&\"c\"", "[x]{y}(z);|", "😀", "𝔸", "İ", "line\nbreak", "tab\there", "nb\u00a0sp", "\u2028", "\ufeff", "**bold**", "- item", "  ", "x".repeat(90), "😀".repeat(45), "\ud800"];
const sentence = (most = 9) => many(most, () => pick(WORDS)).join(pick([" ", " ", "  ", "\n"]));
const STATUS = ["pending", "executing", "completed", "failed", "skipped"] as const;
const TEXT = () => (chance(8) ? "" : chance(14) ? sentence(40) : sentence());

function tree() {
  const nodes: any[] = [];
  const count = chance(10) ? 0 : chance(14) ? 25 + int(60) : 1 + int(9);
  const rootStatus = pick(STATUS);
  nodes.push({ id: "r", parentId: null, task: TEXT(), dependsOn: [], depth: 0, status: rootStatus, createdAt: -int(5), updatedAt: -int(3) * 40_000_000 });
  for (let i = 0; i < count; i++) {
    const parent = chance(4) && i > 0 ? `n${int(i)}` : chance(15) ? "gone" : "r";
    const node: any = {
      id: `n${i}`,
      parentId: chance(20) ? null : parent,
      task: TEXT(),
      dependsOn: many(2, () => (chance(6) ? "ghost" : chance(4) ? "r" : `n${int(count)}`)),
      depth: 1,
      status: chance(3) ? "completed" : pick(STATUS),
      createdAt: -int(6),
      updatedAt: chance(3) ? -90_000_000 : -int(100_000_000),
    };
    if (!chance(3)) node.startedAt = chance(8) ? 0 : 1 + int(10_000);
    if (!chance(3)) node.completedAt = chance(8) ? 0 : int(200_000);
    if (chance(5)) node.result = sentence(3);
    if (chance(5)) node.error = sentence(3);
    nodes.push(node);
  }
  return { rootId: chance(30) ? "absent" : "r", sessionId: "s", task: TEXT(), createdAt: chance(3) ? -90_000_000 : -int(100_000), nodes };
}

/** A tree as the original holds it; `createdAt`/`updatedAt` of the input are offsets from now. */
function built(input: ReturnType<typeof tree>): any {
  return {
    rootId: input.rootId,
    sessionId: input.sessionId,
    taskDescription: input.task,
    createdAt: NOW + input.createdAt,
    nodes: new Map(input.nodes.map((n) => [n.id, { ...n, createdAt: NOW + n.createdAt, updatedAt: NOW + n.updatedAt }])),
  };
}
const offset = (n: number) => n - NOW;
const shown = (t: any) => [...t.nodes.values()].map((n: any) => ({
  id: n.id, status: n.status, result: n.result ?? null, error: n.error ?? null,
  startedAt: n.startedAt ?? null, completedAt: n.completedAt ?? null, updatedAt: offset(n.updatedAt),
  reviewStatus: n.reviewStatus ?? null, reviewIterations: n.reviewIterations ?? null,
}));

const record = recorder("W6-GOAL pure");
let serial = 0;
const call = (op: string, input: unknown, run: () => unknown) => record.case(`${op} ${serial++}`, op, input, run);

for (let i = 0; i < 90; i++) {
  const input = tree();
  const spin = int(1000);
  const options = chance(3) ? null : { annotate: chance(2), format: chance(6) ? "mermaid" : "ascii", channel: pick([null, "web", "telegram"]) };
  Date.now = () => NOW + spin;
  call("render", { tree: input, options, spin }, () =>
    renderGoalTree(built(input), options === null ? undefined : { annotateParallelizable: options.annotate, format: options.format as "ascii", ...(options.channel === null ? {} : { channelType: options.channel }) }));
  Date.now = () => NOW;
  call("summary", { tree: input }, () => summarizeTree(built(input)));
  call("progress", { tree: input }, () => calculateProgress(built(input)));
  const seedText = chance(2) ? null : TEXT();
  call("narrative", { tree: input, seed: seedText }, () => {
    const f = buildGoalNarrativeFeedback(built(input), seedText ?? undefined);
    return { language: f.language, narrative: f.narrative, current: f.milestone.current, total: f.milestone.total, label: f.milestone.label, focus: f.focusTasks };
  });
  const plan = { seed: chance(2) ? null : TEXT(), updated: chance(2), max: chance(2) ? null : pick([0, 1, 2, 3, -1, -3, 2.7, 100]) };
  call("markdown", { tree: input, plan }, () =>
    formatGoalPlanMarkdown(built(input), { ...(plan.seed === null ? {} : { seedText: plan.seed }), updated: plan.updated, ...(plan.max === null ? {} : { maxSteps: plan.max }) }));
  call("resume", { tree: input }, () => shown(prepareTreeForResume(built(input))));
  const nodeId = chance(2) ? null : chance(5) ? "" : chance(8) ? "r" : `n${int(8)}`;
  call("retry", { tree: input, nodeId }, () => shown(prepareTreeForRetry(built(input), (nodeId ?? undefined) as never)));
  call("stale", { tree: input }, () => isTreeStale(built(input)));
  call("mermaid", { tree: input }, () => {
    const code = renderGoalTreeMermaid(built(input));
    return { code, url: getMermaidInkUrl(code), web: wrapMermaidForWeb(code) };
  });
}
for (let i = 0; i < 40; i++) {
  const trees = Array.from({ length: int(4) }, tree);
  call("prompt", { trees }, () => formatResumePrompt(trees.map(built)));
}
for (const [completed, total, width] of [[0, 0, 10], [1, 3, 10], [2, 3, 10], [3, 3, 10], [5, 3, 10], [1, 8, 4], [0, 5, -1], [0, 0, -2], [1, 2, 0], [1, 2, 3.5], [0, 0, 2.5], [-1, 4, 10], [1, 6, 9]]) {
  call("bar", { completed, total, width }, () => renderProgressBar(completed!, total!, width!));
}
for (let i = 0; i < 80; i++) {
  const steps = many(5, () => ({
    name: sentence(4),
    status: pick([...STATUS, "other", "constructor", "__proto__", "toString", "valueOf", "hasOwnProperty", "", "__lookupGetter__"]),
    duration: chance(3) ? null : pick([0, 12.4, 12.5, -2.5, 3000]),
  }));
  call("chain", { steps }, () => renderChainMermaid(steps.map((s) => ({ name: s.name, status: s.status, ...(s.duration === null ? {} : { duration: s.duration }) }))));
}

const KINDS = ["other", "status", "heartbeat", "editing", "verification", "analysis", "inspection", "clarification", "visibility", "replanning", "delegation", "loop_recovery", "goal"] as const;
const FILES = ["src/a.ts", "a.ts", "/tmp/x/b.cs", "c/", "", "/", "dir/d e.md", "..", "😀.png"];
for (let i = 0; i < 180; i++) {
  const task = { title: chance(6) ? pick(["", "  \n "]) : sentence(14), prompt: TEXT() };
  const update = chance(8) ? null : chance(8) ? sentence() : {
    kind: pick(KINDS), message: sentence(3),
    ...(chance(8) ? { userSummary: pick(["", "  ", " done  ", sentence()]) } : {}),
    ...(chance(2) ? { files: many(6, () => pick(FILES)) } : {}),
  };
  const language = pick([null, "en", "tr", "de", "ja"]);
  const progress = chance(2) ? null : { current: int(5), total: int(9), unit: pick(["steps", "adım", ""]) };
  call("signal", { task, update, language, progress }, () =>
    buildTaskProgressSummary(task, (update ?? undefined) as never, (language ?? undefined) as never, progress ?? undefined));
}
for (let i = 0; i < 80; i++) {
  const messages = many(4, () => (chance(5) ? "" : sentence()));
  const queued = chance(2);
  call("batch", { messages }, () => buildBatchedPrompt(messages.map((text) => ({ text }))));
  call("notice", { messages, queued }, () => buildBurstOrQueueNotice(messages.map((text) => ({ text })), queued));
}

const SLASH = ["/status", "/cancel", "/tasks", "/detail", "/help", "/pause", "/resume", "/model", "/iptal", "/durum", "/gorevler", "/detay", "/yardim", "/duraklat", "/devam",
  "/goal", "/hedef", "/autonomous", "/autonomy", "/otonom", "/otonomi", "/persona", "/kisilik", "/daemon", "/arka-plan", "/agent", "/ajan", "/routing", "/yonlendirme", "/token",
  "/budget", "/butce", "/bütçe", "/retry", "/dene", "/continue", "/surdur", "/sürdür", "/vault", "/campaign", "/kampanya", "/build", "/insa", "/inşa", "/measure", "/olc", "/ölç",
  "/guardian", "/bekci", "/bekçi", "/run", "/calistir", "/çalıştır", "/STATUS", "/BÜTÇE", "/İPTAL", "/nope", "constructor", "Constructor", "__proto__", "__PROTO__", "toString", "valueOf", "hasOwnProperty"];
const PHRASES = ["iptal et", "İptal et", "IPTAL ET", "iptal etme", "cancel", "cancel task", "cancel it", "cancel this task", "cancel the current task", "cancel that", "pause", "pause it", "duraklat",
  "devam et", "resume", "resume task", "resume it", "durum ne", "durumu ne", "ne durumdasın", "durumdasin", "task status", "what's the status", "what is the status", "görevleri göster",
  "görevler listele", "görevlerimi göster", "show tasks", "list my tasks", "cancel items older than a week", "Cancel Task", "cancel the\u00a0task"];
const EXTRA = ["please", "now", "right now", "lütfen", "hemen", "şimdi", "bunu", "şunu", "sunu", "onu", "bu görevi", "o işi", "it", "this task", "thanks", "thank you", "teşekkürler", "artık", "for now", "şimdilik",
  "task_abc-1", "task_", ".", "!", ",", "!!", "soon", "the", "that task"];
for (let i = 0; i < 500; i++) {
  const text = pick(["", "  ", "\n"]) + pick([pick(SLASH), pick(PHRASES), pick(PHRASES), sentence(5)]) +
    many(3, () => pick([" ", " ", "  ", ", ", ". ", ""]) + pick(EXTRA)).join("") + pick(["", " ", " .", "!"]);
  call("command", { text }, () => {
    const found = detectCommand(text) as any;
    return typeof found.command === "string" || found.type !== "command"
      ? found
      : { type: "member", member: found.command === Object.prototype.constructor ? "constructor" : "__proto__", args: found.args };
  });
}

const REASONS = [null, "", "resume_in_flight", "not_found", "chat_mismatch", "user_mismatch", "empty_last_user_message", "no_store", "boom"];
for (const reason of REASONS) call("failure", { reason }, () => describeResumeFailure(reason ?? undefined));
for (const stage of ["budget_exceeded", "provider_failed", "manual_pause", "other", ""]) call("stage", { stage }, () => formatCheckpointStage(stage));
for (let i = 0; i < 60; i++) {
  const s = chance(6) ? "" : sentence(6);
  const max = pick([0, 1, 2, 3, 4, 10, 40, -1, 2.5]);
  call("truncate", { s, max }, () => truncate(s, max));
}
for (const status of ["pending", "planning", "executing", "paused", "waiting_for_input", "completed", "failed", "blocked", "cancelled"]) {
  call("running", { id: "task_1", status }, () => stillRunningNotice({ id: "task_1", status } as never));
}

const PREFERENCES = ["speed", "cost", "quality"] as const;
const tagged = (i: number) => ({
  id: `goal_${i}`,
  task: TEXT(),
  preference: pick(PREFERENCES),
  provider: chance(3) ? null : pick(["claude", "openai", "", "kimi", "groq"]),
});
const asNode = (n: ReturnType<typeof tagged>) => ({ id: n.id, task: n.task, capabilityProfile: { preference: n.preference }, ...(n.provider === null ? {} : { assignedProvider: n.provider }) }) as any;
// Built from two pieces: an invented key, so that the redaction has something to mask.
const KEY = "sk-" + "ant-api03-" + "Zz9".repeat(12);
for (let i = 0; i < 60; i++) {
  const task = TEXT();
  const nodes = many(7, tagged);
  call("normalize", { task }, () => feedback.normalizeSupervisorProgressMarkdown(task + "\n  - " + task + "\n-\n- x"));
  call("activation", { task }, () => feedback.buildSupervisorActivationNarrative(task));
  const message = pick(["boom", "", "  \nsecond", `failed with ${KEY}\nmore`, "é".repeat(300), "😀".repeat(150), sentence(), `token=${"abcdefgh".repeat(30)}`]);
  call("fallback", { task, message }, () => feedback.buildSupervisorFallbackNotice(task, new Error(message)));
  const plan = { task, nodeCount: int(20), nodes, totalWaves: int(5), fallback: chance(3) };
  call("plan", plan, () => feedback.buildSupervisorPlanNarrative({ ...plan, nodes: nodes.map(asNode) }));
  const wave = { task, waveIndex: int(4), totalWaves: int(3), nodes };
  call("wave", wave, () => feedback.buildSupervisorWaveNarrative({ ...wave, nodes: nodes.map(asNode) }));
  call("verification", { task }, () => feedback.buildSupervisorVerificationNarrative(task));
  const result = { succeeded: int(5), failed: int(3), skipped: int(3), totalNodes: int(9) };
  const verification = chance(3) ? null : { verified: int(3), candidates: int(5), scopeLabel: pick([null, "critical nodes", "nodes", "other", ""]) };
  call("completion", { task, result, verification }, () =>
    feedback.buildSupervisorCompletionNarrative({ task, result: result as never, ...(verification === null ? {} : { verification: { verified: verification.verified, candidates: verification.candidates, ...(verification.scopeLabel === null ? {} : { scopeLabel: verification.scopeLabel }) } }) }));
  const reason = chance(5) ? "  " : sentence(30);
  call("abort", { task, reason }, () => feedback.buildSupervisorAbortNarrative({ task, reason }));
  const node = tagged(0);
  const status = pick(["pending", "running", "verifying", "done", "failed", "skipped"] as const);
  const why = chance(2) ? null : chance(4) ? "" : sentence(30);
  call("node", { task, node, status, reason: why }, () => feedback.buildSupervisorNodeNarrative({ task, node: asNode(node), status, ...(why === null ? {} : { reason: why }) }));
  call("canvasPlan", { rootId: "goal_root", nodes, summary: task }, () => feedback.buildSupervisorCanvasPlan({ rootId: "goal_root", task, nodes: nodes.map(asNode), summary: task }));
  const tone = pick([null, "info", "active", "success", "error"] as const);
  call("canvasSummary", { rootId: "goal_root", summary: task, tone }, () => feedback.buildSupervisorCanvasSummaryUpdate({ rootId: "goal_root", summary: task, ...(tone === null ? {} : { tone }) }));
  call("canvasNode", { node, status }, () => feedback.buildSupervisorCanvasNodeUpdate({ node: asNode(node), status }));
}

const ENVS: Array<Record<string, string>> = [
  { STRADA_DECOMPOSITION_FAILURE_DIR: "/tmp/x" },
  { STRADA_DECOMPOSITION_FAILURE_DIR: "", STRADA_HOME: "/srv/s" },
  { STRADA_HOME: "/srv/s/" },
  { STRADA_HOME: "" },
  { VITEST: "", STRADA_HOME: "rel" },
];
for (const env of ENVS) call("failureRoot", { env }, () => decompositionFailureRoot(env));

record.write();
