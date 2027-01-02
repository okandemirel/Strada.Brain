// Records the original's workspace refusals of a file system that refuses, and the query the
// vault search route hands a vault for filters holding half of a character. Run from the
// repository root:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-WEB1/routes.ts \
//     rust/fixtures/sb-web/W12-WEB1/routes.json
//
// The refusals need a user the permission bits hold: run as root, the script drops to `nobody`
// around those requests. The `/proc` rows are Linux's own.
import { spawn } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";

const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
(await load("utils/logger")).createLogger("error", join(tmpdir(), "record.log"));
const { handleWorkspaceRoute, handleWorkspaceRoutes } = await load("dashboard/workspace-routes");
const workspace = handleWorkspaceRoutes ?? handleWorkspaceRoute;
const { handleVaultRoutes } = await load("dashboard/server-vault-routes");
const { VaultRegistry } = await load("vault/vault-registry");

function answer(start: (res: any) => boolean): Promise<[number, string]> {
  return new Promise((done) => {
    let status = 0;
    const res = {
      headersSent: false,
      setHeader() {},
      getHeader() { return undefined; },
      writeHead(code: number) { status = code; return this; },
      end(body?: string | Buffer) { done([status || 200, String(body ?? "")]); },
    };
    if (!start(res)) done([0, ""]);
  });
}
const request = (body: string) => Object.assign(Readable.from([Buffer.from(body)]), { headers: {}, socket: { remoteAddress: "127.0.0.1" } });

const list = (path: string) => `/api/workspace/files?path=${path}`;
const file = (path: string) => `/api/workspace/file?path=${path}`;
const ask = (root: string, url: string) => answer((res) => workspace(url, "GET", request(""), res, root));

// A directory and a file the permission bits close.
const root = realpathSync(mkdtempSync("/tmp/sb-web12-"));
chmodSync(root, 0o755);
mkdirSync(join(root, "locked"));
writeFileSync(join(root, "locked.txt"), "x\n");
writeFileSync(join(root, "open.txt"), "y\n");
chmodSync(join(root, "open.txt"), 0o644);
chmodSync(join(root, "locked"), 0);
chmodSync(join(root, "locked.txt"), 0);
const superuser = process.getuid?.() === 0;
if (superuser) process.seteuid!(65534);
const locked = [];
for (const url of [list("locked"), file("locked.txt"), file("open.txt")]) locked.push({ url, answer: await ask(root, url) });
if (superuser) process.seteuid!(0);
chmodSync(join(root, "locked"), 0o755);

// What Linux refuses whoever asks: a process that has ended and was not waited for has a `net`
// folder that cannot be listed, and a process's own memory cannot be read from its start.
const linux = [];
if (process.platform === "linux") {
  const parent = spawn("sh", ["-c", "true & echo $!; exec sleep 60"]);
  const ended = await new Promise<string>((done) => parent.stdout!.once("data", (data) => done(String(data).trim())));
  const { readFileSync } = await import("node:fs");
  for (let i = 0; i < 6000 && !/\) Z /.test(readFileSync(`/proc/${ended}/stat`, "utf-8")); i++) await new Promise((next) => setTimeout(next, 10));
  for (const [base, url] of [["ended", list("net")], ["self", file("mem")], ["sys", file("drop_caches")]] as const) {
    const at = base === "ended" ? `/proc/${ended}` : base === "self" ? "/proc/self" : "/proc/sys/vm";
    linux.push({ root: base, url, answer: await ask(at, url) });
  }
  parent.kill("SIGKILL");
}

// The vault search route over a vault that answers with the query it was given.
const registry = new VaultRegistry();
let asked: string | null = null;
registry.register({
  id: "generic:11111111", kind: "framework", rootPath: "/invented",
  init: async () => {}, dispose: async () => {}, onUpdate: () => () => {},
  query: async (q: unknown) => { asked = JSON.stringify(q); return { hits: [], budgetUsed: 0, truncated: false }; },
});
const vault = [];
for (const body of [
  '{"text":"q","langFilter":["typescript","\\ud800","a\\udfffb"],"focusFiles":["\\udc00.ts"," \\ud83d ","ok.ts"]}',
  '{"text":"q","langFilter":["\\ud800"],"focusFiles":["\\ud83d\\ude00.ts","\\ude00\\ud83d"]}',
  '{"text":"\\ud800 q","pathGlob":" src/\\udc00** ","focusFiles":["",5,"\\ufffd"]}',
]) {
  asked = null;
  const url = "/api/vaults/generic%3A11111111/search";
  const [status] = await answer((res) => handleVaultRoutes(url, "POST", request(body), res, { vaultRegistry: registry }));
  vault.push({ body, status, asked });
}
writeFileSync(process.env.SB_REPLAY_OUT!, `${JSON.stringify({ locked, linux, vault }, null, 1)}\n`);
process.exit(0);
