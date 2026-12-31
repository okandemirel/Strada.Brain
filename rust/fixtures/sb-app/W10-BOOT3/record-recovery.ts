// Records what the task stage's start-up recovery leaves of the tasks a restart found, on an
// invented task database. No Unity, no network.
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { initializeTaskRuntimeStage } from "../../../../src/core/bootstrap-stages/stage-runtime.js";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";

createLogger("error", join(tmpdir(), "record.log"));
const record = recorder("sb-app/boot3-recovery");

interface Seed {
  id: string;
  status: string;
  origin: string | null;
  parent: string | null;
  error: string | null;
  /** Milliseconds before now. */
  age: number;
}

const task = (id: string, status: string, more: Partial<Seed> = {}): Seed => ({
  id,
  status,
  origin: null,
  parent: null,
  error: null,
  age: 1000,
  ...more,
});

const worlds: [string, Seed[]][] = [
  ["nothing was left", []],
  ["a running and a waiting task", [task("t1", "executing"), task("t2", "pending"), task("t3", "completed")]],
  ["a daemon task", [task("d1", "executing", { origin: "daemon" })]],
  ["a paused task a later one finished", [task("p1", "paused", { age: 5000 }), task("p2", "completed", { parent: "p1" })]],
  ["a paused task nobody continued", [task("p3", "paused", { error: "waiting" })]],
];

const INSERT =
  "INSERT INTO tasks (id, chat_id, channel_type, title, status, prompt, error, origin, parent_id, created_at, updated_at) " +
  "VALUES (?, 'chat-1', 'invented', 'An invented task', ?, 'do it', ?, ?, ?, ?, ?)";

for (const [label, seeds] of worlds) {
  await record.caseAsync(`recovery: ${label}`, "recovery", { seeds }, async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "boot3-recovery-")));
    const memory = join(root, "memory");
    mkdirSync(join(root, "Assets"), { recursive: true });
    mkdirSync(memory);
    const path = join(memory, "tasks.db");
    const storage = new TaskStorage(path);
    storage.initialize();
    storage.close();
    const seeder = new Database(path);
    const now = Date.now();
    for (const s of seeds) {
      seeder.prepare(INSERT).run(s.id, s.status, s.error, s.origin, s.parent, now - s.age, now - s.age);
    }
    seeder.close();

    const lines: string[] = [];
    const say = (level: string) => (message: string) => lines.push(`${level} ${message}`);
    const logger = { info: say("info"), warn: say("warn"), error: say("error"), debug: say("debug") } as never;
    // The recovery's own lines go to the process logger.
    const { getLogger } = await import("../../../../src/utils/logger.js");
    const process_ = getLogger() as unknown as Record<string, (message: string) => unknown>;
    for (const level of ["info", "warn"]) process_[level] = say(level) as never;

    const result = await initializeTaskRuntimeStage(
      {
        daemonMode: false,
        config: {
          unityProjectPath: root,
          memory: { enabled: true, dbPath: memory },
          tasks: { concurrencyLimit: 1, messageBurstWindowMs: 0, messageBurstMaxMessages: 1 },
          autoUpdate: { enabled: false },
          streamingEnabled: true,
          autonomousDefaultEnabled: false,
          autonomousDefaultHours: 1,
          interaction: {},
          language: "en",
        } as never,
        logger,
        orchestrator: { setTaskManager() {}, setCommandGate() {} } as never,
        providerManager: {
          getProvider: () => ({ name: "invented-chain" }),
          listExecutionCandidates: () => [],
          getProviderByName: () => ({ name: "invented" }),
        } as never,
        channel: { name: "invented", sendMarkdown: async () => {} } as never,
        dmPolicy: {} as never,
        soulLoader: {} as never,
        activityRegistry: { getActiveChatIds: () => [] } as never,
        startupNotices: [],
      },
      {
        createBackgroundExecutor: () =>
          ({ setTaskManager() {}, setCampaignDesignDocs() {}, setWorkspaceCommittedListener() {} }) as never,
        createCommandHandler: () =>
          ({ setProviderRouter() {}, setProjectPath() {}, setCampaignManager() {}, setRealTreeGuardian() {}, commandGate() {} }) as never,
        createMessageRouter: () => ({ setCampaignManager() {} }) as never,
        createProgressReporter: (() => ({})) as never,
      },
    );
    result.realTreeGuardian?.stop();
    await result.campaignManager?.dispose();

    const reader = new Database(path, { readonly: true });
    const rows = reader.prepare("SELECT id, status, error FROM tasks ORDER BY id").all();
    reader.close();
    rmSync(root, { recursive: true, force: true });
    return { rows, lines: lines.filter((l) => /recover|Recover|retired|Prun/.test(l)) };
  });
}
record.write(process.argv[2]!);
process.exit(0);
