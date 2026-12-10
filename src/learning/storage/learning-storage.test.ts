import { describe, it, expect, beforeEach, afterEach } from "vitest";
import Database from "better-sqlite3";
import { LearningStorage } from "./learning-storage.ts";
import type { Instinct, Trajectory, Observation, ErrorPattern } from "../types.ts";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openDescriptorsOn } from "../../tests/helpers/open-handles.js";
import { fakeKey } from "../../tests/helpers/fake-key.js";

describe("LearningStorage", () => {
  let storage: LearningStorage;
  let tempDir: string;
  let dbPath: string;

  beforeEach(() => {
    tempDir = mkdtempSync(join(tmpdir(), "learning-test-"));
    dbPath = join(tempDir, "test.db");
    storage = new LearningStorage(dbPath);
    storage.initialize();
  });

  afterEach(() => {
    storage.close();
    rmSync(tempDir, { recursive: true, force: true });
  });

  describe("Instinct Operations", () => {
    const createTestInstinct = (): Instinct => ({
      id: randomUUID(),
      name: "Test Instinct",
      type: "error_fix",
      status: "proposed",
      confidence: 0.5,
      triggerPattern: "CS0246",
      action: "Add using directive",
      contextConditions: [{ type: "error_code", value: "CS0246", match: "include" }],
      stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
      createdAt: Date.now(),
      updatedAt: Date.now(),
    });

    it("should create and retrieve an instinct", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.name).toBe(instinct.name);
      expect(retrieved?.type).toBe(instinct.type);
    });

    it("should round-trip instinct provenance fields", () => {
      const instinct = {
        ...createTestInstinct(),
        sourceTrajectoryIds: ["traj_alpha" as any, "traj_beta" as any],
        tags: ["self-improving", "workflow"],
      };
      storage.createInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved?.sourceTrajectoryIds).toEqual(instinct.sourceTrajectoryIds);
      expect(retrieved?.tags).toEqual(instinct.tags);
    });

    it("should return null for non-existent instinct", () => {
      const retrieved = storage.getInstinct("non-existent-id");
      expect(retrieved).toBeNull();
    });

    it("should update an existing instinct", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      instinct.confidence = 0.9;
      instinct.status = "active";
      storage.updateInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved?.confidence).toBe(0.9);
      expect(retrieved?.status).toBe("active");
    });

    it("should filter instincts by status", () => {
      const active = { ...createTestInstinct(), id: randomUUID(), status: "active" as const, confidence: 0.8 };
      const proposed = { ...createTestInstinct(), id: randomUUID(), status: "proposed" as const, confidence: 0.4 };

      storage.createInstinct(active);
      storage.createInstinct(proposed);

      const activeInstincts = storage.getInstincts({ status: "active" });
      expect(activeInstincts).toHaveLength(1);
      expect(activeInstincts[0]?.id).toBe(active.id);
    });

    it("should filter instincts by minimum confidence", () => {
      const high = { ...createTestInstinct(), id: randomUUID(), confidence: 0.9 };
      const low = { ...createTestInstinct(), id: randomUUID(), confidence: 0.3 };

      storage.createInstinct(high);
      storage.createInstinct(low);

      const highConfidence = storage.getInstincts({ minConfidence: 0.7 });
      expect(highConfidence).toHaveLength(1);
      expect(highConfidence[0]?.id).toBe(high.id);
    });

    it("should delete an instinct", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      storage.deleteInstinct(instinct.id);
      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).toBeNull();
    });
  });

  describe("Trajectory Operations", () => {
    const createTestTrajectory = (): Trajectory => ({
      id: randomUUID(),
      sessionId: "session-1",
      taskDescription: "Test task",
      steps: [
        {
          stepNumber: 1,
          toolName: "dotnet_build",
          input: {},
          output: "Error",
          isError: true,
          timestamp: Date.now(),
        },
      ],
      outcome: {
        success: true,
        totalSteps: 1,
        hadErrors: true,
        errorCount: 1,
        durationMs: 1000,
      },
      appliedInstinctIds: [],
      createdAt: Date.now(),
      processed: false,
    });

    it("should create and retrieve a trajectory", () => {
      const trajectory = createTestTrajectory();
      storage.createTrajectory(trajectory);
      storage.flush(); // Flush batch before reading

      const retrieved = storage.getTrajectory(trajectory.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.taskDescription).toBe(trajectory.taskDescription);
      expect(retrieved?.steps).toHaveLength(1);
    });

    it("should persist chatId and taskRunId for trajectories", () => {
      const trajectory = {
        ...createTestTrajectory(),
        chatId: "chat-031" as any,
        taskRunId: "taskrun_level_031",
      };
      storage.createTrajectoryImmediate(trajectory);

      const retrieved = storage.getTrajectory(trajectory.id);
      expect(retrieved?.chatId).toBe("chat-031");
      expect(retrieved?.taskRunId).toBe("taskrun_level_031");
    });

    it("should retrieve trajectories by taskRunId with optional chat scoping", () => {
      storage.createTrajectoryImmediate({
        ...createTestTrajectory(),
        id: randomUUID(),
        chatId: "chat-current" as any,
        taskRunId: "taskrun_shared",
        createdAt: 100,
      });
      storage.createTrajectoryImmediate({
        ...createTestTrajectory(),
        id: randomUUID(),
        chatId: "chat-other" as any,
        taskRunId: "taskrun_shared",
        createdAt: 200,
      });

      const scoped = storage.getTrajectoryByTaskRun("taskrun_shared", "chat-current");
      const unscoped = storage.getTrajectoryByTaskRun("taskrun_shared");

      expect(scoped?.chatId).toBe("chat-current");
      expect(unscoped?.chatId).toBe("chat-other");
    });

    it("prefers the strongest judge type before recency when picking a trajectory verdict score", () => {
      const trajectory = createTestTrajectory();
      storage.createTrajectoryImmediate(trajectory);

      storage.recordVerdict({
        id: "verdict_human" as any,
        trajectoryId: trajectory.id as any,
        judgeType: "human",
        judgeId: "reviewer",
        score: 0.35 as any,
        dimensions: {
          efficiency: 0.4 as any,
          correctness: 0.3 as any,
          quality: 0.35 as any,
          bestPractices: 0.35 as any,
        },
        createdAt: 1000 as any,
      });
      storage.recordVerdict({
        id: "verdict_auto_newer" as any,
        trajectoryId: trajectory.id as any,
        judgeType: "automated",
        judgeId: "system",
        score: 0.92 as any,
        dimensions: {
          efficiency: 0.9 as any,
          correctness: 0.95 as any,
          quality: 0.9 as any,
          bestPractices: 0.93 as any,
        },
        createdAt: 2000 as any,
      });

      const scores = storage.getLatestTrajectoryVerdictScores([trajectory.id]);
      expect(scores.get(trajectory.id)).toEqual({
        score: 0.35,
        createdAt: 1000,
      });
    });

    it("accepts hybrid verdicts in the SQLite schema", () => {
      const trajectory = createTestTrajectory();
      storage.createTrajectoryImmediate(trajectory);

      expect(() => storage.recordVerdict({
        id: "verdict_hybrid" as any,
        trajectoryId: trajectory.id as any,
        judgeType: "hybrid",
        judgeId: "system",
        score: 0.75 as any,
        dimensions: {
          efficiency: 0.75 as any,
          correctness: 0.75 as any,
          quality: 0.75 as any,
          bestPractices: 0.75 as any,
        },
        createdAt: 1500 as any,
      })).not.toThrow();
    });

    it("breaks verdict ties deterministically when timestamps match", () => {
      const trajectory = createTestTrajectory();
      storage.createTrajectoryImmediate(trajectory);

      storage.recordVerdict({
        id: "verdict_first" as any,
        trajectoryId: trajectory.id as any,
        judgeType: "human",
        judgeId: "reviewer-a",
        score: 0.2 as any,
        dimensions: {
          efficiency: 0.2 as any,
          correctness: 0.2 as any,
          quality: 0.2 as any,
          bestPractices: 0.2 as any,
        },
        createdAt: 3000 as any,
      });
      storage.recordVerdict({
        id: "verdict_second" as any,
        trajectoryId: trajectory.id as any,
        judgeType: "human",
        judgeId: "reviewer-b",
        score: 0.8 as any,
        dimensions: {
          efficiency: 0.8 as any,
          correctness: 0.8 as any,
          quality: 0.8 as any,
          bestPractices: 0.8 as any,
        },
        createdAt: 3000 as any,
      });

      const scores = storage.getLatestTrajectoryVerdictScores([trajectory.id]);
      expect(scores.get(trajectory.id)).toEqual({
        score: 0.8,
        createdAt: 3000,
      });
    });

    it("should get unprocessed trajectories", () => {
      const unprocessed = createTestTrajectory();
      const processed = { ...createTestTrajectory(), id: randomUUID(), processed: true };

      storage.createTrajectory(unprocessed);
      storage.createTrajectory(processed);
      storage.flush(); // Flush batch before reading

      const unprocessedTrajectories = storage.getUnprocessedTrajectories(10);
      expect(unprocessedTrajectories).toHaveLength(1);
      expect(unprocessedTrajectories[0]?.id).toBe(unprocessed.id);
    });

    it("should mark trajectories as processed", () => {
      const trajectory = createTestTrajectory();
      storage.createTrajectory(trajectory);

      storage.markTrajectoriesProcessed([trajectory.id]);

      const unprocessed = storage.getUnprocessedTrajectories(10);
      expect(unprocessed).toHaveLength(0);
    });
  });

  describe("Observation Operations", () => {
    const createTestObservation = (): Observation => ({
      id: randomUUID(),
      type: "tool_use",
      sessionId: "session-1",
      toolName: "dotnet_build",
      input: {},
      output: "Success",
      success: true,
      timestamp: Date.now(),
      processed: false,
    });

    it("should record and retrieve observations", () => {
      const observation = createTestObservation();
      storage.recordObservation(observation);
      storage.flush(); // Flush batch before reading

      const unprocessed = storage.getUnprocessedObservations(10);
      expect(unprocessed).toHaveLength(1);
      expect(unprocessed[0]?.id).toBe(observation.id);
    });

    it("should mark observations as processed", () => {
      const observation = createTestObservation();
      storage.recordObservation(observation);

      storage.markObservationsProcessed([observation.id]);

      const unprocessed = storage.getUnprocessedObservations(10);
      expect(unprocessed).toHaveLength(0);
    });

    // audited 2026-09-02: no DELETE ever targeted observations; the table grew
    // one row per tool call for the life of the daemon.
    it("pruneProcessedObservations deletes only processed rows older than the cutoff and reports the count", () => {
      const now = Date.now();
      const mk = (id: string, timestamp: number, processed: boolean): Observation =>
        ({ ...createTestObservation(), id: id as any, timestamp: timestamp as any, processed });
      storage.recordObservation(mk("old_done", now - 3000, true));
      storage.recordObservation(mk("old_pending", now - 3000, false));
      storage.recordObservation(mk("new_done", now, true));

      const deleted = storage.pruneProcessedObservations(now - 1000);

      expect(deleted).toBe(1);
      const ids = (storage.getDatabase()!.prepare("SELECT id FROM observations ORDER BY id").all() as { id: string }[]).map((r) => r.id);
      expect(ids).toEqual(["new_done", "old_pending"]);
    });

    it("getUnprocessedObservations returns only unprocessed rows in ascending timestamp order and respects LIMIT", () => {
      const db = storage.getDatabase()!;
      const now = Date.now();

      // Insert 5 unprocessed observations with spread timestamps
      const unprocessedIds: string[] = [];
      for (let i = 0; i < 5; i++) {
        const id = randomUUID();
        unprocessedIds.push(id);
        db.prepare(
          `INSERT INTO observations (id, type, session_id, tool_name, input, output, success, error_details, correction, timestamp, processed)
           VALUES (?, 'tool_use', 'sess-index-test', 'tool', '{}', 'ok', 1, NULL, NULL, ?, 0)`
        ).run(id, now + i * 1000);
      }

      // Insert 3 processed observations
      for (let i = 0; i < 3; i++) {
        db.prepare(
          `INSERT INTO observations (id, type, session_id, tool_name, input, output, success, error_details, correction, timestamp, processed)
           VALUES (?, 'tool_use', 'sess-index-test', 'tool', '{}', 'ok', 1, NULL, NULL, ?, 1)`
        ).run(randomUUID(), now + i * 500);
      }

      // LIMIT 3 — should get the 3 earliest unprocessed rows
      const results = storage.getUnprocessedObservations(3);
      expect(results).toHaveLength(3);

      // Must be in ascending timestamp order
      for (let i = 1; i < results.length; i++) {
        expect(Number(results[i]!.timestamp)).toBeGreaterThanOrEqual(Number(results[i - 1]!.timestamp));
      }

      // All returned rows must be unprocessed
      for (const row of results) {
        expect(row.processed).toBe(false);
      }

      // The 3 earliest unprocessed IDs should be returned
      const expectedIds = unprocessedIds.slice(0, 3);
      const returnedIds = results.map((r) => r.id);
      expect(returnedIds).toEqual(expectedIds);
    });

    it("EXPLAIN QUERY PLAN for getUnprocessedObservations uses idx_observations_processed_timestamp on a large table", () => {
      const db = storage.getDatabase()!;
      const now = Date.now();

      // Insert 1000+ rows so SQLite's query planner prefers the index
      const insertStmt = db.prepare(
        `INSERT INTO observations (id, type, session_id, tool_name, input, output, success, error_details, correction, timestamp, processed)
         VALUES (?, 'tool_use', 'sess-index-eqp', 'tool', '{}', 'ok', 1, NULL, NULL, ?, ?)`
      );
      const insertMany = db.transaction(() => {
        for (let i = 0; i < 1002; i++) {
          insertStmt.run(randomUUID(), now + i * 100, i % 3 === 0 ? 1 : 0);
        }
      });
      insertMany();

      const plan = db
        .prepare("EXPLAIN QUERY PLAN SELECT * FROM observations WHERE processed = 0 ORDER BY timestamp ASC LIMIT ?")
        .all(10) as Array<{ detail: string }>;

      const usesIndex = plan.some((step) =>
        step.detail?.includes("idx_observations_processed_timestamp")
      );

      expect(usesIndex).toBe(true);
    });
  });

  describe("Error Pattern Operations", () => {
    const createTestErrorPattern = (): ErrorPattern => ({
      id: randomUUID(),
      name: "Test Pattern",
      category: "missing_type",
      codePattern: "CS0246",
      messagePattern: "The type or namespace name could not be found",
      filePatterns: [".cs"],
      occurrenceCount: 1,
      firstSeen: Date.now(),
      lastSeen: Date.now(),
    });

    it("should create error patterns", () => {
      const pattern = createTestErrorPattern();
      storage.upsertErrorPattern(pattern);

      const patterns = storage.getErrorPatterns();
      expect(patterns.length).toBeGreaterThan(0);
    });

    it("should increment occurrence count for existing patterns", () => {
      const pattern = createTestErrorPattern();
      storage.upsertErrorPattern(pattern);
      storage.upsertErrorPattern(pattern); // Same pattern again

      const patterns = storage.getErrorPatterns();
      const found = patterns.find(p => p.messagePattern === pattern.messagePattern);
      expect(found?.occurrenceCount).toBeGreaterThan(1);
    });

    it("should filter patterns by category", () => {
      const missingType = createTestErrorPattern();
      const syntaxError = { ...createTestErrorPattern(), id: randomUUID(), category: "syntax" };

      storage.upsertErrorPattern(missingType);
      storage.upsertErrorPattern(syntaxError);

      const missingTypePatterns = storage.getErrorPatterns("missing_type");
      expect(missingTypePatterns.every(p => p.category === "missing_type")).toBe(true);
    });
  });

  describe("Statistics", () => {
    it("should return accurate statistics", () => {
      const stats = storage.getStats();

      expect(typeof stats.instinctCount).toBe("number");
      expect(typeof stats.trajectoryCount).toBe("number");
      expect(typeof stats.observationCount).toBe("number");
      expect(typeof stats.errorPatternCount).toBe("number");
    });

    it("should update stats after creating data", () => {
      const initialStats = storage.getStats();

      const instinct: Instinct = {
        id: randomUUID(),
        name: "Test",
        type: "error_fix",
        status: "proposed",
        confidence: 0.5,
        triggerPattern: "test",
        action: "fix",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };
      storage.createInstinct(instinct);

      const updatedStats = storage.getStats();
      expect(updatedStats.instinctCount).toBe(initialStats.instinctCount + 1);
    });
  });

  describe("Schema Migration", () => {
    it("should not error when initialize is called twice (idempotent migration)", () => {
      // Storage is already initialized in beforeEach
      // Calling initialize again should not throw (ALTER TABLE silently fails if column exists)
      expect(() => storage.initialize()).not.toThrow();
    });

    // Windows 2026-09-26: a second initialize() replaced the connection without
    // closing it, and the orphaned handle kept the file locked (EBUSY).
    it("does not leak the replaced connection when initialize is called twice", () => {
      const once = openDescriptorsOn(dbPath);
      storage.initialize();
      expect(openDescriptorsOn(dbPath)).toBe(once);
      storage.close();
      expect(openDescriptorsOn(dbPath)).toBe(0);
    });

    it("should have embedding column in instincts table after initialize", () => {
      const instinct: Instinct = {
        id: randomUUID(),
        name: "Embedding Test",
        type: "error_fix",
        status: "proposed",
        confidence: 0.7,
        triggerPattern: "test pattern",
        action: "test action",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
        embedding: [0.1, 0.2, 0.3],
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };

      // Should not throw — embedding column must exist
      storage.createInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.embedding).toEqual([0.1, 0.2, 0.3]);
    });
  });

  describe("Bayesian schema migration", () => {
    it("should add bayesian_alpha, bayesian_beta, cooling_started_at, cooling_failures columns", () => {
      // Insert an instinct with bayesian fields
      const instinct: Instinct = {
        id: randomUUID(),
        name: "Bayesian Test",
        type: "error_fix",
        status: "proposed",
        confidence: 0.5,
        triggerPattern: "test",
        action: "fix",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 5, timesFailed: 2, successRate: 0.71 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
        bayesianAlpha: 6.0,
        bayesianBeta: 3.0,
      };
      storage.createInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.bayesianAlpha).toBe(6.0);
      expect(retrieved?.bayesianBeta).toBe(3.0);
    });

    it("should accept 'permanent' in CHECK constraint", () => {
      const instinct: Instinct = {
        id: randomUUID(),
        name: "Permanent Test",
        type: "error_fix",
        status: "permanent",
        confidence: 0.96,
        triggerPattern: "test",
        action: "fix",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 50, timesFailed: 2, successRate: 0.96 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };

      // Should not throw — 'permanent' must be in CHECK constraint
      expect(() => storage.createInstinct(instinct)).not.toThrow();

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.status).toBe("permanent");
    });

    it("should create instinct_lifecycle_log table with correct schema", () => {
      const entry = {
        instinctId: "instinct_test_123" as import("../types.ts").InstinctId,
        fromStatus: "active" as import("../types.ts").InstinctStatus,
        toStatus: "permanent" as import("../types.ts").InstinctStatus,
        reason: "High confidence after 30 observations",
        confidenceAtTransition: 0.96,
        bayesianAlpha: 28.5,
        bayesianBeta: 2.5,
        observationCount: 30,
        timestamp: Date.now(),
      };

      // Should not throw — lifecycle_log table must exist
      storage.writeLifecycleLog(entry);

      const logs = storage.getLifecycleLogs({ instinctId: entry.instinctId });
      expect(logs).toHaveLength(1);
      expect(logs[0]?.fromStatus).toBe("active");
      expect(logs[0]?.toStatus).toBe("permanent");
      expect(logs[0]?.reason).toBe("High confidence after 30 observations");
      expect(logs[0]?.confidenceAtTransition).toBe(0.96);
      expect(logs[0]?.bayesianAlpha).toBe(28.5);
      expect(logs[0]?.bayesianBeta).toBe(2.5);
      expect(logs[0]?.observationCount).toBe(30);
    });

    it("should create instinct_weekly_counters table with correct schema", () => {
      // Increment a counter
      storage.incrementWeeklyCounter("promoted");
      storage.incrementWeeklyCounter("promoted");
      storage.incrementWeeklyCounter("deprecated");

      const counters = storage.getWeeklyCounters(1);
      expect(counters.length).toBeGreaterThan(0);

      // Find this week's promoted count
      const promoted = counters.find(c => c.eventType === "promoted");
      expect(promoted).toBeDefined();
      expect(promoted?.count).toBe(2);

      const deprecated = counters.find(c => c.eventType === "deprecated");
      expect(deprecated).toBeDefined();
      expect(deprecated?.count).toBe(1);
    });

    it("should write and read lifecycle log entries", () => {
      const entries = [
        {
          instinctId: "instinct_a" as import("../types.ts").InstinctId,
          fromStatus: "proposed" as import("../types.ts").InstinctStatus,
          toStatus: "active" as import("../types.ts").InstinctStatus,
          reason: "Reached active threshold",
          confidenceAtTransition: 0.72,
          bayesianAlpha: 8.0,
          bayesianBeta: 3.0,
          observationCount: 10,
          timestamp: Date.now() - 1000,
        },
        {
          instinctId: "instinct_a" as import("../types.ts").InstinctId,
          fromStatus: "active" as import("../types.ts").InstinctStatus,
          toStatus: "permanent" as import("../types.ts").InstinctStatus,
          reason: "Promoted after 25 observations",
          confidenceAtTransition: 0.95,
          bayesianAlpha: 24.0,
          bayesianBeta: 2.0,
          observationCount: 25,
          timestamp: Date.now(),
        },
      ];

      for (const entry of entries) {
        storage.writeLifecycleLog(entry);
      }

      const logs = storage.getLifecycleLogs({ instinctId: "instinct_a" as import("../types.ts").InstinctId });
      expect(logs).toHaveLength(2);
    });

    it("should increment and query weekly counters", () => {
      storage.incrementWeeklyCounter("cooling_started");
      storage.incrementWeeklyCounter("cooling_started");
      storage.incrementWeeklyCounter("cooling_recovered");

      const counters = storage.getWeeklyCounters(4);
      const coolingStarted = counters.find(c => c.eventType === "cooling_started");
      expect(coolingStarted?.count).toBe(2);
    });

    it("should preserve existing instincts during CHECK constraint migration", () => {
      // Create instincts with all existing statuses
      const statuses = ["proposed", "active", "deprecated", "evolved"] as const;
      const instincts: Instinct[] = statuses.map(status => ({
        id: `instinct_${status}_${randomUUID()}` as import("../types.ts").InstinctId,
        name: `${status} instinct`,
        type: "error_fix" as const,
        status,
        confidence: 0.5,
        triggerPattern: "test",
        action: "fix",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 3, timesFailed: 1, successRate: 0.75 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      }));

      for (const instinct of instincts) {
        storage.createInstinct(instinct);
      }

      // Verify all instincts survive after re-initialization
      storage.close();
      storage = new LearningStorage(dbPath);
      storage.initialize();

      for (const instinct of instincts) {
        const retrieved = storage.getInstinct(instinct.id);
        expect(retrieved).not.toBeNull();
        expect(retrieved?.status).toBe(instinct.status);
        expect(retrieved?.name).toBe(instinct.name);
      }
    });
  });

  describe("Phase 9 -- tool_chain type and getTrajectories", () => {
    it("should accept type='tool_chain' in createInstinct (CHECK constraint)", () => {
      const instinct: Instinct = {
        id: `instinct_chain_${randomUUID()}` as import("../types.ts").InstinctId,
        name: "Chain Instinct",
        type: "tool_chain",
        status: "proposed",
        confidence: 0.7,
        triggerPattern: "file_read->file_write",
        action: JSON.stringify({ toolSequence: ["file_read", "file_write"], parameterMappings: [], successRate: 0.9, occurrences: 5 }),
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };

      expect(() => storage.createInstinct(instinct)).not.toThrow();
      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.type).toBe("tool_chain");
    });

    it("should filter instincts by type='tool_chain'", () => {
      // Create a tool_chain instinct and an error_fix instinct
      const chainInstinct: Instinct = {
        id: `instinct_chain_${randomUUID()}` as import("../types.ts").InstinctId,
        name: "Chain Test",
        type: "tool_chain",
        status: "active",
        confidence: 0.85,
        triggerPattern: "grep->file_edit",
        action: "{}",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 3, timesFailed: 0, successRate: 1.0 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };
      const errorInstinct: Instinct = {
        id: `instinct_err_${randomUUID()}` as import("../types.ts").InstinctId,
        name: "Error Test",
        type: "error_fix",
        status: "active",
        confidence: 0.8,
        triggerPattern: "CS0246",
        action: "fix",
        contextConditions: [],
        stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
        createdAt: Date.now(),
        updatedAt: Date.now(),
      };
      storage.createInstinct(chainInstinct);
      storage.createInstinct(errorInstinct);

      const chains = storage.getInstincts({ type: "tool_chain" });
      expect(chains).toHaveLength(1);
      expect(chains[0]?.type).toBe("tool_chain");
      expect(chains[0]?.id).toBe(chainInstinct.id);
    });

    it("should return trajectories filtered by since timestamp", () => {
      const now = Date.now();
      const older: Trajectory = {
        id: `traj_old_${randomUUID()}` as import("../types.ts").TrajectoryId,
        sessionId: "session-1" as import("../../types/index.ts").SessionId,
        taskDescription: "Old task",
        steps: [],
        outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 100, completionRate: 1.0 },
        appliedInstinctIds: [],
        createdAt: (now - 10000) as import("../../types/index.ts").TimestampMs,
        processed: false,
      };
      const newer: Trajectory = {
        id: `traj_new_${randomUUID()}` as import("../types.ts").TrajectoryId,
        sessionId: "session-2" as import("../../types/index.ts").SessionId,
        taskDescription: "New task",
        steps: [],
        outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 200, completionRate: 1.0 },
        appliedInstinctIds: [],
        createdAt: now as import("../../types/index.ts").TimestampMs,
        processed: false,
      };
      storage.createTrajectoryImmediate(older);
      storage.createTrajectoryImmediate(newer);

      const results = storage.getTrajectories({ since: now - 5000 });
      expect(results).toHaveLength(1);
      expect(results[0]?.id).toBe(newer.id);
    });

    it("should return trajectories limited by count", () => {
      const now = Date.now();
      for (let i = 0; i < 5; i++) {
        const t: Trajectory = {
          id: `traj_limit_${i}_${randomUUID()}` as import("../types.ts").TrajectoryId,
          sessionId: "session-1" as import("../../types/index.ts").SessionId,
          taskDescription: `Task ${i}`,
          steps: [],
          outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 100, completionRate: 1.0 },
          appliedInstinctIds: [],
          createdAt: (now + i) as import("../../types/index.ts").TimestampMs,
          processed: false,
        };
        storage.createTrajectoryImmediate(t);
      }

      const results = storage.getTrajectories({ limit: 3 });
      expect(results).toHaveLength(3);
    });

    it("should return trajectories combining since and limit", () => {
      const now = Date.now();
      for (let i = 0; i < 5; i++) {
        const t: Trajectory = {
          id: `traj_combo_${i}_${randomUUID()}` as import("../types.ts").TrajectoryId,
          sessionId: "session-1" as import("../../types/index.ts").SessionId,
          taskDescription: `Combo ${i}`,
          steps: [],
          outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 100, completionRate: 1.0 },
          appliedInstinctIds: [],
          createdAt: (now + i * 1000) as import("../../types/index.ts").TimestampMs,
          processed: false,
        };
        storage.createTrajectoryImmediate(t);
      }

      // Get only the last 2 trajectories created after now + 2000
      const results = storage.getTrajectories({ since: now + 2000, limit: 2 });
      expect(results.length).toBeLessThanOrEqual(2);
      for (const r of results) {
        expect(r.createdAt).toBeGreaterThanOrEqual(now + 2000);
      }
    });

    it("should return all trajectories ordered by created_at DESC when no options", () => {
      const now = Date.now();
      const ids: string[] = [];
      for (let i = 0; i < 3; i++) {
        const id = `traj_all_${i}_${randomUUID()}`;
        ids.push(id);
        const t: Trajectory = {
          id: id as import("../types.ts").TrajectoryId,
          sessionId: "session-1" as import("../../types/index.ts").SessionId,
          taskDescription: `All ${i}`,
          steps: [],
          outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 100, completionRate: 1.0 },
          appliedInstinctIds: [],
          createdAt: (now + i * 1000) as import("../../types/index.ts").TimestampMs,
          processed: false,
        };
        storage.createTrajectoryImmediate(t);
      }

      const results = storage.getTrajectories({});
      expect(results).toHaveLength(3);
      // Should be DESC order -- newest first
      expect(results[0]?.createdAt).toBeGreaterThanOrEqual(results[1]?.createdAt ?? 0);
      expect(results[1]?.createdAt).toBeGreaterThanOrEqual(results[2]?.createdAt ?? 0);
    });
  });

  describe("Migrations", () => {
    it("preserves trajectory_instincts links while recreating instincts constraints", () => {
      const legacyPath = join(tempDir, "legacy-learning.db");
      const legacyDb = new Database(legacyPath);

      legacyDb.exec(`
        CREATE TABLE instincts (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization')),
          status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved')),
          confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
          trigger_pattern TEXT NOT NULL,
          action TEXT NOT NULL,
          context_conditions TEXT NOT NULL,
          stats TEXT NOT NULL,
          embedding TEXT,
          created_at INTEGER NOT NULL,
          updated_at INTEGER NOT NULL,
          evolved_to TEXT
        );

        CREATE TABLE trajectories (
          id TEXT PRIMARY KEY,
          session_id TEXT NOT NULL,
          task_description TEXT NOT NULL,
          steps TEXT NOT NULL,
          outcome TEXT NOT NULL,
          applied_instinct_ids TEXT NOT NULL,
          created_at INTEGER NOT NULL,
          processed INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE trajectory_instincts (
          trajectory_id TEXT NOT NULL,
          instinct_id TEXT NOT NULL,
          PRIMARY KEY (trajectory_id, instinct_id),
          FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE,
          FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
        ) WITHOUT ROWID;
      `);

      legacyDb.prepare(`
        INSERT INTO instincts (
          id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `).run(
        "instinct-1",
        "Legacy instinct",
        "error_fix",
        "active",
        0.7,
        "legacy",
        "fix",
        "[]",
        '{"timesSuggested":1,"timesApplied":1,"timesFailed":0,"successRate":1}',
        null,
        100,
        100,
        null,
      );

      legacyDb.prepare(`
        INSERT INTO trajectories (
          id, session_id, task_description, steps, outcome, applied_instinct_ids, created_at, processed
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
      `).run(
        "trajectory-1",
        "session-1",
        "Legacy task",
        "[]",
        '{"success":true,"totalSteps":0,"hadErrors":false,"errorCount":0,"durationMs":1}',
        '["instinct-1"]',
        100,
        0,
      );

      legacyDb.prepare(
        "INSERT INTO trajectory_instincts (trajectory_id, instinct_id) VALUES (?, ?)",
      ).run("trajectory-1", "instinct-1");
      legacyDb.close();

      const migratedStorage = new LearningStorage(legacyPath);
      migratedStorage.initialize();

      const migratedDb = migratedStorage.getDatabase()!;
      const link = migratedDb.prepare(
        "SELECT COUNT(*) AS count FROM trajectory_instincts WHERE trajectory_id = ? AND instinct_id = ?",
      ).get("trajectory-1", "instinct-1") as { count: number };

      expect(link.count).toBe(1);
      expect(migratedStorage.getTrajectory("trajectory-1")?.appliedInstinctIds).toEqual(["instinct-1"]);
      expect(migratedStorage.getInstinct("instinct-1")?.name).toBe("Legacy instinct");

      migratedStorage.close();
    });
  });

  describe("Learning Pipeline v2 Schema Migrations", () => {
    const createTestInstinct = (): import("../types.ts").Instinct => ({
      id: `instinct_${randomUUID()}` as import("../types.ts").InstinctId,
      name: "V2 Test Instinct",
      type: "error_fix",
      status: "proposed",
      confidence: 0.5,
      triggerPattern: "CS0246",
      action: "Add using directive",
      contextConditions: [{ type: "error_code", value: "CS0246", match: "include" }],
      stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0 },
      createdAt: Date.now(),
      updatedAt: Date.now(),
    });

    it("should have factor column defaults after instinct creation", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      const db = storage.getDatabase()!;
      const row = db.prepare("SELECT factor_recency, factor_consistency, factor_scope_breadth, factor_user_validation, factor_cross_session, trust_level, seed FROM instincts WHERE id = ?").get(instinct.id) as {
        factor_recency: number;
        factor_consistency: number;
        factor_scope_breadth: number;
        factor_user_validation: number;
        factor_cross_session: number;
        trust_level: string;
        seed: number;
      };

      expect(row.factor_recency).toBe(0.5);
      expect(row.factor_consistency).toBe(0.5);
      expect(row.factor_scope_breadth).toBe(0.0);
      expect(row.factor_user_validation).toBe(0.5);
      expect(row.factor_cross_session).toBe(0.0);
      expect(row.trust_level).toBe("new");
      expect(row.seed).toBe(0);
    });

    it("should round-trip factor fields through rowToInstinct", () => {
      const instinct: import("../types.ts").Instinct = {
        ...createTestInstinct(),
        factorRecency: 0.8,
        factorConsistency: 0.9,
        factorScopeBreadth: 0.3,
        factorUserValidation: 0.7,
        factorCrossSession: 0.4,
        trustLevel: "warn_enabled",
        seed: true,
      };
      storage.createInstinct(instinct);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved).not.toBeNull();
      expect(retrieved?.factorRecency).toBe(0.8);
      expect(retrieved?.factorConsistency).toBe(0.9);
      expect(retrieved?.factorScopeBreadth).toBe(0.3);
      expect(retrieved?.factorUserValidation).toBe(0.7);
      expect(retrieved?.factorCrossSession).toBe(0.4);
      expect(retrieved?.trustLevel).toBe("warn_enabled");
      expect(retrieved?.seed).toBe(true);
    });

    it("should accept new instinct types (error_pattern, workflow_pattern, user_teaching, seed)", () => {
      const types = ["error_pattern", "workflow_pattern", "user_teaching", "seed"] as const;
      for (const type of types) {
        const instinct = { ...createTestInstinct(), id: `instinct_${type}_${randomUUID()}` as import("../types.ts").InstinctId, type };
        expect(() => storage.createInstinct(instinct)).not.toThrow();
        const retrieved = storage.getInstinct(instinct.id);
        expect(retrieved?.type).toBe(type);
      }
    });

    it("should store and retrieve feedback records", () => {
      const feedbackId = randomUUID();
      storage.storeFeedback({
        id: feedbackId,
        type: "thumbs_up",
        userId: "user-123",
        instinctIds: JSON.stringify(["instinct_abc", "instinct_def"]),
        content: "Great suggestion!",
        scopeType: "project",
        source: "reaction",
        createdAt: Date.now(),
      });

      const results = storage.getFeedbackByInstinct("instinct_abc");
      expect(results).toHaveLength(1);
      expect(results[0]?.id).toBe(feedbackId);
      expect(results[0]?.type).toBe("thumbs_up");
      expect(results[0]?.userId).toBe("user-123");
      expect(results[0]?.content).toBe("Great suggestion!");
      expect(results[0]?.scopeType).toBe("project");
      expect(results[0]?.source).toBe("reaction");
    });

    it("should return empty array for feedback with no matching instinct", () => {
      const results = storage.getFeedbackByInstinct("non_existent_instinct");
      expect(results).toHaveLength(0);
    });

    it("should store and retrieve intervention log entries", () => {
      const entryId = randomUUID();
      storage.logIntervention({
        id: entryId,
        instinctId: "instinct_test",
        toolName: "dotnet_build",
        tier: "suggest",
        actionTaken: "Suggested fix for CS0246",
        userId: "user-456",
        createdAt: Date.now(),
      });

      const logs = storage.getInterventionLogs("instinct_test");
      expect(logs).toHaveLength(1);
      expect(logs[0]?.id).toBe(entryId);
      expect(logs[0]?.instinctId).toBe("instinct_test");
      expect(logs[0]?.toolName).toBe("dotnet_build");
      expect(logs[0]?.tier).toBe("suggest");
      expect(logs[0]?.actionTaken).toBe("Suggested fix for CS0246");
      expect(logs[0]?.userId).toBe("user-456");
    });

    it("should return all intervention logs when no instinctId filter", () => {
      storage.logIntervention({
        id: randomUUID(),
        instinctId: "instinct_a",
        toolName: "tool_1",
        tier: "passive",
        actionTaken: "action_1",
        createdAt: Date.now(),
      });
      storage.logIntervention({
        id: randomUUID(),
        instinctId: "instinct_b",
        toolName: "tool_2",
        tier: "warn",
        actionTaken: "action_2",
        createdAt: Date.now(),
      });

      const logs = storage.getInterventionLogs();
      expect(logs).toHaveLength(2);
    });

    // Regression (H9): session_hit dedup rows (keyed by session id) must NOT be
    // counted as distinct projects, or the instinct is falsely promoted to
    // universal scope.
    it("excludes session_hit dedup rows from getInstinctScopeCount", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);
      storage.addInstinctScope(instinct.id, "/proj/a");
      storage.addInstinctScope(instinct.id, "/proj/b");
      storage.incrementCrossSessionHitCount(instinct.id, "session-1");
      storage.incrementCrossSessionHitCount(instinct.id, "session-2");

      // Only the two real project scopes count, not the two session_hit markers.
      expect(storage.getInstinctScopeCount(instinct.id)).toBe(2);
    });

    it("should add and retrieve instinct scopes with v2 fields", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);
      storage.addInstinctScopeV2(instinct.id, "/project/a", "project", "user-1");
      storage.addInstinctScopeV2(instinct.id, "*", "global");

      const scopes = storage.getInstinctScopes(instinct.id);
      expect(scopes).toHaveLength(2);

      const projectScope = scopes.find(s => s.projectPath === "/project/a");
      expect(projectScope?.scopeType).toBe("project");
      expect(projectScope?.userId).toBe("user-1");

      const globalScope = scopes.find(s => s.projectPath === "*");
      expect(globalScope?.scopeType).toBe("global");
      expect(globalScope?.userId).toBeNull();
    });

    it("should count instincts correctly", () => {
      const count0 = storage.countInstincts();
      expect(count0).toBe(0);

      storage.createInstinct(createTestInstinct());
      storage.createInstinct(createTestInstinct());
      storage.createInstinct(createTestInstinct());

      expect(storage.countInstincts()).toBe(3);
    });

    it("should update instinct factor with valid factor name", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      storage.updateInstinctFactor(instinct.id, "factor_recency", 0.3);
      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved?.factorRecency).toBeCloseTo(0.8); // 0.5 (default) + 0.3 delta
    });

    it("should reject invalid factor names to prevent SQL injection", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);

      expect(() => storage.updateInstinctFactor(instinct.id, "name; DROP TABLE instincts;--", 0.5))
        .toThrow("Invalid factor");
      expect(() => storage.updateInstinctFactor(instinct.id, "confidence", 0.5))
        .toThrow("Invalid factor");
    });

    it("should delete lowest confidence instincts", () => {
      const low = { ...createTestInstinct(), confidence: 0.1, status: "proposed" as const };
      const mid = { ...createTestInstinct(), confidence: 0.5, status: "proposed" as const };
      const high = { ...createTestInstinct(), confidence: 0.9, status: "proposed" as const };
      storage.createInstinct(low);
      storage.createInstinct(mid);
      storage.createInstinct(high);

      storage.deleteLowestConfidenceInstincts("proposed", 1);

      expect(storage.countInstincts()).toBe(2);
      expect(storage.getInstinct(low.id)).toBeNull();
      expect(storage.getInstinct(mid.id)).not.toBeNull();
      expect(storage.getInstinct(high.id)).not.toBeNull();
    });

    it("should get instinct by trigger pattern", () => {
      const instinct = createTestInstinct();
      instinct.triggerPattern;
      storage.createInstinct(instinct);

      const found = storage.getInstinctByPattern("CS0246");
      expect(found).not.toBeNull();
      expect(found?.id).toBe(instinct.id);

      const notFound = storage.getInstinctByPattern("non_existent_pattern");
      expect(notFound).toBeNull();
    });

    it("should get instincts by scope", () => {
      const instinct = createTestInstinct();
      storage.createInstinct(instinct);
      storage.addInstinctScopeV2(instinct.id, "/my/project", "project", "user-1");

      const results = storage.getInstinctsByScope("project", "user-1", "/my/project");
      expect(results).toHaveLength(1);
      expect(results[0]?.id).toBe(instinct.id);

      const noResults = storage.getInstinctsByScope("global");
      expect(noResults).toHaveLength(0);
    });

    it("should preserve factor fields through updateInstinct", () => {
      const instinct: import("../types.ts").Instinct = {
        ...createTestInstinct(),
        factorRecency: 0.6,
        factorConsistency: 0.7,
        trustLevel: "suggest_only",
      };
      storage.createInstinct(instinct);

      const updated = {
        ...instinct,
        confidence: 0.8 as any,
        factorRecency: 0.9,
        trustLevel: "auto_enabled" as const,
      };
      storage.updateInstinct(updated);

      const retrieved = storage.getInstinct(instinct.id);
      expect(retrieved?.factorRecency).toBe(0.9);
      expect(retrieved?.factorConsistency).toBe(0.7);
      expect(retrieved?.trustLevel).toBe("auto_enabled");
    });
  });

  // ───────────────────────────────────────────────────────────────────────────
  // Security: secret sanitization on write paths
  // ───────────────────────────────────────────────────────────────────────────

  describe("secret sanitization (write paths)", () => {
    const leakedOpenAIKey = fakeKey("sk-proj-", "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234");

    it("redacts API keys from observation input/output/correction on immediate write", () => {
      const obs: Observation = {
        id: `obs_${randomUUID()}` as any,
        type: "tool_use",
        sessionId: "sess-sec-1" as any,
        toolName: "provider_chat",
        input: { prompt: `Use ${leakedOpenAIKey} for auth` } as any,
        output: `Response mentions ${leakedOpenAIKey} leaking again`,
        success: true,
        correction: `Do not pass ${leakedOpenAIKey} via prompt`,
        timestamp: Date.now() as any,
        processed: false,
      };
      storage.recordObservationImmediate(obs);

      const rows = storage.getDatabase()!
        .prepare("SELECT input, output, correction FROM observations WHERE id = ?")
        .get(obs.id) as { input: string; output: string; correction: string };

      expect(rows.input).not.toContain(leakedOpenAIKey);
      expect(rows.output).not.toContain(leakedOpenAIKey);
      expect(rows.correction).not.toContain(leakedOpenAIKey);
      expect(rows.output).toContain("[REDACTED");
    });

    it("redacts API keys from batched observations", () => {
      const obs: Observation = {
        id: `obs_${randomUUID()}` as any,
        type: "tool_use",
        sessionId: "sess-sec-2" as any,
        toolName: "provider_chat",
        input: { prompt: `Another leak: ${leakedOpenAIKey}` } as any,
        output: `raw ${leakedOpenAIKey} appears in output`,
        success: true,
        timestamp: Date.now() as any,
        processed: false,
      };
      storage.recordObservation(obs);
      storage.flush();

      const row = storage.getDatabase()!
        .prepare("SELECT input, output FROM observations WHERE id = ?")
        .get(obs.id) as { input: string; output: string };

      expect(row.input).not.toContain(leakedOpenAIKey);
      expect(row.output).not.toContain(leakedOpenAIKey);
    });

    it("redacts API keys from trajectory task description and steps", () => {
      const trajectory: Trajectory = {
        id: `traj_${randomUUID()}` as any,
        sessionId: "sess-sec-3" as any,
        taskDescription: `Build with key ${leakedOpenAIKey} leaked`,
        steps: [
          {
            stepNumber: 1,
            toolName: "provider_chat",
            input: { prompt: leakedOpenAIKey } as any,
            output: `fail: ${leakedOpenAIKey}`,
            isError: true,
            timestamp: Date.now(),
          },
        ],
        outcome: {
          success: false,
          totalSteps: 1,
          hadErrors: true,
          errorCount: 1,
          durationMs: 100,
          errorSummary: `provider rejected ${leakedOpenAIKey}`,
        } as any,
        appliedInstinctIds: [],
        createdAt: Date.now() as any,
        processed: false,
      };
      storage.createTrajectoryImmediate(trajectory);

      const row = storage.getDatabase()!
        .prepare("SELECT task_description, steps, outcome FROM trajectories WHERE id = ?")
        .get(trajectory.id) as { task_description: string; steps: string; outcome: string };

      expect(row.task_description).not.toContain(leakedOpenAIKey);
      expect(row.steps).not.toContain(leakedOpenAIKey);
      expect(row.outcome).not.toContain(leakedOpenAIKey);
      expect(row.task_description).toContain("[REDACTED");
    });

    it("redacts API keys from verdict feedback", () => {
      const trajectory: Trajectory = {
        id: `traj_${randomUUID()}` as any,
        sessionId: "sess-sec-4" as any,
        taskDescription: "clean task",
        steps: [],
        outcome: { success: true, totalSteps: 0, hadErrors: false, errorCount: 0, durationMs: 0 } as any,
        appliedInstinctIds: [],
        createdAt: Date.now() as any,
        processed: false,
      };
      storage.createTrajectoryImmediate(trajectory);

      storage.recordVerdict({
        id: `verdict_${randomUUID()}` as any,
        trajectoryId: trajectory.id,
        judgeType: "self",
        judgeId: "judge-sec",
        score: 0.5,
        dimensions: {} as any,
        feedback: `observed leaked key: ${leakedOpenAIKey}`,
        createdAt: Date.now() as any,
      } as any);

      const row = storage.getDatabase()!
        .prepare("SELECT feedback FROM verdicts WHERE trajectory_id = ?")
        .get(trajectory.id) as { feedback: string };

      expect(row.feedback).not.toContain(leakedOpenAIKey);
      expect(row.feedback).toContain("[REDACTED");
    });

    it("does not mutate non-sensitive IDs or sessionId fields", () => {
      const obs: Observation = {
        id: `obs_${randomUUID()}` as any,
        type: "tool_use",
        sessionId: "sess-keep-me" as any,
        toolName: "tool_a",
        input: { prompt: "safe prompt" } as any,
        output: "safe output",
        success: true,
        timestamp: Date.now() as any,
        processed: false,
      };
      storage.recordObservationImmediate(obs);

      const row = storage.getDatabase()!
        .prepare("SELECT id, session_id, tool_name FROM observations WHERE id = ?")
        .get(obs.id) as { id: string; session_id: string; tool_name: string };

      expect(row.id).toBe(obs.id);
      expect(row.session_id).toBe("sess-keep-me");
      expect(row.tool_name).toBe("tool_a");
    });
  });

  // SEC-3: sanitizeSecrets cut its output at 8192 chars and ran over the
  // serialized JSON, so large or secret-bearing rows could not be parsed back —
  // and the oldest such row made every later learning batch throw.
  describe("stored JSON round-trips through redaction (SEC-3)", () => {
    const bigOutput = "public class Player : MonoBehaviour { }\n".repeat(500); // ~20 KB

    const bigTrajectory = (): Trajectory => ({
      id: randomUUID() as any,
      sessionId: "session-big" as any,
      taskDescription: "Read a large file",
      steps: [
        { stepNumber: 1, toolName: "file_read", input: { path: "Assets/Player.cs" }, output: bigOutput, isError: false, timestamp: Date.now() } as any,
      ],
      outcome: { success: true, totalSteps: 1, hadErrors: false, errorCount: 0, durationMs: 10 } as any,
      appliedInstinctIds: [],
      createdAt: Date.now() as any,
      processed: false,
    });

    it("reads back a trajectory whose steps serialize past 8 KB, untruncated", () => {
      const trajectory = bigTrajectory();
      storage.createTrajectoryImmediate(trajectory);

      const unprocessed = storage.getUnprocessedTrajectories(10);
      expect(unprocessed).toHaveLength(1);
      expect((unprocessed[0]!.steps[0] as { output: string }).output).toBe(bigOutput);
      expect(storage.getTrajectory(trajectory.id)?.steps).toHaveLength(1);
    });

    it("keeps an observation input valid JSON when a value is redacted", () => {
      const obs: Observation = {
        id: `obs_${randomUUID()}` as any,
        type: "tool_use",
        sessionId: "sess-sec3" as any,
        toolName: "file_write",
        input: { token: "abcdefghijklmnopqrstuvwxyz", content: bigOutput } as any,
        success: true,
        timestamp: Date.now() as any,
        processed: false,
      };
      storage.recordObservationImmediate(obs);

      const [read] = storage.getUnprocessedObservations(10);
      const input = read?.input as Record<string, string>;
      expect(input.token).not.toBe("abcdefghijklmnopqrstuvwxyz");
      expect(input.token).toContain("REDACTED");
      expect(input.content).toBe(bigOutput);
    });

    it("quarantines an unreadable row instead of failing the batch on it forever", () => {
      const good = bigTrajectory();
      storage.createTrajectoryImmediate(good);
      // A row as older builds could leave it: JSON cut mid-string.
      storage.getDatabase()!
        .prepare(`INSERT INTO trajectories (id, session_id, task_description, steps, outcome, applied_instinct_ids, created_at, processed)
                  VALUES (?, ?, ?, ?, ?, ?, ?, 0)`)
        .run("traj-damaged", "session-big", "damaged", '[{"output":"cut\n... (truncated)', "{}", "[]", 1);

      const first = storage.getUnprocessedTrajectories(10);
      expect(first.map((t) => t.id)).toEqual([good.id]);
      expect(storage.getTrajectory("traj-damaged")).toBeNull();
      expect(storage.getTrajectories().map((t) => t.id)).toEqual([good.id]);

      storage.markTrajectoriesProcessed([good.id]);
      expect(storage.getUnprocessedTrajectories(10)).toEqual([]);
      // Kept on disk for inspection, just no longer in the batch.
      const kept = storage.getDatabase()!.prepare("SELECT processed FROM trajectories WHERE id = ?").get("traj-damaged") as { processed: number };
      expect(kept.processed).toBe(1);
    });

    it("quarantines an unreadable observation row", () => {
      storage.getDatabase()!
        .prepare(`INSERT INTO observations (id, type, session_id, tool_name, input, timestamp, processed)
                  VALUES (?, 'tool_use', 's', 'file_write', ?, ?, 0)`)
        .run("obs-damaged", '{"content":"cut', 1);
      expect(storage.getUnprocessedObservations(10)).toEqual([]);
      const kept = storage.getDatabase()!.prepare("SELECT processed FROM observations WHERE id = ?").get("obs-damaged") as { processed: number };
      expect(kept.processed).toBe(1);
    });
  });
});

// improvement on audit 04.6: 'quarantined' is a new instinct status, and the
// status column carries a CHECK constraint — an existing database has to be
// migrated to accept it, without losing a single row on the way.
describe("the status CHECK migration accepts 'quarantined' (improvement on audit 04.6)", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = mkdtempSync(join(tmpdir(), "learning-quarantine-migration-"));
  });

  afterEach(() => {
    rmSync(tempDir, { recursive: true, force: true });
  });

  it("migrates a database whose status CHECK predates 'quarantined', keeping its rows", () => {
    const dbPath = join(tempDir, "legacy.db");

    // 1. a current database, with one instinct in it
    const first = new LearningStorage(dbPath);
    first.initialize();
    const kept: Instinct = {
      id: "instinct_legacy" as Instinct["id"],
      name: "Legacy",
      type: "error_fix",
      status: "permanent",
      confidence: 0.97 as Instinct["confidence"],
      triggerPattern: "legacy trigger",
      action: "legacy action",
      contextConditions: [],
      stats: { timesSuggested: 9, timesApplied: 8, timesFailed: 1, successRate: 0.89, averageExecutionMs: 0 },
      createdAt: Date.now() as Instinct["createdAt"],
      updatedAt: Date.now() as Instinct["updatedAt"],
      sourceTrajectoryIds: [],
      tags: [],
    };
    first.createInstinct(kept, "/projects/legacy");
    first.close();

    // 2. rewind the table to the pre-quarantine CHECK, keeping every column and row
    const raw = new Database(dbPath);
    const createSql = (raw.prepare("SELECT sql FROM sqlite_master WHERE type='table' AND name='instincts'").get() as { sql: string }).sql;
    expect(createSql).toContain("'quarantined'");
    const legacySql = createSql
      .replace("CREATE TABLE instincts", "CREATE TABLE instincts_legacy")
      .replace(", 'quarantined'", "");
    raw.pragma("foreign_keys = OFF");
    raw.exec(legacySql);
    raw.exec("INSERT INTO instincts_legacy SELECT * FROM instincts");
    raw.exec("DROP TABLE instincts");
    raw.exec("ALTER TABLE instincts_legacy RENAME TO instincts");
    expect(() =>
      raw.prepare("UPDATE instincts SET status = 'quarantined' WHERE id = ?").run("instinct_legacy"),
    ).toThrow();
    raw.close();

    // 3. reopening migrates it
    const second = new LearningStorage(dbPath);
    second.initialize();
    const survivor = second.getInstinct("instinct_legacy");
    expect(survivor, "the migration dropped the existing rows").not.toBeNull();
    expect(survivor!.confidence).toBeCloseTo(0.97, 5);

    second.updateInstinct({ ...survivor!, status: "quarantined" });
    expect(second.getInstinct("instinct_legacy")!.status).toBe("quarantined");
    second.close();
  });
});
