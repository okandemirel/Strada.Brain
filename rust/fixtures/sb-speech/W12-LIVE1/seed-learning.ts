// Makes an invented learning store with the original's own classes, for a run of either engine.
// Standard input: {"db": <path>, "project": <path>, "instincts": [...]}. Every time is one day before
// the run: retrieval leaves out what is older than its age limit.
//
//   node --import tsx rust/fixtures/sb-speech/W12-LIVE1/seed-learning.ts < world.json
import { readFileSync } from "node:fs";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";

const asked = JSON.parse(readFileSync(0, "utf8"));
const then = Date.now() - 86_400_000;
Date.now = () => then;

const storage = new LearningStorage(asked.db);
storage.initialize();
for (const one of asked.instincts) {
  storage.createInstinct({
    id: one.id,
    name: one.name,
    type: "error_fix",
    status: one.status,
    confidence: one.confidence,
    triggerPattern: one.triggerPattern,
    action: one.action,
    contextConditions: [],
    stats: { timesSuggested: 2, timesApplied: 2, timesFailed: 0, successRate: 1, averageExecutionMs: 5 },
    embedding: one.embedding,
    createdAt: then,
    updatedAt: then,
    sourceTrajectoryIds: [],
    tags: [],
    bayesianAlpha: 9,
    bayesianBeta: 1,
  } as never);
  storage.addInstinctScopeV2(one.id, asked.project, "project");
}
storage.close();
