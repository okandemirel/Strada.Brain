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
