// Records what the four vaults do over a folder, with a scripted embedder, vector store,
// Obsidian API and file watcher.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET4/record-world.ts \
//     rust/fixtures/sb-retrieval/W4-RET4/world.json
import { mkdirSync, mkdtempSync, realpathSync, rmSync, rmdirSync, statSync, unlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import "./pin-home.ts";
import chokidar from "chokidar";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer, getLoggerSafe } from "../../../../src/utils/logger.js";
import { UnityProjectVault } from "../../../../src/vault/unity-project-vault.js";
import { SelfVault } from "../../../../src/vault/self-vault.js";
import { DevKnowledgeVault } from "../../../../src/vault/dev-knowledge-vault.js";
import { ObsidianVault } from "../../../../src/vault/obsidian-vault.js";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed + 4100);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const rec = recorder("W4-RET4");
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const STAMP = 1_600_000_000;

const top = realpathSync(mkdtempSync(join(tmpdir(), "w4ret4-world-")));
createLogger("debug", join(top, "..", `w4ret4-world-${process.pid}.log`));
let marks = 0;
let mark = "";
const marked = () => getLoggerSafe().info((mark = `mark-${marks++}`));
const logs = () => {
  const all = getLogRingBuffer();
  const from = all.findIndex((e) => e.message === mark);
  const fresh = all.slice(from + 1);
  marked();
  return fresh.map((e) => ({ level: e.level, message: e.message, meta: e.meta ?? null }));
};
marked();

// The API --------------------------------------------------------------------
let events: unknown[] = [];
let answers: any[] = [];
globalThis.fetch = (async (url: string, init: any) => {
  events.push(["fetch", url, init?.method ?? "GET", Object.entries(init?.headers ?? {}), init?.body ?? null]);
  const a = answers.shift() ?? { status: 204 };
  if (a.throws) throw new TypeError(a.throws);
  return new Response(a.status === 204 ? null : a.body ?? "", { status: a.status, statusText: a.statusText ?? "" });
}) as typeof fetch;

// The watcher ----------------------------------------------------------------
let watched: { path: string; handlers: Record<string, (arg?: unknown) => void> }[] = [];
chokidar.watch = ((path: string) => {
  const handlers: Record<string, (arg?: unknown) => void> = {};
  const entry = { path, handlers };
  watched.push(entry);
  events.push(["watch", path]);
  const fake = {
    on: (event: string, handler: any) => ((handlers[event] = handler), fake),
    once: (event: string, handler: any) => {
      handlers[event] = handler;
      setTimeout(() => handlers["ready"]!(), 0);
      return fake;
    },
    close: async () => {
      events.push(["close", path]);
      watched = watched.filter((w) => w !== entry);
    },
  };
  return fake as never;
}) as never;

// The worlds -----------------------------------------------------------------
const TEXTS: Record<string, string[]> = {
  ts: [
    "import { helper } from './b';\nexport function alpha() {\n  return helper() + beta();\n}\nfunction beta() { return 2; }\n",
    "export function helper() {\n  return 1;\n}\nexport class Widget {\n  render() { return helper(); }\n}\n",
    "export const spare = 'needle haystack';\n",
  ],
  cs: [
    "namespace Game {\n  public class Player {\n    public void Move() { Move(1f); }\n    public void Move(float speed) { }\n  }\n}\n",
    "namespace Game {\n  public class Enemy : Player {\n    void Update() { Move(); Missing.Call(); }\n  }\n}\n",
    "public class Box<T> { public void Put<U>(U u) { Put<int>(1); } }\n",
  ],
  md: [
    "---\ntitle: Alpha\nowner: someone\n---\n# Alpha needle\nSee [[other]] and [[Folder/Deep|deep one]] and [[deep#Part]].\n#tagA #tag-b\n",
    "# Other\nBack to [[Alpha]] and [[missing]] and [[NOTE]].\n",
    "## Part\nneedle haystack text\n[[ other.md ]] [[./Alpha]] [[#only]] [[]]\n",
  ],
  json: ['{ "name": "needle", "v": 1 }\n'],
  txt: ["plain needle\n"],
};
type File = [string, string];
const unityWorld: File[] = [["src/a.ts", "ts"], ["src/b.ts", "ts"], ["Assets/Game/Player.cs", "cs"], ["Assets/Game/Enemy.cs", "cs"],
  ["Assets/Box.cs", "cs"], ["docs/Alpha.md", "md"], ["docs/other.md", "md"], ["docs/Folder/Deep.md", "md"], ["data.json", "json"],
  ["README.md", "md"], ["node_modules/m/i.ts", "ts"], [".env", "txt"]];
const selfWorld: File[] = [["src/a.ts", "ts"], ["src/b.ts", "ts"], ["tests/t.ts", "ts"], ["docs/Alpha.md", "md"], ["docs/other.md", "md"],
  ["AGENTS.md", "md"], ["CLAUDE.md", "md"], ["web-portal/src/p.ts", "ts"], ["README.md", "md"], ["src/credentials.json", "json"],
  ["tests/fixtures/secrets/s.ts", "ts"], ["tests/fixtures/credentials.ts", "ts"], ["src/dist/d.ts", "ts"], ["src/k.pem", "txt"], ["outside/o.ts", "ts"]];
const noteWorld: File[] = [["Alpha.md", "md"], ["other.md", "md"], ["Folder/Deep.md", "md"], ["Folder/Note.md", "md"], ["zz/note.txt.md", "md"],
  ["a.ts", "ts"], ["c.cs", "cs"], [".obsidian/w.md", "md"]];
const worlds = { unity: unityWorld, self: selfWorld, knowledge: noteWorld, obsidian: noteWorld };
type Kind = keyof typeof worlds;

const NEW_PATHS = ["src/new.ts", "docs/new.md", "new.md", "Folder/new.md", "Assets/New.cs", "tests/new.ts", "src/dist/x.ts"];
const BAD_PATHS = ["missing.md", "../up.md", "/abs.md", "", "a\u0000b", "./src/a.ts", "src\\a.ts", "pic.png", "node_modules/m/i.ts"];
const QUERIES = ["needle", "helper", "Move", "alpha beta", "Player Move(float)", "  ", "\"quoted\" OR x", "zzzz", "needle haystack"];
const NAMES = ["Move", "helper", "alpha", "beta", "render", "Put", "Update", "Alpha", "Widget", "Call", "nothing", ""];

function steps(kind: Kind): unknown[][] {
  const paths = worlds[kind].map((f) => f[0]);
  const path = () => pick([pick(paths), pick(paths), pick(paths), pick(NEW_PATHS), pick(BAD_PATHS)]);
  const content = () => pick(Object.values(TEXTS).flat());
  const query = () => ["query", {
    text: pick(QUERIES),
    ...pick([{}, {}, { topK: 2 }, { topK: 1 }]),
    ...pick([{}, {}, { langFilter: ["markdown"] }, { langFilter: ["csharp", "typescript"] }, { langFilter: [] }]),
    ...pick([{}, {}, { pathGlob: "docs/**" }, { pathGlob: "**/*.cs" }, { pathGlob: "*.md" }]),
    ...pick([{}, {}, { focusFiles: [pick(paths)] }, { focusFiles: [pick(paths), "missing.ts"] }, { focusFiles: [] }]),
    ...pick([{}, {}, { budgetTokens: 0 }, { budgetTokens: 40 }]),
  }];
  const common: (() => unknown[])[] = [
    () => ["sync"], () => ["sync"], () => ["reindex", path()], () => ["write", path(), content()], () => ["read", path()],
    () => ["fsWrite", pick([pick(paths), pick(NEW_PATHS)]), content(), int(3)], () => ["fsWrite", pick(paths), content(), 1],
    () => ["fsDel", path()], query, query, query, () => ["stats"], () => ["files"], () => ["callers", pick(NAMES)],
    () => ["symbols", pick(NAMES), pick([null, 1, 50])], () => ["backlinks", path()], () => ["canvas"], () => ["regen"],
    () => ["embed", pick(["ok", "ok", "throw", "short"])], () => ["addFail", pick([null, 0, 1, 2])], () => ["removeFail", pick([true, false])],
    () => ["blockCanvas", pick([true, false])],
  ];
  const own: (() => unknown[])[] = kind === "obsidian"
    ? [
      () => ["append", path(), content()], () => ["append", path(), content()], () => ["heading", path(), pick(["Part", "Ünit é", "a/b"]), "more\n"],
      () => ["search", pick(QUERIES)],
      () => ["answers", [pick([
        { status: 204 }, { status: 500, statusText: "Server Error", body: "boom <W>/Alpha.md" }, { status: 404, statusText: "Not Found" },
        { throws: "fetch failed" }, { status: 200, body: '[{"filename":"Alpha.md","score":1,"matches":[]}]' }, { status: 200, body: "not json" },
      ])]],
    ]
    : [() => ["watch"], () => ["emit", pick(["add", "change", "unlink"]), path()], () => ["emit", "change", pick(paths)], () => ["stopWatch"]];
  const out: unknown[][] = [["files"]];
  if (rnd() < 0.3) out.push(["embed", pick(["throw", "short"])]);
  if (rnd() < 0.2) out.push(["addFail", pick([0, 2])]);
  if (kind === "obsidian" && rnd() < 0.3) out.push(["answers", [pick([{ throws: "fetch failed" }, { status: 401 }])]]);
  out.push(["init"], ["files"], query(), ["canvas"]);
  if (kind !== "obsidian" && rnd() < 0.5) out.push(["watch"]);
  for (let i = 0; i < 30; i++) out.push(pick([...common, ...common, ...own])());
  out.push(["sync"], ["files"], ["stats"], query(), ["canvas"]);
  if (rnd() < 0.5) out.push(["dispose"], ["init"], ["stats"]);
  return out;
}

// One vault through its steps ------------------------------------------------
// SelfVault starts its watchers at once, and each stats its root before it
// watches: the order among neighbours is the file system's.
const unordered = (list: any[]) => {
  const out: any[] = [];
  for (let i = 0; i < list.length; ) {
    let j = i + 1;
    while (["watch", "close"].includes(list[i][0]) && list[j]?.[0] === list[i][0]) j++;
    out.push(...list.slice(i, j).sort((x, y) => (String(x[1]) < String(y[1]) ? -1 : 1)));
    i = j;
  }
  return out;
};
const strip = (key: string, value: unknown) => (key === "stack" ? undefined : value);
const clean = (root: string, value: unknown): any =>
  value === undefined ? null : JSON.parse(JSON.stringify(value, strip).split(root).join("<W>").replace(/\.\d+\.\d+\.[0-9a-f]+\.tmp/g, ".tmp"));
const fileRows = (rows: any[]) => rows.map((f) => [f.path, f.blobHash, f.mtimeMs, f.size, f.lang, f.kind]);

async function scenario(kind: Kind, files: File[], contents: number[], semantic: boolean | null, todo: unknown[][]) {
  const root = join(top, `w${marks}-${int(1e9)}`);
  mkdirSync(root);
  const put = (rel: string, text: string, later: number) => {
    const at = join(root, rel);
    mkdirSync(dirname(at), { recursive: true });
    writeFileSync(at, text);
    utimesSync(at, STAMP + later, STAMP + later);
  };
  files.forEach(([rel, type], i) => put(rel, TEXTS[type]![contents[i]! % TEXTS[type]!.length]!, 0));
  events = [];
  answers = [];
  watched = [];
  let embed = "ok";
  let addFail: number | null = null;
  let removeFail = false;
  let embeds = 0;
  let ids = 1;
  const embedding = {
    model: "test-model",
    dim: 2,
    embed: async (texts: string[]) => {
      events.push(["embed", texts]);
      embeds++;
      if (embed === "throw") throw new Error("embedding backend is down");
      return texts.slice(0, embed === "short" ? texts.length - 1 : texts.length).map((_, j) => new Float32Array([embeds, j]));
    },
  };
  const vectorStore = {
    ...(semantic === null ? {} : { semantic }),
    add: (vector: Float32Array, payload: unknown) => {
      events.push(["add", Array.from(vector), payload]);
      if (addFail !== null && addFail-- === 0) {
        addFail = null;
        throw new Error("vector store is full");
      }
      return ids++;
    },
    remove: (id: number) => {
      events.push(["remove", id]);
      if (removeFail) throw new Error("cannot remove");
    },
    search: (vector: Float32Array, k: number) => {
      events.push(["search", Array.from(vector), k]);
      // The vector added last, with its payload, and one without.
      return [{ id: 0, score: 0.9 }, ...lastPayloads.slice(-3).map((payload, i) => ({ id: i + 1, score: 0.8 - i / 10, payload }))];
    },
    clear: () => {},
  };
  const lastPayloads: unknown[] = [];
  const add = vectorStore.add;
  vectorStore.add = (vector, payload) => {
    const id = add(vector, payload);
    lastPayloads.push(payload);
    return id;
  };
  const deps = { id: `${kind}:test`, rootPath: root, embedding, vectorStore } as any;
  const make = () => {
    const vault: any = kind === "obsidian"
      ? new ObsidianVault({ ...deps, obsidian: { apiUrl: "http://127.0.0.1:27123", apiKey: "test-key" } })
      : new (kind === "unity" ? UnityProjectVault : kind === "self" ? SelfVault : DevKnowledgeVault)(deps);
    vault.onUpdate((p: any) => events.push(["update", p.vaultId, p.changedPaths]));
    return vault;
  };
  let vault = make();
  let disposed = false;
  const canvasPath = join(root, ".strada/vault/graph.canvas");
  const results: unknown[] = [];
  marked();
  for (const [op, a, b, c] of todo as [string, any, any, any][]) {
    let out: unknown = null;
    try {
      if (disposed && op === "init") {
        vault = make();
        disposed = false;
      }
      if (op === "embed") embed = a;
      else if (op === "addFail") addFail = a;
      else if (op === "removeFail") removeFail = a;
      else if (op === "answers") answers.push(...a);
      else if (op === "fsWrite") put(a, b, c);
      else if (op === "fsDel") {
        try { unlinkSync(join(root, a)); } catch { /* not there */ }
      } else if (op === "blockCanvas") {
        try { a ? (unlinkSync(canvasPath)) : rmdirSync(canvasPath); } catch { /* nothing there */ }
        if (a) mkdirSync(canvasPath, { recursive: true });
      } else if (disposed) out = "disposed";
      else if (op === "init") await vault.init();
      else if (op === "sync") out = { ...(await vault.sync()), durationMs: 0 };
      else if (op === "reindex") out = await vault.reindexFile(a);
      else if (op === "write") {
        await vault.writeFile(a, b);
        try { utimesSync(join(root, a.replaceAll("\\", "/")), STAMP + 7, STAMP + 7); } catch { /* the API took it */ }
      } else if (op === "append") out = await vault.appendNote(a, b);
      else if (op === "heading") out = await vault.appendToHeading(a, b, c);
      else if (op === "search") out = await vault.searchObsidian(a);
      else if (op === "read") out = await vault.readFile(a);
      else if (op === "query") out = await vault.query(a);
      else if (op === "stats") {
        const s = await vault.stats();
        out = [s.fileCount, s.symbolCount, s.chunkCount, s.lastIndexedAt === null ? null : "n", s.dbBytes > 0];
      } else if (op === "files") out = fileRows(vault.listFiles());
      else if (op === "symbols") out = await vault.findSymbolsByName(a, ...(b === null ? [] : [b]));
      else if (op === "callers") {
        const symbols = await vault.findSymbolsByName(a, 8);
        const asked = symbols.flatMap((s: any) => [s.symbolId, s.symbolId.replace(/\(.*$/, "")]);
        asked.push(`csharp::unresolved::${a}`, `x::Game.Player.${a}`, a, `${a}(int)`);
        const got = [];
        for (const id of asked) got.push([id, await vault.findCallers(id)]);
        out = got;
      } else if (op === "backlinks") out = await vault.listBacklinks(a);
      else if (op === "canvas") out = await vault.readCanvas();
      else if (op === "regen") await vault.regenerateCanvas();
      else if (op === "watch") {
        await vault.startWatch(100);
      } else if (op === "emit") {
        const target = join(root, b);
        const w = watched.find((w) => target === w.path || target.startsWith(`${w.path}/`));
        if (w) {
          w.handlers[a]!(target);
          await delay(400);
        }
        out = w !== undefined;
      } else if (op === "stopWatch") await vault.stopWatch();
      else if (op === "dispose") {
        disposed = true;
        await vault.dispose();
      }
      results.push({ ok: clean(root, out) });
    } catch (error: any) {
      results.push({ err: clean(root, { name: String(error?.name), message: String(error?.message) }) });
    }
    results.push(clean(root, { events: unordered(events.splice(0)), logs: logs() }));
  }
  if (!disposed) await vault.dispose();
  rmSync(root, { recursive: true, force: true });
  return results;
}

const alive = setInterval(() => {}, 1000);
const counts: [Kind, number][] = [["unity", 14], ["self", 10], ["knowledge", 5], ["obsidian", 20]];
for (const [kind, count] of counts) {
  for (let i = 0; i < count; i++) {
    const files = worlds[kind];
    const contents = files.map(() => int(3));
    const semantic = pick([true, true, true, false, null]);
    const todo = steps(kind);
    const results = await scenario(kind, files, contents, semantic, todo);
    const world = files.map(([rel, type], n) => [rel, TEXTS[type]![contents[n]! % TEXTS[type]!.length]]);
    rec.case(`${kind}-${i}`, "vault", { kind, world, semantic, steps: todo }, () => results);
  }
}
clearInterval(alive);
rec.write();
rmSync(top, { recursive: true, force: true });
rmSync(join(top, "..", `w4ret4-world-${process.pid}.log`), { force: true });
