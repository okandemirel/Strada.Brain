// Records whether the original's browser library colours the call log, per environment.
// The library decides once, as it is loaded, so every case is a process of its own.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-MAC1/colors.ts rust/fixtures/sb-app/W12-MAC1/colors.json
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

const require = createRequire(join(process.cwd(), "package.json"));
const bundle = join(dirname(require.resolve("playwright-core/package.json")), "lib", "utilsBundle.js");

const values = ["", "0", "1", "2", "true", "false", "00", "0x1", " 0", "-0", "no"];
const environments: Record<string, string>[] = [
  {},
  ...values.map((FORCE_COLOR) => ({ FORCE_COLOR })),
  ...values.map((FORCE_COLOR) => ({ FORCE_COLOR, CI: "true" })),
  { CI: "true" },
  { CI: "" },
  { CI: "true", GITHUB_ACTIONS: "true", TERM: "xterm-256color" },
  { CI: "true", TRAVIS: "true" },
  { CI: "true", CIRCLECI: "true" },
  { CI: "true", APPVEYOR: "True" },
  { CI: "true", GITLAB_CI: "true" },
  { CI: "true", CI_NAME: "codeship" },
  { CI: "true", CI_NAME: "other", COLORTERM: "1" },
  { TRAVIS: "true" },
  { TEAMCITY_VERSION: "9.0.1", TERM: "xterm" },
  { TEAMCITY_VERSION: "9.1.0" },
  { TEAMCITY_VERSION: "9.01." },
  { TEAMCITY_VERSION: "2023.1" },
  { TEAMCITY_VERSION: "8.1", COLORTERM: "1" },
  { TERM_PROGRAM: "iTerm.app" },
  { TERM_PROGRAM: "Hyper" },
  { TERM_PROGRAM: "Apple_Terminal" },
  { TERM_PROGRAM: "vscode" },
  { TERM_PROGRAM: "vscode", TERM: "xterm" },
  { TERM: "xterm-256color" },
  { TERM: "foo-256COLOR" },
  { TERM: "screen" },
  { TERM: "XTerm" },
  { TERM: "vt100" },
  { TERM: "vt220" },
  { TERM: "rxvt" },
  { TERM: "some-color" },
  { TERM: "ansi" },
  { TERM: "cygwin" },
  { TERM: "eterm-linux" },
  { TERM: "my-screen" },
  { TERM: "dumb" },
  { TERM: "dumb", COLORTERM: "" },
  { TERM: "dumb", FORCE_COLOR: "1" },
  { TERM: "" },
  { COLORTERM: "truecolor" },
];

const program = `process.stdout.write(require(${JSON.stringify(bundle)}).colors.dim("a\\nb"))`;
const cases = environments.map((env) => ({
  env,
  dim: execFileSync(process.execPath, ["-e", program], { env, encoding: "utf8" }),
}));
writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(cases, null, 1) + "\n");
