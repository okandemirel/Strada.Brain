// Records worlds of extraction, storage and reading on the original: a source tree, then steps
// on the extractors, the knowledge store, the prompt generator and the schema provider. `$T`
// stands for the world's folder, `$NOW` for a time of the recording run.
import { spawnSync } from "node:child_process";
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
import { chmodSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import Database from "better-sqlite3";
import { createExtractor } from "../../../../src/intelligence/framework/framework-extractor-factory.js";
import { FrameworkKnowledgeStore, computeSnapshotFingerprint } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { FRAMEWORK_PACKAGE_CONFIGS } from "../../../../src/intelligence/framework/framework-package-configs.js";
import { FrameworkPromptGenerator } from "../../../../src/intelligence/framework/framework-prompt-generator.js";
import { FrameworkSchemaProvider } from "../../../../src/intelligence/framework/framework-schema-provider.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { put } from "./fake.js";
import { worlds } from "./trees.js";

const record = recorder("sb-codeintel/W3-CI2/world");
createLogger("error", join(tmpdir(), "w3ci2.log"));

// A git that answers from the tree: `.githash` is HEAD.
const bin = mkdtempSync(join(tmpdir(), "fake-"));
export const GIT = '#!/bin/sh\nif [ -f .githash ]; then cat .githash; else echo "fatal: not a git repository" >&2; exit 128; fi\n';
writeFileSync(join(bin, "git"), GIT);
chmodSync(join(bin, "git"), 0o755);
process.env.PATH = `${bin}${delimiter}${process.env.PATH}`;

const TABLES = ["framework_snapshots", "framework_metadata", "framework_source_metadata", "framework_live_source", "framework_project_source"];

function dump(path: string): unknown {
  const db = new Database(path);
  const schema = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE name LIKE 'framework%' OR name LIKE 'idx%' ORDER BY name").all();
  const rows = TABLES.map((t) => [t, db.prepare(`SELECT * FROM ${t} ORDER BY rowid`).all()]);
  db.close();
  return { schema, rows };
}

async function world(files: Record<string, string>, steps: unknown[][]): Promise<unknown[]> {
  const root = mkdtempSync(join(tmpdir(), "w-"));
  const real = realpathSync(root);
  const at = (p: string) => p.replaceAll("$T", root);
  for (const [path, content] of Object.entries(files)) {
    put(join(root, path), content);
  }
  // On Windows a root inside a text that is JSON has its `\` doubled.
  const spellings = [real, root].flatMap((r) => [r.replaceAll("\\", "\\\\"), r]);
  const masked = (v: string) => spellings.reduce((text, r) => text.replaceAll(r, "$T"), v);
  const mask = (v: unknown): unknown =>
    typeof v === "string" ? masked(v).replace(/"extractedAt":1[5-9]\d{11}/g, '"extractedAt":"$NOW"')
      : typeof v === "number" ? (v > 1.5e12 ? "$NOW" : v)
        : Array.isArray(v) ? v.map(mask)
          : v !== null && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [mask(k) as string, mask(x)]))
            : v;
  const dbPath = join(root, "db", "knowledge.db");
  const store = new FrameworkKnowledgeStore(dbPath);
  store.initialize();
  let snapshot: any;
  const seen: unknown[] = [];
  const binding = (projectId: string, paths: Record<string, string>) => ({ projectId, resolve: (p: string) => (paths[p] === undefined ? null : at(paths[p]!)) });
  for (const [op, ...a] of steps as [string, ...any[]][]) {
    try {
      const out = await (async (): Promise<unknown> => {
        switch (op) {
          case "extract": {
            const [pkg, dir, origin] = a;
            const extractor = await createExtractor(at(`$T/${dir}`), FRAMEWORK_PACKAGE_CONFIGS.get(pkg)!, origin);
            snapshot = await extractor.extract();
            return [snapshot.fileCount, snapshot.version, snapshot.gitHash];
          }
          case "stamp": snapshot.extractedAt = new Date(a[0]); return null;
          case "sql": { const db = new Database(dbPath); db.prepare(a[0]).run(...a[1]); db.close(); return null; }
          case "store": store.storeSnapshot(snapshot, a[0] ?? undefined); return computeSnapshotFingerprint(snapshot);
          case "latest": { const s = store.getLatestSnapshot(a[0], a[1] === null ? undefined : at(a[1])); return s && [computeSnapshotFingerprint(s), s.sourcePath, s.sourceOrigin, s.sourceLanguage, s.extractedAt.getTime()]; }
          case "project": { const s = store.getProjectSnapshot(a[0], binding(a[1], a[2])); return s && [computeSnapshotFingerprint(s), s.sourcePath, s.sourceOrigin]; }
          case "livePath": return store.getLiveSourcePath(a[0]) ?? null;
          case "meta": return store.getMetadata(a[0]);
          case "sourceMeta": return store.getSourceMetadata(a[0], at(a[1]));
          case "needs": return store.needsSync(a[0], a[1], a[2], a[3], a[4] === null ? undefined : at(a[4]));
          case "prune": store.pruneHistory(a[0]); return null;
          case "delete": return store.deleteSource(a[0], at(a[1]));
          case "close": store.close(); return null;
          case "open": { const other = new FrameworkKnowledgeStore(at(a[0])); try { other.initialize(); return null; } finally { other.close(); } }
          case "dump": return dump(dbPath);
          case "prompt": {
            const [maxChars, project] = a;
            const generator = new FrameworkPromptGenerator(store, { ...(maxChars === null ? {} : { maxChars }), ...(project ? { sourceBinding: binding(project[0], project[1]) } : {}) });
            return [generator.buildFrameworkKnowledgeSection(), generator.getLastTrim()];
          }
          case "schema": {
            const provider = new FrameworkSchemaProvider(store, a[0] ? binding(a[0][0], a[0][1]) : undefined);
            return [provider.getSystemBaseClasses(), provider.getBurstSystemVariants(), provider.getPatternBaseClasses(), provider.getComponentInterface(), provider.getNamespaces()];
          }
          default: throw new Error(`no op ${op}`);
        }
      })();
      seen.push(mask({ ok: out ?? null }));
    } catch (error) {
      const e = error as Error;
      seen.push(mask({ err: e.message }));
    }
  }
  store.close();
  rmSync(root, { recursive: true, force: true });
  return seen;
}

for (const { name, files, steps } of (globalThis as any).checkWorlds ?? worlds()) {
  await record.caseAsync(name, "world", { files, steps }, () => world(files, steps));
}
rmSync(bin, { recursive: true, force: true });
record.write();
