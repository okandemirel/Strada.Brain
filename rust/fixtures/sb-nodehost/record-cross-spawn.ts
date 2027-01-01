// What `cross-spawn` writes for `cmd.exe` (its `util/escape.js`) and reads from a `#!` line
// (`shebang-command`), on invented words. Both are text only and answer alike on every platform.
import { createRequire } from "node:module";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const require = createRequire(import.meta.url);
const escape = require("cross-spawn/lib/util/escape.js");
const shebang = require("shebang-command");
const record = recorder("sb-nodehost cross-spawn");
const pieces = [
  "", "a", "B", " ", "\t", "\"", "'", "\\", "\\\\", "%", "%PATH%", "^", "!", "&", "|", "<", ">", "(", ")", "[", "]",
  "`", ";", ",", "*", "?", "=", "é😀", "C:\\x y\\", ".cmd", "\n", "\r",
];
const next = random(31);
const pick = <T>(list: T[]) => list[Math.floor(next() * list.length)]!;
const words = new Set<string>(pieces);
while (words.size < 1500) words.add(Array.from({ length: 1 + Math.floor(next() * 6) }, () => pick(pieces)).join(""));
const attempt = (write: () => string) => {
  try {
    return write();
  } catch (error) {
    return { thrown: (error as Error).message };
  }
};
for (const word of words) {
  record.case(`word ${JSON.stringify(word)}`, "escape", [word], () => [
    attempt(() => escape.command(word)),
    attempt(() => escape.argument(word)),
    attempt(() => escape.batchArgument(word)),
  ]);
}
const lines = ["#!", "#! ", "#!/bin/sh", "#! /usr/bin/env node", "#!/usr/bin/env", "#!/usr/bin/env -S node", "#!node x y",
  "#!/bin/sh -e\nrest", "#!/bin/bash\r\nrest", "#!  /bin/sh", " #!/bin/sh", "x#!/bin/sh", "#!/a/b/ c", "#!/a/b/", "#!c:\\x\\node.exe"];
for (const line of lines) record.case(`line ${JSON.stringify(line)}`, "shebang", [line], () => shebang(line) || null);
record.write();
