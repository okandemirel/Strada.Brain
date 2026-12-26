// What a git check hands out as `latestVersion` when the remote `package.json` holds something
// else than text, over the scripted git of `../W10-UPD1/drive.ts`.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { installOf, NOW, run, type Scenario } from "../W10-UPD1/drive.js";

pin({ now: NOW, seed: 1 });
const install = installOf("git");
const record = recorder("sb-app/updater-version");
for (const [name, manifest] of [
  ["whole", '{"version":2}'],
  ["fraction", '{"version":1.5}'],
  ["huge", '{"version":1e21}'],
  ["zero", '{"version":0}'],
  ["bool", '{"version":false}'],
  ["object", '{"version":{"major":1}}'],
  ["array", '{"version":[1,2]}'],
  ["null", '{"version":null}'],
  ["none", "{}"],
  ["text", '{"version":"1.1.0"}'],
  ["not an object", '"1.1.0"'],
  ["null manifest", "null"],
] as const) {
  const scenario: Scenario = {
    layout: "git",
    files: { [`${install}/package.json`]: '{"name":"strada-brain","version":"1.0.0"}' },
    config: { enabled: true, intervalHours: 4, idleTimeoutMin: 5, channel: "stable", notify: true, autoRestart: false },
    ops: ["check", "tick"],
    answers: [
      { match: "--abbrev-ref --symbolic-full-name", ok: "origin/main\n" },
      { match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa\n" },
      { match: "rev-parse origin/main", ok: "bbbbbbbbbbbbbbbb\n" },
      { match: "rev-list --count", ok: "2\n" },
      { match: "show origin/main:package.json", ok: manifest },
    ],
  };
  await record.caseAsync(name, "updater", scenario, () => run(scenario));
}
record.write();
process.exit(0);
