// Whole turns that install Strada.Core and Strada.Modules: the turns of `W8-AG2/world.ts` with a
// `git` on the PATH that adds the submodule it is told to, or fails when the project says so.
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { TOOLS, turns } from "../W8-AG2/world.js";

const bin = mkdtempSync(join(tmpdir(), "w12-git-"));
const asked = join(bin, "asked");
// The same script stands in the Rust test.
const GIT = [
  "#!/bin/sh",
  "PATH=/usr/bin:/bin",
  `printf '%s\\n' "$*" >> "$(dirname "$0")/asked"`,
  'case "$1" in',
  "rev-parse) pwd ;;",
  "submodule)",
  '  if [ -e "fail-${4##*.}" ]; then echo "fatal: unable to add $4" >&2; exit 128; fi',
  `  mkdir -p "$4" && echo '{}' > "$4/package.json" ;;`,
  "esac",
  "",
].join("\n");
writeFileSync(join(bin, "git"), GIT);
chmodSync(join(bin, "git"), 0o755);
process.env.PATH = `${bin}:${process.env.PATH}`;

const rec = recorder("W12-NULL1-install");
const cases: Array<[string, any]> = [
  ["core and modules are installed", { depsMissing: true, messages: ["hello", "yes", "yes"] }],
  ["core is installed and modules are refused", { depsMissing: true, messages: ["hello", "yes", "no"] }],
  ["the core install fails", { depsMissing: true, files: ["fail-Core"], messages: ["hello", "yes"] }],
  ["the modules install fails", { files: ["fail-Modules"], modulesAsked: true, messages: ["evet"] }],
  ["the core install is refused", { depsMissing: true, messages: ["hello", "no"] }],
];
for (const [i, [name, world]] of cases.entries()) {
  const input = { chat: `chat-${i + 1}`, tools: TOOLS, replies: [], ...world };
  await rec.caseAsync(name, "install", input, async () => {
    rmSync(asked, { force: true });
    const turn = await turns(input);
    const git = existsSync(asked) ? readFileSync(asked, "utf8").split("\n").filter(Boolean) : [];
    return { turn, git };
  });
}
rec.write();
rmSync(bin, { recursive: true, force: true });
process.exit(0);
