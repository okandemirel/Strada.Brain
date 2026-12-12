/**
 * A lease's publication updates the shared code index.
 *
 * One RAGPipeline serves every run of the process, and bootstrap fills it
 * from the real checkout. Since #138 a run in a lease indexes that checkout,
 * never its own copy. Nothing re-indexed when a lease published: the only
 * callers of indexProject/indexFile were bootstrap (at start) and rag_index.
 * So the code a worker published was missing from the root run's code_search,
 * and from later delegates', until the next start or a rag_index (measured
 * with this file's first case before the fix, board task #140). Board task
 * #141 measured the same after the two other bulk writers of the checkout,
 * an undo of published changes and the boot salvage of a crashed run's lease:
 * the undone code kept answering, and the salvaged code was not found.
 *
 * Real pieces: RAGPipeline over a FileVectorStore, WorkspaceLeaseManager
 * temp-copy leases, CodeSearchTool. A vocabulary embedder stands in for
 * Ollama, so a query lands on the bakery files it names.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { basename, join, sep } from "node:path";
import { tmpdir } from "node:os";
import { WorkspaceLeaseManager, type WorkspaceLease } from "./workspace-lease-manager.js";
import { checkoutCodeIndex, indexPublishedFiles } from "./lease-code-index.js";
import { applyUndo } from "./workspace-change-review.js";
import { CodeSearchTool } from "../tools/code-search.js";
import { FileWriteTool } from "../tools/file-write.js";
import { ComponentCreateTool } from "../tools/strada/component-create.js";
import { MediatorCreateTool } from "../tools/strada/mediator-create.js";
import { installCoreDeclaration } from "../tools/strada/core-declaration-fixture.js";
import { ModuleCreateTool } from "../tools/strada/module-create.js";
import { SystemCreateTool } from "../tools/strada/system-create.js";
import { FileEditTool } from "../tools/file-edit.js";
import { FileDeleteDirectoryTool, FileDeleteTool, FileRenameTool } from "../tools/file-manage.js";
import { RAGPipeline } from "../../rag/rag-pipeline.js";
import { FileVectorStore } from "../../rag/vector-store.js";
import type { IEmbeddingProvider } from "../../rag/rag.interface.js";
import { createToolContext } from "../../test-helpers.js";
import { BackgroundExecutor } from "../../tasks/background-executor.js";

const warnings = vi.hoisted(() => [] as Array<{ message: string; meta: unknown }>);
const infos = vi.hoisted(() => [] as Array<{ message: string; meta: unknown }>);
vi.mock("../../utils/logger.js", () => {
  const log = {
    info: vi.fn((message: string, meta?: unknown) => { infos.push({ message, meta }); }),
    warn: vi.fn((message: string, meta?: unknown) => { warnings.push({ message, meta }); }),
    error: vi.fn(),
    debug: vi.fn(),
  };
  return { getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] };
});

// An invented project: a bakery's kitchen.
const OVEN_REL = "Assets/Scripts/Kitchen/OvenRules.cs";
const MIXER_REL = "Assets/Scripts/Kitchen/DoughMixer.cs";
/** Written in a lease only. */
const PROOFER_REL = "Assets/Scripts/Kitchen/ProofingBox.cs";
/** A line only a lease's copy of DoughMixer.cs has. */
const LEASE_MARK = "LeaseOnlyFlourBlend";

const csClass = (name: string, body: string): string =>
  `namespace Bakery.Kitchen\n{\n    public static class ${name}\n    {\n${body}\n    }\n}\n`;
const OVEN = csClass("OvenRules", "        // How many loaves one oven tray holds.\n        public const int LoavesPerTray = 12;");
const MIXER = csClass("DoughMixer", "        // Grams of flour per batch of dough.\n        public const int FlourPerBatch = 900;");
const PROOFER = csClass("ProofingBox", "        // Minutes the dough rests to proof before the oven.\n        public const int ProofMinutes = 45;");

/** One dimension per domain word, so a query lands on the bakery files (no Ollama in CI). */
const VOCAB = ["oven", "loaves", "tray", "flour", "dough", "proof"];
let embedFails = false;
let failedEmbeds = 0;
const vocabEmbedder: IEmbeddingProvider = {
  name: "vocab",
  dimensions: VOCAB.length + 1,
  embed: async (texts: string[]) => {
    if (embedFails) {
      failedEmbeds++;
      throw new Error("embedding provider unreachable");
    }
    return {
      embeddings: texts.map((text) => [...VOCAB.map((word) => text.toLowerCase().split(word).length - 1), 0.1]),
      usage: { totalTokens: 0 },
    };
  },
};

function write(root: string, rel: string, body: string): void {
  mkdirSync(join(root, rel, ".."), { recursive: true });
  writeFileSync(join(root, rel), body);
}

/** git in `cwd`, with no GIT_* variable from a hook that may be running the tests. */
function git(cwd: string, ...args: string[]): void {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")));
  execFileSync("git", ["-c", "user.email=baker@example.invalid", "-c", "user.name=baker", ...args], { cwd, env, stdio: "ignore" });
}

const posix = (rel: string): string => rel.split(sep).join("/");

describe("a lease's publication updates the shared code index", () => {
  let tmpDir: string;
  let projectDir: string;
  let leaseRoot: string;
  let store: FileVectorStore;
  let rag: RAGPipeline;
  let leases: WorkspaceLeaseManager;

  beforeEach(async () => {
    embedFails = false;
    failedEmbeds = 0;
    warnings.length = 0;
    infos.length = 0;
    tmpDir = mkdtempSync(join(tmpdir(), "lease-code-index-"));
    projectDir = join(tmpDir, "bakery");
    leaseRoot = join(tmpDir, "leases");
    mkdirSync(leaseRoot);
    write(projectDir, OVEN_REL, OVEN);
    write(projectDir, MIXER_REL, MIXER);
    store = new FileVectorStore(join(tmpDir, "vectors"), vocabEmbedder.dimensions);
    rag = new RAGPipeline(vocabEmbedder, store, { useHNSW: false });
    await rag.initialize();
    // As bootstrap indexes it: the real checkout.
    await rag.indexProject(projectDir);
    leases = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot, preferGitWorktree: false, codeIndex: rag });
  }, 60_000);

  afterEach(async () => {
    await leases.dispose();
    await rag.shutdown();
    rmSync(tmpDir, { recursive: true, force: true });
  });

  const acquire = (): Promise<WorkspaceLease> => leases.acquireLease({ forceTempCopy: true });
  const indexedPaths = (): string[] => store.listIndexedFiles().map((file) => file.filePath).sort();
  const checkoutPaths = (...rels: string[]): string[] => rels.map((rel) => join(projectDir, rel)).sort();
  async function indexedText(): Promise<string> {
    const hits = await rag.search("oven loaves tray flour dough proof", { topK: 100, minScore: -1 });
    return hits.map((hit) => hit.chunk.content).join("\n");
  }
  const rootContext = () => createToolContext({ projectPath: projectDir, workingDirectory: projectDir });

  it("a .cs file a lease publishes is in the root run's code_search right after commit(), under the checkout's path", async () => {
    const lease = await acquire();
    write(lease.path, PROOFER_REL, PROOFER);
    write(lease.path, MIXER_REL, MIXER.replace("FlourPerBatch = 900", "FlourPerBatch = 1200"));

    const result = await lease.commit();
    expect(result.written.map(posix).sort()).toEqual([MIXER_REL, PROOFER_REL].sort());
    expect(result.failed).toEqual([]);

    // The root run, before anyone indexes anything by hand.
    const inRoot = await new CodeSearchTool(rag).execute({ query: "proof dough" }, rootContext());
    expect(inRoot.content).toContain(`### [CLASS] ${join(projectDir, PROOFER_REL)}:L`);
    expect(inRoot.content).not.toContain(leaseRoot);
    // Keyed exactly as bootstrap keys the checkout: no twin, no lease path.
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    // The edited file answers with what was published, not what the index held.
    const text = await indexedText();
    expect(text).toContain("FlourPerBatch = 1200");
    expect(text).not.toContain("FlourPerBatch = 900");

    await lease.release();
    expect(indexedPaths().filter((path) => !existsSync(path))).toEqual([]);
    expect(warnings).toEqual([]);
  }, 60_000);

  it("what a lease does not publish never enters the index: a conflict, a refused file, a lease released without commit", async () => {
    const lease = await acquire();
    // Changed in the checkout after the lease was taken: the lease's edit is a conflict.
    write(projectDir, MIXER_REL, MIXER.replace("FlourPerBatch = 900", "FlourPerBatch = 950"));
    write(lease.path, MIXER_REL, MIXER.replace("    }\n}", `        public const int ${LEASE_MARK} = 3;\n    }\n}`));
    // The campaign's acceptance checks are never published from a lease.
    write(lease.path, "Assets/StradaAcceptance/OvenChecks.cs", csClass("OvenChecks", "        public const int TrayChecks = 2;"));
    // …and one file that IS published, so the index update runs for this commit.
    write(lease.path, PROOFER_REL, PROOFER);

    const result = await lease.commit();
    expect(result.written.map(posix)).toEqual([PROOFER_REL]);
    expect(result.conflicts.map(posix).sort()).toEqual(["Assets/StradaAcceptance/OvenChecks.cs", MIXER_REL].sort());
    expect(result.refusedSystemOwned?.map(posix)).toEqual(["Assets/StradaAcceptance/OvenChecks.cs"]);
    await lease.release();

    // A second lease writes a file of its own and is released without a commit.
    const released = await acquire();
    write(released.path, "Assets/Scripts/Kitchen/FlourBin.cs", csClass("FlourBin", "        public const int FlourSacks = 6;"));
    await released.release();

    // Exactly the checkout's files plus the one published: no refused file,
    // no quarantined copy, nothing the released lease held.
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    const text = await indexedText();
    expect(text).not.toContain(LEASE_MARK);
    expect(text).not.toContain("FlourSacks");
    // DoughMixer.cs was not published by the lease: the index keeps the version it had.
    expect(text).toContain("FlourPerBatch = 900");
    expect(text).not.toContain("FlourPerBatch = 950");
    // The commit warns about the refused file itself; the index update has nothing to say.
    expect(warnings.map((w) => w.message)).toEqual(["Workspace commit refused writes into the system-owned acceptance folder"]);
  }, 60_000);

  it("a lease that publishes into another lease leaves the index alone; the outer lease's publication brings the file in", async () => {
    const outer = await acquire();
    const inner = await leases.acquireLease({ sourceRoot: outer.path, forceTempCopy: true });
    write(inner.path, PROOFER_REL, PROOFER);

    const innerResult = await inner.commit();
    expect(innerResult.written.map(posix)).toEqual([PROOFER_REL]);
    await inner.release();
    expect(existsSync(join(outer.path, PROOFER_REL))).toBe(true);
    // In the outer lease only: the checkout does not have it, so neither does the index.
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));

    const outerResult = await outer.commit();
    expect(outerResult.written.map(posix)).toEqual([PROOFER_REL]);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    await outer.release();
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a deletion the commit applied leaves the index; a deletion it left in place keeps the file indexed", async () => {
    // The system's own history makes DoughMixer.cs deletable; a person's later
    // commit to OvenRules.cs makes that one the user's.
    git(projectDir, "init", "-q");
    git(projectDir, "add", "-A");
    git(projectDir, "commit", "-qm", "campaign: Sprint 1 — kitchen setup");
    write(projectDir, OVEN_REL, OVEN.replace("LoavesPerTray = 12", "LoavesPerTray = 14"));
    git(projectDir, "commit", "-qam", "my own oven tweak");
    await rag.indexProject(projectDir);
    const lease = await acquire();
    rmSync(join(lease.path, MIXER_REL));
    rmSync(join(lease.path, OVEN_REL));

    const result = await lease.commit();
    expect(result.deleted.map((entry) => posix(entry.split(" — ")[0]!))).toEqual([MIXER_REL]);
    expect(result.removed.map(posix)).toEqual([OVEN_REL]);
    expect(existsSync(join(projectDir, MIXER_REL))).toBe(false);

    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL));
    await lease.release();
  }, 60_000);

  it("an index update that fails leaves the publication standing and says so in one warning", async () => {
    const lease = await acquire();
    const SECOND_REL = "Assets/Scripts/Kitchen/CoolingRack.cs";
    write(lease.path, PROOFER_REL, PROOFER);
    write(lease.path, SECOND_REL, csClass("CoolingRack", "        // Loaves cool on the rack after the oven.\n        public const int Slots = 8;"));
    embedFails = true;

    const result = await lease.commit();

    // Published: both files are in the project, and nothing reads as lost work.
    expect(result.written.map(posix).sort()).toEqual([SECOND_REL, PROOFER_REL].sort());
    expect(result.failed).toEqual([]);
    expect(result.conflicts).toEqual([]);
    expect(existsSync(join(projectDir, PROOFER_REL))).toBe(true);
    expect(existsSync(join(projectDir, SECOND_REL))).toBe(true);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    // The provider is asked once: the second file does not wait on it too.
    expect(failedEmbeds).toBe(1);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]!.message).toContain("code index");
    // Each file once, in the commit's own path form (native separators, as
    // `written` reports them), compared "/"-separated like every path here:
    // one failed on the provider, the other was not attempted.
    const { failures } = warnings[0]!.meta as { failures: string[] };
    const named = failures.map(posix);
    expect(named.map((entry) => entry.slice(0, entry.indexOf(": "))).sort()).toEqual([SECOND_REL, PROOFER_REL].sort());
    expect(named.filter((entry) => entry.endsWith(": embedding provider unreachable"))).toHaveLength(1);
    expect(named.filter((entry) => entry.endsWith(": not attempted after the failure above"))).toHaveLength(1);
    await lease.release();
  }, 60_000);

  it("an undo of a publication takes the index back with the checkout: the added file is gone, the changed one answers with its old content", async () => {
    const lease = await acquire();
    write(lease.path, PROOFER_REL, PROOFER);
    write(lease.path, MIXER_REL, MIXER.replace("FlourPerBatch = 900", "FlourPerBatch = 1200"));
    const published = await lease.commit();
    await lease.release();
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    const reviewId = published.changeReview?.id;
    expect(reviewId, "the publication recorded a change review").toBeDefined();

    // The dashboard's undo: it is handed the project and the review, nothing else.
    const undone = await applyUndo(projectDir, reviewId!);
    expect(undone.status).toBe("undone");
    expect(undone.deleted.map(posix)).toEqual([PROOFER_REL]);
    expect(undone.restored.map(posix)).toEqual([MIXER_REL]);
    expect(existsSync(join(projectDir, PROOFER_REL))).toBe(false);

    // The root run, right after the undo.
    const inRoot = await new CodeSearchTool(rag).execute({ query: "proof dough" }, rootContext());
    expect(inRoot.content).not.toContain(PROOFER_REL.split("/").pop()!);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    const text = await indexedText();
    expect(text).toContain("FlourPerBatch = 900");
    expect(text).not.toContain("FlourPerBatch = 1200");
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a crashed run's lease that the next start salvages is in code_search as soon as the salvage is over", async () => {
    const lease = await acquire();
    write(lease.path, PROOFER_REL, PROOFER);
    // The owner died without release(): its pid is gone. Salvage runs once per
    // lease root per process, so the orphan moves to a root this process has
    // never built a manager for, as a restart would find it.
    const ownerFile = join(lease.path, ".strada-lease-owner.json");
    writeFileSync(ownerFile, JSON.stringify({ ...JSON.parse(readFileSync(ownerFile, "utf8")), pid: 4194303 }));
    const claimFile = `${lease.path}.claim.json`;
    if (existsSync(claimFile)) writeFileSync(claimFile, JSON.stringify({ ...JSON.parse(readFileSync(claimFile, "utf8")), pid: 4194303 }));
    const restartRoot = join(tmpDir, "leases-after-restart");
    mkdirSync(restartRoot);
    const orphan = join(restartRoot, basename(lease.path));
    renameSync(lease.path, orphan);
    renameSync(`${lease.path}.seed.json`, `${orphan}.seed.json`);
    if (existsSync(claimFile)) renameSync(claimFile, `${orphan}.claim.json`);

    const restarted = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot: restartRoot, preferGitWorktree: false, codeIndex: rag });
    try {
      // A lease is seeded only after the salvage the constructor started is over.
      await (await restarted.acquireLease({ forceTempCopy: true })).release();
      expect(existsSync(orphan)).toBe(false);
      expect(readFileSync(join(projectDir, PROOFER_REL), "utf8")).toBe(PROOFER);

      const inRoot = await new CodeSearchTool(rag).execute({ query: "proof dough" }, rootContext());
      expect(inRoot.content).toContain(`### [CLASS] ${join(projectDir, PROOFER_REL)}:L`);
      expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    } finally {
      await restarted.dispose();
    }
  }, 60_000);

  it("a run's milestone branch merged into the checkout is in code_search as soon as the merge is over (board task #142)", async () => {
    // A run delivers on a branch of its own; integrateMilestoneBranches merges
    // it into the checkout with git. Measured before the fix: right after the
    // merge, the new file was not found and the changed one answered with its
    // old content, until the next full index.
    git(projectDir, "init", "-q", "-b", "main");
    // The executor's own `git merge` reads the repository's config, not this helper's -c.
    git(projectDir, "config", "user.email", "baker@example.invalid");
    git(projectDir, "config", "user.name", "baker");
    git(projectDir, "config", "core.autocrlf", "false");
    git(projectDir, "add", "-A");
    git(projectDir, "commit", "-qm", "kitchen");
    git(projectDir, "checkout", "-q", "-b", "milestone/proofing");
    write(projectDir, PROOFER_REL, PROOFER);
    write(projectDir, MIXER_REL, MIXER.replace("FlourPerBatch = 900", "FlourPerBatch = 1200"));
    rmSync(join(projectDir, OVEN_REL));
    git(projectDir, "add", "-A");
    git(projectDir, "commit", "-qm", "proofing box");
    git(projectDir, "checkout", "-q", "main");
    expect(existsSync(join(projectDir, PROOFER_REL))).toBe(false);

    const executor = new BackgroundExecutor({ orchestrator: {} as never, projectPath: projectDir });
    try {
      // The branch appeared during the run: the baseline taken before it was empty.
      await (executor as unknown as {
        integrateMilestoneBranches(task: unknown, baseline: ReadonlySet<string>): Promise<void>;
      }).integrateMilestoneBranches({ id: "task_142" }, new Set());
      expect(readFileSync(join(projectDir, PROOFER_REL), "utf8")).toBe(PROOFER);

      // The root run, right after the merge, before anyone indexes by hand.
      const inRoot = await new CodeSearchTool(rag).execute({ query: "proof dough" }, rootContext());
      expect(inRoot.content).toContain(`### [CLASS] ${join(projectDir, PROOFER_REL)}:L`);
      expect(indexedPaths()).toEqual(checkoutPaths(MIXER_REL, PROOFER_REL));
      const text = await indexedText();
      expect(text).toContain("FlourPerBatch = 1200");
      expect(text).not.toContain("FlourPerBatch = 900");
      expect(text).not.toContain("LoavesPerTray");
      expect(warnings).toEqual([]);
    } finally {
      await executor.shutdown();
    }
  }, 60_000);

  // Board task #144: a run that works in the checkout itself (no lease, e.g.
  // workspacePolicy "none", or a chat run) changes it with its own file tools.
  // Measured before the fix: right after file_write returned, code_search did
  // not find the new file, and an edited file answered with its old content,
  // until the next start or a rag_index.
  it("a run without a lease: what file_write writes is in code_search as soon as the tool returns, under the checkout's path", async () => {
    const COOLING_REL = "Assets/Scripts/Kitchen/CoolingRack.cs";
    const written = await new FileWriteTool().execute({ path: PROOFER_REL, content: PROOFER }, rootContext());
    expect(written.isError).toBeFalsy();
    // The real spelling of the checkout (macOS: /private/var for /var) keys no twin.
    const real = join(realpathSync(projectDir), COOLING_REL);
    const cooling = csClass("CoolingRack", "        // Loaves cool on the rack after the oven.\n        public const int Slots = 8;");
    expect((await new FileWriteTool().execute({ path: real, content: cooling }, rootContext())).isError).toBeFalsy();

    const inRoot = await new CodeSearchTool(rag).execute({ query: "proof dough" }, rootContext());
    expect(inRoot.content).toContain(`### [CLASS] ${join(projectDir, PROOFER_REL)}:L`);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL, COOLING_REL));
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a run without a lease: a file_edit answers with the new content as soon as the tool returns", async () => {
    const edited = await new FileEditTool().execute(
      { path: MIXER_REL, old_string: "FlourPerBatch = 900", new_string: "FlourPerBatch = 1200" },
      rootContext(),
    );
    expect(edited.isError).toBeFalsy();

    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    const text = await indexedText();
    expect(text).toContain("FlourPerBatch = 1200");
    expect(text).not.toContain("FlourPerBatch = 900");
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a run without a lease: file_rename moves a file in the index, file_delete and file_delete_directory take files out", async () => {
    const MOVED_REL = "Assets/Scripts/Bakery/DoughMixer.cs";
    const PANTRY_REL = "Assets/Scripts/Pantry";
    const renamed = await new FileRenameTool().execute({ old_path: MIXER_REL, new_path: MOVED_REL }, rootContext());
    expect(renamed.isError).toBeFalsy();
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MOVED_REL));

    const deleted = await new FileDeleteTool().execute({ path: OVEN_REL }, rootContext());
    expect(deleted.isError).toBeFalsy();
    expect(indexedPaths()).toEqual(checkoutPaths(MOVED_REL));

    write(projectDir, `${PANTRY_REL}/FlourBin.cs`, csClass("FlourBin", "        public const int FlourSacks = 6;"));
    write(projectDir, `${PANTRY_REL}/Shelves/DoughTubs.cs`, csClass("DoughTubs", "        public const int DoughTubs = 4;"));
    await rag.indexProject(projectDir);
    expect(indexedPaths()).toEqual(checkoutPaths(MOVED_REL, `${PANTRY_REL}/FlourBin.cs`, `${PANTRY_REL}/Shelves/DoughTubs.cs`));
    const removed = await new FileDeleteDirectoryTool().execute({ path: PANTRY_REL }, rootContext());
    expect(removed.isError).toBeFalsy();
    expect(indexedPaths()).toEqual(checkoutPaths(MOVED_REL));

    const inRoot = await new CodeSearchTool(rag).execute({ query: "oven loaves tray" }, rootContext());
    expect(inRoot.content).not.toContain("OvenRules.cs");
    expect(warnings).toEqual([]);
  }, 60_000);

  // Board task #145: the strada_create_* generators write .cs files with validatePath(write:true) too.
  async function generate(context: ReturnType<typeof rootContext>): Promise<string[]> {
    const comp = "Assets/Scripts/Kitchen/LoafComponent.cs";
    const med = "Assets/Scripts/Kitchen/LoafMediator.cs";
    const sys = "Assets/Scripts/Kitchen/LoafSystem.cs";
    const results = [
      await new ComponentCreateTool().execute({ name: "Loaf", path: comp, namespace: "Game.Kitchen", fields: [{ name: "Weight", type: "float" }] }, context),
      await new MediatorCreateTool().execute({ name: "Loaf", view_type: "LoafView", path: med, namespace: "Game.Kitchen" }, context),
      await new SystemCreateTool().execute({ name: "Loaf", path: sys, namespace: "Game.Kitchen", query_components: ["LoafComponent"] }, context),
      await new ModuleCreateTool().execute({ name: "Bake", include_system: true }, context),
    ];
    for (const r of results) expect(r.isError, r.content).toBeFalsy();
    const module = results[3]!.metadata?.["createdFiles"] as string[];
    return [comp, med, sys, ...module.filter((file) => file.endsWith(".cs"))];
  }

  it("a run without a lease: what the strada generators write is in the code index as soon as the tool returns, under the checkout's path", async () => {
    installCoreDeclaration(projectDir); // not indexed: the index was built before, and only touched files enter it
    const files = await generate(rootContext());
    expect(files.length).toBeGreaterThan(3);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, ...files));
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a run in a lease: what the strada generators write stays out of the index until the lease publishes", async () => {
    installCoreDeclaration(projectDir);
    const lease = await acquire();
    const inLease = createToolContext({ projectPath: lease.path, workingDirectory: lease.path, sourceProjectPath: projectDir });
    const files = await generate(inLease);
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    await lease.commit();
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, ...files));
    await lease.release();
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a run in a lease: its file tools leave the index alone, and the lease's publication brings the files in", async () => {
    const lease = await acquire();
    // As the orchestrator builds a leased run's tool context: its root is the lease, its project the checkout.
    const inLease = createToolContext({ projectPath: lease.path, workingDirectory: lease.path, sourceProjectPath: projectDir });
    expect((await new FileWriteTool().execute({ path: PROOFER_REL, content: PROOFER }, inLease)).isError).toBeFalsy();
    expect((await new FileEditTool().execute(
      { path: MIXER_REL, old_string: "FlourPerBatch = 900", new_string: "FlourPerBatch = 1200" },
      inLease,
    )).isError).toBeFalsy();

    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    expect(await indexedText()).toContain("FlourPerBatch = 900");

    const result = await lease.commit();
    // file_write gave the new asset its .meta; the index takes only the .cs.
    expect(result.written.map(posix).sort()).toEqual([MIXER_REL, PROOFER_REL, `${PROOFER_REL}.meta`].sort());
    expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL, PROOFER_REL));
    expect(await indexedText()).toContain("FlourPerBatch = 1200");
    await lease.release();
    expect(warnings).toEqual([]);
  }, 60_000);

  it("a manager with no code index publishes as before and touches no index", async () => {
    const plain = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot: join(tmpDir, "plain-leases"), preferGitWorktree: false });
    try {
      const lease = await plain.acquireLease({ forceTempCopy: true });
      write(lease.path, PROOFER_REL, PROOFER);
      const result = await lease.commit();
      expect(result.written.map(posix)).toEqual([PROOFER_REL]);
      await lease.release();
      expect(indexedPaths()).toEqual(checkoutPaths(OVEN_REL, MIXER_REL));
    } finally {
      await plain.dispose();
    }
  }, 60_000);
});

describe("indexPublishedFiles waits for the index only so long", () => {
  it("returns after its wait when the index does not answer, says so, and the update still finishes", async () => {
    warnings.length = 0;
    infos.length = 0;
    const tmp = mkdtempSync(join(tmpdir(), "lease-code-index-wait-"));
    try {
      const checkout = join(tmp, "bakery");
      write(checkout, PROOFER_REL, PROOFER);
      let answer: (chunks: number) => void = () => {};
      const stuck = {
        indexFile: vi.fn((_file: string, _content: string) => new Promise<number>((done) => { answer = done; })),
        removeFile: vi.fn(async (_file: string) => {}),
      };
      const published = {
        written: [PROOFER_REL], conflicts: [], removed: [], deleted: [], failed: [],
        conflictsQuarantinedUnder: null, quarantined: 0,
      };

      // A lease directory with no owner file: the target is the checkout itself.
      await indexPublishedFiles(stuck, join(tmp, "lease"), checkout, published, 20);

      expect(stuck.indexFile).toHaveBeenCalledWith(join(checkout, PROOFER_REL), PROOFER);
      expect(warnings.map((w) => w.message)).toEqual([
        "Code index update still running after a lease publication — the publication returns now, the update finishes on its own",
      ]);
      answer(1);
      await vi.waitFor(() => expect(infos.map((i) => i.message)).toContain("Code index updated from a lease publication"));
      expect(warnings).toHaveLength(1);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});

describe("the checkout's code index, for an undo", () => {
  it("is the one the checkout's live lease managers were given; disposing one leaves the other's", async () => {
    const tmp = mkdtempSync(join(tmpdir(), "lease-code-index-registry-"));
    try {
      const checkout = join(tmp, "bakery");
      mkdirSync(checkout);
      const index = { indexFile: vi.fn(async (_file: string, _content: string) => 1), removeFile: vi.fn(async (_file: string) => {}) };
      expect(checkoutCodeIndex(checkout)).toBeUndefined();
      // Bootstrap builds two: the runtime stage's and the agents stage's, both with its ragPipeline.
      const runtime = new WorkspaceLeaseManager({ projectRoot: checkout, leaseRoot: join(tmp, "runtime"), preferGitWorktree: false, codeIndex: index });
      const agents = new WorkspaceLeaseManager({ projectRoot: checkout, leaseRoot: join(tmp, "agents"), preferGitWorktree: false, codeIndex: index });
      expect(checkoutCodeIndex(`${checkout}${sep}.`)).toBe(index);

      await runtime.dispose();
      expect(checkoutCodeIndex(checkout), "the agents stage's manager still serves the checkout").toBe(index);
      await agents.dispose();
      expect(checkoutCodeIndex(checkout)).toBeUndefined();
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
