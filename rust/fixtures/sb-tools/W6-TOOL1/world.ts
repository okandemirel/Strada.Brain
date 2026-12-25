// One recorded case: a project folder built from `files`, one call of one tool with mocked
// collaborators, and what it answered, asked of them and left on disk. `$T` stands for the
// project's folder.
import {
  chmodSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync,
  realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { AskUserTool } from "../../../../src/agents/tools/ask-user.js";
import { ShowPlanTool } from "../../../../src/agents/tools/show-plan.js";
import { CodeQualityTool } from "../../../../src/agents/tools/code-quality.js";
import { CodeSearchTool } from "../../../../src/agents/tools/code-search.js";
import { GlobSearchTool, GrepSearchTool, ListDirectoryTool } from "../../../../src/agents/tools/search.js";
import { FileReadTool } from "../../../../src/agents/tools/file-read.js";
import { FileWriteTool } from "../../../../src/agents/tools/file-write.js";
import { FileEditTool } from "../../../../src/agents/tools/file-edit.js";
import {
  FileDeleteTool, FileRenameTool, FileDeleteDirectoryTool,
} from "../../../../src/agents/tools/file-manage.js";
import { RAGIndexTool } from "../../../../src/agents/tools/rag-index.js";
import { MemorySearchTool } from "../../../../src/agents/tools/memory-search.js";
import { registerCheckoutCodeIndex } from "../../../../src/agents/multi/lease-code-index.js";

/** The time every file of a world carries, in milliseconds. */
export const MTIME = 1_700_000_000_000;

/** A file (`text` or `hex`), a folder (`dir`), or a link to `link`. */
export type Entry = { path: string; text?: string; hex?: string; dir?: true; link?: string; repeat?: number };

export interface Mocks {
  /** A code index registered for the project, as a checkout has one. */
  codeIndex?: boolean;
  channel?: { answer: string };
  rag?: { results?: unknown[]; indexed?: number; stats?: unknown; fail?: string };
  memory?: { results?: unknown[]; err?: string; fail?: string; stats?: unknown };
  vault?: {
    root?: string;
    files?: { path: string; mtimeMs: number; size: number }[];
    content?: string | null;
    symbols?: { path: string; startLine: number; endLine: number }[] | null;
    reindex?: boolean | string;
    outside?: boolean;
  };
}

export interface Scenario {
  tool: string;
  files?: Entry[];
  input: Record<string, unknown>;
  context?: { readOnly?: boolean; userAuthorizedPaths?: string[]; chatId?: string; userId?: string; recallUserId?: string };
  mocks?: Mocks;
}

const toolFor = (name: string, mocks: Mocks, log: unknown[]): any => {
  switch (name) {
    case "ask_user": return new AskUserTool();
    case "show_plan": return new ShowPlanTool();
    case "code_quality": return new CodeQualityTool();
    case "glob_search": return new GlobSearchTool();
    case "grep_search": return new GrepSearchTool();
    case "list_directory": return new ListDirectoryTool();
    case "file_read": return new FileReadTool();
    case "file_write": return new FileWriteTool();
    case "file_edit": return new FileEditTool();
    case "file_delete": return new FileDeleteTool();
    case "file_rename": return new FileRenameTool();
    case "file_delete_directory": return new FileDeleteDirectoryTool();
    case "code_search":
    case "rag_index": {
      const rag = mocks.rag ?? {};
      const answer = <T>(call: unknown[], value: T): Promise<T> => {
        log.push(call);
        return rag.fail === undefined ? Promise.resolve(value) : Promise.reject(new Error(rag.fail));
      };
      const pipeline = {
        search: (q: string, o: unknown) => answer(["search", q, o], structuredClone(rag.results ?? [])),
        indexFile: (p: string, c: string) => answer(["indexFile", p, c], rag.indexed ?? 0),
        indexProject: (p: string) => answer(["indexProject", p], rag.stats),
      };
      return name === "code_search" ? new CodeSearchTool(pipeline as any) : new RAGIndexTool(pipeline as any);
    }
    case "memory_search": {
      const memory = mocks.memory ?? {};
      return new MemorySearchTool({
        retrieve: async (options: unknown) => {
          log.push(["retrieve", options]);
          if (memory.fail !== undefined) throw new Error(memory.fail);
          if (memory.err !== undefined) return { kind: "err", error: new Error(memory.err) };
          return { kind: "ok", value: memory.results ?? [] };
        },
        getStats: () => {
          log.push(["getStats"]);
          return memory.stats;
        },
      } as any);
    }
    default: throw new Error(`no tool ${name}`);
  }
};

const vaultFor = (root: string, mocks: Mocks["vault"], log: unknown[]) => {
  if (mocks === undefined) return undefined;
  const vault: any = {
    id: "vault-1",
    kind: "unity-project",
    rootPath: mocks.outside ? dirname(root) + "/elsewhere" : join(root, mocks.root ?? ""),
    listFiles: () => {
      log.push(["listFiles"]);
      return (mocks.files ?? []).map((f) => ({ ...f }));
    },
    readFile: async (path: string) => {
      log.push(["readFile", path]);
      if (typeof mocks.content !== "string") throw new Error("no content");
      return mocks.content;
    },
  };
  if (mocks.symbols !== undefined) {
    vault.findSymbolsByName = async (name: string, limit: number) => {
      log.push(["findSymbolsByName", name, limit]);
      if (mocks.symbols === null) throw new Error("no symbols");
      return mocks.symbols;
    };
  }
  if (mocks.reindex !== undefined) {
    vault.reindexFile = async (path: string) => {
      log.push(["reindexFile", path]);
      if (typeof mocks.reindex === "string") throw new Error(mocks.reindex);
      return true;
    };
  }
  return {
    resolveVaultForPath: (path: string, project: string) => {
      log.push(["resolveVaultForPath", path, project]);
      return vault;
    },
  };
};

const build = (root: string, entries: Entry[]) => {
  for (const entry of entries) {
    const at = join(root, entry.path);
    mkdirSync(dirname(at), { recursive: true });
    if (entry.dir) mkdirSync(at, { recursive: true });
    else if (entry.link !== undefined) symlinkSync(entry.link.replaceAll("$B", dirname(root)).replaceAll("$T", root), at);
    else {
      const body = entry.hex !== undefined ? Buffer.from(entry.hex, "hex") : (entry.text ?? "").repeat(entry.repeat ?? 1);
      writeFileSync(at, body);
      utimesSync(at, MTIME / 1000, MTIME / 1000);
    }
  }
};

/** Every path under `dir`, in code-unit order, with what a file holds. */
const tree = (root: string, under = ""): unknown[] => {
  const out: unknown[] = [];
  for (const name of readdirSync(join(root, under)).sort()) {
    const rel = under ? `${under}/${name}` : name;
    const stat = lstatSync(join(root, rel));
    if (stat.isSymbolicLink()) out.push([rel, "link"]);
    else if (stat.isDirectory()) out.push([rel, "dir"], ...tree(root, rel));
    else {
      const bytes = readFileSync(join(root, rel));
      const text = bytes.toString("utf8");
      const body = Buffer.from(text, "utf8").equals(bytes) ? text : `hex:${bytes.toString("hex")}`;
      out.push([rel, body.length > 2000 ? `length:${bytes.length}` : body.replace(/guid: [0-9a-f]{32}/g, "guid: $GUID")]);
    }
  }
  return out;
};

const mask = (value: unknown, root: string): unknown => {
  // Inner folder first: the project lies in `$B`.
  if (typeof value === "string") return value.replaceAll(root, "$T").replaceAll(dirname(root), "$B");
  if (Array.isArray(value)) return value.map((v) => mask(v, root));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, mask(v, root)]));
  }
  return value;
};

const unmask = (value: any, root: string): any => {
  // A long text is written short.
  if (value !== null && typeof value === "object" && "$repeat" in value) return value.$repeat[0].repeat(value.$repeat[1]);
  if (typeof value === "string") return value.replaceAll("$T", root).replaceAll("$B", dirname(root));
  if (Array.isArray(value)) return value.map((v) => unmask(v, root));
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, unmask(v, root)]));
  }
  return value;
};

export async function run(scenario: Scenario): Promise<unknown> {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "w6-")));
  const root = join(base, "project");
  mkdirSync(root);
  const log: unknown[] = [];
  const mocks = scenario.mocks ?? {};
  let unregister: (() => void) | undefined;
  try {
    build(root, scenario.files ?? []);
    if (mocks.codeIndex) {
      unregister = registerCheckoutCodeIndex(root, {
        indexFile: async (path: string, content: string) => (log.push(["indexFile", path, content]), 1),
        removeFile: async (path: string) => void log.push(["removeFile", path]),
      });
    }
    const channel = mocks.channel && {
      requestConfirmation: async (request: any) => {
        // A channel prints `details`, and an array given as `context` arrives as itself; the
        // port's request holds the printed text.
        log.push(["requestConfirmation", request.details === undefined ? request : { ...request, details: String(request.details) }]);
        return mocks.channel!.answer;
      },
    };
    const context = unmask(scenario.context ?? {}, root);
    const vaultRegistry = vaultFor(root, mocks.vault, log);
    const tool = toolFor(scenario.tool, mocks, log);
    let outcome: Record<string, unknown>;
    try {
      const result = await tool.execute(unmask(scenario.input, root), {
        projectPath: root,
        workingDirectory: root,
        readOnly: false,
        ...context,
        ...(channel ? { channel } : {}),
        ...(vaultRegistry ? { vaultRegistry } : {}),
      });
      outcome = { result: JSON.parse(JSON.stringify(result)) };
    } catch (error: any) {
      outcome = { thrown: { name: String(error?.name), message: String(error?.message) } };
    }
    // A detached reindex logs before the next turn.
    await new Promise((resolve) => setImmediate(resolve));
    return mask({ ...outcome, calls: JSON.parse(JSON.stringify(log)), tree: tree(root) }, root);
  } finally {
    unregister?.();
    // A case may leave a folder that refuses reads.
    try { chmodSync(root, 0o755); } catch { /* gone */ }
    rmSync(base, { recursive: true, force: true });
  }
}

/** What the model is told of each tool. */
export function describe(name: string): unknown {
  const tool = toolFor(name, {}, []);
  return { name: tool.name, description: tool.description, inputSchema: tool.inputSchema };
}

