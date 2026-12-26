// A stand-in for scripts/restore.mjs.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const [flag, value] = process.argv.slice(2);
const mode = process.env.FAKE_RESTORE;
const sum = (file) => execFileSync("cksum", { input: readFileSync(file), encoding: "utf8" }).trim();
let dir = value;
if (flag === "--archive") {
  if (mode === "fails") { console.error("restore: broken"); process.exit(1); }
  const work = mkdtempSync(path.join(os.tmpdir(), "fake-restore-"));
  execFileSync("tar", ["-xzf", value, "-C", work]);
  dir = path.join(work, readdirSync(work)[0]);
}
const files = readFileSync(path.join(dir, "files.tsv"), "utf8").trim().split("\n").map((line) => line.split("\t"));
const sums = readFileSync(path.join(dir, "sums"), "utf8").trim().split("\n");
const bad = files.some(([name], i) => sum(path.join(dir, name)) !== sums[i].trim());
if (bad) {
  if (mode === "accepts-tampered") process.exit(0);
  console.error(mode === "mute-refusal" ? "restore: no" : "restore: checksum mismatch, refusing to overwrite live databases");
  if (mode === "writes-anyway") copyFileSync(path.join(dir, files[1][0]), files[0][1]);
  process.exit(1);
}
if (mode !== "unverified") console.log(`restore: ${files.length} copies checksum-verified`);
for (const [name, to] of files) {
  if (mode === "restores-nothing") break;
  if (mode === "skips-campaigns" && to.endsWith("campaigns.db")) { console.log(`restore: restored ${to}`); continue; }
  for (const suffix of ["-wal", "-shm"]) rmSync(`${to}${suffix}`, { force: true });
  copyFileSync(path.join(dir, name), to);
  if (mode === "leaves-wal" && to.endsWith("memory.db")) writeFileSync(`${to}-wal`, "");
  console.log(`restore: restored ${to}`);
}
