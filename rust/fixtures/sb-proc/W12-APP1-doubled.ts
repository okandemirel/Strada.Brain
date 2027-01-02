// What Node reads of a name its environment holds twice. Node itself cannot start a process with
// such a block, so `execve` is called through Python's `ctypes`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-proc/W12-APP1-doubled.ts \
//     rust/fixtures/sb-proc/W12-APP1-doubled.json
import { spawnSync } from "node:child_process";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("sb-proc/W12-APP1-doubled");
const program = `
import ctypes, sys
libc = ctypes.CDLL(None)
def block(items):
    return (ctypes.c_char_p * (len(items) + 1))(*[item.encode() for item in items], None)
libc.execve(sys.argv[1].encode(), block([sys.argv[1], "-p", sys.argv[2]]), block(["X=1", "X=2"]))
sys.exit(1)
`;
const ask = "JSON.stringify([process.env.X, Object.entries(process.env).filter(([k]) => k === 'X')])";
rec.case("a name the environment holds twice", "env", { block: ["X=1", "X=2"] }, () => {
  const run = spawnSync("python3", ["-c", program, process.execPath, ask], { encoding: "utf8" });
  if (run.status !== 0) throw new Error(run.stderr);
  return JSON.parse(run.stdout);
});
rec.write();
