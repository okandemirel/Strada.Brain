/**
 * What the gate books about an approved write (ADR-017): the totals the
 * large-change limit reads, and what an undo in the change review can take back.
 */

import { describe, it, expect, afterEach, beforeAll } from "vitest";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger } from "../utils/logger.js";
import { TaskStorage } from "../tasks/task-storage.js";
import { chatWorkStore } from "../tasks/chat-work-store.js";
import { TaskStatus } from "../tasks/types.js";
import { BULK_DELETED_FILES } from "./write-judge.js";
import { noteWaitingPerson, ruleOnChatWrite, withChatWork, type ChatWriteHost } from "./orchestrator-write-gate.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const CHAT = "group-7";
const SENDER = "sender-1";

function chatProject() {
  // native, as the gate resolves it: only that expands a short Windows name.
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "strada-gate-books-")));
  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const answers: string[] = [];
  let questions = 0;
  const host: ChatWriteHost = {
    channel: {
      sendText: async () => {},
      sendMarkdown: async () => {},
      requestConfirmation: async () => {
        questions += 1;
        // Long enough for calls that run side by side to reach the queue.
        await new Promise((resolve) => setTimeout(resolve, 10));
        return answers.shift() ?? "Yes";
      },
    } as never,
    dmPolicy: { isAutonomousActive: () => false },
    profiles: undefined,
    autonomousDefault: { enabled: false, hours: 24 },
    requireConfirmation: true,
    sourceProjectPath: dir,
  };

  const put = (path: string, content = "before\n"): void => {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  };
  /** The project under git, with these files committed. */
  const commit = (paths: readonly string[]): void => {
    const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));
    const git = (...args: string[]) =>
      execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", ...args], {
        cwd: dir, env, stdio: "ignore",
      });
    for (const path of paths) put(path);
    git("init", "-q");
    git("add", ...paths);
    git("commit", "-qm", "seed");
  };
  /** A chat request's task row, as the router leaves it. */
  const task = (id: string): string => {
    storage.save({
      id, chatId: CHAT, channelType: "telegram", userId: SENDER, title: "gate", prompt: "gate",
      status: TaskStatus.executing, progress: [], createdAt: Date.now(), updatedAt: Date.now(),
    } as never);
    noteWaitingPerson({ id }, { userId: SENDER });
    return id;
  };
  /** One call of `runId` that dispatches these operations; true when it may run. */
  const call = async (runId: string, operations: { tool: string; input: Record<string, unknown> }[]): Promise<boolean> => {
    const ruling = await withChatWork(host, { chatId: CHAT, userId: SENDER, taskRunId: runId }, () =>
      ruleOnChatWrite({
        mode: "background", chatId: CHAT, userId: SENDER, tool: {}, toolName: "batch_execute", input: {},
        dispatched: { kind: "ok", operations }, isWrite: () => true, projectPath: dir, host,
      }));
    return ruling?.refusal === undefined;
  };

  return {
    dir, storage, put, commit, task, call,
    questions: () => questions,
    answer: (...next: string[]) => { answers.push(...next); },
    streak: (kind: "unkept-delete" | "large-change") => chatWorkStore().streak(dir, SENDER, kind),
    complete: (id: string) => storage.updateResult(id as never, "Done."),
    block: (id: string) => storage.updateBlocked(id as never, "blocked"),
    undo: (...paths: string[]) => chatWorkStore().forgetUndone(dir, paths),
    close: () => {
      storage.close();
      rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
    },
  };
}

const open: Array<ReturnType<typeof chatProject>> = [];
afterEach(() => {
  for (const project of open.splice(0)) project.close();
});
const project = () => {
  const made = chatProject();
  open.push(made);
  return made;
};

const names = (count: number) => Array.from({ length: count }, (_, i) => `notes/n${i}.txt`);
const deletes = (paths: string[]) => paths.map((path) => ({ tool: "file_delete", input: { path } }));

describe("the large-change limit of calls that run side by side", () => {
  it("counts them together: eight nodes deleting at once are asked once, and a no holds", async () => {
    const run = project();
    const files = names(96);
    run.commit(files);
    run.answer("No");
    const id = run.task("task_side_by_side");

    const ran = await Promise.all(
      Array.from({ length: 8 }, (_, n) => run.call(`${id}:n${n}`, deletes(files.slice(n * 12, n * 12 + 12)))),
    );

    expect(run.questions()).toBe(1);
    expect(ran.filter(Boolean)).toHaveLength(Math.floor(BULK_DELETED_FILES / 12));
  });
});

describe("undoing a change the gate let through", () => {
  /** A task that deletes one file nothing keeps a copy of. */
  const deleteLoose = async (run: ReturnType<typeof project>, id: string) => {
    run.put(`loose/${id}.txt`);
    run.task(id);
    expect(await run.call(id, deletes([`loose/${id}.txt`]))).toBe(true);
  };

  it("takes the trust back when its task is blocked, not completed", async () => {
    const run = project();
    for (const id of ["one", "two", "three"]) {
      await deleteLoose(run, id);
      run.complete(id);
    }
    await deleteLoose(run, "stuck");
    expect(run.questions()).toBe(3);
    run.block("stuck");

    run.undo("loose/stuck.txt");

    expect(run.streak("unkept-delete")).toBe(0);
  });

  it("while the task still runs: the yes does not count when the task completes", async () => {
    const run = project();
    await deleteLoose(run, "one");
    run.complete("one");
    await deleteLoose(run, "two");

    run.undo("loose/two.txt");
    run.complete("two");

    expect(run.streak("unkept-delete")).toBe(0);
  });

  it.each([
    ["changed before the question", "notes/n0.txt"],
    ["that the question named", "notes/n50.txt"],
    ["changed after the yes", "notes/n79.txt"],
  ])("takes a large change back for any of its files: one %s", async (_name, undone) => {
    const run = project();
    const files = names(80);
    run.commit(files);
    const id = run.task("task_large");
    for (const path of files) {
      expect(await run.call(id, [{ tool: "file_write", input: { path, content: "after" } }])).toBe(true);
      run.put(path, "after\n");
    }
    run.complete(id);
    expect([run.questions(), run.streak("large-change")]).toEqual([1, 1]);

    run.undo(undone);

    expect(run.streak("large-change")).toBe(0);
  });
});
