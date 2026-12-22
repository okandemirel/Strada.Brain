/**
 * What the chat confirmation remembers, in the task database (ADR-017):
 * which tasks are a person's chat requests and of which lineage, what each
 * lineage has written and whether it may still be asked, and the yes answers
 * that widen what is approved without asking.
 *
 * Its own tables, created when missing: a database from before them opens
 * unchanged.
 */

import Database from "better-sqlite3";
import { emptyLedger, isTrustKind, type Ledger, type TrustKind } from "../agents/write-judge.js";

const SCHEMA = `
CREATE TABLE IF NOT EXISTS chat_task (task_id TEXT PRIMARY KEY, root TEXT NOT NULL, sender TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS chat_lineage (root TEXT PRIMARY KEY, closed TEXT, ledger TEXT);
CREATE TABLE IF NOT EXISTS chat_trust (
  project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL, streak INTEGER NOT NULL,
  PRIMARY KEY (project, person, kind)
);
-- What a task's operations of an earnable kind were approved by, until the task ends.
CREATE TABLE IF NOT EXISTS chat_task_use (
  task_id TEXT NOT NULL, project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL,
  yes INTEGER NOT NULL, paths TEXT NOT NULL
);
-- What was changed under a yes or by trust, so that undoing it in the change review counts.
CREATE TABLE IF NOT EXISTS chat_trust_path (
  project TEXT NOT NULL, person TEXT NOT NULL, kind TEXT NOT NULL, path TEXT NOT NULL,
  PRIMARY KEY (project, person, kind, path)
);
`;

interface Use {
  readonly project: string;
  readonly person: string;
  readonly kind: TrustKind;
  readonly yes: number;
  readonly paths: string;
}

export interface TrustRow {
  readonly project: string;
  readonly kind: TrustKind;
  readonly streak: number;
}

const KIND_NAMES: Record<TrustKind, string> = {
  "unkept-delete": "file delete(s) with no kept copy",
  "unkept-overwrite": "overwrite(s) with no kept copy",
  "large-change": "file(s) of a large change",
};

export class ChatWorkStore {
  private readonly hasTasks: boolean;

  constructor(private readonly db: Database.Database) {
    db.exec(SCHEMA);
    this.hasTasks = db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'tasks'").get() !== undefined;
  }

  // ─── Lineage ────────────────────────────────────────────────────────────────

  isTask(taskId: string): boolean {
    return this.hasTasks && this.db.prepare("SELECT 1 FROM tasks WHERE id = ?").get(taskId) !== undefined;
  }

  /** `taskId` runs a chat request of `sender`. A task already in a lineage stays in it. */
  note(taskId: string, sender: string): void {
    this.db.prepare("INSERT OR IGNORE INTO chat_task (task_id, root, sender) VALUES (?, ?, ?)").run(taskId, taskId, sender);
  }

  /** `taskId` continues `fromId`: a retry, a resume or a handed-off goal. */
  inherit(fromId: string, taskId: string): void {
    this.db.prepare(
      "INSERT OR REPLACE INTO chat_task (task_id, root, sender) SELECT ?, root, sender FROM chat_task WHERE task_id = ?",
    ).run(taskId, fromId);
  }

  /** `taskId` takes over the work of a lineage that may have no task row: a run answering a message. */
  join(taskId: string, lineage: { readonly root: string; readonly sender: string }): void {
    this.db.prepare("INSERT OR REPLACE INTO chat_task (task_id, root, sender) VALUES (?, ?, ?)")
      .run(taskId, lineage.root, lineage.sender);
  }

  lineageOf(taskId: string): { root: string; sender: string } | undefined {
    return this.db.prepare("SELECT root, sender FROM chat_task WHERE task_id = ?").get(taskId) as
      { root: string; sender: string } | undefined;
  }

  /** `closed` is set from the moment a question goes out until a yes clears it. */
  read(root: string): { closed?: string; ledger: Ledger } {
    const row = this.db.prepare("SELECT closed, ledger FROM chat_lineage WHERE root = ?").get(root) as
      { closed: string | null; ledger: string | null } | undefined;
    return {
      ...(row?.closed ? { closed: row.closed } : {}),
      ledger: row?.ledger ? { ...emptyLedger(), ...(JSON.parse(row.ledger) as Partial<Ledger>) } : emptyLedger(),
    };
  }

  setClosed(root: string, closed: "open" | "refused" | "unanswered" | null): void {
    this.db.prepare(
      "INSERT INTO chat_lineage (root, closed) VALUES (?, ?) ON CONFLICT(root) DO UPDATE SET closed = excluded.closed",
    ).run(root, closed);
  }

  /** Reads, changes and writes a lineage's ledger in one synchronous step. */
  update(root: string, change: (ledger: Ledger) => void): void {
    const { ledger } = this.read(root);
    change(ledger);
    this.db.prepare(
      "INSERT INTO chat_lineage (root, ledger) VALUES (?, ?) ON CONFLICT(root) DO UPDATE SET ledger = excluded.ledger",
    ).run(root, JSON.stringify(ledger));
  }

  // ─── Trust ──────────────────────────────────────────────────────────────────

  streak(project: string, person: string, kind: TrustKind): number {
    const row = this.db.prepare("SELECT streak FROM chat_trust WHERE project = ? AND person = ? AND kind = ?")
      .get(project, person, kind) as { streak: number } | undefined;
    return row?.streak ?? 0;
  }

  forget(project: string, person: string, kind: TrustKind): void {
    this.db.prepare("DELETE FROM chat_trust WHERE project = ? AND person = ? AND kind = ?").run(project, person, kind);
    this.db.prepare("DELETE FROM chat_trust_path WHERE project = ? AND person = ? AND kind = ?").run(project, person, kind);
    // A yes still waiting for its task to end was given before this, so it no longer counts.
    this.db.prepare("DELETE FROM chat_task_use WHERE project = ? AND person = ? AND kind = ? AND yes = 1")
      .run(project, person, kind);
  }

  /**
   * A yes answer (`yes`) or an approval by trust. The paths are kept from now,
   * whatever becomes of the task: a blocked or running task's changes are
   * published, and can be undone, too. The use itself is held until the task
   * ends; a run that is no task has nothing to hold it for.
   */
  use(taskId: string | undefined, project: string, person: string, kind: TrustKind, yes: boolean, paths: readonly string[]): void {
    this.keepPaths(project, person, kind, paths);
    if (taskId === undefined) return;
    this.db.prepare("INSERT INTO chat_task_use (task_id, project, person, kind, yes, paths) VALUES (?, ?, ?, ?, ?, ?)")
      .run(taskId, project, person, kind, yes ? 1 : 0, JSON.stringify(paths));
  }

  /** These files are changed under a yes or by trust: undoing one takes the kind back. */
  keepPaths(project: string, person: string, kind: TrustKind, paths: readonly string[]): void {
    const keep = this.db.prepare("INSERT OR IGNORE INTO chat_trust_path (project, person, kind, path) VALUES (?, ?, ?, ?)");
    this.db.transaction(() => {
      for (const path of paths) keep.run(project, person, kind, path);
    })();
  }

  /**
   * The task has ended. Completed: its yes answers count, and what trust
   * approved is returned as a line for the final message. Failed: every kind it
   * used starts again. An attempt of the same request that blocked, or was
   * interrupted or set aside, ended neither way: it shares the outcome of the
   * attempt that ends. A cancelled one counts for nothing.
   */
  settle(taskId: string, outcome: "completed" | "failed"): string | undefined {
    const uses: Use[] = [];
    for (const id of [taskId, ...this.earlierAttempts(taskId)]) {
      uses.push(...(this.db.prepare("SELECT project, person, kind, yes, paths FROM chat_task_use WHERE task_id = ?").all(id) as Use[]));
      this.db.prepare("DELETE FROM chat_task_use WHERE task_id = ?").run(id);
    }
    if (uses.length === 0) return undefined;
    const trusted = new Map<TrustKind, number>();
    for (const use of uses) {
      if (!isTrustKind(use.kind)) continue;
      if (outcome === "failed") {
        this.forget(use.project, use.person, use.kind);
        continue;
      }
      if (use.yes) {
        this.db.prepare(
          "INSERT INTO chat_trust (project, person, kind, streak) VALUES (?, ?, ?, 1) " +
          "ON CONFLICT(project, person, kind) DO UPDATE SET streak = streak + 1",
        ).run(use.project, use.person, use.kind);
      } else {
        const paths = JSON.parse(use.paths) as string[];
        trusted.set(use.kind, (trusted.get(use.kind) ?? 0) + paths.length);
      }
    }
    if (trusted.size === 0) return undefined;
    const what = [...trusted].map(([kind, count]) => `${count} ${KIND_NAMES[kind]}`).join(", ");
    return `Approved without asking, from your earlier yes answers: ${what}. (/autonomous trust)`;
  }

  /** Tasks of the same request that stopped without an outcome of their own. */
  private earlierAttempts(taskId: string): string[] {
    if (!this.hasTasks) return [];
    const rows = this.db.prepare(
      "SELECT DISTINCT u.task_id AS id FROM chat_task_use u " +
      "JOIN chat_task other ON other.task_id = u.task_id JOIN chat_task mine ON mine.root = other.root " +
      "JOIN tasks t ON t.id = u.task_id " +
      "WHERE mine.task_id = ? AND u.task_id <> mine.task_id AND t.status IN ('blocked', 'failed')",
    ).all(taskId) as { id: string }[];
    return rows.map((row) => row.id);
  }

  /** A change was undone in the change review: the kinds that approved it start again. */
  forgetUndone(project: string, paths: readonly string[]): void {
    const find = this.db.prepare("SELECT person, kind FROM chat_trust_path WHERE project = ? AND path = ?");
    for (const path of paths) {
      for (const row of find.all(project, path) as { person: string; kind: TrustKind }[]) {
        this.forget(project, row.person, row.kind);
      }
    }
  }

  trustOf(person: string): TrustRow[] {
    return this.db.prepare("SELECT project, kind, streak FROM chat_trust WHERE person = ? ORDER BY project, kind")
      .all(person) as TrustRow[];
  }

  resetTrust(person: string): void {
    for (const table of ["chat_trust", "chat_trust_path", "chat_task_use"]) {
      this.db.prepare(`DELETE FROM ${table} WHERE person = ?`).run(person);
    }
  }
}

let kept: ChatWorkStore | undefined;
let inMemory: ChatWorkStore | undefined;

/** The task storage hands over its database; without one, memory only. */
export function keepChatWorkIn(store: ChatWorkStore): void {
  kept = store;
}

export function releaseChatWork(store: ChatWorkStore): void {
  if (kept === store) kept = undefined;
}

export function chatWorkStore(): ChatWorkStore {
  return kept ?? (inMemory ??= new ChatWorkStore(new Database(":memory:")));
}
