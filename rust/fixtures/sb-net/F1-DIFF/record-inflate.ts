// What `response.text()` gives for a damaged `deflate` or `gzip` body: the text, or the cause of
// the failure. It listens, so it is not run through `record.mjs`:
//
//   env -i PATH="$PATH" node --import tsx rust/fixtures/sb-net/F1-DIFF/record-inflate.ts <fixture>
import { writeFileSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { deflateRawSync, deflateSync, gzipSync, constants } from "node:zlib";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

const rand = random(Number(process.env.SB_SEED ?? 77));
const int = (n: number) => Math.floor(rand() * n);
const text = () => Array.from({ length: 1 + int(30) }, () => ["alpha ", "beta ", "gamma ", "0123456789", "{}", "\n"][int(6)]).join("");

type Case = { coding: string; body: Buffer };
const cases: Case[] = [];
// Each fault zlib names, spelled by hand where a mutation seldom draws it.
for (const hex of [
  "07", "0100000000", "010500faff00", "ed", "fd", "15c0", "050000", "05ff", "edfdfd", "0d0000", "1d0000",
  "4b04", "4b4c0400", "030200", "0362", "03e2", "73040000", "4b0400ff", "cb0022", "000100feff",
]) {
  for (const coding of ["deflate", "gzip"]) {
    const raw = Buffer.from(hex, "hex");
    const body = coding === "gzip" ? Buffer.concat([Buffer.from("1f8b0800000000000003", "hex"), raw, Buffer.alloc(8)]) : raw;
    cases.push({ coding, body });
  }
  cases.push({ coding: "deflate", body: Buffer.concat([Buffer.from("789c", "hex"), Buffer.from(hex, "hex")]) });
}
for (let i = 0; i < 600; i++) {
  const plain = text();
  const level = [0, 1, 6, 9][int(4)]!;
  const strategy = int(4) === 0 ? constants.Z_FIXED : constants.Z_DEFAULT_STRATEGY;
  const [coding, packed] = [
    ["deflate", deflateSync(plain, { level, strategy })],
    ["deflate", deflateRawSync(plain, { level, strategy })],
    ["gzip", gzipSync(plain, { level, strategy })],
  ][int(3)] as [string, Buffer];
  let body = Buffer.from(packed);
  const how = int(4);
  for (let n = how === 0 ? 1 : how === 1 ? 2 + int(4) : 0; n > 0; n--) body[int(body.length)] ^= 1 << int(8);
  if (how === 2) body[int(body.length)] = int(256);
  if (how === 3) body = Buffer.concat([body.subarray(0, int(body.length)), Buffer.from(Array.from({ length: int(12) }, () => int(256)))]);
  cases.push({ coding, body });
}

const server = createServer((socket) => {
  socket.on("error", () => {});
  socket.once("data", (data) => {
    const { coding, body } = cases[Number(data.toString().split(" ")[1]!.slice(1))]!;
    socket.end(Buffer.concat([Buffer.from(`HTTP/1.1 200 OK\r\ncontent-encoding: ${coding}\r\ncontent-length: ${body.length}\r\nconnection: close\r\n\r\n`), body]));
  });
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
fence((what: string) => new Error(`no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");
const out = [];
for (const [i, { coding, body }] of cases.entries()) {
  const response = await fetch(`http://127.0.0.1:${(server.address() as AddressInfo).port}/${i}`);
  let outcome: object;
  try {
    outcome = { ok: Buffer.from(await response.arrayBuffer()).toString("base64") };
  } catch (error) {
    const cause = (error as { cause?: { message?: string; code?: string; errno?: number } }).cause;
    outcome = { err: { message: cause?.message ?? (error as Error).message, code: cause?.code ?? null, errno: cause?.errno ?? null } };
  }
  out.push({ coding, body: body.toString("base64"), ...outcome });
}
writeFileSync(process.argv[2]!, `${JSON.stringify(out)}\n`);
server.close();
process.exit(0);
