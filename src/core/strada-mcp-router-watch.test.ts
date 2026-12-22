/**
 * With Strada.MCP's Unity editor router, a connection is made only when someone
 * asks for one. Started before the Editor, the bridge tools stayed hidden until
 * a restart, and the reconnect button did nothing.
 */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { StradaMcpRuntime } from "./strada-mcp-tool-loader.js";
import { createLogger } from "../utils/logger.js";
import type { Config } from "../config/config.js";

beforeAll(() => {
  createLogger("error", "test.log");
});
beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

/** The router as Strada.MCP builds it, over an Editor that can be opened and closed. */
function fakeRouter(editor: { open: boolean }) {
  let connected = false;
  const retarget = vi.fn(async () => {
    connected = editor.open;
    return { status: connected ? "connected" : "error" };
  });
  return {
    retarget,
    /** The router's own method, however the watch has wrapped it since. */
    attempts: retarget,
    /** What `unity_editor_route` calls on the router for its disconnect action. */
    disconnect: vi.fn(() => {
      connected = false;
      return { status: "disconnected" };
    }),
    initialize: vi.fn(async () => void (await retarget())),
    getStatus: () => {
      connected = connected && editor.open;
      return { connected, connectionState: connected ? "connected" : "disconnected" };
    },
    getBridgeClient: () => null,
    destroy: vi.fn(),
  };
}

async function startRuntime(
  editor: { open: boolean },
  autoConnect = true,
  router: ReturnType<typeof fakeRouter> = fakeRouter(editor),
  projectPath = "/tmp/harbor",
) {
  const runtime = new StradaMcpRuntime(
    { strada: { unityBridgeAutoConnect: autoConnect }, unityProjectPath: projectPath } as unknown as Config,
    { installed: true, path: "/tmp/harbor/mcp", version: "9.0.0" } as never,
    {
      tools: [],
      resources: [],
      prompts: [],
      bridgeAwareTools: [],
      bridgeAwareResources: [],
      editorRouterAwareTools: [],
      toolContext: {} as never,
    },
    router as never,
    null,
  );
  const metadata = new Map<string, { requiresBridge: boolean; available?: boolean }>([
    ["unity_create_scene", { requiresBridge: true }],
  ]);
  runtime.bindToolMetadataMap(metadata as never);
  runtime.registerTool("unity_create_scene", { requiresBridge: true } as never);
  await runtime.start();
  return { runtime, router, offered: () => metadata.get("unity_create_scene")!.available };
}

describe("the Unity editor router's connection", () => {
  it("is made when the Editor opens after the start, and noticed when it closes", async () => {
    const editor = { open: false };
    const { runtime, offered } = await startRuntime(editor);
    expect(offered()).toBe(false);

    editor.open = true;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(offered()).toBe(true);

    editor.open = false;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(offered()).toBe(false);
    runtime.shutdown();
  });

  it("is made at once when a reconnect is asked for", async () => {
    const editor = { open: false };
    const { runtime, offered } = await startRuntime(editor);

    editor.open = true;
    await expect(runtime.tryLazyReconnect()).resolves.toBe(true);
    expect(offered()).toBe(true);
    runtime.shutdown();
  });

  it("stays down after a requested disconnect until a connection is asked for", async () => {
    const editor = { open: true };
    const { runtime, router, offered } = await startRuntime(editor);

    router.disconnect();
    await vi.advanceTimersByTimeAsync(180_000);
    // The same for a reconnect nobody asked for by hand (capability self-healing).
    await expect(runtime.tryLazyReconnect()).resolves.toBe(false);
    expect(offered()).toBe(false);

    await expect(runtime.tryLazyReconnect(true)).resolves.toBe(true);
    expect(offered()).toBe(true);
    runtime.shutdown();
  });

  it("is kept again once the router is asked to connect, as unity_editor_route does", async () => {
    const editor = { open: true };
    const { runtime, router, offered } = await startRuntime(editor);

    router.disconnect();
    await router.retarget();
    editor.open = false;
    await vi.advanceTimersByTimeAsync(60_000);
    editor.open = true;
    await vi.advanceTimersByTimeAsync(60_000);

    expect(offered()).toBe(true);
    runtime.shutdown();
  });

  it("stays down when the disconnect arrives while an attempt is under way", async () => {
    const editor = { open: false };
    const { runtime, router, offered } = await startRuntime(editor);
    let answer!: () => void;
    const connect = router.attempts.getMockImplementation()!;
    router.attempts.mockImplementationOnce(async () => {
      await new Promise<void>((done) => (answer = done));
      return connect();
    });

    editor.open = true;
    await vi.advanceTimersByTimeAsync(60_000);
    router.disconnect();
    answer();
    await vi.advanceTimersByTimeAsync(60_000);

    expect(offered()).toBe(false);
    runtime.shutdown();
  });

  it("is left alone after shutdown, and never made on its own with auto-connect off", async () => {
    const stopped = await startRuntime({ open: false });
    stopped.runtime.shutdown();
    const manual = await startRuntime({ open: false }, false);
    const before = [stopped.router.attempts.mock.calls.length, manual.router.attempts.mock.calls.length];

    await vi.advanceTimersByTimeAsync(180_000);

    expect([stopped.router.attempts.mock.calls.length, manual.router.attempts.mock.calls.length]).toEqual(before);
    manual.runtime.shutdown();
  });
});

/** The router over Editors that each say which project they have open. */
function routerOver(editors: Array<{ instanceId: string; projectPath: string }>) {
  const router = fakeRouter({
    get open() {
      return editors.length > 0;
    },
  });
  return { ...router, listEditors: () => [...editors] };
}

describe("the Editor the watch connects to on its own", () => {
  const harbor = { instanceId: "harbor-1", projectPath: "/tmp/harbor" };
  const other = { instanceId: "other-1", projectPath: "/tmp/other-game" };

  it("is never one that has another project open", async () => {
    const editors: Array<typeof harbor> = [];
    const router = routerOver(editors);
    const { runtime, offered } = await startRuntime({ open: false }, true, router);
    const atStart = router.attempts.mock.calls.length;

    editors.push(other);
    await vi.advanceTimersByTimeAsync(180_000);
    expect(router.attempts.mock.calls.length).toBe(atStart);
    expect(offered()).toBe(false);

    editors.push(harbor);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(router.attempts).toHaveBeenLastCalledWith({ projectPath: "/tmp/harbor", instanceId: "harbor-1" });
    expect(offered()).toBe(true);
    runtime.shutdown();
  });

  it("is still the router's own choice when a person asks to reconnect", async () => {
    const router = routerOver([other]);
    router.initialize.mockImplementationOnce(async () => {});
    const { runtime } = await startRuntime({ open: false }, true, router);

    await expect(runtime.tryLazyReconnect(true)).resolves.toBe(true);
    expect(router.attempts).toHaveBeenLastCalledWith({ projectPath: "/tmp/harbor" });
    runtime.shutdown();
  });

  it("is the one with this project under another spelling of its path", async () => {
    const root = mkdtempSync(join(tmpdir(), "watch-project-"));
    try {
      mkdirSync(join(root, "harbor"));
      symlinkSync(join(root, "harbor"), join(root, "link"), "junction");
      const router = routerOver([{ instanceId: "harbor-1", projectPath: join(root, "harbor") }]);
      router.initialize.mockImplementationOnce(async () => {});
      const { runtime, offered } = await startRuntime({ open: false }, true, router, join(root, "link"));

      await vi.advanceTimersByTimeAsync(60_000);

      expect(offered()).toBe(true);
      runtime.shutdown();
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
