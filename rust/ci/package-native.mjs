// The release files of the native program: one gzipped program per platform and one checksum file.
//
//   node rust/ci/package-native.mjs archive <program> <platform> <out dir>
//   node rust/ci/package-native.mjs sums <dir>
//
// The version is package.json's. `<platform>` is a name `platformKey` of
// scripts/native-binary.mjs answers.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { archiveName, checksumName, packageVersion } from "../../scripts/native-binary.mjs";

const version = packageVersion();
const [command, ...args] = process.argv.slice(2);
if (command === "archive" && args.length === 3) {
  const [program, platform, out] = args;
  mkdirSync(out, { recursive: true });
  const name = archiveName(version, platform);
  // Git Bash answers `[ -f strada ]` for `strada.exe`, so the name may come without its ending.
  const file = platform.startsWith("win32") && !existsSync(program) ? `${program}.exe` : program;
  writeFileSync(path.join(out, name), gzipSync(readFileSync(file), { level: 9 }));
  console.log(path.join(out, name));
} else if (command === "sums" && args.length === 1) {
  const [dir] = args;
  const lines = readdirSync(dir)
    .filter((name) => name.startsWith(`strada-${version}-`) && name.endsWith(".gz"))
    .sort()
    .map((name) => `${createHash("sha256").update(readFileSync(path.join(dir, name))).digest("hex")}  ${name}\n`);
  if (lines.length === 0) throw new Error(`no archive of ${version} in ${dir}`);
  writeFileSync(path.join(dir, checksumName(version)), lines.join(""));
  process.stdout.write(lines.join(""));
} else {
  console.error("usage: package-native.mjs archive <program> <platform> <out dir> | sums <dir>");
  process.exitCode = 2;
}
