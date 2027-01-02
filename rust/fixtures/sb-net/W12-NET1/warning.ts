// What Node itself writes about `NODE_TLS_REJECT_UNAUTHORIZED=0`: when no one answers at the
// address, with `NODE_NO_WARNINGS=1`, and after another warning. And how `util.inspect` lays
// out a list of texts, as the console does for Bolt's warnings.
// `sb-net/tests/w12_net1_warning.rs` and `sb-channels/.../bolt/console.rs` play the same.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-net/W12-NET1/warning.ts rust/fixtures/sb-net/W12-NET1/warning.json
import { spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { inspect } from "node:util";

// Port 1 of the loopback address has no listener.
const dial = `require("node:tls").connect(1, "127.0.0.1").on("error", (e) => console.error(e.code));`;
const other = `process.emitWarning("an earlier one");`;
const said = (script: string, extra: Record<string, string> = {}) =>
  spawnSync(process.execPath, ["-e", script], { env: { NODE_TLS_REJECT_UNAUTHORIZED: "0", ...extra }, encoding: "utf8" })
    .stderr.replace(/\(node:\d+\)/g, "(node:<pid>)");

const words = (count: number, length: (i: number) => number) =>
  Array.from({ length: count }, (_, i) => "abcdefghij".repeat(9).slice(0, length(i)));
const lists = [
  words(6, () => 3),
  words(7, () => 3),
  words(7, () => 12),
  words(9, (i) => 5 + (i % 4)),
  words(12, () => 20),
  words(27, (i) => 1 + (i % 7)),
  words(8, (i) => (i === 0 ? 70 : 2)),
  words(11, () => 24),
  words(101, () => 4),
];

writeFileSync(
  process.env.SB_REPLAY_OUT!,
  `${JSON.stringify(
    {
      refused: said(dial),
      silenced: said(dial, { NODE_NO_WARNINGS: "1" }),
      second: said(other + dial),
      lists: lists.map((list) => [list, inspect(list)]),
    },
    null,
    1,
  )}\n`,
);
