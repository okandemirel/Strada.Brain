// `node:path`'s `win32` on invented paths, which every platform answers alike: short paths built
// from the pieces that Windows treats apart (drives, UNC, `\\?\`, device names, both separators).
import path from "node:path";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js path win32");
const win = path.win32;
const pieces = [
  "", "/", "\\", "//", "\\\\", "C:", "c:", "D:", "C:\\", "c:/", "?", ".", "..", "a", "B.c", ".d", "e.",
  "..f", "server", "share", "UNC", "CON", "con", "COM1:", "LPT9:x", "NUL.txt", "aux", ":", "x:y", " ", "ğü 😀",
  "İ", "ß", "Ǆ", "PROGRA~1",
];
const next = random(23);
const pick = <T>(list: T[]) => list[Math.floor(next() * list.length)]!;
const some = () => {
  let p = "";
  const n = Math.floor(next() * 6);
  for (let i = 0; i < n; i++) p += pick(pieces) + (next() < 0.35 ? pick(["\\", "/"]) : "");
  return p;
};
const roots = ["", "C:\\", "c:/", "\\\\server\\share\\", "\\\\?\\C:\\", "\\\\.\\", "D:", "\\", "/"];
const paths = new Set<string>(["", "/", "\\", "C:", "\\\\?\\UNC\\s\\h\\a", "\\\\.\\PHYSICALDRIVE0", "\\\\?\\COM1:", "CON:..\\..", "a:\\b:"]);
for (const root of roots) for (const a of pieces) paths.add(root + a);
while (paths.size < 4000) paths.add(pick(roots) + some());
for (const p of paths) {
  record.case(`one ${JSON.stringify(p)}`, "one", [p], () => [
    win.normalize(p), win.dirname(p), win.basename(p), win.extname(p), win.isAbsolute(p),
  ]);
}
const list = [...paths];
const cwds = ["C:\\", "C:\\w", "c:\\w\\x y", "D:\\w\\", "\\\\server\\share\\dir", "/w/x", "/"];
for (let i = 0; i < 3000; i++) {
  const parts = Array.from({ length: 1 + Math.floor(next() * 3) }, () => pick(list));
  const cwd = pick(cwds);
  process.cwd = () => cwd;
  record.case(`parts ${i}`, "parts", [cwd, ...parts], () => [win.join(...parts), win.resolve(...parts)]);
}
for (let i = 0; i < 3000; i++) {
  const cwd = pick(cwds);
  process.cwd = () => cwd;
  const base = pick(roots) + some();
  const from = next() < 0.5 ? base : pick(list);
  const to = next() < 0.6 ? base + (next() < 0.5 ? "\\" : "") + some() : pick(list);
  record.case(`rel ${i}`, "rel", [cwd, from, to], () => [win.relative(from, to), win.toNamespacedPath(to)]);
}
record.write();
