/**
 * With Strada.MCP's Unity editor router, a connection is made only when someone
 * asks for one. Started before the Editor, the bridge tools stayed hidden until
 * a restart, and the reconnect button did nothing.
 */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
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
    initialize: vi.fn(async () => void (await retarget())),
    getStatus: () => {
      connected = connected && editor.open;
      return { connected, connectionState: connected ? "connected" : "disconnected" };
    },
    getBridgeClient: () => null,
    destroy: vi.fn(),
  };
}

async function startRuntime(editor: { open: boolean }, autoConnect = true) {
  const router = fakeRouter(editor);
  const runtime = new StradaMcpRuntime(
    { strada: { unityBridgeAutoConnect: autoConnect }, unityProjectPath: "/tmp/harbor" } as unknown as Config,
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

  it("is left alone after shutdown, and never made on its own with auto-connect off", async () => {
    const stopped = await startRuntime({ open: false });
    stopped.runtime.shutdown();
    const manual = await startRuntime({ open: false }, false);
    const before = [stopped.router.retarget.mock.calls.length, manual.router.retarget.mock.calls.length];

    await vi.advanceTimersByTimeAsync(180_000);

    expect([stopped.router.retarget.mock.calls.length, manual.router.retarget.mock.calls.length]).toEqual(before);
    manual.runtime.shutdown();
  });
});
