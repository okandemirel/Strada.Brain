// Records a knowledge database the original wrote, as hex, and what the original reads from it
// after reopening. No folder of the recording machine goes into the file.
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { FrameworkKnowledgeStore, computeSnapshotFingerprint } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { FrameworkPromptGenerator } from "../../../../src/intelligence/framework/framework-prompt-generator.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { live, snapshot } from "./snap.js";

const record = recorder("sb-codeintel/W3-CI2/nodedb");

const PACKAGES = ["core", "modules", "mcp"] as const;

for (let w = 0; w < 4; w++) {
  const root = mkdtempSync(join(tmpdir(), "n-"));
  const path = join(root, "k.db");
  const store = new FrameworkKnowledgeStore(path);
  store.initialize();
  for (let i = 0; i < 7; i++) {
    const pkg = PACKAGES[i % 3]!;
    const s = { ...snapshot(pkg), extractedAt: 1_000_000_000_000 + i * 1000, sourcePath: `/invented/${w}/${pkg}/${i % 2}`, sourceOrigin: i % 2 ? "git-clone" : "local" };
    store.storeSnapshot(live(s), i % 4 === 3 ? undefined : `/project/${i % 2}`);
  }
  store.close();
  const hex = readFileSync(path).toString("hex");

  const again = new FrameworkKnowledgeStore(path);
  again.initialize();
  const read = PACKAGES.map((pkg) => {
    const s = again.getLatestSnapshot(pkg);
    const bound = again.getProjectSnapshot(pkg, { projectId: "/project/1", resolve: () => `/invented/${w}/${pkg}/1` });
    const meta = again.getMetadata(pkg);
    return [
      s && [computeSnapshotFingerprint(s), s.sourcePath, s.sourceOrigin, s.extractedAt.getTime(), s.fileCount],
      bound && [computeSnapshotFingerprint(bound), bound.sourceOrigin],
      meta && [meta.lastSyncAt, meta.lastVersion, meta.lastGitHash, meta.lastContentHash, meta.syncCount],
      again.getLiveSourcePath(pkg) ?? null,
      s && again.needsSync(pkg, s.version, s.gitHash, computeSnapshotFingerprint(s), s.sourcePath),
    ];
  });
  const prompt = new FrameworkPromptGenerator(again).buildFrameworkKnowledgeSection();
  again.close();
  rmSync(root, { recursive: true, force: true });
  record.case(`database ${w}`, "nodedb", { hex }, () => ({ read, prompt }));
}
record.write();
