// Records the checker's own cases: what the inputs of `inputs.ts` do not reach.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-extensions/W7-EXT2/checker.ts \
//     rust/fixtures/sb-extensions/W7-EXT2/checker.json
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { run } from "./world.js";

const record = recorder("sb-extensions/W7-EXT2");
const rand = random(Number(process.env.SB_SEED ?? 77));
let count = 0;
const add = (op: string, input: any) => record.caseAsync(`${op}-${count++}`, op, input, () => run[op]!(input));
const pick = <T>(list: readonly T[]): T => list[Math.floor(rand() * list.length)]!;
const many = <T>(n: number, make: (i: number) => T) => Array.from({ length: n }, (_, i) => make(i));
const upto = (n: number) => Math.floor(rand() * n);
const plain = (tool: string, input: any) => add("plain", { tool, input });

// ── json: texts made of pieces, most of them wrong ──
const pieces = ["{", "}", "[", "]", ",", ":", "\"", "\"a\"", "\"b\":", "\"\\u00", "\\", "\\u12G4", "\\x", "\\\ud800", "\\ü", "\ud800", "\udc00", "😀", "ü", " ", "\t", "\r\n", "\r", "\n", "\u2028", "\u00a0", "\ufeff", "\u0000", "\u001f", "\u007f", "-", "+", "0", "00", "1", "1.", ".5", "1e", "1e+", "1.5E-3", "tru", "true", "nul", "null", "fals", "NaN", "Infinity", "undefined", "[object Object]", "'", "/", "//x"];
for (let i = 0; i < 700; i++) await plain("json_format", { json: many(1 + upto(9), () => pick(pieces)).join(""), minify: rand() < 0.5 });
for (const json of [
  "NaN", "Infinity", "undefined", "[object Object]", " NaN", "NaN ", "-Infinity", "-NaN", "\"", "\"\\", "\"\\u", "\"\\u1", "\"\\u12\"", "\"a\\", " ", "\n\n", "-", "-a", "- 1", "1 2", "01", "-01", "1.e1", "1e5.", "{\"a\"", "{\"a\":", "{\"a\":1", "{\"a\":1,", "{\"a\":1,}", "[1,", "[1,]", "[,]", "{,}", "{a:1}", "{'a':1}",
  "[1\r\n,\r2,\n\n x]", "a".repeat(20), "a".repeat(21), "[" + " ".repeat(8) + "x", "[" + " ".repeat(9) + "x" + " ".repeat(9), "[" + " ".repeat(9) + "x" + " ".repeat(10), "[" + " ".repeat(10) + "x" + " ".repeat(9), "[" + " ".repeat(9) + "\ud83d\ude00" + " ".repeat(9) + "\ud83d\ude00]", "[" + "😀".repeat(12) + "]",
  "{\"b\":1,\"a\":2,\"b\":3,\"4294967295\":1,\"4294967294\":2,\"07\":3,\"7\":4,\"-1\":5,\"1.5\":6}", "{\"__proto__\":1,\"__proto__\":2}",
  "[1e21,1e20,123456789012345680000,1e-6,1e-7,5e-324,2.2250738585072014e-308,1.7976931348623157e308,1.7976931348623159e308,-1e400,0.1e-400,9007199254740993,4.35,100000000000000000000000]", "\"\\u2028\\u2029\\u007f\\b\\f\\v\"", "\"\\u2028\\u2029\\u007f\\b\\f\\/\\u001F\\udFFf\\uD83D\\uDE00\"", `0.${"3".repeat(400)}`, "9".repeat(320), "[[],{},[[]],[{}],{\"a\":[]},{\"\":{}}]",
]) for (const minify of [true, false]) await plain("json_format", { json, minify });
const nest = (n: number, leaf: string) => "[".repeat(n) + leaf + "]".repeat(n);
await plain("json_format", { json: nest(600, "{\"a\":[]}") });
await plain("json_format", { json: "[1" + ",".repeat(1) + "[".repeat(3000), minify: true });

const members = ["__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__", "__proto__", "constructor", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "toString", "valueOf"];
for (const m of members) {
  for (const path of [m, `__proto__.${m}`, `${m}.x`, `a.${m}.y`, `${m}[0]`]) await plain("json_query", { json: "{\"a\":{}}", path });
  await plain("json_diff", { a: "{}", b: `{"${m}":{"${m}":1}}` });
  await plain("json_diff", { a: `{"${m}":[]}`, b: `{"x":{"${m}":null}}` });
  await plain("json_diff", { a: `{"x":{"${m}":"s"}}`, b: "{\"x\":{\"__proto__\":{\"q\":[1]}}}" });
}
for (const [json, path] of [
  ["[[1,2],[3,4]]", "[1].[0]"], ["[[1,2],[3,4]]", "[1][0]"], ["{\"a\\nb\":[5]}", "a\nb[0]"], ["{\"a\":[5]}", "a[0]\n"], ["{\"a]\":[5]}", "a][0]"], ["{\"a\":[5]}", "a[ 0]"], ["{\"a\":[5]}", "a[٠]"], ["{\"a\":[5]}", "a[000]"],
  ["[1]", `[${"9".repeat(310)}]`], ["{}", `[${"9".repeat(310)}]`], ["null", `[${"9".repeat(25)}]`], ["[1]", "[1000000000000000000000]"], ["[1]", "[9007199254740993]"], ["[1]", "length"], ["\"text\"", "length"], ["\"text\"", "[0]"], ["7", "toFixed"], ["true", "x"], ["null", "\ud800"], ["[]", "\ud800"], ["{\"\\ud800\":\"\\udc00\"}", "\ud800"], ["{\"\\ud800\":[\"\\udc00\"]}", "\ud800"], ["{\"ü\":-0}", "ü"], ["{\"a\":1e21}", "a"], ["{\"a\":-1e400}", "a"], ["{\"a\":\"\"}", "a"], ["{\"a\":{\"\":1}}", "a."], ["{\"0\":\"z\"}", "0"], ["{\"0\":\"z\"}", "[0]"], ["[null]", "[0].x"], ["[null]", "[0]"], ["{\"a.b\":1}", "a.b"], ["{\"a[x]\":1}", "a[x]"],
] as const) await plain("json_query", { json, path });
for (const [a, b] of [
  ["0", "-0"], ["1", "1.0"], ["1e400", "2e400"], ["\"a\"", "\"b\""], ["\"\\ud800\"", "\"\\ud801\""], ["null", "0"], ["null", "null"], ["[]", "{}"], ["[]", "[[]]"], ["{}", "null"], ["true", "\"true\""],
  ["{\"\":{\"\":1}}", "{\"\":{\"\":2}}"], ["{\"\":[1]}", "{\"\":[2]}"], ["{\"\":[1,2]}", "{\"\":[1]}"], ["{\"\":1}", "{}"], ["{\"\\ud800\":1}", "{\"\\ud800\":{\"\\udc00\":[1]}}"], ["[[1,[2]]]", "[[1,[3,4]]]"],
  ["{\"2\":0,\"b\":0,\"1\":0}", "{\"3\":0,\"a\":0,\"0\":0}"], ["{\"a.b\":{\"c[0]\":1}}", "{\"a.b\":{\"c[0]\":2}}"], ["x", "y"], ["{}", "\ud800"], ["{", "\ud800"],
]) await plain("json_diff", { a, b });
const wrapped = (inner: string) => `{"k":${"{\"k\":".repeat(49)}${inner}${"}".repeat(49)}}`;
await plain("json_diff", { a: wrapped("{\"x\":[1],\"y\":1,\"z\":0}"), b: wrapped("{\"x\":[2],\"y\":2,\"w\":0}") });
await plain("json_diff", { a: wrapped("{\"x\":[1],\"y\":1,\"z\":0}"), b: wrapped("{\"x\":[1],\"y\":1,\"z\":0}") });
// The limit of a thousand is met inside a nested value, with and without anything left.
const row = (n: number, v: number) => `[${many(n, () => v).join(",")}]`;
for (const [left, tail] of [[1000, ""], [1000, ",[0]"], [999, ",[0],[0]"], [1000, ",7"]] as const) {
  await plain("json_diff", { a: `[${row(left, 0)}${tail}]`, b: `[${row(left, 1)}${tail === ",7" ? tail : tail.replaceAll("0", "1")}]` });
}

for (const message of ["\ud800", "x\n", null, [], "a\u0000b"]) await plain("echo", { message });

// ── gh ──
const ok = { stdout: "ok", stderr: "", exit: 0 };
const gh = (tool: string, args: any, answer: any = ok, project: any = "$T/project", files: any[] = []) => add("gh", { tool, input: { args }, project, gh: answer, files });
for (const args of [
  "--json=", "--json ''", "--json=''", "''", "--=x", "--json==a=b", "--json a --json b", "-q=x", "-q .x", "-qx", "--jq='.[] | \"x\"'", "--jq=\"a'b\"'c\"d'", "--search \"is:open\nlabel:bug\"", "--search 'a'\"b\"c", "--search \"a\" \"b\"", "--search 'a' '", "--search \"a'b", "--conflict-status=", "--conflict-status=1", "-c=1", "-c x", "-c -c", "--jq --web", "--limit -5", "--limit=", "-L", "-L ''", "valueOf", "'--json' x", "--js\"on\" x", "'--json=a b'", "\"-t\" 'x y'", "--jq \ud800", "--jq ü😀", "--jq \"\u2028\"", "--search a\u0085b", "--search a\u180eb", "--search a\u200bb", "\u2003--jq\u3000x\u2028", "--jq '\u0000'", "--jq \"it's\u0000\"", "--jq '\"it`\u0000'", "--jq '\"`\u0000'\"'\"", "--jq 'a\\b\n\u0000\u0001\u007f'", "--jq '\ud800\u0000'", `--jq '${"x".repeat(200)}\u0000'`, "--template '{{range .}}{{.title}}{{end}}'", "-s all -l bug -a me -A you -m v1 -S x -L 3", "--state all --label=a --label=b", "--branch main", "-b main", "--help", "-h", "-", "--",
]) for (const tool of ["gh_pr_status", "gh_issue_list", "gh_repo_view"]) await gh(tool, args);
for (const args of [null, true, [], {}, ["--web"], "", " \n"]) await gh("gh_issue_list", args);
for (const answer of [{ stdout: "\ufeffx", stderr: "", exit: 0 }, { stdout: " \n", stderr: "warn", exit: 0 }, { stdout: "o", stderr: " ", exit: 3 }, { stdout: "", stderr: "", exit: 127 }, { stdout: "a\u0000b\r\n", stderr: "", exit: 255 }]) await gh("gh_issue_list", undefined, answer);
await gh("gh_pr_status", "", ok, "$T/a-file", [["a-file", "x"]]);
await gh("gh_pr_status", "", ok, "$T/linked", [["linked", { link: "$T/project" }]]);
await gh("gh_pr_status", "", ok, "$T/pro\u0000ject");
await gh("gh_pr_status", "--jq '\u0000'", ok, "$T/pro\u0000ject");
await gh("gh_pr_status", "", ok, "$T/with space ü", [["with space ü", null]]);

// ── files ──
const search = (files: any[], pattern: any, directory: any = ".", project?: string) => add("files", { tool: "file_line_search", files, input: { directory, pattern }, ...(project === undefined ? {} : { project }) });
const text = [["project/f", "a😀b\n😀\nü x\r\n\u2028sep\u2028\nx\\y\n[z]\n\u00a0 pad \ufeff\ntab\tend\nÀé\nK\u212a\n"]];
for (const pattern of [
  "\ud83d", "\\ud83d", "[\ud83d]", "\ude00$", "^.\\ude00", "a.b", "a..b", "\\\ude00", "\\\\y", "\\\\\ud800", "[^\ud83d]\ude00", "\ud83d\\ude00", "\\ud83d\ude00", "\\u{1F600}", "u{2}", "\\p{L}", "\\x", "\\c", "\\cJ", "[\\b]", "\\0", "\\8", "\\1", "(?=x)*", "x{,2}", "x{1", "]", "}", "\\k", "\\-", "\\s$", "^\\s", "\\S\\r", "\r", ".\r", "\\bé", "\\W", "\\w$", "k", "[K-\u212a]", "$^", "(?!x)", "(?<!a)😀", "(?:)", "(a)|b", "(?i:a)", "(?i:k)", "(?-i:A)", "(?<n>a)|(?<n>b)",
  "[\ud800", "(\ud800", "\ud800(", "\ud800*?+", "[b-a]", "[\ud801-\ud800]", "(?<a", "(?<1>x)", "(?<n>x)(?<n>y)", "(?<n>x)\\k<m>", "\\k<n>(?<n>x)", "a**", "+", "?", "a{2,1}", "(?", "(?x)", "(?:", ")", "\\", "[\\", "/", "[/", "a/(", "\n(", "\u2028[", "(?<\ud800>x)", "(?ii:x)", "(?-:x)", "{1}", "a{1}{2}", "^*", "\\b+", "(?<=a)+", "x{99999999999999999999}", "x{2}{", "[\\d-z]", "[z-\\d]", "\\u{", "[]", "[^]",
]) await search(text, pattern);
const syntax = ["a", "b", "\ud83d", "\ude00", "😀", ".", "^", "$", "(", ")", "(?:", "(?=", "(?<!", "(?<n>", "\\k<n>", "[", "]", "[^", "-", "|", "*", "+", "?", "{1,2}", "{0}", "\\", "\\1", "\\b", "\\d", "\\w", "\\s", "\\u0061", "\\x62", "{", "}", ","];
for (let i = 0; i < 400; i++) await search([["project/f", many(1 + upto(5), () => many(upto(7), () => pick(["a", "b", "1", " ", "😀", "\ud83d\ude01", "-", "]", "aa", "{"])).join("")).join("\n")]], many(1 + upto(6), () => pick(syntax)).join(""));
await search(many(12, (i) => [`project/same${i}/x`, { repeat: "a", times: 10 }]), "a");
await search([["project/d/one", "x\nyx"], ["project/two", "y"]], "x", "$T/project/d");
await search([["project/f", "x"]], "x", "f");
await search([["project/f", ""], ["project/g", "\n"]], "^$");
await search([["project/.env.local", "x"], ["project/.ssh/id_rsa", "x"], ["project/a.pem", "x"], ["project/credentials.json", "x"], ["project/ok.txt", "x"], ["project/l", { link: "$T/project/ok.txt" }], ["project/node_modules/m.js", "x"], ["project/.git/config", "x"]], "x");
await search([["project/big1", { repeat: "a", times: 1048577 }], ["project/small", "a"]], "a");
await search([["project/f", "a".repeat(40)]], "^(a|aa)+$");
await search([["project/f", { repeat: "ab", times: 100000 }]], "^(?:ab)*$");
await search([["project/f", { repeat: "ab", times: 100000 }]], "^(ab|b)*$");
await search([["project/f", " \u00a0\ufeff" + "😀".repeat(200) + " \u3000"]], "😀");
await search([["project/f", "é".repeat(399) + "😀"]], "é");
for (const [dir, project] of [["../project/f/..", undefined], ["./", "$T/project/"], ["$T/project", "$T/link"], [".", "$T/link"], ["ü", undefined], ["~", undefined], ["", undefined], [" ", undefined]] as const) {
  for (const tool of ["file_line_search", "file_find_large", "unity_find_scripts"]) await add("files", { tool, files: [["link", { link: "$T/project" }], ["project/ü/a.cs", "x"], ["project/f/b.cs", "xx"]], input: { directory: dir, pattern: "x", minSizeKb: 0 }, ...(project === undefined ? {} : { project }) });
}
for (const minSizeKb of [1e305, 1e308, 1e19, 1e18, 9.765625e17, 1048576, 1048575.99, 1023.96, 0.0009765625, 0.0001, -0.0001, -0, -1e10, 0.3, true, "", [1]]) {
  await add("files", { tool: "file_find_large", files: [["project/a", ""], ["project/d/b", "123"], ["project/c", { repeat: "a", times: 1023949 }], ["project/l", { link: "$T/project/c" }]], input: { directory: ".", minSizeKb } });
}
// One line of Rust's half-to-even against `toFixed`: 1.25 KB, 1.35 KB and their neighbours.
for (const times of [1075, 1126, 1127, 1177, 1280, 1382, 1383, 1484, 1587, 10189, 1048525, 1048524, 1101005, 1153434, 1310720, 5505024]) {
  await add("files", { tool: "file_stats", files: [["project/f", { repeat: " ", times }]], input: { path: "f" } });
}
for (const body of ["", "\n", "\r", " a\u0085b\u200bc\u180ed\ufeffe\u2029f ", "\u0000", "a\u000bb\u000cc"]) await add("files", { tool: "file_stats", files: [["project/f", body]], input: { path: "f" } });
for (const bytes of [[0xf0, 0x9f, 0x98], [0xe2, 0x28, 0xa1], [0xed, 0xa0, 0x80], [0xf4, 0x90, 0x80, 0x80], [0xc0, 0x80, 0x20, 0xff], [0xf0, 0x80, 0x41], [0xef, 0xbb]]) {
  await add("files", { tool: "file_stats", files: [["project/f", { bytes }]], input: { path: "f" } });
  await search([["project/f", { bytes }]], ".");
}
await add("files", { tool: "unity_find_scripts", files: many(30, (i) => [`project/${pick(["B", "a", "_", "ü", "Z", "\uffee", "😀", "1", "10", " "])}${i}${pick(["", "/x", "-"])}.cs`, ""]), input: { directory: "." } });
await add("files", { tool: "unity_find_scripts", files: [["project/dir.cs/in.cs", ""], ["project/l.cs", { link: "$T/project/dir.cs/in.cs" }], ["project/two\nlines.cs", ""]], input: { directory: "." } });
await add("files", { tool: "unity_list_scenes", files: [["project/a.unity", ""]], input: { directory: "a.unity" } });
await add("files", { tool: "unity_list_scenes", files: [["project/a.unity", ""], ["project/deep/" + "d/".repeat(21) + "b.unity", ""]], input: { directory: "." } });

// ── system ──
const facts = { uptime: 1, loadavg: [0, 0, 0], cpus: ["c"], total: 1, free: 1, interfaces: [] as any[] };
const df = { stdout: "h\nrow\n", exit: 0 };
const system = (tool: string, over: any, answer: any = df) => add("system", { tool, facts: { ...facts, ...over }, df: answer });
const v4 = (n: number) => ["IPv4", `10.0.0.${n}`, false];
await system("system_network", { interfaces: [["eth0", [v4(1)]], ["10", [v4(2)]], ["2", [v4(3), v4(4)]], ["02", [v4(5)]]] });
await system("system_network", { interfaces: [["4294967295", [v4(1)]], ["4294967294", [v4(2)]], ["0", [["IPv6", "::1", true]]], ["-1", [v4(3)]]] });
for (const uptime of [86400.5, 59.9999999, 0.999, 3600, 604800, 1e21, -0.5, -90000, 4503599627370496.5]) await system("system_uptime", { uptime, loadavg: [uptime, 1.335, 1e-7] });
for (const loadavg of [[0.615, 1.255, 8.345], [1e21, 123456789.125, 0.045], [-0, -0.001, -1.005]]) await system("system_uptime", { loadavg });
for (const [total, free] of [[8589934592, 9663676416], [1e22, 1], [5368709.12, 0], [16106127360, 5368709120.5], [1e35, 0]]) await system("system_resources", { total, free });
for (const stdout of ["h\n\nx", "h\n", "\ufeffh\nrow", "h\r\r\nrow\u2028x\n", "a\nb\u0000c\n"]) await system("system_resources", {}, { stdout, exit: 0 });
await system("system_resources", { throws: ["cpus", "abc"], cpus: [] }, null);

// ── web ──
const page = (body: any[], over: any = {}) => ({ status: 200, statusText: "OK", chunks: body, ...over });
const fetchUrl = (url: any, responses: any[], dns?: any) => add("web", { tool: "web_fetch_url", input: { url }, responses, ...(dns ? { dns } : {}) });
for (const url of ["\u00a0https://example.com/\ufeff", "https://example.com:443/a", "https://example.com:99999/", "http://exa\tmple.com/", "http://example.com\\x", "https:///example.com/", "https://ü.example/ü?ü#ü", "https://[::1]/", "https://[::ffff:10.0.0.1]/", "http://0x7f.1/", "http://169.254.169.254/", "https://example.com/a b", "HTTP://EXAMPLE.com", "https:/example.com", "\u0000https://example.com", "https://%31%30.0.0.1/", "https://example.com./", "https://xn--/", "https://a..b/", "http://1.2.3.4.5/", "https://user@example.com/?a=b&c"]) await fetchUrl(url, [page(["body"])]);
for (const responses of [
  [page([])], [page([""])], [page([{ bytes: [0xef] }, { bytes: [0xbb] }, { bytes: [0xbf, 0x61] }])], [page([{ bytes: [0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf] }])], [page(["a", { bytes: [0xef, 0xbb, 0xbf] }])], [page([{ bytes: [0xf0, 0x9f] }, { bytes: [0x98, 0x80] }])], [page([{ bytes: [0xf0, 0x9f] }, "x"])], [page([{ bytes: [0xe2, 0x82] }])], [page([{ bytes: [0xed, 0xa0, 0x80, 0xf5, 0xc0, 0xaf] }])],
  [page([{ repeat: "ü", times: 524288 }, ""])], [page([{ repeat: "ü", times: 524288 }, "", "x"])], [page([{ repeat: "€", times: 400000 }])], [page([{ repeat: "x", times: 7999 }, "😀", "z"])], [page([{ repeat: "x", times: 2000000 }], { then: "late" })],
  [page([], { then: "abortive" })], [page(["x"], { status: 204 })], [page(["x"], { status: 299 })], [page(["x"], { status: 404, statusText: "" })],
  [page([], { status: 301, location: "HTTP://EXAMPLE.org/x y" }), page(["there"])], [page([], { status: 302, location: "//other.example" }), page(["there"])], [page([], { status: 302 })], [page([], { status: 302, location: "javascript:1" })], [page([], { status: 307, location: "?q" }), page([], { status: 308, location: "#f" }), page(["end"])], [page([], { status: 302, location: "https://two.example/" }), { error: "second aborted" }], [page([], { status: 302, location: "https://two.example/" }), { stall: true }],
]) await fetchUrl("https://example.com/dir/start?x=1#frag", responses);
await fetchUrl("https://many.example/", [page(["x"])], { "many.example": [["93.184.216.34", 4], ["10.0.0.1", 4]] });
await fetchUrl("https://many.example/", [page(["x"])], { "many.example": [] });
await fetchUrl("https://six.example/", [page(["x"])], { "six.example": [["2606:2800:220:1::1", 6]] });
await fetchUrl("https://six.example/", [page(["x"])], { "six.example": "queryA aborted" });
const query = (q: any, responses: any[]) => add("web", { tool: "web_search", input: { query: q }, responses });
const hit = (cls: string, inner: string) => `<a class="${cls}">${inner}</a>`;
for (const html of [
  "", hit("result__snippet", "a\u0000b"), hit("result__snippet", "<b"), hit("result__snippet", "<>x<>"), hit("result__snippet", "a > b < c > d"), hit("result__snippet", "x").repeat(6), hit("result__snippet", " ").repeat(9) + hit("result__a", "title"), hit("result__a", "t").repeat(7), hit("result__a", "t") + hit("result__snippet", "s"),
  "<a\nclass=\"x\" class=\"result__snippet\"\n>multi\nline</a>", "<a class='result__snippet'>q</a>", "<a class=\"result__snippet extra\">q</a>", "<abbr class=\"result__snippet\">odd</abbr></a>", "<a class=\"result__snippet\">open <a class=\"result__snippet\">second</a>", "<a class=\"result__snippet\">never", "<a class=\"result__snippet\">x</a >y</A>", "<A CLASS=\"RESULT__SNIPPET\">up</A>", "<a class=\"re\u017fult__\u017fnippet\">long s</a>", "<a class=\"result__snippet\">\ufeff\u2028</a>", "<a class=\"result__snippet\"><\n>t</a>", "<a class=\"result__snippet\">&lt;b&gt;</a>", "<a ".repeat(3000), hit("result__snippet", "<i>".repeat(300) + "deep"), "<a title=\">\" class=\"result__snippet\">gt</a>",
]) await query("q", [page([html])]);
for (const q of ["a\u2028b", "a+b", "\"quoted\"", "\udc00", "x\ud800y", "a\u0000", "ü".repeat(50), "[]{}|\\^`<>"]) await query(q, [page([hit("result__snippet", "r")])]);
for (const response of [{ status: 199, chunks: [] }, { status: 204, chunks: [] }, { status: 301, chunks: [] }, { error: "Request aborted by peer" }, page([{ bytes: [0xff, 0x3c] }, hit("result__snippet", "r")])]) await query("q", [response]);

// ── create_skill ──
const skill = { name: "k", version: "1", description: "d", content: "c" };
const md = ["project/skills/k/SKILL.md"];
const create = (input: any, over: any = {}) => add("create", { files: [], input: { ...skill, ...input }, hot: null, read: md, ...over });
const odd = [{ toString: 1 }, { toString: null, valueOf: null }, { toString: "x", valueOf: 3 }, { valueOf: 1 }, [{ toString: 1 }], [[]], [[], []], [null], [undefined], [["a", ["b", null]], 1, true, {}], 1e21, -1.5e-7, [1e21, -0], { join: 1 }, JSON.parse("{\"__proto__\":null}"), "\ud800", "a\u0000b", "\ufeffpad\u2028", "\"", "\"\"\"", "\r\"\n", "\r\r\n\n\r", "\n", "x\\\"y", "{{a}}"];
for (const value of odd) for (const key of ["version", "description", "content", "author", "capabilities"]) await create({ [key]: value });
for (const name of ["a\n", "\u00a0k\ufeff", "k\n", "a b", "a.b", "a/b", "../k", "k\u0000", "K", "-k", "k-", "k--", "ı", "a\ud800", "constructor", "x".repeat(300), ["k"], [["k"]], true, 5, "a\nb"]) await create({ name });
for (const capabilities of [["a, b", "]", "\"q\""], ["a\nb"], [[1, [2, 3]], "x"], [""], [false], { length: "0" }, { length: [] }, { length: null }, { length: "" }, { length: -0 }, "x", 0, true, [{ toString: 1 }]]) await create({ capabilities });
for (const triggers of [["\n"], ["a", null, ["b"]], { length: 1 }, ["\"", "'"], [" pad "], ["\ufeff"], ["a, b"], ["\ud800"], [1]]) await create({ triggers });
for (const inject of ["Always", ["always"], "", null, "always ", "on-mention"]) await create({ inject });
await create({ author: 5, capabilities: { length: 1 } });
await create({ author: 5 }, { files: [["project/skills/k/SKILL.md", "old"]] });
await create({ author: 5, name: "Bad" });
await create({ content: "x".repeat(200) });
await create({ content: "x".repeat(199) + "\ud800" });
await create({ content: "é".repeat(50000), version: "\"1.0\"" });
await create({ content: " ".repeat(60000) + "x" });
for (const project of ["$T/project/", "$T//project/./x/..", "$T/new/deeper", "$T/a-file", "$T/link", "$T/pro\u0000ject", "$T/with ü 😀"]) for (const inject of [undefined, "always"]) {
  await create({ inject }, { project, files: [["a-file", "x"], ["link", { link: "$T/project" }]], read: ["project/skills/k/SKILL.md", "new/deeper/skills/k/SKILL.md", "with ü 😀/skills/k/SKILL.md"] });
}
for (const files of [
  [["project/skills", { link: "$T/nowhere" }]], [["project/skills", { link: "$T/other" }], ["other", null]], [["project/skills/k", { link: "$T/nowhere" }]], [["project/skills/k", { link: "$T/other" }], ["other/note.md", "n"]], [["project/skills/k/SKILL.md", { link: "$T/project/skills/k/SKILL.md" }]], [["project/skills/k/sub/tool.ts", "x"]], [["project/skills/k/package.json", "{}"]], [["project/skills/k/.hidden", "x"]], [["project/skills/k/l", { link: "$T/other" }], ["other/x.js", "x"]], [["home/.strada", "a file"]],
]) for (const inject of ["on-mention", "always"]) await create({ inject }, { files, read: [...md, "other/SKILL.md", "other/k/SKILL.md"] });
const at = "$T/project/skills/k";
for (const entry of [
  { status: "active", path: at, tools: [] }, { status: "active", path: `${at}//./`, tools: ["a"] }, { status: "active", path: at, gateReason: "ignored", tools: ["b", "", "c, d"] }, { status: "gated", path: at }, { status: "gated", path: at, gateReason: "why\nso", tools: ["t"] }, { status: "disabled", path: at }, { status: "error", path: at, gateReason: "boom (x)" }, { status: "active", path: "", tools: ["a"] }, { status: "disabled", path: "relative/dir" }, { status: "active", path: `${at}/SKILL.md` }, { status: "active", path: "$T/project/skills/K" },
]) await create({ inject: "always" }, { hot: { entry } });
await create({ inject: "always" }, { hot: { throws: "" } });
await create({ inject: "always" }, { hot: { entry: null }, files: [["project/skills/k/index.js", "x"]] });
await create({ content: "" }, { hot: { entry: null } });
await create({}, { hot: { entry: null }, files: [["project/skills", "a file"]] });

record.write();
