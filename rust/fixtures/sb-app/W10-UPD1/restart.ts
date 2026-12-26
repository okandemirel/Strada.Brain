// The original's side of the crash proof: the updater of `<scenario.json>` started again in the
// root another run left, without the clock or the seed pinned.
//   node --import tsx restart.ts <scenario.json> <root>
import * as fs from "node:fs";
import { run } from "./drive.js";

const [scenario, root] = process.argv.slice(2);
const left = await run(JSON.parse(fs.readFileSync(scenario!, "utf-8")), root);
process.stdout.write(`\n${JSON.stringify(left)}\n`);
process.exit(0);
