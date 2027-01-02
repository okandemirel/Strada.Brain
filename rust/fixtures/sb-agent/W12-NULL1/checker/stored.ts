// What the learning store keeps of a tool call whose arguments are no object, and what it reads
// back: the original's `LearningStorage`.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { LearningStorage } from "../../../../../src/learning/storage/learning-storage.js";

const rec = recorder("W12-NULL1-checker-stored");
const inputs: [string, unknown][] = [
  ["list", ["a", 1, { path: "x.cs" }]], ["empty list", []], ["text", "ls -la"], ["empty text", ""],
  ["zero", 0], ["number", 7], ["true", true], ["false", false], ["null", null], ["object", { command: "ls" }],
  ["lone surrogate", ["\ud800"]],
];
for (const [name, input] of inputs) {
  await rec.case(name, "stored", input, () => {
    const dir = mkdtempSync(join(tmpdir(), "stored-"));
    const path = join(dir, "learning.db");
    const store = new LearningStorage(path);
    store.initialize();
    store.recordObservationImmediate({
      id: "obs-1", type: "success", sessionId: "s", toolName: "shell_exec", input, output: "ran",
      success: true, timestamp: 1, processed: false,
    } as never);
    const back = store.getUnprocessedObservations(10).map((seen) => seen.input);
    store.close();
    const db = new Database(path, { readonly: true });
    const row = db.prepare("SELECT input FROM observations").get() as { input: unknown };
    db.close();
    rmSync(dir, { recursive: true });
    return { row: row.input, back };
  });
}
rec.write();
