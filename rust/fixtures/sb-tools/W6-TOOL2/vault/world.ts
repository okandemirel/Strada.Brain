// One recorded case: a folder built from `files`, a real vault registry of fake vaults, one call
// of one vault or Obsidian tool, and what it answered, asked of them and left on disk. `$T`
// stands for the project's folder, `$B` for the folder it lies in.
import {
  lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger } from "../../../../../src/utils/logger.js";
import { VaultRegistry } from "../../../../../src/vault/vault-registry.js";
import { VaultGraphExploreTool } from "../../../../../src/agents/tools/vault-graph-explore-tool.js";
import { VaultInitTool } from "../../../../../src/agents/tools/vault-init-tool.js";
import { VaultSearchTool } from "../../../../../src/agents/tools/vault-search-tool.js";
import { VaultStatusTool } from "../../../../../src/agents/tools/vault-status-tool.js";
import { VaultSyncTool } from "../../../../../src/agents/tools/vault-sync-tool.js";
import { VaultWriteNoteTool } from "../../../../../src/agents/tools/vault-write-note-tool.js";
import { ObsidianAppendTool } from "../../../../../src/agents/tools/obsidian-append-tool.js";
import { ObsidianSearchTool } from "../../../../../src/agents/tools/obsidian-search-tool.js";

export const toolNames = [
  "vault_graph_explore", "vault_init", "vault_search", "vault_status", "vault_sync",
  "vault_write_note", "obsidian_append", "obsidian_search",
];

export type Entry = { path: string; text?: string; dir?: true; link?: string };

/** A method is there when its member is; `{ err }` makes it reject. */
export interface VaultSpec {
  id: string;
  kind: string;
  root: string;
  name?: string;
  query?: any;
  stats?: any;
  sync?: any;
  init?: any;
  startWatch?: any;
  canvas?: any;
  write?: any;
  reindex?: any;
  regen?: any;
  append?: any;
  search?: any;
}

export interface Scenario {
  tool: string;
  input: Record<string, unknown>;
  files?: Entry[];
  vaults?: VaultSpec[];
  /** Init states set before the call: id to "indexing", "ready" or an error message. */
  states?: Record<string, string>;
  factory?: { allowed?: string[]; vault?: VaultSpec; err?: string };
  context?: { readOnly?: boolean; project?: string; source?: string; noRegistry?: boolean };
  /** Count the turns of the microtask queue between the calls; off where real files are read. */
  ticks?: boolean;
}

export function describe(name: string): unknown {
  const tool: any = make(name, new VaultRegistry());
  return { name: tool.name, description: tool.description, schema: tool.inputSchema };
}

function make(name: string, registry: VaultRegistry): any {
  switch (name) {
    case "vault_graph_explore": return new VaultGraphExploreTool();
    case "vault_init": return new VaultInitTool(registry);
    case "vault_search": return new VaultSearchTool();
    case "vault_status": return new VaultStatusTool(registry);
    case "vault_sync": return new VaultSyncTool(registry);
    case "vault_write_note": return new VaultWriteNoteTool();
    case "obsidian_append": return new ObsidianAppendTool(registry);
    case "obsidian_search": return new ObsidianSearchTool(registry);
    default: throw new Error(`no tool ${name}`);
  }
}

function vaultOf(spec: VaultSpec, root: string, log: unknown[]): any {
  const answer = async (call: unknown[], how: any): Promise<any> => {
    log.push(call);
    for (let i = 0; i < (how?.delay ?? 0); i++) await null;
    if (how?.delay !== undefined) log.push(["done", spec.id, call[0]]);
    if (how?.err !== undefined) throw new Error(how.err);
    return how;
  };
  const vault: any = { id: spec.id, kind: spec.kind, rootPath: root, dispose: async () => {} };
  vault.query = async (q: unknown) => {
    const how = spec.query ?? {};
    await answer(["query", spec.id, structuredClone(q)], how);
    return {
      hits: (how.hits ?? []).map((h: any) => ({
        chunk: { path: h.path, startLine: h.startLine ?? 1, endLine: h.endLine ?? 2, content: h.content ?? "", tokenCount: h.tokenCount },
        scores: { fts: h.fts ?? null, hnsw: h.hnsw ?? null, rrf: h.rrf ?? 0 },
      })),
      budgetUsed: 0,
      truncated: how.truncated ?? false,
    };
  };
  const has = (member: keyof VaultSpec) => spec[member] !== undefined;
  if (has("stats")) vault.stats = () => answer(["stats", spec.id], spec.stats);
  if (has("sync")) vault.sync = () => answer(["sync", spec.id], spec.sync);
  if (has("init")) vault.init = async () => { await answer(["init", spec.id], spec.init); };
  if (has("startWatch")) vault.startWatch = async () => { await answer(["startWatch", spec.id], spec.startWatch); };
  if (has("canvas")) vault.readCanvas = async () => (await answer(["readCanvas", spec.id], spec.canvas)).value;
  if (has("write")) {
    vault.writeFile = async (path: string, content: string) => {
      await answer(["writeFile", spec.id, path, content], spec.write);
      const at = join(root, path);
      mkdirSync(dirname(at), { recursive: true });
      writeFileSync(at, content);
    };
  }
  if (has("reindex")) vault.reindexFile = async (path: string) => { await answer(["reindexFile", spec.id, path], spec.reindex); return true; };
  if (has("regen")) vault.regenerateCanvas = async () => { await answer(["regenerateCanvas", spec.id], spec.regen); };
  if (has("append")) {
    const written = async (call: unknown[]) => {
      const how = await answer(call, spec.append);
      return { reindexed: how.reindexed, ...(how.reindexError === undefined ? {} : { reindexError: how.reindexError }) };
    };
    vault.appendNote = (path: string, content: string) => written(["appendNote", spec.id, path, content]);
    vault.appendToHeading = (path: string, heading: string, content: string) =>
      written(["appendToHeading", spec.id, path, heading, content]);
  }
  if (has("search")) vault.searchObsidian = async (query: string) => (await answer(["searchObsidian", spec.id, query], spec.search)).value;
  return vault;
}

/** The registry as the tools see it through the context, each question logged. */
const logged = (registry: VaultRegistry, log: unknown[]) => ({
  resolve: (id: string) => { log.push(["resolve", id]); return registry.resolve(id); },
  ids: () => { log.push(["ids"]); return registry.ids(); },
  list: () => { log.push(["list"]); return registry.list(); },
  resolveVaultForPath: (path: string, cwd?: string) => {
    log.push(["resolveVaultForPath", path, cwd]);
    return registry.resolveVaultForPath(path, cwd);
  },
  getInitState: (id: string) => { log.push(["getInitState", id]); return registry.getInitState(id); },
});

function tree(root: string, under = ""): unknown[] {
  const out: unknown[] = [];
  for (const name of readdirSync(join(root, under)).sort()) {
    const rel = under ? `${under}/${name}` : name;
    const at = join(root, rel);
    const info = lstatSync(at);
    if (info.isSymbolicLink()) out.push([rel, "link"]);
    else if (info.isDirectory()) out.push([rel, "dir"], ...tree(root, rel));
    else out.push([rel, readFileSync(at, "utf8")]);
  }
  return out;
}

let logger: any;
let warns: unknown[] = [];

export async function run(scenario: Scenario): Promise<unknown> {
  if (logger === undefined) {
    logger = createLogger("warn", join(process.env.HOME!, "w6.log"));
    logger.warn = (message: string, meta: unknown) => { warns.push([message, meta]); return logger; };
  }
  const base = realpathSync(mkdtempSync(join(tmpdir(), "w6t2-")));
  const root = join(base, "p");
  mkdirSync(root);
  const unmask = (value: any): any => {
    if (typeof value === "string") return value.replaceAll("$T", root).replaceAll("$B", base);
    if (Array.isArray(value)) return value.map(unmask);
    if (value !== null && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, unmask(v)]));
    }
    return value;
  };
  const mask = (value: any): any => {
    if (typeof value === "string") return value.replaceAll(root, "$T").replaceAll(base, "$B");
    if (Array.isArray(value)) return value.map(mask);
    if (value !== null && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => [k, mask(v)]));
    }
    return value;
  };
  try {
    for (const entry of scenario.files ?? []) {
      const at = join(root, entry.path);
      mkdirSync(dirname(at), { recursive: true });
      if (entry.dir) mkdirSync(at, { recursive: true });
      else if (entry.link !== undefined) symlinkSync(unmask(entry.link), at);
      else writeFileSync(at, entry.text ?? "");
    }
    const log: unknown[] = [];
    warns = [];
    const at = (spec: VaultSpec) => vaultOf(spec, unmask(spec.root), log);
    const registry = new VaultRegistry();
    for (const spec of scenario.vaults ?? []) registry.register(at(spec), spec.name);
    for (const [id, state] of Object.entries(scenario.states ?? {})) {
      const init = state === "indexing" ? new Promise(() => {})
        : state === "ready" ? Promise.resolve() : Promise.reject(new Error(unmask(state)));
      registry.trackInit(registry.get(id)!, init);
    }
    const factory = scenario.factory;
    if (factory !== undefined) {
      registry.setFactory({
        allowedRootPaths: factory.allowed?.map(unmask),
        createVault: async (path: string) => {
          log.push(["createVault", path]);
          if (factory.err !== undefined) throw new Error(factory.err);
          return vaultOf(factory.vault!, path, log);
        },
      });
    }
    for (let i = 0; i < 4; i++) await null;
    const c = scenario.context ?? {};
    const context = {
      projectPath: unmask(c.project ?? "$T"),
      ...(c.source === undefined ? {} : { sourceProjectPath: unmask(c.source) }),
      workingDirectory: unmask(c.project ?? "$T"),
      readOnly: c.readOnly ?? false,
      ...(c.noRegistry ? {} : { vaultRegistry: logged(registry, log) }),
    };
    const tool = make(scenario.tool, registry);
    let over = false;
    const ticker = (async () => {
      for (let i = 0; scenario.ticks !== false && i < 60 && !over; i++) { await null; log.push("-"); }
    })();
    let answered: any;
    let thrown: any;
    try {
      answered = await tool.execute(unmask(scenario.input), context);
    } catch (error: any) {
      thrown = { name: error.name, message: error.message };
    }
    over = true;
    await ticker;
    for (let i = 0; i < 8; i++) await null;
    const states = registry.ids().flatMap((id) => {
      const state = registry.getInitState(id);
      return state === undefined ? [] : [[id, state.status, state.error]];
    });
    return mask({
      ...(thrown === undefined ? { result: answered } : { thrown }),
      log,
      warns,
      ids: registry.ids(),
      states: states.map((s) => s.filter((v) => v !== undefined)),
      tree: tree(root),
    });
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
}
