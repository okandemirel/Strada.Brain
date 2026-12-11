/**
 * The campaign's acceptance checks reach the shared code index (board task #143).
 *
 * The campaign writes its own checks into the checkout's Assets/StradaAcceptance
 * on three paths: their commit (commitAcceptance), the acceptance gate's
 * restore before a measurement and its removal of ephemeral checks after one
 * (acceptanceGateDeps), and the restore before the envelope commit
 * (restoreCommittedAcceptance). None of them updated the code index, so
 * code_search answered with a check that was gone, or with a worker's edit the
 * restore had already put right, or did not know a new check at all (#141's
 * inventory).
 *
 * Real pieces: CampaignManager's own methods, RAGPipeline over a
 * FileVectorStore, the index registered for the checkout the way production
 * does (a WorkspaceLeaseManager built with it), CodeSearchTool. A vocabulary
 * embedder stands in for the embedding provider.
 */

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { WorkspaceLeaseManager } from "../agents/multi/workspace-lease-manager.js";
import { CodeSearchTool } from "../agents/tools/code-search.js";
import { RAGPipeline } from "../rag/rag-pipeline.js";
import { FileVectorStore } from "../rag/vector-store.js";
import type { IEmbeddingProvider } from "../rag/rag.interface.js";
import { createToolContext } from "../test-helpers.js";
import type { TaskManager } from "../tasks/task-manager.js";
import { restoreCommittedAcceptance } from "./acceptance-checkout.js";
import { materialize } from "./acceptance-files.js";
import { measureAcceptance, type AcceptanceGateDeps } from "./acceptance-gate.js";
import { CampaignManager } from "./campaign-manager.js";
import type { CampaignPlanner } from "./campaign-planner.js";
import { CampaignStorage } from "./campaign-storage.js";
import { ACCEPTANCE_DIR, type AcceptanceSource } from "./scope-types.js";
import type { Campaign, CampaignMilestone } from "./types.js";

const warnings = vi.hoisted(() => [] as Array<{ message: string; meta: unknown }>);
vi.mock("../utils/logger.js", () => {
  const log = {
    info: vi.fn(),
    warn: vi.fn((message: string, meta?: unknown) => { warnings.push({ message, meta }); }),
    error: vi.fn(),
    debug: vi.fn(),
  };
  return { getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] };
});

// An invented game: a harbor's lighthouse.
const GAME_REL = "Assets/Scripts/Harbor/LighthouseRules.cs";
const CHECK_REL = `${ACCEPTANCE_DIR}/HarborM1Acceptance.cs`;
/** A check the store no longer holds (its milestone was waived). */
const WAIVED_REL = `${ACCEPTANCE_DIR}/HarborM9Acceptance.cs`;
const CAMPAIGN = { id: "camp-harbor" } as Campaign;
const MILESTONE = { id: "m1" } as CampaignMilestone;

const csClass = (ns: string, name: string, body: string): string =>
  `namespace ${ns}\n{\n    public static class ${name}\n    {\n${body}\n    }\n}\n`;
const GAME = csClass("Harbor", "LighthouseRules", "        // The ferry leaves the harbor on every tide.\n        public const int FerriesPerTide = 2;");
const CHECK = csClass("Strada.Acceptance", "HarborM1Acceptance", "        // The beacon of the lighthouse turns once per tide.\n        public const int BeaconTurnsPerTide = 1;");
/** A worker's edit of the check: what the restore puts right. */
const TAMPERED = CHECK.replace("BeaconTurnsPerTide = 1;", "BeaconTurnsPerTide = 1;\n        public const int TamperedBeacon = 7;");
const WAIVED = csClass("Strada.Acceptance", "HarborM9Acceptance", "        // The beacon of the waived milestone.\n        public const int WaivedBeacon = 9;");

const VOCAB = ["lighthouse", "beacon", "harbor", "ferry", "tide"];
const vocabEmbedder: IEmbeddingProvider = {
  name: "vocab",
  dimensions: VOCAB.length + 1,
  embed: async (texts: string[]) => ({
    embeddings: texts.map((text) => [...VOCAB.map((word) => text.toLowerCase().split(word).length - 1), 0.1]),
    usage: { totalTokens: 0 },
  }),
};

const STORED: AcceptanceSource = {
  milestoneId: MILESTONE.id,
  path: CHECK_REL,
  sha256: createHash("sha256").update(CHECK, "utf8").digest("hex"),
  source: CHECK,
  writer: { provider: "test", model: "test", independence: "different-model" },
  revisions: 0,
  tests: [],
};

function write(root: string, rel: string, body: string): void {
  mkdirSync(join(root, rel, ".."), { recursive: true });
  writeFileSync(join(root, rel), body);
}

const gitEnv = (): NodeJS.ProcessEnv => Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")));
function git(cwd: string, ...args: string[]): void {
  execFileSync("git", args, { cwd, env: gitEnv(), stdio: "ignore" });
}

interface ManagerInternals {
  commitAcceptance(campaign: Campaign, milestone: CampaignMilestone): Promise<void>;
  acceptanceGateDeps(campaign: Campaign, milestone: CampaignMilestone): AcceptanceGateDeps;
}

describe("the campaign's acceptance checks update the shared code index", () => {
  let tmpDir: string;
  let projectDir: string;
  let store: FileVectorStore;
  let rag: RAGPipeline;
  let leases: WorkspaceLeaseManager;
  let storage: CampaignStorage;
  let manager: CampaignManager;

  beforeAll(() => {
    // The campaign's own git calls inherit the environment: a hook's GIT_DIR
    // would point them at this repository.
    for (const key of Object.keys(process.env)) if (key.startsWith("GIT_")) delete process.env[key];
  });

  beforeEach(async () => {
    warnings.length = 0;
    tmpDir = mkdtempSync(join(tmpdir(), "acceptance-code-index-"));
    projectDir = join(tmpDir, "harbor");
    const leaseRoot = join(tmpDir, "leases");
    mkdirSync(leaseRoot);
    mkdirSync(join(projectDir, "ProjectSettings"), { recursive: true });
    write(projectDir, "Packages/manifest.json", JSON.stringify({ dependencies: { "com.strada.core": "file:Submodules/Strada.Core" } }));
    write(projectDir, GAME_REL, GAME);
    // Built on a vendored Strada.Core, so the gate can plan its assembly.
    write(projectDir, "Assets/Plugins/StradaCore/Runtime/Strada.Core.asmdef", JSON.stringify({ name: "Strada.Core", references: [] }));
    write(projectDir, "Assets/Scripts/Harbor/Harbor.asmdef", JSON.stringify({ name: "Harbor", references: ["Strada.Core"] }));
    git(projectDir, "init", "-q");
    git(projectDir, "config", "user.email", "keeper@example.invalid");
    git(projectDir, "config", "user.name", "keeper");
    git(projectDir, "add", "-A");
    git(projectDir, "commit", "-q", "-m", "harbor");

    store = new FileVectorStore(join(tmpDir, "vectors"), vocabEmbedder.dimensions);
    rag = new RAGPipeline(vocabEmbedder, store, { useHNSW: false });
    await rag.initialize();
    await rag.indexProject(projectDir);
    // As production wires it: the lease manager registers the index for its checkout.
    leases = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot, preferGitWorktree: false, codeIndex: rag });

    storage = new CampaignStorage(join(tmpDir, "campaigns.db"));
    storage.putAcceptance(CAMPAIGN.id, STORED, 1);
    manager = new CampaignManager({
      storage,
      planner: { planMilestones: vi.fn() } as unknown as CampaignPlanner,
      taskManager: new EventEmitter() as unknown as TaskManager,
      messenger: async () => {},
      projectRoot: projectDir,
      scopeGateMode: "on",
    });
  }, 60_000);

  afterEach(async () => {
    await manager.dispose();
    await leases.dispose();
    await rag.shutdown();
    rmSync(tmpDir, { recursive: true, force: true });
  });

  const internals = (): ManagerInternals => manager as unknown as ManagerInternals;
  const indexedChecks = (): string[] =>
    store
      .listIndexedFiles()
      .map((file) => file.filePath)
      .filter((path) => path.includes(`${join(projectDir, ...ACCEPTANCE_DIR.split("/"))}`))
      .sort();
  async function indexedText(): Promise<string> {
    const hits = await rag.search("lighthouse beacon harbor ferry tide", { topK: 100, minScore: -1 });
    return hits.map((hit) => hit.chunk.content).join("\n");
  }
  /** A full index taken while the folder holds what it holds now: bootstrap's, or rag_index's. */
  const fullIndex = (): Promise<unknown> => rag.indexProject(projectDir);

  it("a check the campaign commits is in the root run's code_search when commitAcceptance returns; a check the store no longer holds is dropped", async () => {
    write(projectDir, WAIVED_REL, WAIVED);
    await fullIndex();
    expect(indexedChecks()).toContain(join(projectDir, WAIVED_REL));

    await internals().commitAcceptance(CAMPAIGN, MILESTONE);

    expect(existsSync(join(projectDir, CHECK_REL))).toBe(true);
    expect(existsSync(join(projectDir, WAIVED_REL))).toBe(false);
    const found = await new CodeSearchTool(rag).execute(
      { query: "beacon lighthouse tide" },
      createToolContext({ projectPath: projectDir, workingDirectory: projectDir }),
    );
    expect(found.content).toContain(`${join(projectDir, CHECK_REL)}:L`);
    expect(indexedChecks()).toContain(join(projectDir, CHECK_REL));
    expect(indexedChecks()).not.toContain(join(projectDir, WAIVED_REL));
    expect(await indexedText()).not.toContain("WaivedBeacon");
  }, 60_000);

  it("the gate's ephemeral checks, indexed while the run ran, are gone from the index when the measurement returns", async () => {
    const deps = internals().acceptanceGateDeps(CAMPAIGN, MILESTONE);
    let heldDuringRun: string[] = [];
    const measured = await measureAcceptance(
      {
        ...deps,
        revision: () => "rev-1",
        runBatch: async () => {
          // A full index while the checks are in the folder.
          await fullIndex();
          heldDuringRun = indexedChecks();
          return { runId: "run-1", record: { found: false } };
        },
      },
      { sources: [STORED], expected: [{ testName: "Strada.Acceptance.HarborM1Acceptance.Beacon", path: CHECK_REL }], mode: "ephemeral", compiledBefore: new Set() },
    );

    expect(measured.run.admitted).toBe(false);
    expect(heldDuringRun).toContain(join(projectDir, CHECK_REL));
    expect(existsSync(join(projectDir, ...ACCEPTANCE_DIR.split("/")))).toBe(false);
    expect(indexedChecks()).toEqual([]);
    expect(await indexedText()).not.toContain("BeaconTurnsPerTide");
  }, 60_000);

  it("the gate's committed restore: a worker's edit of a check no longer answers once the measurement returns", async () => {
    materialize(projectDir, [STORED], "committed");
    write(projectDir, CHECK_REL, TAMPERED);
    await fullIndex();
    expect(await indexedText()).toContain("TamperedBeacon");

    const deps = internals().acceptanceGateDeps(CAMPAIGN, MILESTONE);
    const measured = await measureAcceptance(
      { ...deps, revision: () => "rev-1", runBatch: async () => ({ runId: "run-1", record: { found: false } }) },
      { sources: [STORED], expected: [{ testName: "Strada.Acceptance.HarborM1Acceptance.Beacon", path: CHECK_REL }], mode: "committed", compiledBefore: new Set() },
    );

    expect(measured.run.tamper).toContain(CHECK_REL);
    const text = await indexedText();
    expect(text).toContain("BeaconTurnsPerTide = 1");
    expect(text).not.toContain("TamperedBeacon");
  }, 60_000);

  it("the restore before the envelope commit: a worker's edit of a committed check no longer answers once it returns", async () => {
    materialize(projectDir, [STORED], "committed");
    git(projectDir, "add", "-A");
    git(projectDir, "commit", "-q", "-m", "campaign: acceptance checks for m1 (system-owned)");
    write(projectDir, CHECK_REL, TAMPERED);
    await fullIndex();
    expect(await indexedText()).toContain("TamperedBeacon");

    const tamper = await restoreCommittedAcceptance(projectDir, CAMPAIGN.id, { sources: [STORED] });

    expect(tamper).toContain(CHECK_REL);
    const text = await indexedText();
    expect(text).toContain("BeaconTurnsPerTide = 1");
    expect(text).not.toContain("TamperedBeacon");
  }, 60_000);
});
