// Runs one scenario against the original.
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { maskDir } from "../../../crates/sb-replay/node/recorder.mjs";
import { standIn } from "../../../crates/sb-replay/node/standin.mjs";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { createLogger, getLoggerSafe, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { discoverSkills, loadSkillTools } from "../../../../src/skills/skill-loader.js";
import { SkillManager } from "../../../../src/skills/skill-manager.js";
import * as trust from "../../../../src/skills/skill-trust.js";
import { installSkillFromRepo } from "../../../../src/skills/skill-installer.js";
import { describePinDrift, pullSkillCheckout, readPin } from "../../../../src/skills/skill-pin.js";
import { fetchRegistry } from "../../../../src/skills/skill-registry-client.js";
import { readRegularFile, resolveProjectPath, searchLinesInWorker, walkProjectFiles } from "../../../../src/skills/project-files.js";
import type { Scenario, Step } from "./scenarios.js";

// `git`, as far as the installer and the pins ask: the URL's last word says how a clone goes.
export const FAKE_GIT = `#!/bin/sh
echo "git $* [\${GIT_ALLOW_PROTOCOL-}]" >> "$SB_LOG"
case "$1" in
  --version) echo "git version 0"; exit 0;;
  clone)
    url="$5"; dir="$6"; mkdir -p "$dir"
    case "$url" in
      */fail) echo "fatal: no such repository" >&2; exit 128;;
      */quiet) echo "only on stdout"; exit 1;;
      */nomd) echo x > "$dir/README.md";;
      *) printf -- '---\\nname: %s\\nversion: 1\\ndescription: cloned\\n---\\n' "\${url##*/}" > "$dir/SKILL.md"
         case "$url" in */nosha) ;; *) echo 1111111111111111111111111111111111111111 > "$dir/HEAD";; esac;;
    esac
    exit 0;;
  -C)
    case "$3" in
      rev-parse) if [ -f "$2/HEAD" ]; then cat "$2/HEAD"; exit 0; fi; echo "fatal: no HEAD" >&2; exit 128;;
      pull) echo "Already up to date."; exit 0;;
    esac;;
esac
exit 1
`;

createLogger("debug", join(tmpdir(), "sb-w7-ext1.log"));
let marks = 0;

const REPO = fileURLToPath(new URL("../../../../", import.meta.url));

export async function run(scenario: Scenario): Promise<unknown> {
  const t = realpathSync(mkdtempSync(join(tmpdir(), "sb-w-")));
  const at = (path: string) => join(t, path);
  for (const [path, content] of scenario.files) {
    if (content === null) mkdirSync(at(path), { recursive: true });
    else {
      mkdirSync(dirname(at(path)), { recursive: true });
      if (typeof content === "string") writeFileSync(at(path), content);
      else symlinkSync(content.link, at(path));
    }
  }
  const bin = at("bin");
  mkdirSync(bin);
  standIn(bin, "git", FAKE_GIT.slice("#!/bin/sh\n".length));
  // Windows asks `where` in its place.
  for (const name of process.platform === "win32" ? ["which", "where"] : ["which"]) standIn(bin, name, "case \"$1\" in sh|git) exit 0;; *) exit 1;; esac\n");
  const saved = { ...process.env };
  const savedFetch = globalThis.fetch;
  process.env.PATH = `${bin}${delimiter}${saved.PATH}`;
  process.env.HOME = at("home");
  process.env.STRADA_HOME = at("home");
  process.env.SB_LOG = at("git.log");

  const calls: string[] = [];
  let manager: SkillManager | undefined;
  const mask = (value: unknown): unknown => {
    if (value === undefined) return null;
    return JSON.parse(
      maskDir(maskDir(JSON.stringify(value), t), join(REPO, "src/skills/bundled"), "$BUNDLED")
        .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$$NOW"),
    );
  };
  const names = (tools: readonly { name: string }[] | undefined) => tools?.map((tool) => tool.name) ?? null;
  const entry = (e: any) => ({
    name: e.manifest.name, version: e.manifest.version, description: e.manifest.description,
    author: e.manifest.author ?? null, homepage: e.manifest.homepage ?? null, requires: e.manifest.requires ?? null,
    capabilities: e.manifest.capabilities ?? null, inject: e.manifest.inject ?? null, triggers: e.manifest.triggers ?? null,
    status: e.status ?? null, tier: e.tier, path: e.path, gateReason: e.gateReason ?? null,
    injectWithheld: e.injectWithheld ?? null, body: e.body ?? null,
  });
  const makeManager = (step: Step) => {
    manager ??= new SkillManager();
    if (step.appConfig) manager.setAppConfig(step.appConfig as never);
    if (step.registrar) {
      const mode = step.registrar;
      manager.setToolRegistrar(
        (tools) => {
          calls.push(`register ${tools.map((tool) => tool.name).join(",")}`);
          if (mode === "refuse") throw new Error("registry is full");
          if (mode === "first") return tools.slice(0, 1);
          if (mode === "none") return [];
          if (typeof mode === "string" && mode.startsWith("fail:") && tools[0]!.name.startsWith(mode.slice(5))) throw new Error("no room");
          return undefined as never;
        },
        (removed) => {
          calls.push(`remove ${removed.join(",")}`);
          if (step.remover === "refuse") throw new Error("registry is closed");
        },
      );
    }
    return manager;
  };
  const rows = async (project: string) => {
    const id = project.startsWith("/") ? project : await trust.projectIdentity(at(project));
    const store = trust.openSkillTrustStore();
    try {
      return store.list(id);
    } finally {
      store.close();
    }
  };

  const step = async (s: Step): Promise<unknown> => {
    const dir = s.dir === undefined ? "" : at(s.dir as string);
    const root = typeof s.root === "string" ? at(s.root) : undefined;
    switch (s.op) {
      case "discover": {
        const found = await discoverSkills(root, (s.extra as string[]).map(at), { includeShadowed: s.shadowed === true });
        return found.filter((f) => f.tier !== "bundled").map((f) => entry(f));
      }
      case "tools": {
        const skill = (await discoverSkills(at("ws"), [])).find((f) => f.manifest.name === s.name)!;
        return names(await loadSkillTools(skill));
      }
      case "loadAll": {
        const entries = await makeManager(s).loadAll(root, (s.extra as string[] | undefined)?.map(at));
        return entries.filter((e) => e.tier !== "bundled").map(entry);
      }
      case "loadSingle": {
        const hot = await makeManager(s).loadSingle(at(s.path as string));
        return hot && { entry: entry(hot), tools: names((hot as { tools?: { name: string }[] }).tools) };
      }
      case "dispose":
        await makeManager(s).dispose();
        return manager!.getEntries().length;
      case "env":
        return s.quiet ? null : (process.env[s.key as string] ?? null);
      case "assess": return trust.assessWorkspaceSkillTrust(at("ws"), dir, s.name as string);
      case "assessInject": return trust.assessWorkspaceSkillInjection(at("ws"), dir, s.name as string);
      case "approve": return trust.approveWorkspaceSkill(at("ws"), dir);
      case "approveInject": return trust.approveWorkspaceSkillInjection(at("ws"), dir);
      case "revoke": return trust.revokeWorkspaceSkill(at("ws"), dir);
      case "rows": return rows((s.project as string | undefined) ?? "ws");
      case "scan": return trust.scanSkillContent(dir, s.limits as never);
      case "hash": return trust.hashSkillContent(dir);
      case "install": return installSkillFromRepo(s.name as string, s.url as string);
      case "readPin": return readPin(dir);
      case "drift": return describePinDrift(dir, s.name as string);
      case "pull": {
        const out = await pullSkillCheckout(dir);
        return { exitCode: out.exitCode, stdout: out.stdout, stderr: out.stderr };
      }
      case "write": writeFileSync(at(s.path as string), s.text as string); return null;
      case "bytes": {
        mkdirSync(dirname(at(s.path as string)), { recursive: true });
        writeFileSync(at(s.path as string), Buffer.from((s.hex as string).repeat((s.times as number | undefined) ?? 1), "hex"));
        return null;
      }
      case "sql": {
        const db = new Database(at("home/trusted-skills.db"));
        try { db.exec(s.text as string); } finally { db.close(); }
        return null;
      }
      case "files": return readdirSync(at(s.path as string)).filter((name) => !/-(wal|shm)$/.test(name)).sort();
      case "entries": return manager!.getEntries().filter((e) => e.tier !== "bundled").map(entry);
      case "rm": rmSync(at(s.path as string), { recursive: true, force: true }); return null;
      case "age": {
        const when = (Date.now() - (s.ms as number)) / 1000;
        utimesSync(at(s.path as string), when, when);
        return null;
      }
      case "cache": {
        const path = at("home/skill-registry.json");
        return existsSync(path) ? readFileSync(path, "utf8") : null;
      }
      case "fetch": {
        globalThis.fetch = (async (url: string) => {
          calls.push(`fetch ${url}`);
          if (s.error) throw new Error(s.error as string);
          return new Response(s.body as string, { status: s.status as number, statusText: s.statusText as string });
        }) as never;
        return fetchRegistry(s.force === true);
      }
      case "resolve": return resolveProjectPath({ projectPath: at("ws") } as never, s.input as string);
      case "resolveNone": return resolveProjectPath({ projectPath: "" } as never, "a");
      case "walk": {
        const walk = { truncated: false };
        const found: string[] = [];
        for await (const file of walkProjectFiles(root!, walk, s.limits as never)) found.push(file.relPath);
        // A directory is read in the file system's own order.
        return { found: s.limits && (s.limits as { maxEntries: number }).maxEntries < 10 ? found.length <= 2 : found.sort(), truncated: walk.truncated };
      }
      case "read": return readRegularFile(at(s.path as string), s.max as number);
      case "search": {
        const files = (s.files as string[]).map((file) => ({ file, text: readFileSync(at(file), "utf8") }));
        return searchLinesInWorker(s.pattern as string, files, s.max as number);
      }
      default: throw new Error(`no step ${s.op}`);
    }
  };

  const results: unknown[] = [];
  try {
    for (const s of scenario.steps) {
      calls.length = 0;
      // The buffer of kept lines is bounded: a marker says where this call's lines start.
      const marker = `#step ${++marks}`;
      getLoggerSafe().info(marker);
      let outcome: Record<string, unknown>;
      try {
        outcome = { ok: mask(await step(s)) };
      } catch (error) {
        outcome = { err: mask((error as Error).message) };
      }
      const kept = getLogRingBuffer();
      const logs = kept.slice(kept.findLastIndex((l) => l.message === marker) + 1).map((l) => [l.level, l.message, l.meta ?? null]);
      const git = existsSync(at("git.log")) ? readFileSync(at("git.log"), "utf8") : "";
      rmSync(at("git.log"), { force: true });
      results.push({ ...outcome, calls: mask(calls), logs: mask(logs), git: mask(git) });
    }
  } finally {
    globalThis.fetch = savedFetch;
    for (const key of Object.keys(process.env)) if (!(key in saved)) delete process.env[key];
    Object.assign(process.env, saved);
    try {
      rmSync(t, { recursive: true, force: true });
    } catch (error) {
      // Windows holds a database that is still open; the case stands.
      if (process.platform !== "win32") throw error;
    }
  }
  return results;
}
