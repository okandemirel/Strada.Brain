import { describe, expect, it, vi } from "vitest";
import { BackgroundExecutor } from "./background-executor.js";
import { CAMPAIGN_QUESTION_NOTICE } from "./pending-question.js";

vi.mock("../utils/logger.js", () => ({
  getLogger: () => ({ debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}));

/**
 * A stopped goal is blocked once, by autoResumeBlockedGoal, after it has
 * decided what happens next, so the one message the user reads can say it.
 *
 * Measured 2026-11-06 (golden run): the block was written before that
 * decision, the goal was resumed in the same tick, and nothing told the user;
 * they read a failure, then an answer nobody had explained. The block also
 * has to come before the resubmission: a task that is still running cannot be
 * retried.
 */
describe("the block a stopped goal is given", () => {
  const STOPPED = 'Steps finished: 0 of 2.\n\nCould not finish "Sort the recipe cards" (boom)';
  const RETRY = "Retrying automatically now (automatic retry 1); finished steps are kept.";
  const task = { id: "task_1", chatId: "cli-local", prompt: "Sort the recipe cards and rebuild the index.", origin: "agent" };
  const tree = { rootId: "goal_root" };

  function harness(opts: { tipStatus?: string; submit?: () => unknown } = {}) {
    const executor = Object.create(BackgroundExecutor.prototype) as BackgroundExecutor;
    const taskManager = {
      findLatestLineageTask: () => (opts.tipStatus ? { id: "task_tip", status: opts.tipStatus } : null),
      getStatus: () => null,
      block: vi.fn(),
      appendTaskNotice: vi.fn(),
      retryGoalRoot: vi.fn(opts.submit ?? (() => ({ id: "task_2" }))),
      replanGoalRoot: vi.fn(opts.submit ?? (() => ({ id: "task_2" }))),
    };
    Object.assign(executor, {
      taskManager,
      autoResumeState: new Map(),
      missionRetries: new Map(),
      allProvidersCoolingDownMs: () => 0,
      lineageRootTaskId: () => "task_root",
    });
    const resume = (outcomes: readonly string[] = ["goal_a failed on deepseek: boom"], stopped: object = task): void =>
      (executor as unknown as {
        autoResumeBlockedGoal(t: unknown, tr: unknown, s: number, o: readonly string[], m: string): void;
      }).autoResumeBlockedGoal(stopped, tree, 0, outcomes, STOPPED);
    return { taskManager, resume };
  }

  it("a replay says it is retrying, and is written before the retry is submitted", () => {
    const { taskManager, resume } = harness();
    resume();

    expect(taskManager.block.mock.calls).toEqual([[task.id, `${STOPPED}\n\n${RETRY}`]]);
    expect(taskManager.retryGoalRoot).toHaveBeenCalledWith(tree.rootId);
    expect(taskManager.block.mock.invocationCallOrder[0]!)
      .toBeLessThan(taskManager.retryGoalRoot.mock.invocationCallOrder[0]!);
  });

  it("a round that finished nothing new is planned again, and the block says that instead", () => {
    const { taskManager, resume } = harness();
    resume();
    resume();

    expect(taskManager.block.mock.calls[1]).toEqual([
      task.id,
      `${STOPPED}\n\nThe last retry finished no new step, so the unfinished work is being planned again ` +
        "automatically (new plan 1); finished steps are kept.",
    ]);
    expect(taskManager.replanGoalRoot).toHaveBeenCalledTimes(1);
    expect(taskManager.block.mock.invocationCallOrder[1]!)
      .toBeLessThan(taskManager.replanGoalRoot.mock.invocationCallOrder[0]!);
  });

  it("promises no retry when it waits on a person, stops, or the lineage was cancelled", () => {
    // A question: blocked as it is, then the notice that asks for the answer.
    const asked = harness();
    asked.resume(["goal_a blocked on deepseek: blocked:ask_user"]);
    expect(asked.taskManager.block.mock.calls).toEqual([[task.id, STOPPED]]);
    expect(asked.taskManager.appendTaskNotice).toHaveBeenCalledWith(task.id, expect.stringContaining("Paused on a question"));

    // Three rounds without progress (a replay, then two fresh plans) spend
    // the budget; the fourth is blocked as it is, then the stop notice.
    const spent = harness();
    for (let round = 0; round < 3; round++) spent.resume();
    spent.taskManager.block.mockClear();
    spent.resume();
    expect(spent.taskManager.block.mock.calls).toEqual([[task.id, STOPPED]]);
    expect(spent.taskManager.appendTaskNotice).toHaveBeenCalledWith(task.id, expect.stringContaining("Goal stopped after"));
    expect(spent.taskManager.retryGoalRoot).toHaveBeenCalledTimes(1);
    expect(spent.taskManager.replanGoalRoot).toHaveBeenCalledTimes(2);

    // A cancelled lineage: blocked as it is, and nothing resubmitted.
    const cancelled = harness({ tipStatus: "cancelled" });
    cancelled.resume();
    expect(cancelled.taskManager.block.mock.calls).toEqual([[task.id, STOPPED]]);
    expect(cancelled.taskManager.retryGoalRoot).not.toHaveBeenCalled();
    expect(cancelled.taskManager.replanGoalRoot).not.toHaveBeenCalled();
  });

  it("a step that asked through its own answer is a question too: nothing is replayed or replanned", () => {
    const { taskManager, resume } = harness();
    resume(["goal_a blocked on deepseek: blocked:question — Seeds or seasons?"]);

    expect(taskManager.retryGoalRoot).not.toHaveBeenCalled();
    expect(taskManager.replanGoalRoot).not.toHaveBeenCalled();
    expect(taskManager.appendTaskNotice).toHaveBeenCalledWith(task.id, expect.stringContaining("Paused on a question"));
  });

  it("asks for no reply where none is read: a campaign sprint, a daemon's own goal", () => {
    const sprint = harness();
    sprint.resume(["goal_a blocked on deepseek: blocked:ask_user"], { ...task, campaignId: "campaign-1" });
    expect(sprint.taskManager.appendTaskNotice.mock.calls).toEqual([[task.id, CAMPAIGN_QUESTION_NOTICE]]);

    const daemon = harness();
    daemon.resume(["goal_a blocked on deepseek: blocked:ask_user"], { ...task, origin: "daemon" });
    expect(daemon.taskManager.block).toHaveBeenCalledTimes(1);
    expect(daemon.taskManager.appendTaskNotice).not.toHaveBeenCalled();
  });

  const NOT_STARTED = "The automatic retry above could not be started";

  it("tells the user when the promised retry was not submitted (null or error), replay and replan alike", () => {
    for (const submit of [() => null, () => { throw new Error("storage closed"); }]) {
      const replay = harness({ submit });
      replay.resume();
      expect(replay.taskManager.retryGoalRoot).toHaveBeenCalledTimes(1);
      expect(replay.taskManager.appendTaskNotice).toHaveBeenCalledTimes(1);
      expect(replay.taskManager.appendTaskNotice).toHaveBeenCalledWith(task.id, expect.stringContaining(NOT_STARTED));

      const replan = harness({ submit });
      replan.resume();
      replan.taskManager.appendTaskNotice.mockClear();
      replan.resume();
      expect(replan.taskManager.replanGoalRoot).toHaveBeenCalledTimes(1);
      expect(replan.taskManager.appendTaskNotice).toHaveBeenCalledWith(task.id, expect.stringContaining(NOT_STARTED));
    }
  });

  it("adds no note when the retry was submitted", () => {
    const { taskManager, resume } = harness();
    resume();
    expect(taskManager.appendTaskNotice).not.toHaveBeenCalled();
  });

  it("still returns when the notice itself cannot be written", () => {
    const { taskManager, resume } = harness({ submit: () => null });
    taskManager.appendTaskNotice.mockImplementation(() => { throw new Error("closed"); });
    expect(() => resume()).not.toThrow();
  });
});
