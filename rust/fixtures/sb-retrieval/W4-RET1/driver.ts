// The original's two stores on a folder the Rust tests also use.
//   driver.ts <hnsw-native|hnsw-exact|flat> <write|read> <store dir> <input.json> <output.json>
import { readFileSync, writeFileSync } from "node:fs";
import { createLogger } from "../../../../src/utils/logger.js";
import { FileVectorStore } from "../../../../src/rag/vector-store.js";
import {
  HNSWVectorStore,
  _simulateMissingHnswForTests,
} from "../../../../src/rag/hnsw/hnsw-vector-store.js";

const [kind, op, dir, input, output] = process.argv.slice(2) as [string, string, string, string, string];
const { entries, query, config } = JSON.parse(readFileSync(input, "utf8"));
createLogger("error", `${output}.log`);
if (kind === "hnsw-exact") _simulateMissingHnswForTests(true);
const store: any =
  kind === "flat"
    ? new FileVectorStore(dir, config.dimensions)
    : new HNSWVectorStore(dir, { ...config, allowExactFallback: kind === "hnsw-exact" });
await store.initialize();
if (op === "write") {
  await store.upsert(entries);
  await store.remove(["c3"]);
}
const result = {
  count: store.count(),
  files: store.listIndexedFiles().map((f: any) => [f.filePath, f.fileContentHash ?? null]),
  hits: (await store.search(query, 8)).map((h: any) => [h.id, h.score, h.chunk.content]),
};
await store.shutdown();
writeFileSync(output, JSON.stringify(result));
