// The checker's inputs: drawn artifacts and tool answers, the guardian's two rungs, the device
// installer and the owner's limits over a fake registry, and the triggers of a heartbeat file.
// No Unity, no device, no network. `SB_SEED` draws other cases.
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import ts from "typescript";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson } from "../W10-SET1/windows.js";
import {
  buildEvidenceFromToolResult,
  looksLikePlayer,
  makeCampaignMessenger,
  makeGuardianPlay,
  makeRunPlayer,
  makeVerifyCompile,
  parsePlayerBuildOutput,
} from "../../../../src/core/bootstrap-stages/stage-runtime.js";
import { holdToOwnerLimits, makeDeviceInstaller } from "../../../../src/core/bootstrap-stages/device-installer.js";
import { extractReceipt } from "../../../../src/core/bootstrap-stages/producer-receipt-text.js";
import { loadDaemonTriggersStage } from "../../../../src/core/bootstrap-stages/stage-daemon.js";
import { TriggerRegistry } from "../../../../src/daemon/trigger-registry.js";
import { createLogger } from "../../../../src/utils/logger.js";

createLogger("error", join(tmpdir(), "record.log"));
const seed = Number(process.env["SB_SEED"] ?? 20261231);
const count = Number(process.env["SB_SEED"] === undefined ? 1 : 15);
const next = random(seed);
const record = recorder("sb-app/boot3-heldout");
const pick = <T>(items: readonly T[]): T => items[Math.floor(next() * items.length)]!;
const chance = (p: number) => next() < p;
const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null));
const base = realpathSync(mkdtempSync(join(tmpdir(), "boot3-heldout-")));

// ---- drawn artifacts ------------------------------------------------------------------------
type Patch = [number, string];
interface File { p: string; dir?: boolean; size?: number; fill?: number; at?: Patch[]; text?: string; mode?: number }
function materialize(root: string, files: File[]): void {
  mkdirSync(root, { recursive: true });
  for (const f of files) {
    const abs = join(root, f.p);
    mkdirSync(f.dir ? abs : dirname(abs), { recursive: true });
    if (f.dir) continue;
    let body: Buffer;
    if (f.text !== undefined) body = Buffer.from(f.text, "utf8");
    else {
      body = Buffer.alloc(f.size ?? 0, f.fill ?? 0);
      for (const [at, hex] of f.at ?? []) Buffer.from(hex, "hex").copy(body, at);
    }
    writeFileSync(abs, body);
    chmodSync(abs, f.mode ?? 0o644);
  }
}
const le16 = (n: number) => Buffer.from([n & 255, (n >> 8) & 255]).toString("hex");
const le32 = (n: number) => { const b = Buffer.alloc(4); b.writeUInt32LE(n >>> 0); return b.toString("hex"); };
const FLOOR = 64 * 1024;
const heads = ["504b0304", "504b0506", "4d5a9000", "7f454c4602010100000000000000000002003e00", "7f454c4601020100000000000000000000030008", "41454c46", "feedface", "feedfacf", "cefaedfe", "cffaedfe", "cafebabe", "bebafeca", "00000000", ""];
const exts = ["apk", "aab", "ipa", "zip", "exe", "x86_64", "dmg", "app", "APK", "Exe", "X86_64", "txt", "x86", ""];
function binary(p: string): File {
  const size = pick([0, 3, FLOOR - 1, FLOOR, FLOOR + 1, 66_000, 66_001, 90_000]);
  const at: Patch[] = [];
  const head = pick(heads);
  if (head) at.push([0, head]);
  if (chance(0.6)) {
    // An end record, whole or cut by the end of the file, sometimes followed by a comment.
    const tail = size - pick([22, 22, 22, 21, 40, 66_000, 5]);
    const dir = pick([0, 4, 100, 100, 100, size - 4, size - 2, size, size + 9]);
    if (dir >= 0) {
      at.push([Math.max(0, dir), pick(["504b0102", "504b0102", "504b0304"])]);
      if (tail >= 0) at.push([tail, `504b050600000000${le16(9)}${le16(pick([1, 1, 7, 0, 65535]))}${le32(46)}${le32(dir)}0000`]);
    }
  }
  if (chance(0.4)) {
    const pe = pick([0, 64, 128, 0x3c, size - 4, size - 3, size, 0x7fffffff, 0xffffffff]);
    at.push([0x3c, le32(pe)]);
    if (pe >= 0 && pe < size) at.push([pe, pick(["50450000", "50450000", "50450001"])]);
  }
  if (chance(0.2)) at.push([Math.floor(size / 2), "41".repeat(pick([326, 327, 328, 329]))]);
  return { p, size, fill: pick([0x41, 0x41, 0x41, 0]), at: at.filter(([o, h]) => o < size && h !== ""), mode: pick([0o644, 0o755, 0o711, 0o645]) };
}
const pages = ["index.html", "play.HTM", "a.htmlx", "index.html.bak"];
const pageTexts = ["Build/", "xBuild/", "the build/a", "<script src='a.js'>", "<script src=\"a.js?x=1\">", "<a href=\"?q\">", "<a href=\"\">", "<img src=\"data:a\">", "<a href='//b/c'>", "<a href='http://b'>", "game_data/x", "Game_Data/", "é src=\"é.js\"", "SRC\n=\n\"Build\"", "nothing"];
const dirs = ["Build", "build", "Data", "Game_Data", "a+b_Data", "Contents", "Builds", "_Data"];
const inner = ["a.data", "a.log", "x.JSON", "sub/a.wasm", "sub/deep/a", "sub/deep/er/a", "n.md/a.data", "MacOS/Game", "MacOS/.keep"];
function folder(p: string): File[] {
  const files: File[] = [{ p, dir: true }];
  for (const page of pages) if (chance(0.4)) files.push({ p: `${p}/${page}`, text: pick(pageTexts) });
  for (const extra of ["a.js", "é.js", "UnityPlayer.dll", "unityplayer.SO", "UnityPlayer.txt"]) if (chance(0.2)) files.push({ p: `${p}/${extra}`, size: pick([1, 4095, 4096]) });
  const used = new Set<string>();
  for (const d of dirs) {
    if (!chance(0.3) || used.has(d.toLowerCase())) continue;
    used.add(d.toLowerCase());
    files.push({ p: `${p}/${d}`, dir: true });
    for (const i of inner) if (chance(0.3)) files.push({ p: `${p}/${d}/${i}`, size: pick([0, 4095, 4096, 5000]), fill: 0x41, mode: pick([0o644, 0o755]) });
  }
  return files;
}
for (let i = 0; i < 60 * count; i++) {
  const ext = pick(exts);
  const name = ext === "" ? "Game" : `Game.${ext}`;
  const files = chance(0.5) ? folder(pick(["web", "Game.app", "Game.APP"])) : [binary(name)];
  const root = files[0]!.p;
  materialize(join(base, `a${i}`), files);
  const platform = pick(["darwin", "linux", "win32"] as const);
  record.case(`artifact ${i}`, "looksLikePlayer", { files, root, platform }, () => looksLikePlayer(join(base, `a${i}`, root), platform));
}

// ---- drawn tool answers ---------------------------------------------------------------------
const junk = ["", " ", "\r", "\t\u00a0", "\ufeff", "\u2028", "head", "é😀", "0 errors", "3 errors", "error CS0103", "Error  cs12", "7 error", "2 ERROR(S)", "00 error(s)", "compile succeeded", "Verification passed", "still compiling", '{"compileErrors":4}', '"compileErrors" : 0', '"status" : "FAILED"', '"status":"in progress"', '"verified": false', '"success":\ttrue', '"exitCode":01', '"exitCode": 0', '"lastSucceeded":true', "12errors", "99999999999999999999999 error(s)"];
const values = ["null", "5", "[]", "[1]", '"ok"', "{}", '{"ok":true}', '{"ok":1,"reasons":[[],{},null,[null,1],"a",1.50,1e21,-0]}', '{"ok":false,"reasons":["a","b"],"record":{"sessions":[1]}}', '{"ok":true,"record":{"actions":0,"outcome":" "}}', '{"ok":true,"record":{"actions":0.5}}', '{"ok":true,"record":{"outcome":"won"},"reasons":"x"}', '{"ok":true,"record":[1]}', '{"ok":"true","record":{"sessions":{"length":3},"actions":"4"}}', '{"ok":true,"record":null}', '{"ok":true,"record":{"actions":-1,"outcome":"\\ufeff"}}', '{"receipt":"r9"}', '{"receipt":" \\n"}', '{"receipt":7}', '{"a":1,"a":2,"receipt":"x","receipt":"y"}', "{bad", '{"ok":true}trailing', '{"ok":true,"artifact":{"path":"$ROOT/none","exists":true}}', '{"ok":true,"artifact":{"path":"$ROOT","exists":true,"sizeBytes":"9"}}', '{"ok":true,"artifact":[],"result":[]}', '{"ok":true,"artifact":{"path":"$ROOT/web","exists":true,"sizeBytes":0},"result":{"target":"webgl","scenes":[],"durationMs":0,"exitCode":-1},"measuredAt":""}', '{"ok":true,"artifact":{"path":"$ROOT/web/","exists":"true"}}', '{"reasons":[[["deep",["er"]]],"b"]}'];
const fences = [(b: string) => "```json\n" + b + "\n```", (b: string) => "```json  \n\n" + b + "\n```", (b: string) => "```json\n" + b + "\n   ```", (b: string) => "```JSON\n" + b + "\n```", (b: string) => "```json\r\n" + b + "\r\n```", (b: string) => "```json" + b + "```", (b: string) => "```strada-evidence\n" + b + "\n```", (b: string) => "```strada-evidence \t\n" + b + "\n \n```", (b: string) => "```strada-evidence\n" + b, (b: string) => b];
function content(): string {
  const parts: string[] = [];
  for (let n = Math.floor(next() * 4); n >= 0; n--) {
    parts.push(chance(0.5) ? pick(junk) : pick(fences)(pick(values)));
    if (chance(0.1)) parts.push("😀".repeat(pick([79, 80, 81, 149, 150, 151, 600, 1001])));
  }
  return parts.join(pick(["\n", "\n", " ", ""]));
}
const web: File[] = [{ p: "web/index.html", text: "Build/" }, { p: "web/Build/a.data", size: 4096 }];
materialize(join(base, "built"), web);
const out = join(base, "built");
// A receipt is JSON text held in JSON text, which escapes the folder once more.
const masked = (value: unknown) => JSON.parse(JSON.stringify(value ?? null).split(inJson(inJson(out))).join("$ROOT").split(inJson(out)).join("$ROOT"));

// The guardian's compile rung is a literal inside the stage: its text is cut out and run.
const source = readFileSync(join(import.meta.dirname, "../../../../src/core/bootstrap-stages/stage-runtime.ts"), "utf8");
const from = source.indexOf("async (projectRoot) => {", source.indexOf("realTreeGuardian = new RealTreeGuardian({"));
const literal = source.slice(from, source.indexOf("// The play rung:", from)).trim().replace(/,$/, "");
const js = ts.transpileModule(`globalThis.__verify = (registry) => ${literal};`, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
(0, eval)(js);
const makeVerify = (globalThis as unknown as { __verify: (registry: unknown) => (root: string) => Promise<unknown> }).__verify;

const calls: unknown[] = [];
const registry = (names: string[], reply: unknown) => ({
  getAvailableToolNames: () => names,
  execute: async (name: string, input: Record<string, unknown>, context: unknown) => {
    calls.push(plain({ name, input, context }));
    return reply as { content?: unknown; isError?: boolean };
  },
});
for (let i = 0; i < 60 * count; i++) {
  // A line the answer is cut from must not hold a path: the two sides' folders differ in length.
  const drawn = content();
  const text = drawn.includes("$ROOT") ? `head\n${drawn}` : drawn;
  const isError = chance(0.4);
  const real = text.split("$ROOT").join(inJson(out));
  record.case(`parse ${i}`, "parsePlayerBuildOutput", { files: web, content: text }, () => masked(parsePlayerBuildOutput(real)));
  record.case(`evidence ${i}`, "buildEvidenceFromToolResult", { files: web, content: text, isError }, () => masked(buildEvidenceFromToolResult({ content: real, isError })));
  record.case(`receipt ${i}`, "extractReceipt", { content: text }, () => extractReceipt(text));
  const reply = { content: text, isError };
  const asked = async (names: string[], make: (r: any) => () => Promise<unknown>) => {
    calls.length = 0;
    const answer = plain(await make(registry(names, reply))());
    return { answer, calls: plain(calls) };
  };
  const registered = chance(0.97);
  const input = { reply, registered };
  await record.caseAsync(`compile ${i}`, "verifyCompile", { ...input, runId: "r" }, () => asked(registered ? ["unity_verify_change"] : [], (r) => () => makeVerifyCompile(r)("/invented/project", "r")));
  await record.caseAsync(`guardian verify ${i}`, "guardianVerify", input, () => asked(registered ? ["unity_verify_change"] : [], (r) => () => makeVerify(r)("/invented/project")));
  await record.caseAsync(`guardian play ${i}`, "guardianPlay", input, () => asked(registered ? ["unity_playthrough"] : [], (r) => () => makeGuardianPlay(r)("/invented/project")));
  await record.caseAsync(`player run ${i}`, "runPlayer", { ...input, spec: null, dispatch: null }, async () => {
    calls.length = 0;
    try {
      return { answer: plain(await makeRunPlayer(registry(registered ? ["unity_run_player"] : [], reply))("/invented/project", "/invented/game.apk")), calls: plain(calls) };
    } catch (error) {
      const e = error as Error & { receipt?: string };
      // The port's error text is UTF-8: a pair the cut halves is U+FFFD there.
      return { thrown: e.message.toWellFormed(), name: e.name, receipt: e.receipt ?? null, calls: plain(calls) };
    }
  });
}

// ---- the device installer and the owner's limits ---------------------------------------------
const INSTALL = "unity_install_player";
const LIST = "unity_list_install_targets";
const ids = ["PHONE-1", "phone-1", "emulator-5554", "emulator-", "emulator-5554\n", "xemulator-1", "", "é😀"];
const target = () => pick([
  "null", "5", '"PHONE-1"', "[]", "{}",
  ...["android", "ios", "Android", "tvos"].flatMap((p) => ids.slice(0, 3).map((id) => `{"platform":"${p}","${pick(["id", "udid", "name"])}":"${id}"}`)),
  '{"id":"PHONE-1"}', '{"id":"PHONE-1","platform":null}', '{"id":"PHONE-1","platform":["android"]}',
]);
function listing(): string {
  const targets = Array.from({ length: Math.floor(next() * 4) }, target).join(",");
  return pick([
    `x\n\`\`\`json\n{"targets":[${targets}]}\n\`\`\``, `x\n\`\`\`json\n{"targets":[${targets}]}\n\`\`\``, `x\n\`\`\`json\n{"targets":[${targets}]}\n\`\`\``,
    `{"targets":[${targets}]}`, "```json\nnull\n```", "```json\n{}\n```", '```json\n{"targets":{}}\n```', '```json\n{"targets":"PHONE-1"}\n```', "```json\n{\n```", "",
  ]);
}
const thrower = (message: string) => async () => { throw new Error(message); };
for (let i = 0; i < 50 * count; i++) {
  const settings = {
    ...(chance(0.8) ? { deviceId: pick(ids) } : {}),
    ...(chance(0.6) ? { allowProvisioningUpdates: chance(0.5) } : {}),
  };
  const offered = [INSTALL, LIST].filter(() => chance(0.93));
  const input = { settings, offered, listed: chance(0.05) ? null : listing(), answer: chance(0.05) ? null : content(), platform: pick(["android", "ios"]) };
  await record.caseAsync(`install ${i}`, "install", input, async () => {
    const asked: unknown[] = [];
    const installer = makeDeviceInstaller({
      getAvailableToolNames: () => offered,
      execute: async (name, given, context) => {
        asked.push(plain({ name, input: given, context }));
        const text = name === LIST ? input.listed : input.answer;
        if (text === null) await thrower(`${name} broke`)();
        return { content: text, isError: true };
      },
    }, settings);
    let answer: unknown;
    try {
      answer = plain(await installer.install("/p", "/p/Game.apk", input.platform as "ios", "run-9"));
    } catch (error) {
      answer = { thrown: (error as Error).message };
    }
    return { named: installer.namesADevice, exports: installer.simulatorExport !== undefined, answer, calls: asked };
  });

  const worker: Record<string, unknown> = { platform: "android" };
  if (chance(0.7)) worker["deviceId"] = pick<unknown>([...ids, 5554, null, ["emulator-1"], true, {}]);
  if (chance(0.5)) worker["uninstallExisting"] = pick<unknown>([true, false, null, 0]);
  if (chance(0.5)) worker["allowProvisioningUpdates"] = pick<unknown>([true, false, null, "yes"]);
  worker["watchSeconds"] = 3;
  const said = content();
  await record.caseAsync(`limits ${i}`, "limits", { settings, worker, said }, async () => {
    let passed: unknown;
    const tool = { execute: async (given: Record<string, unknown>) => { passed = plain(given); return { content: said, isError: true }; } };
    const kept = { get: () => tool };
    holdToOwnerLimits(kept, settings);
    // A second holder with other settings adds nothing.
    holdToOwnerLimits(kept, { deviceId: "PHONE-1", allowProvisioningUpdates: true });
    const before = JSON.stringify(worker);
    const result = await (tool.execute as (i: Record<string, unknown>, c: unknown) => Promise<unknown>)(worker, {});
    if (JSON.stringify(worker) !== before) throw new Error("the caller's input changed");
    return { passed, result: plain(result) };
  });
}

// ---- the campaign's messenger ----------------------------------------------------------------
for (const told of [undefined, true, false, "fails"] as const) {
  await record.caseAsync(`messenger ${String(told)}`, "messenger", { told: told ?? null }, async () => {
    const events: string[] = [];
    const send = async (chat: string, text: string) => { await null; events.push(`${chat}: ${text}`); if (told === "fails") throw new Error("gone"); };
    const channel = { sendMarkdown: send, ...(typeof told === "boolean" ? { sendMarkdownDelivered: async (c: string, t: string) => { await send(c, t); return told; } } : {}) };
    try {
      await makeCampaignMessenger(channel, () => events.push("after"))("chat", "text api_key=abcdefghijklmnopqrstuvwxyz123456 end");
      events.push("resolved");
    } catch (error) {
      events.push(`threw ${(error as Error).message}`);
    }
    return events;
  });
}

// ---- the heartbeat file ----------------------------------------------------------------------
const crons = ["*/5 * * * *", "0 9 * * 1-5", "61 * * * *", "* * * *", "0 0 31 2 *", "@daily", "*/10 * * * * *", "0 9 * * MON", ""];
const fields: Record<string, () => string> = {
  type: () => pick(["cron", "file-watch", "checklist", "webhook", "Cron", "WEBHOOK", "timer", ""]),
  cron: () => pick(crons),
  action: () => pick(["Do it", "Ünïcode 😀", "", "a: b: c"]),
  path: () => pick(["Assets", "./Assets/", "../out", "/etc", "$ROOT/Assets", "Assets/../..", "..hidden", "", "."]),
  pattern: () => pick(["*.cs", "**/*.{cs,md}", "[", ""]),
  debounce: () => pick(["100", "0", "-5", "abc", "1.9", "2000ms"]),
  recursive: () => pick(["true", "FALSE", "maybe"]),
  ignore: () => pick(["a, b,,c", ",", "*.meta"]),
  cooldown: () => pick(["60", "0", "x", "-1", "1e3"]),
  enabled: () => pick(["true", "True", "false", "no"]),
  timeout: () => pick(["5", "x"]),
};
const items = ["- [ ] Check every morning", "- [x] Done daily", "- [ ] 🔴 Ship weekly on friday", "* [ ] every 90 min", "- [ ] every 5 minutes run", "- [ ] none", "- [X] every hour"];
function heartbeat(): string {
  const lines = [pick(["# HEARTBEAT", "", "intro ### not", "```"])];
  for (let n = 1 + Math.floor(next() * 4); n > 0; n--) {
    lines.push(`${pick(["###", "###", "###", "##", "####"])} ${pick(["Morning Check", "Build Watch!", "İstanbul Watch", "hook-1", "hook 1", "--", `T${n}`, `U ${n}`])}`);
    const kind = pick(["cron", "file-watch", "checklist", "webhook"]);
    if (chance(0.8)) lines.push(`- type: ${kind}`);
    for (const [name, value] of Object.entries(fields)) {
      const wanted = { cron: ["cron", "action"], "file-watch": ["path", "action"], checklist: ["action"], webhook: ["action"] }[kind]!.includes(name);
      if (chance(wanted ? 0.95 : name === "type" ? 0 : 0.15)) lines.push(`${pick(["- ", "- ", "  - ", "* "])}${pick([name, name, name.toUpperCase()])}: ${value()}`);
    }
    for (const item of items) if (chance(kind === "checklist" ? 0.4 : 0.03)) lines.push(item);
    if (chance(0.5)) lines.push("");
  }
  return lines.join(pick(["\n", "\n", "\r\n"]));
}
const logged: unknown[] = [];
const said = (level: string) => (message: string, meta?: unknown) => { logged.push([level, message, meta === undefined ? null : plain(meta)]); };
const logger = { debug: said("debug"), info: said("info"), warn: said("warn"), error: said("error") } as never;
let project = 0;
async function triggers(name: string, input: { content: string | null; file: string; suffix?: string; timezone?: string; prepare?: string }): Promise<void> {
  const root = join(base, `h${project++}`);
  mkdirSync(join(root, "Assets"), { recursive: true });
  if (input.prepare === "directory") mkdirSync(join(root, "HEARTBEAT.md"));
  if (input.prepare === "bytes") writeFileSync(join(root, "HEARTBEAT.md"), Buffer.from("fffe23c3280a", "hex"));
  else if (input.content !== null) writeFileSync(join(root, "HEARTBEAT.md"), input.content.split("$ROOT").join(root));
  logged.length = 0;
  const registry = new TriggerRegistry();
  await record.caseAsync(name, "loadTriggers", input, async () => {
    let result: ReturnType<typeof loadDaemonTriggersStage> | undefined;
    let thrown: unknown = null;
    try {
      result = loadDaemonTriggersStage({
        daemonConfig: {
          timezone: input.timezone ?? "",
          heartbeat: { heartbeatFile: input.file.split("$ROOT").join(root) },
          triggers: { checklistMorningHour: 9, checklistAfternoonHour: 14, checklistEveningHour: 18, defaultDebounceMs: 250 },
        } as never,
        logger,
        triggerRegistry: registry,
        projectRoot: root + (input.suffix ?? ""),
      });
    } catch (error) {
      const e = error as Error & { code?: string };
      thrown = { name: e.name, message: e.message, code: e.code ?? null };
    }
    const all = registry.getAll();
    const seen = {
      thrown,
      path: result?.heartbeatPath ?? null,
      webhooks: result ? [...result.webhookTriggers.keys()] : null,
      triggers: all.map((t) => ({ name: t.metadata.name, description: t.metadata.description, type: t.metadata.type, cooldown: Number.isNaN(t.metadata.cooldownSeconds) ? "NaN" : t.metadata.cooldownSeconds ?? null })),
      logged,
    };
    for (const t of all) await t.dispose?.();
    return JSON.parse(JSON.stringify(seen).split(inJson(root)).join("$ROOT"));
  });
}
await triggers("heartbeat: missing", { content: null, file: "HEARTBEAT.md" });
await triggers("heartbeat: a missing folder", { content: null, file: "a/b/HEARTBEAT.md" });
await triggers("heartbeat: a directory", { content: null, file: "HEARTBEAT.md", prepare: "directory" });
await triggers("heartbeat: under a file", { content: "x", file: "HEARTBEAT.md/x" });
await triggers("heartbeat: not utf-8", { content: null, file: "HEARTBEAT.md", prepare: "bytes" });
await triggers("heartbeat: above the root", { content: "x", file: "../HEARTBEAT.md" });
await triggers("heartbeat: elsewhere", { content: "x", file: "/elsewhere/HEARTBEAT.md" });
await triggers("heartbeat: the root itself", { content: "x", file: "." });
await triggers("heartbeat: absolute, a trailing separator", { content: "", file: "$ROOT/HEARTBEAT.md", suffix: "//" });
await triggers("heartbeat: two of one name", { content: "### A b\n- type: webhook\n- action: one\n### a B\n- type: webhook\n- action: two\n", file: "HEARTBEAT.md" });
await triggers("heartbeat: an unknown time zone", { content: "### A\n- type: cron\n- cron: 0 9 * * *\n- action: one\n", file: "HEARTBEAT.md", timezone: "Mars/Base" });
await triggers("heartbeat: an unknown time zone for a list", { content: "### A\n- type: checklist\n- [ ] every morning\n", file: "HEARTBEAT.md", timezone: "Mars/Base" });
for (let i = 0; i < 50 * count; i++) await triggers(`heartbeat ${i}`, { content: heartbeat(), file: "HEARTBEAT.md", timezone: pick(["", "Europe/Istanbul", "UTC"]) });

rmSync(base, { recursive: true, force: true });
record.write(process.argv[2]!);
