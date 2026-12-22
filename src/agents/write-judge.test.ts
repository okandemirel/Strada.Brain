/**
 * The judge of a chat request's writes (ADR-017), on its own: what each write
 * tool is, what counts as a kept copy, and what earlier yes answers cover.
 */

import { describe, it, expect, afterEach } from "vitest";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import {
  BULK_CHANGED_FILES,
  emptyLedger,
  judgeWrite,
  ruleOn,
  type Judged,
  type Operation,
  type TrustKind,
} from "./write-judge.js";
import { ChatWorkStore } from "../tasks/chat-work-store.js";
import { TaskStorage } from "../tasks/task-storage.js";
import { historyShellCommand } from "../security/dm-policy.js";

const made: string[] = [];
afterEach(() => {
  for (const dir of made.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function folder(): string {
  const dir = mkdtempSync(join(tmpdir(), "strada-judge-"));
  made.push(dir);
  return dir;
}

function put(root: string, path: string, content = "before\n"): void {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), content);
}

function commit(root: string, ...paths: string[]): void {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", ...args], {
      cwd: root, env, stdio: "ignore",
    });
  for (const path of paths) put(root, path);
  git("init", "-q");
  git("add", ...paths);
  git("commit", "-qm", "seed");
}

const judge = (root: string, operations: Operation[], ledger = emptyLedger(), source = root): Promise<Judged> =>
  judgeWrite(operations, { root, sourceRoot: source }, ledger);
const kinds = (judged: Judged): string[] => judged.findings.map((f) => f.kind);
const op = (tool: string, input: Record<string, unknown> = {}): Operation => ({ tool, input });

describe("what each write tool is", () => {
  it.each<[string, Record<string, unknown>, string[]]>([
    ["git_commit", { message: "notes" }, []],
    ["git_stash", { action: "pop" }, []],
    ["git_stash", { action: "clear" }, ["history"]],
    ["git_branch", { action: "checkout", name: "x" }, []],
    ["git_branch", { action: "delete", name: "x" }, ["history"]],
    ["git_push", {}, ["push"]],
    ["git_reset", {}, ["history"]],
    ["vault_init", {}, []],
    ["vault_sync", {}, []],
    ["obsidian_append", { path: "kept.txt", content: "x" }, []],
    ["strada_create_component", { name: "X" }, []],
    ["unity_generate_sprite", { name: "coin" }, []],
    ["unity_play", {}, []],
    ["rag_index", {}, []],
    ["rag_index", { file_path: "loose.txt" }, []],
    ["code_quality", { mode: "file", path: "loose.txt" }, []],
    ["unity_ui_action", { target: "/Canvas/PlayButton", action: "click" }, []],
    ["unity_camera_manage", { target: "Main Camera", action: "set" }, []],
    ["unity_bind_sprite", { target: "loose.txt" }, ["unkept-overwrite"]],
    ["unity_bind_sprite", { target: "../elsewhere.prefab" }, ["outside-project"]],
    ["some_writer", { target: "/" }, ["outside-project"]],
    ["some_writer", { target: "/Canvas/PlayButton" }, ["unrecognised"]],
    ["browser_automation", { action: "navigate", url: "https://example.invalid" }, []],
    ["browser_automation", { action: "click", selector: "#send" }, ["outward"]],
    ["unity_cloud_deploy", {}, ["outward"]],
    ["project_apply_patch", { patchId: "p1" }, ["unrecognised"]],
    ["unity_delete_gameobject", { name: "x" }, ["unrecognised"]],
    ["unity_delete_asset", { assetPath: "loose.txt" }, ["unkept-delete"]],
    ["some_writer", { file_path: "loose.txt" }, ["unkept-overwrite"]],
    ["some_writer", { path: "new.txt" }, []],
    ["vault_write_note", { path: "loose.txt", content: "x" }, ["unkept-overwrite"]],
    ["file_delete_directory", { path: "sub" }, ["directory-delete"]],
    ["unity_delete_folder", { path: "sub" }, ["directory-delete"]],
  ])("%s %j", async (tool, input, expected) => {
    const root = folder();
    put(root, "loose.txt");
    put(root, "sub/a.txt");

    expect(kinds(await judge(root, [op(tool, input)]))).toEqual(expected);
  });
});

describe("the shell", () => {
  it.each<[string, "push" | "history" | null]>([
    ["git push", "push"],
    ["git -C sub push origin HEAD", "push"],
    ["dotnet build && git push", "push"],
    ["sh -c 'git push'", "push"],
    ["env A=1 git rebase main", "history"],
    ["git commit --amend --no-edit", "history"],
    ["git branch -D old", "history"],
    ["git tag --delete v1", "history"],
    ["git update-ref -d refs/heads/x", "history"],
    ["git reflog expire --all", "history"],
    ["git branch -f main HEAD~3", "history"],
    ["git branch -M main", "history"],
    ["git branch --force main HEAD~3", "history"],
    ["git tag -f v1", "history"],
    ["git checkout -B main HEAD~3", "history"],
    ["git switch -C main HEAD~3", "history"],
    ["git switch --force-create main HEAD~3", "history"],
    ["git worktree remove --force ../copy", "history"],
    ["git branch -m renamed", null],
    ["git checkout -b new", null],
    ["git switch -c new", null],
    ["git worktree remove ../copy", null],
    ["git branch new", null],
    ["git commit -m 'git push'", null],
    ["git log --oneline", null],
    ["echo push", null],
  ])("%s", (command, kind) => {
    expect(historyShellCommand(command, "linux")?.kind ?? null).toBe(kind);
  });
});

describe("what counts as a kept copy, without a lease", () => {
  it("is the bytes committed at HEAD", async () => {
    const root = folder();
    commit(root, "a.txt");
    expect(kinds(await judge(root, [op("file_delete", { path: "a.txt" })]))).toEqual([]);
    put(root, "a.txt", "not committed\n");
    expect(kinds(await judge(root, [op("file_delete", { path: "a.txt" })]))).toEqual(["unkept-delete"]);
  });

  it("covers the .meta that leaves with a Unity asset", async () => {
    const root = folder();
    commit(root, "Assets/a.png");
    put(root, "Assets/a.png.meta");

    expect(kinds(await judge(root, [op("file_delete", { path: "Assets/a.png" })]))).toEqual(["unkept-delete"]);
  });

  it("does not count what was in a file before the task edited it", async () => {
    const root = folder();
    put(root, "loose.txt");
    // Asked about and approved: the edit keeps most of what a person wrote.
    const edit = await judge(root, [op("file_edit", { path: "loose.txt" })]);

    expect(edit.owned).toEqual([]);
  });

  it("asks about a write through the real checkout's path in a lease only if it is outside both", async () => {
    const source = folder();
    const lease = folder();
    put(lease, "a.txt");
    const through = op("file_write", { path: join(source, "a.txt"), content: "x" });

    expect(kinds(await judge(lease, [through], emptyLedger(), source))).toEqual([]);
    const outside = op("file_write", { path: join(folder(), "a.txt"), content: "x" });
    expect(kinds(await judge(lease, [outside], emptyLedger(), source))).toEqual(["outside-project"]);
  });
});

describe("how much one task may change", () => {
  it("asks past the limit, and not about a call that changes nothing more", async () => {
    const root = folder();
    const lease = folder();
    put(lease, "one-more.txt");
    const ledger = { ...emptyLedger(), changed: Array.from({ length: BULK_CHANGED_FILES }, (_, i) => `n${i}`) };
    const inLease = (operation: Operation, with_ = ledger) => judge(lease, [operation], with_, root);

    expect(kinds(await inLease(op("file_edit", { path: "one-more.txt" })))).toEqual(["large-change"]);
    expect(kinds(await inLease(op("file_edit", { path: "one-more.txt" }), { ...ledger, windows: 1 }))).toEqual([]);
    expect(kinds(await inLease(op("git_commit", { message: "notes" })))).toEqual([]);
  });
});

describe("what earlier yes answers cover", () => {
  const judged = (kind: TrustKind | "push", count: number, totals = { files: count, deleted: count }): Judged => ({
    findings: [{ kind, reason: kind, paths: Array.from({ length: count }, (_, i) => `f${i}`) }],
    changed: [], deleted: [], created: [], owned: [], totals,
  });
  const rule = (j: Judged, streak: number, closed?: string, used = 0) =>
    ruleOn(j, { closed, ledger: { ...emptyLedger(), trusted: { "unkept-delete": used } } }, () => streak).verdict;

  it.each<[number, number, number, "approve" | "ask"]>([
    [2, 1, 0, "ask"],
    [3, 3, 0, "approve"],
    [3, 4, 0, "ask"],
    [3, 1, 3, "ask"],
    [10, 10, 0, "approve"],
    [10, 11, 0, "ask"],
  ])("after %i yes answers, %i more file(s) with %i already: %s", (streak, count, used, verdict) => {
    expect(rule(judged("unkept-delete", count), streak, undefined, used)).toBe(verdict);
  });

  it("covers a large change up to its totals", () => {
    expect(rule(judged("large-change", 1, { files: 150, deleted: 40 }), 3)).toBe("approve");
    expect(rule(judged("large-change", 1, { files: 151, deleted: 0 }), 3)).toBe("ask");
    expect(rule(judged("large-change", 1, { files: 400, deleted: 120 }), 10)).toBe("approve");
    expect(rule(judged("large-change", 1, { files: 100, deleted: 121 }), 10)).toBe("ask");
  });

  it("never covers what cannot be earned, and denies once a question got no yes", () => {
    expect(rule(judged("push", 0), 100)).toBe("ask");
    expect(rule(judged("push", 0), 100, "refused")).toBe("deny");
    expect(rule(judged("unkept-delete", 1), 3, "unanswered")).toBe("approve");
  });
});

describe("what is remembered", () => {
  const used = (store: ChatWorkStore, task: string, yes: boolean) =>
    store.use(task, "/p", "u", "unkept-delete", yes, ["a.txt"]);
  const earned = (store: ChatWorkStore) => store.streak("/p", "u", "unkept-delete");
  const completed = (store: ChatWorkStore, task: string) => {
    used(store, task, true);
    store.settle(task, "completed");
  };

  it("counts a yes when its task completes, and not before", () => {
    const store = new ChatWorkStore(new Database(":memory:"));
    used(store, "t1", true);
    expect(earned(store)).toBe(0);
    completed(store, "t2");
    expect(earned(store)).toBe(1);
    // t1 never ends (cancelled, or blocked and left): its yes stays uncounted.
    expect(earned(store)).toBe(1);
  });

  it("does not count a yes given before a no in the same task", () => {
    const store = new ChatWorkStore(new Database(":memory:"));
    used(store, "t1", true);
    store.forget("/p", "u", "unkept-delete"); // the no
    store.settle("t1", "completed");
    expect(earned(store)).toBe(0);
  });

  it("still reports what trust approved before a no of another task", () => {
    const store = new ChatWorkStore(new Database(":memory:"));
    used(store, "t1", false);
    store.forget("/p", "u", "unkept-delete");
    expect(store.settle("t1", "completed")).toContain("Approved without asking");
  });

  it("starts again when a task that used the trust fails, or its change is undone", () => {
    const store = new ChatWorkStore(new Database(":memory:"));
    completed(store, "t1");
    used(store, "t2", false);
    store.settle("t2", "failed");
    expect(earned(store)).toBe(0);

    completed(store, "t3");
    store.forgetUndone("/other", ["a.txt"]);
    expect(earned(store)).toBe(1);
    store.forgetUndone("/p", ["a.txt"]);
    expect(earned(store)).toBe(0);
  });

  it("opens a task database from before it, rows and all", () => {
    const path = join(folder(), "tasks.db");
    const before = new TaskStorage(path);
    before.initialize();
    before.save({
      id: "old", chatId: "c", channelType: "cli", title: "t", prompt: "p",
      status: "executing", progress: [], createdAt: 1, updatedAt: 1,
    } as never);
    before.close();
    // As the database was before the confirmation had tables of its own.
    const raw = new Database(path);
    for (const table of ["chat_task", "chat_lineage", "chat_trust", "chat_task_use", "chat_trust_path"]) {
      raw.exec(`DROP TABLE ${table}`);
    }
    raw.close();

    const storage = new TaskStorage(path);
    storage.initialize();
    expect(storage.updateResult("old" as never, "done")).toBe("done");
    expect(storage.load("old" as never)?.result).toBe("done");
    storage.close();
  });
});
