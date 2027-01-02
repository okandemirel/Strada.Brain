// Records what the original did in one clock scenario of unit W12-CMP4. The scenario's name is
// the fixture's. The comparison's own driver runs the original twice and writes the recording
// only when the two runs agree, so that recording and replay cannot drift apart.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-CMP4/record.ts \
//     rust/fixtures/sb-app/W12-CMP4/<name>.json
import { spawnSync } from "node:child_process";
import { userInfo } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

const out = process.env.SB_REPLAY_OUT!;
// The sandbox's home is not where the toolchain is.
const real = userInfo().homedir;
const run = spawnSync("cargo", ["test", "-q", "-p", "sb-app", "--test", "w10_cmp2_shadow", "--", basename(out, ".json")], {
  cwd: join(fileURLToPath(new URL("../../../", import.meta.url))),
  stdio: "inherit",
  env: {
    ...process.env,
    SB_CMP2_RECORD: "1",
    SB_CMP2_OUT: out,
    CARGO_HOME: join(real, ".cargo"),
    RUSTUP_HOME: join(real, ".rustup"),
    CARGO_INCREMENTAL: "0",
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_TEST_DEBUG: "0",
    NODE_OPTIONS: "",
  },
});
process.exitCode = run.status ?? 1;
