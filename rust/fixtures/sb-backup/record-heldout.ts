// Inputs made after the port was written: seeded random installations, damage, manifest edits
// and flags.
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { world, type Step } from "./world.js";

const record = recorder("sb-backup/heldout");
const rand = random(Number(process.env.SB_SEED ?? 20261224));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const chance = (p: number) => rand() < p;
const many = <T>(n: number, make: () => T): T[] => Array.from({ length: n }, make);

const NAMES = ["memory.db", "tasks.db", "goals.db", "Zeta.db", "ünï.db", "a b.db", "x.y.db", "hub-owners.db", "😀.db", "a_1.db", "a-1.db"];
const DIRS = ["memory/", "memory/", "home/", "user/.strada/", "project/.strada/", "memory/agentdb/", "memory/agents/é/", "memory/agents/e/deep/"];
const SPOOL = "memory/web-attachment-blobs/";
const BLOBS = ["b", "C", "a_b", "a-b", "é", "z/Z", "z/a", "z/incoming/n", "incoming/w", "10", "9"];
const table = (n: number) => ["CREATE TABLE IF NOT EXISTS t (v)", ...many(n, () => `INSERT INTO t VALUES (${Math.floor(rand() * 1e6)})`)];
const VALUES: unknown[] = [null, 0, -0.5, 1, "", "x", "../x", "/abs", "a/./b.db", "memory", "strada-home", "project", [], {}, true, 1e21, "constructor", "  "];
const FIELDS = ["root", "relative", "source", "backup", "bytes", "links", "sha256"];

function installation(): Step[] {
  const steps: Step[] = [];
  const databases = new Set(many(1 + Math.floor(rand() * 6), () => pick(DIRS) + pick(NAMES)));
  for (const rel of databases) steps.push(["db", rel, table(Math.floor(rand() * 4)), chance(0.8) ? "wal" : "delete"]);
  const blobs = new Set(many(Math.floor(rand() * 5), () => pick(BLOBS)));
  for (const name of blobs) steps.push(["file", SPOOL + name, `bytes of ${name}`]);
  if (chance(0.3)) {
    const [first] = databases;
    steps.push(["link", `home/${pick(["trusted-skills.db", "l.db"])}`, first!]);
  }
  if (chance(0.35)) {
    const rows = many(1 + Math.floor(rand() * 3), () => {
      const name = pick([...BLOBS, "gone"]);
      const path = pick([`$T/${SPOOL}${name}`, `$T/${SPOOL}${name}`, `$T/elsewhere/${name}`, `$T/memory/web-attachment-blobs`]);
      return `INSERT INTO web_attachments VALUES ('${name}', '${path}', ${pick([0, 1, 1, 1])}, ${pick(["NULL", "3", String(`bytes of ${name}`.length)])}, NULL)`;
    });
    steps.push(["db", "memory/web-attachments.db", ["CREATE TABLE web_attachments (token TEXT, path TEXT, retained INTEGER, byte_size INTEGER, checksum TEXT)", ...rows]]);
  }
  return steps;
}

function scenario(): Step[] {
  const flags = ["--source", "$T/memory", "--dest", "$T/out", "--strada-home", "$T/home", "--user-home", "$T/user"];
  if (chance(0.5)) flags.push("--project-root", "$T/project");
  if (chance(0.3)) flags.push(pick(["--timestamp=2026-01-02", "--timestamp=", "--allow-missing-blobs"]));
  if (chance(0.5)) flags.push("--allow-missing-blobs");
  const steps: Step[] = [...installation(), ["backup", flags], ["tree", "out"]];
  if (chance(0.8)) steps.push(["sidecars", "out"]);
  for (let i = Math.floor(rand() * 3); i > 0; i--) {
    const at = Math.floor(rand() * 2);
    const roll = rand();
    if (roll < 0.45) steps.push(["edit?", "out", ["databases", at, pick(FIELDS)], ...(chance(0.85) ? [pick(VALUES)] : [])]);
    else if (roll < 0.55) steps.push(["edit", "out", ["roots", pick(["memory", "strada-home", "user-home", "extra"])], pick([...VALUES, "$T/other"])]);
    else if (roll < 0.65) steps.push(["edit?", "out", ["databases", at, "links"], [{ root: pick(["memory", "strada-home", "no"]), relative: pick(["q.db", "s/q.db", "tasks.db"]), source: "/s" }]]);
    else if (roll < 0.75) steps.push(["edit?", "out", ["databases", 1], { root: "memory", relative: pick(["memory.db", "tasks.db", "new.db"]), source: "/s", backup: "memory/memory.db", bytes: 8192 }]);
    else steps.push(["file", pick(["memory/tasks.db-wal", "new/memory/tasks.db", "new/memory", "out/memory/goals.db", "home/maintenance.lock"]), pick(["", "junk", "{\"pid\":1.5}", "{\"pid\":999999998,\"purpose\":0,\"startedAtIso\":[1,2]}"])]);
  }
  const into = chance(0.5) ? ["--memory-root", "$T/new/memory", "--strada-home", "$T/new/home", "--user-home", "$T/new/user"] : [];
  const project = chance(0.3) ? ["--project-root", "$T/new/project"] : [];
  const more = [pick(["--dry-run", "--skip-checksums", "--allow-attached-users", ""]), pick(["", "--skip-checksums"])].filter(Boolean);
  steps.push(["restore", ["--backup-dir", "$T/out", ...into, ...project, ...more]]);
  steps.push(["tree", "memory"], ["tree", "home"], ["tree", "new"]);
  return steps;
}

for (let i = 0; i < Number(process.env.SB_CASES ?? 80); i++) {
  const planned = scenario();
  const w = world();
  // `edit?` is an edit kept only when the manifest has the place for it.
  const steps: Step[] = [];
  const seen: unknown[] = [];
  let failure: unknown;
  try {
    for (const [at, [name, ...args]] of planned.entries()) {
      const step: Step = [name === "edit?" ? "edit" : name, ...args];
      try {
        const got = await w.step(step, planned.slice(at + 1));
        if (got !== undefined) seen.push(got);
      } catch (error) {
        // A damaged manifest, or a file where the step wants a directory: the step is left out.
        if (name !== "edit?" && name !== "sidecars" && name !== "edit" && name !== "file") failure = error;
        continue;
      }
      steps.push(step);
    }
  } finally {
    w.end();
  }
  record.case(`random ${i}`, "scenario", steps, () => {
    if (failure) throw failure;
    return seen;
  });
}
record.write();
