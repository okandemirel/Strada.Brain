// `describeThrown` of errors whose `syscall` and `hostname` hold half a surrogate pair.
import { writeFileSync } from "node:fs";
import { describeThrown } from "../../../../src/common/fetch-with-retry.js";

const cases = [
  { message: "getaddrinfo ENOTFOUND", code: "ENOTFOUND", syscall: "get\ud800addr", hostname: "a\udfffb.test" },
  { message: "", syscall: "\ud800", hostname: "\udc00" },
  { message: "m", hostname: "\ud83d\ude00\ud83d" },
  { message: "x".repeat(290), syscall: "\ud800\ud800", hostname: "h" },
  { message: "plain", syscall: "connect", hostname: "example.test" },
].map((fields) => ({ fields, said: describeThrown(Object.assign(new Error(fields.message), fields)) }));
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(cases, null, 2)}\n`);
