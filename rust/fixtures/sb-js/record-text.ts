// `encodeURIComponent`, `decodeURIComponent`, `URLSearchParams`, `url.fileURLToPath` and
// `String.prototype.normalize` on drawn text.
import { fileURLToPath } from "node:url";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-js text");
const next = random(Number(process.env.SB_SEED ?? 31));
const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!;
const draw = (pieces: string[], most: number) =>
  Array.from({ length: Math.floor(next() * (most + 1)) }, () => pick(pieces)).join("");

const uri = [
  "a", "Z", "0", "-", "_", ".", "!", "~", "*", "'", "(", ")", " ", "+", "&", "=", "?", "#", "/", "\\",
  ":", ";", ",", "@", "$", "%", "%2", "%20", "%2F", "%2f", "%5C", "%41", "%C3%A9", "%C3", "%A9",
  "%E2%82%AC", "%F0%9F%98%80", "%F4%90%80%80", "%ED%A0%80", "%C0%AF", "%80", "%FF", "%EF%BB%BF",
  "%zz", "%00", "é", "€", "😀", "\ud83d", "\ude00", "\0", "\n", "\t", "|", "^", "`", "{", "}", "<",
  ">", '"', "[", "]", "ß", "İ", "\u00a0", "\u2028",
];
const fixed = ["", "%", "a b+c&d=e?f#g", "A-Z a-z 0-9 -_.!~*'()", ";/?:@&=+$,#"];
const texts = [...fixed, ...uri, ...Array.from({ length: 900 }, () => draw(uri, 8))];
for (const [i, text] of texts.entries()) {
  record.case(`encode ${i}`, "encode", [text], () => encodeURIComponent(text));
  record.case(`decode ${i}`, "decode", [text], () => decodeURIComponent(text));
}

const names = ["a", "b", "v", "offset", "é", "", "a b"];
const query = () => {
  const pairs = Array.from({ length: Math.floor(next() * 4) }, () =>
    next() < 0.25 ? draw(uri, 3) : `${pick(names)}=${draw(uri, 3)}`,
  );
  return (next() < 0.3 ? "?" : "") + pairs.join(next() < 0.05 ? "&&" : "&");
};
// A lone surrogate has no byte form: the callers hand over decoded request text.
const whole = (s: string) => s.toWellFormed();
for (let i = 0; i < 500; i++) {
  const text = whole(query());
  const name = pick(names);
  record.case(`search ${i}`, "search", [text, name], () => {
    const params = new URLSearchParams(text);
    return [params.get(name), params.getAll(name), params.toString()];
  });
}
for (let i = 0; i < 200; i++) {
  const pairs = names.slice(0, 1 + Math.floor(next() * 4)).map((n) => [n, whole(draw(uri, 4))]);
  record.case(`build ${i}`, "build", pairs, () => new URLSearchParams(Object.fromEntries(pairs)).toString());
}

const url = [
  "a", "b", "C:", "c|", "/", "//", "..", ".", "%20", "%2F", "%2f", "%5C", "%41", "%C3%A9", "%C3",
  " ", "\\", "?", "#", "é", "😀", "localhost", "host", "127.0.0.1", ":80", "@", "%", "~",
];
const heads = ["file://", "file:///", "file:", "FILE:///", "file://localhost/", "file://host/", "http://", "", " file:///"];
const urls = [
  ...heads, "file:///C:/x/y", "file:///etc/passwd", "file://localhost/etc/x", "file:///a%2Fb",
  "file:///a?b#c", "file:///%", "plain/path", "file:////x",
  ...Array.from({ length: 700 }, () => pick(heads) + draw(url, 6)),
];
for (const [i, text] of urls.entries()) {
  for (const windows of [false, true]) {
    // The one caller with a user's text drops the error.
    record.case(`file ${i} ${windows}`, "file", [text, windows], () => {
      try {
        return fileURLToPath(text, { windows });
      } catch {
        return null;
      }
    });
  }
}

const marks = [
  "a", "e", "A", "K", "o", "s", " ", "-", "\u0300", "\u0301", "\u0302", "\u0303", "\u0307", "\u0308",
  "\u030a", "\u0316", "\u0323", "\u0327", "\u0328", "\u0345", "\u05b4", "\u064b", "\u093c", "\u0e38",
  "é", "Å", "\u212b", "\u212a", "\u2126", "ﬁ", "ﬀ", "①", "²", "½", "Ａ", "ａ", "！", "　", "\u00a0", "…", "™",
  "℃", "Ⅻ", "가", "각", "\u1100", "\u1161", "\u11a8", "が", "\u3099", "\u309a", "ｶ", "\uff9e",
  "豈", "\u{2f800}", "\u{1d15e}", "\u{1f130}", "😀", "\ud83d", "\ude00", "\u0374", "\u037e",
  "\u1e9b", "\u01c4", "\u0340", "\u0341", "\u0343", "\u0344", "\u0f73", "\u0f75", "\u0f81",
  "\ufb1d", "\u0958", "\u2adc", "\u3300", "\ufdfa", "İ", "ß", "\u200d", "\u034f",
];
const mixed = [...marks, ...Array.from({ length: 1200 }, () => draw(marks, 8))];
for (const [i, text] of mixed.entries()) {
  record.case(`normalize ${i}`, "normalize", [text], () =>
    (["NFC", "NFD", "NFKC", "NFKD"] as const).map((form) => text.normalize(form)),
  );
}

// Hosts with a label that only looks like punycode, spelled out or reached through an escape.
const hostPieces = [
  "xn--", "XN--", "xn--a", "x", "n", "-", "--", "%78", "%6e", "%6E", "%2d", "%2D", "%61", "%41", ".", ".",
  "%2e", "a", "ab", "1", "0x1", "nxasmq6b", "ls8h", "é", "%C3%A9", "%", "%25", "%00", "%20", "%2F", "%40",
  "%3A", "_", "*", "!", "~", "\u00ad", "\uff0e", "maybe", "abc-", "a-ecp", "mgbh0fb", "fiqs8s", "p1ai", "zzz",
];
const hosts = [
  "xn--a", "XN--A", "%78n--a", "x%6e--", "xn--%61", "a.xn--a.b", "xn--a%2eb", "xn--a%C3%A9", "xn--a.%C3%A9",
  "%25xn--a", "xn--a%2541", "%2578n--a", "xn--a%2F", "xn--a%40b", "xn--a%3A1", "xn--a%00", "xn--a%", "xn--%zz",
  "xn--a.1", "1.xn--a", "xn--a.", "%C3%A9.xn--a", "xn--nxasmq6b", "XN--NXASMQ6B.xn--a", "xn--a.xn--nxasmq6b",
  "%78n--nxasmq6b", "xn--ls8h", "xn--a-ecp", "xn--abc-", "xn--ab", "xn--0", "xn---", "xn--a-", "xn--",
  "loc%61lhost", "xn--a:80", "u@x%6e--a", "[::1]", "x%6e--a:0", "%78n--a:99999",
  // Right-to-left text: the direction rules are over the whole name.
  "--.xn--mgbh0fb", "a.xn--mgbh0fb", "1.xn--mgbh0fb", "xn--mgbh0fb.1a", "xn--mgbh0fb.a1", "a_.xn--mgbh0fb",
  "a_b.xn--mgbh0fb", "a-.xn--mgbh0fb", "xn--a.xn--mgbh0fb", "xn--mgbh0fb.xn--a", "xn--abc-.xn--mgbh0fb",
  "xn--ls8h.xn--mgbh0fb", "xn--nxasmq6b.1.xn--mgbh0fb", "1.xn--nxasmq6b", "--.xn--nxasmq6b",
  "xn--4dbrk0ce.xn--mgbh0fb", "xn--mgbh0fb..a", "xn--mgbh0fb.", "ab--cd.xn--mgbh0fb", "xn--zzz.xn--mgbh0fb", "XN--xn--a-ecp",
  ...Array.from({ length: 500 }, () => draw(hostPieces, 4) || "xn--"),
];
const schemes = ["http://", "https:", "ws:", "ftp://", "foo://", "file://"];
for (const [i, host] of hosts.entries()) {
  for (const windows of [false, true]) {
    record.case(`host file ${i} ${windows}`, "file", [`file://${host}`, windows], () => {
      try {
        return fileURLToPath(`file://${host}`, { windows });
      } catch {
        return null;
      }
    });
  }
  const at = `${pick(schemes)}${host}${pick(["", "/", "/p%78", "?q", "#xn--a", "\\C:\\x"])}`;
  record.case(`canparse ${i}`, "canparse", [at], () => URL.canParse(at));
  record.case(`canparse http ${i}`, "canparse", [`http://${host}/`], () => URL.canParse(`http://${host}/`));
}

// `toLowerCase` where Unicode 18 assigned what Node 26.15 (Unicode 17) has not: new letters keep
// their case and new marks end a word for the final-sigma rule.
const lowered: [number, number][] = [
  [0x41, 0x5a], [0x130, 0x131], [0x558, 0x58f], [0xb50, 0xb57], [0x1ad0, 0x1aff], [0x1e90, 0x1e9f], [0x2080, 0x209f],
  [0xa7c0, 0xa7ff], [0xab60, 0xab6f], [0x10400, 0x10407], [0x10ec0, 0x10eff], [0x1d120, 0x1d12f], [0x1df00, 0x1dfff],
];
for (const [from, to] of lowered) {
  const text = Array.from({ length: to - from + 1 }, (_, i) => String.fromCodePoint(from + i))
    .map((c) => `AΣ${c}B AΣ${c} ${c}`)
    .join(" ");
  record.case(`lower ${from.toString(16)}`, "lower", [text], () => text.toLowerCase());
}
record.write();
