// A stand-in program that runs `body` as `#!/bin/sh`: the script itself on Unix, and on Windows
// the launcher of `standin.rs` beside it (`SB_STANDIN`, which `record-windows.mjs` compiles).
import { chmodSync, copyFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export function standIn(dir, name, body) {
  if (process.platform !== "win32") {
    writeFileSync(join(dir, name), `#!/bin/sh\n${body}`);
    chmodSync(join(dir, name), 0o755);
    return;
  }
  const launcher = process.env.SB_STANDIN;
  if (!launcher) throw new Error("SB_STANDIN names no launcher");
  // Git's `sh` names folders its own way: what a script prints of `pwd` is Windows' spelling.
  writeFileSync(join(dir, `${name}.sh`), `#!/bin/sh\n${body.replaceAll("$(pwd -P)", '$(cygpath -m "$(pwd -P)")')}`);
  // `npm` is asked for as `npm.cmd` there, through the command processor.
  if (name === "npm") writeFileSync(join(dir, "npm.cmd"), `@"%~dp0npm.exe" %*\r\n`);
  copyFileSync(launcher, join(dir, `${name}.exe`));
}
