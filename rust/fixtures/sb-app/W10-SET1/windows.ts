// What the recorders of this folder do otherwise on Windows. On other systems each changes nothing.
import { copyFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";

export const windows = process.platform === "win32";

/** `text` as the inside of a JSON string holds it: a folder's `\` is doubled there. */
export const inJson = (text: string) => JSON.stringify(text).slice(1, -1);

// Read once: a recorder may clear the environment before it lays a program.
const shim = process.env.SB_SH_SHIM;

/** Makes the `sh` script `program` startable: `rust/ci/record-windows.mjs` built the shim that
 * runs it, and the command processor finds a `.cmd`. */
export function lay(program: string): void {
  if (!windows) return;
  copyFileSync(shim!, `${program}.exe`);
  writeFileSync(`${program}.cmd`, `@"%~dp0${basename(program)}.exe" %*\r\n`);
}
