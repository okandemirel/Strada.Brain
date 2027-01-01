/**
 * What a session says when it comes up without its Unity tools.
 *
 * Measured in a live campaign: a Unity project whose vendored Strada.MCP had
 * never had `npm install` run in it threw "Cannot find package 'zod'" during
 * registry initialization. The run continued with none of its Unity tools — no
 * scene build, no play-mode verification, no Asset Store lookup — and the only
 * record was a single logger.warn among the info lines; runs died that way
 * before anyone read it.
 *
 * A capability the user is entitled to expect cannot go missing quietly. The
 * notice is the mechanism that already carries "daemon disabled" and "provider
 * failed preflight" to the boot report and the first message; this puts the
 * Unity toolchain on it too.
 */

import { beforeAll, describe, expect, it, vi } from "vitest";
import { ToolRegistry } from "./tool-registry.js";
import { createLogger } from "../utils/logger.js";

beforeAll(() => {
  try {
    createLogger("error", "/tmp/strada-tool-registry-degraded.log");
  } catch {
    // Already initialized by another suite in this worker; that is fine.
  }
});

/**
 * A config that points the MCP loader at a path that cannot load, which is what
 * a vendored submodule with no node_modules amounts to.
 */
const configWithBrokenMcp = () =>
  ({
    unity: { projectPath: "/nonexistent/project/that/cannot/resolve" },
    stradaMcp: { path: "/nonexistent/project/that/cannot/resolve/Packages/Submodules/Strada.MCP" },
  }) as never;

describe("a registry that cannot load the Unity toolchain", () => {
  it("does not throw — a broken submodule must not take the session down", async () => {
    const registry = new ToolRegistry();

    await expect(
      registry.initialize(configWithBrokenMcp(), { onDegraded: vi.fn() }),
    ).resolves.not.toThrow();
    await registry.waitForRegistrations();
  });

  it("still registers the built-in tools it does have", async () => {
    const registry = new ToolRegistry();
    await registry.initialize(configWithBrokenMcp(), { onDegraded: vi.fn() });
    await registry.waitForRegistrations();

    expect(registry.getAllTools().length).toBeGreaterThan(0);
  });

  it("survives a caller that never passed a notice sink", async () => {
    const registry = new ToolRegistry();

    await expect(registry.initialize(configWithBrokenMcp())).resolves.not.toThrow();
    await registry.waitForRegistrations();
  });
});

describe("the notice a broken toolchain produces", () => {
  /** Drives the catch branch directly: the loader is what throws in production. */
  const degradeWith = async (message: string): Promise<string[]> => {
    vi.resetModules();
    vi.doMock("./strada-mcp-tool-loader.js", () => ({
      loadInstalledStradaMcpRuntime: () => Promise.reject(new Error(message)),
      registerStradaMcpTools: () => ({ registered: 0, skipped: 0, shadowed: [] }),
    }));
    // resetModules gives the fresh graph its own logger singleton, which starts
    // out uninitialized.
    const freshLogger = await import("../utils/logger.js");
    try {
      freshLogger.createLogger("error", "/tmp/strada-tool-registry-degraded.log");
    } catch {
      // Already initialized in this graph.
    }
    const { ToolRegistry: Fresh } = await import("./tool-registry.js");
    const notices: string[] = [];
    const registry = new Fresh();
    await registry.initialize(configWithBrokenMcp(), {
      onDegraded: (n: string) => notices.push(n),
    });
    await registry.waitForRegistrations();
    // NOT unmocked here. `doUnmock` takes effect on the NEXT import of the
    // module, so unmocking between calls raced with the reset above and the
    // third call in this file got the real loader — no notice, and a red CI
    // run on work that was fine (observed 2026-09-12, run 34702497556). Each
    // call re-mocks after its own resetModules, which is enough.
    return notices;
  };

  it("names the capabilities that are gone, not just the error", async () => {
    const [notice] = await degradeWith("Cannot find package 'zod'");

    expect(notice).toBeDefined();
    expect(notice).toContain("Unity toolchain unavailable");
    expect(notice).toContain("play-mode verification");
    expect(notice).toContain("Asset Store");
  });

  it("carries the underlying cause through, so it can be acted on", async () => {
    const [notice] = await degradeWith("Cannot find package 'zod'");

    expect(notice).toContain("Cannot find package 'zod'");
  });

  it("says what to actually do about it", async () => {
    const [notice] = await degradeWith("Cannot find package 'zod'");

    expect(notice).toContain("npm install");
    expect(notice).toContain("Packages/Submodules/Strada.MCP");
  });

  it("offers the opt-in, not npm install, when the location was refused", async () => {
    vi.resetModules();
    vi.doMock("./strada-mcp-tool-loader.js", () => {
      const refusal = new Error("Strada.MCP at /p/Packages/Submodules/Strada.MCP is inside the Unity project. Set STRADA_MCP_ALLOW_PROJECT_LOCAL=true to trust this copy.");
      refusal.name = "StradaMcpUntrustedError";
      return {
        loadInstalledStradaMcpRuntime: () => Promise.reject(refusal),
        registerStradaMcpTools: () => ({ registered: 0, skipped: 0, shadowed: [] }),
      };
    });
    const freshLogger = await import("../utils/logger.js");
    try {
      freshLogger.createLogger("error", "/tmp/strada-tool-registry-degraded.log");
    } catch {
      // Already initialized in this graph.
    }
    const { ToolRegistry: Fresh } = await import("./tool-registry.js");
    const notices: string[] = [];
    const registry = new Fresh();
    await registry.initialize(configWithBrokenMcp(), { onDegraded: (n: string) => notices.push(n) });
    await registry.waitForRegistrations();

    expect(notices[0]).toContain("was not loaded");
    expect(notices[0]).toContain("STRADA_MCP_ALLOW_PROJECT_LOCAL=true");
    expect(notices[0]).not.toContain("npm install");
    // WP-0.1: kept for the boot report, which otherwise read "not installed".
    expect(registry.getStradaMcpLoadFailure()).toEqual({
      refused: true,
      detail: expect.stringContaining("STRADA_MCP_ALLOW_PROJECT_LOCAL=true"),
    });
  });

  it("keeps a load that threw, as not refused, for the boot report", async () => {
    vi.resetModules();
    vi.doMock("./strada-mcp-tool-loader.js", () => ({
      loadInstalledStradaMcpRuntime: () => Promise.reject(new Error("Cannot find package 'zod'")),
      registerStradaMcpTools: () => ({ registered: 0, skipped: 0, shadowed: [] }),
    }));
    const freshLogger = await import("../utils/logger.js");
    try {
      freshLogger.createLogger("error", "/tmp/strada-tool-registry-degraded.log");
    } catch {
      // Already initialized in this graph.
    }
    const { ToolRegistry: Fresh } = await import("./tool-registry.js");
    const registry = new Fresh();
    await registry.initialize(configWithBrokenMcp(), {});
    await registry.waitForRegistrations();

    expect(registry.getStradaMcpLoadFailure()).toEqual({ refused: false, detail: "Cannot find package 'zod'" });
  });
});
