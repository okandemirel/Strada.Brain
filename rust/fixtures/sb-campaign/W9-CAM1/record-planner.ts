// Records campaign-planner.ts: the prompts it sends and what it makes of scripted replies, the
// coverage audit and resolver, and the evidence predicates. Documents and replies are invented;
// SB_SEED draws held-out inputs.
import { createHash } from "node:crypto";
import {
  CampaignPlanner, groupHeadingsIntoMilestones, looksLikeJsonEcho, namesContent, plannerSystem,
  quotableFactsOf, closingFact, quoteIsAbout, saysItIsNotThere,
} from "../../../../src/campaign/campaign-planner.js";
import { measureGddScope } from "../../../../src/campaign/gdd-scope.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { encodeRequirement } from "../../../../src/campaign/requirement-identity.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const cases = recorder("sb-campaign/W9-CAM1 (planner)");

// The lines each case logs stand beside its input, where it logs any.
const logger = createLogger("info", "cam1.log") as unknown as Record<string, unknown>;
let logged: unknown[] = [];
for (const level of ["error", "warn", "info"]) {
  logger[level] = (message: string, meta?: unknown) => void logged.push([level, message, JSON.parse(JSON.stringify(meta ?? {}))]);
}
logger.debug = () => {};
const keep = (input: Record<string, unknown>) => {
  if (logged.length > 0) input.logs = logged;
  logged = [];
};
const record = {
  case: (name: string, op: string, input: Record<string, unknown>, call: () => unknown) =>
    cases.case(name, op, input, () => {
      logged = [];
      try {
        return call();
      } finally {
        keep(input);
      }
    }),
  caseAsync: (name: string, op: string, input: Record<string, unknown>, call: () => Promise<unknown>) =>
    cases.caseAsync(name, op, input, async () => {
      logged = [];
      try {
        return await call();
      } finally {
        keep(input);
      }
    }),
  write: () => cases.write(),
};
const rand = random(Number(process.env.SB_SEED ?? 7301));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;
pin({ now: 1_800_000_000_000, seed: 11 });

type Reply = { text: string } | { error: string };
const held = (s: string) => (s.length > 6000 ? { sha256: createHash("sha256").update(s, "utf8").digest("hex"), length: s.length } : s);

function provider(replies: Reply[], calls: unknown[]) {
  let at = 0;
  return {
    name: "scripted",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: false, vision: false, systemPrompt: true },
    async chat(system: string, messages: { content: string }[], _tools: unknown[], options?: { maxTokens?: number }) {
      calls.push({ system: held(system), user: held(messages[0]!.content), maxTokens: options?.maxTokens ?? null });
      const reply = replies[Math.min(at++, replies.length - 1)]!;
      if ("error" in reply) throw new Error(reply.error);
      return { text: reply.text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  };
}
const planner = (replies: Reply[], calls: unknown[], none = false) =>
  new CampaignPlanner(none ? undefined : (provider(replies, calls) as never), { streamingEnabled: false });

// ── documents ──────────────────────────────────────────────────────────────
const TOPICS = ["Core Loop", "Controls", "Enemies", "Levels", "Audio", "Save Data", "Settings", "Tutorial", "UI Screens", "Performance", "Build", "Art Direction", "Economy", "Weather", "İskele Kuralları", "Boss Fights", "Photo Mode"];
const LINES = [
  "The keeper relights the lamp before dawn.", "- 12 levels, each with a new tide.", "- Screens: Title, Map, Battle, Result.", "Target 60 fps on a mid phone; boot under 3 seconds.",
  "Music and SFX for every action.", "Progress is saved after each night.", "A tutorial shows the first tap.", "Settings: volume, language.", "Android APK build.", "1. Spawn ships. 2. Guide them.",
  "| Enemy | HP |\n|---|---|\n| Gull | 3 |\n| Wrecker | 12 |", "**Storm**: waves grow every night.", "Menüden oyuna geçiş.", "",
];
const doc = (sections: number) => {
  let out = chance(0.7) ? "# Lantern Moor — Game Design Document\n\n" : "";
  for (let i = 0; i < sections; i++) {
    const n = chance(0.5) ? `${i + 1}. ` : "";
    out += `## ${n}${pick(TOPICS)}${chance(0.1) ? " \"quoted\"" : ""}\n`;
    for (let k = int(4); k >= 0; k--) out += pick(LINES) + "\n";
    out += "\n";
  }
  return out;
};
const headingsOf = (gdd: string) => [...gdd.matchAll(/^## (.*)$/gm)].map((m) => m[1]!);

const ms = (title: string, sections: string[], extra: Record<string, unknown> = {}) => ({
  title, prompt: `Build ${title} in the project and capture a frame of it as proof of work.`, coveredSections: sections, deliverables: [], ...extra,
});
function ladder(gdd: string, drop: number) {
  const h = headingsOf(gdd);
  const kept = h.slice(0, Math.max(0, h.length - drop));
  const size = Math.max(1, Math.ceil(kept.length / (2 + int(3))));
  const out = [];
  for (let i = 0; i < kept.length; i += size) out.push(ms(`Stage ${out.length + 1}`, kept.slice(i, i + size)));
  while (out.length < 2) out.push(ms(`Polish ${out.length}`, []));
  return { milestones: out, excluded: chance(0.3) ? ["multiplayer: the GDD says later"] : [] };
}
const wrap = (json: string) =>
  pick([json, `\`\`\`json\n${json}\n\`\`\``, `<reasoning>thinking {"a":1}</reasoning>\n${json}`, `Here is the plan:\n${json}\nDone.`, `{"note":"ignored"} ${json}`]);
const BROKEN: Reply[] = [
  { text: "" }, { text: "I could not do it." }, { text: "<reasoning>only thinking about it" }, { text: "{\"milestones\": [}" }, { text: "{\"milestones\": []}" },
  { text: "{\"milestones\":[{\"title\":\"a\"}]}" }, { text: "[1,2,3]" }, { error: "429 rate limited" }, { error: "boom" }, { text: "{\"milestones\": \"x\"}" },
  { text: "{\"a\": 1,}" }, { text: "```json\n{\"milestones\":[{\"title\":1,\"prompt\":2}]}\n```" },
];
const titlesReply = (gdd: string): Reply => {
  const h = headingsOf(gdd);
  return pick<Reply>([
    { text: JSON.stringify({ milestones: [{ title: "  Lamp  ", coveredSections: h.slice(0, 3) }, { title: "Ships", coveredSections: [...h.slice(3), "", 5] }] }) },
    { text: wrap(JSON.stringify({ milestones: [{ title: "A".repeat(230), coveredSections: h }, { title: "B" }, { title: "" }] })) },
    { text: JSON.stringify({ milestones: [{ title: "one only" }] }) },
    { text: "{\"milestones\":[null,{\"title\":\"x\"}]}" },
    { text: "no titles here" },
    { error: "stage failed" },
  ]);
};
const promptReply = (): Reply => pick<Reply>([
  { text: "Build the lamp and ships with real scenes and prove them by running the player twice." },
  { text: "<reasoning>x</reasoning>Build the storm system, wire it to the night loop, then capture a frame of the storm.   " },
  { text: "short" }, { text: "{\"milestones\":[{\"title\":\"echo\",\"prompt\":\"an echoed ladder that is long enough to pass\"}]}" },
  { text: "```json\n{\"a\":\"a whole object reply that carries no instruction at all\"}\n```" },
  { text: "[\"list\",\"of\",\"words that is long enough to be a prompt\"]" }, { text: "Implement the menu flow. ".repeat(400) },
  { error: "prompt failed" },
]);

const GATES = [undefined, "off", "shadow", "on"] as const;
type PlanInput = { gdd: string; gddPath?: string; styleNote?: string; scopeGate?: string; replies: Reply[]; none?: boolean; cooling?: boolean };
async function plan(name: string, input: PlanInput) {
  await record.caseAsync(name, "plan", input, async () => {
    ProviderHealthRegistry.resetInstance();
    if (input.cooling) ProviderHealthRegistry.getInstance().recordQuotaExhausted("scripted", "429 quota exhausted");
    const calls: unknown[] = [];
    try {
      const out = await planner(input.replies, calls, input.none).planMilestones(input.gdd, input.gddPath, input.styleNote, input.scopeGate ? { scopeGate: input.scopeGate as never } : {});
      return { ok: out, calls };
    } catch (err) {
      return { error: (err as Error).message, calls };
    }
  });
}

for (let i = 0; i < 60; i++) {
  const gdd = doc(1 + int(i % 9 === 0 ? 40 : 8));
  const good = (drop: number): Reply => ({ text: wrap(JSON.stringify(ladder(gdd, drop))) });
  const script = pick<Reply[]>([
    [good(0)], [good(1 + int(3)), good(0)], [good(1), good(2 + int(2))], [good(2), pick(BROKEN)], [pick(BROKEN), good(0)],
    [pick(BROKEN), pick(BROKEN), titlesReply(gdd), promptReply(), promptReply(), promptReply(), promptReply(), promptReply()],
    [pick(BROKEN), pick(BROKEN), titlesReply(gdd), ...Array.from({ length: 12 }, promptReply)],
    [pick(BROKEN), pick(BROKEN), pick(BROKEN)],
  ]);
  await plan(`plan ${i}`, {
    gdd, replies: script,
    gddPath: chance(0.7) ? "docs/Lantern_GDD.md" : undefined,
    styleNote: chance(0.2) ? "warm, painted" : chance(0.1) ? "" : undefined,
    scopeGate: pick(GATES),
    cooling: chance(0.08),
  });
}
await plan("plan without a provider", { gdd: doc(3), replies: [], none: true });
await plan("plan of an empty document", { gdd: "", replies: [{ text: "nothing" }, { text: "nothing" }, { text: "nothing" }] });

// The briefed path: a document past the window, some briefs failing.
const big = () => {
  let out = "# Big Moor GDD\n\n";
  for (let i = 0; out.length < 165_000; i++) out += `## ${i + 1}. ${pick(TOPICS)}\n` + `- ${i}: ${pick(LINES)}\n`.repeat(120) + `### Detail \"${i}\"\nSpawn 3 gulls. 😀\n\n`;
  return out;
};
for (let i = 0; i < 3; i++) {
  const gdd = big();
  const briefs: Reply[] = Array.from({ length: 40 }, (_, k) => (k % 7 === 2 + i ? { error: "brief failed" } : k % 11 === 4 ? { text: "<reasoning>nothing" } : { text: `  brief ${k} ` + "x".repeat(k === 1 ? 7000 : 5) }));
  await record.caseAsync(`briefed ${i}`, "brief", { gdd, replies: briefs }, async () => {
    const calls: unknown[] = [];
    const out = await (planner(briefs, calls) as unknown as { gddForPlanning(t: string): Promise<{ text: string; briefed: boolean; sections: number; failed: number }> }).gddForPlanning(gdd);
    return { ...out, text: held(out.text), calls };
  });
}
for (const gdd of ["x".repeat(150_000), "y".repeat(150_001), "## A\n" + "z\n".repeat(80_000)]) {
  await record.caseAsync(`window without provider ${gdd.length}`, "brief", { gdd, replies: [], none: true }, async () => {
    const out = await (planner([], [], true) as unknown as { gddForPlanning(t: string): Promise<{ text: string }> }).gddForPlanning(gdd);
    return { ...out, text: held(out.text), calls: [] };
  });
}

// ── coverage ───────────────────────────────────────────────────────────────
const REQS = [
  "lighthouse lamp: the lamp is never lit", "storm waves: no wave system", "save data: progress is not saved", "PlayMode tests: the suite is absent", "tests: missing",
  "Level 12 boss: absent", "tutorial overlay: not shown", "settings menu volume slider: missing", "Android APK build: no artifact", "v2.1 ship routing: absent",
  "İskele köprüsü: yok", "gull enemy HP: not implemented", "audio: music and SFX missing", "suite: tests do not run", "photo mode: nothing", "a: b",
];
const FACTS = [
  "landed: feat: add LampController.cs and Assets/Scripts/Storm/WaveSystem.cs", "landed: 4 files changed, abc1234", "shipped tree: Assets/Settings/VolumeSlider.prefab is missing",
  "shipped tree: SaveData.json written by SaveSystem.cs", "document numbers: gull HP 3 matches", "suite: 12 passed, 0 failed (unfiltered)", "suite: PlayMode 40/40 passed (unfiltered)",
  "suite: LampTests passed (FILTERED or unknown scope)", "landed: TutorialOverlay.unity shows the first tap", "landed: no AudioClip found in Level12.unity",
  "shipped tree: build/LanternMoor.apk 42 MB", "status: green", "landed: ShipRouting2.1.cs", "landed: ShipRouting2_10.cs", "report: the lamp works",
];
const milestone = (i: number) => ({
  title: `M${i} ${pick(TOPICS)}`,
  status: chance(0.8) ? pick(["green", "failed", "pending", ""]) : undefined,
  resultExcerpt: chance(0.4) ? pick(["I lit the lamp.", "r".repeat(400), ""]) : undefined,
  testVerdict: chance(0.5) ? pick(["12 passed, 0 failed", "PlayMode 40/40 passed", "t".repeat(200), ""]) : undefined,
  testVerdictUnfiltered: chance(0.6) ? true : chance(0.5) ? false : undefined,
  commitNote: chance(0.6) ? pick(FACTS).replace(/^landed: /, "") : undefined,
  structureFindings: chance(0.3) ? [pick(FACTS), pick(FACTS), pick(FACTS), pick(FACTS)] : undefined,
  gddClaims: chance(0.3) ? [pick(FACTS), pick(FACTS)] : undefined,
});
const milestones = () => Array.from({ length: int(5) }, (_, i) => milestone(i));
const missingReply = (): Reply => pick<Reply>([
  { text: JSON.stringify({ missing: [pick(REQS), pick(REQS), pick(REQS)] }) },
  { text: wrap(JSON.stringify({ missing: [] })) },
  { text: JSON.stringify({ missing: Array.from({ length: 45 }, (_, i) => `item ${i}: ${"w".repeat(i * 9)}`) }) },
  { text: JSON.stringify({ missing: ["", "  ", 4, "x".repeat(400)] }) },
  { text: JSON.stringify({ missing: ["", 4] }) },
  { text: JSON.stringify({ missing: "all" }) },
  { text: "{\"nothing\": 1}" }, { text: "not json" }, { text: "{bad json}" }, { error: "audit down" },
]);
for (let i = 0; i < 60; i++) {
  const gdd = doc(1 + int(4));
  const before = milestones();
  const prior = chance(0.5)
    ? before.map((m) => ({ ...m, coverageGap: chance(0.6) ? pick(REQS) : undefined, coverageClosed: chance(0.5), coverageClosedRevision: chance(0.6) ? "rev1" : undefined }))
    : before;
  const options = { identity: true, gddSha256: chance(0.5) ? "abc" : undefined, gddRevision: chance(0.5) ? int(4) : undefined, treeRevision: chance(0.6) ? "rev1" : undefined };
  const replies = [missingReply(), missingReply()];
  let encoded: string[] = [];
  await record.caseAsync(`audit ${i}`, "audit", { gdd, milestones: prior, options, replies }, async () => {
    const calls: unknown[] = [];
    try {
      encoded = await planner(replies, calls).auditCoverage(gdd, prior as never, options);
      return { ok: encoded, calls };
    } catch (err) {
      return { error: (err as Error).message, calls };
    }
  });
  // A second audit of the same ladder with the first one's identities held.
  if (encoded.length > 0) {
    const carried = encoded.map((gap, k) => ({ ...milestone(k), coverageGap: gap, coverageClosed: chance(0.6), coverageClosedRevision: pick(["rev1", "rev2", undefined]) }));
    const again = [{ text: JSON.stringify({ missing: [pick(REQS), pick(REQS), encoded[0]!.replace(/ \[.*$/, "") + " now"] }) }];
    await record.caseAsync(`audit again ${i}`, "audit", { gdd, milestones: carried, options, replies: again }, async () => {
      const calls: unknown[] = [];
      encoded = await planner(again, calls).auditCoverage(gdd, carried as never, options);
      return { ok: encoded, calls };
    });
  }
  const requirements = chance(0.1) ? [] : [...encoded, ...Array.from({ length: int(chance(0.1) ? 40 : 5) }, () => pick(REQS))];
  const ladderNow = [...milestones(), { title: "facts", status: "green", structureFindings: [pick(FACTS), pick(FACTS), pick(FACTS)], commitNote: pick(FACTS), testVerdict: "40 passed", testVerdictUnfiltered: true }];
  const shown = quotableFactsOf(ladderNow as never);
  const verdict = (id: number) => ({
    id,
    delivered: chance(0.85),
    evidence: shown.length && chance(0.8) ? pick(shown).slice(int(3), chance(0.8) ? undefined : 8 + int(8)) : pick([...FACTS, "x", "nowhere in the record at all"]),
  });
  const verdicts = Array.from({ length: Math.min(requirements.length, 30) }, (_, k) => verdict(k + 1));
  if (verdicts.length > 1 && chance(0.2)) verdicts.push(verdict(1));
  const answer: Reply = chance(0.85)
    ? { text: wrap(JSON.stringify({ verdicts })) }
    : pick<Reply>([{ text: "{\"verdicts\":[{\"id\":0,\"delivered\":true}]}" }, { text: "none" }, { text: "{\"verdicts\":{}}" }, { error: "resolver down" }]);
  const revision = chance(0.7) ? { revision: pick(["rev1", "rev2", ""]) } : undefined;
  await record.caseAsync(`resolve ${i}`, "resolve", { gdd, requirements, milestones: ladderNow, options: revision, replies: [answer] }, async () => {
    const calls: unknown[] = [];
    try {
      return { ok: await planner([answer], calls).resolveCoverageGaps(gdd, requirements, ladderNow as never, revision), calls };
    } catch (err) {
      return { error: (err as Error).message, calls };
    }
  });
}
for (const op of ["audit", "resolve"] as const) {
  const input = { gdd: "## A\nb", milestones: [], options: null, requirements: ["a: b"], replies: [], none: true };
  await record.caseAsync(`${op} without a provider`, op, input, async () => {
    try {
      const p = planner([], [], true);
      return { ok: op === "audit" ? await p.auditCoverage(input.gdd, []) : await p.resolveCoverageGaps(input.gdd, input.requirements, []), calls: [] };
    } catch (err) {
      return { error: (err as Error).message, calls: [] };
    }
  });
}

// ── predicates ─────────────────────────────────────────────────────────────
const facts = [...FACTS, "suite: testler geçti (unfiltered)", "suite: 3 tests passed", "suite: all green, no failures (unfiltered)", "suite: ", "landed: "];
for (const [i, requirement] of REQS.entries()) {
  record.case(`about ${i}`, "about", { requirement, facts }, () => facts.map((f) => quoteIsAbout(requirement, f)));
}
const extras = ["suite: all tests pass: missing", "testler: eksik", "the whole suite: absent", "playmode tests passing: no milestone implemented it", "test coverage runs green", "all test cases pass", "every PlayMode case is green"];
for (const [i, requirement] of extras.entries()) {
  record.case(`about extra ${i}`, "about", { requirement, facts }, () => facts.map((f) => quoteIsAbout(requirement, f)));
}
record.case("content and absence", "content", { facts }, () => facts.map((f) => [namesContent(f), saysItIsNotThere(f)]));
const echoes = ["", "{}", "{\"milestones\":[]}", "[1]", "[{\"a\":1}]", "```json\n{\"a\":1}\n```", "{\"a\":1} and a long tail of prose that goes on and on", "Do {\"milestones\": 1}", "{ \"milestones\" : x} tail tail tail tail tail tail", "```{}```", "[ unclosed", "{ unclosed"];
record.case("echoes", "echo", { texts: echoes }, () => echoes.map((t) => looksLikeJsonEcho(t)));
for (let i = 0; i < 40; i++) {
  const list = [...milestones(), milestone(9)];
  const requirement = pick(REQS);
  record.case(`facts ${i}`, "facts", { milestones: list, requirement }, () => {
    const all = quotableFactsOf(list as never);
    return { all, closing: closingFact(requirement, all) ?? null };
  });
}
const many = [0, 1, 2, 7, 23, 61, 140].map((n) => doc(n));
many.push("## 1. 2.\n## 3.\n## Real\n## 4. Photo Mode\n## " + "long ".repeat(60));
for (const [i, gdd] of many.entries()) {
  record.case(`group ${i}`, "group", { gdd }, () => groupHeadingsIntoMilestones(measureGddScope(gdd)));
  for (const gate of ["off", "shadow", "on"] as const) {
    for (const saved of [true, false]) {
      record.case(`system ${i} ${gate} ${saved}`, "system", { gdd, saved, gate }, () => held(plannerSystem(measureGddScope(gdd), saved, gate)));
    }
  }
}
// A requirement whose quote was inherited from a reworded predecessor: read on
// this tree, read on another, and with a revision missing on either side.
const pair = REQS.flatMap((requirement) => FACTS.map((fact) => [requirement, fact] as const))
  .find(([requirement, fact]) => closingFact(requirement, [fact]) !== undefined)!;
const carriedRequirement = (carriedAtRevision: string | undefined, supersedes?: string[]) =>
  encodeRequirement({ id: "r-2", lineage: "r-1", text: pair[0], evidenceCarried: true, carriedAtRevision, supersedes });
const carriedLadder = [{ title: "facts", status: "green", structureFindings: [pair[1]] }];
for (const [i, [carriedAt, revision, supersedes]] of ([
  ["rev1", "rev1", ["r-1", "r-0"]], ["rev1", "rev1", undefined], ["rev1", "rev2", undefined], [undefined, "rev1", undefined], ["rev1", undefined, undefined],
] as const).entries()) {
  const requirements = [carriedRequirement(carriedAt, supersedes as string[] | undefined)];
  const answer: Reply = { text: JSON.stringify({ verdicts: [{ id: 1, delivered: false, evidence: "" }] }) };
  const options = revision === undefined ? {} : { revision };
  const gdd = doc(1);
  await record.caseAsync(`resolve carried ${i}`, "resolve", { gdd, requirements, milestones: carriedLadder, options, replies: [answer] }, async () => {
    const calls: unknown[] = [];
    return { ok: await planner([answer], calls).resolveCoverageGaps(gdd, requirements, carriedLadder as never, options), calls };
  });
}
record.write(process.argv[2]!);
