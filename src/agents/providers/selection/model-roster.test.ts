import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createLogger } from "../../../utils/logger.js";
import { DAY_MS, ModelRoster } from "./model-roster.js";

const dir = mkdtempSync(join(tmpdir(), "model-roster-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe("the roster", () => {
  it("keeps what it learned across a restart and through a model leaving the list", () => {
    const path = join(dir, "restart.db");
    const first = new ModelRoster(path);
    first.sync("alpha", ["one", "two"], 1);
    first.startAttempt("alpha", "one", 2);
    first.record("alpha", "one", { state: "passed", responseFormat: true }, 3);
    first.sync("alpha", ["two"], 4);
    expect(first.get("alpha", "one")?.goneAt).toBe(4);
    first.close();

    const second = new ModelRoster(path);
    second.sync("alpha", ["one", "two"], 5);
    expect(second.get("alpha", "one")).toMatchObject({ state: "passed", responseFormat: true, goneAt: undefined });
    expect(second.attemptsSince(1)).toBe(1);
    second.close();
  });

  it("backs off 1, 2, 4 and then 30 days while a model is not measured, and 30 after a rejection", () => {
    const roster = new ModelRoster(":memory:");
    roster.sync("alpha", ["one"], 0);
    const waits = [1, 2, 3, 4, 5].map((n) => {
      roster.record("alpha", "one", { state: "unmeasured", reason: "429" }, n);
      return (roster.get("alpha", "one")!.nextAttemptAt! - n) / DAY_MS;
    });
    expect(waits).toEqual([1, 2, 4, 30, 30]);

    roster.record("alpha", "one", { state: "rejected", failedCheck: "tool", reason: "no call" }, 9);
    expect(roster.get("alpha", "one")).toMatchObject({ failures: 0, nextAttemptAt: 9 + 30 * DAY_MS });
    roster.close();
  });

  it("knows an OpenCode model by its bare id and by its namespaced spelling", () => {
    const roster = new ModelRoster(":memory:");
    roster.sync("opencode2", ["one"], 0);
    roster.record("opencode2", "one", { state: "passed", responseFormat: true }, 1);
    expect(roster.responseFormat("opencode2", "opencode/one")).toBe(true);
    expect(roster.responseFormat("opencode", "one")).toBeUndefined();
    roster.close();
  });
});
