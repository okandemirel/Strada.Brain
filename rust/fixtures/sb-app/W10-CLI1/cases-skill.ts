// `strada skill`: a home with managed skills, a project with workspace ones, and a fake git.
import type { Setup } from "./harness.js";

type Add = (name: string, setup: Setup) => void;
const words = (line: string): string[] => line.split(" ").filter(Boolean);

const skill = (name: string, more = "", body = "# Use it\n\nLike so 😀.\n"): string =>
  `---\nname: ${name}\nversion: 1.2.0\ndescription: The ${name} skill\n${more}---\n\n${body}`;

/** A `git` that clones by writing a skill, and answers the rest from files in the checkout. */
const GIT = `#!/bin/sh
echo "$*" >> "$HOME/git.log"
if [ "$1" = "--version" ]; then echo "git version 2.0.0"; exit 0; fi
if [ "$1" = "clone" ]; then
  for last in "$@"; do :; done
  case "$*" in
    *broken*) echo "fatal: repository not found" >&2; exit 128 ;;
  esac
  mkdir -p "$last"
  case "$*" in
    *empty*) exit 0 ;;
  esac
  printf -- '---\\nname: cloned\\nversion: 0.1.0\\ndescription: Cloned\\n---\\nbody\\n' > "$last/SKILL.md"
  echo 1111111111111111111111111111111111111111 > "$last/.sha"
  exit 0
fi
if [ "$1" = "-C" ]; then
  dir="$2"
  if [ "$3" = "rev-parse" ]; then
    [ -f "$dir/.sha" ] || { echo "fatal: not a git repository" >&2; exit 128; }
    cat "$dir/.sha"; exit 0
  fi
  if [ "$3" = "pull" ]; then
    [ -f "$dir/.fail" ] && { cat "$dir/.fail" >&2; exit 1; }
    if [ -f "$dir/.next" ]; then mv "$dir/.next" "$dir/.sha"; echo "Fast-forward"; else echo "Already up to date."; fi
    exit 0
  fi
fi
exit 2
`;
const PROGRAMS = { "bin/git": GIT };
const OLD = "1111111111111111111111111111111111111111\n";
const NEW = "2222222222222222222222222222222222222222\n";

const HOME: Record<string, string> = {
  ".strada/skills/alpha/SKILL.md": skill("alpha", 'author: Someone\nhomepage: https://example.invalid/alpha\ncapabilities: ["read", "write"]\n'),
  ".strada/skills/beta/SKILL.md": skill("beta", 'requires:\n  skills: ["alpha"]\n'),
  ".strada/skills/gated/SKILL.md": skill("gated", 'requires:\n  bins: ["no-such-program"]\n  env: ["NO_SUCH_VARIABLE"]\n  config: ["language"]\n', ""),
  ".strada/skills/odd/SKILL.md": skill("odd", "requires:\n  bins: sh\n  env: 3\n", "   \n"),
  ".strada/skills/a-skill-with-a-name-longer-than-its-column/SKILL.md": skill("a-skill-with-a-name-longer-than-its-column", 'requires:\n  config: ["language"]\n'),
  ".strada/skills/blocky/SKILL.md": skill("blocky", "requires:\n  bins:\n    - sh\ncapabilities:\n  - read\n"),
  ".strada/skills/texty/SKILL.md": skill("texty", "requires:\n  skills: xx-gated-xx\n"),
  "skills/local/SKILL.md": skill("local"),
  "skills/local/index.js": "export default [];\n",
  "skills/knows/SKILL.md": skill("knows", "inject: always\n"),
};
const config = (entries: object): Record<string, string> => ({ ".strada/skills.json": `${JSON.stringify({ entries }, null, 2)}\n` });
const SHOWS = [".strada/skills.json", "git.log", ".strada/skills/alpha/SKILL.md", ".strada/skills/beta/SKILL.md",
  ".strada/skills/gated/SKILL.md", ".strada/skills/cloned/SKILL.md", ".strada/skills/repo/SKILL.md",
  ".strada/skills/repo/.strada-pin.json", ".strada/skills/unknown-skill/SKILL.md", ".strada/skills/alpha/.strada-pin.json"];

export function skillCases(add: Add): void {
  const cli = (name: string, line: string | string[], setup: Omit<Setup, "argv"> = {}): void =>
    add(name, {
      argv: ["skill", ...(typeof line === "string" ? words(line) : line)],
      programs: PROGRAMS,
      shows: SHOWS,
      ...setup,
    });
  const home = (name: string, line: string | string[], files: Record<string, string> = {}, more: Omit<Setup, "argv"> = {}): void =>
    cli(name, line, { files: { ...HOME, ...files }, ...more });

  const SUBS = ["trust", "untrust", "install", "remove", "enable", "disable", "list", "update", "search", "info"];
  cli("help skill", "--help");
  cli("bare skill", "");
  cli("unknown under skill", "nosuch");
  cli("help command of skill", "help info");
  for (const sub of SUBS) cli(`help skill ${sub}`, `${sub} --help`);
  for (const line of ["trust", "untrust", "install", "remove", "enable", "disable", "search", "info", "list extra",
    "trust x --project", "update a b", "info a b"]) {
    cli(`parse skill ${line}`, line);
  }
  cli("help skill on a terminal of 50", "--help", { columns: 50, errColumns: 50 });

  home("list", "list");
  home("list --json", "list --json");
  cli("list of the bundled ones alone", "list");
  home("list with one disabled", "list", config({ alpha: { enabled: false }, "hello-world": { enabled: false } }));
  home("list with an unreadable config", "list", { ".strada/skills.json": "{" });
  home("list --json with an unreadable config", "list --json", { ".strada/skills.json": "[1]" });
  home("list with the config a folder", "list", { ".strada/skills.json": "dir" });
  cli("list with no configuration", "list", { env: null });

  for (const name of ["alpha", "beta", "gated", "odd", "blocky", "texty", "hello-world", "a-skill-with-a-name-longer-than-its-column", "nope"]) {
    home(`info ${name}`, ["info", name]);
  }
  home("info a disabled skill", "info alpha", config({ alpha: { enabled: false } }));

  for (const verb of ["enable", "disable"]) {
    home(`${verb} alpha`, `${verb} alpha`);
    home(`${verb} alpha over a config`, `${verb} alpha`, config({ beta: { enabled: false, env: { A: "1" } }, alpha: { enabled: false, note: 2 } }));
    home(`${verb} a bundled one`, `${verb} hello-world`);
    home(`${verb} nope`, `${verb} nope`);
    home(`${verb} with an unreadable config`, `${verb} alpha`, { ".strada/skills.json": "{" });
  }

  home("remove gated", "remove gated", config({ gated: { enabled: true }, alpha: { enabled: false } }));
  home("remove gated, not configured", "remove gated", config({ alpha: { enabled: false } }));
  home("remove gated with no config", "remove gated");
  home("remove alpha that beta needs", "remove alpha");
  home("remove a name a text mentions", "remove gated", {}, { env: "" });
  home("remove what two need", "remove alpha", { ".strada/skills/gamma/SKILL.md": skill("gamma", 'requires:\n  skills: ["alpha", "beta"]\n') });
  home("remove nope", "remove nope");
  home("remove a file", "remove plain", { ".strada/skills/plain": "text" });
  home("remove a link to a folder", "remove linked", { ".strada/skills/linked": "-> <home>/elsewhere", "elsewhere/keep": "kept" }, { shows: ["elsewhere/keep", ".strada/skills/linked"] });
  for (const name of ["..", ".", "a/b", "", "bad name"]) home(`remove '${name}'`, ["remove", name]);

  for (const [name, url] of [
    ["a repository", "https://example.invalid/me/repo.git"],
    ["without the suffix", "https://example.invalid/me/repo"],
    ["ssh", "ssh://example.invalid/me/repo"],
    ["not a url", "repo"],
    ["ending in a slash", "https://example.invalid/me/repo/"],
    ["dots", "https://example.invalid/me/.."],
    ["odd letters", "https://example.invalid/me/r e+p😀o"],
    ["that fails", "https://example.invalid/me/broken"],
    ["without a skill", "https://example.invalid/me/empty"],
    ["already there", "https://example.invalid/me/alpha"],
  ]) {
    home(`install ${name}`, ["install", url!]);
  }
  home("install with an unreadable config", "install https://example.invalid/me/repo", { ".strada/skills.json": "{" });
  cli("install with no git", "install https://example.invalid/me/repo", { programs: {}, processEnv: { PATH: "<home>/bin" } });

  const pinned = (sha: string): string => `${JSON.stringify({ pinnedSha: sha.trim(), pinnedAtIso: "2026-01-01T00:00:00.000Z" })}\n`;
  const at = (name: string, files: Record<string, string>): Record<string, string> =>
    Object.fromEntries(Object.entries(files).map(([file, content]) => [`.strada/skills/${name}/${file}`, content]));
  const update = (name: string, line: string, files: Record<string, string>): void =>
    home(`update ${name}`, line, files, { shows: ["git.log"] });
  update("up to date", "update alpha", at("alpha", { ".sha": OLD }));
  update("that changes", "update alpha", at("alpha", { ".sha": OLD, ".next": NEW, ".strada-pin.json": pinned(OLD) }));
  update("that pins", "update alpha", at("alpha", { ".sha": OLD, ".next": NEW }));
  update("pinned and unchanged", "update alpha", at("alpha", { ".sha": OLD, ".strada-pin.json": pinned(OLD) }));
  update("that fails", "update alpha", at("alpha", { ".sha": OLD, ".fail": "error: diverged\n" }));
  update("not a checkout", "update alpha", {});
  update("nope", "update nope", {});
  update("a bad name", "update ..", {});
  update("all", "update", { ...at("alpha", { ".sha": OLD }), ...at("beta", { ".sha": OLD, ".next": NEW }), ...at("gated", { ".sha": OLD, ".fail": "nope" }) });
  cli("update all with none managed", "update");
  cli("update with no git", "update", { programs: {}, processEnv: { PATH: "<home>/bin" } });

  const registry = (body: unknown, status = 200): Setup["registry"] =>
    ({ status, statusText: status === 200 ? "OK" : "Not Found", body: typeof body === "string" ? body : JSON.stringify(body) });
  const REGISTRY = { version: 1, skills: {
    "unity-lint": { repo: "https://example.invalid/unity-lint", description: "Lints Unity scripts", tags: ["unity", "lint"], version: "1.0.0" },
    "Shout": { repo: "https://example.invalid/shout", description: "SAYS IT LOUD 😀", tags: [], version: "2" },
  } };
  const cache = (body: unknown): Record<string, string> => ({ ".strada/skill-registry.json": JSON.stringify(body) });
  cli("search", "search lint", { registry: registry(REGISTRY) });
  cli("search by tag", "search UNITY", { registry: registry(REGISTRY) });
  cli("search all", ["search", ""], { registry: registry(REGISTRY) });
  cli("search nothing", "search zzz", { registry: registry(REGISTRY) });
  cli("search offline", "search lint");
  cli("search refused", "search lint", { registry: registry("", 404) });
  cli("search odd registry", "search lint", { registry: registry({ skills: {} }) });
  cli("search a fresh cache", "search shout", { files: cache(REGISTRY) });
  cli("search entry without tags", "search a", { registry: registry({ version: 1, skills: { a: { description: "a", repo: "r" } } }) });
  cli("search entry with a text for tags", "search a", { registry: registry({ version: 1, skills: { a: { description: "a", repo: "r", tags: "abc", version: 1 } } }) });
  cli("search entry without a description", "search a", { registry: registry({ version: 1, skills: { ab: { repo: "r", tags: [] } } }) });

  // Trust: the workspace skills of the folder the command was started in.
  for (const verb of ["trust", "untrust"]) {
    home(`${verb} local`, `${verb} local`);
    home(`${verb} knows`, `${verb} knows`);
    home(`${verb} nope`, `${verb} nope`);
    home(`${verb} a managed skill`, `${verb} alpha`);
    home(`${verb} from the managed home`, [verb, "local"], {}, { processEnv: { STRADA_LAUNCH_CWD: "<home>/.strada" } });
    home(`${verb} with --project`, [verb, "local", "--project", "."]);
    home(`${verb} with --project elsewhere`, [verb, "local", "--project", "nowhere"]);
    home(`${verb} with --project=home`, [verb, "local", "--project=<home>"]);
  }
}
