// `readdirSync` and `readdir`, plain and recursive, over an invented tree. The tree is part of
// the fixture: the replay builds it again.
import { mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { readdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js dir");

// Names no file system folds together.
const names = [
  "b", "a10", "a2", "A1", "Z", "_x", ".hidden", "-dash", "~t", "é", "ß", "ü", "日本", "𝔘",
  "\ue000", "\ufffd", "x y", "a.b", "a-b", "a_b", "aa", "{", "}", "[1]",
];
const files = [
  ...names.map((n) => `names/${n}`),
  "tree/b/1", "tree/b/bb/2", "tree/a/3", "tree/a/aa/4", "tree/c/5", "tree/Z", "tree/.h/x",
  "target/deep/q",
];
const dirs = ["tree/empty", "names/dir", "loop/in"];
const links = [
  ["../target", "tree/link"],
  ["a/3", "tree/file-link"],
  ["nowhere", "tree/broken"],
  ["..", "loop/in/up"],
];

const root = mkdtempSync(join(tmpdir(), "dir-"));
for (const file of files) {
  mkdirSync(join(root, file, ".."), { recursive: true });
  writeFileSync(join(root, file), "");
}
for (const dir of dirs) mkdirSync(join(root, dir), { recursive: true });
for (const [to, at] of links) symlinkSync(to!, join(root, at!));

const kind = (e: { isDirectory(): boolean; isSymbolicLink(): boolean; isFile(): boolean }) =>
  e.isDirectory() ? "dir" : e.isSymbolicLink() ? "link" : e.isFile() ? "file" : "other";
const under = (dir: string) => join(root, dir);
record.case("tree", "tree", [files, dirs, links], () => true);
for (const dir of ["names", "tree", "tree/link", "tree/empty", "target"]) {
  record.case(`sorted ${dir}`, "sorted", [dir], () =>
    readdirSync(under(dir), { withFileTypes: true }).map((e) => [e.name, kind(e)]),
  );
  await record.caseAsync(`sorted async ${dir}`, "sorted", [dir], async () =>
    (await readdir(under(dir), { withFileTypes: true })).map((e) => [e.name, kind(e)]),
  );
}
for (const dir of ["names", "tree", "target"]) {
  record.case(`recursive ${dir}`, "recursive", [dir], () =>
    readdirSync(under(dir), { recursive: true }),
  );
  await record.caseAsync(`recursive async ${dir}`, "recursive", [dir], async () =>
    readdir(under(dir), { recursive: true }),
  );
  await record.caseAsync(`recursive typed ${dir}`, "typed", [dir], async () =>
    (await readdir(under(dir), { recursive: true, withFileTypes: true })).map((e) => [
      relative(under(dir), join(e.parentPath, e.name)),
      kind(e),
    ]),
  );
}
// A loop ends where the system stops following links, which differs between systems: only that
// it ends, and where it starts, is kept.
record.case("recursive loop", "loop", ["loop"], () =>
  readdirSync(under("loop"), { recursive: true }).slice(0, 4),
);
rmSync(root, { recursive: true, force: true });
record.write();
