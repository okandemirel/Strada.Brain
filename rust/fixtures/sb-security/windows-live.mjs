// The original's path guard and link-free open on this machine: cases from stdin, answers to
// stdout, both JSON.
import { constants as c, readFileSync } from "node:fs";
import { registerHooks } from "node:module";

process.removeAllListeners("warning");
process.on("warning", () => {});
// The original is written for its compiled files.
registerHooks({
  resolve: (name, context, next) => next(/^\..*\.js$/.test(name) ? name.replace(/js$/, "ts") : name, context),
});
const { openNoFollow } = await import("../../../src/security/open-no-follow.ts");
const { validatePath } = await import("../../../src/security/path-guard.ts");

const FLAGS = {
  r: c.O_RDONLY,
  "r+": c.O_RDWR,
  w: c.O_WRONLY | c.O_CREAT | c.O_TRUNC,
  wx: c.O_WRONLY | c.O_CREAT | c.O_EXCL,
  a: c.O_WRONLY | c.O_CREAT | c.O_APPEND,
  t: c.O_WRONLY | c.O_TRUNC,
};

const ops = {
  async open(root, name, flags) {
    await (await openNoFollow(`${root}\\${name}`, FLAGS[flags], 0o600)).close();
    return null;
  },
  async guard(root, name, flags) {
    const how = { write: flags.includes("w"), allowMissingParents: flags.includes("m") };
    const r = await validatePath(root, name, how);
    return [r.valid, r.fullPath, r.error ?? null];
  },
};

const answers = [];
for (const [op, ...given] of JSON.parse(readFileSync(0, "utf8"))) {
  try {
    answers.push(await ops[op](...given));
  } catch (e) {
    answers.push(`${e.code} ${e.message}`);
  }
}
process.stdout.write(JSON.stringify(answers));
