// What a taught world's run reads: the real soul loader over real files, and the real instinct
// retriever over a real store.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { InstinctRetriever } from "../../../../src/agents/instinct-retriever.js";
import { SoulLoader } from "../../../../src/agents/soul/index.js";
import { PatternMatcher } from "../../../../src/learning/matching/pattern-matcher.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";

const DAY = 86_400_000;

export function taughtBy(x: any): { soul: any; retriever: any; stop: () => void } {
  const dir = mkdtempSync(join(tmpdir(), "eng2-taught-"));
  mkdirSync(join(dir, ".strada-memory", "profiles"), { recursive: true });
  const persona = (name: string, text: string) => writeFileSync(join(dir, ".strada-memory", "profiles", `${name}.md`), text);
  persona("formal", "\n  Speak formally. é𝔘  \n");
  persona("blank", " \n ");
  persona("huge", "h".repeat(20_000));
  const soul = new SoulLoader(dir);
  if (!x.instincts) return { soul, retriever: undefined, stop: () => rmSync(dir, { recursive: true }) };
  const storage = new LearningStorage(join(dir, "learning.db"));
  storage.initialize();
  const now = Date.now();
  for (const row of x.instincts.rows) {
    const at = now - row.age * DAY;
    storage.createInstinct({
      id: row.id, name: row.name, type: row.type, status: row.status, confidence: row.confidence, triggerPattern: row.trigger, action: row.action,
      contextConditions: [], stats: { timesSuggested: 10, timesApplied: 8, timesFailed: 2, successRate: 0.8, averageExecutionMs: 100 },
      createdAt: at, updatedAt: at, sourceTrajectoryIds: [], tags: [], scopeType: row.scope, userId: row.user, originBootCount: row.boot,
    } as any, row.project);
  }
  if (x.instincts.closed) storage.close();
  const scope = x.instincts.scope;
  const retriever = new InstinctRetriever(new PatternMatcher(storage), {
    storage,
    scopeContext: scope && {
      projectPath: "/projects/eng2", scopeFilter: scope.filter, maxAgeDays: 90, recencyBoost: 1.2, scopeBoost: 1.5,
      currentSessionId: scope.session, currentBootCount: scope.boot,
    },
  });
  return { soul, retriever, stop: () => { if (!x.instincts.closed) storage.close(); rmSync(dir, { recursive: true }); } };
}
