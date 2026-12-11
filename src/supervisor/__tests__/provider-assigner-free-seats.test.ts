/**
 * Free seats first in the supervisor's node assignment (task #101).
 *
 * A chain of two free seats and one paid seat sent nodes to the paid seat while
 * both free seats were healthy: the diversity cap (0.6) pushed 40% of a plan
 * off the best-ranked seat, and here the paid seat ranks first. The rule: while
 * a free seat is live, no node goes to a paid seat; the cap spreads nodes
 * across the free seats; the paid seat opens only when every free seat is
 * measured unavailable, and that switch writes one log line.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderAssigner, type ProviderDescriptor } from "../provider-assigner.js";
import type { CapabilityProfile, CapabilityTag, TaggedGoalNode } from "../supervisor-types.js";
import { ProviderHealthRegistry } from "../../agents/providers/provider-health.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../utils/logger.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../utils/logger.js")>()),
  getLoggerSafe: () => log,
}));

const PAID_SWITCH = "Free seats unavailable — routing to paid seats";
const FREE_BACK = "Free seat available again — paid seats held back";

function scores(value: number): Record<CapabilityTag, number> {
  return {
    reasoning: value, vision: 0, "code-gen": value, "tool-use": value, "long-context": value,
    speed: value, cost: value, quality: value, creative: value,
  };
}

// The paid seat ranks FIRST on every profile: without the rule it takes the
// cap's share of the plan. Invented model ids; "-free" is what cost-model reads.
const PAID: ProviderDescriptor = { name: "opencode2", model: "gamma-pro", scores: scores(0.95) };
const FREE_A: ProviderDescriptor = { name: "opencode", model: "alpha-coder-free", scores: scores(0.6) };
const FREE_B: ProviderDescriptor = { name: "opencode3", model: "beta-chat-free", scores: scores(0.5) };
const SEATS = [PAID, FREE_A, FREE_B];

const PROFILES: CapabilityProfile[] = [
  { primary: ["reasoning"], preference: "quality", confidence: 0.9, source: "heuristic" },
  { primary: ["code-gen"], preference: "speed", confidence: 0.9, source: "heuristic" },
  { primary: ["tool-use", "code-gen"], preference: "quality", confidence: 0.9, source: "heuristic" },
  { primary: ["long-context"], preference: "cost", confidence: 0.9, source: "heuristic" },
  { primary: ["creative"], preference: "quality", confidence: 0.9, source: "heuristic" },
];

function plan(count: number): TaggedGoalNode[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `n${i}` as never, parentId: null, task: `Task ${i}`, dependsOn: [],
    depth: 0, status: "pending", createdAt: 0, updatedAt: 0,
    capabilityProfile: PROFILES[i % PROFILES.length]!,
  })) as TaggedGoalNode[];
}

function countBy(nodes: readonly TaggedGoalNode[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const node of nodes) {
    const key = node.assignedProvider ?? "unassigned";
    counts[key] = (counts[key] ?? 0) + 1;
  }
  return counts;
}

function warnings(message: string): number {
  return log.warn.mock.calls.filter(([text]) => text === message).length;
}
function infos(message: string): number {
  return log.info.mock.calls.filter(([text]) => text === message).length;
}

afterEach(() => {
  vi.clearAllMocks();
});

describe("ProviderAssigner — free seats first", () => {
  it("gives no node of a 10-node plan to the paid seat while both free seats are healthy", () => {
    const assigner = new ProviderAssigner(SEATS, () => true);
    const counts = countBy(assigner.assignNodes(plan(10)));
    expect(counts["opencode2"] ?? 0).toBe(0);
    expect(warnings(PAID_SWITCH)).toBe(0);
  });

  it("keeps the diversity cap working between the free seats (default cap 0.6: 6 and 4)", () => {
    const assigner = new ProviderAssigner(SEATS, () => true);
    const counts = countBy(assigner.assignNodes(plan(10)));
    expect(counts).toEqual({ opencode: 6, opencode3: 4 });
  });

  it("puts every node on the one live free seat when the other free seat is benched", () => {
    const assigner = new ProviderAssigner(SEATS, (name) => name !== "opencode3");
    const counts = countBy(assigner.assignNodes(plan(10)));
    expect(counts).toEqual({ opencode: 10 });
    expect(warnings(PAID_SWITCH)).toBe(0);
  });

  it("opens the paid seat only when both free seats are benched, and logs the switch once", () => {
    const assigner = new ProviderAssigner(SEATS, (name) => name === "opencode2");
    for (let round = 0; round < 3; round++) {
      expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ opencode2: 10 });
    }
    expect(warnings(PAID_SWITCH)).toBe(1);
    const [, meta] = log.warn.mock.calls.find(([text]) => text === PAID_SWITCH)!;
    expect(meta).toMatchObject({
      component: "supervisor",
      freeSeats: ["opencode:alpha-coder-free", "opencode3:beta-chat-free"],
      paidSeats: ["opencode2:gamma-pro"],
    });
  });

  it("counts a descriptor marked unhealthy as a measured bench", () => {
    const assigner = new ProviderAssigner(
      [PAID, { ...FREE_A, healthy: false }, { ...FREE_B, healthy: false }],
      () => true,
    );
    expect(countBy(assigner.assignNodes(plan(4)))).toEqual({ opencode2: 4 });
  });

  it("keeps the paid seat closed when the health registry knows nothing, and opens it on a recorded 429/quota", () => {
    const registry = new ProviderHealthRegistry();
    const assigner = new ProviderAssigner(SEATS, (name) => registry.isAvailable(name));

    // Unknown health is not a bench.
    expect(countBy(assigner.assignNodes(plan(10)))["opencode2"] ?? 0).toBe(0);

    registry.recordFreeTierExhausted("opencode", "429 free tier exhausted");
    registry.recordQuotaExhausted("opencode3", "quota exceeded");
    expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ opencode2: 10 });
    expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ opencode2: 10 });
    expect(warnings(PAID_SWITCH)).toBe(1);

    // A free seat comes back: one line, and the paid seat is held back again.
    registry.clearProviderState("opencode");
    expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ opencode: 10 });
    expect(infos(FREE_BACK)).toBe(1);

    // Benched again: a second switch, a second line.
    registry.recordQuotaExhausted("opencode", "quota exceeded");
    expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ opencode2: 10 });
    expect(warnings(PAID_SWITCH)).toBe(2);
  });

  it("leaves a plan with no free seat as it was: the cap still spreads paid seats, nothing is logged", () => {
    const paidOnly: ProviderDescriptor[] = [
      { name: "claude", model: "claude-sonnet", scores: scores(0.9) },
      { name: "deepseek", model: "deepseek-chat", scores: scores(0.7) },
    ];
    const assigner = new ProviderAssigner(paidOnly, () => true);
    expect(countBy(assigner.assignNodes(plan(10)))).toEqual({ claude: 6, deepseek: 4 });
    expect(log.warn).not.toHaveBeenCalled();
    expect(log.info).not.toHaveBeenCalled();
  });

  it("leaves a node only a paid seat could serve unassigned rather than opening the paid seat", () => {
    // Capability is not a bench: the executor runs an unassigned node on the
    // default chain, whose head is the free seat.
    const visionPaid: ProviderDescriptor = { ...PAID, scores: { ...PAID.scores, vision: 0.9 } };
    const assigner = new ProviderAssigner([visionPaid, FREE_A, FREE_B], () => true);
    const node = {
      ...plan(1)[0]!,
      capabilityProfile: { primary: ["vision"], preference: "quality", confidence: 0.9, source: "heuristic" },
    } as TaggedGoalNode;
    expect(assigner.assignNode(node).assignedProvider).toBeUndefined();
  });

  it("reads each seat's own model from the descriptors bootstrap builds", async () => {
    const { buildProviderDescriptors } = await import("../../core/bootstrap-stages/stage-supervisor.js");
    const providerManager = {
      listRoutable: () => [
        { name: "opencode2", defaultModel: "gamma-pro" },
        { name: "opencode", defaultModel: "alpha-coder-free" },
        { name: "opencode3", defaultModel: "beta-chat-free" },
      ],
      getProviderCapabilities: () => ({ toolCalling: true, vision: false, thinkingSupported: false, contextWindow: 128_000 }),
    };
    const assigner = new ProviderAssigner(buildProviderDescriptors(providerManager as never), () => true);
    const counts = countBy(assigner.assignNodes(plan(10)));
    expect(counts["opencode2"] ?? 0).toBe(0);
    expect((counts["opencode"] ?? 0) + (counts["opencode3"] ?? 0)).toBe(10);
  });
});
