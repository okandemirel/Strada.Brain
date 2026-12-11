/**
 * rag_index in a workspace lease, over the shared code index.
 *
 * One RAGPipeline serves every run of the process, and bootstrap fills it
 * from the real checkout. Measured 2026-12-11 (board task #138), with this
 * file's setup before the fix: a full rag_index in a lease left only lease
 * paths in the index (indexProject drops what its glob did not see, so every
 * checkout path went), a single-file rag_index added a lease-keyed twin of
 * the checkout's file, and after the lease was released the root run's
 * code_search named files that no longer existed.
 *
 * Real pieces: RAGPipeline over a FileVectorStore, a WorkspaceLeaseManager
 * temp-copy lease, RAGIndexTool and CodeSearchTool. The checkout and the
 * lease are made to differ (a file only the checkout has, a file only the
 * lease has, a line only the lease's copy has), so the index shows which
 * tree it was built from.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join, sep } from "node:path";
import { tmpdir } from "node:os";
import { WorkspaceLeaseManager, type WorkspaceLease } from "../multi/workspace-lease-manager.js";
import { RAGIndexTool } from "./rag-index.js";
import { CodeSearchTool } from "./code-search.js";
import { RAGPipeline } from "../../rag/rag-pipeline.js";
import { FileVectorStore } from "../../rag/vector-store.js";
import type { IEmbeddingProvider } from "../../rag/rag.interface.js";
import { createToolContext } from "../../test-helpers.js";

vi.mock("../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop, getLogRingBuffer: () => [] };
});

// An invented project: an orchard with bee hives.
const RULES_REL = "Assets/Scripts/Hives/HiveRules.cs";
const PRESS_REL = "Assets/Scripts/Production/HoneyPress.cs";
/** Published to the checkout after the lease was taken: only the checkout has it. */
const KEEPER_REL = "Assets/Scripts/Hives/BeeKeeper.cs";
/** Written in the lease only. */
const QUEEN_REL = "Assets/Scripts/Hives/QueenCell.cs";
/** A line only the lease's copy of HiveRules.cs has. */
const LEASE_MARK = "LeaseOnlyWaxLimit";

const csClass = (ns: string, name: string, body: string): string =>
  `namespace Orchard.${ns}\n{\n    public static class ${name}\n    {\n${body}\n    }\n}\n`;
const RULES = csClass("Hives", "HiveRules", "        // How many hives one plot may hold.\n        public const int MaxHivesPerPlot = 5;");
const PRESS = csClass("Production", "HoneyPress", "        // Units of nectar per jar of honey.\n        public const float NectarPerJar = 3.5f;");
const KEEPER = csClass("Hives", "BeeKeeper", "        // One keeper tends each hive plot.\n        public const int HivesPerKeeper = 4;");
const QUEEN = csClass("Hives", "QueenCell", "        // A hive raises one queen cell at a time.\n        public const int CellsPerHive = 1;");

/** One dimension per domain word, so a query lands on the hive files (no Ollama in CI). */
const VOCAB = ["hive", "plot", "nectar", "honey", "jar"];
const vocabEmbedder: IEmbeddingProvider = {
  name: "vocab",
  dimensions: VOCAB.length + 1,
  embed: async (texts: string[]) => ({
    embeddings: texts.map((text) => [...VOCAB.map((word) => text.toLowerCase().split(word).length - 1), 0.1]),
    usage: { totalTokens: 0 },
  }),
};

function write(root: string, rel: string, body: string): void {
  mkdirSync(join(root, rel, ".."), { recursive: true });
  writeFileSync(join(root, rel), body);
}

describe("rag_index in a workspace lease keeps the shared index on the checkout", () => {
  let tmpDir: string;
  let projectDir: string;
  let leaseRoot: string;
  let store: FileVectorStore;
  let rag: RAGPipeline;
  let leases: WorkspaceLeaseManager;
  let lease: WorkspaceLease;

  beforeEach(async () => {
    tmpDir = mkdtempSync(join(tmpdir(), "rag-index-lease-"));
    projectDir = join(tmpDir, "orchard");
    leaseRoot = join(tmpDir, "leases");
    mkdirSync(leaseRoot);
    write(projectDir, RULES_REL, RULES);
    write(projectDir, PRESS_REL, PRESS);
    store = new FileVectorStore(join(tmpDir, "vectors"), vocabEmbedder.dimensions);
    rag = new RAGPipeline(vocabEmbedder, store, { useHNSW: false });
    await rag.initialize();
    // As bootstrap indexes it: the real checkout.
    await rag.indexProject(projectDir);
    leases = new WorkspaceLeaseManager({ projectRoot: projectDir, leaseRoot, preferGitWorktree: false });
    lease = await leases.acquireLease({ forceTempCopy: true });
    write(projectDir, KEEPER_REL, KEEPER);
    write(lease.path, QUEEN_REL, QUEEN);
    write(lease.path, RULES_REL, RULES.replace("    }\n}", `        public const int ${LEASE_MARK} = 9;\n    }\n}`));
  }, 60_000);

  afterEach(async () => {
    await leases.dispose();
    await rag.shutdown();
    rmSync(tmpDir, { recursive: true, force: true });
  });

  const indexedPaths = (): string[] => store.listIndexedFiles().map((file) => file.filePath).sort();
  const checkoutPaths = (...rels: string[]): string[] => rels.map((rel) => join(projectDir, rel)).sort();
  const underLease = (path: string): boolean => path.startsWith(leaseRoot + sep);
  async function indexedText(): Promise<string> {
    const hits = await rag.search("hive plot nectar honey jar", { topK: 100, minScore: -1 });
    return hits.map((hit) => hit.chunk.content).join("\n");
  }
  const leaseContext = () => createToolContext({ projectPath: lease.path, workingDirectory: lease.path });
  const rootContext = () => createToolContext({ projectPath: projectDir, workingDirectory: projectDir });

  it("a full rag_index in a lease indexes the checkout it was copied from, and code_search maps those paths into the lease", async () => {
    const result = await new RAGIndexTool(rag).execute({}, leaseContext());

    expect(result.isError).toBeUndefined();
    expect(result.content).toMatch(/^Indexed project: 3 file\(s\)/);
    expect(result.content).toContain("indexed from the project this workspace lease was copied from");
    // A lease's publication updates the index (#140): the report says when its edits are searchable.
    expect(result.content).toContain("become searchable when the lease publishes them into that project, which updates the index");
    // The checkout's files, BeeKeeper.cs included (the lease never had it); not the lease's.
    expect(indexedPaths()).toEqual(checkoutPaths(RULES_REL, PRESS_REL, KEEPER_REL));
    expect(indexedPaths().filter(underLease)).toEqual([]);
    expect(await indexedText()).not.toContain(LEASE_MARK);

    // The lease is shown its own relative path (#132's mapping), the root the checkout's.
    const inLease = await new CodeSearchTool(rag).execute({ query: "hive plot" }, leaseContext());
    expect(inLease.content).toContain(`### [CLASS] ${RULES_REL}:L`);
    expect(inLease.content).not.toContain(leaseRoot);
    const inRoot = await new CodeSearchTool(rag).execute({ query: "hive plot" }, rootContext());
    expect(inRoot.content).toContain(`### [CLASS] ${join(projectDir, RULES_REL)}:L`);
    expect(inRoot.content).not.toContain(leaseRoot);

    // Once the lease is gone, every file the index names still exists.
    await lease.release();
    expect(indexedPaths().filter((path) => !existsSync(path))).toEqual([]);
  }, 60_000);

  it("a single-file rag_index in a lease indexes the checkout's copy under the checkout's path, in any spelling of the path", async () => {
    // The checkout's file changed after the lease was taken (another run published it).
    write(projectDir, RULES_REL, RULES.replace("MaxHivesPerPlot = 5", "MaxHivesPerPlot = 6"));
    const tool = new RAGIndexTool(rag);

    for (const spelling of [RULES_REL, join(lease.path, RULES_REL), join(projectDir, RULES_REL)]) {
      const result = await tool.execute({ file_path: spelling }, leaseContext());
      expect(result.isError).toBeUndefined();
      expect(result.content).toContain("indexed from the project this workspace lease was copied from");
      expect(indexedPaths()).toEqual(checkoutPaths(RULES_REL, PRESS_REL));
    }
    const text = await indexedText();
    expect(text).toContain("MaxHivesPerPlot = 6");
    expect(text).not.toContain(LEASE_MARK);
  }, 60_000);

  it("a file only the lease has is not indexed, and the tool says why", async () => {
    const result = await new RAGIndexTool(rag).execute({ file_path: QUEEN_REL }, leaseContext());

    expect(result.isError).toBeUndefined();
    expect(result.content).toContain(`Not indexed: ${QUEEN_REL} is in this workspace lease but not yet in the project it was copied from`);
    expect(result.content).toContain("become searchable when the lease publishes them into that project, which updates the index");
    expect(indexedPaths()).toEqual(checkoutPaths(RULES_REL, PRESS_REL));
  }, 60_000);

  it("a run rooted in the checkout (no lease) indexes it and reports as before", async () => {
    const tool = new RAGIndexTool(rag);

    const full = await tool.execute({}, rootContext());
    expect(full.isError).toBeUndefined();
    expect(full.content).toMatch(/^Indexed project: 3 file\(s\) \(1 changed\), \d+ chunk\(s\) in \d+\.\ds$/);
    expect(indexedPaths()).toEqual(checkoutPaths(RULES_REL, PRESS_REL, KEEPER_REL));

    write(projectDir, PRESS_REL, PRESS.replace("3.5f", "4.0f"));
    const single = await tool.execute({ file_path: PRESS_REL }, rootContext());
    expect(single.content).toMatch(new RegExp(`^Indexed \\d+ chunk\\(s\\) from ${PRESS_REL}$`));
    expect(indexedPaths()).toEqual(checkoutPaths(RULES_REL, PRESS_REL, KEEPER_REL));
    expect(await indexedText()).toContain("4.0f");
  }, 60_000);
});
