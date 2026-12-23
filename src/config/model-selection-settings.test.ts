import { describe, expect, it } from "vitest";
import { loadConfig } from "./config.js";

const load = (env: Record<string, string>) =>
  loadConfig({ UNITY_PROJECT_PATH: process.cwd(), ANTHROPIC_API_KEY: "sk-test-key-123", ...env }).modelSelection;

describe("the model selection settings", () => {
  it("default to auto, no pins, no exclusions, a derived ceiling and 3 probes a day", () => {
    expect(load({})).toEqual({ mode: "auto", pins: [], exclude: [], priceCeiling: undefined, probesPerDay: 3 });
  });

  it("read the owner's limits, a model id keeping its own colons", () => {
    expect(load({
      MODEL_SELECTION: "OFF",
      MODEL_PINS: "opencode:qwen3:free, claude:claude-x",
      MODEL_EXCLUDE: "*-preview,opencode:glm-1",
      MODEL_PRICE_CEILING: "2.5",
      MODEL_PROBES_PER_DAY: "0",
    })).toEqual({
      mode: "off",
      pins: [{ seat: "opencode", model: "qwen3:free" }, { seat: "claude", model: "claude-x" }],
      exclude: ["*-preview", "opencode:glm-1"],
      priceCeiling: 2.5,
      probesPerDay: 0,
    });
  });

  it.each([
    ["MODEL_SELECTION", "of"],
    ["MODEL_PINS", "opencode"],
    ["MODEL_PINS", "opencode:"],
    ["MODEL_EXCLUDE", "one two"],
    ["MODEL_PRICE_CEILING", "cheap"],
    ["MODEL_PRICE_CEILING", "-1"],
    ["MODEL_PROBES_PER_DAY", "many"],
  ])("stop the boot on %s=%s rather than run without the limit", (name, value) => {
    expect(() => load({ [name]: value })).toThrow();
  });
});
