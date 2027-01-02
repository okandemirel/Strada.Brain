import { createServer } from "node:net";
import { formatChannelSpec, isValidChannelSpec, namesRemovedChannel, parseChannelSpec } from "../channels/channel-spec.js";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import type { LocalRuntimeInspection, RuntimeProcessInfo } from "./auto-updater.js";
import { STALE_AFTER_MS, type RuntimeLockHolder, type UnidentifiedHolderReason } from "./runtime-lock.js";
import { SHUTDOWN_TIMEOUT_MS } from "./shutdown-exit-code.js";

export interface StopRuntimeProcessesOptions {
  force?: boolean;
  timeoutMs?: number;
  pollMs?: number;
  signalProcess?: (pid: number, signal?: NodeJS.Signals | number) => boolean;
  delayMs?: (ms: number) => Promise<unknown>;
}

export interface StopRuntimeProcessesResult {
  stopped: RuntimeProcessInfo[];
  failed: RuntimeProcessInfo[];
  alreadyStopped: RuntimeProcessInfo[];
}

/**
 * SIGKILL only after the runtime's own shutdown budget has run out, plus time
 * to exit. The old 8 s killed a restart mid-shutdown — before the background
 * executor's 10 s settle, lease commits and store flushes (COR-5).
 */
export const DEFAULT_STOP_TIMEOUT_MS = SHUTDOWN_TIMEOUT_MS + 5_000;
const DEFAULT_POLL_MS = 200;

/**
 * This install's runtime processes. The scan matches on cwd === install root,
 * which only a source checkout satisfies: every other install chdirs to its
 * config root, so its runtime is found through the runtime lock instead.
 */
export function getMatchingLocalRuntimeProcesses(
  inspection: LocalRuntimeInspection,
  currentPid: number = process.pid,
  lockHolder: RuntimeLockHolder | null = null,
): RuntimeProcessInfo[] {
  const installRoot = path.resolve(inspection.installRoot);
  // Only a holder whose pid means something here, and still names the process
  // that wrote the lock, can be signalled from here: a pid reused after a crash
  // belongs to an unrelated process.
  const holder = lockHolder?.local && lockHolder.identified && lockHolder.holder.pid !== currentPid ? lockHolder.holder : null;
  const matching = inspection.runtimes.filter((runtime) => (
    runtime.pid !== currentPid
    && ((runtime.cwd !== null && path.resolve(runtime.cwd) === installRoot) || runtime.pid === holder?.pid)
  ));
  if (holder && !matching.some((runtime) => runtime.pid === holder.pid)) {
    matching.push({
      pid: holder.pid,
      cwd: null,
      command: holder.channel ? `start --channel ${holder.channel}` : "start",
    });
  }
  return matching;
}

const UNIDENTIFIED_BECAUSE: Record<UnidentifiedHolderReason, string> = {
  "no-start-recorded": "the lock records no start time to confirm that process by",
  "start-unreadable": "that process's start time could not be read here",
  "started-at-another-time": "the process there started at another time than the lock's writer (after a crash its pid can pass to another process)",
};

/**
 * What to tell an operator when the runtime lock names a live process that
 * kill and restart will not signal, or null when there is none. Without it a
 * start is refused with advice to run commands that then do nothing, and
 * nothing names the file that keeps refusing it.
 */
export function describeUnsignalledLockHolder(
  lockHolder: RuntimeLockHolder | null,
  currentPid: number = process.pid,
): string[] | null {
  if (!lockHolder) return null;
  const { holder, lockFile } = lockHolder;
  if (!lockHolder.local) {
    return [
      `The runtime lock (${lockFile}) is held by PID ${holder.pid} on ${holder.host ?? "another host"}, in another container or host; it cannot be stopped from here.`,
      `Stop it where it runs. If it crashed, its lock is taken over once it has gone ${Math.round(STALE_AFTER_MS / 1000)}s without a refresh.`,
    ];
  }
  if (lockHolder.identified || holder.pid === currentPid) return null;
  return [
    `The runtime lock (${lockFile}) names PID ${holder.pid}, but ${UNIDENTIFIED_BECAUSE[lockHolder.unidentifiedBecause ?? "no-start-recorded"]}, so kill and restart leave it alone.`,
    `If PID ${holder.pid} is not a Strada runtime, delete ${lockFile} and start again.`,
  ];
}

export function inferChannelFromRuntimeCommand(
  command: string,
  defaultChannel: string,
): string {
  // "--channel web" or "--channel web,telegram" — a spec, not just one type.
  const channelMatch = command.match(/--channel\s+([a-z,+]+)/i);
  const explicitChannel = channelMatch?.[1]?.toLowerCase();
  if (explicitChannel && isValidChannelSpec(explicitChannel)) {
    return formatChannelSpec(parseChannelSpec(explicitChannel));
  }

  // A runtime started on a removed channel is reported as it is, so that a
  // restart refuses it instead of starting the default without it.
  const removed = explicitChannel ?? /\s--(teams)(?:\s|$)/.exec(command)?.[1];
  if (removed && namesRemovedChannel(removed)) {
    return removed;
  }

  if (/\bcli\b/i.test(command)) {
    return "cli";
  }

  return defaultChannel;
}

/**
 * Whether a restart into `channelSpec` must first wait for the web ports: any
 * spec that includes web ("web,telegram" too), not only the bare "web" — the
 * new runtime's busy-port check would otherwise see the dying one's ports and
 * refuse to start (COR-25).
 */
export function restartNeedsWebPorts(channelSpec: string): boolean {
  return isValidChannelSpec(channelSpec) && parseChannelSpec(channelSpec).includes("web");
}

export async function isTcpPortBusy(port: number, host: string = "127.0.0.1"): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", (error: NodeJS.ErrnoException) => {
      server.close();
      if (error.code === "EADDRINUSE") {
        resolve(true);
        return;
      }
      reject(error);
    });
    server.once("listening", () => {
      server.close(() => resolve(false));
    });
    server.listen(port, host);
  });
}

/**
 * Wait until a TCP port becomes free, polling at `pollMs` intervals.
 * Returns true if the port is free (or probe errors occur), false if still
 * busy when the deadline expires. Probe errors are treated as "free" because
 * they indicate the port is not held in a normal EADDRINUSE state.
 */
export async function waitForPortFree(
  port: number,
  timeoutMs: number = 5_000,
  pollMs: number = 250,
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if (!(await isTcpPortBusy(port))) return true;
    } catch {
      return true;
    }
    await sleep(pollMs);
  }
  return false;
}

function isProcessAlive(
  pid: number,
  signalProcess: (pid: number, signal?: NodeJS.Signals | number) => boolean,
): boolean {
  try {
    signalProcess(pid, 0);
    return true;
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    if (code === "ESRCH") {
      return false;
    }
    return true;
  }
}

async function waitForProcessExit(
  pid: number,
  timeoutMs: number,
  pollMs: number,
  signalProcess: (pid: number, signal?: NodeJS.Signals | number) => boolean,
  delayMs: (ms: number) => Promise<unknown>,
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (!isProcessAlive(pid, signalProcess)) {
      return true;
    }
    await delayMs(pollMs);
  }
  return !isProcessAlive(pid, signalProcess);
}

export async function stopRuntimeProcesses(
  runtimes: readonly RuntimeProcessInfo[],
  options: StopRuntimeProcessesOptions = {},
): Promise<StopRuntimeProcessesResult> {
  const signalProcess = options.signalProcess ?? process.kill.bind(process);
  const delayMs = options.delayMs ?? sleep;
  const timeoutMs = options.timeoutMs ?? DEFAULT_STOP_TIMEOUT_MS;
  const pollMs = options.pollMs ?? DEFAULT_POLL_MS;
  const force = options.force === true;

  const result: StopRuntimeProcessesResult = {
    stopped: [],
    failed: [],
    alreadyStopped: [],
  };

  for (const runtime of runtimes) {
    if (!isProcessAlive(runtime.pid, signalProcess)) {
      result.alreadyStopped.push(runtime);
      continue;
    }

    try {
      signalProcess(runtime.pid, force ? "SIGKILL" : "SIGTERM");
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      if (code === "ESRCH") {
        result.alreadyStopped.push(runtime);
      } else {
        result.failed.push(runtime);
      }
      continue;
    }

    let stopped = await waitForProcessExit(runtime.pid, timeoutMs, pollMs, signalProcess, delayMs);
    if (!stopped && !force) {
      try {
        signalProcess(runtime.pid, "SIGKILL");
      } catch (err) {
        const code = (err as NodeJS.ErrnoException).code;
        if (code === "ESRCH") {
          result.alreadyStopped.push(runtime);
          continue;
        }
      }
      stopped = await waitForProcessExit(runtime.pid, Math.min(timeoutMs, 2_000), pollMs, signalProcess, delayMs);
    }

    if (stopped) {
      result.stopped.push(runtime);
    } else {
      result.failed.push(runtime);
    }
  }

  return result;
}
