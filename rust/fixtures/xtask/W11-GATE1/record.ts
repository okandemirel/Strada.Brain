// Records what the original gates say: the pure decisions, and each command over an invented
// repository with its verdict, output and exit code.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/xtask/W11-GATE1/record.ts \
//     rust/fixtures/xtask/W11-GATE1/cases.json
//
// Needs git 2.44 or newer (the printed rewrites of fix-guarded). SB_SEED draws other inputs.
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { runnable, windowsEnv, windowsGit, windowsStderr } from "../windows.ts";

const REPO = process.cwd();
const load = async (file: string): Promise<any> => import(pathToFileURL(join(REPO, file)).href);
const audit = await load("scripts/ci/audit-gate.mjs");
const lock = await load("scripts/ci/check-publish-lock.mjs");
const shrink = await load("scripts/release/verify-installed-shrinkwrap.mjs");
const policy = await load("scripts/vitest-batch-policy.mjs");
const integrity = await load("scripts/ci/check-test-integrity.mjs");
const fix = await load("scripts/ci/check-fix-guarded.mjs");
const dist = await load("scripts/ci/dist-build.mjs");

const record = recorder("xtask/W11-GATE1");
const rand = random(Number(process.env["SB_SEED"] ?? 20261230));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const chance = (p: number) => rand() < p;
const many = <T>(n: number, make: () => T): T[] => Array.from({ length: n }, make);
let count = 0;
const one = (op: string, input: unknown, call: () => unknown) => record.case(`${op}-${++count}`, op, input, call);

/* ---- audit --------------------------------------------------------------- */

const ID = "GHSA-aaaa-bbbb-cccc";
const SEVERITIES = ["info", "low", "moderate", "high", "critical", "toString", "constructor", "", "HIGH", 3];
const NODES = ["node_modules/p", "node_modules/sdk/node_modules/p", "node_modules/ü", "10", "2"];
const via = () =>
  chance(0.2)
    ? pick(["p", "sdk", "", 5, null])
    : {
        ...(chance(0.8) ? { url: pick([`https://github.com/advisories/${ID}`, `https://github.com/advisories/${ID}\n `, "https://x.invalid/a", "", null]) } : {}),
        ...(chance(0.5) ? { source: pick([1, 0, 1e21, "s", null]) } : {}),
        ...(chance(0.8) ? { title: pick(["parser can exhaust memory", "  spaced  ", "", "trailing\u00a0", null, 7]) } : {}),
        severity: pick(SEVERITIES),
      };
const exception = () => ({
  project: pick([".", ".", "web-portal"]),
  advisory: pick([ID, ID, "1", "unknown"]),
  nodes: many(1 + Math.floor(rand() * 2), () => pick(NODES)),
  reason: "r".repeat(pick([39, 40, 60])),
  expires: pick(["2026-11-03", "2026-11-04", "2026-12-04"]),
});
for (let i = 0; i < 40; i++) {
  const names = [...new Set(many(Math.floor(rand() * 4), () => pick(["p", "sdk", "10", "2", "z"])))];
  const report = chance(0.05)
    ? {}
    : { vulnerabilities: Object.fromEntries(names.map((n) => [n, { ...(chance(0.9) ? { nodes: many(Math.floor(rand() * 3), () => pick(NODES)) } : {}), ...(chance(0.9) ? { via: many(Math.floor(rand() * 3), via) } : {}) }])) };
  const input = { report, exceptions: many(Math.floor(rand() * 3), exception), project: ".", today: "2026-11-04" };
  one("judge_audit", input, () => audit.judgeAudit(input));
}
for (const bad of [null, {}, [], [null], [{}], ["x"], [{ project: "", advisory: "ghsa-x", nodes: [], reason: 41, expires: "2026-1-04" }]]) {
  one("validate_exceptions", bad, () => audit.validateExceptions(bad));
}
for (let i = 0; i < 10; i++) {
  const e = [{ ...exception(), ...(chance(0.5) ? { reason: "😀".repeat(pick([19, 20])) } : {}), ...(chance(0.5) ? { expires: "2026-11-04\n" } : {}) }];
  one("validate_exceptions", e, () => audit.validateExceptions(e));
}

/* ---- publish lock and shrinkwrap ----------------------------------------- */

const NAMES = [undefined, "strada-brain", "other", null, 1];
const VERSIONS = [undefined, "1.2.3", "1.2.2", null];
for (let i = 0; i < 30; i++) {
  const strip = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
  const input = {
    packageJson: strip({ name: pick(NAMES), version: pick(VERSIONS), overrides: pick([undefined, null, {}, { b: 1, "10": 2, "2": 3, a: 4 }, "ab", [], ["x"], 5]) }),
    shrinkwrap: chance(0.3) ? null : strip({ name: pick(NAMES), version: pick(VERSIONS) }),
  };
  one("publish_lock", input, () => lock.checkPublishLock(input));
}
for (let i = 0; i < 25; i++) {
  const locations = [...new Set(many(Math.floor(rand() * 5), () => pick(["", "node_modules/a", "node_modules/b", "10", "node_modules/ü", "2"])))];
  const packages = Object.fromEntries(
    locations.map((l) => [l, { ...(chance(0.9) ? { version: pick(["1.0.0", "2.0.0", "", 3]) } : {}), ...(chance(0.2) ? { dev: pick([true, false, 0, "y"]) } : {}), ...(chance(0.3) ? { optional: true } : {}), ...(chance(0.2) ? { devOptional: true } : {}), ...(chance(0.1) ? { link: true } : {}) }]),
  );
  const installed = Object.fromEntries(locations.filter(() => chance(0.6)).map((l) => [l, pick(["1.0.0", "2.0.0", "3"])]));
  const input = { shrinkwrap: chance(0.05) ? {} : { packages }, installed };
  one("shrinkwrap", input, () => shrink.compareInstallToShrinkwrap(input.shrinkwrap, (l: string) => (Object.hasOwn(installed, l) ? installed[l] : null)));
}

/* ---- batch policy -------------------------------------------------------- */

const failure = () => ({
  file: pick(["src/a.test.ts", "src/B.test.ts", "src/b.test.ts", "src/ä.test.ts", "src/a_1.test.ts", "src/a-1.test.ts"]),
  ...(chance(0.8) ? { test: pick(["a > works", "", "ü"]) } : {}),
  message: pick(["m", "\n  \n second \r\nthird", "", "x".repeat(239) + "😀tail", "\u2028only", "a\rb"]),
});
for (const n of [0, 1, 6, policy.MAX_LISTED_FAILURES, policy.MAX_LISTED_FAILURES + 5]) {
  const input = many(n, failure);
  // A cut through a surrogate pair reaches only the terminal, which shows U+FFFD.
  one("format_failures", input, () => policy.formatFailures(input).map((l: string) => l.toWellFormed()));
}
for (let i = 0; i < 12; i++) {
  const outcomes = many(Math.floor(rand() * 5), () =>
    pick<any>([0, 0, 1, 2, { exitCode: 1, failures: [failure()] }, { exitCode: 0 }, { exitCode: 3, failures: [] }, "vitest exited via signal SIGKILL"]),
  );
  const batches = outcomes.map((_, k) => many(1 + (k % 3), () => "x.test.ts"));
  const lines: Array<[string, string]> = [];
  let at = 0;
  const log = { log: (l: string) => lines.push(["log", l]), error: (l: string) => lines.push(["error", l]) };
  const exit = await policy.runAllBatches(batches, async () => {
    const o = outcomes[at++];
    if (typeof o === "string") throw new Error(o);
    return o;
  }, log);
  one("run_all_batches", { batches, outcomes }, () => ({ exit, lines: lines.map(([kind, l]) => [kind, l.toWellFormed()]) }));
}
const reports: unknown[] = [null, {}, { testResults: "x" }, { testResults: [null, 1, "s", [], { name: "/r/src/a.test.ts", status: "failed", message: "boom" }] },
  { testResults: [{ name: "D:\\r\\a.test.ts", status: "failed", assertionResults: [null, { status: "failed", title: "t", failureMessages: [] }, { status: "failed", fullName: "", title: "u", failureMessages: ["one", "two"] }, { status: "failed" }] }] },
  { testResults: [{ status: "passed", assertionResults: {} }, { status: "failed", assertionResults: [{ status: "passed" }] }] }];
for (const report of reports) one("failures_from_report", report, () => policy.failuresFromJsonReport(report, (f: string) => f.replace("/r/", "")));

/* ---- test integrity ------------------------------------------------------ */

const LINES = [
  'it("a", () => {', "  expect(x).toBe(1);", "  assert(x)", "  assert.equal(a, b);", 'it.skip("s", f);', 'test.each([1, f(2)])("e", g);',
  "it.skipIf(a(b))('c', f);", "xit('x')", "describe.only('d')", '// it("gone")', "// expect(a).toBe(1)", " * test.each(t)('n')", "// it (Codex) became",
  "// expect the best", "const ok = /x/.test(s);", "obj.it(1); $it(2); it2(3)", "/* assert.ok(1) */", "expect.soft (a)", "\u00a0// it('n')",
  "it\u00a0(\u2028'u')", "await expect(p).rejects.toThrow(); expect (q)", "suite.todo('t')", "", "}",
];
const text = () => many(Math.floor(rand() * 8), () => pick(LINES)).join(pick(["\n", "\n", "\r\n"]));
for (let i = 0; i < 30; i++) {
  const t = text();
  one("measure", t, () => integrity.measureTestText(t));
  const diff = ["--- a/x", "+++ b/x", ...many(5, () => pick(["-", "+", " ", "---"]) + pick(LINES))].join("\n");
  one("removed_lines", diff, () => integrity.removedAssertionLines(diff));
}
for (let i = 0; i < 30; i++) {
  const files = many(1 + Math.floor(rand() * 2), () => ({ path: "src/p.test.ts", before: chance(0.8) ? text() : null, after: chance(0.8) ? text() : null, removedAssertions: Math.floor(rand() * 3) }));
  const input = { files, sourceChanged: chance(0.5) };
  one("find_weakening", input, () => integrity.findWeakening(input));
}
const KEYS = ["a.ts", "b.ts", "10", "2", "constructor", "__proto__", "src/x-y.test.ts"];
const pinText = (name: string, shape: string) =>
  pick([
    shape === "number" ? `const ${name} = ${Math.floor(rand() * 4)};` : `const ${name}: Readonly<Record<string, number>> = {\n${many(Math.floor(rand() * 4), () => `  "${pick(KEYS)}": ${Math.floor(rand() * 4)},`).join("\n")}\n};`,
    `const ${name} : number = 7 ;`,
    `const ${name}_OLD = { a: 1 };`,
    "nothing here",
    `const ${name} = {};`,
  ]);
for (let i = 0; i < 60; i++) {
  const k = Math.floor(rand() * integrity.PINS.length);
  const pin = integrity.PINS[k];
  const before = chance(0.1) ? null : pinText(pin.name, pin.shape);
  const after = chance(0.1) ? null : pinText(pin.name, pin.shape);
  one("pins", { pin: k, before, after }, () => {
    const b = integrity.readPin(before, pin);
    const a = integrity.readPin(after, pin);
    return { before: b, after: a, loosened: integrity.pinLoosening(pin, b, a) };
  });
}
const WHY = ["Test-Weakened: the old parser is gone for good.", "Test-Weakened: ok", "Governance-Change: the rule was wrong here.", "Fix-Unguarded: one locale only here.", "Refs: #1", "Co-Authored-By: a <a@example.invalid>", "  continued", "prose line", "Test-Weakened:123456789 ", "A-B:no space"];
const message = () => {
  const paragraphs = ["fix: a", ...many(Math.floor(rand() * 3), () => many(1 + Math.floor(rand() * 3), () => pick(WHY)).join(pick(["\n", "\r\n", "\r"])))];
  return paragraphs.join(pick(["\n\n", "\n \t\n", "\r\n\r\n"])) + pick(["", "\n", "\n\n  "]);
};
for (let i = 0; i < 40; i++) {
  const m = message();
  one("trailer_block", m, () => integrity.trailerBlock(m));
  const changedPaths = many(Math.floor(rand() * 4), () => pick(["scripts/ci/check-test-integrity.mjs", "scripts/git-hooks/pre-push", ".github/workflows/ci.yml", "docs/contracts/README.md", "docs/contracts/a.md", "docs/contracts/a/b.md", "src/contracts.test.ts", "scripts/repo-map-doctor.mjs", "src/a.ts", "rust/xtask/src/gates.rs"]));
  const input = { message: m, files: [], sourceChanged: true, pins: [], changedPaths };
  one("judge_commit", input, () => integrity.judgeCommit(input));
}

/* ---- fix guarded --------------------------------------------------------- */

const PATHS = ["src/a.ts", "src/a.test.ts", "src/b.TEST.ts", "tests/x.test.ts", "web-portal/src/a.test.tsx", "src/a.spec.mjs", "docs/a.ts", "Docs/a.MD", "a.TXT", "package.json", ".env.example", "a.env.example", "vite.config.mts", "src/x.config.ts", "src/.hidden", ".github/x.sh", "scripts/run.sh", "web-portal/src/App.tsx", "assets/logo.png", "src/a.cjs", "src/a.d.ts", "rust/x.rs", "Makefile", "src/a.test.ts.snap"];
for (const p of PATHS) one("classify_path", p, () => [fix.classifyPath(p), fix.isRunnableTest(p)]);
for (const s of ["fix: a", "fix(scope): a", "fix(a, b): a", "fix!: a", "fix(x)!: a", "Fix(x): a", "FIX: a", "fix (x): a", "fix(x) : a", " fix: a", "\tfix\u00a0: a", "fixup! fix(x): a", "Fix the wizard", "feat(fix): a", "fix(x) a", 'Revert "fix(x): a"', "fixes: a", "hotfix: a", "fix((x)): a", "fıx: a"]) {
  one("fix_subject", s, () => fix.FIX_SUBJECT.test(s));
}
for (let i = 0; i < 60; i++) {
  const changes = many(Math.floor(rand() * 4), () => {
    const path = pick(PATHS);
    const status = pick(["M", "A", "D", "R090", "C075", "T"]);
    return { status, path, oldPath: status.startsWith("R") || status.startsWith("C") ? pick(PATHS) : path, ...(chance(0.5) ? { codeChanged: chance(0.7) } : {}) };
  });
  const input = { subject: pick(["fix: a", "fix: a", "feat: a"]), message: message(), changes };
  one("plan_fix_commit", input, () => fix.planFixCommit(input));
}
for (const [source, file] of [
  ["import type { T } from './t.js';\nexport const f = (x: number): number => x + 1;\n", "a.ts"],
  ["// why\nexport interface I { y: string }\nexport const f = (x: number) => x + 1;\n", "a.ts"],
  ["export type Only = string;\n", "t.ts"],
  [null, "t.ts"],
  ["# comment\necho  hi\n", "a.sh"],
  ["const a = <div>{/* c */}</div>;\n", "a.tsx"],
  ["export {};\nexport const s = 'export {};';\n", "a.mjs"],
  ["this is not { valid", "a.ts"],
] as const) {
  await record.caseAsync(`emitted_code-${++count}`, "emitted_code", { source, file }, () => fix.emittedCode(source, file));
}
one("child_env", { VITEST_MAX_WORKERS: "2", VITEST_WORKER_ID: "3", VITEST: "true", GIT_DIR: "/x", PATH: "/bin", vitest: "1", GITX: "y" }, () =>
  fix.childEnv({ VITEST_MAX_WORKERS: "2", VITEST_WORKER_ID: "3", VITEST: "true", GIT_DIR: "/x", PATH: "/bin", vitest: "1", GITX: "y" }),
);

/* ---- the built-output check ---------------------------------------------- */

const READER = "src/reads-build.test.ts";
const MARK = ["run \\`npm run build\\`", "before this test"].join(" ");
const T0 = 1_700_000_000;
type Tree = Array<[string, string, number]>;
function lay(root: string, tree: Tree) {
  for (const [rel, content, mtime] of tree) {
    const file = join(root, rel);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, content);
    utimesSync(file, mtime, mtime);
  }
}
const temp = () => realpathSync(mkdtempSync(join(tmpdir(), "gate-")));
const BASE_TREE: Tree = [["src/app.ts", "export const app = 1;\n", T0], [READER, `${MARK}\n`, T0], ["src/plain.test.ts", "plain\n", T0]];
const EXTRA: Tree = [
  ["dist/app.js", "built", T0 + 10], ["dist/old.js", "old", T0 - 10], ["dist/.hidden", "x", T0 - 50], ["src/app.ts", "2", T0 + 20],
  ["tsconfig.json", "{}", T0 + 20], ["src/plain.test.ts", "again", T0 + 20], ["src/.cache/x.ts", "x", T0 + 30], ["src/node_modules/x.ts", "x", T0 + 30],
  ["tests/reads.test.ts", "npm run build` before this test", T0], ["tests/two.test.ts", "run `npm run build` before this test", T0],
  ["dist/sub/deep.js", "d", T0 + 5], ["src/z.ts", "z", T0 + 40],
];
for (let i = 0; i < 40; i++) {
  const tree = [...BASE_TREE, ...EXTRA.filter(() => chance(0.25))];
  const detectors = chance(0.3) ? [READER] : [];
  const changed = chance(0.7) ? ["src/app.ts"] : [];
  const related = pick<any>([[], [READER], ["tests/two.test.ts", READER], "config failed to load"]);
  const root = temp();
  lay(root, tree);
  await record.caseAsync(`dist_gate-${++count}`, "dist_gate", { tree, detectors, changed, related }, async () => {
    const gate = await dist.distBuildGate({
      root, detectors, changedSrc: changed, npm: "npm",
      related: async () => {
        if (typeof related === "string") throw new Error(related);
        return related;
      },
    });
    return { why: gate.why, skip: gate.skip === true, freshness: dist.distFreshness(root) };
  });
  rmSync(root, { recursive: true, force: true });
}

/* ---- the commands -------------------------------------------------------- */

type Step =
  | ["file", string, string] | ["mtime", string, number] | ["exec", string, string] | ["remove", string]
  | ["commit", string] | ["git", ...string[]] | ["link-modules"] | ["run", string[], Record<string, string>?, string?];

const GIT_ENV = {
  GIT_AUTHOR_NAME: "fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_AUTHOR_DATE: "2026-11-04T00:00:00Z",
  GIT_COMMITTER_NAME: "fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid", GIT_COMMITTER_DATE: "2026-11-04T00:00:00Z",
};
const SCRIPTS: Record<string, string> = {
  "audit-gate": "scripts/ci/audit-gate.mjs", "check-publish-lock": "scripts/ci/check-publish-lock.mjs",
  "verify-installed-shrinkwrap": "scripts/release/verify-installed-shrinkwrap.mjs", "test-integrity": "scripts/ci/check-test-integrity.mjs",
  "fix-guarded": "scripts/ci/check-fix-guarded.mjs", gates: "scripts/ci/gates.mjs", "hooks-install": "scripts/install-git-hooks.mjs",
  "test-batches": "scripts/run-vitest-batches.mjs",
};

/** Plays a world's steps over the original and returns what each command said. */
function play(steps: Step[]) {
  const base = temp();
  const root = join(base, "repo");
  const bin = join(base, "bin");
  mkdirSync(root);
  mkdirSync(bin);
  mkdirSync(join(base, "tmp"));
  // The scripts take the repository from where they lie: they are copied in, untracked.
  cpSync(join(REPO, "scripts"), join(root, "scripts"), { recursive: true });
  const env = { PATH: [bin, dirname(process.execPath), process.env["PATH"]].join(delimiter), HOME: base, TMPDIR: join(base, "tmp"), LOG: join(base, "calls.log"), ...GIT_ENV, ...windowsEnv(base) };
  const mask = (s: string) => s.replaceAll(join(base, "tmp"), "<tmp>").replaceAll(root, "<root>").replaceAll(base, "<base>").replace(/\b\d+s\b/g, "<n>s").replace(/ +<n>s/g, " <n>s");
  const git = (args: string[]) => {
    const r = spawnSync("git", args, { cwd: root, env, encoding: "utf8" });
    if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
  };
  const tracked: string[] = [];
  const seen: unknown[] = [];
  for (const step of steps) {
    const [op, ...rest] = step;
    if (op === "file" || op === "exec") {
      const [rel, content] = rest as [string, string];
      const file = rel.startsWith("bin/") ? join(base, rel) : join(root, rel);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, content);
      if (op === "exec") chmodSync(file, 0o755);
      if (op === "exec" && rel.startsWith("bin/")) runnable(file, content);
      else if (!rel.startsWith("bin/")) tracked.push(rel);
    } else if (op === "mtime") {
      utimesSync(join(root, rest[0] as string), rest[1] as number, rest[1] as number);
    } else if (op === "remove") {
      rmSync(join(root, rest[0] as string));
      tracked.push(rest[0] as string);
    } else if (op === "git") {
      git(rest as string[]);
    } else if (op === "link-modules") {
      symlinkSync(join(REPO, "node_modules"), join(root, "node_modules"), "junction");
    } else if (op === "commit") {
      if (!existsSync(join(root, ".git"))) {
        git(["init", "-q", "-b", "main"]);
        windowsGit((...args) => git(args));
      }
      for (const rel of tracked.splice(0)) git(["add", "-A", "--", rel]);
      git(["commit", "-q", "--allow-empty", "-m", rest[0] as string]);
    } else {
      const [args, extra, dir] = rest as [string[], Record<string, string>?, string?];
      const script = join(root, SCRIPTS[args[0]!]!);
      const run = spawnSync(process.execPath, [script, ...args.slice(1)], { cwd: join(root, dir ?? "."), env: { ...env, ...extra }, encoding: "utf8" });
      run.stderr = windowsStderr(run.stderr);
      const calls = existsSync(env.LOG) ? readFileSync(env.LOG, "utf8") : "";
      rmSync(env.LOG, { force: true });
      // A thrown error's trace is Node's own text: only that it failed is kept.
      const crashed = /\n {4}at /.test(run.stderr) && run.status !== 0;
      seen.push({ status: run.status, stdout: mask(run.stdout), stderr: crashed ? null : mask(run.stderr), calls: mask(calls) });
    }
  }
  rmSync(base, { recursive: true, force: true });
  return seen;
}
const cli = (name: string, steps: Step[]) => record.case(`cli-${name}`, "cli", steps, () => play(steps));

/** A program on PATH that notes its arguments and answers as told. */
const fake = (name: string, body: string): Step => ["exec", `bin/${name}`, `#!/bin/sh\necho "${name} $*" >> "$LOG"\n${body}\n`];
const report = (nodes: string[]) =>
  JSON.stringify({ vulnerabilities: { parser: { nodes, via: [{ url: `https://github.com/advisories/${ID}`, title: "parser can exhaust memory", severity: "high" }] } } });
const EXCEPTIONS = (expires: string) =>
  JSON.stringify([
    { project: ".", advisory: ID, nodes: ["node_modules/sdk/node_modules/parser"], reason: "the SDK bundles a release line the advisory covers in full", expires },
    { project: "web-portal", advisory: ID, nodes: ["node_modules/x", "node_modules/y"], reason: "the SDK bundles a release line the advisory covers in full", expires },
  ]);
const npmSays = (json: string, code: number) => fake("npm", `printf '%s' '${json}'\nexit ${code}`);
const auditWorld = (json: string, code: number, exceptions: string, dir?: string): Step[] => [
  ["file", "scripts/ci/audit-exceptions.json", exceptions],
  ["file", "web-portal/package.json", "{}"],
  npmSays(json, code),
  ["run", ["audit-gate"], {}, dir],
];
cli("audit-pass", auditWorld(report(["node_modules/sdk/node_modules/parser"]), 1, EXCEPTIONS("2099-01-01")));
cli("audit-fail", auditWorld(report(["node_modules/parser"]), 1, EXCEPTIONS("2099-01-01")));
cli("audit-expired", auditWorld(report(["node_modules/sdk/node_modules/parser"]), 1, EXCEPTIONS("2000-01-01")));
cli("audit-web-portal", auditWorld('{"vulnerabilities":{}}', 0, EXCEPTIONS("2099-01-01"), "web-portal"));
cli("audit-malformed", auditWorld("{}", 0, '[{"project":"."}]'));
cli("audit-not-an-array", auditWorld("{}", 0, "{}"));
cli("audit-no-report", [["file", "scripts/ci/audit-exceptions.json", "[]"], fake("npm", "echo 'npm ERR! offline' >&2\nexit 7"), ["run", ["audit-gate"]]]);
cli("audit-report-not-json", auditWorld("<html>", 0, "[]"));

const pkg = (extra: object) => JSON.stringify({ name: "strada-brain", version: "1.2.3", ...extra });
cli("publish-pass", [["file", "package.json", pkg({ overrides: { undici: "^6" } })], ["file", "npm-shrinkwrap.json", pkg({})], ["run", ["check-publish-lock"]]]);
cli("publish-fail", [["file", "package.json", pkg({ overrides: { undici: "^6", botbuilder: {} } })], ["run", ["check-publish-lock"]]]);
cli("publish-stale", [["file", "package.json", pkg({ overrides: { undici: "^6" } })], ["file", "npm-shrinkwrap.json", '{"name":"strada-brain","version":"1.2.2"}'], ["run", ["check-publish-lock"]]]);
cli("publish-unreadable", [["file", "package.json", "{"], ["run", ["check-publish-lock"]]]);

const wrap = JSON.stringify({ packages: { "": { version: "1" }, "node_modules/uuid": { version: "11.1.1" }, "node_modules/o": { version: "1.0.0", optional: true } } });
const installed = (version: string): Step[] => [["file", "pkg/npm-shrinkwrap.json", wrap], ["file", "pkg/node_modules/uuid/package.json", `{"version":"${version}"}`]];
cli("shrinkwrap-pass", [...installed("11.1.1"), ["run", ["verify-installed-shrinkwrap", "pkg"]]]);
cli("shrinkwrap-fail", [...installed("10.0.0"), ["run", ["verify-installed-shrinkwrap", "pkg/"]]]);
cli("shrinkwrap-nothing", [["file", "pkg/npm-shrinkwrap.json", wrap], ["run", ["verify-installed-shrinkwrap", "./pkg"]]]);
cli("shrinkwrap-absent", [["run", ["verify-installed-shrinkwrap", "pkg//x/.."]]]);
cli("shrinkwrap-usage", [["run", ["verify-installed-shrinkwrap"]]]);
cli("shrinkwrap-many", [
  ["file", "pkg/npm-shrinkwrap.json", JSON.stringify({ packages: Object.fromEntries(many(60, () => 0).map((_, i) => [`node_modules/p${i}`, { version: "1" }])) })],
  ["file", "pkg/node_modules/p0/package.json", '{"version":"2"}'],
  ["run", ["verify-installed-shrinkwrap", "pkg"]],
]);

const T = 'it("a", () => {\n  expect(1).toBe(1);\n});\nit("b", () => {\n  expect(2).toBe(2);\n});\n';
const SIZE = 'const SIZE_BASELINE: Record<string, number> = {\n  "src/big.ts": 5,\n};\n';
const history: Step[] = [
  ["file", "src/a.ts", "export const a = 1;\n"], ["file", "src/a.test.ts", T], ["file", "src/big.ts", "1\n2\n"], ["file", "src/file-size-ratchet.test.ts", SIZE],
  ["commit", "chore: start"],
];
cli("integrity-pass", [...history, ["file", "src/a.ts", "export const a = 2;\n"], ["file", "src/a.test.ts", `${T}it("c", () => {\n  expect(3).toBe(3);\n});\n`], ["commit", "fix: a"],
  ["run", ["test-integrity", "--base", "HEAD~1", "--head", "HEAD"]]]);
cli("integrity-fail", [...history, ["file", "src/a.test.ts", 'it.skip("a", () => {\n  expect(1).toBeTruthy();\n});\n'], ["commit", "test: loosen"],
  ["run", ["test-integrity", "--base", "HEAD~1"]]]);
cli("integrity-justified", [...history, ["remove", "src/a.test.ts"], ["commit", "chore: drop\n\nTest-Weakened: the module under test is gone."],
  ["file", "src/big.ts", "1\n2\n3\n"], ["commit", "feat: grow"], ["run", ["test-integrity", "--base", "HEAD~2"]]]);
cli("integrity-governed", [...history, ["file", ".github/workflows/x.yml", "a\n"], ["file", "docs/contracts/a.md", "a\n"], ["commit", "ci: x"],
  ["file", "docs/contracts/b.md", "b\n"], ["commit", "docs: b\n\nGovernance-Change: rule b was missing."], ["run", ["test-integrity", "--base", "HEAD~2"]]]);
cli("integrity-rename-and-pin", [...history, ["git", "mv", "src/a.test.ts", "src/moved.test.ts"], ["file", "src/file-size-ratchet.test.ts", SIZE.replace("5", "9")], ["commit", "refactor: move"],
  ["run", ["test-integrity", "--base", "HEAD~1"]]]);
cli("integrity-no-base", [...history, ["commit", "chore: empty"], ["run", ["test-integrity", "--base", "nowhere"]], ["run", ["test-integrity", "--base", "0000000000000000000000000000000000000000"]],
  ["run", ["test-integrity", "--base"]]]);
cli("integrity-skip-ci", [...history, ["file", "src/a.test.ts", "\n"], ["commit", "chore: hidden [skip ci]"], ["commit", "chore: tip"],
  ["run", ["test-integrity", "--base", "HEAD~1"]], ["run", ["test-integrity", "--base", "HEAD~1", "--walk-back-skip-ci"]]]);
cli("integrity-bad-range", [...history, ["run", ["test-integrity", "--base", "HEAD", "--head", "nowhere"]]]);

const fixStart: Step[] = [
  ["link-modules"],
  ["file", "package.json", '{ "type": "module" }\n'], ["file", "src/add.ts", "export const add = (a: number, b: number): number => a - b;\n"],
  ["commit", "chore: the buggy start"],
];
cli("fix-pass", [...fixStart,
  ["file", "src/add.ts", "export const add = (a: number, b: number): number => a + b;\n"],
  ["file", "src/add.test.ts", 'import { expect, it } from "vitest";\nimport { add } from "./add.js";\nit("adds", () => { expect(add(2, 3)).toBe(5); });\n'],
  ["commit", "fix(add): add adds"],
  ["file", "src/add.ts", "/** Sum. */\nexport const add = (a: number, b: number): number => a + b;\n"], ["commit", "fix(types): words"],
  ["run", ["fix-guarded", "--base", "HEAD~2", "--head", "HEAD"]]]);
cli("fix-fail", [...fixStart,
  ["file", "src/add.ts", "export const add = (a: number, b: number): number => a + b;\n"],
  ["file", "src/add.test.ts", 'import { expect, it } from "vitest";\nimport { add } from "./add.js";\nit("exists", () => { expect(typeof add).toBe("function"); });\n'],
  ["commit", "fix(add): add adds"],
  ["file", "src/add.ts", "export const add = (a: number, b: number): number => b + a;\n"], ["commit", "fix: symmetric"],
  ["run", ["fix-guarded", "--base", "HEAD~2"]],
  ["run", ["fix-guarded", "--commits", "HEAD,HEAD~1,"]],
  ["run", ["fix-guarded", "--base", "gone", "--head", "HEAD"]]]);

/* The gate runner: npm and npx are fakes, and the two checks of commits are the real ones. */
const gatesWorld = (npm: number, npx: number): Step[] => [
  fake("npm", `exit ${npm}`), fake("npx", `exit ${npx}`),
  ["file", "scripts/repo-map-doctor.mjs", 'console.log("repo-map: clean");\n'],
  ...history,
];
cli("gates-pass", [...gatesWorld(0, 0), ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-changed", [...gatesWorld(0, 0), ["file", "src/a.ts", "export const a = 3;\n"], ["commit", "feat: a"], ["file", "src/big.ts", "1\n"], ["run", ["gates", "--base", "HEAD~1"]]]);
cli("gates-fail", [...gatesWorld(1, 2), ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"], ["run", ["gates", "--base", "HEAD~1"]]]);
cli("gates-default-base", [...gatesWorld(0, 0), ["run", ["gates"]]]);
cli("gates-build", [...gatesWorld(0, 0),
  ["file", "src/contracts.test.ts", `${MARK}\n`], ["commit", "test: reads the build"],
  fake("npm", 'if [ "$2" = build ]; then echo "Portal build FAILED $STRADA_ALLOW_PORTAL_BUILD_FAILURE"; fi\nexit 0'),
  ["run", ["gates", "--base", "HEAD"]],
  fake("npm", 'if [ "$2" = build ]; then echo "error TS2322"; echo "on stderr" >&2; exit 2; fi\nexit 0'),
  ["run", ["gates", "--base", "HEAD"]]]);

cli("hooks-install", [["commit", "chore: start"], ["run", ["hooks-install"]], ["run", ["hooks-install"]]]);
cli("hooks-kept", [["commit", "chore: start"], ["exec", "repo/.git/hooks/pre-push", ""], ["file", ".git/hooks/pre-push", "#!/bin/sh\nmine\n"], ["run", ["hooks-install"]]]);
cli("hooks-ci", [["commit", "chore: start"], ["run", ["hooks-install"], { CI: "1" }], ["run", ["hooks-install"], { CI: "" }]]);
cli("hooks-no-git", [["run", ["hooks-install"]]]);
cli("hooks-own-path", [["commit", "chore: start"], ["git", "config", "core.hooksPath", "my/hooks"], ["run", ["hooks-install"]]]);

/* The batch runner: vitest is a fake that notes what it was asked for. */
const VITEST = `
import { appendFileSync, writeFileSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync(process.env.LOG, "vitest " + args.map((a) => a.replace(/strada-vitest-batches-[^/\\\\]+/, "D")).join(" ") + " | " + process.env.NODE_OPTIONS + "\\n");
const report = args.find((a) => a.startsWith("--outputFile.json="));
if (args.some((a) => a.includes("red"))) {
  if (report) writeFileSync(report.slice(18), JSON.stringify({ testResults: [{ name: process.cwd() + "/src/red.test.ts", status: "failed", assertionResults: [{ status: "failed", fullName: "red > bad", failureMessages: ["Error: bad\\n at x"] }] }] }));
  process.exit(3);
}
if (args.some((a) => a.includes("killed"))) process.kill(process.pid, "SIGKILL");
`;
const suite = (names: string[]): Step[] => [["file", "node_modules/vitest/vitest.mjs", VITEST], ...names.map((n): Step => ["file", n, ""])];
const eighty = many(80, () => 0).map((_, i) => `src/m/t${i}.test.ts`);
cli("batches-pass", [...suite([...eighty, "tests/Z.test.ts", "tests/a_1.test.ts", "tests/a-1.test.ts", "src/x.spec.ts"]), ["run", ["test-batches"]]]);
cli("batches-fail", [...suite(["src/red.test.ts", ...eighty]), ["run", ["test-batches"]]]);
cli("batches-killed", [...suite(["src/killed.test.ts"]), ["run", ["test-batches"]]]);
cli("batches-forwarded", [...suite(["src/a.test.ts"]), ["run", ["test-batches", "src/red", "-t", "x"], { NODE_OPTIONS: "--max-old-space-size=4096" }], ["run", ["test-batches", "killed"], { NODE_OPTIONS: "--no-warnings" }]]);
cli("batches-none", [["file", "src/x.ts", ""], ["run", ["test-batches"]]]);

record.write();
