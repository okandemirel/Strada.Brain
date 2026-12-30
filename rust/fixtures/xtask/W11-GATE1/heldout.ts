// The check's own inputs: odd histories, flags, JSON, bytes and environments, over the original
// commands. Unlike record.ts it keeps the message of an error the original threw.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/xtask/W11-GATE1/heldout.ts \
//     rust/fixtures/xtask/W11-GATE1/heldout.json
//
// Needs git 2.44 or newer, as record.ts does.
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const REPO = process.cwd();
const record = recorder("xtask/W11-GATE1/heldout");

type Step =
  | ["file", string, string] | ["bytes", string, number[]] | ["exec", string, string] | ["mtime", string, number] | ["remove", string]
  | ["link", string, string] | ["dir", string] | ["commit", string] | ["git", ...string[]] | ["link-modules"]
  | ["run", string[], Record<string, string>?, string?];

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

function play(steps: Step[]) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "gate-")));
  const [root, bin] = [join(base, "repo"), join(base, "bin")];
  for (const dir of [root, bin, join(base, "tmp")]) mkdirSync(dir);
  cpSync(join(REPO, "scripts"), join(root, "scripts"), { recursive: true });
  const env = { PATH: [bin, dirname(process.execPath), process.env["PATH"]].join(delimiter), HOME: base, TMPDIR: join(base, "tmp"), LOG: join(base, "calls.log"), ...GIT_ENV };
  // The hooks lie elsewhere in the port.
  const mask = (s: string) => s.replaceAll(join(base, "tmp"), "<tmp>").replaceAll(root, "<root>").replaceAll("<root>/scripts/git-hooks", "<root>/rust/xtask/git-hooks").replaceAll(base, "<base>").replace(/(strada-vitest-batches-)\w+/g, "$1<fresh>").replace(/\b\d+s\b/g, "<n>s").replace(/ +<n>s/g, " <n>s");
  const git = (args: string[]) => {
    const r = spawnSync("git", args, { cwd: root, env, encoding: "utf8" });
    if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
  };
  const tracked: string[] = [];
  const seen: unknown[] = [];
  for (const step of steps) {
    const rel = String(step[1]);
    const file = rel.startsWith("bin/") ? join(base, rel) : join(root, rel);
    switch (step[0]) {
      case "file":
      case "bytes":
      case "exec":
      case "link":
        mkdirSync(dirname(file), { recursive: true });
        if (step[0] === "link") symlinkSync(step[2], file);
        else writeFileSync(file, step[0] === "bytes" ? Buffer.from(step[2]) : step[2]);
        if (step[0] === "exec") chmodSync(file, 0o755);
        else tracked.push(rel);
        break;
      case "dir": mkdirSync(file, { recursive: true }); break;
      case "mtime": utimesSync(file, step[2], step[2]); break;
      case "remove": rmSync(file); tracked.push(rel); break;
      case "git": git(step.slice(1) as string[]); break;
      case "link-modules": symlinkSync(join(REPO, "node_modules"), join(root, "node_modules"), "junction"); break;
      case "commit":
        if (!existsSync(join(root, ".git"))) git(["init", "-q", "-b", "main"]);
        for (const path of tracked.splice(0)) git(["add", "-A", "--", path]);
        git(["commit", "-q", "--allow-empty", "-m", rel]);
        break;
      default: {
        const [, args, extra, dir] = step as ["run", string[], Record<string, string>?, string?];
        const run = spawnSync(process.execPath, [join(root, SCRIPTS[args[0]!]!), ...args.slice(1)], { cwd: join(root, dir ?? "."), env: { ...env, ...extra }, encoding: "utf8" });
        const calls = existsSync(env.LOG) ? readFileSync(env.LOG, "utf8") : "";
        rmSync(env.LOG, { force: true });
        // Of traces only the messages are kept, without the errors' classes.
        const thrown = [...run.stderr.matchAll(/(?:^|\n)(?:<ref \*1> )?(?:[A-Za-z]*Error)(?: \[\w+\])?: ([\s\S]*?)\n {4}at /g)].map((m) => m[1]!);
        const stderr = thrown.length > 0 && run.status !== 0 ? { threw: mask(thrown.join("\n")) } : mask(run.stderr);
        seen.push({ status: run.status, stdout: mask(run.stdout), stderr, calls: mask(calls) });
      }
    }
  }
  rmSync(base, { recursive: true, force: true });
  return seen;
}
const cli = (name: string, steps: Step[]) => record.case(name, "cli", steps, () => play(steps));
const fake = (name: string, body: string): Step => ["exec", `bin/${name}`, `#!/bin/sh\necho "${name} $*" >> "$LOG"\n${body}\n`];

/* ---- audit-gate ----------------------------------------------------------- */

const ID = "GHSA-aaaa-bbbb-cccc";
const EXCEPTION = { project: ".", advisory: ID, nodes: ["n/a", "n/b"], reason: "the SDK bundles a release line the advisory covers in full", expires: "2099-01-01" };
const auditWorld = (npm: Step, exceptions = "[]", dir?: string): Step[] => [["file", "scripts/ci/audit-exceptions.json", exceptions], ["dir", "a b"], npm, ["run", ["audit-gate"], {}, dir]];
const says = (json: unknown, code = 1) => fake("npm", `cat <<'EOF'\n${typeof json === "string" ? json : JSON.stringify(json)}\nEOF\nexit ${code}`);
const VIA = { url: `https://github.com/advisories/${ID}`, title: "t", severity: "high" };
cli("audit-silent-failure", auditWorld(fake("npm", "exit 7")));
cli("audit-empty-success", auditWorld(fake("npm", "exit 0")));
cli("audit-killed", auditWorld(fake("npm", "kill -9 $$")));
cli("audit-no-npm", [["file", "scripts/ci/audit-exceptions.json", "[]"], ["run", ["audit-gate"], { PATH: "/nowhere" }]]);
cli("audit-null-report", auditWorld(says("null")));
cli("audit-null-entry", auditWorld(says({ vulnerabilities: { p: null } })));
cli("audit-via-not-iterable", auditWorld(says({ vulnerabilities: { p: { via: 5, nodes: ["n"] } } })));
cli("audit-via-true", auditWorld(says({ vulnerabilities: { p: { via: true } } })));
cli("audit-nodes-object", auditWorld(says({ vulnerabilities: { p: { via: [VIA], nodes: {} } } })));
cli("audit-via-object", auditWorld(says({ vulnerabilities: { p: { via: VIA, nodes: ["n"] } } })));
cli("audit-nodes-not-iterable", auditWorld(says({ vulnerabilities: { p: { via: [VIA], nodes: 5 } } })));
cli("audit-nodes-text", auditWorld(says({ vulnerabilities: { p: { via: [VIA], nodes: "a😀" } } })));
cli("audit-odd-severity", auditWorld(says({ vulnerabilities: { p: { via: [{ ...VIA, severity: ["critical"] }, { ...VIA, severity: null }, [VIA], { severity: "critical", source: [1, null, 2] }], nodes: [null, 1, ["x"], {}] } } })));
cli("audit-listed-twice", auditWorld(says({ vulnerabilities: { p: { via: [VIA, VIA], nodes: ["n/b", "n/b"] }, "2": { via: [VIA], nodes: ["n/a"] } } }), JSON.stringify([EXCEPTION, { ...EXCEPTION, nodes: ["n/b", null, 3] }])));
cli("audit-spaced-folder", auditWorld(says({}), JSON.stringify([{ ...EXCEPTION, project: "a b" }]), "a b"));
cli("audit-not-utf8", auditWorld(fake("npm", `printf '{"vulnerabilities":{"p\\377\\342\\202":{"nodes":["n"],"via":[{"severity":"high","title":"t\\360\\237"}]}}}'`)));
cli("audit-byte-order-mark", auditWorld(fake("npm", "printf '\\357\\273\\277{}'")));
cli("audit-no-exceptions-file", [["file", "scripts/ci/audit-exceptions.json", ""], ["remove", "scripts/ci/audit-exceptions.json"], says({}), ["run", ["audit-gate"]]]);
cli("audit-exceptions-unreadable", auditWorld(says({}), '[{"project": .}]'));

/* ---- check-publish-lock and verify-installed-shrinkwrap ------------------- */

const lock = (name: string, pack: string, wrap?: string) =>
  cli(name, [["file", "package.json", pack], ...(wrap === undefined ? [] : [["file", "npm-shrinkwrap.json", wrap] as Step]), ["run", ["check-publish-lock"]]]);
lock("lock-null-package", "null");
lock("lock-text-overrides", '{"overrides":"a😀"}');
lock("lock-null-shrinkwrap", '{"overrides":{"b":1,"1":2,"a":3}}', "null");
lock("lock-odd-names", '{"name":["a",null],"version":{"x":1},"overrides":{"a":1}}', '{"name":["a",null],"version":1e21}');
lock("lock-bad-shrinkwrap", '{"overrides":{}}', '{"name": tru}');
lock("lock-shrinkwrap-is-folder-text", '{"overrides":{"a":1}}', '"text"');
cli("lock-no-package", [["dir", "x"], ["run", ["check-publish-lock"], {}, "x"]]);
cli("lock-shrinkwrap-folder", [["file", "package.json", "{}"], ["dir", "npm-shrinkwrap.json"], ["run", ["check-publish-lock"]]]);

const shrink = (name: string, wrap: string, more: Step[] = [], args = ["pkg"]) => cli(name, [["file", "pkg/npm-shrinkwrap.json", wrap], ...more, ["run", ["verify-installed-shrinkwrap", ...args]]]);
shrink("shrink-null", "null");
shrink("shrink-null-entry", '{"packages":{"":null,"a":null}}');
shrink("shrink-text-packages", '{"packages":"ab"}');
shrink("shrink-odd-entries", '{"packages":{"a":{"version":1},"b":{"version":"1"},"../o":{"version":"2","devOptional":1},"/c/":{"version":["1"]},"é x":{"version":"1"}}}', [
  ["file", "pkg/a/package.json", '{"version":"1"}'], ["file", "pkg/b/package.json", "null"], ["file", "o/package.json", '{"version":"2"}'],
  ["file", "pkg/c/package.json", '{"version":"1"}'], ["bytes", "pkg/é x/package.json", [...Buffer.from('{"version":"1'), 0xff, 0x22, 0x7d]],
]);
shrink("shrink-more-arguments", '{"packages":{"a":{"version":"1"}}}', [["file", "pkg/a/package.json", '{"version":"1"}']], ["./pkg/../pkg//", "other"]);
shrink("shrink-empty-argument", "{}", [], [""]);
shrink("shrink-file-as-folder", "{}", [], ["pkg/npm-shrinkwrap.json"]);

/* ---- test-integrity ------------------------------------------------------- */

const T = 'it("a", () => {\n  expect(1).toBe(1);\n});\nit("b", () => {\n  expect(2).toBe(2);\n});\n';
const SIZE = 'const SIZE_BASELINE: Record<string, number> = {\n  "src/z.ts": 5,\n  "10": 3,\n  "2": 1,\n  "src/big.ts": 5,\n};\n';
const start: Step[] = [["file", "src/a.ts", "1\n"], ["file", "src/a.test.ts", T], ["file", "src/big.ts", "1\n2\n"], ["file", "src/file-size-ratchet.test.ts", SIZE], ["commit", "chore: start"]];
const check = (...args: string[]): Step => ["run", ["test-integrity", ...args]];
cli("integrity-merge", [...start, ["git", "checkout", "-q", "-b", "side"], ["file", "src/a.test.ts", "\n"], ["commit", "test: side"], ["git", "checkout", "-q", "main"],
  ["file", "src/big.ts", "1\n2\n3\n"], ["commit", "feat: main\n\nTest-Weakened: the table belongs here."], ["git", "merge", "-q", "--no-ff", "-m", "merge side", "side"],
  check("--base", "HEAD~1"), check("--base", "side"), check("--base", "HEAD~2", "--head", "HEAD")]);
cli("integrity-odd-names", [...start, ["file", "src/ü.test.ts", T], ["file", "src/with space.test.ts", T], ["file", 'src/q"t.test.ts', T], ["commit", "test: names"],
  ["file", "src/ü.test.ts", "\n"], ["file", "src/with space.test.ts", "\n"], ["file", 'src/q"t.test.ts', "\n"], ["commit", "test: empty them"],
  check("--base", "HEAD~1"), ["git", "config", "core.quotePath", "false"], check("--base", "HEAD~1")]);
cli("integrity-copies", [...start, ["git", "config", "diff.renames", "copies"], ["file", "src/c.test.ts", `${T}// x\n`], ["file", "src/a.test.ts", `${T}\n// y\n`], ["commit", "test: copy"],
  ["git", "mv", "src/c.test.ts", "src/c.ts"], ["commit", "test: hide"], check("--base", "HEAD~2")]);
cli("integrity-mode-and-link", [...start, ["remove", "src/a.test.ts"], ["link", "src/a.test.ts", "a.ts"], ["commit", "test: link"], check("--base", "HEAD~1")]);
cli("integrity-not-utf8", [...start, ["bytes", "src/a.test.ts", [...Buffer.from('it("'), 0xff, 0xfe, ...Buffer.from('", () => expect(1));\r\n')]], ["commit", "test: ü bytes\r\n\r\nTest-Weakened: the bytes are the contract.\r\n"], check("--base", "HEAD~1")]);
cli("integrity-flags", [...start, ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"], ["commit", "chore: tip"],
  check("--base", "HEAD~1", "--base", "HEAD~2"), check("--base", ""), check("--head"), check("--head", ""), check("--base", "--head", "HEAD"), check("--walk-back-skip-ci", "--base", "HEAD~2"),
  check("--base", "HEAD", "--head", "HEAD~1"), check("--base=HEAD~2"), check()]);
cli("integrity-remote-base", [...start, ["git", "update-ref", "refs/remotes/origin/main", "HEAD"], ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"], check(), check("--base", "gone"), check("--base", "000")]);
cli("integrity-ref-named-undefined", [...start, ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"], ["git", "branch", "undefined"], ["commit", "chore: tip"], check("--base", "HEAD~2", "--head"), check("--base")]);
cli("integrity-size", [...start, ["file", "2", "a\nb\n"], ["file", "10", "a\n"], ["file", "src/z.ts", "a"], ["commit", "feat: more"],
  ["file", "2", "a\nb\nc\n"], ["file", "10", "a\nb\n"], ["file", "src/z.ts", "a\n"], ["remove", "src/big.ts"], ["commit", "feat: grow"],
  ["file", "src/z.ts", "a\n\n"], ["commit", "feat: again\n\nTest-Weakened: it reads as one table."], check("--base", "HEAD~2")]);
cli("integrity-pins", [["file", "src/contracts.test.ts", "const PINNED = { a: 3, constructor: 2, '9': 1, gone: 1 };\n"], ["file", "src/goals/gate-askers.test.ts", "const PINNED_NONE: number = 4;\n"],
  ["file", "src/path-containment-ratchet.test.ts", "const BASELINE = { valueOf: 1 };\n"], ["commit", "chore: pins"],
  ["file", "src/contracts.test.ts", "const PINNED = { '9': 0, a: 2, constructor: 1 };\n"], ["file", "src/goals/gate-askers.test.ts", "const PINNED_NONE: number = 123456789012345678901234567890;\n"],
  ["file", "src/path-containment-ratchet.test.ts", "const BASELINE = { valueOf: 2, toString: 5, __proto__: 4, '7': 0, new: 1 };\n"], ["commit", "chore: loosen"], check("--base", "HEAD~1")]);
cli("integrity-skip-chain", [...start, ["file", "src/a.test.ts", "\n"], ["commit", "x [skip ci]"], ["commit", "chore: bump version 2 [skip ci]"], ["commit", "y [skip ci]"], ["commit", "tip"],
  check("--base", "HEAD~1", "--walk-back-skip-ci"), check("--base", "HEAD~3", "--walk-back-skip-ci")]);
cli("integrity-root-skipped", [["file", "a", "1"], ["commit", "root [skip ci]"], ["commit", "tip"], check("--base", "HEAD~1", "--walk-back-skip-ci")]);
cli("integrity-orphan", [...start, ["git", "checkout", "-q", "--orphan", "alone"], ["commit", "chore: root of its own"], ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"], check("--base", "main")]);
cli("integrity-long-line", [...start, ["file", "src/a.test.ts", `it.each([${"(1), ".repeat(4000)}])("x", f);\nexpect(${"a".repeat(60000)}).toBe(1);\n`], ["commit", "feat: long"], check("--base", "HEAD~1")]);
cli("integrity-git-environment", [...start, ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"],
  ["run", ["test-integrity", "--base", "HEAD~1"], { GIT_DIR: "/nowhere/at/all" }], ["run", ["test-integrity", "--base", "HEAD~1"], { GIT_DIR: "../.git" }, "src"]]);
cli("integrity-no-repository", [["dir", "x"], check(), ["run", ["test-integrity"], { PATH: "/nowhere" }]]);

/* ---- fix-guarded (what needs no vitest) ------------------------------------ */

const guard = (...args: string[]): Step => ["run", ["fix-guarded", ...args]];
cli("guard-kinds", [["link-modules"], ["file", "src/a.ts", "export const a = 1;\n"], ["file", "src/t.d.ts", "export type A = 1;\n"], ["file", "run.sh", "echo a\n"], ["commit", "fix: root"],
  ["file", "docs/a.ts", "1"], ["file", "x.JSON", "{}"], ["commit", "FIX (docs) ! : words"],
  ["file", "web-portal/a.ts", "1"], ["file", "src/a.test.ts", "1"], ["file", "logo.png", "1"], ["commit", "fix: elsewhere"],
  ["remove", "run.sh"], ["file", "src/a.ts", "// why\nexport const a = 1;\n"], ["commit", "fix: gone"],
  ["file", "src/a.ts", "export const a = 2;\n"], ["commit", "fix: said\n\nFix-Unguarded: nothing can tell.\n  more"],
  ["file", "src/a.ts", "export const a = 3;\n"], ["file", "src/ü b.ts", "export const a = 3;\n"], ["commit", "fix:unsaid\nsecond line\n\nbody"],
  ["commit", "fixup! fix: x"], guard("--base", "HEAD~6"), guard("--commits", "HEAD~6"), guard("--commits", ",,"), guard("--commits"), guard("--base"), guard("--head"),
  guard("--base", "", "--head", "HEAD~2"), guard("--commits", "nowhere")]);
cli("guard-declarations", [["link-modules"], ["file", "src/t.d.ts", "export type A = 1;\n"], ["commit", "chore: start"], ["file", "src/t.d.ts", "export type A = 2;\n"], ["commit", "fix(types): two"], guard("--base", "HEAD~1")]);
cli("guard-merge", [["link-modules"], ["file", "src/a.sh", "1\n"], ["commit", "chore: start"], ["git", "checkout", "-q", "-b", "side"], ["file", "src/a.sh", "2\n"], ["commit", "fix: side"], ["git", "checkout", "-q", "main"],
  ["file", "src/b.sh", "2\n"], ["commit", "fix: main"], ["git", "merge", "-q", "--no-ff", "-m", "fix: merge", "side"], guard("--base", "main~1"), guard("--commits", "main")]);

/* What the child runs get: vitest is a fake that reads the worktree. */
const VITEST = `
import { appendFileSync, existsSync, readFileSync, readdirSync, statSync } from "node:fs";
const show = (f) => (existsSync(f) ? JSON.stringify(readFileSync(f, "utf8")) : "-");
const mode = (statSync(".").mode & 0o777).toString(8);
appendFileSync(process.env.LOG, "vitest " + process.argv.slice(2).join(" ") + " | " + mode + " | " + readdirSync("src").sort().map((f) => f + "=" + show("src/" + f)).join(" ") + " | " + Object.keys(process.env).filter((k) => /^(GIT_|VITEST)/.test(k)).sort().join(",") + "\\n");
process.stdout.write("out" + "é".repeat(3000) + "end\\n");
process.stderr.write("err\\n");
process.exit(existsSync("src/red") ? 1 : 0);
`;
const plainFix = (more: Step[] = []): Step[] => [["file", ".gitignore", "node_modules\n"], ["file", "src/a.sh", "1\n"], ["file", "src/old name.sh", "one\ntwo\nthree\nfour\n"], ["commit", "chore: start"], ...more];
const untracked: Step[] = [["exec", "node_modules/vitest/vitest.mjs", VITEST]];
cli("guard-worktree", [...untracked, ...plainFix(), ["git", "mv", "src/old name.sh", "src/new.sh"], ["file", "src/new.sh", "one\ntwo\nthree\nfive\n"], ["bytes", "src/a.sh", [0xff, 0x31, 0x0a]], ["file", "src/b.sh", "new\n"],
  ["file", "src/b.test.ts", "b"], ["file", "tests/B.test.ts", "b"], ["file", "tests/a.test.ts", "b"], ["commit", "fix: three"],
  ["bytes", "src/a.sh", [0x32]], ["file", "src/b.test.ts", "c"], ["commit", "fix: from bytes"],
  ["run", ["fix-guarded", "--base", "HEAD~2"], { VITEST: "1", VITEST_MAX_WORKERS: "2", GIT_FIXTURE: "x" }]]);
cli("guard-red-already", [...untracked, ...plainFix(), ["file", "src/red", ""], ["file", "src/a.sh", "2\n"], ["file", "src/b.test.ts", "b"], ["commit", "fix: red"], guard("--base", "HEAD~1")]);

/* ---- hooks-install -------------------------------------------------------- */

cli("hooks-relative-path", [["commit", "chore: start"], ["git", "config", "core.hooksPath", "../my/./hooks/"], ["run", ["hooks-install"]], ["git", "config", "core.hooksPath", "x/../y"], ["run", ["hooks-install"], {}, "scripts"]]);
cli("hooks-path-is-a-file", [["commit", "chore: start"], ["git", "config", "core.hooksPath", "f"], ["file", "f", ""], ["run", ["hooks-install"]]]);
cli("hooks-target-is-a-folder", [["commit", "chore: start"], ["dir", ".git/hooks/pre-push"], ["run", ["hooks-install"]]]);
cli("hooks-pre-commit-is-a-folder", [["commit", "chore: start"], ["dir", ".git/hooks/pre-commit"], ["run", ["hooks-install"]]]);

/* ---- test-batches --------------------------------------------------------- */

const RUNNER = (body: string): Step => ["exec", "node_modules/vitest/vitest.mjs", `import { appendFileSync, writeFileSync } from "node:fs";\nconst args = process.argv.slice(2);\nappendFileSync(process.env.LOG, "vitest " + args.filter((a) => !a.startsWith("--out")).join(" ") + "\\n");\nconst say = (t) => writeFileSync(args.find((a) => a.startsWith("--outputFile.json=")).slice(18), t);\n${body}\n`];
const batch = (name: string, body: string, extra: Record<string, string> = {}, dir?: string) => cli(name, [RUNNER(body), ["file", "src/a.test.ts", ""], ["file", "tests/ü b.test.ts", ""], ["dir", "tests/x.test.ts"], ["run", ["test-batches"], extra, dir]]);
cli("batches-no-src", [["file", "tests/a.test.ts", ""], ["run", ["test-batches"]]]);
cli("batches-src-is-a-file", [["file", "src", ""], ["run", ["test-batches"]]]);
batch("batches-no-report", "process.exit(4);");
batch("batches-bad-report", 'say("{"); process.exit(4);');
batch("batches-nameless", 'say(JSON.stringify({ testResults: [{ status: "failed", message: "boom" }, { name: "rel/x.test.ts", status: "failed" }, { name: null, assertionResults: [{ status: "failed", fullName: null, title: ["t", 1], failureMessages: [null] }] }] })); process.exit(4);', {}, "tests");
batch("batches-sorted", `say(JSON.stringify({ testResults: ["src/b", "src/B", "src/a-1", "src/a_1", "src/a1", "src/ä", "src/Z", "src/10", "src/9", "src/", "tests/é"].map((n) => ({ name: process.cwd() + "/" + n, status: "failed", message: "\\n\\u00a0\\n\\ufeffm\\u2028x " })) })); process.exit(1);`);
batch("batches-hangup", 'process.kill(process.pid, "SIGHUP");');
batch("batches-user-signal", 'process.kill(process.pid, "SIGUSR2");');
batch("batches-no-temp", "process.exit(0);", { TMPDIR: "/nowhere/at/all" });
cli("batches-other-temp", [RUNNER('appendFileSync(process.env.LOG, args.find((a) => a.startsWith("--out")).replace(/batches-[^/]+/, "D") + "\\n");'), ["file", "src/a.test.ts", ""], ["dir", "tmp two"], ["run", ["test-batches"], { TMPDIR: "", TMP: "./tmp two/" }], ["run", ["test-batches"], { TMPDIR: "", TEMP: "tmp two" }]]);

/* ---- gates ---------------------------------------------------------------- */

const shows = 'echo "  NODE_ENV=$NODE_ENV MODE=$MODE DEV=$DEV PROD=$PROD BASE_URL=$BASE_URL VITEST=$VITEST TEST=$TEST" >> "$LOG"';
/** A vitest that is asked in the gates' own process. */
const ASKED = (body: string): Step[] => [["exec", "node_modules/vitest/package.json", '{"type":"module","exports":{"./node":"./node.js"}}'], ["exec", "node_modules/vitest/node.js", body]];
const gates = (npm: string, npx = `${shows}\nexit 0`): Step[] => [...ASKED('export const createVitest = () => { throw new Error("config failed\\nto load"); };'), fake("npm", npm), fake("npx", npx), ["file", "scripts/repo-map-doctor.mjs", 'console.log("repo-map: clean");\n']];
const MARK = ["run \\`npm run build\\`", "before this test"].join(" ");
const reader: Step[] = [["file", "src/contracts.test.ts", `// ${MARK}\n`], ["file", "src/a.ts", "export const a = 1;\n"], ["file", "src/b.ts", "export const b = 1;\n"], ["file", "package.json", '{"type":"module"}'], ["commit", "chore: start"]];
cli("gates-after-vitest-was-asked", [["link-modules"], ...gates(`${shows}\nexit 0`).slice(2), ...reader, ["file", "src/a.ts", "export const a = 2;\n"], ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-vitest-cannot-say", [...gates("exit 0"), ...reader, ["file", "src/a.ts", "export const a = 2;\n"], ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-asked-vitest-speaks", [...gates(`${shows}\nexit 0`).slice(2), ...ASKED(`
export const createVitest = async (mode, options) => {
  console.log("asked " + mode + " " + options.related.map((f) => f.slice(options.root.length)).join(","));
  console.error("a warning");
  process.env.MODE = "of vitest";
  delete process.env.DEV;
  return {
    getRelevantTestSpecifications: async (files) => { process.stdout.write("no newline"); return files.map((f) => ({ moduleId: options.root + "/" + f })); },
    close: async () => console.log("closed"),
  };
};`), ...reader, ["file", "src/a.ts", "export const a = 2;\n"], ["run", ["gates", "--base", "HEAD"], { DEV: "mine" }]]);
cli("gates-build-hangup", [...gates('[ "$2" = build ] && kill -HUP $$\nexit 0'), ...reader, ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-build-not-utf8", [...gates("[ \"$2\" = build ] && { printf 'a\\342\\202'; printf '\\254\\377' >&2; exit 3; }\nexit 0"), ...reader, ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-stale-tie", [...gates("exit 0"), ...reader, ["file", "tsconfig.json", "{}"], ["file", "dist/a.js", ""], ["file", "src/z/a.ts", ""], ["file", "src/Q.ts", ""], ["file", "src/m.ts", ""],
  ...["src/a.ts", "src/b.ts", "src/z/a.ts", "src/Q.ts", "src/m.ts"].map((f): Step => ["mtime", f, 1_700_000_100]), ["mtime", "tsconfig.json", 1_700_000_000], ["mtime", "dist/a.js", 1_700_000_050], ["run", ["gates", "--base", "HEAD"]]]);
cli("gates-base-last", [...gates("exit 0"), ...reader, ["run", ["gates", "--base"]]]);
cli("gates-odd-names", [...gates("exit 0"), ...reader, ["file", "src/a b.ts", ""], ["file", "src/ü.ts", ""], ["file", "src/a.tsx", ""], ["commit", "feat: names"], ["git", "mv", "src/b.ts", "src/c.ts"], ["run", ["gates", "--base", "HEAD~1"]]]);
cli("gates-git-environment", [...gates("exit 0"), ...reader, ["file", "src/a.ts", "2"], ["commit", "feat: a"], ["run", ["gates", "--base", "HEAD~1"], { GIT_DIR: "/nowhere/at/all" }]]);

record.write();
