// `node:path` (POSIX) on invented paths: every path of up to three pieces, and pairs of them.
import path from "node:path";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js path");
const pieces = ["", "/", ".", "..", "a", "b.c", ".d", "e.", "..f", "ğü 😀", "//"];
const paths = new Set<string>();
for (const a of pieces) for (const b of pieces) for (const c of pieces) paths.add(a + b + c);
for (const p of paths) {
  record.case(`one ${JSON.stringify(p)}`, "one", [p], () => [
    path.posix.normalize(p),
    path.posix.dirname(p),
    path.posix.basename(p),
    path.posix.extname(p),
    path.posix.isAbsolute(p),
  ]);
}
const list = [...paths];
const next = random(11);
const pick = () => list[Math.floor(next() * list.length)]!;
const cwds = ["/", "/w", "/w/x y", "/w/x/"];
for (let i = 0; i < 1500; i++) {
  const parts = Array.from({ length: 1 + Math.floor(next() * 3) }, pick);
  const cwd = cwds[Math.floor(next() * cwds.length)]!;
  process.cwd = () => cwd;
  record.case(`parts ${i}`, "parts", [cwd, ...parts], () => [path.posix.join(...parts), path.posix.resolve(...parts)]);
}
record.write();
