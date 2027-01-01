// The checker's inputs for the web surface where Windows differs: the workspace routes, the static
// files and the attachment store, asked for by drives, backslashes, trailing dots, streams, device
// names and another case. What is answered is the system's own, so Windows has its own recording
// beside this one. Nothing listens: the handlers are given a response that keeps what it is told.
import { mkdirSync, mkdtempSync, closeSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { Writable } from "node:stream";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { maskDir, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
// The order of these imports matters.
import "../../../../src/core/database-backup.js";
import { WebChannel } from "../../../../src/channels/web/channel.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { handleWorkspaceRoute, isPathSafe } from "../../../../src/dashboard/workspace-routes.js";
import { WebAttachmentStore, attachmentSpoolDir } from "../../../../src/channels/web/web-attachment-store.js";

createLogger("error", join(process.env.HOME!, "w10win2.log"));
const r = recorder("W10-WIN2");

const base = realpathSync.native(mkdtempSync(join(tmpdir(), "w10win2-")));
const root = join(base, "project");
for (const file of [
  "project/Assets/Game.cs", "project/Assets/zeta/x.txt", "project/Assets/Alpha.cs", "project/Assets/beta.cs", "project/Assets/_x.cs", "project/Docs/readme.md", "project/a b.txt", "project/.env", "project/node_modules/p/i.js",
  "project/big.bin", "outside/o.txt", "static/index.html", "static/assets/app.js", "static/assets/style.CSS", "static/favicon.ico", "static/noext", "static-else/x.js", "secret.txt",
]) {
  const at = join(base, file);
  mkdirSync(dirname(at), { recursive: true });
  writeFileSync(at, `<${file}>`);
}
symlinkSync(join(base, "outside"), join(root, "away"), "dir");
symlinkSync(join(root, "Docs"), join(root, "docs-link"), "dir");
symlinkSync(join(root, ".env"), join(root, "plain.txt"), "file");

/** `$V` is the drive of the project on Windows, so that `$V:x` is beside it on every machine. */
const drive = process.platform === "win32" ? root.slice(0, 1) : "C";
const here = (text: string): string => text.replaceAll("$V", () => drive).replaceAll("$T", () => root).replaceAll("$B", () => base);
const masked = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null), (_, v) => (typeof v === "string" ? maskDir(maskDir(v, root), base, "$B").replaceAll(`"path":"${drive}:`, '"path":"$V:') : v));

/** A response that keeps the status, the content type and the body. */
class Kept extends Writable {
  status = 0;
  type: unknown;
  body = "";
  writeHead(status: number, headers: Record<string, unknown> = {}) {
    this.status = status;
    this.type = headers["Content-Type"];
    return this;
  }
  override _write(chunk: Buffer, _: unknown, done: () => void) {
    this.body += chunk.toString("utf8");
    done();
  }
}
const answered = async (call: (res: Kept) => unknown) => {
  const res = new Kept();
  const closed = new Promise((done) => res.on("close", done));
  await call(res);
  await closed;
  return { status: res.status, type: res.type ?? null, body: masked(res.body) };
};

const PATHS = [
  "Docs\\readme.md", "Docs/readme.md", "docs/README.MD", "Docs/readme.md.", "Docs/readme.md. .", "Docs/readme.md ", "Docs/readme.md::$DATA", "Docs/readme.md:s", "Docs./readme.md", "Docs\\.\\readme.md", "Docs\\..\\a b.txt", "a b.txt",
  ".ENV", ".env.", ".env ", ".env::$DATA", ".env:x:y", "Docs\\..\\.env", "plain.txt", "node_modules\\p\\i.js", "NODE_MODULES/p/i.js", "node_modules./p", "node_modules:x", "$V:Docs/readme.md", "$V:", "Q:Docs/readme.md", "Q:\\elsewhere\\x.md", "q:/elsewhere/x.md", "Q:x", "Q:",
  "$T\\Docs\\readme.md", "$T/Docs/readme.md", "$T", "$T\\", "$B\\secret.txt", "\\\\srv\\share\\x", "//srv/share/x", "\\\\?\\$T\\Docs", "/Docs/readme.md", "\\Docs\\readme.md", "\\", "/", ".", ".\\", "..", "..\\project", "a..b", "nul", "NUL.md", "Docs/con", "Docs\\aux.md",
  "Docs/a<b.md", "Docs/a*b.md", "Docs/a|b.md", "Docs/a?b.md", "Docs/a\"b.md", "Docs\\", "Docs/", "Docs", "DOCS", "Docs.", "missing\\x.md", "missing", "Docs/readme.md/x.md", "Docs/readme.md\\", "Assets", "assets", "Assets\\", "away", "away\\o.txt", "docs-link", "docs-link\\readme.md", "DOCS-LINK/README.md",
  "1/2/3/4/5/6/7/8/9/10/11/12/13/14/15/16/17/18/19/20/21", "1\\2\\3\\4\\5\\6\\7\\8\\9\\10\\11\\12\\13\\14\\15\\16\\17\\18\\19\\20\\21", "a\0b",
];
for (const path of PATHS) {
  r.case(`safe ${path}`, "safe", path, () => masked(isPathSafe(here(path), root)));
  for (const kind of ["file", "files"]) {
    await r.caseAsync(`${kind} ${path}`, kind, path, () =>
      answered((res) => handleWorkspaceRoute(`/api/workspace/${kind}?path=${encodeURIComponent(here(path))}`, "GET", {} as never, res as never, root)));
  }
}

const channel = new WebChannel(0, 0, {}) as any;
channel.staticDir = join(base, "static");
for (const url of [
  "/", "/index.html", "/INDEX.HTML", "/index.html.", "/index.html::$DATA", "/index.html:x", "/index.html/", "/index.html\\", "/assets/app.js", "/assets/app.js?v=1", "/assets\\app.js", "/assets%5Capp.js", "/Assets/App.js", "/assets/app.JS", "/assets/app.js.", "/assets/app.js%20",
  "/assets/style.CSS", "/assets/style.css", "/assets", "/assets/", "/assets/../index.html", "/assets\\..\\..\\secret.txt", "/../secret.txt", "/..\\secret.txt", "/../static/noext", "/..\\static\\noext", "/../static-else/x.js", "/..\\static-else\\x.js", "/../static",
  "/%2e%2e/secret.txt", "/C:/x", "/C:\\x", "/C:secret.txt", "//srv/x.js", "/noext", "/favicon.ico", "/nul", "/con.js", "/assets/aux.js", "/a*b.js", "/a|b.js", "/admin/dashboard", "/admin\\x.js",
]) {
  await r.caseAsync(`static ${url}`, "static", url, () =>
    answered((res) => channel.handleHttp({ method: "GET", url, headers: { host: "127.0.0.1:3000" }, socket: { remoteAddress: "127.0.0.1" } }, res)));
}

for (const db of ["a\\b\\web.db", "a/b/web.db", "C:\\x\\web.db", "web.db", "a\\web.db\\", "C:web.db", "a/we b.db", ":memory:"]) {
  r.case(`spool ${db}`, "spool", db, () => attachmentSpoolDir(db));
}
const SOURCES = ["$T\\big.bin", "$T/big.bin", "$T/BIG.BIN", "$T\\big.bin.", "$T/big.bin.", "$T/big.bin ", "$T\\Docs\\..\\big.bin", "$T/Docs/../big.bin", "$T/big.bin::$DATA", "$T/big.bin:x", "$T", "$T/", "$T/missing", "$T/plain.txt", "$T/docs-link/readme.md", "$T/DOCS-LINK/README.MD", "$T/nul", "$T/a*b"];
// `taken` is a file, so no copy can be kept there and the caller's own path is.
writeFileSync(join(base, "taken"), "");
for (const [spool, inline] of [["spool", 4], ["taken", 4], ["spool", 4096]] as const) {
  for (const path of SOURCES) {
    r.case(`attach ${spool} ${inline} ${path}`, "attach", { spool, inline, path }, () => {
      const store = new WebAttachmentStore(":memory:", 60_000, 10, inline, join(base, spool));
      try {
        const token = store.register({ name: "n", path: here(path) });
        const entry = store.get(token)!;
        const opened = store.openStoredFile(entry);
        if (opened) closeSync(opened.fd);
        return masked({
          path: entry.path?.replace(token, "TOKEN") ?? null, retained: entry.retained ?? false, data: entry.data?.toString("utf8") ?? null,
          size: entry.sizeBytes ?? null, checksum: entry.checksum ?? null, opens: opened?.sizeBytes ?? null,
        });
      } finally {
        store.close();
      }
    });
  }
}
r.write();
channel.attachmentStore.close();
rmSync(base, { recursive: true, force: true });
process.exit(0);
