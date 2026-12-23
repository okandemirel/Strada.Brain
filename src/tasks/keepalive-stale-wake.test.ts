import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BackgroundExecutor } from "./background-executor.js";
import { replayByHand } from "./checkpoint-replay.js";

/**
 * A scheduled continuation is read when its timer FIRES: the mission it was
 * scheduled for may have been cancelled, retried or finished since.
 */
type Row = {
  id: string; status: string; chatId: string; prompt: string; origin: string;
  parentId?: string; result?: string; updatedAt?: number;
};

const HOUR = 60 * 60_000;

function row(id: string, over: Partial<Row> = {}): Row {
  return { id, status: "blocked", chatId: "cli-local", prompt: "sprint", origin: "user", ...over };
}

function harness(opts: { coolingMs?: () => number } = {}) {
  const task = row("task_1");
  const rows: Row[] = [task];
  const executor = Object.create(BackgroundExecutor.prototype) as BackgroundExecutor;
  const internals = executor as unknown as {
    missionRetries: Map<string, number>;
    taskManager: unknown;
    allProvidersCoolingDownMs: () => number;
    lineageRootTaskId: (t: { id: string }) => string;
    budgetStillWalls: () => boolean;
    scheduleMissionKeepAlive: (t: unknown, r: string, o?: { budgetWait?: boolean }) => boolean;
    scheduleKeepAliveRearm: () => void;
  };
  internals.missionRetries = new Map();
  internals.allProvidersCoolingDownMs = opts.coolingMs ?? (() => 0);
  internals.lineageRootTaskId = () => "task_1";
  internals.budgetStillWalls = () => false;
  const manager = {
    getStatus: (id: string) => rows.find((r) => r.id === id) ?? null,
    findLatestLineageTask: () => rows[rows.length - 1],
    listTasks: () => [],
    listRecoverableTasks: () => rows.filter((r) => r.status === "blocked"),
    retryTask: vi.fn(() => ({ id: "task_new" })),
    appendTaskNotice: vi.fn(),
    block: vi.fn(),
  };
  internals.taskManager = manager;
  return { task, rows, internals, manager };
}

const SINCE_PARKED: Array<[string, (h: ReturnType<typeof harness>) => void]> = [
  ["the user cancelled it", (h) => { h.task.status = "cancelled"; }],
  ["a manual retry set the row aside", (h) => { h.task.status = "failed"; }],
  ["it was resumed and is running", (h) => { h.task.status = "executing"; }],
  ["a later attempt completed", (h) => { h.rows.push(row("task_2", { status: "completed", parentId: "task_1" })); }],
  ["a later attempt is running", (h) => { h.rows.push(row("task_2", { status: "executing", parentId: "task_1" })); }],
  ["a later attempt parked with its own retry", (h) => {
    h.rows.push(row("task_2", { parentId: "task_1", result: "Auto-retry 2/10 in ~60s." }));
  }],
];

describe("a mission timer that wakes on a mission that moved on", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it.each(SINCE_PARKED)("the backoff timer does nothing when %s", async (_case, move) => {
    const h = harness();
    h.internals.scheduleMissionKeepAlive(h.task, "transient");
    move(h);
    await vi.advanceTimersByTimeAsync(HOUR);
    expect(h.manager.retryTask).not.toHaveBeenCalled();
    expect(h.manager.block).toHaveBeenCalledTimes(1);
  });

  it.each(SINCE_PARKED)("the budget-window timer does nothing when %s", async (_case, move) => {
    const h = harness();
    h.internals.scheduleMissionKeepAlive(h.task, "budget", { budgetWait: true });
    move(h);
    const parked = h.manager.block.mock.calls.length;
    await vi.advanceTimersByTimeAsync(3 * HOUR);
    expect(h.manager.retryTask).not.toHaveBeenCalled();
    expect(h.manager.block).toHaveBeenCalledTimes(parked);
  });

  it("does not park a cancelled mission again when the providers are still cooling", async () => {
    const h = harness({ coolingMs: () => 8 * HOUR });
    h.internals.scheduleMissionKeepAlive(h.task, "All providers are in cooldown");
    h.task.status = "cancelled";
    await vi.advanceTimersByTimeAsync(HOUR);
    expect(h.manager.block).toHaveBeenCalledTimes(1);
    expect(h.manager.retryTask).not.toHaveBeenCalled();
  });

  it("does not re-arm, after a restart, a mission cancelled while it waited its turn", async () => {
    const h = harness();
    h.rows.length = 0;
    // Two unrelated missions: the second is re-armed 45 s after the first.
    const first = row("task_a", { prompt: "first mission", updatedAt: 2 });
    const second = row("task_b", { prompt: "second mission", updatedAt: 1 });
    h.rows.push(first, second);
    h.internals.lineageRootTaskId = (t) => t.id;
    (h.manager as { findLatestLineageTask: (id: string) => Row | undefined }).findLatestLineageTask =
      (id) => h.rows.find((r) => r.id === id);

    h.internals.scheduleKeepAliveRearm();
    await vi.advanceTimersByTimeAsync(91_000);
    second.status = "cancelled";
    await vi.advanceTimersByTimeAsync(46_000);

    expect(h.manager.block).not.toHaveBeenCalledWith("task_b", expect.anything());
  });
});

// A replay by hand holds the row while it runs. A timer that fires meanwhile
// must neither start a second run nor be lost: the replay may still fail.
describe("a mission timer that wakes while the mission is being replayed by hand", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const WAITS: Array<[string, (h: ReturnType<typeof harness>) => void]> = [
    ["the backoff timer", (h) => { h.internals.scheduleMissionKeepAlive(h.task, "transient"); }],
    ["the budget-window timer", (h) => { h.internals.scheduleMissionKeepAlive(h.task, "budget", { budgetWait: true }); }],
  ];

  async function replaying(h: ReturnType<typeof harness>): Promise<(carried: boolean) => Promise<void>> {
    let settle!: (carried: boolean) => void;
    const carried = new Promise<boolean>((resolve) => { settle = resolve; });
    const tasks = Object.assign(h.manager, { setAsideBlocked: () => { h.task.status = "failed"; } });
    await replayByHand(tasks as never, h.task.id, async () => ({ status: "resumed", carried }));
    return async (value) => { settle(value); await vi.advanceTimersByTimeAsync(0); };
  }

  it.each(WAITS)("%s waits, and retries once the replay has failed", async (_case, arm) => {
    const h = harness();
    arm(h);
    const settle = await replaying(h);
    await vi.advanceTimersByTimeAsync(3 * HOUR);
    expect(h.manager.retryTask).not.toHaveBeenCalled();

    await settle(false);
    await vi.advanceTimersByTimeAsync(HOUR);
    expect(h.manager.retryTask).toHaveBeenCalledTimes(1);
  });

  it.each(WAITS)("%s is dropped once the replay has completed", async (_case, arm) => {
    const h = harness();
    arm(h);
    const settle = await replaying(h);
    await vi.advanceTimersByTimeAsync(HOUR);

    await settle(true);
    await vi.advanceTimersByTimeAsync(3 * HOUR);
    expect(h.manager.retryTask).not.toHaveBeenCalled();
  });

  it("the same for a restart re-arm still waiting its turn", async () => {
    const h = harness();
    h.rows.length = 0;
    const first = row("task_a", { prompt: "first mission", updatedAt: 2 });
    const second = row("task_b", { prompt: "second mission", updatedAt: 1 });
    h.rows.push(first, second);
    h.internals.lineageRootTaskId = (t) => t.id;
    (h.manager as { findLatestLineageTask: (id: string) => Row | undefined }).findLatestLineageTask =
      (id) => h.rows.find((r) => r.id === id);
    h.internals.scheduleKeepAliveRearm();
    await vi.advanceTimersByTimeAsync(91_000);
    h.task.id = second.id;
    const settle = await replaying(h);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(h.manager.block).not.toHaveBeenCalledWith("task_b", expect.anything());

    await settle(false);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.manager.block).toHaveBeenCalledWith("task_b", expect.anything());
  });
});
