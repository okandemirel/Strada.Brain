// Records what the original did in one script of unit W12-LIVE1. The script's name is the
// fixture's. The comparison's own driver runs the original and writes the normalised effects.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-speech/W12-LIVE1/record.ts \
//     rust/fixtures/sb-speech/W12-LIVE1/<name>.json
//
// On macOS the file is <name>.macos.json: the system's own is in it (the real path of /tmp,
// and with it the prompts' lengths and the vaults' ids).
import { spawnSync } from "node:child_process";
import { userInfo } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

// The sandbox's home is not where the toolchain is.
const real = userInfo().homedir;
const out = process.env.SB_REPLAY_OUT!;
const name = out.slice(out.lastIndexOf("/") + 1).replace(/(\.macos)?\.json$/, "");
const run = spawnSync("cargo", ["test", "-q", "-p", "sb-app", "--test", "w12_live1_shadow", "--", name], {
  cwd: join(fileURLToPath(new URL("../../../", import.meta.url))),
  stdio: "inherit",
  env: {
    ...process.env,
    SB_LIVE1_RECORD: out,
    CARGO_HOME: join(real, ".cargo"),
    RUSTUP_HOME: join(real, ".rustup"),
    CARGO_INCREMENTAL: "0",
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_TEST_DEBUG: "0",
    NODE_OPTIONS: "",
  },
});
process.exitCode = run.status ?? 1;
