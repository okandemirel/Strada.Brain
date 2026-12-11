/**
 * A full index (indexProject) that runs while something else updates the index.
 *
 * Bootstrap starts indexProject in the background and does not wait for it,
 * while the same boot salvages a crashed run's leases into the checkout and
 * runs publish into it as soon as they finish. The walk knows only the files
 * its glob found when it started, and it reads each one before it embeds it,
 * so (before board task #141):
 *  - its deletion sweep dropped a file that was published after the glob;
 *  - its own update of a file, read before a newer version was published and
 *    indexed, landed over that newer version;
 *  - a file an undo removed while the walk was embedding it came back.
 *
 * Every case parks the walk inside the embedding of one file (a gate on that
 * file's text), makes the other update, then lets the walk go: the order is
 * set by the gate and turns of the event loop, never by a timer.
 *
 * Real pieces: RAGPipeline over a FileVectorStore and the C# chunker. A
 * vocabulary embedder stands in for Ollama.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { RAGPipeline } from "./rag-pipeline.js";
import { FileVectorStore } from "./vector-store.js";
import type { IEmbeddingProvider } from "./rag.interface.js";

vi.mock("../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log, getLogRingBuffer: () => [] };
});

// An invented project: a greenhouse.
const TRAY_REL = "Assets/Scripts/Greenhouse/SeedTray.cs";
const WATER_REL = "Assets/Scripts/Greenhouse/Watering.cs";
const COMPOST_REL = "Assets/Scripts/Greenhouse/CompostBin.cs";
const TRELLIS_REL = "Assets/Scripts/Greenhouse/Trellis.cs";

const csClass = (name: string, body: string): string =>
  `namespace Greenhouse\n{\n    public static class ${name}\n    {\n${body}\n    }\n}\n`;
const tray = (perShelf: number): string => csClass("SeedTray", `        // Seed trays on one shelf.\n        public const int TraysPerShelf = ${perShelf};`);
const water = (litres: number): string => csClass("Watering", `        // Litres of water each bed gets per day.\n        public const int LitresPerDay = ${litres};`);
const COMPOST = csClass("CompostBin", "        // Weeks the compost rests before it feeds a bed.\n        public const int CompostWeeks = 6;");
const TRELLIS = csClass("Trellis", "        // Vines one trellis holds.\n        public const int VinesPerTrellis = 4;");

/** One dimension per domain word, so a search lands on the greenhouse files. */
const VOCAB = ["seed", "tray", "water", "litre", "compost", "trellis", "vine"];

interface Gate {
  /** Resolves once the walk is waiting inside the gated embedding. */
  readonly entered: Promise<void>;
  release(): void;
}
let gate: { marker: string; enter: () => void; opened: Promise<void> } | undefined;

/** Hold the next embedding whose text contains `marker` until release(). */
function parkOn(marker: string): Gate {
  let enter = (): void => {};
  let release = (): void => {};
  const entered = new Promise<void>((done) => { enter = done; });
  const opened = new Promise<void>((done) => { release = done; });
  gate = { marker, enter, opened };
  return { entered, release };
}

const embedder: IEmbeddingProvider = {
  name: "vocab",
  dimensions: VOCAB.length + 1,
  embed: async (texts: string[]) => {
    const held = gate;
    if (held && texts.some((text) => text.includes(held.marker))) {
      gate = undefined;
      held.enter();
      await held.opened;
    }
    return {
      embeddings: texts.map((text) => [...VOCAB.map((word) => text.toLowerCase().split(word).length - 1), 0.1]),
      usage: { totalTokens: 0 },
    };
  },
};

/**
 * Give `update` the event loop until it settles, or for 50 turns if it is
 * waiting on something (no timer: setImmediate only). An update that does not
 * wait for the parked walk finishes here, before the walk goes on; one that
 * waits for it is still waiting when the gate opens.
 */
async function runUnlessWaiting(update: Promise<unknown>): Promise<void> {
  let settled = false;
  void update.then(() => { settled = true; }, () => { settled = true; });
  for (let turn = 0; turn < 50 && !settled; turn++) await new Promise<void>((next) => setImmediate(next));
}

describe("a full index that runs while the index is updated", () => {
  let tmp: string;
  let checkout: string;
  let store: FileVectorStore;
  let rag: RAGPipeline;

  const at = (rel: string): string => join(checkout, rel);
  function put(rel: string, body: string): void {
    mkdirSync(join(at(rel), ".."), { recursive: true });
    writeFileSync(at(rel), body);
  }
  const indexedPaths = (): string[] => store.listIndexedFiles().map((file) => file.filePath).sort();
  const paths = (...rels: string[]): string[] => rels.map(at).sort();
  async function indexedText(): Promise<string> {
    const hits = await rag.search("seed tray water litre compost trellis vine", { topK: 100, minScore: -1 });
    return hits.map((hit) => hit.chunk.content).join("\n");
  }

  beforeEach(async () => {
    gate = undefined;
    tmp = mkdtempSync(join(tmpdir(), "rag-concurrent-index-"));
    checkout = join(tmp, "greenhouse");
    put(TRAY_REL, tray(24));
    put(WATER_REL, water(3));
    store = new FileVectorStore(join(tmp, "vectors"), embedder.dimensions);
    rag = new RAGPipeline(embedder, store, { useHNSW: false });
    await rag.initialize();
  });

  afterEach(async () => {
    gate = undefined;
    await rag.shutdown();
    rmSync(tmp, { recursive: true, force: true });
  });

  it("a file indexed after the walk's glob stays after its sweep, while a file deleted before the walk is still dropped", async () => {
    put(COMPOST_REL, COMPOST);
    await rag.indexProject(checkout);
    expect(indexedPaths()).toEqual(paths(TRAY_REL, WATER_REL, COMPOST_REL));
    // Gone before the walk: the sweep must still drop it.
    rmSync(at(COMPOST_REL));
    // Changed, so the walk embeds it again, and parks there.
    put(TRAY_REL, tray(30));
    const parked = parkOn("TraysPerShelf = 30");

    const walk = rag.indexProject(checkout);
    await parked.entered;
    // Published while the walk runs, after its glob.
    put(TRELLIS_REL, TRELLIS);
    await rag.indexFile(at(TRELLIS_REL), TRELLIS);
    parked.release();
    await walk;

    expect(indexedPaths()).toEqual(paths(TRAY_REL, WATER_REL, TRELLIS_REL));
  });

  it("a file the index had, missing when the walk globbed and published back while it runs, stays", async () => {
    put(TRELLIS_REL, TRELLIS);
    await rag.indexProject(checkout);
    rmSync(at(TRELLIS_REL));
    put(TRAY_REL, tray(30));
    const parked = parkOn("TraysPerShelf = 30");

    const walk = rag.indexProject(checkout);
    await parked.entered;
    // Back with the bytes the index already holds: the update has nothing to embed.
    put(TRELLIS_REL, TRELLIS);
    await rag.indexFile(at(TRELLIS_REL), TRELLIS);
    parked.release();
    await walk;

    expect(indexedPaths()).toEqual(paths(TRAY_REL, WATER_REL, TRELLIS_REL));
  });

  it("the walk's update of a file, read before a newer version was indexed, never lands over it", async () => {
    await rag.indexProject(checkout);
    put(WATER_REL, water(4));
    const parked = parkOn("LitresPerDay = 4");

    const walk = rag.indexProject(checkout);
    // The walk has read LitresPerDay = 4 and is embedding it.
    await parked.entered;
    put(WATER_REL, water(6));
    const newer = rag.indexFile(at(WATER_REL), water(6));
    await runUnlessWaiting(newer);
    parked.release();
    await Promise.all([walk, newer]);

    const text = await indexedText();
    expect(text).toContain("LitresPerDay = 6");
    expect(text).not.toContain("LitresPerDay = 4");
  });

  it("a file removed from the index while the walk is embedding it does not come back", async () => {
    await rag.indexProject(checkout);
    put(WATER_REL, water(4));
    const parked = parkOn("LitresPerDay = 4");

    const walk = rag.indexProject(checkout);
    await parked.entered;
    // An undo removes the file the walk is embedding.
    rmSync(at(WATER_REL));
    const removal = rag.removeFile(at(WATER_REL));
    await runUnlessWaiting(removal);
    parked.release();
    await Promise.all([walk, removal]);

    expect(indexedPaths()).toEqual(paths(TRAY_REL));
    expect(await indexedText()).not.toContain("LitresPerDay");
  });
});
