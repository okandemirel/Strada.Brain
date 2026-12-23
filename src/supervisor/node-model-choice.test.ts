import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ROUTING_PRESETS } from "../agent-core/routing/routing-presets.js";
import { ModelChooser } from "../agents/providers/selection/model-chooser.js";
import { ModelRoster } from "../agents/providers/selection/model-roster.js";
import { installModelSelector, ModelSelector } from "../agents/providers/selection/model-selector.js";
import { OwnerLimits } from "../agents/providers/selection/owner-limits.js";
import { CapabilityMatcher } from "./capability-matcher.js";
import { supervisorNodeChoice } from "./node-model-choice.js";
import type { TaggedGoalNode } from "./supervisor-types.js";

vi.mock("../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop };
});

const SEAT = "opencode";
let roster: ModelRoster;
let uninstall: () => void;

beforeEach(() => {
  roster = new ModelRoster(":memory:");
  const seats = { list: () => [{ seat: SEAT, configuredModel: "own-model" }] };
  const listed = [{ id: "own-model" }, { id: "new-model" }];
  roster.sync(SEAT, listed.map((entry) => entry.id), 1);
  roster.record(SEAT, "new-model", { state: "passed" }, 1);
  const price = () => ({ input: 1, output: 1 });
  uninstall = installModelSelector(new ModelSelector(new ModelChooser({
    limits: new OwnerLimits({ settings: { mode: "auto", pins: [], exclude: [], probesPerDay: 3 }, seats, configuredSpecs: [], price }),
    seats,
    served: () => listed,
    roster,
    records: () => [],
    price,
    facts: () => undefined,
    available: () => true,
    weights: () => ROUTING_PRESETS.balanced,
    now: () => 2,
  }), () => {}, () => 2));
});

afterEach(() => {
  uninstall();
  roster.close();
});

/** The models five nodes of this task are given, profiled as the supervisor profiles them. */
function assigned(task: string): Array<string | undefined> {
  const choose = supervisorNodeChoice({ buildPickedProvider: () => ({}) as never });
  const capabilityProfile = new CapabilityMatcher().matchHeuristic({ task } as never);
  return Array.from({ length: 5 }, (_, i) => choose(
    { id: `n${i}`, task, dependsOn: [], assignedProvider: SEAT, assignedModel: "own-model", capabilityProfile } as unknown as TaggedGoalNode,
    { chatId: "owner", taskRunId: `${task}-${i}` },
  ).assignedModel);
}

const TRIED = ["own-model", "own-model", "own-model", "own-model", "new-model"];

describe("which supervisor nodes try a new model", () => {
  it.each([
    "Implement a method that adds up the lamp hours.",
    "Create the lamp counter service.",
    "Refactor the lamp counter.",
    "Debug the lamp counter crash.",
  ])("ordinary work does, though its profile prefers quality: %s", (task) => {
    expect(assigned(task)).toEqual(TRIED);
  });

  it.each([
    "Implement the security check of the lamp counter.",
    "Fix the production crash of the lamp counter.",
  ])("work whose task names a risk does not: %s", (task) => {
    expect(assigned(task)).not.toContain("new-model");
  });
});
