// Records what `listen` of the original's setup wizard rejects with where the failure is not a
// taken port. It listens on loopback, so it is not run through `record.mjs`, which refuses that.
// Run as root, from the repository root:
//
//   node --import tsx rust/fixtures/sb-web/W12-WEB1/listen.ts \
//     rust/fixtures/sb-web/W12-WEB1/listen.json
import { closeSync, openSync, writeFileSync } from "node:fs";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

fence((what: string) => new Error(`no network while recording (${what})`), () => false, { listen: true });

async function main() {
  const { SetupWizard } = await import("../../../../src/core/setup-wizard.js");
  const refused = async (port: number) => {
    try {
      await new SetupWizard({ port }).listen();
    } catch (error) {
      return (error as Error).message;
    }
    return null;
  };

  // No file left to open.
  const held: number[] = [];
  try {
    for (;;) held.push(openSync("/dev/null", "r"));
  } catch {
    // The limit is reached.
  }
  const full = await refused(3999);
  for (const fd of held) closeSync(fd);

  // A low port, asked for by a user that may not have it.
  process.setegid!(65534);
  process.seteuid!(65534);
  const low = await refused(81);
  process.seteuid!(0);
  process.setegid!(0);

  writeFileSync(process.argv[2]!, JSON.stringify({ full, low }) + "\n");
  process.exit(0);
}

void main();
