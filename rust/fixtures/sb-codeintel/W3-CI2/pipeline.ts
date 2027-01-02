// Records the sync pipeline of the original: boot, on demand, watch events and drops, with the
// reports, what was logged and what the store holds.
import { spawnSync } from "node:child_process";
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { FrameworkKnowledgeStore } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { FrameworkSyncPipeline, isFrameworkWatchIgnored } from "../../../../src/intelligence/framework/framework-sync-pipeline.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { disk, fakeGit, write } from "./fake.js";

const record = recorder("sb-codeintel/W3-CI2/pipeline");
createLogger("debug", join(tmpdir(), "w3ci2p.log"));
fakeGit();

const cls = (name: string, base = "SystemBase") => `namespace Strada.Core.ECS { public class ${name} : ${base} {} }\n`;
const core = (dir: string) => ({ [`${dir}/package.json`]: '{"version":"1.0.0"}', [`${dir}/Runtime/A.cs`]: cls("Alpha"), [`${dir}/.githash`]: "aaaaaaaaaaaaaaaaaaaa\n" });
const modules = (dir: string) => ({ [`${dir}/M.cs`]: cls("Mod", "ModuleConfig") });
const mcp = (dir: string) => ({ [`${dir}/src/tools/t.ts`]: 'export class T {}\nconst d = { name: "t", description: "d" };' });
const repos = { ...core("repos/Strada.Core"), ...modules("repos/Strada.Modules"), ...mcp("repos/Strada.MCP") };
const all = { ...core("core"), ...modules("modules"), ...mcp("mcp") };
const PATHS = { core: "$T/core", modules: "$T/modules", mcp: "$T/mcp" };
const NONE = { core: null, modules: null, mcp: null };

type World = { name: string; files: Record<string, string>; deps: Record<string, string | null>; config?: Record<string, unknown>; noGit?: boolean; steps: unknown[][] };
const DAY = 86_400_000;
const worlds: World[] = [
  { name: "boot twice, edit, boot", files: all, deps: PATHS, steps: [["boot"], ["dump"], ["boot"], ["write", "core/Runtime/B.cs", cls("Beta")], ["boot"], ["write", "core/Runtime/A.cs", cls("Alpha", "JobSystemBase")], ["remove", "core/Runtime/B.cs"], ["boot"], ["dump"]] },
  { name: "nothing available", files: {}, deps: NONE, steps: [["boot"], ["sync", "core"], ["sync", "other"], ["dump"]] },
  { name: "a source that does not extract", files: { "file": "x", ...modules("modules") }, deps: { core: "$T/absent", modules: "$T/modules", mcp: "$T/file" }, steps: [["boot"], ["dump"]] },
  { name: "sync, drop and listeners", files: all, deps: PATHS, steps: [["listen", "a"], ["listen", "boom"], ["listen", "b"], ["sync", "core"], ["write", "core/Runtime/B.cs", cls("Beta")], ["sync", "core"], ["sync", "mcp"], ["unlisten", "a"], ["remove", "core"], ["sync", "core"], ["sync", "core"], ["dump"]] },
  { name: "events and flushes", files: all, deps: PATHS, config: { watchDebounceMs: 100000 }, steps: [["event", "$T/core/Runtime/A.cs"], ["event", "$T/elsewhere/x.cs"], ["event", "$T/core/Runtime/A.cs"], ["event", "$T/mcp/src/tools/t.ts"], ["flush"], ["flush"], ["event", "$T/modules/M.cs"], ["remove", "modules"], ["flush"], ["stop"], ["dump"]] },
  { name: "a flush from the debounce", files: all, deps: PATHS, config: { watchDebounceMs: 5 }, steps: [["event", "$T/core/Runtime/A.cs"], ["event", "$T/core/Runtime/A.cs"], ["sleep", 80], ["event", "$T/mcp/a.ts"], ["sleep", 80], ["stop"], ["dump"]] },
  { name: "a flush that fails", files: { ...all }, deps: PATHS, config: { watchDebounceMs: 100000 }, steps: [["write", "plain", "x"], ["depend", "core", "$T/plain"], ["event", "$T/plain"], ["flush"], ["stop"]] },
  { name: "no debounce to stop", files: all, deps: PATHS, config: { watchEnabled: false }, steps: [["watch"], ["stop"], ["stop"]] },
  { name: "nothing to watch", files: {}, deps: NONE, steps: [["watch"], ["stop"]] },
  { name: "fallback clones", files: repos, deps: NONE, config: { gitFallbackEnabled: true }, steps: [["boot"], ["dump"], ["boot"], ["age", "cache/core", 2 * DAY], ["write", "repos/Strada.Core/Runtime/C.cs", cls("Gamma")], ["boot"], ["age", "cache/modules", 2 * DAY], ["remove", "repos/Strada.Modules"], ["boot"], ["age", "cache/mcp", DAY / 2], ["boot"], ["dump"]] },
  { name: "offline fallback", files: {}, deps: NONE, config: { gitFallbackEnabled: true }, steps: [["boot"], ["dump"]] },
  { name: "a clone that becomes the install", files: { ...repos, ...core("core") }, deps: NONE, config: { gitFallbackEnabled: true }, steps: [["boot"], ["depend", "core", "$T/cache/core"], ["boot"], ["dump"], ["depend", "core", null], ["boot"], ["dump"]] },
  { name: "two sources of one package", files: { ...all, ...core("core2") }, deps: PATHS, steps: [["boot"], ["depend", "core", "$T/core2"], ["boot"], ["write", "core2/Runtime/Z.cs", cls("Zed")], ["boot"], ["depend", "core", "$T/core"], ["boot"], ["dump"]] },
  { name: "more history than kept", files: core("core"), deps: { ...NONE, core: "$T/core" }, steps: [...Array.from({ length: 7 }, (_, i) => [["write", `core/Runtime/N${i}.cs`, cls(`N${i}`)], ["boot"]]).flat(), ["dump"]] },
];

const TABLES = ["framework_snapshots", "framework_metadata", "framework_source_metadata", "framework_live_source", "framework_project_source"];

async function world(w: World): Promise<unknown[]> {
  const root = mkdtempSync(join(tmpdir(), "w-"));
  const real = realpathSync(root);
  const at = (p: string | null) => (p === null ? null : p.replaceAll("$T", real));
  write(real, w.files);
  mkdirSync(join(real, "project"));
  process.env.FAKE_GIT_REPOS = join(real, "repos");
  const path = process.env.PATH;
  if (w.noGit) process.env.PATH = join(real, "nothing");
  // On Windows a root inside a text that is JSON has its `\` doubled.
  const spellings = [real, root].flatMap((r) => [r.replaceAll("\\", "\\\\"), r]);
  const masked = (v: string) => spellings.reduce((text, r) => text.replaceAll(r, "$T"), v);
  const mask = (v: unknown): unknown =>
    typeof v === "string" ? masked(v).replace(/\.clone-\d+-\d+/g, ".clone-N").replace(/"(extractedAt)":1[5-9]\d{11}/g, '"$1":"$$NOW"').replace(/fingerprint [0-9a-f]{12}/g, "fingerprint F")
      : typeof v === "number" ? (v > 1.5e12 ? "$NOW" : v)
        : v instanceof Date ? "$NOW"
          : Array.isArray(v) ? v.map(mask)
            : v !== null && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [mask(k) as string, k === "last_content_hash" || k === "content_fingerprint" || k === "validatedAt" ? (x === null ? null : k === "validatedAt" ? "$NOW" : x) : mask(x)]))
              : v;
  const dbPath = join(real, "knowledge.db");
  const store = new FrameworkKnowledgeStore(dbPath);
  store.initialize();
  const deps: any = { coreInstalled: false, modulesInstalled: false, mcpInstalled: false, corePath: at(w.deps.core!), modulesPath: at(w.deps.modules!), mcpPath: at(w.deps.mcp!), warnings: [] };
  const config: any = { bootSync: true, watchEnabled: true, watchDebounceMs: 100000, gitFallbackEnabled: false, gitCacheDir: join(real, "cache"), gitCacheMaxAgeMs: DAY, maxDriftScore: 100, ...w.config };
  let pipeline = new FrameworkSyncPipeline(store, config, deps, join(real, "project"));
  const heard: unknown[] = [];
  const listeners = new Map<string, () => void>();
  let logged = getLogRingBuffer().length;
  const seen: unknown[] = [];
  for (const [op, ...a] of w.steps as [string, ...any[]][]) {
    let out: unknown;
    try {
      if (disk(real, op, a)) out = null;
      else if (op === "boot") out = (await pipeline.bootSync()).reports;
      else if (op === "sync") out = await pipeline.syncPackage(a[0]);
      else if (op === "watch") out = (await pipeline.startWatcher()) ?? null;
      else if (op === "event") out = pipeline.handleWatchEvent(at(a[0])!) ?? null;
      else if (op === "flush") out = (await pipeline.flushPendingSync()) ?? null;
      else if (op === "stop") out = (await pipeline.stop()) ?? null;
      else if (op === "sleep") out = await new Promise((done) => setTimeout(() => done(null), a[0]));
      else if (op === "depend") {
        // A later boot of the program: a new pipeline over what the scan found then.
        await pipeline.stop();
        out = deps[`${a[0]}Path`] = at(a[1]);
        pipeline = new FrameworkSyncPipeline(store, config, deps, join(real, "project"));
      }
      else if (op === "listen") {
        listeners.set(a[0], pipeline.onSnapshotStored((pkg) => {
          heard.push([a[0], pkg]);
          if (a[0] === "boom") throw new Error(`no ${pkg}`);
        }));
        out = null;
      } else if (op === "unlisten") out = listeners.get(a[0])!() ?? null;
      else if (op === "dump") {
        const db = new Database(dbPath);
        out = TABLES.map((t) => [t, db.prepare(`SELECT * FROM ${t} ORDER BY rowid`).all()]);
        db.close();
      } else throw new Error(`no op ${op}`);
    } catch (error) {
      out = { err: (error as Error).message };
    }
    const binding = pipeline.getSourceBinding();
    const entry = {
      out: out ?? null,
      log: getLogRingBuffer().slice(logged).map((e) => [e.level, e.message]),
      heard: heard.splice(0),
      paths: ["core", "modules", "mcp"].map((p) => binding.resolve(p as any)),
    };
    logged = getLogRingBuffer().length;
    seen.push(mask(JSON.parse(JSON.stringify(entry))));
  }
  await pipeline.stop();
  store.close();
  process.env.PATH = path;
  rmSync(root, { recursive: true, force: true });
  return seen;
}

for (const w of (globalThis as any).checkWorlds ?? worlds) {
  await record.caseAsync(w.name, "world", { files: w.files, deps: w.deps, config: w.config ?? {}, ...(w.noGit ? { noGit: true } : {}), steps: w.steps }, () => world(w));
}
record.case("watch ignores", "ignored", ["/a/node_modules/x", "/a/.git", ".git/x", "a\\bin\\b", "/a/bin.cs", "/a/Binding/x", "/a/obj", "obj", "/a/objects", "", "/node_modules"], () =>
  ["/a/node_modules/x", "/a/.git", ".git/x", "a\\bin\\b", "/a/bin.cs", "/a/Binding/x", "/a/obj", "obj", "/a/objects", "", "/node_modules"].map(isFrameworkWatchIgnored));
record.write();
