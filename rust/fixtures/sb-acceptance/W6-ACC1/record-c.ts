// Records the originals of producer-evidence, producer-failure, file-freshness, project-repository,
// how-to-run and artifact-run-command at their public surface. `$T` stands for the world's folder.
// SB_SEED draws held-out inputs.
import crypto from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { artifactRunCommand } from "../../../../src/campaign/artifact-run-command.js";
import { FILE_MTIME_TOLERANCE_MS, writtenBefore } from "../../../../src/campaign/file-freshness.js";
import { extractCoreLoop, readUnityVersion, renderHowToRun, suiteCommand, testPlatformFromVerdict } from "../../../../src/campaign/how-to-run.js";
import {
  isSha256, issueRunId, nextSessionBatch, parseProducerEvidence, receiveEvidence, recordSha256,
  sessionsRequested, sessionsThatFitOneRun,
} from "../../../../src/campaign/producer-evidence.js";
import { ProducerFailure, receiptOfFailure } from "../../../../src/campaign/producer-failure.js";
import { certainlyNoRepository, gitAbove } from "../../../../src/campaign/project-repository.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC1 (evidence and files)");
const seed = Number(process.env.SB_SEED ?? 6103);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const soup = (words: readonly string[], most: number, join_ = " ") => some(words, most).join(join_);
/** Mostly the sound value, sometimes another. */
const mostly = <T>(sound: T, others: readonly unknown[], one = 10): unknown => (int(one) === 0 ? pick(others) : sound);
/** An object without the properties whose value is `undefined`. */
const present = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

// ---- evidence ------------------------------------------------------------------------------------
const kinds = ["compile", "playmode-suite", "player-build", "playthrough", "player-install"] as const;
const media = ["compiler", "editor", "builder", "player", "emulator", "simulator", "device"] as const;
const REV = "0123456789abcdef".repeat(3).slice(0, 40);
const ART = "f0".repeat(32);
const revisions = [REV, REV, REV, "", "a".repeat(40), "abc", "abcdefg😀xyz", "\ud800"];
const digests = [ART, ART, ART, "e1".repeat(32), "", "?".repeat(64), "abc", ART.toUpperCase(), ART + "\n"];
const odd = [null, 0, 1, -1, 1.5, 7, 1e9, 999999999, "1", "true", true, false, [], {}, "", "x"];
const session = (i: number) => present({
  requestedIndex: mostly(i, [...odd, i + 1, undefined], 14),
  index: mostly(i, [...odd, i + 1, undefined], 14),
  observedIndex: mostly(pick([i, undefined]), [...odd, i + 1], 9),
  identityVerified: mostly(true, [...odd, undefined], 9),
  identitySource: mostly(pick(["active-session", "start-acceptance", undefined]), ["unverified", "other", null, 3], 6),
  actions: mostly(3, [...odd, undefined], 30),
  outcome: mostly(pick(["Won", "Lost", "None", "😀", "\ud800"]), [...odd, undefined], 30),
  reachedOutcome: mostly(true, [...odd, undefined], 30),
  seconds: mostly(pick([0, 1.5, 30]), [-1, -0, 1e308, "1", null, undefined], 20),
});
function evidence(b: { kind: string; medium: string; runId: string; revision: string }, catalogue: number) {
  const count = pick([catalogue, catalogue, catalogue - 1, 0, 1, catalogue + 1]);
  return present({
    schemaVersion: mostly(1, [2, 0, "1", null, undefined, 1.0], 25),
    runId: mostly(b.runId, ["run-2", "", "   ", "\u00a0\ufeff", "x".repeat(200), "x".repeat(201), "😀".repeat(100), "😀".repeat(101), "\ud800", 4, null, undefined], 14),
    kind: mostly(b.kind, [...kinds, "vibes", 1, undefined], 14),
    medium: mostly(b.medium, [...media, "oracle", null, undefined], 8),
    revision: mostly(b.revision, [...revisions, 4, null, undefined], 8),
    target: mostly(pick(["ios", undefined]), ["android", "", 4, "😀\ud800"], 6),
    artifactSha256: mostly(pick([ART, undefined]), [...digests, 4, null], 5),
    execution: mostly({
      completed: mostly(true, [false, "true", null], 14),
      exitCode: mostly(pick([0, 0, 0, null]), [1, 42, -1, 1.5, "0", 1e300, -0, undefined], 8),
      timedOut: mostly(false, [true, 0, undefined], 14),
    }, [null, [], 5, "x", undefined, {}], 25),
    sessions: mostly(pick([undefined, Array.from({ length: Math.max(0, count) }, (_u, i) => session(i + 1))]), [[], [null], [[]], {}, "x", null, Array.from({ length: pick([24, 25]) }, (_u, i) => session(i + 1))], 14),
    sessionCount: mostly(pick([undefined, catalogue]), [0, 1, 12, 13, 25, -1, 1.5, "3", null, 1e9], 5),
    payload: mostly(pick([undefined, { ok: true, n: [1, { m: "é" }] }]), [null, [], 3, "x", {}], 6),
  });
}
const bytesOf = (value: unknown) => {
  const text = JSON.stringify(value);
  const k = int(40);
  if (k === 0) return text.slice(0, int(text.length));
  if (k === 1) return `  ${text}\n`;
  if (k === 2) return text.replace('"runId"', '"runId":"first","runId"');
  if (k === 3) return text.replace("{", '{"__proto__":{"a":1},');
  if (k === 4) return `\ufeff${text}`;
  return text;
};
for (const [i, bytes] of [undefined, "", "   ", "\u00a0\u2028", "null", "[]", "1", '"x"', "{}", "{not json", '{"schemaVersion":1}', '{"schemaVersion":1.0,"runId":"r","kind":"compile","medium":"editor","execution":{"completed":true,"exitCode":1e999,"timedOut":false}}'].entries()) {
  record.case(`parse-fixed-${i}`, "parse", [bytes ?? null], () => parseProducerEvidence(bytes));
}
for (let i = 0; i < 600; i++) {
  const catalogue = pick([1, 2, 3, 3, 3, 12, 13]);
  const kind = pick(kinds);
  const medium = pick(media);
  // The ticket's own strings are the coordinator's: well-formed text.
  const revision = pick(revisions.slice(0, -1));
  const binding = present({
    campaignId: "camp", generation: 0, milestoneId: "m", attemptId: "a", runId: pick(["run-1", "run-1", "😀"]), kind,
    medium: mostly(medium, [pick(media), [medium], [pick(media), medium], ["compiler", "editor"], []], 4),
    revision, dirty: int(20) === 0,
    target: mostly(undefined, ["ios", "android", ""], 4),
    processOwned: mostly(undefined, [true, false], 3),
    ownsProcess: mostly(undefined, [[], [medium], ["compiler"], ["player", "device"]], 6),
    artifactSha256: mostly(pick([ART, ART, undefined]), digests, 4),
  });
  const ticket = int(30) === 0 ? undefined : present({
    binding, issuedAt: 1,
    requestedSessions: pick<unknown>([undefined, [], [1], [1, 2], [catalogue], "all", "all", "all", [2.5], [0]]),
  });
  const bytes = bytesOf(evidence({ kind, medium, runId: binding.runId as string, revision }, catalogue));
  const transport = {
    completed: mostly(true, [false], 15) as boolean,
    exitCode: mostly(pick([0, null]), [1, 42, -1, 1.5], 12) as number | null,
    timedOut: mostly(false, [true], 20) as boolean,
  };
  const opts = present({
    revisionNow: mostly(revision, [REV, "", "moved-to-another-revision", "abcdefg😀", undefined], 10),
    dirtyNow: mostly(false, [true, undefined], 12),
    artifactSha256: mostly(pick([ART, ART, undefined]), digests, 4),
    sourceUnknown: mostly(undefined, [true, false], 15),
  });
  record.case(`receive-${i}`, "receive", [ticket ?? null, bytes, transport, opts], () =>
    receiveEvidence(ticket as never, bytes, transport, opts as never));
  if (i % 3 === 0) record.case(`parse-${i}`, "parse", [bytes], () => parseProducerEvidence(bytes));
}
// Sound records, so that the session checks are reached.
for (let i = 0; i < 350; i++) {
  const catalogue = pick([1, 2, 3, 12, 13, 24, 25]);
  const wanted = pick<unknown>([[1], [2], [1, 2], [1, 1], [7], "all", "all", "all", [], undefined, [2.5]]);
  const listed = pick([0, 1, 2, 3, Math.min(catalogue, 24), Math.min(catalogue, 24)]);
  const sessions = Array.from({ length: listed }, (_u, n) => {
    const index = mostly(n + 1, [1, 2, 0, 7, 99], 9) as number;
    return present({
      requestedIndex: mostly(index, [n + 1, 1, 8], 9),
      index,
      observedIndex: mostly(pick([index, index, undefined]), [0, 1, 9], 9),
      identityVerified: mostly(true, [false], 12),
      identitySource: mostly(pick(["active-session", "start-acceptance", undefined]), ["unverified", "active-session"], 8),
      actions: 3, outcome: "Won", reachedOutcome: true, seconds: 1,
    });
  });
  const sent = JSON.stringify(present({
    schemaVersion: 1, runId: "r", kind: "playthrough", medium: "editor", revision: REV,
    execution: { completed: true, exitCode: 0, timedOut: false },
    sessions: int(15) === 0 ? undefined : sessions,
    sessionCount: pick([undefined, 0, catalogue, catalogue, catalogue, catalogue]),
  }));
  const ticket = present({
    binding: { campaignId: "c", generation: 0, milestoneId: "m", attemptId: "a", runId: "r", kind: "playthrough", medium: "editor", revision: REV, dirty: false },
    issuedAt: 1, requestedSessions: wanted,
  });
  const transport = { completed: true, exitCode: 0, timedOut: false };
  const opts = { revisionNow: REV, dirtyNow: false };
  record.case(`sessions-${i}`, "receive", [ticket, sent, transport, opts], () => receiveEvidence(ticket as never, sent, transport, opts));
}
// Every digest against every digest, and every exit code against every ownership.
function grid(name: string, over: Record<string, unknown>, sentOver: Record<string, unknown>, transportCode: number | null, measured?: string) {
  const ticket = {
    binding: { campaignId: "c", generation: 0, milestoneId: "m", attemptId: "a", runId: "r", kind: "playthrough", medium: "player", revision: REV, dirty: false, ...over },
    issuedAt: 1,
  };
  const sent = JSON.stringify({
    schemaVersion: 1, runId: "r", kind: "playthrough", medium: "player", revision: REV,
    execution: { completed: true, exitCode: 0, timedOut: false }, ...sentOver,
  });
  const transport = { completed: true, exitCode: transportCode, timedOut: false };
  const opts = present({ revisionNow: REV, dirtyNow: false, artifactSha256: measured });
  record.case(name, "receive", [present({ ...ticket, binding: present(ticket.binding) }), sent, transport, opts], () =>
    receiveEvidence(present({ ...ticket, binding: present(ticket.binding) }) as never, sent, transport, opts as never));
}
const sides = [ART, "e1".repeat(32), "", "?".repeat(64), undefined];
for (const [i, built] of sides.entries()) {
  for (const [j, named] of sides.entries()) {
    for (const [k, measured] of sides.entries()) {
      grid(`artifact-${i}-${j}-${k}`, { artifactSha256: built }, { artifactSha256: named }, 0, measured);
    }
  }
}
for (const [i, owned] of [undefined, true, false].entries()) {
  for (const [j, owns] of [undefined, [], ["player"], ["editor"]].entries()) {
    for (const [k, code] of [0, null, 7].entries()) {
      for (const [l, seen] of [0, null, 42].entries()) {
        grid(`exit-${i}-${j}-${k}-${l}`, { processOwned: owned, ownsProcess: owns, artifactSha256: ART }, { artifactSha256: ART, execution: { completed: true, exitCode: code, timedOut: false } }, seen, ART);
      }
    }
  }
}
const specWords = ["all", "ALL", "1", "2", "3", "5", "12", "13", "100", "0", "-", ",", " ", "-", ",", "x", "1.5", "2e1", "0x3", "0b11", "+4", "Infinity", "İ", "\t", "\u00a0", ".0", "007"];
for (let i = 0; i < 400; i++) {
  const spec = i === 0 ? undefined : soup(specWords, 7, "");
  record.case(`asked-${i}`, "asked", [spec ?? null], () => sessionsRequested(spec));
}
const numbers = [0, -0, 1, 2, 2.5, 3, 5, 11, 12, 13, 24, 30, 45, 100, -1, -45, 3600, 1e9, NaN, Infinity, -Infinity, -5, 0.4];
for (let i = 0; i < 150; i++) {
  const catalogue = pick([1, 2, 3, 13, 30, 100, 0, -1, 2.5, NaN, Infinity, 1e300]);
  const played = some([1, 2, 3, 4, 5, 6, 12, 13, 99, 0, NaN, 2.5], 20);
  const size = pick(numbers);
  record.case(`batch-${i}`, "batch", [catalogue, played, size], () => nextSessionBatch(catalogue, played, size));
  const [deadline, boot, budget] = [pick(numbers), pick(numbers), pick([undefined, 2_700_000, ...numbers])];
  record.case(`fit-${i}`, "fit", [deadline, boot, budget ?? null], () => sessionsThatFitOneRun(deadline, boot, budget));
}
for (const [i, text] of ["", "a", "😀", "\ud800", "é\n", ART, ...digests].entries()) {
  record.case(`sha-${i}`, "sha", [text], () => [recordSha256(text), isSha256(text)]);
}
let uuid = 0;
crypto.randomUUID = () => `00000000-0000-4000-8000-${String(++uuid).padStart(12, "0")}` as never;
syncBuiltinESMExports();
record.case("run-id", "runId", [], () => [issueRunId(), issueRunId()]);

// ---- failures, freshness, the run command --------------------------------------------------------
for (const [i, thrown] of [null, "text", 4, [], {}, { receipt: "" }, { receipt: " \u00a0\ufeff\n" }, { receipt: " x " }, { receipt: 4 }, { receipt: null }, { receipt: { a: 1 } }, { receipt: "\ud800" }, { message: "m", receipt: "{}" }].entries()) {
  record.case(`receipt-${i}`, "receipt", [thrown], () => receiptOfFailure(thrown));
}
for (const [i, receipt] of [undefined, "", "  ", "{}"].entries()) {
  record.case(`failure-${i}`, "failure", ["the run failed", receipt ?? null], () => {
    const failure = new ProducerFailure("the run failed", receipt);
    return [failure.name, failure.message, failure.receipt ?? null, receiptOfFailure(failure) ?? null];
  });
}
record.case("tolerance", "tolerance", [], () => FILE_MTIME_TOLERANCE_MS);
for (let i = 0; i < 60; i++) {
  const since = pick([0, 1_000, 1_700_000_000_000, NaN, Infinity]);
  const mtime = since + pick([-51, -50.001, -50, -49.999, -1, 0, 1, 100]);
  record.case(`fresh-${i}`, "fresh", [mtime, since], () => writtenBefore(mtime, since));
}
const pieces = ["a", " ", "/", ".app", ".APP", "index.html", "INDEX.HTML", ".apk", ".Apk", ".exe", "\"", "$x", "İ", "K", "Game", ".aPP", "\n"];
for (let i = 0; i < 150; i++) {
  const path = i === 0 ? undefined : soup(pieces, 5, "");
  record.case(`command-${i}`, "command", [path ?? null], () => artifactRunCommand(path));
}

// ---- HOW_TO_RUN ----------------------------------------------------------------------------------
const loop = ["Core loop", "core mechanic", "CORE MECHANICS", "Core gameplay", "core game loop", "core gameplay loop", "Core", "loop", "owner", ":", ":", "**", "*", "_", "#", "##", "|", ">", "-", " ", " ", "\n", "\n", "\n", "\t", "\r", "\u00a0", "\u2028", "Stack the blocks", "😀", "İ", "COREİ LOOP", "\ufeff", "."];
for (let i = 0; i < 350; i++) {
  const text = soup(loop, 16, pick(["", "", " "]));
  record.case(`loop-${i}`, "loop", [text], () => extractCoreLoop(text) ?? null);
}
for (const [i, length] of [599, 600, 601, 602, 1500].entries()) {
  for (const [j, value] of ["a".repeat(length), "a".repeat(length - 2) + "😀", "a".repeat(length - 1) + "😀z", "😀".repeat(length)].entries()) {
    const text = j % 2 ? `Core loop\n\n  ${value}  ` : `| Core loop: ${value}`;
    record.case(`long-${i}-${j}`, "loop", [text], () => extractCoreLoop(text) ?? null);
  }
}
const verdictWords = ["PlayMode", "playmode", "EditMode", "EDITMODE", "xPlayMode", "PlayModes", "Play Mode", "passed", "é", "ſ", " ", "-", "_", "K"];
for (let i = 0; i < 150; i++) {
  const verdict = i === 0 ? undefined : soup(verdictWords, 5, pick(["", " "]));
  record.case(`verdict-${i}`, "verdict", [verdict ?? null], () => testPlatformFromVerdict(verdict) ?? null);
  const root = pick(["/p", "/p/Game", "/p/Game/", "/", "", "C:\\x", "/a b/\"q\""]);
  const platform = pick([undefined, "", "PlayMode", "EditMode"]);
  record.case(`suite-${i}`, "suite", [root, platform ?? null], () => suiteCommand(root, platform));
}
const maybe = (values: readonly string[]) => pick<string | undefined>([undefined, "", ...values, ...values]);
const scenes = () => some(["Assets/A.unity", "Assets/Scenes/B b.unity", "é.unity", ""], 3);
for (let i = 0; i < 150; i++) {
  const facts = present({
    projectRoot: pick(["/p/Game", "/p/Game/", "/", "", "rel", "/a/😀"]),
    unityVersion: maybe(["6000.0.1f1"]),
    unityVersionNote: maybe(["no file"]),
    entryScene: maybe(["Assets/Main.unity"]),
    entryObjects: pick([undefined, 0, 1, 47, 2.5, NaN, 1e21]),
    entryNote: maybe(["nothing is enabled"]),
    scaffolding: scenes(),
    unclassified: scenes(),
    otherEnabled: pick([0, -0, 1, 2, 7, 1e21]),
    coreLoop: maybe(["Stack blocks.", "a\nb  "]),
    coreLoopNote: maybe(["no GDD"]),
    gddPath: maybe(["docs/GDD.md"]),
    suiteVerdict: maybe(["3 of 3 passed", "PlayMode ok\n\n"]),
    suiteUnfiltered: pick([undefined, true, false]),
    suiteNote: maybe(["no verdict"]),
    testPlatform: maybe(["PlayMode", "EditMode"]),
  });
  record.case(`render-${i}`, "render", [facts], () => renderHowToRun(facts as never));
}
const versions = ["m_EditorVersion: 6000.0.41f1\n", "m_EditorVersion:6000\r\nm_EditorVersion: 2\n", "m_EditorVersion:\n  2022.3\n", "m_EditorVersion: a b\n", "  m_EditorVersion: 1\n", "\ufeffm_EditorVersion: 1\n", "x\nm_EditorVersion:\t9 \u00a0\n", "m_EditorVersionWithRevision: 1\n", "", "m_EditorVersion: \u2028", "a\u2028m_EditorVersion: 3\u2029"];
for (const [i, raw] of versions.entries()) {
  record.case(`version-${i}`, "version", [raw, null], () => readUnityVersion("/p", () => raw));
}
record.case("version-thrown", "version", [null, "no such thing"], () => readUnityVersion("/p", () => { throw new Error("no such thing"); }));

// ---- the file system -----------------------------------------------------------------------------
/** `[kind, path, contents or link target]` */
type Step = [string, string, string?];
function world<T>(steps: Step[], call: (root: string) => T): T {
  const root = mkdtempSync(join(tmpdir(), "w6c-"));
  try {
    for (const [kind, path, body] of steps) {
      const at = join(root, path);
      mkdirSync(join(at, ".."), { recursive: true });
      if (kind === "dir") mkdirSync(at, { recursive: true });
      else if (kind === "link") symlinkSync(body!, at);
      else writeFileSync(at, body ?? "");
    }
    const out = JSON.stringify(call(root) ?? null);
    return JSON.parse(out.split(root).join("$T")) as T;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
const settings = "game/ProjectSettings";
const file = `${settings}/ProjectVersion.txt`;
const disks: [string, Step[]][] = [
  ["read", [["file", file, "m_EditorVersion: 6000.0.41f1\n"]]],
  ["none", [["dir", "game"]]],
  ["directory", [["dir", file]]],
  ["parent-is-a-file", [["file", settings, "x"]]],
  ["dangling", [["link", file, "nowhere"]]],
  ["loop", [["link", file, "ProjectVersion.txt"]]],
];
for (const [name, steps] of disks) {
  record.case(`disk-${name}`, "disk", [steps, "game"], () => world(steps, (root) => readUnityVersion(join(root, "game"))));
}
const gits: [string, Step[], string][] = [
  ["none", [["dir", "a/b"]], "a/b"],
  ["here", [["dir", "a/b/.git"]], "a/b"],
  ["above", [["dir", "a/.git"], ["dir", "a/b/c"]], "a/b/c"],
  ["file", [["file", "a/.git", "gitdir: x"]], "a/b"],
  ["below", [["dir", "a/b/c/.git"]], "a/b"],
  ["missing-project", [["dir", "a/.git"]], "a/not/there"],
  ["dots", [["dir", "a/.git"], ["dir", "c"]], "a/x/../../c"],
  ["dots-back", [["dir", "a/.git"], ["dir", "c"]], "c/../a"],
  ["dangling", [["link", "a/.git", "nowhere"]], "a"],
  ["linked", [["dir", "real"], ["link", "a/.git", "../real"]], "a"],
  ["slash", [["dir", "a/.git"]], "a/b/"],
];
for (const [name, steps, project] of gits) {
  record.case(`git-${name}`, "git", [steps, project], () => world(steps, (root) => gitAbove(`${root}/${project}`)));
  for (const [j, env] of [{}, { GIT_DIR: "" }, { GIT_DIR: "/x" }, { GIT_WORK_TREE: "/y" }, { GIT_WORK_TREE: "" }].entries()) {
    record.case(`norepo-${name}-${j}`, "norepo", [steps, project, env], () => world(steps, (root) => certainlyNoRepository(`${root}/${project}`, env)));
  }
}

record.write();
