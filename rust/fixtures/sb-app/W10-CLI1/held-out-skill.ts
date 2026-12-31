// Held-out inputs of `strada skill`: pins where they really are, odd configurations, manifests and registries.
import type { Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
type More = Omit<Setup, "argv">;
const words = (line: string): string[] => line.split(" ").filter(Boolean);
const skill = (name: string, more = "", body = "Body.\n"): string => `---\nname: ${name}\nversion: 1.2.0\ndescription: The ${name} skill\n${more}---\n${body}`;

/** A `git` whose clone, pull and rev-parse answer from files of the checkout and words of the URL. */
const GIT = `#!/bin/sh
printf '%s\\n' "$* [$GIT_ALLOW_PROTOCOL] [$GIT_CEILING_DIRECTORIES]" >> "$HOME/git.log"
if [ "$1" = "--version" ]; then [ -f "$HOME/nogit" ] && exit 3; echo "git version 2"; exit 0; fi
if [ "$1" = "clone" ]; then
  for last in "$@"; do :; done
  mkdir -p "$last"
  case "$*" in
    *quiet*) exit 1 ;;
    *aloud*) echo "said on the output"; exit 2 ;;
    *folder*) mkdir "$last/SKILL.md"; exit 0 ;;
    *shaless*) echo x > "$last/SKILL.md"; exit 0 ;;
  esac
  printf -- '---\\nname: cloned\\nversion: 0.1.0\\ndescription: Cloned\\n---\\nbody\\n' > "$last/SKILL.md"
  echo 1111111111111111111111111111111111111111 > "$last/.sha"
  exit 0
fi
dir="$2"
if [ "$3" = "rev-parse" ]; then [ -f "$dir/.sha" ] || exit 128; cat "$dir/.sha"; exit 0; fi
if [ "$3" = "pull" ]; then
  [ -f "$dir/.out" ] && cat "$dir/.out"
  [ -f "$dir/.err" ] && cat "$dir/.err" >&2
  [ -f "$dir/.next" ] && mv "$dir/.next" "$dir/.sha"
  [ -f "$dir/.fail" ] && exit 1
  exit 0
fi
exit 2
`;
const OLD = "1".repeat(40);
const NEW = "2".repeat(40);
const PIN = ".strada-skill-pin.json";
const at = (name: string, files: Record<string, string>): Record<string, string> =>
  Object.fromEntries(Object.entries(files).map(([file, content]) => [`.strada/skills/${name}/${file}`, content]));
const one = (name: string, more = "", body?: string): Record<string, string> => at(name, { "SKILL.md": skill(name, more, body) });
const settings = (value: unknown): Record<string, string> => ({ ".strada/skills.json": typeof value === "string" ? value : JSON.stringify(value) });

export function skillHeldOut(add: Add): void {
  const cli = (name: string, line: string | string[], more: More = {}): void =>
    add(name, { argv: ["skill", ...(typeof line === "string" ? words(line) : line)], programs: { "bin/git": GIT }, shows: [".strada/skills.json", "git.log"], ...more });

  for (const args of [["help"], ["help", "nosuch"], ["instal", "x"], ["un"], ["able", "x"], ["list", "--jsno"], ["list", "--json", "x"], ["info", "--json", "a"], ["trust", "--projct=x", "a"],
    ["trust", "a", "--project"], ["update", "--all"], ["update", "--help", "x"], ["search", "-v"], ["--project", "x"], ["remove", "--", "-x"], ["install", "--", "--upload-pack=x"]]) {
    cli(`argv ${JSON.stringify(args)}`, args);
  }
  cli("terminal of 95", "trust --help", { columns: 95 });
  cli("terminal of 130", "--help", { columns: 130 });

  // Updating a checkout that has the pin the program writes.
  const pin = (sha: unknown, more: object = {}): string => JSON.stringify({ pinnedSha: sha, pinnedAtIso: "2026-01-01T00:00:00.000Z", ...more });
  const updates: Array<[string, Record<string, string>]> = [
    ["moved", { ".sha": `${OLD}\n`, ".next": `${NEW}\n`, [PIN]: pin(OLD), ".out": "Fast-forward\n" }], ["still", { ".sha": OLD, [PIN]: pin(OLD), ".out": "Already up to date.\n" }],
    ["still at another", { ".sha": OLD, [PIN]: pin(NEW), ".out": "Already up to date" }], ["a short pin", { ".sha": OLD, [PIN]: pin("ab") }], ["an empty pin", { ".sha": OLD, [PIN]: pin("") }],
    ["a number for a pin", { ".sha": OLD, [PIN]: pin(5) }], ["a broken pin", { ".sha": OLD, [PIN]: "{" }], ["a null pin", { ".sha": OLD, [PIN]: "null" }], ["a wide pin", { ".sha": "é😀é😀é😀é😀\n", [PIN]: pin("漢字漢字漢字漢字漢字") }],
    ["fails on the output", { ".sha": OLD, ".fail": "1", ".out": " said \n" }], ["fails on both", { ".sha": OLD, ".fail": "1", ".out": "out", ".err": "err\n\n" }], ["fails in silence", { ".sha": OLD, ".fail": "1" }],
    ["blank error", { ".sha": OLD, ".fail": "1", ".out": "out", ".err": "\n" }], ["an empty commit", { ".sha": " \n", [PIN]: pin(OLD) }], ["the words inside", { ".sha": OLD, ".out": "x\nAlready up to dates\n" }],
    ["gone after", { ".sha": OLD, ".next": "\n", [PIN]: pin(OLD) }], ["a folder for a pin", { ".sha": OLD, [`${PIN}/x`]: "" }],
  ];
  for (const [name, files] of updates) {
    cli(`update: ${name}`, "update alpha", { files: { ...one("alpha"), ...at("alpha", files) }, shows: ["git.log", `.strada/skills/alpha/${PIN}`] });
  }
  cli("update: a folder that is no skill", "update bare", { files: at("bare", { ".sha": OLD }), shows: ["git.log", `.strada/skills/bare/${PIN}`] });
  cli("update: a file", "update plain", { files: at("..", { "skills/plain": "x" }) });
  cli("update: a link", "update linked", { files: { ...one("alpha"), ...at("alpha", { ".sha": OLD }), ".strada/skills/linked": "-> <home>/.strada/skills/alpha" } });
  cli("update: an empty name", ["update", ""], { files: { ...one("alpha"), ...at("alpha", { ".sha": OLD }) } });
  cli("update: all, under other names", "update", { files: { ".strada/skills/dir-a/SKILL.md": skill("name a"), ".strada/skills/dir-a/.sha": OLD, ...one("b"), ".strada/skills/c/SKILL.md": "no", ".strada/skills/c/.sha": OLD } });
  cli("update: git that fails", "update alpha", { files: { ...one("alpha"), nogit: "" } });
  cli("update: git that fails, a bad name", "update ..", { files: { nogit: "" } });

  for (const [name, url] of [
    ["quiet", "https://example.invalid/quiet"], ["aloud", "https://example.invalid/aloud"], ["a folder for its text", "https://example.invalid/folder"], ["no commit", "https://example.invalid/shaless"],
    ["upper case scheme", "HTTPS://EXAMPLE.invalid/Me/Repo.git"], [".git alone", "https://example.invalid/.git"], [".git twice", "https://example.invalid/x.git.git"], ["a query", "https://example.invalid/x.git?ref=1"],
    ["blanks around", "  https://example.invalid/x  "], ["http", "http://example.invalid/x"], ["file", "file:///x/y"], ["git", "git@example.invalid:me/repo.git"], ["no host", "https://"], ["empty", ""],
    ["a bad host", "https://exa mple/x"], ["a bad port", "https://example.invalid:99999/x"], ["one slash", "https:/example.invalid/x"], ["backslashes", "https:\\\\example.invalid\\x"], ["three dots", "https://example.invalid/..."],
    ["an option", "--upload-pack=x"], ["over a file", "https://example.invalid/plain"], ["a line break", "https://example.invalid/a\nb.git\n"], ["proto", "https://example.invalid/__proto__"], ["ctor", "https://example.invalid/constructor"],
  ]) {
    cli(`install: ${name}`, url!.startsWith("--") ? ["install", "--", url!] : ["install", url!], {
      files: { ".strada/skills/plain": "text" }, shows: [".strada/skills.json", "git.log", `.strada/skills/shaless/${PIN}`, ".strada/skills/plain", ".strada/skills/x/SKILL.md", ".strada/skills/quiet", ".strada/skills/folder"],
    });
  }
  cli("install: over what was configured", "install https://example.invalid/x", { files: settings({ note: 1, entries: { x: { enabled: false, env: { A: "b" } }, "2": {}, "1": { enabled: 0 }, y: 5 }, unreadable: "z" }) });
  cli("install: git that fails", "install https://example.invalid/x", { files: { nogit: "" } });
  cli("install: over settings that are a text", "install https://example.invalid/x", { files: settings('"x"'), shows: [".strada/skills.json", ".strada/skills/x/SKILL.md"] });

  // Settings in shapes nobody wrote on purpose.
  const shapes: Array<[string, unknown]> = [
    ["a list of entries", { entries: ["a", { enabled: false }, null] }], ["entries a text", { entries: "alpha", x: 1 }], ["no entries", { a: 1 }], ["a list", [1]], ["zero", "0"], ["null", "null"],
    ["empty", ""], ["enabled a text", { entries: { alpha: { enabled: "no" } } }], ["an entry of null", { entries: { alpha: null, beta: { enabled: false } } }], ["an entry that is a list", { entries: { alpha: [1] } }],
    ["more members", { z: { a: [] }, entries: { alpha: { env: {}, enabled: false, "1": 2 }, "10": {}, "9": { enabled: false } }, a: 1.50 }], ["comments", '{ /* x */ "entries": {} }'], ["a cut file", '{"entries":{"alpha":{"enabled":false'],
    ["repeated", '{"entries":{"alpha":{"enabled":true},"alpha":{"enabled":false}}}'], ["proto", '{"entries":{"__proto__":{"enabled":false},"alpha":{"enabled":true}}}'], ["a byte order mark", "\ufeff{\"entries\":{\"alpha\":{\"enabled\":false}}}"],
  ];
  for (const [name, value] of shapes) {
    for (const line of ["list", "info alpha", "disable alpha", "remove alpha"]) {
      cli(`settings ${name}: ${line}`, line, { files: { ...one("alpha"), ...settings(value) }, shows: [".strada/skills.json", ".strada/skills/alpha/SKILL.md"] });
    }
  }
  for (const name of ["constructor", "toString", "__proto__", "hasOwnProperty", "1", "length"]) {
    for (const verb of ["remove", "enable", "disable", "info"]) {
      cli(`${verb} ${name}`, [verb, name], { files: one(name) });
      cli(`${verb} ${name}, configured`, [verb, name], { files: { ...one(name), ...settings({ entries: { [name]: { enabled: false }, z: {} } }) } });
    }
    cli(`remove ${name} over a list`, ["remove", name], { files: { ...one(name), ...settings({ entries: [{ enabled: false }, { enabled: false }] }) } });
  }

  // Manifests.
  const manifests: Array<[string, string]> = [
    ["numbers", skill("alpha").replace("1.2.0", "1.0")], ["a big version", skill("alpha").replace("1.2.0", "123456789012345678901234567890")], ["a quoted name", skill("alpha").replace("name: alpha", 'name: "alpha"')],
    ["windows lines", skill("alpha", "author: Me\nrequires:\n  bins: [\"sh\"]\n", "One\nTwo\n").replaceAll("\n", "\r\n")], ["no body", skill("alpha", "", "")], ["a body of fences", skill("alpha", "", "---\na: b\n---\n x \n\n")],
    ["numbers for texts", skill("alpha", "author: 5\nhomepage: true\n")], ["empty texts", skill("alpha", 'author: ""\nhomepage: ""\ncapabilities: []\nrequires:\n  bins: []\n')], ["a list for requirements", skill("alpha", "requires: [a, b]\n")],
    ["true and a text", skill("alpha", 'requires:\n  bins: true\n  env: ""\n  config: "a"\n  skills: 1.50\n')], ["bare words", skill("alpha", 'capabilities: [a, "b,c", , 3]\nrequires:\n  env: [HOME, NOPE , ""]\n  skills: [alpha, x]\n  config: [a.b]\n')],
    ["other requirements", skill("alpha", "requires:\n  os: linux\n  bins: [ls]\n")], ["a gate that passes", skill("alpha", "requires:\n  bins: [sh]\n  env: [HOME]\n")], ["proto", skill("alpha", "__proto__: 5\nrequires:\n  __proto__: [a]\n  constructor: x\n")],
    ["needs itself", skill("alpha", "requires:\n  skills: [alpha]\n")], ["needs a number", skill("alpha", "requires:\n  skills: 5\n")], ["needs nothing", skill("alpha", "requires:\n  skills: \n  bins: [ls]\n")],
    ["a wide name", skill("漢字😀 a very wide name indeed")], ["a blank version", skill("alpha").replace("1.2.0", '" "')], ["a text cut in its column", skill("alpha").replace("1.2.0", "1.2.3-beta.45678")],
  ];
  for (const [name, manifest] of manifests) {
    const files = { ".strada/skills/alpha/SKILL.md": manifest };
    cli(`manifest ${name}: list`, "list", { files });
    cli(`manifest ${name}: list --json`, "list --json", { files });
    cli(`manifest ${name}: info`, ["info", name === "a wide name" ? "漢字😀 a very wide name indeed" : "alpha"], { files });
    cli(`manifest ${name}: remove`, "remove alpha", { files, shows: [".strada/skills.json", ".strada/skills/alpha/SKILL.md"] });
  }
  cli("remove by the folder, not the name", "remove dir", { files: { ".strada/skills/dir/SKILL.md": skill("name"), ".strada/skills/user/SKILL.md": skill("user", "requires:\n  skills: [name]\n") }, shows: [".strada/skills/dir/SKILL.md"] });
  cli("remove a folder that is empty", "remove dir", { files: { ".strada/skills/dir": "dir" }, shows: [".strada/skills/dir"] });
  cli("remove a link", "remove linked", { files: { ...one("alpha"), ".strada/skills/linked": "-> <home>/.strada/skills/alpha" }, shows: [".strada/skills/alpha/SKILL.md", ".strada/skills/linked/SKILL.md"] });
  cli("a skill of ours over a bundled one", "list", { files: one("hello-world") });

  // The registry.
  const registry = (body: unknown, status = 200): Setup["registry"] => ({ status, statusText: "S", body: typeof body === "string" ? body : JSON.stringify(body) });
  const entry = { version: "1", description: "d", repo: "r", tags: ["t"] };
  const search = (name: string, skills: unknown, query = "a", more: More = {}): void =>
    cli(`search: ${name}`, ["search", query], { registry: registry({ version: 1, skills }), shows: [".strada/skill-registry.json"], ...more });
  search("odd members", { a: { version: null, description: "a", repo: { x: 1 }, tags: [1, null, ["b", 2], {}] } });
  search("odd members, by their name", { "2": entry, a: { ...entry, version: [1, 2], repo: 5 }, "1a": { ...entry, tags: ["", "x, y"] } });
  search("a tag that is a number", { b: { ...entry, tags: [5] } });
  search("tags an object", { a: { ...entry, tags: {} } });
  search("tags with a length", { a: { ...entry, tags: { length: 2 } } });
  search("tags null", { a: { ...entry, tags: null } });
  search("a null entry", { a: null });
  search("a text entry", { a: "abc" });
  search("a number for a description", { a: { ...entry, description: 5 } });
  search("skills a list", [entry, { ...entry, description: "a" }], "0");
  search("skills a text", "ab", "a");
  search("skills a number", 5);
  search("letters that change", { İX: entry, STRASSE: entry, ΣΑΣ: entry }, "i̇x");
  search("a last sigma", { ΣΑΣ: entry }, "σας");
  search("proto", {}, "x", { registry: registry('{"version":1,"skills":{"__proto__":{"version":"1","description":"x","repo":"r","tags":[]},"constructor":{"version":"1","description":"x","repo":"r","tags":[]}}}') });
  for (const [name, body, status] of [["no version", { skills: { a: entry } }, 200], ["not JSON", "<a>", 200], ["empty", "", 200], ["null", "null", 200], ["500", { version: 1, skills: { a: entry } }, 500], ["201", { version: 1, skills: { a: entry } }, 201],
    ["a byte order mark", `\ufeff${JSON.stringify({ version: 1, skills: { a: entry } })}`, 200]] as Array<[string, unknown, number]>) {
    cli(`registry: ${name}`, "search a", { registry: registry(body, status), shows: [".strada/skill-registry.json"] });
  }
  const cached = (value: unknown): More => ({ files: { ".strada/skill-registry.json": typeof value === "string" ? value : JSON.stringify(value) }, shows: [".strada/skill-registry.json"] });
  for (const [name, value] of [["no skills", {}], ["null", "null"], ["a list", []], ["not JSON", "{"], ["null skills", { skills: null }], ["a text", '"abc"'], ["more", { skills: { a: entry }, version: "x" }]] as Array<[string, unknown]>) {
    cli(`cache: ${name}`, "search a", { ...cached(value), registry: registry({ version: 1, skills: { ab: entry } }) });
  }

  // Trust, asked for more than once and from more than one folder.
  const project = { "work/skills/local/SKILL.md": skill("local"), "work/skills/local/index.js": "export default [];\n", "work/skills/local/lib/more.js": "1;\n", "work/skills/plain/SKILL.md": skill("plain") };
  for (const verb of ["trust", "untrust"]) {
    for (const [name, args] of [["project given", ["local", "--project", "work"]], ["project up and down", ["local", "--project=./work/../work/"]], ["project twice", ["local", "--project", "x", "--project", "<home>/work"]],
      ["no code", ["plain", "--project", "work"]], ["empty project", ["local", "--project", ""]], ["a bundled one", ["hello-world", "--project", "work"]], ["the managed home", ["local", "--project", ".strada"]],
      ["a link to the project", ["local", "--project", "linked"]], ["a link to the managed home", ["local", "--project", "sly"]], ["an empty name", ["", "--project", "work"]], ["a file", ["local", "--project", "work/skills/local/index.js"]]] as Array<[string, string[]]>) {
      cli(`${verb}: ${name}`, [verb, ...args], { files: { ...project, linked: "-> <home>/work", "sly/skills": "-> <home>/.strada/skills", ".strada/skills/m/SKILL.md": skill("m") } });
    }
    cli(`${verb}: a link inside`, [verb, "local", "--project", "work"], { files: { ...project, "work/skills/local/away.js": "-> /nowhere" } });
    cli(`${verb}: another start folder`, [verb, "local"], { files: project, processEnv: { STRADA_LAUNCH_CWD: "<home>/work" } });
    cli(`${verb}: a start folder that is relative`, [verb, "local"], { files: project, processEnv: { STRADA_LAUNCH_CWD: "work" } });
    cli(`${verb}: another home`, [verb, "local", "--project", "work"], { files: { ...project, ".strada/trusted-skills.db": "junk that is no database at all" } });
  }
}
