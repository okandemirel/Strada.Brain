// Records the delivery-evidence verdicts over invented artifacts and invented tool results, and
// who hears an update notice. No Unity, no network.
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson } from "../W10-SET1/windows.js";
import {
  buildEvidenceFromToolResult,
  looksLikePlayer,
  makeRunPlayer,
  makeRunPlaymodeSuite,
  makeVerifyCompile,
  parsePlayerBuildOutput,
  selectUpdateNoticeChats,
} from "../../../../src/core/bootstrap-stages/stage-runtime.js";
import { extractReceipt } from "../../../../src/core/bootstrap-stages/producer-receipt-text.js";
import { ChannelActivityRegistry } from "../../../../src/core/channel-activity-registry.js";
import { createLogger } from "../../../../src/utils/logger.js";

createLogger("error", join(tmpdir(), "record.log"));
const record = recorder("sb-app/boot3");
const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null));

// ---- invented artifacts ---------------------------------------------------------------------
interface File {
  p: string;
  dir?: boolean;
  size?: number;
  /** Byte that fills the file. */
  fill?: number;
  /** [offset, hex] written over the fill. */
  at?: [number, string][];
  text?: string;
  mode?: number;
  link?: string;
}

function materialize(root: string, files: File[]): void {
  for (const f of files) {
    const abs = join(root, f.p);
    mkdirSync(f.dir ? abs : dirname(abs), { recursive: true });
    if (f.dir) continue;
    if (f.link !== undefined) {
      symlinkSync(f.link, abs);
      continue;
    }
    let body: Buffer;
    if (f.text !== undefined) body = Buffer.from(f.text, "latin1");
    else {
      body = Buffer.alloc(f.size ?? 0, f.fill ?? 0);
      for (const [at, hex] of f.at ?? []) Buffer.from(hex, "hex").copy(body, at);
    }
    writeFileSync(abs, body);
    chmodSync(abs, f.mode ?? 0o644);
  }
}

const K = 1024;
const big = 70 * K;
const huge = 1100 * K;
const elf64 = "7f454c4602010100000000000000000002003e00";
const elf32dyn = "7f454c4601010100000000000000000003000300";
const elfBig = "7f454c46020201000000000000000000" + "00020015";
const elfRel = "7f454c4602010100000000000000000001003e00";
const elfNoMachine = "7f454c4602010100000000000000000002000000";
const elfBadClass = "7f454c4603010100000000000000000002003e00";
const macho = "cffaedfe0c000001";
const fat = "cafebabe00000002";
const mz = "4d5a9000";
const pk = "504b0304";

/** A ZIP's end record at the tail, pointing at a central entry. */
const zip = (size: number, entries = 1, offset = 100, central = "504b0102"): [number, string][] => {
  const end = Buffer.alloc(22);
  end.write("PK\u0005\u0006", 0, "latin1");
  end.writeUInt16LE(entries, 8);
  end.writeUInt16LE(entries, 10);
  end.writeUInt32LE(46, 12);
  end.writeUInt32LE(offset, 16);
  return [[0, pk], ...(offset + 4 <= size ? [[offset, central] as [number, string]] : []), [size - 22, end.toString("hex")]];
};
const pe = (offset: number, sig = "50450000"): [number, string][] => {
  const o = Buffer.alloc(4);
  o.writeUInt32LE(offset);
  return [[0, mz], [0x3c, o.toString("hex")], ...(offset > 0 && offset < big ? [[offset, sig] as [number, string]] : [])];
};

const one = (name: string, extra: Partial<File>): [string, string, File[]] => [name, name, [{ p: name, size: big, fill: 0x41, ...extra }]];
const tree = (label: string, root: string, files: File[]): [string, string, File[]] => [label, root, files];

const artifacts: [string, string, File[]][] = [
  one("game.apk", { at: zip(big) }),
  one("game.aab", { at: zip(big) }),
  one("game.ipa", { at: zip(big) }),
  one("game.ZIP", { at: zip(big) }),
  tree("apk one byte under the floor", "small.apk", [{ p: "small.apk", size: 64 * K - 1, fill: 0x41, at: zip(64 * K - 1) }]),
  tree("apk at the floor", "floor.apk", [{ p: "floor.apk", size: 64 * K, fill: 0x41, at: zip(64 * K) }]),
  tree("apk without PK", "nopk.apk", [{ p: "nopk.apk", size: big, fill: 0x41, at: zip(big).slice(1) }]),
  tree("apk without an end record", "noend.apk", [{ p: "noend.apk", size: big, fill: 0x41, at: [[0, pk]] }]),
  tree("apk with no entries", "noentry.apk", [{ p: "noentry.apk", size: big, fill: 0x41, at: zip(big, 0) }]),
  tree("apk directory at zero", "zero.apk", [{ p: "zero.apk", size: big, fill: 0x41, at: zip(big, 1, 0, pk) }]),
  tree("apk directory past the end", "past.apk", [{ p: "past.apk", size: big, fill: 0x41, at: zip(big, 1, big + 5) }]),
  tree("apk directory is not a central entry", "wrong.apk", [{ p: "wrong.apk", size: big, fill: 0x41, at: zip(big, 1, 100, "504b0304") }]),
  tree("apk cut inside its end record", "cut.apk", [{ p: "cut.apk", size: big, fill: 0x41, at: [[0, pk], [big - 10, "504b0506000000000100"]] }]),
  tree("apk of zeros", "zeros.apk", [{ p: "zeros.apk", size: big, at: zip(big) }]),
  one("game.exe", { at: pe(128) }),
  tree("exe without a PE signature", "nope.exe", [{ p: "nope.exe", size: big, fill: 0x41, at: pe(128, "50450100") }]),
  tree("exe offset zero", "off0.exe", [{ p: "off0.exe", size: big, fill: 0x41, at: pe(0) }]),
  tree("exe offset past the end", "offp.exe", [{ p: "offp.exe", size: big, fill: 0x41, at: pe(big - 2) }]),
  one("game.x86_64", { at: [[0, elf64]], mode: 0o755 }),
  tree("x86_64 32-bit pie", "pie.x86_64", [{ p: "pie.x86_64", size: big, fill: 0x41, at: [[0, elf32dyn]], mode: 0o755 }]),
  tree("x86_64 big endian", "be.x86_64", [{ p: "be.x86_64", size: big, fill: 0x41, at: [[0, elfBig]], mode: 0o755 }]),
  tree("x86_64 relocatable", "rel.x86_64", [{ p: "rel.x86_64", size: big, fill: 0x41, at: [[0, elfRel]], mode: 0o755 }]),
  tree("x86_64 without a machine", "nom.x86_64", [{ p: "nom.x86_64", size: big, fill: 0x41, at: [[0, elfNoMachine]], mode: 0o755 }]),
  tree("x86_64 bad class", "cls.x86_64", [{ p: "cls.x86_64", size: big, fill: 0x41, at: [[0, elfBadClass]], mode: 0o755 }]),
  tree("x86_64 without the execute bit", "noexec.x86_64", [{ p: "noexec.x86_64", size: big, fill: 0x41, at: [[0, elf64]] }]),
  tree("x86_64 header and zeros", "pad.x86_64", [{ p: "pad.x86_64", size: big, at: [[0, elf64]], mode: 0o755 }]),
  one("game.app", { at: [[0, macho]] }),
  tree("app file that is not Mach-O", "text.app", [{ p: "text.app", size: big, fill: 0x41 }]),
  one("game.dmg", {}),
  tree("dmg of zeros", "z.dmg", [{ p: "z.dmg", size: big }]),
  // The share of bytes that are not zero in the two windows read: just under and at two percent.
  tree("substance just under", "under.dmg", [{ p: "under.dmg", size: big, at: [[big / 2, "41".repeat(327)]] }]),
  tree("substance at two percent", "at.dmg", [{ p: "at.dmg", size: big, at: [[big / 2, "41".repeat(328)]] }]),
  one("package.json", {}),
  tree("bare executable", "Game", [{ p: "Game", size: huge, fill: 0x41, at: [[0, elf64]], mode: 0o755 }]),
  tree("bare executable at one mebibyte", "Game", [{ p: "Game", size: 1024 * K, fill: 0x41, at: [[0, elf64]], mode: 0o755 }]),
  tree("bare file without the execute bit", "Game", [{ p: "Game", size: huge, fill: 0x41, at: [[0, macho]] }]),
  tree("bare fat binary", "Game", [{ p: "Game", size: huge, fill: 0x41, at: [[0, fat]], mode: 0o755 }]),
  tree("bare text with the execute bit", "Game", [{ p: "Game", size: huge, fill: 0x41, mode: 0o755 }]),
  tree("executable with an extension", "game.sh", [{ p: "game.sh", size: huge, fill: 0x41, at: [[0, elf64]], mode: 0o755 }]),
  tree("executable with a long extension", "game.arm64v8", [{ p: "game.arm64v8", size: huge, fill: 0x41, at: [[0, elf64]], mode: 0o755 }]),
  tree("nothing there", "absent.apk", [{ p: "other", size: 1 }]),
  tree("bundle", "Game.app", [{ p: "Game.app/Contents/MacOS/Game", size: 4 * K, fill: 0x41, at: [[0, macho]], mode: 0o755 }]),
  tree("bundle binary under the floor", "Game.app", [{ p: "Game.app/Contents/MacOS/Game", size: 4 * K - 1, fill: 0x41, at: [[0, macho]], mode: 0o755 }]),
  tree("bundle without the execute bit", "Game.app", [{ p: "Game.app/Contents/MacOS/Game", size: 8 * K, fill: 0x41, at: [[0, macho]] }]),
  tree("bundle of padding", "Game.app", [{ p: "Game.app/Contents/padding.bin", size: 8 * K, fill: 0x41 }]),
  tree("bundle of names", "Game.app", [{ p: "Game.app/Contents/MacOS", dir: true }]),
  tree("web build", "web", [{ p: "web/index.html", text: '<script src="Build/a.js"></script>' }, { p: "web/Build/a.data", size: 4 * K }]),
  tree("web build named by folder", "web", [{ p: "web/play.html", text: "loads build/a.data" }, { p: "web/Build/a.data", size: 4 * K }]),
  tree("web page that loads nothing", "web", [{ p: "web/index.html", text: "<html>a WebGL build</html>" }, { p: "web/Build/a.data", size: 4 * K }]),
  tree("web page with a remote script", "web", [{ p: "web/index.html", text: '<script src="//cdn.invented.example/a.js"></script><img src="data:,x"><a href="HTTPS://invented.example">x</a>' }, { p: "web/Build/a.data", size: 4 * K }]),
  tree("web page referring to a file beside it", "web", [{ p: "web/index.htm", text: "<link HREF = 'style.css?v=2'>" }, { p: "web/style.css", size: 1 }, { p: "web/Build/a.data", size: 4 * K }]),
  tree("web build of logs", "web", [{ p: "web/index.html", text: "Build/" }, { p: "web/Build/build.log", size: 8 * K }, { p: "web/Build/notes.MD", size: 8 * K }, { p: "web/Build/m.json", size: 8 * K }]),
  tree("web build without a page", "web", [{ p: "web/Build/a.data", size: 8 * K }]),
  tree("web build with data three deep", "web", [{ p: "web/index.html", text: "Build/" }, { p: "web/Build/a/b/c.data", size: 4 * K }]),
  tree("web build with data four deep", "web", [{ p: "web/index.html", text: "Build/" }, { p: "web/Build/a/b/c/d.data", size: 4 * K }]),
  tree("data folder without a page", "win", [{ p: "win/Game_Data/level0", size: 4 * K }]),
  tree("empty build folder", "web", [{ p: "web/index.html", text: "Build/" }, { p: "web/Build", dir: true }]),
  tree("player library", "lin", [{ p: "lin/UnityPlayer.so", size: 4 * K }]),
  tree("player library under the floor", "lin", [{ p: "lin/UnityPlayer.dll", size: 4 * K - 1 }]),
  tree("page alone", "web", [{ p: "web/index.html", size: 8 * K, fill: 0x41 }]),
  tree("nothing named", "misc", [{ p: "misc/readme.txt", size: 8 * K }]),
  tree("linked player", "link.apk", [{ p: "real.apk", size: big, fill: 0x41, at: zip(big) }, { p: "link.apk", link: "real.apk" }]),
];

const base = realpathSync(mkdtempSync(join(tmpdir(), "boot3-")));
artifacts.forEach(([label, root, files], i) => {
  const dir = join(base, String(i));
  mkdirSync(dir);
  materialize(dir, files);
  for (const platform of ["darwin", "linux", "win32"] as const) {
    record.case(`player: ${label} on ${platform}`, "looksLikePlayer", { files, root, platform }, () =>
      looksLikePlayer(join(dir, root), platform));
  }
});

// ---- the build tool's answer ----------------------------------------------------------------
// `$ROOT` stands for the folder the files are in. A player that is a package of its own is used,
// so that no verdict depends on the platform.
const built: File[] = [
  { p: "out/game.apk", size: big, fill: 0x41, at: zip(big) },
  { p: "out/cut.apk", size: 100, fill: 0x41, at: [[0, pk]] },
  { p: "out/package.json", text: "{}" },
];
const out = join(base, "built");
mkdirSync(out);
materialize(out, built);
const fence = (body: string) => "Player build finished.\n```json\n" + body + "\n```\n";
const verdict = (v: unknown) => fence(JSON.stringify(v));
const ok = (path: string, more: object = {}) => ({ ok: true, artifact: { path, exists: true, sizeBytes: big }, ...more });
const contents: [string, string][] = [
  ["a good build", verdict(ok("$ROOT/out/game.apk", { reasons: [], result: { target: "android", durationMs: 1200, scenes: ["a", "b"], iosSdk: "device", exitCode: 0 }, measuredAt: "2026-01-02T03:04:05Z" }))],
  ["a truncated artifact", verdict(ok("$ROOT/out/cut.apk"))],
  ["a file of the wrong format", verdict(ok("$ROOT/out/package.json"))],
  ["an artifact that is not on disk", verdict(ok("$ROOT/out/gone.apk"))],
  ["ok without an artifact", verdict({ ok: true })],
  ["ok with an empty path", verdict({ ok: true, artifact: { path: "", exists: true } })],
  ["ok with exists false", verdict({ ok: true, artifact: { path: "$ROOT/out/game.apk", exists: false, sizeBytes: 5 } })],
  ["ok as a string", verdict({ ok: "true", artifact: { path: "$ROOT/out/game.apk", exists: true } })],
  ["a failed build", verdict({ ok: false, reasons: [1, null, true, { a: 1 }, [1, [2, null]], "x", "y", "z", "nine", "ten"] })],
  ["nine reasons and no artifact", verdict({ ok: true, reasons: ["1", "2", "3", "4", "5", "6", "7", "8", "9"] })],
  ["numbers that are not finite", fence('{"ok":false,"result":{"durationMs":1e999,"exitCode":"1","target":"","scenes":{}},"artifact":{"exists":true,"path":7,"sizeBytes":-1e999}}')],
  ["result is null", verdict({ ok: false, result: null, artifact: null })],
  ["a fenced null", fence("null")],
  ["a fenced number", fence("5")],
  ["a fenced array", fence("[1]")],
  ["a fenced string", fence('"ok"')],
  ["not JSON", fence("{ok:")],
  ["an empty fence", "head\n```json\n\n```"],
  ["no fence", "Unity Editor executable not found\nsecond line"],
  ["nothing at all", ""],
  ["a first line that is long", "x".repeat(199) + "😀tail\nrest"],
  ["a first line that is empty", "\nrest"],
  ["carriage returns", "head\r\n```json\r\n{\"ok\":false}\r\n```"],
  ["two fences", fence('{"ok":false,"reasons":["first"]}') + fence('{"ok":true}')],
  ["a receipt fence", verdict(ok("$ROOT/out/game.apk")) + "```strada-evidence\n {\"run\":\"r1\"} \n```"],
  ["an empty receipt fence", "```strada-evidence\n  \n```"],
  ["a receipt field", '{"receipt":"  r2  ","other":1}'],
  ["a blank receipt field", '{"receipt":"   "}'],
];
for (const [label, content] of contents) {
  const real = content.split("$ROOT").join(inJson(out));
  const masked = (value: unknown) => JSON.parse(JSON.stringify(value ?? null).split(inJson(out)).join("$ROOT"));
  record.case(`verdict: ${label}`, "parsePlayerBuildOutput", { files: built, content }, () => masked(parsePlayerBuildOutput(real)));
  for (const isError of [false, true]) {
    record.case(`evidence: ${label}, isError ${isError}`, "buildEvidenceFromToolResult", { files: built, content, isError }, () =>
      masked(buildEvidenceFromToolResult({ content: real, isError })));
  }
  record.case(`receipt: ${label}`, "extractReceipt", { content }, () => extractReceipt(content));
}
record.case("evidence: a flagged error with a long first line", "buildEvidenceFromToolResult", { files: built, content: "e".repeat(300), isError: true }, () =>
  plain(buildEvidenceFromToolResult({ content: "e".repeat(300), isError: true })));

// ---- compile, play-mode suite and player runs over fake tool answers -------------------------
type Reply = { content?: string; isError?: boolean };
function registry(tool: string, reply: Reply, registered: boolean, calls: unknown[]) {
  return {
    getAvailableToolNames: () => (registered ? [tool] : []),
    execute: async (name: string, input: Record<string, unknown>, context: unknown) => {
      calls.push(plain({ name, input, context }));
      return reply;
    },
  };
}

const receipt = "\n```strada-evidence\n{\"run\":\"r\"}\n```";
const compiles = [
  "", "compiled", '{"compileErrors": 0}', '{"compileErrors": 3}', "4 error(s)", "0 ERROR(S)", '{"status":"failed"}',
  '{"status":"failed","compileErrors":0}', '{"status":"failed","compileErrors":2}', '{"success":true}', '{"compiled": true}',
  '{"lastSucceeded":true,"verified":false}', '{"exitCode":0}', '{"status":"ok"}', '{"status":"pending","compileErrors":0}',
  "still compiling; 0 error(s)", '{"status":"in-progress","success":true}', '{"compileErrors":0,"receipt":"r3"}', "z".repeat(400),
];
for (const [i, content] of [...compiles, ...compiles.map((c) => c + receipt)].entries()) {
  for (const isError of [false, true]) {
    const input = { reply: { content, isError }, registered: true, runId: i % 2 === 0 ? "run-1" : null };
    await record.caseAsync(`compile ${i}, isError ${isError}`, "verifyCompile", input, async () => {
      const calls: unknown[] = [];
      const run = makeVerifyCompile(registry("unity_verify_change", input.reply, true, calls));
      const answer = await run("/invented/project", input.runId ?? undefined);
      return { answer: plain(answer), calls };
    });
  }
}
await record.caseAsync("compile without the tool", "verifyCompile", { reply: {}, registered: false, runId: null }, async () => {
  const calls: unknown[] = [];
  return { answer: plain(await makeVerifyCompile(registry("unity_verify_change", {}, false, calls))("/invented/project")), calls };
});

const suites: [string, Reply, boolean, { testFilter?: string; categories?: string } | null][] = [
  ["green", { content: "12 passed" + receipt }, true, null],
  ["red", { content: "r".repeat(400) + receipt, isError: true }, true, { testFilter: "  A.B  ", categories: "   " }],
  ["long", { content: "l".repeat(20_010) }, true, { testFilter: "", categories: " Smoke " }],
  ["silent", {}, true, {}],
  ["unregistered", {}, false, null],
];
for (const [label, reply, registered, filter] of suites) {
  await record.caseAsync(`suite: ${label}`, "runPlaymodeSuite", { reply, registered, filter }, async () => {
    const calls: unknown[] = [];
    const run = makeRunPlaymodeSuite(registry("unity_playmode_verify", reply, registered, calls));
    return { answer: plain(await run("/invented/project", "run-2", filter ?? undefined)), calls };
  });
}

const players: [string, Reply, boolean, object | null, { runId: string; target?: string } | null][] = [
  ["played", { content: "won" + receipt }, true, null, null],
  ["played with a spec", { content: "won" }, true, { sessions: "two rounds", maxActions: 90, deadlineSeconds: 120, bootDeadlineSeconds: 0, outcomeRequired: false }, { runId: "run-3", target: "ios" }],
  ["played for a run", {}, true, {}, { runId: "run-4" }],
  ["failed with a receipt", { content: "f".repeat(2100) + receipt, isError: true }, true, null, null],
  ["failed in silence", { content: "", isError: true }, true, null, null],
  ["unregistered", {}, false, null, null],
];
for (const [label, reply, registered, spec, dispatch] of players) {
  await record.caseAsync(`player run: ${label}`, "runPlayer", { reply, registered, spec, dispatch }, async () => {
    const calls: unknown[] = [];
    const run = makeRunPlayer(registry("unity_run_player", reply, registered, calls));
    try {
      return { answer: plain(await run("/invented/project", "/invented/game.apk", spec ?? undefined, dispatch ?? undefined)), calls };
    } catch (error) {
      const e = error as Error & { receipt?: string };
      return { thrown: e.message, name: e.name, receipt: e.receipt ?? null, calls };
    }
  });
}

// ---- who hears an update notice -------------------------------------------------------------
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const notices: [string, string[], number][] = [
  ["nobody", [], 1000],
  ["everyone recent", ["a", "b", "c"], 600_000],
  ["only the latest of the idle", ["a", "b", "c"], -1],
  ["a chat heard again", ["a", "b", "a"], -1],
  ["an unbounded window", ["a", "b"], Number.POSITIVE_INFINITY],
];
for (const [label, chats, idleWindowMs] of notices) {
  const activity = new ChannelActivityRegistry();
  for (const chat of chats) {
    activity.recordActivity("invented", chat);
    await sleep(5);
  }
  record.case(`notice: ${label}`, "selectUpdateNoticeChats", { chats, idleWindowMs }, () =>
    selectUpdateNoticeChats(activity, idleWindowMs).map((c) => c.chatId));
}

rmSync(base, { recursive: true, force: true });
record.write(process.argv[2]!);
