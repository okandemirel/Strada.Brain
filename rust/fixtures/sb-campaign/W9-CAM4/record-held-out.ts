// The checker's cases of CampaignManager's third part, over inputs the first recording does not
// reach. Every one keeps what is logged and what git is asked (harness.ts).
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import { createHash } from "node:crypto";
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import { T0, type Setup, record, scenario } from "./harness.js";

const held = (name: string, setup: Setup, steps: unknown[][]) => scenario(name, { logs: true, fakeGit: "", ...setup }, steps);
const next = random(20_271);
const pick = <T>(all: readonly T[]): T => all[Math.floor(next() * all.length)]!;
const maybe = (chance: number): boolean => next() < chance;
const face = "\u{1F3EE}";

// ---- the fingerprint, its memory and what it reads ----
const YEAR = 365 * 24 * 3_600_000;
await held("fingerprint: a fresh file read, settled, remembered, then rewritten", { files: [["Assets/a.cs", "a"], ["Assets/old.cs", "o"], ["UserSettings/x", "no"], ["obj/x", "no"], ["Assets/obj/kept", "k"], ["Library.txt", "kept"]] }, [
  ["clock", YEAR], ["stamp", "Assets/a.cs", -4750], ["stamp", "Assets/old.cs", -5000], ["fingerprint"],
  ["clock", YEAR + 250], ["fingerprint"], ["clock", YEAR + 60_000], ["fingerprint"],
  ["link", "Assets/dead", "nowhere"], ["fingerprint"], ["remove", "Assets/dead"], ["fingerprint"],
  ["stamp", "Assets/a.cs", 0], ["fingerprint"], ["stamp", "Assets/a.cs", 90_000], ["fingerprint"],
]);
await held("fingerprint: links to files, a link to itself, odd names", { files: [["Assets/b.txt", "b"], [`Assets/${face}.txt`, "f"], ["Assets/\uE000.txt", "p"], ["Assets/a:b.txt", "c"], ["Assets/ spaced .txt", "s"], ["A/.git/x", "no"], ["Assets/Temp/x", "yes"]] }, [
  ["link", "Assets/0link", "b.txt"], ["link", "node_modules", "Assets"], ["link", "Zed", "Assets/Temp"], ["fingerprint"], ["link", "self", "self"], ["fingerprint"],
]);

// ---- the run spec over documents put together at random ----
const levels = ["", "The game has 13 levels.", "It ships 3 levels.", "There are 517 levels.", "One level only.", "12 levels of play.", "Levels\n8 levels"];
const lengths = ["", "Each round lasts 90 seconds.", "A round lasts 1.5 minutes.", "Each round must last at least 7 minutes.", "Each session lasts 25 minutes.", "A round lasts 60-90 seconds.", "Session length\n4 minutes", "Every match takes 33.3 seconds.", "Each round lasts 3 hours."];
const boots = ["", "It must boot in under 40 seconds.", "It loads in under 4 seconds.", "It boots within 12.4 seconds.", "It must start in less than 200 seconds."];
const actions = ["", "Up to 40 taps per session.", "Each level allows 200 moves per level.", "Each level allows 41 moves.", "At most 61 actions per session."];
const endings = ["", "The player wins by clearing the board.", `${face} Game over when the lamp dies.`, "An endless sandbox; there is no way to lose.", "You lose when time runs out."];
for (let i = 0; i < 60; i++) {
  const gdd = `# ${face}\n${[levels, lengths, boots, actions, endings].map((all) => pick(all)).filter(Boolean).join("\n\n")}\n`;
  const count = pick([undefined, 0, 1, 3, 12, 13, 517, 2.5, -1, 1e300]);
  await held(`spec ${i}`, {
    gdd, files: [["Builds/a.app", "artifact A"]],
    ladder: [
      { id: "m1", title: "a", prompt: "p", status: "running", attempts: 1, ...(count === undefined ? {} : { playerPlaythrough: { found: maybe(0.8), sessionCount: count } }), playthroughVerdict: { found: true, sessionCount: 9 } },
      { id: "m2", title: "b", prompt: "p", status: "pending", attempts: 0, ...(maybe(0.3) ? { playthroughVerdict: { found: true } } : {}) },
    ],
    ...(maybe(0.5) ? { campaign: { verifiedSessions: {
      artifact: pick(["<digest of Builds/a.app>", "other"]), indices: pick([[], [1], [1, 2, 3], [2, 5, 13]]),
      ...(maybe(0.5) ? { byArtifact: { [pick(["<digest of Builds/a.app>", "other"])]: [1, 2] } } : {}),
      ...(maybe(0.5) ? { catalogueByArtifact: { [pick(["<digest of Builds/a.app>", "other"])]: pick([1, 3, 13, 40]) } } : {}),
    } } } : {}),
  }, [["spec"], ["spec", "Builds/a.app"], ["spec", "Builds/gone.app"], ["oneRun"]]);
}
await held("spec: no document, and one of blanks", { campaign: {} }, [["spec"], ["oneRun"], ["sql", "UPDATE campaigns SET gdd_text = '  \n\u00a0'"], ["spec"]]);
await held("spec: the artifact of the last build, coverage by digest", {
  gdd: "The game has 13 levels.", files: [["Builds/a.app", "artifact A"]],
  ladder: [{ id: "m1", title: "a", prompt: "p", status: "running", attempts: 1, buildVerdict: { ran: true, ok: true, artifactPath: "/nowhere/b.app" } }, { id: "m2", title: "b", prompt: "p", status: "pending", attempts: 0, buildVerdict: { ran: false } }],
  campaign: { verifiedSessions: { artifact: "<digest of Builds/a.app>", indices: [1], catalogueByArtifact: { "<digest of Builds/a.app>": 13 } } },
}, [["spec"], ["spec", "Builds/a.app"]]);

// ---- builds ----
const wants = ["A puzzle.", "Release on Windows and Linux.", "A Windows game.", "Ships on Android and on iOS.", "Ships on Windows, on macOS, and on the web.", "A game for phones and tablets.", ""];
const targets = ["StandaloneWindows64", "StandaloneLinux64", "StandaloneOSX", "Android", "iOS", "WebGL", "", "Quest\u{1F97D}"];
const paths = ["/out/g.exe", "/out/g.x86_64", "/out/g.app", "/out/g.apk", "/out/g", "C:\\out\\g.exe", ""];
const answer = (): object => pick<() => object>([
  () => ({ ran: true, ok: true, target: pick(targets), artifactPath: pick(paths), ...(maybe(0.3) ? { iosSdk: pick(["", "simulator", "device"]) } : {}) }),
  () => ({ ran: true, ok: true, target: pick(targets), artifactPath: pick(paths), sizeBytes: 1.5e21, durationMs: 0.1 }),
  () => ({ ran: true, ok: true, artifactPath: pick(paths) }),
  () => ({ ran: true, ok: true, target: pick(targets) }),
  () => ({ ran: true, ok: true, reasons: ["kept"] }),
  () => ({ ran: true, ok: false, reasons: ["CS0103", face], target: pick(targets), artifactPath: pick(paths), builderExitCode: 23 }),
  () => ({ ran: true }),
  () => ({ ran: false, detail: "no module" }),
  () => ({ throws: `editor ${face} crashed` }),
])();
for (let i = 0; i < 60; i++) {
  await held(`build ${i}`, { gdd: pick(wants), builder: !maybe(0.1), receipts: maybe(0.5), installer: maybe(0.4) }, [
    ["script", {
      builds: Object.fromEntries(["any", "windows", "linux", "android", "ios", "macos", "webgl"].map((t) => [t, answer()])),
      ...(maybe(0.4) ? { decisions: Array.from({ length: 3 }, () => ({ refusal: pick(["EVIDENCE_MISSING", "KIND_MISMATCH"]), detail: `why ${face}` })) } : {}),
    }],
    ["build"], ["build"],
  ]);
}

await held("build: the project's target is kept once a build names it", { gdd: "A game for phones and tablets.", builder: true, installer: true }, [
  ["script", { builds: { any: { ran: false, detail: "no module" } } }], ["build"],
  ["script", { builds: { any: { ran: true, ok: true, target: "StandaloneLinux64", artifactPath: "/out/g.x86_64" }, android: { ran: true, ok: true, target: "Android", artifactPath: "/out/g.apk" } } }], ["build"],
]);

// ---- player runs ----
const session = (index: number, over: object = {}) => ({ index, requestedIndex: index, identityVerified: !maybe(0.05), identitySource: "start-acceptance", outcome: pick(["Won", "Lost", "Playing"]), reachedOutcome: !maybe(0.1), actions: 12, seconds: 9.5, ...over });
const perf = (): object | undefined => pick<() => object | undefined>([
  () => undefined,
  () => ({ medium: "player", bootSeconds: pick([1.1, 0, 30.25]), playSeconds: 10, playFrames: 600, avgFps: pick([60, 10.5, 59.94]), worstFrameMs: pick([40, 200, 16.6667]) }),
  () => ({ medium: "player", avgFps: 30 }),
  () => ({ medium: "editor", playSeconds: 10, playFrames: 1, worstFrameMs: 1e21 }),
])();
const played = (catalogue: number, from: number): object => {
  const measured = perf();
  return {
    ok: !maybe(0.15), reasons: maybe(0.2) ? [`slow ${face}`.repeat(30)] : [], measuredAt: new Date(T0).toISOString(),
    record: { medium: "player", scene: "Entry", session: from, autoStarted: false, actions: 12, outcome: "Won", reachedOutcome: true, ...(maybe(0.9) ? { sessionCount: catalogue } : {}), sessions: Array.from({ length: Math.min(4, Math.max(1, catalogue - from + 1)) }, (_u, i) => session(from + i)) },
    frames: { count: 5, flat: 0, maxMotionShare: 0.3 }, ...(measured === undefined ? {} : { perf: measured }),
  };
};
const failures = ["adapter timeout", `exec format error ${face}`.padEnd(260, face), "Game.apk is not a player this machine can run — nothing was played", "requires an emulator", `${"x".repeat(119)}${face} not supported on this platform`, `${"y".repeat(199)}${face}`, "Unsupported host", ""];
const games = ["# GDD\n\nThe game ships 13 levels. You win a level by clearing it.", "# GDD\n\nThe game ships 4 levels. Each round lasts 260 seconds.", "# GDD", "An endless sandbox of 5 levels.", "There are 30 levels. Each round lasts 25 minutes. The player wins or loses."];
const builds = [["StandaloneLinux64", "Builds/a.x86_64"], ["Android", "Builds/a.apk"], ["StandaloneWindows64", "Builds/a.exe"], ["StandaloneOSX", "Builds/a.app"], [undefined, "Builds/plain"], ["linux", "Builds/gone.x86_64"]] as const;
for (let i = 0; i < 90; i++) {
  const catalogue = pick([1, 4, 6, 13, 0, 2.5]);
  const runs = Array.from({ length: 12 }, (_u, at) => ({
    ...(maybe(0.9) ? { verdict: maybe(0.05) ? pick(["not json", "{}", "[]", "{\"ok\":true}"]) : played(catalogue, 1 + at * 4) } : {}),
    ...(maybe(0.12) ? { throws: pick(failures) } : {}),
  }));
  const [target, artifactPath] = pick(builds);
  const others = maybe(0.5) ? builds.filter(() => maybe(0.5)).map(([t, p]) => ({ ...(t === undefined ? {} : { target: t }), artifactPath: p })) : undefined;
  const build = { ran: true, ok: true, ...(target === undefined ? {} : { target }), ...(maybe(0.3) ? { requestedTarget: "windows" } : {}), artifactPath, ...(others === undefined ? {} : { artifacts: others }) };
  await held(`play ${i}`, {
    gdd: pick(games), player: true, receipts: maybe(0.2),
    files: builds.filter(([, p]) => p !== "Builds/gone.x86_64").map(([, p]) => [p, `bytes of ${p}`]),
    milestone: maybe(0.5) ? { playerRunsByTarget: [{ target: "stale", ok: false, detail: "stale" }] } : {},
  }, [
    ["script", { runs, ...(maybe(0.15) ? { decisions: [{ refusal: "KIND_MISMATCH", detail: `no ${face}` }] } : {}) }],
    ["playerRun", build], ["playerRun", { ...build, artifacts: undefined }], ["spec", artifactPath], ["oneRun"],
  ]);
}
const verdictAt = "Recordings/player-playthrough/playthrough-verdict.json";
for (const [name, steps] of [
  ["its folder is a file", [["file", "Recordings/player-playthrough", "x"]]],
  ["it is a link to a folder", [["file", "elsewhere/x", "x"], ["link", verdictAt, "../../elsewhere"]]],
  ["it is a dead link", [["link", verdictAt, "nowhere"]]],
  ["its folder is a link to itself", [["link", "Recordings/player-playthrough", "player-playthrough"]]],
] as [string, unknown[][]][]) {
  await held(`clear: ${name}`, { gdd: "# GDD", player: true, files: [["Builds/a.app", "A"], ["Builds/b.app", "B"]] }, [...steps, ["playerRun", { ran: true, ok: true, artifactPath: "Builds/a.app", artifacts: [{ artifactPath: "Builds/b.app" }] }]]);
}
const digest = createHash("sha256").update("{\"ok\":true}").digest("hex");
const receipt = (payload: object) => ({ receipt: JSON.stringify({ schemaVersion: 1, runId: "run-1", kind: "playthrough", medium: "player", revision: "rev1", execution: { completed: true, exitCode: 0, timedOut: false }, payload }) });
for (const [name, payload] of [
  ["a Windows spelling", { verdictPath: `.\\${verdictAt.replaceAll("/", "\\")}`, verdictSha256: digest }],
  ["a trailing slash", { verdictPath: `${verdictAt}//`, verdictSha256: digest }],
  ["another letter case", { verdictPath: verdictAt.toUpperCase(), verdictSha256: digest }],
  ["a digest cut through a character", { verdictPath: verdictAt, verdictSha256: `${"a".repeat(11)}${face}` }],
  ["a digest that is a number", { verdictPath: verdictAt, verdictSha256: 5 }],
  ["empty names", { verdictPath: "", verdictSha256: "" }],
] as [string, object][]) {
  await held(`receipt: ${name}`, { gdd: "# GDD", player: true, receipts: true, files: [["Builds/a.app", "A"], ["Builds/b.app", "B"]] }, [
    ["script", { runs: [{ verdict: "{\"ok\":true}" }, { verdict: "{\"ok\":true}", throws: "late" }], decisions: [receipt({ verdictPath: verdictAt, verdictSha256: digest }), receipt(payload)] }],
    ["playerRun", { ran: true, ok: true, artifactPath: "Builds/a.app", artifacts: [{ artifactPath: "Builds/b.app" }] }],
    ["script", { runs: [{ verdict: "{\"ok\":true}" }], decisions: [receipt(payload)] }],
    ["playerRun", { ran: true, ok: true, artifactPath: "Builds/a.app" }],
  ]);
}

// ---- the frame sent with a report ----
const frames: [string, string][] = [["Recordings/run/frame_1.PNG", "png"], ["Recordings/run/note.txt", "no"], ["Recordings/device-install/home.png", "home"]];
await held("attach: the newest frame of the sprint", { attach: "ok", files: frames }, [
  ["attach"], ["file", `Recordings/${face} b.jpeg`, "jpeg!"], ["stamp", `Recordings/${face} b.jpeg`, 1000], ["attach"],
  ["stamp", "Recordings/run/frame_1.PNG", -7 * 3_600_000], ["remove", `Recordings/${face} b.jpeg`], ["attach"], ["remove", "Recordings"], ["attach"],
]);
await held("attach: the channel refuses", { attach: `too large ${face}`, files: frames }, [["attach"]]);
await held("attach: no channel", { files: frames }, [["attach"]]);

// ---- git: the milestone commit ----
const repository: Setup = { git: true, files: [["Assets/a.cs", "a"], ["b.cs", "b"]] };
const many = Array.from({ length: 14 }, (_u, i) => ["file", `Assets/n${i}.cs`, `n${i}`]);
await held("git: more files than are named", repository, [...many, ["commit"], ["commit"]]);
await held("git: thirteen changed files", { ...repository, files: many.slice(0, 13).map(([, p]) => [p, "x"]) as [string, string][] }, [...many.slice(0, 13).map(([op, p]) => [op, p, "yy"]), ["commit"]]);
await held("git: names git quotes, renames and removals", { ...repository, files: [["Assets/a.cs", "a long enough text to follow"], ["Assets/gone.cs", "g"], [`${face}.txt`, "x"]] }, [
  ["file", "Assets/caf\u00e9 \"q\".cs", "x"], ["file", "Recordings/\u00e9.png", "x"], ["file", "Recordings2/x", "x"], ["file", ".strada-more/x", "x"], ["remove", "Assets/gone.cs"], ["file", `${face}.txt`, "y"],
  ["git", "mv", "Assets/a.cs", "Assets/moved.cs"], ["commit"],
  ["git", "config", "core.quotepath", "false"], ["file", `${face}.txt`, "z"], ["file", `caf\u00e9.txt`, "z"], ["commit"],
]);
for (const [name, status] of [
  ["a first name cut through a character", ` M ${face}lamp.cs\n?? b.cs\n`],
  ["only the system's own paths, quoted and in Windows spelling", "?? \"Recordings/a b.png\"\n M .strada\n?? .strada\\ledger\n D Recordings\n"],
  ["paths that only begin like the system's", "?? Recordings.txt\n?? .stradax/a\n?? \"\"Recordings/x\"\n"],
  ["lines too short to name a file", " M\n??\n?? \nA\n"],
  ["blank lines and other spaces", "\n\u00a0\n\t M a.cs\u2028\n"],
] as [string, string][]) {
  await held(`git: status, ${name}`, { ...repository, fakeGit: status }, [["file", "b.cs", "changed"], ["commit"]]);
}
await held("git: a hook refuses the commit", repository, [["hook", ".git/hooks/pre-commit", `#!/bin/sh\necho "no ${face} today" >&2\nexit 3\n`], ["file", "b.cs", "changed"], ["commit"], ["remove", ".git/hooks/pre-commit"], ["commit"]]);
await held("git: the index is locked", repository, [["file", "b.cs", "changed"], ["file", ".git/index.lock", ""], ["commit"]]);
await held("git: an unborn repository takes its first commit", { files: [["a.txt", "a"]], milestone: { title: `Night "${face}"\nsecond line`, taskId: "t1", commits: ["0".repeat(40)] } }, [
  ["git", "init", "-q", "-b", "main"], ["git", "config", "user.name", "Recorder"], ["git", "config", "user.email", "recorder@example.invalid"],
  ["script", { tasks: { t1: { id: "t1", createdAt: 5 } } }], ["repoChanged"], ["commit"], ["repoChanged"], ["file", "a.txt", "b"], ["commit"], ["probes"],
]);
await held("git: the project below the repository's top", { files: [["Assets/a.cs", "a"]] }, [
  ["file", "../.gitignore", "fake/\n*.db*\n"], ["probes"], ["gitAt", "..", "init", "-q", "-b", "main"], ["probes"], ["gitAt", "..", "config", "user.name", "Recorder"], ["gitAt", "..", "config", "user.email", "recorder@example.invalid"],
  ["gitAt", "..", "add", "project"], ["gitAt", "..", "commit", "-q", "-m", "first"], ["probes"],
  ["file", "Recordings/f.png", "f"], ["file", ".strada/x", "x"], ["probes"], ["commit"], ["file", "Assets/a.cs", "b"], ["probes"], ["commit"],
]);
await held("git: the lineage's start", { ...repository, milestone: { taskId: "t1", startedAtMs: 7 } }, [
  ["repoChanged"], ["script", { tasks: { t1: { id: "t1", createdAt: 0 } } }], ["repoChanged"], ["sprintStart"],
  ["script", { tasks: { t1: { id: "t1", createdAt: 4.5 } } }], ["sprintStart"], ["edit", "milestones_json", 0, { attemptStartedAtMs: 0 }], ["sprintStart"], ["edit", "milestones_json", 0, { attemptStartedAtMs: 9.25 }], ["sprintStart"],
]);

// ---- past the acceptance folder's own commits ----
const commitAll = (message: string) => [["git", "add", "-A"], ["git", "commit", "-q", "-m", message]];
await held("git: past, what the commits since touched", repository, [
  ["past", ""], ["past", "HEAD"],
  ["file", "Assets/StradaAcceptance/A.cs", "1"], ["file", "Assets/StradaAcceptance.meta", "1"], ...commitAll("checks"), ["past", "HEAD~1"],
  ["file", "assets/stradaacceptance/b.cs", "1"], ...commitAll("another case"), ["past", "HEAD~2"],
  ["git", "commit", "-q", "--allow-empty", "-m", "nothing"], ["past", "HEAD~1"], ["past", "HEAD~3"],
  ["file", "Assets/StradaAcceptance.meta.txt", "1"], ...commitAll("beside it"), ["past", "HEAD~1"], ["past", "HEAD~4"],
  ["git", "checkout", "-q", "-b", "side", "HEAD~2"], ["past", "main"],
]);
await held("git: past, the project below the top", { files: [["Assets/a.cs", "a"]] }, [
  ["gitAt", "..", "init", "-q", "-b", "main"], ["git", "config", "user.name", "Recorder"], ["git", "config", "user.email", "recorder@example.invalid"], ["gitAt", "..", "add", "project"], ["git", "commit", "-q", "-m", "first"],
  ["file", "Assets/StradaAcceptance/A.cs", "1"], ["git", "add", "."], ["git", "commit", "-q", "-m", "checks"], ["past", "HEAD~1"],
  ["file", "../Assets/StradaAcceptance/A.cs", "1"], ["gitAt", "..", "add", "Assets"], ["git", "commit", "-q", "-m", "outside"], ["past", "HEAD~1"],
]);

// ---- the scope gate ----
const bullets = [
  "G-01: The keeper must light the lamp within 10 seconds of nightfall.",
  "G-02: The lamp must burn for exactly 90 seconds per flask.",
  "G-03: Three wrecks must end the run.",
];
const document = (rows: readonly string[]) => `# Lighthouse\n\n## 3. Loop\n\n${rows.map((r) => `- ${r}`).join("\n")}\n\n## 4. Night\n\n- N-01: Fog must roll in every third night.\n- N-02: The horn must sound 2 to 4 times a night.\n`;
const files: [string, string][] = [["Assets/Game/Game.cs", `namespace Game { public class Lamp { public int Burn(int s) { return s; } } }`], ["Packages/manifest.json", "{\"dependencies\":{\"com.strada.core\":\"1.0.0\"}}"], ["Assets/Game/Game.asmdef", "{\"name\":\"Game\",\"references\":[\"Strada.Core\"]}"]];
const m1 = { id: "m1", title: `Sprint 1 ${face}`, prompt: "Build the loop.", status: "running", attempts: 1, coveredSections: ["3. Loop"], taskId: "t1", taskIds: ["t0", "t1", "t1"], attemptStartedAtMs: T0 };
const m2 = { id: "m2", title: "Sprint 2", prompt: "Night.", status: "pending", attempts: 0, coveredSections: ["4. Night"] };
const last = { id: "m3", title: "Sprint 3", prompt: "Polish.", status: "pending", attempts: 0 };
const gated: Setup = { gdd: document(bullets), git: true, ledger: true, runner: true, author: true, files, ladder: [m1, m2, last] };
const passed = { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" };
const ran = { ran: true, ok: true };
const scope = (output = "done", id?: string, compile: object = ran, gates: object = passed) => ["scope", compile, gates, output, ...(id === undefined ? [] : [id])];
const script = (what: object) => ["script", what];
const failing = (...rows: string[]) => script({ suite: { outcomes: Object.fromEntries(rows.map((r) => [r, "fail"])) } });

const writers: [string, object][] = [
  ["throws a long message", { throws: `${"w".repeat(199)}${face} and more` }],
  ["faults a row for each cause", { faulted: { "G-01": ["lint", ["p1", "p2", "p3", "p4"]], "G-02": ["call-failed", []], "G-03": ["budget", [`${"z".repeat(360)}${face}`.padEnd(420, face)]] } }],
  ["faults rows for the other causes", { faulted: { "G-01": ["no-writer", ["none"]], "G-02": ["unparseable", ["a"]], "G-03": ["missing", []] } }],
  ["finds a row unobservable", { unbound: { "G-02": `nothing shows ${face}` }, faulted: { "G-01": ["no-row", ["gone"]] } }],
  ["leaves a row unanswered", { dropped: { "G-03": 1 }, disclosure: `no independent ${face} writer` }],
  ["names no model", { nobody: true }],
  ["gives bodies that cannot be rendered", { check: { observe: " ", body: "\n" } }],
  ["fills every part of a check", { check: { setup: "var a = 1; // one", act: `  Press("${face}");\r\nWait();`, observe: "Probe.Value(\"x\") // trailing" } }],
  ["discloses nothing", { disclosure: "" }],
];
for (const [name, plan] of writers) {
  await held(`write: a writer that ${name}`, gated, [script({ author: [plan] }), ["ensureAcceptance"], ["written"], ["ensureAcceptance"]]);
  await held(`scope: a writer that ${name}, twice`, gated, [script({ author: [plan, plan, plan] }), scope(), scope(), scope()]);
}
await held("write: shadow mode commits nothing until it decides", { ...gated, gate: "shadow" }, [["ensureAcceptance"], ["written"]]);
await held("write: no repository", { ...gated, git: false }, [["ensureAcceptance"], ["ensureAcceptance"]]);
await held("write: the folder's place is taken by a file", { ...gated, files: [...files, ["Assets/StradaAcceptance", "x"]] }, [["ensureAcceptance"]]);
await held("write: a hook refuses the checks' commit", gated, [["hook", ".git/hooks/pre-commit", "#!/bin/sh\necho 'not now' >&2\nexit 1\n"], ["ensureAcceptance"]]);
await held("write: the store takes no check", gated, [["sql", `CREATE TRIGGER t BEFORE INSERT ON campaign_acceptance BEGIN SELECT RAISE(ABORT, '${"f".repeat(199)}${face} full'); END`], ["ensureAcceptance"], scope()]);
await held("write: the store takes no verdict", gated, [["sql", "CREATE TRIGGER t BEFORE INSERT ON campaign_judgements BEGIN SELECT RAISE(ABORT, 'log full'); END"], scope()]);
await held("write: the stored checks cannot be read", gated, [["ensureAcceptance"], ["sql", "UPDATE campaign_acceptance SET meta_json = '{'"], ["ensureAcceptance"], scope(), scope("done", "m2")]);
await held("write: the stored checks do not match their digest", gated, [["ensureAcceptance"], ["sql", "UPDATE campaign_acceptance SET source = 'changed'"], scope()]);
await held("write: weak checks are replaced, told why", gated, [
  ["ensureAcceptance"], ["edit", "requirements_json", 1, { weak: `asserts nothing ${face}` }], ["edit", "requirements_json", 2, { weak: "" }], script({ author: [{ model: "writer-2" }, { throws: "busy" }] }), ["ensureAcceptance"], ["ensureAcceptance"], ["written"], scope(),
]);
await held("write: the workers' models and the prompted rows", { ...gated, ladder: [{ ...m1, promptedRequirementIds: [] }, m2, last] }, [
  ["ensureAcceptance"], scope(), ["edit", "milestones_json", 0, { promptedRequirementIds: null }],
  script({ tasks: { t0: { id: "t0", status: "completed", result: "r", verification: { runIntegrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: ["b", " ", "a"] } } }, t1: { id: "t1", status: "completed", result: "r", verification: { runIntegrity: { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: ["a", "c"] } } } } }),
  ["machinery", "done"], ["ensureAcceptance"],
]);

await held("scope: a later sprint keeps what passed before", gated, [
  scope(), ["edit", "milestones_json", 1, { status: "running", attempts: 1 }], failing("R001"), scope("done", "m2"), failing(), scope("done", "m2"), failing("R005"), scope("done", "m2"), scope("done", "m1"),
]);
await held("scope: a sprint proven green guards a row that faulted", gated, [
  scope(), ["edit", "requirements_json", 0, { status: "check-fault" }], ["edit", "requirements_json", 1, { status: "unmeasured" }], scope("done", "m2"), ["proofs"],
  ["edit", "milestones_json", 0, { status: "failed" }], ["edit", "requirements_json", 0, { status: "check-fault" }], scope("done", "m2"),
]);
await held("scope: a coverage sprint and what it carries", { ...gated, ladder: [{ ...m1, id: "mcov1", coveredSections: undefined, requirementIds: undefined }, m2, last] }, [["ensureAcceptance"], scope("done", "mcov1")]);
const disputes = "ACCEPTANCE DISPUTE G-01: first\r\n> acceptance dispute G-02: wrong case\n* ACCEPTANCE  DISPUTE `G-02`: second " + face.repeat(320) + "\nACCEPTANCE DISPUTE G-09: nobody\nACCEPTANCE DISPUTE G-03: third\nACCEPTANCE DISPUTE G-03: third again";
await held("scope: disputes in one report, then past their budget", gated, [failing("R001", "R002", "R003"), scope(disputes), scope(disputes)]);
await held("scope: a dispute over a row that passes", gated, [failing("R001"), scope("ACCEPTANCE DISPUTE G-02: why")]);
await held("scope: long and odd failure messages", gated, [script({ suite: { outcomes: { R001: "fail", R002: "fail" }, messages: { R001: `${face.repeat(400)}\n    second`, R002: "" } } }), scope(), scope()]);
await held("scope: mixed outcomes, the run answers with a detail only", gated, [script({ suite: { outcomes: { R001: "fail", R002: "skip" }, detail: `why ${face}` } }), scope(), scope(), scope()]);
for (const [name, compile] of [
  ["refused with no words", { ran: true, ok: true, refused: "" }], ["refused, and a detail beside", { ran: true, ok: true, refused: "", detail: "d" }],
  ["not ran, though ok", { ran: false, ok: true }], ["an empty detail", { ran: true, ok: false, detail: "" }], ["long words", { ran: true, ok: false, detail: `${face}`.repeat(500) }],
] as [string, object][]) {
  await held(`scope: a compile ${name}`, gated, [scope("done", undefined, compile)]);
}
for (const [name, gates] of [["nothing recorded", {}], ["only the art failed", { ...passed, art: "fail" }], ["no work and prose", { ...passed, noWork: "fail", prosOnly: "fail" }]] as [string, object][]) {
  await held(`scope: gates, ${name}`, gated, [scope("done", undefined, ran, gates)]);
}
await held("scope: tampered checks", gated, [script({ tamper: ["Assets/StradaAcceptance/A.cs", `x ${face}`] }), scope()]);
await held("scope: a report that reads as a failure", gated, [scope("I could not complete the task: the build is broken."), scope("[SYSTEM] stopped")]);
const many35 = Array.from({ length: 35 }, (_u, i) => `G-${String(i + 1).padStart(2, "0")}: The lamp ${face} number ${i + 1} must burn for ${i + 3} seconds.`);
const all35 = Array.from({ length: 35 }, (_u, i) => `R${String(i + 1).padStart(3, "0")}`);
await held("scope: thirty-five red rows until the sprint parks", { ...gated, gdd: document(many35) }, [["edit", "milestones_json", 0, { scopeBounces: 1 }], failing(...all35), scope(), scope(), ["proofs"]]);
await held("scope: checks at fault beside red rows, parked at the last sprint", { ...gated, ladder: [{ ...m1, scopeBounces: 7, writerRepairs: { compile: 1, rebinds: 1, disputes: 3 } }], gdd: document(many35.slice(0, 6)) }, [
  script({ suite: { outcomes: { R001: "fail", R002: "fail" }, messages: { R001: "[strada-acceptance:no-service] none" } } }), scope(disputes), ["proofs"],
]);
await held("scope: a queue that already holds some of the parked rows", { ...gated, ladder: [{ ...m1, scopeBounces: 7 }, m2, { ...last, id: "mcov9", coverageGap: "G-02: The lamp must burn for exactly 90 seconds per flask." }], campaign: { pendingCoverageGaps: ["G-01: The keeper must light the lamp within 10 seconds of nightfall.", "something else"] } }, [failing("R001", "R002", "R003"), scope()]);

// ---- the system's checks repaired ----
const noService = { outcomes: { R001: "fail", R002: "flaky" }, messages: { R001: "[strada-acceptance:no-service] none" } };
const uncompiled = { content: "Assets\\StradaAcceptance\\Acceptance_M1.cs(3,4): error CS0103: The name 'Lamp' does not exist\r\nAssets/Game/Game.cs(1,1): error CS1002: ; expected" };
for (const [name, suite, plans] of [
  ["a check at fault, the writer throws, then answers for another model", noService, [{}, { throws: `busy ${face}` }, { model: "writer-2" }]],
  ["a check at fault, no part can be rendered", noService, [{}, { check: { observe: "", body: "" } }, { dropped: { "G-02": 1 } }]],
  ["a file that does not compile, the writer throws", uncompiled, [{}, { throws: "busy" }, {}]],
  ["a file that does not compile, one row unanswered", uncompiled, [{}, { dropped: { "G-02": 1 }, check: { setup: "int a;", act: " ", observe: "Probe.Value(\"y\")" } }, {}]],
] as [string, object, object[]][]) {
  await held(`repair: ${name}`, gated, [script({ suite, author: plans }), scope(), scope(), ["written"]]);
}
await held("repair: a check that compiled before, rebound to every part of its body", gated, [
  script({ author: [{ check: { setup: "int a = 1;", act: "Wait();", observe: "Probe.Value(\"x\")" } }] }), scope(), script({ suite: uncompiled }), scope(), scope(), scope(),
]);
await held("repair: a dispute named by test and by id, in shadow mode", { ...gated, gate: "shadow" }, [["ensureAcceptance"], failing("R002", "R003"), scope("ACCEPTANCE DISPUTE <rid 1>: by id\nACCEPTANCE DISPUTE <test 2>: by test")]);
await held("repair: a ledger a repair cannot read", gated, [failing("R001"), ["ensureAcceptance"], ["sql", "CREATE TRIGGER t BEFORE UPDATE ON campaign_acceptance BEGIN SELECT RAISE(ABORT, 'no'); END"], scope("ACCEPTANCE DISPUTE G-01: why")]);

// ---- how a run ended ----
for (const [name, task] of [
  ["nothing recorded", {}], ["an empty result", { result: "" }], ["a stamp in the result", { result: "work\n[stop_reason: provider_quota]" }],
  ["an outage the machinery's throws hide", { result: "x", error: "fetch failed", verification: { runIntegrity: { terminalKeys: ["error", "provider_abort"], worst: "error", source: "spine", workerModels: [], infrastructureErrors: 1 } } }],
  ["only throws", { error: "Error: the runtime threw", verification: { runIntegrity: { terminalKeys: ["error"], worst: "error", source: "spine", workerModels: ["w"], infrastructureErrors: 2 } } }],
  ["nodes", { result: "done", verification: { runIntegrity: { terminalKeys: ["done", "task_stuck"], worst: "task_stuck", source: "spine", workerModels: ["w", "w"], nodes: 4, unverifiedNodes: 1 } } }],
] as [string, object][]) {
  await held(`run: ${name}`, { milestone: { taskId: "t1", taskIds: [""] } }, [["machinery", "done"], script({ tasks: { t1: { id: "t1", status: "completed", ...task } } }), ["machinery", "done"], ["machinery", ""], ["machinery", "the sandbox could not start"]]);
}
for (const evidence of [undefined, "observed", "none-gate-not-demanded", "none-gate-spent"]) {
  await held(`gates: ${evidence ?? "no capture scan"}`, { ...repository, milestone: { taskId: "t1", ...(evidence === undefined ? {} : { visualEvidence: evidence }) } }, [
    ["gates", ""], script({ tasks: { t1: { id: "t1", createdAt: 9e15 } }, prose: true }), ["gates", ""], ["gates", " Committed", "the art gate"], ["gates", "", ""],
  ]);
}

// ---- time boxes and reviews ----
const half = "\ud83c";
await held("split: rows with odd words, labels and results", { ...gated, gdd: document(many35.slice(0, 7)) }, [
  ["edit", "requirements_json", 5, { text: `  a \u00a0 b\n${"k".repeat(295)}${face}${face}`, label: null }], ["edit", "requirements_json", 6, { text: `cut ${half}`, label: `L${half}` }],
  ["edit", "requirements_json", 0, { last: { revision: "r", atMs: 1, outcome: "pass", detail: "" }, status: "passing" }], ["edit", "milestones_json", 0, { visualGateArmed: false }],
  ["split", 1], ["split", 1], ["split", 1], ["split", 2.5], ["split", 3],
]);
await held("split: ids already taken", { ...gated, ladder: [m1, { ...m2, id: "m1-tb1" }, { ...last, id: "m1-tb1-2" }, last] }, [["split", 1]]);
await held("split: one open row, or none", { ...gated, gdd: document(bullets.slice(0, 1)) }, [["split", 1], ["edit", "requirements_json", 0, { last: { revision: "r", atMs: 1, outcome: "pass", detail: "" } }], ["split", 2]]);
await held("split: gate off, and a ledger nobody can read", { ...gated, gate: "off" }, [["split", 1], ["ensureAcceptance"], ["proofs"]]);
const rid = (n: number) => `<rid ${n}>`;
await held("review: more rows than are named", { ...gated, gdd: document(many35) }, [
  script({ review: { reopened: Array.from({ length: 6 }, (_u, i) => rid(i)), added: [rid(35), rid(36), "req-x"], disclosed: [], changed: 9 } }), ["review"],
  script({ review: { reopened: [], added: [rid(35)], disclosed: [], changed: 1 } }), ["review"], script({ review: { reopened: [], added: [], disclosed: ["d"], changed: 1 } }), ["review"],
]);

// ---- the ledger ----
const bell = "The harbour bell rings twice whenever a ship comes close to the rocks.";
const ledgerGdd = `${document(bullets)}\n## 5. Harbour\n\n${bell}\n`;
const reading: Setup = { gdd: ledgerGdd, ladder: [{ id: "m0", title: "Sprint 0", prompt: "Set up. §3", status: "green", attempts: 1 }, { id: "m1", title: `Night ${face}`, prompt: "Build §4.", status: "running", attempts: 1, coveredSections: ["4. Night"] }], campaign: { currentMilestone: 1 } };
const quoted = JSON.stringify({ rows: [{ requirement: bell, quote: bell }] });
const ledger = (method: string) => ["ledger", method];
await held("ledger: adopted identities, repair sprints and excluded rows", { ...reading, ladder: [
  ...reading.ladder!, { id: "mcov1", title: "Close the gap", prompt: "Close it.", status: "green", attempts: 1, coverageGap: bullets[1] }, { id: "mcov2", title: "No gap", prompt: "x", status: "pending", attempts: 0 },
], campaign: { currentMilestone: 1, pendingCoverageGaps: [bullets[0], "unrelated"], planCoverage: { sections: [], excluded: [{ section: "5. Harbour", reason: "later" }] } } }, [ledger("ensureLedgerRead"), ledger("ensureLedger")]);
await held("ledger: more rows than the owner allows", { ...reading, maxRows: 2 }, [ledger("ensureLedger"), ledger("readLedger")]);
await held("ledger: the pass meets answers it cannot use", { ...reading, planner: "no json" }, [ledger("ensureLedger"), ledger("ensureLedger")]);
await held("ledger: some calls of the pass fail", { ...reading, gdd: ledgerGdd + Array.from({ length: 60 }, (_u, i) => `\n## ${i + 6}. Part ${i}\n\n${"The sea is calm and the light turns slowly. ".repeat(60)}\n`).join(""), planner: quoted }, [script({ completions: [quoted, "throw", "throw"] }), ledger("ensureLedger")]);
for (const [name, during] of [
  ["the stored ledger changed", "UPDATE campaigns SET requirements_json = json_set(requirements_json, '$.rows[0].status', 'passing')"],
  ["the campaign was removed", "DELETE FROM campaigns"],
  ["the campaign stopped", "UPDATE campaigns SET state = 'failed'"],
  ["the ledger went away", "UPDATE campaigns SET requirements_json = NULL"],
] as [string, string][]) {
  await held(`ledger: ${name} while the pass ran`, { ...reading, planner: quoted }, [ledger("ensureLedgerRead"), ["sql", "SELECT 1"], script({ during }), ledger("completeLedgerPassAfterSubmit")]);
}
await held("ledger: a pass for a sprint that is not running", { ...reading, planner: quoted }, [ledger("ensureLedgerRead"), ["sql", "UPDATE campaigns SET state = 'awaiting_approval'"], ledger("completeLedgerPassAfterSubmit")]);
await held("ledger: rows the running prompt did not list", { ...reading, planner: quoted, gdd: document(many35.slice(0, 8)), ladder: [{ ...m1, taskIds: undefined, promptedRequirementIds: [] }, last], campaign: {} }, [
  ledger("ensureLedgerRead"), ledger("awaitingPromptNote"), ledger("completeLedgerPassAfterSubmit"), ["edit", "milestones_json", 0, { status: "failed" }], ledger("awaitingPromptNote"),
]);
await held("ledger: keys a sprint gains after the ledger is built stand in the order they came", { ...gated, ledger: false, ladder: [{ ...m1, attempts: 0 }, { ...m2, status: "green" }, last] }, [ledger("ensureLedger"), scope(), scope("done", "m3")]);
await held("ledger: blank text, no milestones", { gdd: " \n\ufeff", ladder: [m1] }, [ledger("ensureLedger"), ["sql", "UPDATE campaigns SET gdd_text = 'G-01: x must y.', milestones_json = '[]'"], ledger("ensureLedger")]);
await held("ledger: a renamed row, a dropped one and its order", reading, [
  ledger("ensureLedger"), ["set", "campaign", { gddText: ledgerGdd.replace("G-02", "G-07").replace("- G-03: Three wrecks must end the run.\n", "").replace("within 10", "within  10"), gddSha256: "other", gddRevision: 7 }], ledger("ensureLedger"), ledger("ensureLedger"),
]);

record.write();
