// Seeded random calls made after the port was written. `SB_SEED` draws others.
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { deflateSync } from "node:zlib";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { run, type Entry, type Scenario } from "./world.js";
import { zip } from "./cases.js";

if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, process.argv[1]!], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
createLogger("error", join(process.env.HOME!, "w6.log"));

const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], max: number): T[] => Array.from({ length: int(max + 1) }, () => pick(list));

const words = ["alpha", "Beta", "class", " ", "  ", "\t", "é", "😀", "$1", "\\", "(", ")", "{", "}", ";", "=", "\r\n", "\n", "\n", "a", "a", "x", "ß", "İ", "\u2028", "\u0085"];
const text = (max = 30) => some(words, max).join("");
const names = ["a.cs", "B.cs", "note.txt", "c.md", "d.json", "e.bin", "f.asmdef", "g.unity", "h.CS", "i", ".hidden", "j.txt.bak"];
const folders = ["", "Assets/", "Assets/Scripts/", "Docs/", "Temp/", "Packages/", ".cfg/", "Assets/A B/"];
const some_path = () => pick(folders) + pick(names);
const tree = (): Entry[] => {
  const seen = new Map<string, Entry>();
  for (let i = int(9) + 2; i > 0; i--) {
    const path = some_path();
    seen.set(path.toLowerCase(), { path, text: text() });
  }
  return [...seen.values()];
};
const odd = () => pick<unknown>([undefined, null, 0, 1, 2, -1, 3.5, "2", "x", "", true, [], [1], {}, 1e21, "  7 "]);

const cases: [string, Scenario][] = [];
const add = (tool: string, input: Record<string, unknown>, files: Entry[], rest: Partial<Scenario> = {}) => {
  const clean = Object.fromEntries(Object.entries(input).filter(([, v]) => v !== undefined));
  cases.push([`${cases.length} ${tool}`, { tool, input: clean, files, ...rest }]);
};
const aPath = (files: Entry[]) => pick([pick(files).path, pick(files).path, some_path(), "Assets", "../x", ".", "nope/x", pick(files).path.toUpperCase()].slice(0, 7));

for (let i = 0; i < 60; i++) {
  const files = tree();
  add("file_read", { path: aPath(files), offset: pick([undefined, int(5), odd()]), limit: pick([undefined, int(5), odd()]) }, files);
}
for (let i = 0; i < 60; i++) {
  const files = tree();
  const file = pick(files);
  const body = file.text!;
  const from = int(body.length + 1);
  const old = pick([body.slice(from, from + int(6) + 1), body.slice(from, from + 3).replace(/\r\n/g, "\n"), text(3)]);
  add("file_edit", { path: pick([file.path, file.path, aPath(files)]), old_string: old, new_string: pick([text(5), "", "$&", old]), replace_all: pick([undefined, true, false, 1, ""]) }, files);
}
for (let i = 0; i < 40; i++) {
  const files = tree();
  add("file_write", { path: aPath(files), content: pick([text(), text(), 5, null]) }, files);
  add("file_delete", { path: aPath(files), force: pick([undefined, true, false]) }, files);
  add("file_rename", { old_path: aPath(files), new_path: pick([aPath(files), "Assets/New/x.cs", "y"]), overwrite: pick([undefined, true]) }, files);
}
for (let i = 0; i < 25; i++) {
  const files = tree();
  add("file_delete_directory", { path: pick(["Assets", "Assets/Scripts", "Docs", "Temp", "Temp/..", "./Assets", "Assets/", ".cfg", "nope"]) }, files);
  add("list_directory", { path: pick([undefined, "", ".", "Assets", "Assets/Scripts", "Asset", "Docz", "assets", aPath(files)]) }, files);
}
const globs = ["**/*", "*", "**/*.cs", "Assets/**", "**/*.{cs,md}", "**/?.*", "Assets/*/*", "**/[a-c]*", "**/[!a]*", ".cfg/*", "**/.*", "Docs/**/*.md", "**/*.CS", "a.cs", "Assets/A B/*", "**/", "{a,B}.cs"];
for (let i = 0; i < 60; i++) add("glob_search", { pattern: pick(globs) }, tree());
const regexes = ["a", "a+", "^\\s*class", "(alpha|Beta)", "\\bx\\b", ".", "$", "é", "😀", "[^a]{3,}", "\\d", "i", "ss", "(?<n>a)\\k<n>", "a{2,}", "\\p{L}", "\\u0061", "("];
for (let i = 0; i < 80; i++) add("grep_search", { pattern: pick(regexes), file_pattern: pick([undefined, "**/*", "**/*.cs", pick(globs)]), case_sensitive: pick([undefined, true, false]) }, tree());

const rtf = ["\\par ", "\\line ", "\\tab ", "\\'e9", "\\'zz", "\\u233?", "\\u-10179?", "\\uc0 ", "\\uc3 ", "{", "}", "{\\*\\x y}", "{\\fonttbl{\\f0 A;}}", "{\\pict 0102}", "\\\\", "\\{", "\\~", "\\_", "\\-", "word ", "\r\n", "\\b0 ", "\\fs-24 ", "\\bin3 abc", "\\emdash ", "\\lquote ", "\\bullet "];
const pdfOps = ["BT ", "ET ", "(Hi) Tj ", "<4142> Tj ", "<FEFF00E9> Tj ", "[(a) -250 (b)] TJ ", "0 -12 Td ", "1 0 0 1 5 5 Tm ", "T* ", "(x\\)y) ' ", "1 2 (q) \" ", "% c\n", "(\\101\\7\\n) Tj ", "( (nest) ) Tj ", "/F1 9 Tf ", "BI ID zz EI "];
const xml = ["<w:p>", "</w:p>", "<w:t>", "</w:t>", "<w:tab/>", "<w:br/>", "text", "&amp;", "&lt;", "&#10;", "&#x1F600;", "&apos;", "&unknown;", "<w:tc>", "</w:tc>", "</w:tr>", "<text:p>", "</text:p>", "<text:s text:c=\"3\"/>", "<text:tab/>", "<text:line-break/>", " ", "\n"];
const hex = (s: string) => Buffer.from(s, "latin1").toString("hex");
const document = (name: string, body: string) => add("file_read", { path: name }, [{ path: name, hex: body }]);
for (let i = 0; i < 50; i++) document("d.rtf", hex(`{\\rtf1 ${some(rtf, 14).join("")}}`));
for (let i = 0; i < 50; i++) {
  const content = Buffer.from(some(pdfOps, 12).join(""), "latin1");
  const flate = next() < 0.5;
  const data = flate ? deflateSync(content) : content;
  const cut = next() < 0.1 ? data.subarray(0, int(data.length + 1)) : data;
  document("d.pdf", Buffer.concat([Buffer.from(`%PDF-1.4\n<< ${flate ? "/Filter /FlateDecode" : ""} >>\nstream\r\n`), cut, Buffer.from("\nendstream\n")]).toString("hex"));
}
for (let i = 0; i < 40; i++) {
  const [name, member] = pick([["d.docx", "word/document.xml"], ["d.odt", "content.xml"]] as const);
  let body = zip([[member, some(xml, 16).join("")]], next() < 0.3);
  // A damaged one now and then: a few bytes overwritten, or the end cut.
  if (next() < 0.25) { const at = int(body.length / 2) * 2; body = body.slice(0, at) + "ff".repeat(int(3) + 1) + body.slice(at + 4); }
  if (next() < 0.1) body = body.slice(0, int(body.length / 2) * 2);
  document(name, body);
}

const record = recorder("sb-tools/W6-TOOL1/heldout");
for (const [name, scenario] of cases) await record.caseAsync(name, "call", scenario, () => run(scenario));
record.write();
