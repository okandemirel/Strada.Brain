// The smaller members: the user content of a turn, a hot-loaded skill, the settled goal tree,
// the bound of the last-seen routing, and a shared store of authorized paths.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { GoalStorage } from "../../../../src/goals/goal-storage.js";
import { buildUserContent } from "../../../../src/agents/orchestrator.js";
import { build, logs } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 8 });
const rec = recorder("W8-AG1-misc");

const BYTES = "iVBORw0KGgo=";
const att = (name: string, extra: Record<string, unknown> = {}) => ({ type: "image", name, ...extra });
const png = att("a.png", { mimeType: "image/png", data: { $bytes: BYTES } });
const linked = att("b.jpg", { mimeType: "image/jpeg", url: "https://example.invalid/b.jpg" });
const both = att("c.gif", { mimeType: "image/gif", data: { $bytes: BYTES }, url: "https://example.invalid/c.gif" });
const doc = att("d.pdf", { type: "file", mimeType: "application/pdf", size: 4 });
const bare = att("e");
const tiff = att("f.tif", { mimeType: "image/tiff", data: { $bytes: BYTES } });
const hollow = att("g.png", { mimeType: "image/png" });
const CONTENT: Array<[string, any]> = [];
for (const [name, attachments] of [["none", undefined], ["empty", []], ["png", [png]], ["linked and both", [linked, both]], ["mixed", [doc, png, bare]], ["no image", [doc, bare, tiff, hollow]]] as const) {
  for (const supportsVision of [false, true]) {
    for (const text of ["", "look 😀"]) CONTENT.push([`${name} ${supportsVision} ${text.length}`, { text, attachments, supportsVision }]);
  }
}
const revive = (a: any) => (a?.data ? { ...a, data: Buffer.from(a.data.$bytes, "base64") } : a);
for (const [name, input] of CONTENT) {
  rec.case(`content ${name}`, "content", input, () => buildUserContent(input.text, input.attachments?.map(revive), input.supportsVision));
}

const tool = (name: string, id: string) => ({ name, description: id, inputSchema: { type: "object", properties: {} }, execute: async () => ({ content: "" }) });
const SKILLS: Array<[string, any]> = [
  ["no verdict", { verdict: null }],
  ["no tools", { verdict: { status: "gated", path: "/s", gateReason: "no" } }],
  ["empty tools", { verdict: { status: "active", path: "/s", tools: [] } }],
  ["some held", { verdict: { status: "active", path: "/s", tools: ["held#1", "grep#2", "fresh#1", "fresh#2"] } }],
  ["loader throws", { throws: "scan failed" }],
];
for (const [name, input] of SKILLS) {
  await rec.caseAsync(`skill ${name}`, "skill", input, async () => {
    const made = new Map<string, any>();
    const of = (key: string) => made.get(key) ?? made.set(key, tool(key.split("#")[0]!, key)).get(key);
    const asked: string[] = [];
    const o = build({
      tools: [of("grep#1"), of("held#1")],
      onSkillCreated: async (path: string) => {
        asked.push(path);
        if (input.throws) throw new Error(input.throws);
        return input.verdict && { ...input.verdict, ...(input.verdict.tools ? { tools: input.verdict.tools.map(of) } : {}) };
      },
    });
    let verdict: any = null;
    let thrown: unknown = null;
    try {
      verdict = await o.hotLoadSkill("/skills/x");
    } catch (error: any) {
      thrown = error.message;
    }
    return {
      asked, thrown,
      verdict: verdict && { ...verdict, ...(verdict.tools ? { tools: verdict.tools.map((t: any) => t.description) } : {}) },
      held: [...o.tools.values()].map((t: any) => t.description),
    };
  });
}

const SETTLE: Array<[string, any]> = [
  ["no tree", { scope: "other", status: "completed" }],
  ["no storage", { scope: "scope-1", status: "completed", noStorage: true }],
  ["completed", { scope: "scope-1", status: "completed" }],
  ["blocked", { scope: "scope-1", status: "blocked" }],
  ["storage fails", { scope: "scope-1", status: "failed", broken: true }],
];
for (const [name, input] of SETTLE) {
  await rec.caseAsync(`settle ${name}`, "settle", input, async () => {
    const storage = new GoalStorage(join(mkdtempSync(join(tmpdir(), "ag1-")), "goals.db"));
    const goal = { rootId: "root-1", sessionId: "scope-1", taskDescription: "a goal", nodes: new Map(), createdAt: 1 };
    if (!input.broken) {
      storage.initialize();
      storage.upsertTree(goal as never, "executing");
    }
    const o = build();
    o.activeGoalTrees.set("scope-1", goal);
    if (!input.noStorage) o.setGoalStorage(storage);
    logs();
    o.settleGoalTree(input.scope, input.status);
    const status = input.broken ? null : (storage as any).db.prepare("SELECT status FROM goal_trees WHERE root_id = ?").get("root-1").status;
    return { status, logs: logs().filter((l) => l.startsWith("warn")) };
  });
}

rec.case("routing bound", "routing", { chats: 1002, again: "chat-1" }, () => {
  const o = build();
  const msg = (i: number) => ({ channelType: "web", userId: `u-${i}`, conversationId: undefined });
  for (let i = 0; i < 1000; i++) o.rememberRouting(`chat-${i}`, msg(i));
  // Seen again: it keeps its place in line.
  o.rememberRouting("chat-1", msg(7));
  o.rememberRouting("chat-1000", msg(1000));
  o.rememberRouting("chat-1001", msg(1001));
  const keys = [...o.lastRoutingByChat.keys()];
  return { size: keys.length, first: keys.slice(0, 3), last: keys.slice(-3) };
});

rec.case("shared paths", "paths", {}, () => {
  const authorizedPathsStore = new Map<string, readonly string[]>();
  const a = build({ authorizedPathsStore });
  const b = build({ authorizedPathsStore });
  a.seedUserAuthorizedPaths("chat-1", ["/srv/a"]);
  b.seedUserAuthorizedPaths("chat-1", ["/srv/b", "/srv/a"]);
  return [a.userAuthorizedPathsSnapshot("chat-1"), b.userAuthorizedPathsSnapshot("chat-1"), a.userAuthorizedPathsSnapshot("chat-2")];
});

rec.write();
