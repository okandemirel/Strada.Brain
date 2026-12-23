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
record.write();
