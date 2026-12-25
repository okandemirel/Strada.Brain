// Records what `src/vault` does with folders, providers, vaults and a file watcher.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-retrieval/W4-RET3/record-world.ts \
//     rust/fixtures/sb-retrieval/W4-RET3/world.json
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import "./pin-home.ts";
import chokidar from "chokidar";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer, getLoggerSafe } from "../../../../src/utils/logger.js";
import * as policy from "../../../../src/vault/path-policy.js";
import { scanIndexableFiles, discoverUnityRoots } from "../../../../src/vault/discovery.js";
import { installWriteHook } from "../../../../src/vault/write-hook.js";
import { EmbeddingAdapter } from "../../../../src/vault/embedding-adapter.js";
import { summarizeSymbol } from "../../../../src/vault/symbol-summarizer.js";
import { VaultRegistry } from "../../../../src/vault/vault-registry.js";
import { VaultWatcher } from "../../../../src/vault/watcher.js";

const seed = Number(process.env.SB_SEED ?? 1);
const rnd = random(seed + 2000);
const int = (n: number) => Math.floor(rnd() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: int(max + 1) }, make);
const rec = recorder("W4-RET3");
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const top = realpathSync(mkdtempSync(join(tmpdir(), "w4ret3-world-")));
createLogger("debug", join(top, "..", `w4ret3-world-${process.pid}.log`));
// The ring holds a fixed number of lines: what is new is what follows the last mark.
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

type Entry = ["f" | "x" | "n" | "c" | "d" | "l", string, (string | number)?];
let worlds = 0;
function build(entries: Entry[]): string {
  const root = join(top, `w${worlds++}`);
  mkdirSync(root);
  for (const [kind, rel, data] of entries) {
    const at = join(root, rel);
    mkdirSync(dirname(at), { recursive: true });
    if (kind === "d") mkdirSync(at, { recursive: true });
    else if (kind === "l") symlinkSync(String(data), at);
    else {
      const bytes = kind === "f" ? String(data) : kind === "x" ? Buffer.from(String(data), "hex")
        : kind === "c" ? "a".repeat(Number(data)) + "é" : Buffer.alloc(Number(data), "a");
      writeFileSync(at, bytes);
      utimesSync(at, 1_600_000_000, 1_600_000_000);
    }
  }
  return root;
}
const mask = (root: string, value: unknown): any =>
  value === undefined ? null : JSON.parse(JSON.stringify(value).split(root).join("<W>"));
const at = (root: string, p: string) => p.replace("<W>", root);
const settle = async (root: string, call: () => Promise<unknown>) => {
  try {
    return { ok: mask(root, await call()) };
  } catch (error: any) {
    return { err: mask(root, { name: String(error?.name), message: String(error?.message) }) };
  }
};

// files -----------------------------------------------------------------------
const world: Entry[] = [
  ["f", "v/src/a.ts", "export const a = 1;\n"],
  ["f", "v/src/b.cs", "class B {}\n"],
  ["f", "v/docs/n.md", "# note\n"],
  ["f", "v/docs/Ünit é.md", "text\n"],
  ["f", "v/package.json", "{}"],
  ["f", "v/package-lock.json", "{}"],
  ["f", "v/secrets.json", "{}"],
  ["f", "v/.env", "X=1"],
  ["f", "v/empty.ts", ""],
  ["f", "v/big.ts.keep", "x"],
  ["n", "v/limit.ts", 2 * 1024 * 1024],
  ["n", "v/over.ts", 2 * 1024 * 1024 + 1],
  ["x", "v/nul.ts", "61620063"],
  ["x", "v/five.ts", "ff".repeat(5) + "61"],
  ["x", "v/six.ts", "ff".repeat(6) + "61"],
  ["c", "v/cut.ts", 8191],
  ["x", "v/surrogate.ts", "eda080".repeat(3)],
  ["f", "v/node_modules/m/i.ts", "x"],
  ["f", "v/.strada/k/n.md", "x"],
  ["f", "v/Library/x.cs", "x"],
  ["f", "v/sub/deep/er/z.hlsl", "x"],
  ["f", "v/pic.png", "x"],
  ["f", "v/noext", "x"],
  ["f", "outside/o.ts", "o"],
  ["f", "outside/dir/p.ts", "p"],
  ["l", "v/link.ts", "../outside/o.ts"],
  ["l", "v/linkdir", "../outside/dir"],
  ["l", "v/inlink", "src"],
  ["l", "v/dangling.ts", "nowhere.ts"],
  ["l", "vlink", "v"],
  ["d", "v/emptydir.ts"],
  ["f", "u/Assets/a.cs", "a"],
  ["f", "u/ProjectSettings/ProjectVersion.txt", "v"],
  ["f", "u/Packages/manifest.json", "{}"],
  ["f", "half/Assets/a.cs", "a"],
];
const rels = ["src/a.ts", "src/b.cs", "docs/n.md", "docs/Ünit é.md", "./src/a.ts", "src//a.ts", "src/../src/a.ts", "../outside/o.ts",
  "/etc/passwd", "\\x", "package.json", "package-lock.json", "secrets.json", ".env", "empty.ts", "limit.ts", "over.ts", "nul.ts",
  "five.ts", "six.ts", "cut.ts", "surrogate.ts", "node_modules/m/i.ts", ".strada/k/n.md", "sub/deep/er/z.hlsl", "pic.png", "noext",
  "link.ts", "linkdir/p.ts", "inlink/a.ts", "dangling.ts", "missing.ts", "src/a.ts/x.ts", "emptydir.ts", "src", "", ".", "..",
  "a\0.ts", "x".repeat(300) + ".ts", "Library/x.cs"];
{
  const root = build(world);
  const v = join(root, "v");
  for (const [i, rel] of rels.entries()) {
    const out = {
      info: await settle(root, () => policy.getIndexableFileInfo(v, rel)),
      read: await settle(root, () => policy.resolveSafeVaultReadPath(v, rel)),
      ancestor: await settle(root, () => policy.hasSymlinkAncestor(v, join(v, rel))),
      binary: await settle(root, () => policy.isLikelyBinaryFile(join(v, rel))),
    };
    rec.case(`file-${i}`, "file", { world, rel }, () => out);
  }
  const roots = ["<W>/v", "<W>/vlink", "<W>/v/src/a.ts", "<W>/missing", "v", "", "<W>/v/../v", "<W>/v/", "/" + "a".repeat(1025),
    "<W>/a\0b", "<W>/u", "<W>/v/linkdir", "<W>/v/inlink"];
  for (const [i, r] of roots.entries()) {
    const out = await settle(root, () => policy.resolveExistingVaultRoot(at(root, r)));
    rec.case(`root-${i}`, "root", { world, root: r }, () => out);
    for (const [j, allowed] of [["<W>/v"], ["<W>/v/src"], ["<W>"], ["<W>/missing", "<W>/u"], [], ["<W>/vlink"], ["/"]].entries()) {
      const ok = await settle(root, () => policy.isVaultRootAllowed(at(root, r), allowed.map((a) => at(root, a))));
      rec.case(`allowed-${i}-${j}`, "allowed", { world, root: r, allowed }, () => ok);
    }
  }
  for (const [i, dir] of ["v", "u", "half", "vlink", "missing", "v/src/a.ts", "outside"].entries()) {
    const scan = await settle(root, async () => {
      const found = await scanIndexableFiles(join(root, dir));
      return { files: found.files.sort((a, b) => (a.path < b.path ? -1 : 1)), unreadable: found.unreadable };
    });
    const unity = await settle(root, () => discoverUnityRoots(join(root, dir)));
    rec.case(`scan-${i}`, "scan", { world, dir }, () => ({ scan, unity }));
  }
}
const writes = ["new.ts", "src/new.ts", "n/e/w.md", "src/a.ts", "link.ts", "linkdir/new.ts", "inlink/new.ts", "dangling.ts",
  "src/a.ts/new.ts", "../up.ts", "/abs.ts", ".env", "node_modules/x.ts", "emptydir.ts", "x.png", "over.ts", "vlink/x.ts"];
for (const [i, rel] of writes.entries()) {
  const root = build(world);
  const v = join(root, "v");
  const bytes = rel === "over.ts" ? 2 * 1024 * 1024 + 1 : 4;
  const out = await settle(root, () => policy.prepareSafeVaultWritePath(v, rel, bytes));
  const after = mask(root, (await scanIndexableFiles(v)).files.map((f) => f.path).sort());
  rec.case(`prepare-${i}`, "prepare", { world, rel, bytes }, () => ({ out, after }));
}

// write hook ------------------------------------------------------------------
const hookPaths = ["src/a.ts", "<W>/src/a.ts", "<W>/../o.ts", "../o.ts", "<W>", "..x/a.ts"];
for (let i = 0; i < 24; i++) {
  const path = hookPaths[i % hookPaths.length]!;
  const fail = pick([false, false, true]);
  const slow = pick([false, true]);
  const logger = pick([true, false]);
  const events: unknown[] = [];
  const root = "/w/vault";
  const hook = installWriteHook({
    vault: {
      rootPath: root,
      reindexFile: async (rel: string) => {
        events.push(["reindex", rel]);
        await delay(slow ? 120 : 5);
        events.push(["reindexed", rel]);
        if (fail) throw new Error("boom");
        return true;
      },
    } as never,
    budgetMs: 40,
    logger: logger ? { debug: (message, meta) => events.push(["debug", message, meta]) } : undefined,
  });
  const out = await settle(root, () => hook.afterWrite(at(root, path)));
  events.push(["returned"]);
  await delay(150);
  rec.case(`hook-${i}`, "hook", { path, fail, slow, logger, budget: 40 }, () => ({ out, events: mask(root, events) }));
}

// embedding adapter -----------------------------------------------------------
logs();
for (let i = 0; i < 50; i++) {
  const events: unknown[] = [];
  const dim = pick([4, 4, 4, 20_000_000]);
  const batch = pick([1, 2, 3, 0, -1, 2.7, null]);
  const count = pick([0, 1, 2, 5, 7]);
  const replies = Array.from({ length: 12 }, () => pick(["ok", "ok", "ok", "ok", "short", "long", "throw", "empty"]));
  const semantic = pick([true, false, null]);
  let call = 0;
  let nextId = 100;
  const provider = {
    model: "m",
    dim,
    embed: async (texts: string[]) => {
      events.push(["embed", texts]);
      const reply = replies[call++ % replies.length];
      if (reply === "throw") throw new Error("embed failed");
      const n = reply === "short" ? texts.length - 1 : reply === "long" ? texts.length + 1 : reply === "empty" ? 0 : texts.length;
      return Array.from({ length: n }, (_, j) => new Float32Array([call, j]));
    },
  };
  const store = {
    add: (vector: Float32Array, payload: unknown) => {
      events.push(["add", [...vector], payload]);
      return nextId++;
    },
    remove: (id: number) => events.push(["remove", id]),
    search: (vector: Float32Array, k: number) => {
      events.push(["search", [...vector], k]);
      return [{ id: 1, score: 0.5 }];
    },
    clear: () => {},
    ...(semantic === null ? {} : { semantic }),
  };
  const chunks = Array.from({ length: count }, (_, j) => ({ chunkId: pick([`c${j}`, `c${j}`, "same"]), content: `t${j}` }));
  const adapter = new EmbeddingAdapter(provider, store as never, batch === null ? {} : { batchSize: batch });
  const out = {
    upsert: await settle(top, () => adapter.upsertBatch(chunks)),
    search: await settle(top, () => adapter.search("q", 3)),
    semantic: adapter.isSemantic(),
    events,
    logs: logs(),
  };
  adapter.remove(7);
  rec.case(`adapter-${i}`, "adapter", { dim, batch, chunks, replies, semantic }, () => out);
}

// summarizer ------------------------------------------------------------------
for (let i = 0; i < 40; i++) {
  const lines = some(8, () => pick(["", "  ", "int x;", "😀".repeat(rnd() < 0.3 ? 2001 : int(30)), "}", "\r", "\u00a0"]));
  const body = lines.join("\n");
  const symbol = { name: pick(["Run", "é"]), kind: pick(["method", "class"]), path: "a.cs",
    startLine: pick([1, 2, 0, -2, 5]), endLine: pick([0, 1, 3, 100, -1]) };
  const reply = pick(["A summary.", "  padded \n", "", "   ", "é😀".repeat(200), null]);
  const events: unknown[] = [];
  const provider = {
    name: "fake",
    capabilities: {},
    chat: async (system: string, messages: unknown, tools: unknown) => {
      events.push(["chat", system, messages, tools]);
      if (reply === null) throw new Error("down");
      return { text: reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  };
  const out = await settle(top, () => summarizeSymbol({ provider: provider as never }, symbol, async (p) => {
    events.push(["read", p]);
    return body;
  }));
  logs();
  rec.case(`summary-${i}`, "summary", { body, symbol, reply }, () => ({ out, events }));
}

// registry --------------------------------------------------------------------
const registryWorld: Entry[] = [["d", "a/inner"], ["d", "b"], ["d", "ab"], ["f", "file.txt", "x"], ["l", "la", "a"], ["d", "out/c"]];
const vaultIds = ["unity:aaaa", "self:bbbb", "unity:cccc", "dev:aaaa", "memory", "unity"];
const vaultRoots = ["<W>/a", "<W>/a/inner", "<W>/b", "<W>/la", "<W>/ab", "<W>/missing", "<W>"];
const vaultSpec = () => ({ id: pick(vaultIds), kind: pick(["unity-project", "self", "framework"]), root: pick(vaultRoots), failDispose: rnd() < 0.2 });
for (let i = 0; i < 80; i++) {
  const root = build(registryWorld);
  const events: unknown[] = [];
  const specs = Array.from({ length: 1 + int(5) }, vaultSpec);
  const vaults = specs.map((s, n) => ({
    n,
    id: s.id,
    kind: s.kind,
    rootPath: at(root, s.root),
    dispose: async () => {
      events.push(["dispose", n]);
      if (s.failDispose) throw new Error(`cannot dispose ${at(root, s.root)}`);
    },
  }));
  const registry = new VaultRegistry();
  const offs: (() => void)[] = [];
  const which = (v: any) => (v ? v.n : null);
  const allowed = pick([["<W>/a"], ["<W>"], ["<W>/b", "<W>/ab"], [], null]);
  let made = 0;
  const ops: unknown[][] = [];
  const results: unknown[] = [];
  const op = (): unknown[] => pick<() => unknown[]>([
    () => ["register", int(vaults.length)],
    () => ["register", int(vaults.length), pick(["My Vault", "other", "İ", "my vault"])],
    () => ["unregister", pick(vaultIds)],
    () => ["get", pick(vaultIds)],
    () => ["name", pick(vaultIds)],
    () => ["resolve", pick([...vaultIds, "unity-project", "self", "framework", "aaaa", "bbbb", "MY VAULT", "i̇", "OTHER", "nope", ""])],
    () => ["ids"],
    () => ["list"],
    () => ["forPath", pick(["<W>/a/x.ts", "<W>/a/inner/y.ts", "<W>/ab/z", "<W>/a", "<W>/la/x", "<W>/nowhere/x", "a/x.ts", "inner/q", "x"]),
      pick([undefined, "<W>", "<W>/a"])],
    () => ["listen"],
    () => ["unlisten", int(3)],
    () => ["factory", pick([true, false])],
    () => ["create", pick([...vaultRoots, "rel", "<W>/file.txt", "<W>/out/c", ""])],
    () => ["track", int(vaults.length), pick([null, "plain", "at <W>/a/x failed", "/home/someone/p " + "é".repeat(300), "é".repeat(198) + "😀x"])],
    () => ["state", pick(vaultIds)],
    () => ["disposeAll"],
  ])();
  let listeners = 0;
  for (let j = 0; j < 30; j++) ops.push(j === 0 && rnd() < 0.6 ? ["factory", true] : op());
  for (const [name, a, b] of ops as [string, any, any][]) {
    let out: unknown = null;
    try {
      if (name === "register") registry.register(vaults[a] as never, b);
      else if (name === "unregister") registry.unregister(a);
      else if (name === "get") out = which(registry.get(a));
      else if (name === "name") out = registry.getName(a) ?? null;
      else if (name === "resolve") out = which(registry.resolve(a));
      else if (name === "ids") out = registry.ids();
      else if (name === "list") out = registry.list().map(which);
      else if (name === "forPath") out = which(registry.resolveVaultForPath(at(root, a), b === undefined ? root + "/b" : at(root, b)));
      else if (name === "listen") {
        const n = listeners++;
        offs.push(registry.onRegister((v: any) => events.push(["heard", n, v.n ?? v.id])));
      } else if (name === "unlisten") offs[a]?.();
      else if (name === "factory") {
        registry.setFactory({
          createVault: async (rootPath: string) => {
            events.push(["createVault", rootPath]);
            if (!a) throw new Error(`no vault at ${rootPath}`);
            const n = made++;
            return { n: 100 + n, id: `made:${n}`, kind: "unity-project", rootPath, dispose: async () => void events.push(["dispose", 100 + n]) } as never;
          },
          ...(allowed === null ? {} : { allowedRootPaths: allowed.map((p) => at(root, p)) }),
        });
      } else if (name === "create") out = which(await registry.createAndRegister(at(root, a)));
      else if (name === "track") {
        const init = b === null ? Promise.resolve() : Promise.reject(new Error(at(root, b)));
        registry.trackInit(vaults[a] as never, init);
        out = registry.getInitState(vaults[a]!.id);
      } else if (name === "state") out = registry.getInitState(a) ?? null;
      else if (name === "disposeAll") await registry.disposeAll();
      await delay(0);
      results.push({ ok: out });
    } catch (error: any) {
      results.push({ err: { name: error.name, message: error.message } });
    }
    results.push({ events: events.splice(0), logs: logs() });
  }
  rec.case(`registry-${i}`, "registry", { world: registryWorld, vaults: specs, allowed, ops: ops.map((o) => o.map((x) => x ?? null)) }, () => mask(root, results));
}

// watcher ---------------------------------------------------------------------
const watchWorld: Entry[] = [["f", "v/a.ts", "a"], ["f", "v/sub/b.md", "b"], ["f", "v/pic.png", "p"], ["f", "outside/x.ts", "x"],
  ["l", "v/linked", "../outside"], ["f", "single.ts", "s"]];
const eventPaths = ["a.ts", "sub/b.md", "pic.png", "linked/x.ts", "new.cs", "node_modules/y.ts", "Library/z.cs", ".obsidian/w.md",
  ".env", "gone/deep.ts", "Z.ts", "é.ts", "😀.ts", "\uff01.ts", "sub\\c.ts", "x/bin/q.ts", "package-lock.json"];
const probes: [string, boolean | null][] = [["", false], ["..", false], ["a.ts", true], ["pic.png", true], ["pic.png", false],
  ["pic.png", null], ["node_modules", false], ["a/Temp/b", true], ["sub", false], [".strada", false], ["..hidden", true], ["secrets.json", true]];
const alive = setInterval(() => {}, 1000);
const realWatch = chokidar.watch;
for (let i = 0; i < 26; i++) {
  const root = build(watchWorld);
  const file = i % 9 === 8;
  const rootPath = file ? join(root, "single.ts") : join(root, "v");
  const events: unknown[] = [];
  let handlers: Record<string, (arg?: unknown) => void> = {};
  let ignored: any;
  const poll = pick([undefined, 0, 25]);
  const env = pick([undefined, undefined, "40", "abc", "-1", ""]);
  if (env === undefined) delete process.env.VAULT_WATCH_POLL_INTERVAL_MS;
  else process.env.VAULT_WATCH_POLL_INTERVAL_MS = env;
  const readyAfter = i === 3 ? null : pick([0, 0, 10]);
  chokidar.watch = ((path: string, options: any) => {
    events.push(["watch", path, options.ignoreInitial, options.followSymlinks, options.usePolling, options.interval ?? null]);
    ignored = options.ignored;
    const fake = {
      on: (event: string, handler: any) => ((handlers[event] = handler), fake),
      once: (event: string, handler: any) => {
        handlers[event] = handler;
        if (readyAfter !== null) setTimeout(() => handlers["ready"]!(), readyAfter);
        return fake;
      },
      close: async () => void events.push(["close"]),
    };
    return fake as never;
  }) as never;
  const batchMs = pick([0, 0, 150]);
  const failBatch = rnd() < 0.2;
  const debounce = 100;
  const maxWait = pick([undefined, 250]);
  const watcher = new VaultWatcher({
    root: rootPath,
    debounceMs: debounce,
    maxWaitMs: maxWait,
    pollIntervalMs: poll,
    readyTimeoutMs: readyAfter === null ? 60 : undefined,
    onBatch: async (paths) => {
      events.push(["batch", paths]);
      if (batchMs) await delay(batchMs);
      events.push(["batched"]);
      if (failBatch) throw new Error("batch failed");
    },
  });
  await watcher.start();
  events.push(["started"]);
  const probed = probes.map(([p, isFile]) =>
    ignored(join(rootPath, p), isFile === null ? undefined : { isFile: () => isFile }));
  // Each step waits a whole number of 50 ms beats away from the debounce's edges.
  const steps: unknown[][] = [];
  for (let j = 0; j < 9; j++) {
    steps.push(pick<() => unknown[]>([
      () => ["add", pick(eventPaths)],
      () => ["change", pick(eventPaths)],
      () => ["unlink", pick(eventPaths)],
      () => ["add", pick(eventPaths)],
      () => ["wait", pick([30, 180, 330])],
      () => ["error", pick(["ENOSPC", "EMFILE", null])],
    ])());
  }
  for (const [kind, arg] of steps as [string, any][]) {
    if (kind === "wait") await delay(arg);
    else if (kind === "error") {
      handlers["error"]!(arg === null ? "odd failure" : Object.assign(new Error(`${arg}: limit`), { code: arg }));
    } else {
      handlers[kind]!(file ? rootPath : join(rootPath, arg));
      // The event's own file-system checks finish before the next step.
      await delay(5);
    }
  }
  const stopAfter = pick([0, 180, 600]);
  await delay(stopAfter);
  events.push(["stopping"]);
  await watcher.stop();
  events.push(["stopped"]);
  await delay(400);
  const found = logs();
  rec.case(`watcher-${i}`, "watcher",
    { world: watchWorld, file, poll: poll ?? null, env: env ?? null, readyAfter, batchMs, failBatch, debounce, maxWait: maxWait ?? null, steps: steps.map((s) => [s[0], s[1] ?? null]), probes, stopAfter },
    () => mask(root, { events, probed, logs: found }));
}
chokidar.watch = realWatch;
clearInterval(alive);

rec.write();
rmSync(top, { recursive: true, force: true });
rmSync(join(top, "..", `w4ret3-world-${process.pid}.log`), { force: true });
