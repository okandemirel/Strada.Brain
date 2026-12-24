// The recorded scenarios. Invented data throughout.
import type { Step } from "./world.js";

const table = (name: string, n = 2): string[] => [
  "CREATE TABLE t (id INTEGER PRIMARY KEY, payload TEXT)",
  ...Array.from({ length: n }, (_, i) => `INSERT INTO t (payload) VALUES ('${name}-${i}')`),
];
const db = (rel: string, n = 2, mode?: string): Step =>
  ["db", rel, table(rel.split("/").pop()!.replace(".db", ""), n), ...(mode ? [mode] : [])] as Step;

const HOMES = ["--strada-home", "$T/home", "--user-home", "$T/user"];
const BACKUP: Step = ["backup", ["--source", "$T/memory", "--dest", "$T/out", ...HOMES]];
const backup = (...more: string[]): Step => ["backup", [...(BACKUP[1] as string[]), ...more]];
const restore = (...more: string[]): Step => ["restore", ["--backup-dir", "$T/out", ...more]];
const INTO = ["--memory-root", "$T/new/memory", "--strada-home", "$T/new/home", "--user-home", "$T/new/user"];
const see: Step[] = [["tree", "memory"], ["tree", "home"]];

const attachments = (rows: string[]): Step => [
  "db",
  "memory/web-attachments.db",
  [
    "CREATE TABLE web_attachments (token TEXT PRIMARY KEY, path TEXT, retained INTEGER, byte_size INTEGER, checksum TEXT)",
    ...rows.map((values) => `INSERT INTO web_attachments VALUES (${values})`),
  ],
];
/** The table as SQLite lets anyone make it: no column has a type. */
const untyped = (...rows: string[]): Step => [
  "db",
  "memory/web-attachments.db",
  [
    "DROP TABLE IF EXISTS web_attachments",
    "CREATE TABLE web_attachments (token, path, retained)",
    ...rows.map((values) => `INSERT INTO web_attachments VALUES (${values})`),
  ],
];
const SPOOL = "memory/web-attachment-blobs/web-attachments";
// sha256 of "staged bytes"
const STAGED = "a9228f1bda65e64e61f866520f7439e2e7a549dd27b47abf29e1b76dbb93b404";

const small: Step[] = [db("memory/tasks.db"), db("home/hub-owners.db")];
const backedUp: Step[] = [...small, BACKUP, ["sidecars", "out"]];
/** A backup, one edit of its manifest, a restore of it. */
const edited = (name: string, ...edit: unknown[]): [string, Step[]] => [
  `manifest ${name}`,
  [...small, BACKUP, ["edit", "out", ...edit] as Step, restore(), ...see],
];

export const scenarios: [string, Step[]][] = [
  [
    "a whole installation, backed up and restored in place and into other roots",
    [
      db("memory/memory.db"), db("memory/learning.db", 40), db("memory/zz-new-thing.db"), db("memory/Upper.db"),
      db("memory/agentdb/memory.db"), db("memory/agents/b/memory.db"), db("memory/agents/a/memory.db"),
      db("home/hub-owners.db"), db("home/later.db"), db("user/.strada/trusted-skills.db"),
      db("project/.strada/delivery-packages.db"), db("memory/plain.db", 1, "delete"),
      ["file", "memory/agentdb/hnsw/index.bin", "cache"],
      ["file", "memory/notes.txt", "not a database"],
      ["file", `${SPOOL}/b-token`, "bytes of b"], ["file", `${SPOOL}/A-token`, "bytes of A"],
      ["file", `${SPOOL}/a_token`, "bytes of a"], ["file", `${SPOOL}/incoming/half`, "half"],
      ["chmod", `${SPOOL}/A-token`, 0o644],
      attachments([`'A-token', '$T/${SPOOL}/A-token', 1, 10, NULL`, `'ref', '/elsewhere/file', 0, 1, NULL`]),
      backup("--project-root", "$T/project", "--timestamp", "20260101_010203"),
      ["tree", "out"],
      ["sidecars", "out"],
      restore("--project-root", "$T/new/project", ...INTO, "--dry-run"),
      restore("--project-root", "$T/new/project", ...INTO),
      ["tree", "new"],
      ["file", "memory/memory.db-wal", "stale"],
      ["rm", "memory/learning.db"],
      restore(),
      ["tree", "memory"], ["tree", "home"], ["tree", "project"], ["tree", "tmp"],
    ],
  ],
  [
    "arguments",
    [
      ["backup", []],
      ["backup", ["--source"]],
      ["backup", ["--source", "--dest", "x"]],
      ["backup", ["--source=", "--dest=$T/out"]],
      ["backup", ["stray", "--allow-missing-blobs", "--dest", "$T/out"]],
      ["backup", ["--=x", "--source=$T/memory"]],
      ["restore", []],
      ["restore", ["--archive"]],
      ["restore", ["--archive", "--dry-run"]],
      ["restore", ["--archive=", "--backup-dir="]],
      ["restore", ["positional"]],
      ["restore", ["--bogus", "1"]],
      ["restore", ["--=x"]],
      ["restore", ["--archive", "a", "--backup-dir", "b"]],
      ["restore", ["--backup-dir", "$T/nope"]],
      ["restore", ["--archive", "$T/nope.tar.gz"]],
      ["file", "plain", "x"],
      ["restore", ["--backup-dir", "$T/plain"]],
      ["dir", "empty/sub"],
      ["restore", ["--backup-dir", "$T/empty"]],
    ],
  ],
  [
    "nothing to back up, then nothing to restore",
    [BACKUP, ["tree", "out"], restore(), ["edit", "out", ["roots"], {}], restore()],
  ],
  [
    "lists",
    [
      db("memory/tasks.db"), db("memory/b.db"), db("memory/B.db"), ["file", "memory/x.db-wal", ""],
      ["dir", "memory/folder.db"], db("memory/agents/x/memory.db"), ["dir", "memory/agents/y.db"],
      ["link", "memory/agentdb", "memory/agents"], ["link", "memory/agents/loop", "memory"],
      ["list", "memory", ["tasks.db", "missing.db"], ["agentdb", "agents"]],
      ["list", "memory", [], []],
      ["list", "nope", ["tasks.db"], []],
    ],
  ],
  [
    "a source that is not a database",
    [...small, ["file", "memory/bad.db", "this is not a database, however it is named"], BACKUP, ["tree", "out"]],
  ],
  [
    "a destination that is a file",
    [...small, ["file", "out", "x"], BACKUP],
  ],
  [
    "a backup over an earlier one",
    [...small, BACKUP, db("memory/later.db"), ["db", "memory/tasks.db", ["INSERT INTO t (payload) VALUES ('new')"]], BACKUP, ["tree", "out"]],
  ],
  [
    "roots that are one directory",
    [
      db("home/tasks.db"), db("home/trusted-skills.db"), db("home/.strada/delivery-packages.db"), ["link", "spelling", "home"],
      ["backup", ["--source", "$T/home", "--dest", "$T/out", "--strada-home", "$T/spelling", "--user-home", "$T/user", "--project-root", "$T/home"]],
      ["tree", "out"],
    ],
  ],
  [
    "a spool and a tree moved behind links",
    [
      ["link", "memory/agentdb", "volume/agentdb"], db("volume/agentdb/memory.db"),
      ["link", "memory/web-attachment-blobs", "volume/blobs"], ["file", "volume/blobs/web-attachments/tok", "spooled"],
      db("memory/tasks.db"), BACKUP, ["tree", "out"], ["rm", "volume/agentdb/memory.db"], restore(),
      ["tree", "memory"], ["tree", "volume"],
    ],
  ],
  [
    "a database linked from another root",
    [
      db("memory/tasks.db"), ["link", "home/hub-owners.db", "memory/tasks.db"],
      ["link", "memory/agentdb/memory.db", "memory/tasks.db"], ["link", "home/elsewhere.db", "outside/e.db"], db("outside/e.db"),
      BACKUP, ["tree", "out"], ["rm", "home/hub-owners.db"], ["rm", "memory"],
      restore(), ...see,
      restore(...INTO), ["tree", "new"],
      ["rm", "home/hub-owners.db"], ["file", "home/hub-owners.db", "mine"], restore(), ...see,
      ["rm", "home/hub-owners.db"], ["link", "home/hub-owners.db", "outside/e.db"], restore(),
      ["rm", "home/hub-owners.db"], ["dir", "home/hub-owners.db"], restore(),
    ],
  ],
  [
    "a link that cannot be put back",
    [
      db("memory/tasks.db"), ["link", "home/links/hub-owners.db", "memory/tasks.db"], ["link", "home/hub-owners.db", "memory/tasks.db"],
      db("home/other.db"), BACKUP, ["rm", "home/hub-owners.db"],
      ["link", "home/dangle", "home/nowhere/deeper"],
      ["edit", "out", ["databases", 0, "links", 1], { root: "strada-home", relative: "dangle/x", source: "/s" }],
      ["db", "memory/tasks.db", ["INSERT INTO t (payload) VALUES ('after')"]],
      restore(), ...see,
    ],
  ],
  [
    "rows that name their bytes, moved to another root",
    [
      ["file", `${SPOOL}/kept`, "kept bytes"], ["file", `${SPOOL}/incoming/staged`, "staged bytes"],
      attachments([
        `'kept', '$T/${SPOOL}/kept', 1, 10, NULL`,
        `'staged', '$T/${SPOOL}/staged', 1, 12, NULL`,
        `'out', '/elsewhere/reference', 1, 3, NULL`,
        `'loose', '$T/memory/loose', 1, 1, NULL`,
      ]),
      ["file", "memory/loose", "l"],
      BACKUP, ["tree", "out"], restore(...INTO), ["tree", "new"],
    ],
  ],
  [
    "rows whose bytes are nowhere",
    [
      ["file", `${SPOOL}/incoming/short`, "staged bytes"], ["file", `${SPOOL}/incoming/wrong`, "staged bytes"],
      ["file", `${SPOOL}/incoming/blind`, "staged bytes"],
      attachments([
        `'gone', '$T/${SPOOL}/gone', 1, 3, NULL`,
        `'short', '$T/${SPOOL}/short', 1, 3, NULL`,
        `'wrong', '$T/${SPOOL}/wrong', 1, 12, '${STAGED}'`,
        `'blind', '$T/${SPOOL}/blind', 1, NULL, NULL`,
      ]),
      BACKUP, ["tree", "out"], backup("--allow-missing-blobs"), ["tree", "out"], restore(...INTO),
    ],
  ],
  [
    "a staged file matched by its digest alone",
    [
      ["file", `${SPOOL}/incoming/d`, "staged bytes"],
      attachments([`'d', '$T/${SPOOL}/d', 1, NULL, '0000'`]),
      backup("--allow-missing-blobs"),
      ["db", "memory/web-attachments.db", ["UPDATE web_attachments SET checksum = 'a9228f1bda65e64e61f866520f7439e2e7a549dd27b47abf29e1b76dbb93b404'"]],
      BACKUP,
    ],
  ],
  [
    "attachment tables of other shapes",
    [
      ["db", "memory/web-attachments.db", ["CREATE TABLE web_attachments (token TEXT, path TEXT, retained INTEGER)", `INSERT INTO web_attachments VALUES (NULL, '$T/${SPOOL}/x', 1)`]],
      BACKUP,
      ["db", "memory/web-attachments.db", ["DROP TABLE web_attachments", "CREATE TABLE web_attachments (token TEXT)"]],
      BACKUP, restore(...INTO),
      ["db", "memory/web-attachments.db", ["DROP TABLE web_attachments"]],
      BACKUP, restore(...INTO), ["tree", "new"],
    ],
  ],
  [
    "members that are unusable",
    [
      db("memory/a.db"), db("memory/b.db"), db("memory/c.db"), db("memory/d.db"), db("memory/e.db"),
      db("memory/f.db"), ["file", `${SPOOL}/x`, "xx"], ["file", `${SPOOL}/y`, "yy"], ["file", `${SPOOL}/z`, "zz"],
      BACKUP,
      ["rm", "out/memory/a.db"], ["file", "out/memory/b.db", "short"], ["big", "out/memory/c.db", 0], ["edit", "out", ["databases", 2, "bytes"], 0],
      ["big", "out/memory/d.db", 8192], ["edit", "out", ["databases", 3, "bytes"], 8192],
      ["rm", "out/memory/e.db"], ["dir", "out/memory/e.db"],
      ["rm", "out/memory/web-attachment-blobs/web-attachments/x"],
      ["file", "out/memory/web-attachment-blobs/web-attachments/y", "zz"],
      ["file", "out/memory/web-attachment-blobs/web-attachments/z", "zzz"],
      restore("--skip-checksums"), ...see,
    ],
  ],
  [
    "members and destinations that leave their directory",
    [
      db("memory/a.db"), db("memory/sub/b.db"), db("memory/agentdb/c.db"), db("memory/d.db"), db("home/e.db"), db("elsewhere/x.db"),
      BACKUP,
      ["rm", "out/memory/a.db"], ["link", "out/memory/a.db", "elsewhere/x.db"],
      ["link", "out/way", "elsewhere"], ["edit", "out", ["databases", 1, "backup"], "way/x.db"],
      ["rm", "memory/agentdb"], ["link", "memory/swapped", "elsewhere"], ["edit", "out", ["databases", 2, "relative"], "swapped/c.db"],
      ["edit", "out", ["databases", 0, "relative"], "."],
      ["edit", "out", ["databases", 3, "backup"], "."],
      restore(), ["tree", "elsewhere"],
    ],
  ],
  edited("no databases", ["databases"], []),
  ["manifest text", [...small, BACKUP, ["file", "out/databases.manifest.json", "{\"version\": 1,"], restore(), ["file", "out/databases.manifest.json", "[1]"], restore(), ["file", "out/databases.manifest.json", "null"], restore()]],
  edited("version", ["version"], 2),
  edited("databases", ["databases"], {}),
  edited("blobs", ["blobs"], 5),
  edited("roots list", ["roots"], []),
  edited("roots value", ["roots", "memory"], 3),
  edited("roots empty", ["roots", "memory"], ""),
  edited("entry", ["databases", 0], "x"),
  edited("root", ["databases", 0, "root"], 7),
  edited("relative missing", ["databases", 0, "relative"]),
  edited("relative absolute", ["databases", 0, "relative"], "/etc/x.db"),
  edited("relative drive", ["databases", 0, "relative"], "C:x.db"),
  edited("relative climbs", ["databases", 0, "relative"], "a/../../x.db"),
  edited("relative climbs by backslash", ["databases", 0, "relative"], "a\\..\\x.db"),
  edited("source", ["databases", 0, "source"], null),
  edited("backup climbs", ["databases", 0, "backup"], "../x.db"),
  edited("bytes negative", ["databases", 0, "bytes"], -1),
  edited("bytes fraction", ["databases", 0, "bytes"], 1.5),
  edited("bytes text", ["databases", 0, "bytes"], "3"),
  edited("bytes huge", ["databases", 0, "bytes"], 1e300),
  edited("sha256", ["blobs"], [{ root: "memory", relative: "x", source: "/s", backup: "x", bytes: 1, sha256: "AB" }]),
  edited("links", ["databases", 0, "links"], {}),
  edited("link", ["databases", 0, "links"], [1]),
  edited("link root", ["databases", 0, "links"], [{ root: "", relative: "l", source: "/s" }]),
  edited("link relative", ["databases", 0, "links"], [{ root: "memory", relative: "../l", source: "/s" }]),
  edited("link unknown root", ["databases", 0, "links"], [{ root: "other", relative: "l", source: "/s" }]),
  edited("unknown root", ["databases", 0, "root"], "other"),
  edited("root named like a member", ["databases", 0, "root"], "constructor"),
  edited("root named __proto__", ["databases", 0, "root"], "__proto__"),
  edited("root named toString", ["databases", 0, "root"], "toString"),
  edited("numbered roots", ["roots"], { memory: "$T/memory", "strada-home": "$T/home", "2": "/two", "1": "/one" }),
  edited("passes unread fields", ["missingBlobs"], [{ anything: 1 }]),
  edited("two entries for one destination", ["databases", 1], { root: "memory", relative: "./tasks.db", source: "/s", backup: "memory/tasks.db", bytes: 8192 }),
  [
    "files named like a member",
    [db("memory/a.db"), BACKUP, ["edit", "out", ["databases", 0, "relative"], "__proto__"], restore(), ["edit", "out", ["databases", 0, "relative"], "valueOf"], restore(), ["edit", "out", ["databases", 0, "relative"], "toString"], restore(), ["tree", "memory"]],
  ],
  [
    "one destination under two names",
    [
      db("memory/a.db"), db("memory/b.db"), BACKUP, ["rm", "memory/b.db"],
      ["link", "memory/b.db", "memory/a.db"], restore(), ["rm", "memory/b.db"],
      ["edit", "out", ["databases", 1, "relative"], "a.db"], restore(), ...see,
    ],
  ],
  [
    "the exclusion",
    [
      ...backedUp,
      ["file", "home/maintenance.lock", "{\"pid\":$PID,\"startedAtIso\":\"2026-01-01T00:00:00.000Z\",\"purpose\":\"restore\"}"],
      restore(),
      ["file", "home/maintenance.lock", "{\"pid\":999999999}"], restore(),
      ["file", "home/maintenance.lock", ""], restore(),
      ["rm", "home/maintenance.lock"], restore(), ["tree", "home"],
    ],
  ],
  [
    "a database still open",
    [
      ...backedUp, ["hold", "memory/tasks.db"], ["hold", "home/hub-owners.db"], restore(), ...see,
      restore("--allow-attached-users"), ["release", "memory/tasks.db"], ["release", "home/hub-owners.db"], ...see,
    ],
  ],
  [
    "what staging cannot do",
    [
      db("memory/agents/sub/a.db"), db("memory/tasks.db"), BACKUP, ["rm", "memory/agents/sub"], ["link", "memory/agents/sub", "nowhere/deep"],
      ["db", "memory/tasks.db", ["DELETE FROM t"]], restore(), ["tree", "memory"],
    ],
  ],
  [
    "a destination that is a directory",
    [db("memory/a.db"), BACKUP, ["rm", "memory/a.db"], ["file", "memory/a.db/inside", "x"], restore(), ["tree", "memory"]],
  ],
  [
    "checksums",
    [
      ...backedUp, restore("--dry-run"),
      ["rm", "out/memory/tasks.db.sha256"], restore("--dry-run"),
      ["file", "out/strada-home/hub-owners.db.sha256", "0000  x\n"], restore(), restore("--skip-checksums", "--dry-run"),
      ["rm", "out/strada-home/hub-owners.db"], restore(),
      ["file", "out/databases.manifest.json.sha256", "  1111\n"], restore(), ...see,
    ],
  ],
  [
    "an archive",
    [
      ...backedUp, ["tar", "out", "arch/b.tar.gz"],
      ["restore", ["--archive", "$T/arch/b.tar.gz", "--dry-run"]],
      ["sidecar", "arch/b.tar.gz"], ["restore", ["--archive=$T/arch/b.tar.gz", ...INTO]], ["tree", "new"],
      ["file", "arch/b.tar.gz.sha256", "beef  b\n"], ["restore", ["--archive", "$T/arch/b.tar.gz"]],
      ["restore", ["--archive", "$T/arch/b.tar.gz", "--skip-checksums", "--dry-run"]],
      ["file", "arch/bad.tar.gz", "not an archive"], ["restore", ["--archive", "$T/arch/bad.tar.gz"]],
      ["tree", "tmp"],
    ],
  ],
  [
    "a member too large to read whole",
    [...backedUp, ["big", "out/memory/tasks.db", 2147483648], restore(), ["big", "out/memory/tasks.db", 8192]],
  ],
  [
    "under a narrow umask",
    [["umask", 0o077], db("memory/a.db"), ["file", `${SPOOL}/x`, "x"], BACKUP, restore(...INTO), ["tree", "out"], ["tree", "new"]],
  ],
  ["a copy's place taken by a directory", [db("memory/a.db"), ["dir", "out/memory/a.db/x"], BACKUP, ["tree", "out"]]],
  ["a sidecar's place taken by a directory", [db("memory/a.db", 1, "delete"), ["dir", "out/memory/a.db-shm"], BACKUP, ["tree", "out"]]],
  [
    "a copy that fails through a link",
    [["file", "memory/bad.db", "not a database at all"], ["dir", "aside"], ["link", "out/memory/bad.db", "aside/x.db"], BACKUP, ["tree", "out"], ["tree", "aside"]],
  ],
  ["a full disk under the manifest", [...small, ["link", "out/databases.manifest.json", "/dev/full"], BACKUP]],
  ...["x'0102'", "5", "5.5"].map((path): [string, Step[]] => [
    `a row whose path is ${path}`,
    [
      untyped(`'t', ${path}, 1`), BACKUP, untyped("'t', '/x', 1"), BACKUP,
      ["db", "out/memory/web-attachments.db", [`UPDATE web_attachments SET path = ${path}`]], restore(...INTO), ["tree", "new"],
    ],
  ]),
  [
    "rows whose token is not text",
    [
      ["file", `${SPOOL}/a`, "x"], untyped(`x'6869', '$T/${SPOOL}/a', 1`, `7, '$T/${SPOOL}/a', 1`), BACKUP, restore(...INTO), ["tree", "new"],
      ["rm", `${SPOOL}/a`], backup("--allow-missing-blobs"), BACKUP, ["tree", "out"],
    ],
  ],
  edited("name with a NUL", ["databases", 0, "relative"], "ta\0sks.db"),
  edited("directory with a NUL", ["databases", 0, "relative"], "me\0mory/tasks.db"),
  edited("root with a NUL", ["roots", "memory"], "$T/me\0mory"),
  edited("home with a NUL", ["roots", "strada-home"], "$T/ho\0me"),
  edited("link with a NUL", ["databases", 0, "links"], [{ root: "memory", relative: "l\0k", source: "/s" }]),
  [
    "a blob with a NUL",
    [["file", `${SPOOL}/a`, "x"], BACKUP, ["edit", "out", ["blobs", 0, "relative"], "q\0b"], restore(), ["tree", "memory"]],
  ],
  ...["isPrototypeOf", "toLocaleString"].map((name) => edited(`file named ${name}`, ["databases", 0, "relative"], name)),
  [
    "a listed root named like a member",
    [
      ...small, ["file", `${SPOOL}/a`, "x"], BACKUP, ["edit", "out", ["roots", "toString"], "$T/listed"],
      ["edit", "out", ["blobs", 0, "root"], "toString"], restore(), restore("--memory-root", "$T/new"), ["tree", "listed"],
      ["edit", "out", ["databases", 0, "root"], "toString"], restore(),
    ],
  ],
];
