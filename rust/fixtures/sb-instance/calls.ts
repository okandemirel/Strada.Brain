// The calls that need no world, with their collaborators written down in the order they are used.
import { shouldEnableDaemonMode } from "../../../src/core/daemon-mode.js";
import { shutdownExitCode } from "../../../src/core/shutdown-exit-code.js";
import {
  createDaemonDashboardClient, createDaemonOperatorClient, dashboardBaseUrl, resolveDaemonDashboardClient,
} from "../../../src/core/daemon-dashboard-client.js";
import {
  describeUnsignalledLockHolder, getMatchingLocalRuntimeProcesses, inferChannelFromRuntimeCommand,
  restartNeedsWebPorts, stopRuntimeProcesses,
} from "../../../src/core/runtime-lifecycle.js";

export type FetchScript =
  | { ok: boolean; status: number; text: string }
  | { ok: boolean; status: number; textThrows: Thrown }
  | { throws: Thrown };
type Thrown = { name?: string; message?: string; cause?: string; value?: string };

function thrown(t: Thrown): unknown {
  if (t.value !== undefined) return t.value;
  const error = new Error(t.message ?? "", t.cause === undefined ? undefined : { cause: { code: t.cause } });
  error.name = t.name ?? "Error";
  return error;
}

function fetchFrom(script: FetchScript, calls: unknown[]) {
  return async (url: string, init: { method?: string; headers: Record<string, string>; body?: string }) => {
    calls.push(["fetch", url, init.method, Object.entries(init.headers), init.body ?? null]);
    if ("throws" in script) throw thrown(script.throws);
    return {
      ok: script.ok,
      status: script.status,
      text: async () => {
        calls.push(["text"]);
        if ("textThrows" in script) throw thrown(script.textThrows);
        return script.text;
      },
    };
  };
}

export interface Exchange {
  kind: "reader" | "operator" | "operatorGet" | "resolved";
  baseUrl: string;
  path: string;
  token?: string;
  operatorToken?: string;
  timeoutMs?: number;
  postTimeoutMs?: number;
  body?: Record<string, unknown>;
  config?: { bindHost: string; enabled: boolean; port: number; authToken?: string };
  script: FetchScript;
}

export async function exchange(x: Exchange): Promise<unknown> {
  const calls: unknown[] = [];
  const fetchImpl = fetchFrom(x.script, calls) as never;
  const options = { baseUrl: x.baseUrl, token: x.token, timeoutMs: x.timeoutMs, fetchImpl };
  let result: unknown;
  let base: string;
  if (x.kind === "resolved") {
    const c = x.config!;
    const resolution = resolveDaemonDashboardClient(
      { bindHost: c.bindHost, dashboard: { enabled: c.enabled, port: c.port }, websocketDashboard: { enabled: false, port: 1, authToken: c.authToken } },
      { timeoutMs: x.timeoutMs, fetchImpl },
    );
    if (resolution.kind !== "ok") return { unavailable: resolution.message };
    base = resolution.client.baseUrl;
    result = await resolution.client.getJson(x.path);
  } else if (x.kind === "reader") {
    const client = createDaemonDashboardClient(options);
    base = client.baseUrl;
    result = await client.getJson(x.path);
  } else {
    const client = createDaemonOperatorClient({ ...options, operatorToken: x.operatorToken ?? "", credentialPath: "/c/k.operator.json" });
    base = client.baseUrl;
    result = x.kind === "operator"
      ? await client.postJson(x.path, x.body ?? {}, x.postTimeoutMs === undefined ? undefined : { timeoutMs: x.postTimeoutMs })
      : await client.getJson(x.path);
  }
  return { base, calls, result: JSON.parse(JSON.stringify(result)) };
}

export interface Stop {
  runtimes: number[];
  force?: boolean;
  timeoutMs?: number;
  pollMs?: number;
  /** Per pid, what `process.kill` does on each call: null returns, a string is the thrown code. */
  signals: Record<string, Array<string | null>>;
}

export async function stop(s: Stop): Promise<unknown> {
  const calls: unknown[] = [];
  const answers = new Map(Object.entries(s.signals).map(([pid, list]) => [Number(pid), [...list]]));
  const realNow = Date.now;
  let now = 1_000_000;
  Date.now = () => now;
  try {
    const result = await stopRuntimeProcesses(
      s.runtimes.map((pid) => ({ pid, cwd: null, command: `start ${pid}` })),
      {
        force: s.force,
        timeoutMs: s.timeoutMs,
        pollMs: s.pollMs,
        signalProcess: (pid, signal) => {
          calls.push(["kill", pid, signal]);
          const list = answers.get(pid) ?? [];
          // The last answer stands for every later call.
          const code = list.length > 1 ? list.shift() : list[0];
          if (code != null) throw Object.assign(new Error(code), code === "none" ? {} : { code });
          return true;
        },
        delayMs: async (ms) => {
          calls.push(["delay", ms]);
          now += ms;
        },
      },
    );
    const pids = (list: Array<{ pid: number }>) => list.map((r) => r.pid);
    return { calls, stopped: pids(result.stopped), failed: pids(result.failed), alreadyStopped: pids(result.alreadyStopped) };
  } finally {
    Date.now = realNow;
  }
}

type Holder = Parameters<typeof describeUnsignalledLockHolder>[0];
export const pure = {
  daemonMode: (i: { flag: boolean; env: Record<string, string> }) => shouldEnableDaemonMode("cli", i.flag, i.env),
  exitCode: (i: { signal: string; ok: boolean }) => shutdownExitCode(i.signal, i.ok),
  baseUrl: (i: { host: string; port: number }) => dashboardBaseUrl(i.host, i.port),
  infer: (i: { command: string; fallback: string }) => inferChannelFromRuntimeCommand(i.command, i.fallback),
  webPorts: (i: { spec: string }) => restartNeedsWebPorts(i.spec),
  describe: (i: { holder: Holder; currentPid: number }) => describeUnsignalledLockHolder(i.holder, i.currentPid),
  matching: (i: {
    installRoot: string; runtimes: Array<{ pid: number; cwd: string | null; command: string }>; currentPid: number; holder: Holder;
  }) => getMatchingLocalRuntimeProcesses({ installRoot: i.installRoot, runtimes: i.runtimes, matchingRuntime: null }, i.currentPid, i.holder),
};
