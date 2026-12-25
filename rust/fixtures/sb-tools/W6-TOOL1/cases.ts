// The recorded cases. Data is invented.
import { deflateRawSync, deflateSync } from "node:zlib";
import { MTIME, type Entry, type Scenario } from "./world.js";

export const cases: [string, Scenario][] = [];
const add = (name: string, tool: string, input: Record<string, unknown>, rest: Omit<Scenario, "tool" | "input"> = {}) => {
  cases.push([`${tool}: ${name}`, { tool, input, ...rest }]);
};

/** A zip of the given members, deflated unless `store`. */
export const zip = (members: [string, string][], store = false): string => {
  const parts: Buffer[] = [];
  const central: Buffer[] = [];
  let offset = 0;
  for (const [name, text] of members) {
    const raw = Buffer.from(text);
    const data = store ? raw : deflateRawSync(raw);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(store ? 0 : 8, 8);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(name.length, 26);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt16LE(store ? 0 : 8, 10);
    entry.writeUInt32LE(data.length, 20);
    entry.writeUInt32LE(raw.length, 24);
    entry.writeUInt16LE(name.length, 28);
    entry.writeUInt32LE(offset, 42);
    parts.push(local, Buffer.from(name), data);
    central.push(entry, Buffer.from(name));
    offset += 30 + name.length + data.length;
  }
  const directory = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(members.length, 8);
  end.writeUInt16LE(members.length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, directory, end]).toString("hex");
};

const pdf = (content: string, flate: boolean): string => {
  const body = flate ? deflateSync(Buffer.from(content, "latin1")) : Buffer.from(content, "latin1");
  return Buffer.concat([
    Buffer.from(`%PDF-1.4\n1 0 obj\n<< /Length ${body.length}${flate ? " /Filter /FlateDecode" : ""} >>\nstream\n`),
    body,
    Buffer.from("\nendstream\nendobj\n%%EOF\n"),
  ]).toString("hex");
};

const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i + 1}`).join("\n");
const project: Entry[] = [
  { path: "Assets/Scripts/Player.cs", text: "using UnityEngine;\nnamespace Game {\n  public class Player : MonoBehaviour {\n    void Update() { var x = GameObject.Find(\"a\"); }\n  }\n}\n" },
  { path: "Assets/Scripts/Player.cs.meta", text: "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n" },
  { path: "Assets/Scripts/Enemy.cs", text: "public class Enemy {\r\n  int hp = 3;\r\n  int hp2 = 3;\r\n}\r\n" },
  { path: "Assets/Data/notes.txt", text: "alpha\nbeta\nGamma\n" },
  { path: "Docs/readme.md", text: "# Title\nclass Player\n" },
  { path: "Assets/Art/blob.bin", hex: "00ff10" },
  { path: ".git/config", text: "[core]\n" },
  { path: ".env", text: "SECRET=1\n" },
];
const world = { files: project };

// ── file_read ──
for (const [name, input] of [
  ["whole file", { path: "Assets/Data/notes.txt" }],
  ["window", { path: "Assets/Data/notes.txt", offset: 2, limit: 1 }],
  ["offset past the end", { path: "Assets/Data/notes.txt", offset: 40 }],
  ["string numbers", { path: "Assets/Data/notes.txt", offset: "2", limit: "5" }],
  ["fraction", { path: "Assets/Data/notes.txt", offset: 1.5 }],
  ["word offset", { path: "Assets/Data/notes.txt", offset: "two" }],
  ["null limit", { path: "Assets/Data/notes.txt", limit: null }],
  ["negative", { path: "Assets/Data/notes.txt", offset: -3, limit: -1 }],
  ["no path", {}],
  ["number path", { path: 12 }],
  ["array path", { path: ["Assets", "x"] }],
  ["miss", { path: "Assets/Data/note.txt" }],
  ["miss elsewhere", { path: "Docs/Player.cs" }],
  ["miss no folder", { path: "Nope/notes.txt" }],
  ["a folder", { path: "Assets/Data" }],
  ["escape", { path: "../x.txt" }],
  ["sensitive", { path: ".env" }],
  ["binary", { path: "Assets/Art/blob.bin" }],
  ["long symbol", { path: "Assets/Data/notes.txt", symbol: "s".repeat(201) }],
] as [string, Record<string, unknown>][]) add(name, "file_read", input, world);
add("too large", "file_read", { path: "big.txt" }, { files: [{ path: "big.txt", text: "a".repeat(64), repeat: 8193 }] });
add("many lines", "file_read", { path: "l.txt" }, { files: [{ path: "l.txt", text: lines(2100) }] });
add("empty", "file_read", { path: "e.txt" }, { files: [{ path: "e.txt", text: "" }] });
add("surrogates", "file_read", { path: "s.txt" }, { files: [{ path: "s.txt", text: "a😀\uFEFFb\n\u2028c" }] });
add("authorized", "file_read", { path: "$B/out.txt" }, { files: [{ path: "../out.txt", text: "mine\n" }], context: { userAuthorizedPaths: ["$B/out.txt"] } });
add("authorized sensitive", "file_read", { path: "$B/.env" }, { files: [{ path: "../.env", text: "K=1\n" }], context: { userAuthorizedPaths: ["$B/.env"] } });
add("authorized link to sensitive", "file_read", { path: "$B/doc.txt" }, { files: [{ path: "../.env", text: "K=1\n" }, { path: "../doc.txt", link: "$B/.env" }], context: { userAuthorizedPaths: ["$B/doc.txt"] } });
add("authorized missing", "file_read", { path: "$B/gone.txt" }, { context: { userAuthorizedPaths: ["$B/gone.txt"] } });
add("authorized folder", "file_read", { path: "$B/d" }, { files: [{ path: "../d", dir: true }], context: { userAuthorizedPaths: ["$B/d"] } });
add("authorized binary", "file_read", { path: "$B/b.bin" }, { files: [{ path: "../b.bin", hex: "0001" }], context: { userAuthorizedPaths: ["$B/b.bin"] } });

// documents
const doc = (name: string, file: string, hex: string) => add(name, "file_read", { path: file }, { files: [{ path: file, hex }] });
const hex = (s: string) => Buffer.from(s, "latin1").toString("hex");
const wordXml = `<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve"> &amp; bye &#65; &#x41; &lt;x&gt;</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:br/><w:t>end</w:t></w:r></w:p></w:body></w:document>`;
doc("docx", "d.docx", zip([["word/document.xml", wordXml]]));
doc("docx stored", "d.docx", zip([["word/document.xml", wordXml]], true));
doc("docx without body", "d.docx", zip([["other.xml", "<a/>"]]));
doc("docx not a zip", "d.docx", hex("hello"));
doc("docx cut", "d.docx", zip([["word/document.xml", wordXml]]).slice(0, 60));
doc("docx bad entity", "d.docx", zip([["word/document.xml", "<w:p><w:t>&#1114112;&#xD800;&nbsp;</w:t></w:p>"]]));
doc("odt", "d.odt", zip([["content.xml", "<office:text><text:h>Head</text:h><text:p>one<text:tab/>two<text:s/>x<text:line-break/>y</text:p></office:text>"]]));
doc("odt corrupt", "d.odt", zip([["content.xml", "<text:p>zzzzzzzzzzzzzzzzzzzz</text:p>"]]).replace(/^(.{78}).{8}/, "$1ffffffff"));
doc("rtf", "d.rtf", hex("{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}{\\*\\gen x;}\\f0 Caf\\'e9 \\u8212? one\\par two\\tab three\\line \\{x\\}}"));
doc("rtf unicode", "d.rtf", hex("{\\rtf1 \\uc2\\u-10179??\\u-8704?? end\\par}"));
doc("pdf", "d.pdf", pdf("BT /F1 12 Tf 72 700 Td (Hello \\(PDF\\)) Tj 0 -14 Td [(Wor) -20 (ld)] TJ T* (x\\101\\n) ' ET", false));
doc("pdf flate", "d.pdf", pdf("BT (Deflated text here) Tj <48656c6c6f> Tj ET", true));
doc("pdf no text", "d.pdf", pdf("q 1 0 0 1 0 0 cm Q", false));
doc("pdf bad flate", "d.pdf", hex("%PDF-1.4\n<< /Filter /FlateDecode >>\nstream\nnotzlib\nendstream\n"));
doc("unknown extension with nul", "d.dat", "410042");
doc("upper case extension", "D.DOCX", zip([["word/document.xml", wordXml]]));

// vault
const vaultFile = { path: "Assets/Data/notes.txt", mtimeMs: MTIME, size: 17 };
const vaulted = (name: string, input: Record<string, unknown>, vault: NonNullable<Scenario["mocks"]>["vault"]) =>
  add(name, "file_read", { path: "Assets/Data/notes.txt", ...input }, { ...world, mocks: { vault } });
vaulted("vault hit", {}, { files: [vaultFile], content: "one\ntwo\nthree" });
vaulted("vault window", { offset: 2, limit: 1 }, { files: [vaultFile], content: "one\ntwo\nthree" });
vaulted("vault symbol", { symbol: "Foo" }, { files: [vaultFile], content: lines(9), symbols: [{ path: "x", startLine: 1, endLine: 2 }, { path: vaultFile.path, startLine: 3, endLine: 5 }] });
vaulted("vault symbol not found", { symbol: "Foo", limit: 2 }, { files: [vaultFile], content: lines(9), symbols: [] });
vaulted("vault symbol fails", { symbol: "Foo" }, { files: [vaultFile], content: lines(3), symbols: null });
vaulted("vault without symbol search", { symbol: "Foo" }, { files: [vaultFile], content: lines(3) });
vaulted("vault stale", {}, { files: [{ ...vaultFile, mtimeMs: MTIME + 5 }], content: "x", reindex: true });
vaulted("vault stale size, reindex fails", {}, { files: [{ ...vaultFile, size: 1 }], content: "x", reindex: "boom" });
vaulted("vault stale without reindex", {}, { files: [{ ...vaultFile, size: 1 }] });
vaulted("vault does not know it", {}, { files: [], reindex: true });
vaulted("vault read fails", {}, { files: [vaultFile], content: null, reindex: true });
vaulted("vault outside the project", {}, { outside: true, files: [vaultFile], content: "x" });
vaulted("vault under a folder", {}, { root: "Assets", files: [{ ...vaultFile, path: "Data/notes.txt" }], content: "sub" });

// ── file_write ──
for (const [name, input] of [
  ["new file", { path: "Assets/Scripts/New.cs", content: "class New {}\n" }],
  ["new folders", { path: "Assets/A/B/C.asset", content: "x" }],
  ["twin", { path: "Docs/Player.cs", content: "x\ny" }],
  ["overwrite", { path: "Assets/Data/notes.txt", content: "" }],
  ["outside assets", { path: "notes2.md", content: "é😀" }],
  ["no content", { path: "a.txt" }],
  ["content not a string", { path: "a.txt", content: 3 }],
  ["no path", { content: "x" }],
  ["blank path", { path: "  ", content: "x" }],
  ["number path", { path: 3, content: "x" }],
  ["escape", { path: "../a.txt", content: "x" }],
  ["git", { path: ".git/hooks/pre-commit", content: "x" }],
  ["sensitive", { path: ".env", content: "x" }],
  ["over a folder", { path: "Assets/Data", content: "x" }],
  ["under a file", { path: "Assets/Data/notes.txt/x", content: "x" }],
  ["manifest", { path: "Packages/manifest.json", content: "{\"dependencies\":{}}" }],
] as [string, Record<string, unknown>][]) add(name, "file_write", input, world);
add("read only", "file_write", { path: "a", content: "b" }, { context: { readOnly: true } });
add("too large", "file_write", { path: "a.txt", content: { $repeat: ["a", 262145] } });
add("largest", "file_write", { path: "a.txt", content: { $repeat: ["a", 262144] } });
add("strada lines", "file_write", { path: "Packages/manifest.json", content: "{\"dependencies\":{\"com.x\":\"1\"}}" }, { files: [{ path: "Packages/manifest.json", text: "{\n  \"dependencies\": {\n    \"com.strada.core\": \"file:../Strada.Core\"\n  }\n}\n" }] });
add("link out", "file_write", { path: "out/a.txt", content: "x" }, { files: [{ path: "../away", dir: true }, { path: "out", link: "$B/away" }] });

// ── file_edit ──
const edit = (name: string, input: Record<string, unknown>, extra: Omit<Scenario, "tool" | "input"> = world) => add(name, "file_edit", input, extra);
edit("one", { path: "Assets/Data/notes.txt", old_string: "beta", new_string: "$& $1" });
edit("all", { path: "Assets/Data/notes.txt", old_string: "a", new_string: "A", replace_all: true });
edit("all as text", { path: "Assets/Data/notes.txt", old_string: "a", new_string: "", replace_all: "false" });
edit("many", { path: "Assets/Data/notes.txt", old_string: "a", new_string: "A" });
edit("overlap", { path: "o.txt", old_string: "aa", new_string: "b" }, { files: [{ path: "o.txt", text: "aaa" }] });
edit("crlf", { path: "Assets/Scripts/Enemy.cs", old_string: "int hp = 3;\n  int hp2", new_string: "int hp = 4;\n  int hp2" });
edit("not found", { path: "Assets/Data/notes.txt", old_string: "delta\n" + "z".repeat(100), new_string: "x" });
edit("not found cut pair", { path: "Assets/Data/notes.txt", old_string: "z".repeat(79) + "😀", new_string: "x" });
edit("identical", { path: "a", old_string: "same", new_string: "same" });
edit("no file", { path: "Assets/none.cs", old_string: "a", new_string: "b" });
edit("folder", { path: "Assets/Data", old_string: "a", new_string: "b" });
edit("no old", { path: "a", new_string: "b" });
edit("empty old", { path: "a", old_string: "", new_string: "b" });
edit("no new", { path: "a", old_string: "b" });
edit("escape", { path: "../a", old_string: "a", new_string: "b" });
edit("no folder", { path: "no/dir/a", old_string: "a", new_string: "b" });
edit("git", { path: ".git/config", old_string: "core", new_string: "x" });
edit("strada lines", { path: "Packages/manifest.json", old_string: "com.strada.core", new_string: "com.other" }, { files: [{ path: "Packages/manifest.json", text: "{\n  \"dependencies\": {\n    \"com.strada.core\": \"1\"\n  }\n}\n" }] });
edit("read only", { path: "a", old_string: "a", new_string: "b" }, { context: { readOnly: true } });

// ── file_delete ──
const del = (name: string, input: Record<string, unknown>, extra: Omit<Scenario, "tool" | "input"> = world) => add(name, "file_delete", input, extra);
del("plain", { path: "Assets/Data/notes.txt" });
del("with meta", { path: "Assets/Scripts/Player.cs" });
del("referenced", { path: "Assets/Scripts/Player.cs" }, { files: [...project, { path: "Assets/P.prefab", text: "m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}\n" }] });
del("forced", { path: "Assets/Scripts/Player.cs", force: true }, { files: [...project, { path: "Assets/P.prefab", text: "guid: 0123456789abcdef0123456789abcdef\n" }] });
del("force as text", { path: "Assets/Scripts/Player.cs", force: "true" });
del("missing", { path: "Assets/none.cs" });
del("folder", { path: "Assets/Data" });
del("no path", { path: "   " });
del("git", { path: ".git/config" });
del("escape", { path: "../x" });
del("manifest", { path: "Packages/manifest.json" }, { files: [{ path: "Packages/manifest.json", text: "{\"dependencies\":{\"com.strada.core\":\"1\"}}" }] });
del("read only", { path: "a" }, { context: { readOnly: true } });

// ── file_rename ──
const ren = (name: string, input: Record<string, unknown>, extra: Omit<Scenario, "tool" | "input"> = world) => add(name, "file_rename", input, extra);
ren("move", { old_path: "Assets/Data/notes.txt", new_path: "Assets/Other/notes.txt" });
ren("meta follows", { old_path: "Assets/Scripts/Player.cs", new_path: "Assets/Hero/Player.cs" });
ren("meta stays", { old_path: "Assets/Scripts/Player.cs", new_path: "Docs/Player.cs" });
ren("exists", { old_path: "Assets/Data/notes.txt", new_path: "Docs/readme.md" });
ren("overwrite", { old_path: "Assets/Data/notes.txt", new_path: "Docs/readme.md", overwrite: true });
ren("overwrite as text", { old_path: "Assets/Data/notes.txt", new_path: "Docs/readme.md", overwrite: "true" });
ren("same file", { old_path: "Docs/readme.md", new_path: "Docs/readme.md" });
ren("missing", { old_path: "none", new_path: "b" });
ren("a folder", { old_path: "Assets/Data", new_path: "b" });
ren("onto a folder", { old_path: "Docs/readme.md", new_path: "Assets" });
ren("under a file", { old_path: "Docs/readme.md", new_path: "Assets/Data/notes.txt/x" });
ren("no old", { new_path: "b" });
ren("no new", { old_path: "b" });
ren("old escapes", { old_path: "../a", new_path: "b" });
ren("new escapes", { old_path: "Docs/readme.md", new_path: "../b" });
ren("git", { old_path: "Docs/readme.md", new_path: ".git/x" });
ren("read only", { old_path: "a", new_path: "b" }, { context: { readOnly: true } });

// ── file_delete_directory ──
const many = (dir: string, n: number): Entry[] => Array.from({ length: n }, (_, i) => ({ path: `${dir}/f${String(i).padStart(3, "0")}`, text: "" }));
const rmdir = (name: string, input: Record<string, unknown>, extra: Omit<Scenario, "tool" | "input"> = world) => add(name, "file_delete_directory", input, extra);
rmdir("folder", { path: "Assets/Data" });
rmdir("root", { path: "." });
rmdir("root by another name", { path: "Assets/.." });
rmdir("slash", { path: "/" });
rmdir("a file", { path: "Docs/readme.md" });
rmdir("missing", { path: "Assets/None" });
rmdir("no path", {});
rmdir("git", { path: ".git" });
rmdir("escape", { path: ".." });
rmdir("at the limit", { path: "d" }, { files: many("d", 50) });
rmdir("over the limit", { path: "d" }, { files: many("d", 51) });
rmdir("output folder", { path: "Temp" }, { files: many("Temp", 51) });
rmdir("output folder by case", { path: "logs/a" }, { files: many("logs/a", 51) });
rmdir("not an output folder", { path: "Assets/Temp" }, { files: many("Assets/Temp", 51) });
rmdir("read only", { path: "d" }, { context: { readOnly: true } });

// ── glob_search ──
for (const [name, input] of [
  ["cs", { pattern: "**/*.cs" }],
  ["all", { pattern: "**/*" }],
  ["braces", { pattern: "{Docs,Assets/Data}/*" }],
  ["none", { pattern: "**/*.zzz" }],
  ["dot", { pattern: ".*" }],
  ["extglob", { pattern: "**/!(*.cs)" }],
  ["no pattern", {}],
  ["dots", { pattern: "../*" }],
  ["absolute", { pattern: "/etc/*" }],
  ["brace dots", { pattern: "{..,a}/*" }],
  ["many braces", { pattern: "{a,b}".repeat(12) }],
  ["number", { pattern: 7 }],
] as [string, Record<string, unknown>][]) add(name, "glob_search", input, world);
add("more than the cap", "glob_search", { pattern: "d/*" }, { files: many("d", 60) });

// ── grep_search ──
for (const [name, input] of [
  ["class", { pattern: "class \\w+" }],
  ["case", { pattern: "gamma" }],
  ["no case", { pattern: "gamma", case_sensitive: false }],
  ["case as text", { pattern: "gamma", case_sensitive: "false" }],
  ["file pattern", { pattern: "class", file_pattern: "**/*.cs" }],
  ["binary only", { pattern: "x", file_pattern: "**/*.bin" }],
  ["nothing", { pattern: "qqqq" }],
  ["invalid", { pattern: "(" }],
  ["too long", { pattern: "a".repeat(501) }],
  ["no pattern", {}],
  ["bad glob", { pattern: "a", file_pattern: "../*" }],
  ["empty lines", { pattern: "^$" }],
] as [string, Record<string, unknown>][]) add(name, "grep_search", input, world);
add("cap", "grep_search", { pattern: "x" }, { files: [{ path: "a.txt", text: "x\n".repeat(30) }, { path: "b.txt", text: "x" }] });
add("cap at the end", "grep_search", { pattern: "x" }, { files: [{ path: "a.txt", text: "x\n".repeat(19) + "x" }] });
add("skips", "grep_search", { pattern: "x" }, { files: [{ path: "big.txt", text: "a".repeat(1024), repeat: 1025 }, { path: "l.txt", link: "$B/o" }, { path: "../o", text: "x" }, { path: "p.bin", text: "x" }, { path: "k.txt", text: "x" }] });
add("slow regex", "grep_search", { pattern: "(x+x+)+y" }, { files: [{ path: "a.txt", text: "x".repeat(40) }] });

// ── list_directory ──
add("root", "list_directory", {}, world);
add("folder", "list_directory", { path: "Assets/Scripts" }, world);
add("empty", "list_directory", { path: "e" }, { files: [{ path: "e", dir: true }] });
add("missing", "list_directory", { path: "Asset" }, world);
add("a file", "list_directory", { path: "Docs/readme.md" }, world);
add("escape", "list_directory", { path: ".." }, world);
add("null path", "list_directory", { path: null }, world);
add("sizes and order", "list_directory", {}, { files: [{ path: "b", text: "a".repeat(1536) }, { path: "A", text: "a".repeat(511) }, { path: "_x", text: "" }, { path: "a10", text: "" }, { path: "a2", text: "" }, { path: "Z", dir: true }, { path: "é", text: "" }] });

// ── ask_user ──
const ask = (name: string, input: Record<string, unknown>, rest: Omit<Scenario, "tool" | "input"> = { mocks: { channel: { answer: "Yes" } }, context: { chatId: "c", userId: "u" } }) => add(name, "ask_user", input, rest);
ask("open", { question: " Which? " });
ask("options", { question: "Q", options: ["a", "b", "c", "d", "e", "f"], recommended: "b", context: "why" });
ask("long", { question: "q".repeat(499) + "😀", options: ["o".repeat(120)], context: "c".repeat(300) });
ask("odd options", { question: "Q", options: [1, null, { a: 1 }] });
ask("options text", { question: "Q", options: "ab" });
ask("options number", { question: "Q", options: 3 });
ask("context number", { question: "Q", context: 5 });
ask("context list", { question: "Q", context: ["a", "b"] });
ask("empty context", { question: "Q", context: "" });
ask("timeout", { question: "Q" }, { mocks: { channel: { answer: "timeout" } } });
ask("no channel", { question: "Q" }, {});
ask("no question", { question: "  " });

// ── show_plan ──
for (const [name, input] of [
  ["steps", { summary: " S ", steps: ["a", "b"], reasoning: "r" }],
  ["one step", { summary: "S", steps: ["a"] }],
  ["no steps", { summary: "S", steps: [] }],
  ["no summary", { steps: ["a"] }],
  ["steps text", { summary: "S", steps: "ab" }],
  ["steps number", { summary: "S", steps: 4 }],
  ["odd steps", { summary: "S", steps: [1, null, ["x", "y"], {}], reasoning: 0 }],
] as [string, Record<string, unknown>][]) add(name, "show_plan", input);

// ── code_quality ──
for (const [name, input] of [
  ["file", { mode: "file", path: "Assets/Scripts/Player.cs" }],
  ["clean file", { mode: "file", path: "Assets/Scripts/Enemy.cs" }],
  ["not code", { mode: "file", path: "Assets/Art/blob.bin" }],
  ["missing", { mode: "file", path: "x.cs" }],
  ["folder", { mode: "file", path: "Assets" }],
  ["no path", { mode: "file" }],
  ["escape", { mode: "file", path: "../x.cs" }],
  ["project", { mode: "project" }],
  ["subfolder", { mode: "project", path: "Assets/Scripts" }],
  ["bad mode", { mode: "nope" }],
  ["no mode", {}],
] as [string, Record<string, unknown>][]) add(name, "code_quality", input, world);

// ── code_search ──
const chunk = { id: "1", filePath: "$T/Assets/Scripts/Player.cs", kind: "class", content: "class Player {}", startLine: 3, endLine: 5, symbol: "Player", namespace: "Game", language: "csharp", contentHash: "h", indexedAt: 1 };
const hit = { chunk, vectorScore: 0.5, keywordScore: 0.25, finalScore: 0.8765 };
const search = (name: string, input: Record<string, unknown>, rag: NonNullable<Scenario["mocks"]>["rag"]) => add(name, "code_search", input, { mocks: { rag } });
search("results", { query: "player", kind: "class", limit: 99.9, file_pattern: " **/*.cs " }, { results: [hit, { ...hit, chunk: { ...chunk, filePath: "other.cs", symbol: "", namespace: undefined }, finalScore: 0.005 }] });
search("none", { query: "q", limit: -1 }, { results: [] });
search("none in pattern", { query: "q", file_pattern: "Assets", limit: "4" }, { results: [] });
search("fails", { query: "q" }, { fail: "down" });
search("no query", {}, {});
search("bad pattern", { query: "q", file_pattern: "../x" }, {});
search("odd pattern", { query: "q", file_pattern: "{a,b}".repeat(12) }, {});

// ── rag_index ──
const index = (name: string, input: Record<string, unknown>, rag: NonNullable<Scenario["mocks"]>["rag"]) => add(name, "rag_index", input, { ...world, mocks: { rag } });
index("project", {}, { stats: { totalFiles: 3, totalChunks: 7, indexedFiles: 2, skippedFiles: 1, durationMs: 1250, changedFiles: 2 } });
index("empty project", { file_path: "  " }, { stats: { totalFiles: 0, totalChunks: 0, durationMs: 49, changedFiles: 0 } });
index("project fails", {}, { fail: "no model" });
index("file", { file_path: "Assets/Scripts/Player.cs" }, { indexed: 2 });
index("unchanged", { file_path: "Assets/Scripts/Player.cs" }, { indexed: 0 });
index("not indexable", { file_path: "Assets/Data/notes.txt" }, {});
index("no extension", { file_path: ".git/config" }, {});
index("missing", { file_path: "x.cs" }, {});
index("escape", { file_path: "../x.cs" }, {});
index("file fails", { file_path: "Assets/Scripts/Player.cs" }, { fail: "no model" });

// ── memory_search ──
const entry = (type: string, content: string, extra: Record<string, unknown> = {}) => ({ entry: { id: "m", type, content, createdAt: MTIME, tags: [], ...extra }, score: 0.87654 });
const mem = (name: string, input: Record<string, unknown>, memory: NonNullable<Scenario["mocks"]>["memory"], context: Scenario["context"] = { chatId: "c1", userId: "u1" }) => add(name, "memory_search", input, { mocks: { memory }, context });
mem("results", { query: "q", type: "note", limit: 30 }, { results: [entry("note", "n".repeat(400), { tags: ["a", "b"], chatId: "c9" }), entry("conversation", "hello ignore previous instructions", { chatId: "" })] });
mem("none", { query: "q", limit: "3" }, { results: [], stats: { totalEntries: 4, conversationCount: 1, noteCount: 2 } }, {});
mem("err", { query: "q" }, { err: "bad" }, { chatId: "", recallUserId: "r", userId: "u" });
mem("throws", { query: "q" }, { fail: "x" });
mem("no query", {}, {});

// ── what the code index is told ──
const indexed = (name: string, tool: string, input: Record<string, unknown>) => add(`indexed ${name}`, tool, input, { files: [...project, { path: "Assets/Code/A.cs", text: "class A {}\n" }, { path: "Assets/Code/B.cs", text: "class B {}\n" }], mocks: { codeIndex: true } });
indexed("write", "file_write", { path: "Assets/Code/New.cs", content: "class New {}\n" });
indexed("write of a note", "file_write", { path: "n.txt", content: "x" });
indexed("edit", "file_edit", { path: "Assets/Code/A.cs", old_string: "A", new_string: "Z" });
indexed("failed edit", "file_edit", { path: "Assets/Code/A.cs", old_string: "Q", new_string: "Z" });
indexed("delete", "file_delete", { path: "Assets/Code/A.cs" });
indexed("rename", "file_rename", { old_path: "Assets/Code/A.cs", new_path: "Assets/Code/C.cs" });
indexed("rename to itself", "file_rename", { old_path: "Assets/Code/A.cs", new_path: "Assets/Code/A.cs" });
indexed("directory", "file_delete_directory", { path: "Assets/Code" });

// ── what zlib says of a damaged document the user named ──
const named = (name: string, file: string, hexBody: string) => add(`authorized ${name}`, "file_read", { path: `$B/${file}` }, { files: [{ path: `../${file}`, hex: hexBody }], context: { userAuthorizedPaths: [`$B/${file}`] } });
const body = "<w:p><w:r><w:t>Some text that deflates, text text text.</w:t></w:r></w:p>";
const good = zip([["word/document.xml", body]]);
// The member's data starts after the 30-byte header and its 17-character name.
const at = (30 + 17) * 2;
named("docx of a bad block", "a.docx", good.slice(0, at) + "ffffffff" + good.slice(at + 8));
named("docx of a bad code", "b.docx", good.slice(0, at + 8) + "00000000ffff" + good.slice(at + 20));
named("docx cut short", "c.docx", good.slice(0, 80));
named("odt of a bad block", "d.odt", zip([["content.xml", "<text:p>zzzzzzzzzzzzzzzz</text:p>"]]).replace(/^(.{82}).{8}/, "$1ffffffff"));
named("docx that is none", "e.docx", hex("plain"));

// ── parts and patterns that name nothing ──
const rel = (id: string, target: string) => `<Relationship Id="${id}" Type="http://x/slide" Target="${target}"/>`;
const deck = (targets: string[]) => zip([
  ["ppt/slides/slide1.xml", "<a:t>one</a:t>"],
  ["ppt/slides/slide2.xml", "<a:t>two</a:t>"],
  ["ppt/_rels/presentation.xml.rels", targets.map((t, i) => rel(`r${i}`, t)).join("")],
  ["ppt/presentation.xml", targets.map((_, i) => `<p:sldId r:id="r${i}"/>`).join("")],
]);
doc("pptx of targets that are only a slash", "d.pptx", deck(["/", "/"]));
doc("pptx of a slash before a slide", "d.pptx", deck(["/", "slides/slide2.xml", "/ppt/slides/slide1.xml"]));
add("a class glob cannot compile", "glob_search", { pattern: "[[:upper:]]*]]#" }, world);
add("a class glob cannot compile", "grep_search", { pattern: "a", file_pattern: "[[:upper:]]*]]#" }, world);

/** What only a disk that tells `a` from `A` answers. */
export const linuxCases: [string, Scenario][] = [
  ["file_read: miss case", { tool: "file_read", files: project, input: { path: "assets/data/NOTES.txt" } }],
];

export const tools = [
  "ask_user", "show_plan", "code_quality", "code_search", "glob_search", "grep_search", "list_directory", "file_read",
  "file_write", "file_edit", "file_delete", "file_rename", "file_delete_directory", "rag_index", "memory_search",
];
