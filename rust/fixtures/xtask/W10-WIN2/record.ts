// The check of the Windows port, with inputs of its own: what only Windows does to the commands
// (names of the environment, exit codes, shells, program lookup, temporary folders, links, names
// that end in a dot). On Linux most of them are plain runs; the answers of Windows are in
// cases.windows.json.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/xtask/W10-WIN2/record.ts \
//     rust/fixtures/xtask/W10-WIN2/cases.json
//
// In arguments, environment values, git arguments and folders: `<base>` the world, `</base>` it
// with `/`, `<rooted>` that without its drive, `<drive>` the drive (nothing elsewhere), `<PATH>`
// the PATH of a run, `<system>` Windows' System32,
// `<sub>` the folder `sub`, in capitals on Windows. `node-in` puts Node into a folder, which the
// runs after it are started with and find first on PATH. An environment value of `null` takes the name away.
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { runnable, windowsEnv, windowsGit, windowsStderr } from "../windows.ts";

const REPO = process.cwd();
const windows = process.platform === "win32";
const record = recorder("xtask/W10-WIN2/cases");

type Extra = Record<string, string | null>;
type Step =
  | ["file", string, string] | ["exec", string, string] | ["cmd", string, string] | ["dir", string] | ["link-dir", string, string]
  | ["read-only", string, "windows"?] | ["mtime", string, number] | ["commit", string] | ["git", ...string[]] | ["link-modules"] | ["node-in", string]
  | ["look", string] | ["run", string[], Extra?, string?];

const GIT_ENV = {
  GIT_AUTHOR_NAME: "fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_AUTHOR_DATE: "2026-11-04T00:00:00Z",
  GIT_COMMITTER_NAME: "fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid", GIT_COMMITTER_DATE: "2026-11-04T00:00:00Z",
};
const SCRIPTS: Record<string, string> = {
  "check-publish-lock": "scripts/ci/check-publish-lock.mjs",
  "audit-gate": "scripts/ci/audit-gate.mjs", "verify-installed-shrinkwrap": "scripts/release/verify-installed-shrinkwrap.mjs",
  "test-integrity": "scripts/ci/check-test-integrity.mjs", "fix-guarded": "scripts/ci/check-fix-guarded.mjs", gates: "scripts/ci/gates.mjs",
  "hooks-install": "scripts/install-git-hooks.mjs", "test-batches": "scripts/run-vitest-batches.mjs", "repo-map": "scripts/repo-map-doctor.mjs",
};

function play(steps: Step[]) {
  // The long names: a short one (`RUNNER~1`) would be the machine's.
  const base = realpathSync.native(mkdtempSync(join(tmpdir(), "gate-")));
  const [root, bin] = [join(base, "repo"), join(base, "bin")];
  for (const dir of [root, bin, join(base, "tmp")]) mkdirSync(dir);
  cpSync(join(REPO, "scripts"), join(root, "scripts"), { recursive: true });
  const PATH = [bin, dirname(process.execPath), process.env["PATH"]].join(delimiter);
  const env: Record<string, string> = { PATH, HOME: base, TMPDIR: join(base, "tmp"), LOG: join(base, "calls.log"), ...GIT_ENV, ...windowsEnv(base) };
  const drive = windows ? base.slice(0, 2) : "";
  const slashed = base.replaceAll("\\", "/");
  const system = windows ? join(process.env["SystemRoot"]!, "System32") : "<system>";
  const fill = (s: string) => s.replaceAll("<PATH>", PATH).replaceAll("</base>", slashed).replaceAll("<rooted>", slashed.slice(drive.length)).replaceAll("<base>", base).replaceAll("<drive>", drive).replaceAll("<system>", system).replaceAll("<sub>", windows ? "SUB" : "sub");
  const mask = (s: string) => {
    let said = s.replaceAll(join(base, "tmp"), "<tmp>").replaceAll(root, "<root>").replaceAll(base, "<base>");
    // The hooks lie elsewhere in the port.
    said = said.replaceAll("<root>/scripts/git-hooks", "<root>/rust/xtask/git-hooks").replaceAll("<root>\\scripts\\git-hooks", "<root>\\rust\\xtask\\git-hooks");
    if (windows) said = said.replaceAll(slashed, "</base>").replaceAll(base.slice(2), "<rooted>").replaceAll(slashed.slice(2), "</rooted>").replaceAll(`${drive}pkg`, "<drive>pkg").replaceAll(system, "<system>");
    // `XXXXXX` is what Node shows of a folder it could not make.
    said = said.replace(windows ? /(strada-vitest-batches-|fix-guarded-)(?!XXXXXX\b)\w+/g : /(strada-vitest-batches-|fix-guarded-)\w+/g, "$1<fresh>");
    return said.replace(/\b\d+s\b/g, "<n>s").replace(/ +<n>s/g, " <n>s");
  };
  const git = (args: string[]) => {
    const r = spawnSync("git", args.map(fill), { cwd: root, env, encoding: "utf8" });
    if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
  };
  const at = (rel: string) => rel.startsWith("bin/") || rel.startsWith("base/") ? join(base, rel.replace(/^base\//, "")) : join(root, rel.replace(/^HOOKS\//, "scripts/git-hooks/"));
  const tracked: string[] = [];
  let node = process.execPath;
  const seen: unknown[] = [];
  for (const step of steps) {
    const rel = String(step[1]);
    const file = at(rel);
    switch (step[0]) {
      case "file":
      case "exec":
      case "cmd":
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, step[2]);
        if (step[0] === "file") tracked.push(rel);
        else chmodSync(file, 0o755);
        if (step[0] === "exec" && rel.startsWith("bin/")) runnable(file, step[2]);
        break;
      case "dir": mkdirSync(file, { recursive: true }); break;
      case "link-dir": symlinkSync(at(step[2]), file, "junction"); break;
      case "read-only": if (windows || step[2] === undefined) chmodSync(file, 0o444); break;
      case "mtime": utimesSync(file, step[2], step[2]); break;
      case "git": git(step.slice(1) as string[]); break;
      case "link-modules": symlinkSync(join(REPO, "node_modules"), join(root, "node_modules"), "junction"); break;
      case "node-in":
        mkdirSync(file, { recursive: true });
        node = join(file, windows ? "node.exe" : "node");
        if (windows) copyFileSync(process.execPath, node);
        else symlinkSync(process.execPath, node);
        env["PATH"] = [file, PATH].join(delimiter);
        break;
      case "commit":
        if (!existsSync(join(root, ".git"))) {
          git(["init", "-q", "-b", "main"]);
          windowsGit((...args) => git(args));
        }
        for (const path of tracked.splice(0)) git(["add", "-A", "--", path]);
        git(["commit", "-q", "--allow-empty", "-m", rel]);
        break;
      case "look": {
        const found = existsSync(file) ? statSync(file) : undefined;
        seen.push(found === undefined ? "nothing" : found.isDirectory() ? readdirSync(file).sort() : (found.mode & 0o200) !== 0 ? "file" : "read-only file");
        break;
      }
      default: {
        const [, args, extra, dir] = step as ["run", string[], Extra?, string?];
        const own: Record<string, string> = { ...env };
        for (const [name, value] of Object.entries(extra ?? {})) {
          for (const held of Object.keys(own)) if (windows ? held.toUpperCase() === name.toUpperCase() : held === name) delete own[held];
          if (value !== null) own[name] = fill(value);
        }
        const run = spawnSync(node, [join(root, SCRIPTS[args[0]!]!), ...args.slice(1).map(fill)], { cwd: join(root, fill(dir ?? ".")), env: own, encoding: "utf8" });
        if (run.error) throw run.error;
        run.stderr = windowsStderr(run.stderr);
        const calls = existsSync(env["LOG"]!) ? readFileSync(env["LOG"]!, "utf8") : "";
        rmSync(env["LOG"]!, { force: true });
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

/* ---- hooks-install -------------------------------------------------------- */

const hooks = (extra?: Extra): Step => ["run", ["hooks-install"], extra];
cli("hooks-ci-in-another-case", [["commit", "chore: start"], hooks({ ci: "1" }), ["look", ".git/hooks/pre-push"]]);
cli("hooks-ci-empty", [["commit", "chore: start"], hooks({ CI: "" }), ["look", ".git/hooks/pre-push"]]);
cli("hooks-source-read-only", [["commit", "chore: start"], ["read-only", "HOOKS/pre-commit"], ["read-only", "HOOKS/pre-push"], hooks(), ["look", ".git/hooks/pre-commit"], ["look", ".git/hooks/pre-push"], hooks()]);
cli("hooks-target-read-only", [["commit", "chore: start"], ["exec", ".git/hooks/pre-commit", "mine"], ["read-only", ".git/hooks/pre-commit", "windows"], hooks(), ["look", ".git/hooks/pre-commit"]]);
cli("hooks-path-with-slashes", [["commit", "chore: start"], ["git", "config", "core.hooksPath", "</base>/my hooks/./x"], hooks(), ["look", "base/my hooks/x"]]);
cli("hooks-path-rooted", [["commit", "chore: start"], ["git", "config", "core.hooksPath", "<rooted>/mine"], hooks(), ["look", "base/mine"]]);
cli("hooks-path-under-a-file", [["commit", "chore: start"], ["exec", "base/f", ""], ["git", "config", "core.hooksPath", "</base>/f/a/b"], hooks(), ["git", "config", "core.hooksPath", "<rooted>/f"], hooks()]);
cli("hooks-git-in-the-folder", [["commit", "chore: start"], ["exec", "git.exe", ""], hooks(), ["look", ".git/hooks/pre-push"]]);

/* ---- test-batches --------------------------------------------------------- */

const RUNNER = (body: string): Step => ["exec", "node_modules/vitest/vitest.mjs", `import { appendFileSync, writeFileSync } from "node:fs";
const args = process.argv.slice(2);
const say = (t) => appendFileSync(process.env.LOG, t + "\\n");
const report = args.find((a) => a.startsWith("--outputFile.json="))?.slice(18);
say("vitest " + args.filter((a) => !a.startsWith("--out")).join(" "));
${body}
`];
const batches = (name: string, body: string, runs: Step[], more: Step[] = []) => cli(name, [RUNNER(body), ["file", "src/a.test.ts", ""], ...more, ...runs]);
const batch = (extra?: Extra, ...args: string[]): Step => ["run", ["test-batches", ...args], extra];
batches("batches-exit-over-a-byte", "process.exit(300);", [batch(), batch({}, "one")]);
batches("batches-exit-below-zero", "process.exit(-5);", [batch(), batch({}, "one")]);
batches("batches-crash-code", "process.exit(process.platform === 'win32' ? -1073741819 : 7);", [batch(), batch({}, "one")]);
const options = 'say(Object.keys(process.env).filter((k) => /^node_options$/i.test(k)).sort().map((k) => k + "=" + process.env[k]).join(" | "));';
batches("batches-node-options-in-another-case", options, [batch({ node_options: "--no-deprecation" }, "one"), batch({ Node_Options: "--max-old-space-size=300" }, "one"), batch({ NODE_OPTIONS: "" }, "one")]);
const where = 'say(report.replace(/batches-\\w+/, "batches-F"));';
const other: Step[] = [["dir", "base/other"], ["dir", "rel dir"], ["exec", "base/f", ""]];
batches("batches-temp-slash-at-the-end", where, [batch({ TEMP: "<base>\\other\\" }), batch({ TEMP: "</base>/other/" }), batch({ TEMP: "<base>\\other\\\\" }), batch({ TEMP: "<rooted>/other" })], other);
batches("batches-temp-empty", where, [batch({ TEMP: "", TMP: "<base>\\other" }), batch({ TEMP: "", tmp: "<base>\\other" }), batch({ temp: "<base>\\other", TMP: "<base>\\tmp" })], other);
batches("batches-temp-relative", where, [batch({ TEMP: "rel dir" }), batch({ TEMP: ".\\rel dir\\" }), ["look", "rel dir"]], other);
batches("batches-temp-gone", where, [batch({ TEMP: "<base>\\gone" }), batch({ TEMP: "gone/too" }), batch({ TEMP: "<base>\\f" })], other);
batches("batches-report-names", `const here = process.cwd();
const names = process.platform === "win32"
  ? [here.toUpperCase() + "\\\\SRC\\\\A.test.ts", here.replaceAll("\\\\", "/") + "/src/b.test.ts", here.slice(2) + "\\\\src\\\\c.test.ts", "Z:\\\\other\\\\d.test.ts", "src/e.test.ts", here]
  : [here + "/src/b.test.ts"];
writeFileSync(report, JSON.stringify({ testResults: names.map((name) => ({ name, status: "failed", message: "m" })) }));
process.exit(1);`, [batch()]);
batches("batches-through-a-link", "", [batch()], [["exec", "base/out/far.test.ts", ""], ["link-dir", "src/linked", "base/out"], ["file", "src/B.test.ts", ""], ["file", "src/_.test.ts", ""], ["file", "src/é.test.ts", ""]]);

/* ---- verify-installed-shrinkwrap ------------------------------------------ */

const pinned = (...names: string[]) => JSON.stringify({ packages: Object.fromEntries(names.map((n) => [n, { version: "1" }])) });
const one = '{"version":"1"}';
const shrink = (...args: string[]): Step => ["run", ["verify-installed-shrinkwrap", ...args]];
const deep = Array.from({ length: 12 }, (_, i) => `node_modules/a-package-with-a-long-name-${i}`).join("/");
cli("shrink-dots-and-spaces", [["file", "pkg/npm-shrinkwrap.json", pinned("a")], ["file", "pkg/a/package.json", one], shrink("pkg."), shrink("pkg "), shrink("pkg/./"), shrink(".\\pkg"), shrink("nul")]);
cli("shrink-locations", [["file", "pkg/npm-shrinkwrap.json", pinned("a", "a.", "a ", "./a", "A/../a", "nul", "aux", "a:b", "a?")], ["file", "pkg/a/package.json", one], shrink("pkg")]);
cli("shrink-long-path", [["exec", "pkg/npm-shrinkwrap.json", pinned(deep)], ["exec", `pkg/${deep}/package.json`, one], shrink("pkg"), shrink("<base>/repo/pkg")]);
cli("shrink-drive-and-root", [["file", "pkg/npm-shrinkwrap.json", pinned("b")], shrink("<drive>pkg"), shrink("<rooted>/repo/pkg"), shrink("<rooted>/repo/gone"), shrink("</base>/gone/")]);

/* ---- test-integrity ------------------------------------------------------- */

const T = 'it("a", () => {\n  expect(1).toBe(1);\n});\n';
const bent: Step[] = [["file", "src/a.test.ts", T], ["commit", "chore: start"], ["file", "src/a.test.ts", "\n"], ["commit", "test: bend"]];
const check = (extra?: Extra, dir?: string): Step => ["run", ["test-integrity", "--base", "HEAD~1"], extra, dir];
cli("integrity-git-in-the-folder", [...bent, ["exec", "git.exe", ""], ["dir", "src/x"], check(), check({}, "src/x"), check({ NoDefaultCurrentDirectoryInExePath: "1" })]);
cli("integrity-git-com-on-path", [...bent, ["exec", "bin/git.com", ""], check()]);
cli("integrity-quoted-path", [...bent, ["exec", "base/q;r/git.exe", ""], check({ PATH: '"<base>/q;r";<PATH>' })]);
cli("integrity-relative-path", [...bent, ["exec", "src/git.exe", ""], check({ PATH: "src;<PATH>" }), check({ PATH: ";;<PATH>" })]);
cli("integrity-git-is-a-folder", [...bent, ["dir", "bin/git.exe"], check()]);

/* ---- audit-gate ----------------------------------------------------------- */

const ID = "GHSA-aaaa-bbbb-cccc";
const exception = (project: string) => ({ project, advisory: ID, nodes: ["n"], reason: "the line this package bundles is the one it was fixed in", expires: "2099-01-01" });
const report = { vulnerabilities: { p: { via: [{ url: `https://github.com/advisories/${ID}`, title: "t", severity: "high" }], nodes: ["n"] } } };
const npm = fake("npm", `cat <<'EOF'\n${JSON.stringify(report)}\nEOF\nexit 1`);
const audit = (extra?: Extra, dir?: string): Step => ["run", ["audit-gate"], extra, dir];
const exceptions: Step = ["file", "scripts/ci/audit-exceptions.json", JSON.stringify([exception("sub")])];
cli("audit-through-a-link", [exceptions, npm, ["dir", "sub"], ["link-dir", "other", "sub"], ["link-dir", "base/outside", "sub"], audit({}, "sub"), audit({}, "other"), audit({}, "../outside")]);
cli("audit-folder-in-another-case", [exceptions, npm, ["dir", "sub"], audit({}, "<sub>")]);
cli("audit-shell-gone", [exceptions, npm, audit({ ComSpec: "C:\\nowhere\\cmd.exe" })]);
cli("audit-shell-not-cmd", [exceptions, npm, audit({ ComSpec: "<system>\\where.exe" })]);
cli("audit-shell-named-otherwise", [exceptions, npm, audit({ ComSpec: "" }), audit({ ComSpec: null }), audit({ comspec: "cmd" }), audit({ COMSPEC: "<system>\\CMD.EXE" })]);

/* ---- gates ---------------------------------------------------------------- */

const MARK = ["run \\`npm run build\\`", "before this test"].join(" ");
const world: Step[] = [fake("npm", "exit 0"), fake("npx", "exit 0"), ["file", "scripts/repo-map-doctor.mjs", 'console.log("repo-map: clean");\n'], ["file", "src/b.ts", "1\n"], ["commit", "chore: start"]];
const reader: Step[] = [["file", "src/contracts.test.ts", `// ${MARK}\n`], ["commit", "chore: a reader"]];
const gates = (args: string[] = ["--base", "HEAD"], extra?: Extra): Step => ["run", ["gates", ...args], extra];
cli("gates-build-exit-below-zero", [...world, ...reader, ["cmd", "bin/npm.cmd", "@if \"%2\"==\"build\" exit /b -5\r\n@exit /b 0\r\n"], gates()]);
cli("gates-build-crash-code", [...world, ...reader, ["cmd", "bin/npm.cmd", "@echo to stdout\r\n@echo to stderr>&2\r\n@exit /b -1073741819\r\n"], gates()]);
cli("gates-shell-gone", [...world, ...reader, gates(undefined, { ComSpec: "C:\\nowhere\\cmd.exe" })]);
cli("gates-shell-not-cmd", [...world, ...reader, gates(undefined, { ComSpec: "<system>\\where.exe" })]);
cli("gates-node-in-a-folder-with-a-space", [...world, ["node-in", "base/my tools"], gates(), gates(["--base"])]);
// What `cmd` makes of the line: the program `my`, handed the rest.
const my = (code: number): Step => ["cmd", "base/my.cmd", `@echo my %*>>"%LOG%"\r\n@exit /b ${code}\r\n`];
cli("gates-node-cut-at-the-space", [...world, ["node-in", "base/my tools"], my(0), gates(), my(3), gates()]);
cli("gates-build-variable-in-another-case", [...world, ...reader, fake("npm", 'echo "  $STRADA_ALLOW_PORTAL_BUILD_FAILURE" >> "$LOG"'), gates(undefined, { strada_allow_portal_build_failure: "0" })]);
cli("gates-names-the-shell-reads", [...world, ...["a&b", "a^b", "(x) y", "%OS%", "a;b", "a,b=c", "!x!"].map((n): Step => ["file", `src/${n}.ts`, "1\n"]), ["commit", "feat: names"], gates(["--base", "HEAD~1"])]);
cli("gates-base-the-shell-reads", [...world, ["commit", "chore: tip"], gates(["--base", "HEAD & echo of the shell"]), gates(["--base", "HEAD^"]), gates(["--base", ""])]);
cli("gates-git-in-the-folder", [...world, ["file", "src/c.ts", "1\n"], ["commit", "feat: c"], ["exec", "git.exe", ""], gates(["--base", "HEAD~1"]), gates(["--base", "HEAD~1"], { NoDefaultCurrentDirectoryInExePath: "1" })]);
const same = ["src/a_.ts", "src/ab.ts", "src/aC.ts", "src/a-.ts", "src/é.ts", "src/10.ts", "src/9.ts"];
cli("gates-first-of-equals", [...world, ...reader, ["exec", "dist/a.js", ""], ...same.map((f): Step => ["exec", f, ""]), ["mtime", "src/b.ts", 1_700_000_000], ...same.map((f): Step => ["mtime", f, 1_700_000_100]), ["mtime", "dist/a.js", 1_700_000_050], gates(),
  ["mtime", "src/10.ts", 1_700_000_000], ["mtime", "src/9.ts", 1_700_000_000], ["mtime", "src/a-.ts", 1_700_000_000], gates()]);
cli("gates-behind-a-link", [...world, ["exec", "base/out/far.test.ts", `// ${MARK}\n`], ["link-dir", "src/linked", "base/out"], gates()]);

/* ---- fix-guarded ---------------------------------------------------------- */

const VITEST = `import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, lstatSync, readFileSync, readlinkSync } from "node:fs";
// A junction needs no right that a symbolic link does.
const kind = process.platform !== "win32" ? "link" : execFileSync("cmd.exe", ["/d", "/c", "dir", "/AL"], { encoding: "utf8" }).includes("<JUNCTION>") ? "junction" : "symbolic link";
appendFileSync(process.env.LOG, "vitest " + process.argv.slice(2).join(" ") + " | " + kind + " " + lstatSync("node_modules").isSymbolicLink() + " " + readlinkSync("node_modules") + " | " + JSON.stringify(readFileSync("src/a.sh", "utf8")) + "\\n");
process.exit(existsSync("src/red") ? 1 : 0);
`;
const fix: Step[] = [["exec", "node_modules/vitest/vitest.mjs", VITEST], ["file", ".gitignore", "node_modules\n"], ["file", "src/a.sh", "1\n"], ["commit", "chore: start"], ["file", "src/a.sh", "2\n"], ["file", "src/a.test.ts", "1"], ["commit", "fix: two"]];
const guard = (extra?: Extra): Step => ["run", ["fix-guarded", "--base", "HEAD~1"], extra];
cli("guard-link-of-the-worktree", [...fix, guard(), ["look", "node_modules/vitest"], ["look", "base/tmp"], ["look", ".git/worktrees"]]);
cli("guard-temp", [...fix, ["dir", "base/other dir"], guard({ TEMP: "</base>/other dir/" }), ["look", "base/other dir"], guard({ TEMP: "<base>\\gone", TMPDIR: "</base>/gone" }), guard({ TEMP: "", TMP: "<base>\\gone" })]);
cli("guard-relative-temp", [...fix, ["dir", "rel"], guard({ TEMP: "rel" }), ["look", "rel"]]);

/* ---- repo-map ------------------------------------------------------------- */

const card = (...entrypoints: string[]) => `version: 1\nnodes:\n  a:\n    purpose: "holds the a of the map"\n    entrypoints: [${entrypoints.map((e) => JSON.stringify(e)).join(", ")}]\n    depends_on: []\n    read_when: ["a word"]\n    skip_when: ["another -> a"]\n    contracts: ["c", "c.", "C "]\n`;
cli("map-names", [["link-modules"], ["file", "src/a/index.ts", "export {};\n"], ["file", "docs/contracts/c.md", ""],
  ["file", "docs/architecture/repo_map.yaml", card("src/a/index.ts", "src/a/index.ts.", "src/a/index.ts ", "src/a/index.ts/", "src/a/./index.ts", "src/a/nul", "src/a/index.ts::$DATA")],
  ["run", ["repo-map", "--root", "<base>/repo"]]]);

/* ---- check-publish-lock ---------------------------------------------------- */

const PACKAGE: Step = ["exec", "package.json", '{"name":"n","version":"1","overrides":{"p":"2"}}'];
const lock: Step = ["run", ["check-publish-lock"]];
cli("lock-is-a-folder", [PACKAGE, ["dir", "npm-shrinkwrap.json"], lock]);
cli("lock-links-to-nothing", [PACKAGE, ["link-dir", "npm-shrinkwrap.json", "gone"], lock]);

record.write();
