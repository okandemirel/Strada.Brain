// How `writeSkillConfig` words a folder it cannot make, and how it leaves a folder it can.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { writeSkillConfig } from "../../../../src/skills/skill-config.js";

const cases: unknown[] = [];
for (const home of [
  "file",
  "file/sub",
  "file/a/b",
  "dangle",
  "dangle/sub",
  "dangle/a/b",
  "loop",
  "loop/sub",
  "x".repeat(300),
  `ok/${"x".repeat(300)}/b`,
  "made/a/b",
]) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mk-")));
  mkdirSync(join(root, "ok"));
  writeFileSync(join(root, "file"), "");
  symlinkSync("nowhere", join(root, "dangle"));
  symlinkSync("loop", join(root, "loop"));
  process.env["STRADA_HOME"] = `${root}/${home}`;
  let error: string | null = null;
  try {
    await writeSkillConfig({ entries: {} });
  } catch (err) {
    error = (err as Error).message.split(root).join("<T>");
  }
  cases.push({ home, error });
  rmSync(root, { recursive: true, force: true });
}
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(cases, null, 2)}\n`);
