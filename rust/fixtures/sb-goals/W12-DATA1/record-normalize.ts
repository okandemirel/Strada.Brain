// The code points where a newer Unicode than the pinned Node's would normalize differently: all
// 1,112,064 were compared, alone and in the context below, in the four forms, and these are the
// ones that differed.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-goals W12-DATA1 normalization");
const RANGES = [[0x558, 0x558], [0x58b, 0x58c], [0x5c8, 0x5c9], [0x1ade, 0x1adf], [0x1aec, 0x1af0], [0x209d, 0x209f], [0x107bb, 0x107bf], [0x10ecb, 0x10ecf], [0x10ef0, 0x10ef9], [0x1b123, 0x1b126], [0x1d127, 0x1d128], [0x1d250, 0x1d252], [0x1d25b, 0x1d25c], [0x1d25f, 0x1d25f], [0x1d280, 0x1d281], [0x1d6a6, 0x1d6a6], [0x1df95, 0x1df95], [0x1dfcd, 0x1dfff]];

for (const [from, to] of RANGES as [number, number][]) {
  await record.caseAsync(`U+${from.toString(16)}..U+${to.toString(16)}`, "normalize", { from, to }, async () => {
    const out: string[][] = [];
    for (let cp = from; cp <= to; cp++) {
      const c = String.fromCodePoint(cp);
      for (const text of [c, "a\u0315" + c + "\u0300\u05ae"]) {
        out.push(["NFC", "NFD", "NFKC", "NFKD"].map((form) => text.normalize(form)));
      }
    }
    return out;
  });
}
record.write();
