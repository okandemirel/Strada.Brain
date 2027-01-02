// A symbol extractor that throws: the Unity vault warns and indexes the file without symbols,
// the Obsidian vault warns and fails the reindex.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { UnityProjectVault } from "../../../../src/vault/unity-project-vault.js";
import { ObsidianVault } from "../../../../src/vault/obsidian-vault.js";
import { getExtractorFor } from "../../../../src/vault/symbol-extractor/index.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";

const record = recorder("sb-goals W12-DATA1 failing extractor");
const top = mkdtempSync(join(tmpdir(), "w12-extract-"));
createLogger("warn", join(top, "log"));
getExtractorFor("markdown")!.extract = async () => { throw new Error("the parser gave up"); };
const embedding = { embed: async (texts: string[]) => texts.map(() => new Float32Array([1, 0])) };
let next = 0;
const vectorStore = { add: () => next++, remove: () => {}, search: () => [], clear: () => {} };

for (const kind of ["unity", "obsidian"] as const) {
  await record.caseAsync(kind, "reindex", { kind }, async () => {
    const root = mkdtempSync(join(top, `${kind}-`));
    const deps = { id: `${kind}:test`, rootPath: root, embedding, vectorStore } as any;
    const vault: any = kind === "unity"
      ? new UnityProjectVault(deps)
      : new ObsidianVault({ ...deps, obsidian: { apiUrl: "http://127.0.0.1:1", apiKey: "test" } });
    await vault.init();
    writeFileSync(join(root, "note.md"), "# Title\n\nSome words.\n");
    const before = getLogRingBuffer().length;
    let result: unknown;
    try {
      result = { ok: await vault.reindexFile("note.md") };
    } catch (e) {
      result = { threw: (e as Error).message };
    }
    const warnings = getLogRingBuffer().slice(before).map((e) => e.message);
    const files = vault.listFiles().map((f: { path: string }) => f.path);
    await vault.dispose();
    return { result, warnings, files };
  });
}
record.write();
rmSync(top, { recursive: true, force: true });
process.exit(0);
