// Records what the original did in one script of the shadow comparison (unit W10-CMP3). The
// script's name is the fixture's. The comparison's own driver runs the original and writes the
// normalised effects, so that recording and replay cannot drift apart.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-CMP3/record.ts \
//     rust/fixtures/sb-app/W10-CMP3/<name>.json
import { spawnSync } from "node:child_process";
import { userInfo } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

const out = process.env.SB_REPLAY_OUT!;
const name = basename(out, ".json");
// The five scripts of unit W10-CMP1 are in its test, the rest in this unit's.
const CMP1 = ["chat", "written", "project", "cancel", "delegation"];
const test = CMP1.includes(name) ? "w10_cmp1_shadow" : "w10_cmp3_shadow";
// The sandbox's home is not where the toolchain is.
const real = userInfo().homedir;
const run = spawnSync("cargo", ["test", "-q", "-p", "sb-app", "--test", test, "--", name], {
  cwd: join(fileURLToPath(new URL("../../../", import.meta.url))),
  stdio: "inherit",
  env: {
    ...process.env,
    SB_CMP3_RECORD: out,
    CARGO_HOME: join(real, ".cargo"),
    RUSTUP_HOME: join(real, ".rustup"),
    CARGO_INCREMENTAL: "0",
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_TEST_DEBUG: "0",
    NODE_OPTIONS: "",
  },
});
process.exitCode = run.status ?? 1;
