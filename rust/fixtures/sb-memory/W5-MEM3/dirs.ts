// Writes `dirs/node`: a store directory as the original leaves it, a file backend's two files and
// the markers of a migration that had one failure and of a clean one. `dirs/port` is the same
// written by the port (`w5_mem3_replay::writes_the_port_directory`, run with SB_WRITE_DIRS=1).
// record.ts and the replay start worlds from both.
//
//   node --import tsx rust/fixtures/sb-memory/W5-MEM3/dirs.ts
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createLogger } from "../../../../src/utils/logger.js";
import { FileMemoryManager } from "../../../../src/memory/file-memory-manager.js";
import { MemoryMigrator } from "../../../../src/memory/unified/migration.js";

createLogger("error", join(mkdtempSync(join(tmpdir(), "sb-dirs-")), "dirs.log"));
const work = mkdtempSync(join(tmpdir(), "sb-dirs-"));
const out = fileURLToPath(new URL("./dirs/node/", import.meta.url));

const memory = new FileMemoryManager(work);
await memory.initialize();
await memory.storeConversation("chat-a" as any, "harbor lantern kettle", { userId: "u-1", tags: ["delta"], importance: "high", turnNumber: 2 });
await memory.storeConversation("chat-b" as any, "garnet juniper cargo");
await memory.cacheAnalysis(
  { modules: [], systems: [{ name: "Move", filePath: "Move.cs", namespace: "G", baseClass: "SystemBase", lineNumber: 9 }], components: [], services: [], mediators: [], controllers: [], events: [], dependencies: [], asmdefs: [], prefabs: [], scenes: [], csFileCount: 3, analyzedFileCount: 3, skippedFiles: [], analyzedAt: new Date(4_100_000_000_000) } as any,
  "/p/one",
);
await memory.shutdown();

// One entry fails the first run, which leaves `migration-progress.json`; the second is clean.
let fail = true;
const target: any = {
  storeEntry: async (entry: any) => (fail && entry.content.includes("garnet") ? { kind: "err", error: new Error("down") } : { kind: "ok", value: {} }),
};
const config = { sourcePath: work, targetMemory: target, tierAssignment: "all-persistent" } as any;
await new MemoryMigrator(config).migrate();
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
for (const name of ["memory.json", "analysis.json", "migration-progress.json"]) cpSync(join(work, name), join(out, name));
fail = false;
await new MemoryMigrator(config).migrate();
writeFileSync(join(out, "migration-complete.json"), readFileSync(join(work, "migration-complete.json")));
rmSync(work, { recursive: true, force: true });
