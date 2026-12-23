import { describe, expect, it } from "vitest";
import { OwnerLimits } from "./owner-limits.js";

const limits = (exclude: string) =>
  new OwnerLimits({
    settings: { mode: "auto", pins: [], exclude: [exclude], probesPerDay: 3 },
    seats: { list: () => [] },
    configuredSpecs: [],
    price: () => undefined,
  });

describe("MODEL_EXCLUDE names a model however it is written", () => {
  it.each([
    ["lantern-next", "opencode", "lantern-next"],
    ["opencode/lantern-next", "opencode", "lantern-next"],
    ["opencode:opencode/lantern-next", "opencode", "lantern-next"],
    ["lantern-next", "opencode", "opencode/lantern-next"],
    ["opencode:lantern-next", "opencode", "opencode/lantern-next"],
    ["opencode/lantern-*", "opencode2", "lantern-next"],
    ["anthropic:lantern-next", "claude", "lantern-next"],
  ])("%s excludes %s's %s", (pattern, seat, model) => {
    expect(limits(pattern).excluded(seat, model)).toBe(true);
  });

  it.each([
    ["opencode:lantern-next", "opencode2", "lantern-next"],
    ["opencode/lantern-next", "kimi", "lantern-next"],
    ["lantern", "opencode", "lantern-next"],
  ])("%s leaves %s's %s", (pattern, seat, model) => {
    expect(limits(pattern).excluded(seat, model)).toBe(false);
  });
});

describe("a free tier may keep what it is sent, so the owner opts in by configuring one", () => {
  const FREE = { input: 0, output: 0 };
  const owner = (configuredModel: string, configuredSpecs: string[] = [], pins: Array<{ seat: string; model: string }> = []) =>
    new OwnerLimits({
      settings: { mode: "auto", pins, exclude: [], probesPerDay: 3 },
      seats: { list: () => [{ seat: "opencode", configuredModel }] as never },
      configuredSpecs,
      price: () => FREE,
    });

  it("refuses a found free model when every configured model is paid", () => {
    const limits = owner("harbor-paid");
    expect(limits.refusal("opencode", { id: "lantern-free" }, FREE, 5)).toBe("free tier, and no free model is configured");
    expect(limits.refusal("opencode", { id: "lantern-next" }, FREE, 5)).toBeUndefined();
  });

  it("allows it once the owner runs a free model himself, as a seat's model or a stated one", () => {
    expect(owner("harbor-free").refusal("opencode", { id: "lantern-free" }, FREE, 5)).toBeUndefined();
    expect(owner("harbor-paid", ["opencode:harbor-free"]).refusal("opencode", { id: "lantern-free" }, FREE, 5)).toBeUndefined();
  });

  it("allows a free model the owner pinned by name", () => {
    const pinned = owner("harbor-paid", [], [{ seat: "opencode", model: "lantern-free" }]);
    expect(pinned.refusal("opencode", { id: "lantern-free" }, FREE, 5)).toBeUndefined();
  });
});
