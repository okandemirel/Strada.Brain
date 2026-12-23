import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeKey } from "../../tests/helpers/fake-key.js";
import { ProviderManager } from "./provider-manager.js";
import { createProvider } from "./provider-registry.js";

vi.mock("../../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log };
});

// `/model reset` against the real preference store, across a restart.
describe("/model reset", () => {
  let dir: string;
  const managers: ProviderManager[] = [];

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "strada-model-reset-"));
  });
  afterEach(() => {
    for (const manager of managers.splice(0)) manager.shutdown();
    rmSync(dir, { recursive: true, force: true });
  });

  function boot(): ProviderManager {
    const credentials = { deepseek: { apiKey: fakeKey("sk-", "test-deepseek") }, kimi: { apiKey: fakeKey("sk-", "test-kimi") } };
    const manager = new ProviderManager(
      createProvider({ name: "deepseek", apiKey: credentials.deepseek.apiKey }),
      credentials,
      undefined,
      dir,
      ["deepseek"],
    );
    managers.push(manager);
    return manager;
  }

  const defaultFor = (manager: ProviderManager) => manager.getActiveInfo("never-seen");

  it("undoes a pin for chats that never made a choice", () => {
    const manager = boot();
    manager.setPreference("chat-a", "kimi", undefined, "strada-hard-pin");
    expect(defaultFor(manager)).toMatchObject({ providerName: "kimi", selectionMode: "strada-hard-pin" });

    manager.clearPreference("chat-a");

    expect(defaultFor(manager)).toMatchObject({ providerName: "deepseek", isDefault: true });
  });

  it("stays undone after a restart, though another chat still has its own choice", () => {
    const first = boot();
    first.setPreference("chat-b", "kimi");
    first.setPreference("chat-a", "kimi", undefined, "strada-hard-pin");
    first.clearPreference("chat-a");

    const restarted = boot();

    expect(defaultFor(restarted)).toMatchObject({ providerName: "deepseek", isDefault: true });
    expect(restarted.getActiveInfo("chat-b")).toMatchObject({ providerName: "kimi" });
  });
});
