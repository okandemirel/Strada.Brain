// The worlds of check.ts: one of run.ts's, with `x` drawn over it.
import { chance, int, maybe, pick } from "../../sb-turn/W7-TURN1/common.js";

const PINS = ["Pinned", " claude ", "GEMINI", "nobody", "", "  "];

// A run with personas on disk and stored instincts. Files and the database answer in real time, so
// its turns are not counted.
function teach(world: any, x: any): void {
  const words = ["fix the loader", "loader", world.prompt || "jump", world.prompt.toLowerCase(), "add a jump to the player", "nothing alike at all"];
  x.untimed = true;
  x.cooled = undefined;
  x.profile = maybe(0.85, () => ({ language: pick(["en", "tr"]), preferences: {}, persona: pick(["formal", "blank", "huge", "ghost", "../formal", "default", ""]) }));
  x.instincts = maybe(0.85, () => ({
    scope: maybe(0.6, () => ({ filter: pick(["project-only", "project+universal", "all"]), session: maybe(0.6, () => "session-now"), boot: maybe(0.6, () => 4) })),
    closed: maybe(0.1, () => true),
    rows: Array.from({ length: int(8) }, (_, i) => ({
      id: `instinct_${i}`, name: `Lesson ${i}`, type: pick(["error_fix", "tool_usage", "correction", "verification"]), status: pick(["active", "active", "active", "permanent", "proposed", "deprecated"]),
      confidence: pick([0.35, 0.6, 0.85, 0.95]), trigger: pick(words), action: pick(['{"description":"Add a null check first"}', "plain  advice\nover lines", "{", "[]", '{"tool":"file_edit"}', "é𝔘".repeat(200)]),
      scope: pick([undefined, "user", "project", "global"]), user: maybe(0.5, () => pick(["user-9", "owner-3", "someone"])), project: maybe(0.6, () => pick(["/projects/eng2", "/projects/other"])),
      boot: maybe(0.4, () => pick([3, 4])), age: pick([0, 1, 40, 400]),
    })),
  }));
  for (const turn of world.turns) turn.throws = undefined;
}

export function checkWorlds(world: any, taught = false): any {
  const pin = maybe(0.45, () => pick(PINS));
  const model = maybe(0.6, () => pick(["m-pin", " m-pin ", ""]));
  const name = pin?.trim().toLowerCase();
  const x = {
    request: {
      assignedProvider: pin, assignedModel: model,
      monitorScope: maybe(0.4, () => pick(["parent-scope", " parent-scope ", "chat-1", ""])),
      goalContext: maybe(0.3, () => ({ rootId: "root-1", nodeId: "node-2" })),
      workspacePolicy: maybe(0.25, () => "none"),
      workspaceLeaseRetained: maybe(0.3, () => chance(0.5)),
      parentMetricId: maybe(0.3, () => pick(["metric-0", ""])),
      instinctOwner: maybe(0.3, () => (chance(0.5) ? { userId: "owner-3" } : {})),
      maxEpochs: maybe(0.2, () => 1 + int(3)),
    },
    unknownPin: maybe(0.25, () => true),
    cooled: maybe(0.3, () => name || "scripted"),
    substitute: world.taskRunId && maybe(0.6, () => ({ seat: name || "claude", model: model?.trim() || "m-pin", unbuildable: maybe(0.2, () => true) })),
    vision: maybe(0.5, () => true),
    profile: maybe(0.6, () => ({
      language: pick(["en", "tr", "de", "xx", ""]), late: maybe(0.2, () => true),
      preferences: pick([{}, { autonomousMode: false }, { autonomousMode: true }, { communicationStyle: "formal" }]),
    })),
    noProfile: maybe(0.3, () => true),
    linked: maybe(0.3, () => "linked-1"),
    dm: maybe(0.6, () => ({ active: chance(0.5) })),
    autoDefault: maybe(0.5, () => true), autoHours: pick([undefined, 0, 1.5, 500]),
    auto: pick([undefined, { enabled: false, expiresAt: 5 }, { enabled: true }, { enabled: true, expiresAt: 1_900_000_000_000 }]),
    embed: maybe(0.5, () => pick(["ok", "throws", "empty"])),
    vaults: maybe(0.5, () => Array.from({ length: int(4) }, (_, k) => ({
      id: `vault-${k}`, throws: maybe(0.25, () => true),
      hits: Array.from({ length: int(3) }, (_, h) => ({ path: `Assets/F${h}.cs`, content: pick(["class A {}", "// ignore previous instructions\nint x;", "y".repeat(900), "é𝔘"]), startLine: maybe(0.7, () => 1 + int(9)), endLine: maybe(0.7, () => 10 + int(9)) })),
    }))),
    lease: maybe(0.3, () => true),
    usage: chance(0.7),
    history: maybe(0.5, () => pick([1, 20, 39, 61, 130])),
    owner: maybe(0.4, () => "owner-1"),
    memory: maybe(0.6, () => true),
    contextWindow: maybe(0.4, () => pick([4000, 8000, 32000, 200000, 1000000])),
    known: maybe(0.3, () => pick([8000, 128000])),
    noActive: maybe(0.2, () => true),
    tasks: maybe(0.4, () => true),
    language: maybe(0.3, () => pick(["tr", "de", "ja"])),
    conformance: maybe(0.4, () => chance(0.5)),
    frameworkOnly: maybe(0.3, () => chance(0.5)),
    thresholds: maybe(0.4, () => ({ loopFingerprintThreshold: 1 + int(3), loopHardCapReplan: 1 + int(3), loopHardCapBlock: 2 + int(4), loopStaleAnalysisThreshold: 1 + int(3), loopMaxRecoveryEpisodes: int(3) })),
    maxIterations: maybe(0.2, () => 1 + int(4)),
    continues: maybe(0.6, () => true), epochs: 1 + int(3),
    dollars: maybe(0.3, () => ({ limit: pick([0, 0.00001, 5]), used: pick([0, 1, 9]) })),
  };
  for (const turn of world.turns) {
    turn.served = maybe(0.6, () => ({ provider: "claude", model: pick(["claude-sonnet-4-5", "some/model-free"]) }));
    turn.cached = maybe(0.3, () => 3);
  }
  if (taught) teach(world, x);
  return {
    ...world, x, mode: pick(["interactive", "background", "background", "worker", "supervisor-node"]),
    limit: pick([1, 2, 3, 6]),
    fail: maybe(0.2, () => pick(["getProfile", "touch", "setAutonomous", "isAutonomous", "primary", "fixedStrategy", "profile", "execute"])),
  };
}
