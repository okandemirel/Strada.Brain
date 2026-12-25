// The inputs: written ones, and ones drawn from a seed.
type Case = [string, any];

export function cases(rand: () => number, generatedOnly: boolean): Case[] {
  const out: Case[] = [];
  const add = (op: string, input: any) => out.push([op, input]);
  const pick = <T>(list: readonly T[]): T => list[Math.floor(rand() * list.length)]!;
  const upto = (n: number) => Math.floor(rand() * n);
  const many = <T>(n: number, make: (i: number) => T) => Array.from({ length: n }, (_, i) => make(i));
  if (!generatedOnly) written(add);

  // ── json ──
  const keys = ["a", "b", "c", "0", "1", "10", "__proto__", "constructor", "toString", "valueOf", "length", "x.y", "a[0]", "", " ", "ü", "😀", "\ud800", "q\"k"];
  const scalars = ["null", "true", "false", "0", "-0", "1", "-1.5", "0.1", "1e21", "1e-7", "123456789012345678", "1E400", "\"\"", "\"x\"", "\"q\\\"uote\"", "\"\\ud800\"", "\"\\n\\t\\u0001\"", "\"ü😀\""];
  const doc = (depth: number): string => {
    const roll = rand();
    if (depth > 3 || roll < 0.45) return pick(scalars);
    if (roll < 0.65) return `[${many(upto(4), () => doc(depth + 1)).join(",")}]`;
    return `{${many(upto(5), () => `${JSON.stringify(pick(keys))}:${doc(depth + 1)}`).join(",")}}`;
  };
  const broken = (text: string) => {
    const at = upto(text.length + 1);
    return pick([text.slice(0, at), text.slice(0, at) + pick(["}", ",", "'", "tru", "\u0001", "01", "😀", "\ufeff"]) + text.slice(at), text + " x"]);
  };
  const segment = () => pick([pick(keys), pick(keys), "0", "[0]", "[1]", `${pick(keys)}[${upto(3)}]`, "a[x]", "a[01]", "a[-1]", "a[99999999999999999999999]", "b[0][1]", "[", "]", "nope", "hasOwnProperty", "__lookupGetter__", "__proto__"]);
  for (let i = 0; i < 90; i++) {
    const json = rand() < 0.15 ? broken(doc(0)) : doc(0);
    add("plain", { tool: "json_format", input: { json, minify: pick([true, false, undefined, "true"]) } });
  }
  for (let i = 0; i < 300; i++) {
    const json = rand() < 0.05 ? broken(doc(0)) : doc(0);
    add("plain", { tool: "json_query", input: { json, path: many(1 + upto(4), segment).join(pick([".", ".", ".."])) } });
  }
  for (let i = 0; i < 300; i++) {
    const a = doc(0);
    const b = rand() < 0.5 ? doc(0) : a.replace(pick(["1", "x", "true", "null", "a", "[", "{"]), pick(["2", "y", "false", "0", "b", "[1,", "{\"__proto__\":{\"toString\":1},"]));
    add("plain", { tool: "json_diff", input: { a, b: rand() < 0.05 ? broken(b) : b } });
  }

  // ── gh ──
  const words = ["--json", "-q", "--jq", "-t", "--template", "--conflict-status", "-c", "--limit", "-L", "--state", "-s", "--label", "-l", "-a", "--assignee", "-A", "--author", "--mention", "-m", "--milestone", "--search", "-S", "--branch", "-b", "--web", "-R", "--repo", "constructor", "__proto__", "toString", "x", "a b", "=", "--", "-", "\"", "'", "ü", "\u00a0", "\ufeff", "\t", "\n"];
  const joined = () => many(upto(5), () => {
    const word = pick(words);
    const glued = pick(["", "", `=${pick(words)}`, `"${pick(words)}"`, `='${pick(words)}'`, "=", `=""`]);
    return word + glued;
  }).join(pick([" ", "  ", " ", ""]));
  for (let i = 0; i < 240; i++) {
    add("gh", {
      tool: pick(["gh_pr_status", "gh_issue_list", "gh_repo_view"]),
      input: { args: joined() },
      project: pick(["$T/project", "$T/project", null, ""]),
      gh: { stdout: pick(["ok\n", "", "#1 ü\n"]), stderr: pick(["", "boom\n"]), exit: pick([0, 0, 1, 4]) },
    });
  }

  // ── files ──
  const line = () => many(upto(5), () => pick(["TODO", "const", "x", "=", "42", "(", ")", "\t", " ", "  ", "\u00a0", "\u3000", "ü", "😀", "MATCH", "xxxxxxxxxx", ".", "\r"])).join(pick(["", " "]));
  const content = () => many(upto(8), line).join(pick(["\n", "\r\n", "\n\n"])) + pick(["", "\n"]);
  const patterns = ["TODO", "^const\\s+\\w+\\s*=", "x+$", "[0-9]{2}", "(x)\\1", "ü", "😀", "\\bx\\b", ".", "^$", "$", "\\s", "(?<=T)O", "[^\\s]+ \\S", "\\u00fc", "a|", "[invalid", "(", "*", "\\", "x{2,1}", "(?<n>x)\\k<n>", "\ud800", "\\\ud800", "[\udc00]", "\\d+(?=\\))"];
  for (let i = 0; i < 70; i++) {
    const body = content();
    add("files", { tool: "file_stats", files: [["project/f.txt", body]], input: { path: "f.txt" } });
    add("files", { tool: "file_line_search", files: [["project/f.txt", body]], input: { directory: ".", pattern: pick(patterns) } });
  }
  for (let i = 0; i < 60; i++) {
    const sizes = [...new Set(many(1 + upto(6), () => pick([0, 1, 100, 512, 1023, 1024, 1025, 1536, 2048, 2560, 5000, 1048575, 1048576, 1100000])))];
    add("files", {
      tool: "file_find_large",
      files: sizes.map((size, n) => [`project/f${n}.bin`, { repeat: "a", times: size }]),
      input: { directory: ".", minSizeKb: pick([0, 1, 0.5, 1.001, -1, 2, 1024, 1025, 1e300, 1e-300, "1", null, undefined]) },
    });
  }

  // ── system ──
  const number = () => pick([0, 0.4, 59.999, 60, 3599.5, 3600, 86399, 86400, 90061.7, 1e9, 0.005, 1.005, 2.675, 100.125, -1, upto(10_000_000) / 100]);
  const bytes = () => pick([0, 1, 1073741823, 1073741824, 17179869184, 5368709.12 * 1024, upto(1e12)]);
  const address = () => [pick(["IPv4", "IPv6"]), pick(["10.0.0.5", "192.0.2.1", "fe80::1", "::1", "127.0.0.1"]), rand() < 0.3];
  for (let i = 0; i < 60; i++) {
    add("system", {
      tool: pick(["system_uptime", "system_resources", "system_resources", "system_network"]),
      facts: {
        uptime: number(),
        loadavg: [number(), number(), number()],
        cpus: many(upto(5), () => pick(["Fake CPU @ 3.00GHz", "", "unknown", "ü CPU"])),
        total: bytes(),
        free: bytes(),
        interfaces: many(upto(4), (n) => [`${pick(["eth", "lo", "en", "docker"])}${n}`, many(upto(3), address)]),
        ...(rand() < 0.1 ? { throws: [pick(["uptime", "loadavg", "cpus", "totalmem", "freemem", "networkInterfaces"]), "uv failed"] } : {}),
      },
      df: rand() < 0.1 ? null : { stdout: pick(["Filesystem Size Used Avail Use% Mounted on\n/dev/sda1 100G 40G 60G 40% /\n", "only one line\n", "", "\n\n a \n b \n c \n", "h\r\nrow\r\n", "  h\n  \u00a0row  \n"]), exit: pick([0, 0, 0, 1]) },
    });
  }

  // ── create_skill ──
  const value = (): any => pick([undefined, null, true, false, 0, 7, -0, 1.5, "", "  ", "a", "my-skill", " spaced-name \n", "Bad_Name", "1abc", "a-", "ü", "has \"quotes\"", "two\nlines\r\nthree\rfour", "😀", [], ["a", null, ["b"]], {}, { replace: 1 }, { length: 2 }, { length: 0 }, "--- ", "key: value # no"]);
  const name = () => (rand() < 0.75 ? pick(["my-skill", "deploy", "a1-b2", " padded "]) : value());
  for (let i = 0; i < 260; i++) {
    const input: any = { name: name(), version: rand() < 0.5 ? "1.0.0" : value(), description: rand() < 0.7 ? "does things" : value(), content: rand() < 0.7 ? pick(["# Body", "x".repeat(199) + "😀tail", "y".repeat(200), "z".repeat(201), "  \n body \n "]) : value() };
    for (const key of ["author", "capabilities", "inject", "triggers"]) {
      if (rand() < 0.4) input[key] = key === "inject" ? pick(["always", "on-mention", "never", 1]) : key === "triggers" ? pick([["deploy", "  ", 3, "a \"b\"", "c\nd"], [], "deploy", [" "]]) : key === "capabilities" ? pick([["a", "b"], ["a", null, 2, {}], [], "text", "", { length: 1 }, 5, value()]) : value();
    }
    add("create", {
      files: [],
      input: JSON.parse(JSON.stringify(input)),
      hot: rand() < 0.3 ? null : pick([
        { entry: null },
        { throws: "loader broke" },
        { entry: { status: "active", path: "$T/project/skills/my-skill" } },
        { entry: { status: "active", path: "$T/project/skills/deploy/../deploy/", tools: ["one", "two"] } },
        { entry: { status: "active", path: "$T/elsewhere", tools: [] } },
        { entry: { status: "gated", path: "$T/project/skills/a1-b2", gateReason: "missing bin" } },
        { entry: { status: "error", path: "$T/project/skills/padded", gateReason: "" } },
      ]),
      read: ["project/skills/my-skill/SKILL.md", "project/skills/deploy/SKILL.md", "project/skills/a1-b2/SKILL.md", "project/skills/padded/SKILL.md"],
    });
  }

  // ── web ──
  const chunk = () => pick<any>(["Hello", "", "ü😀", { bytes: [0xef, 0xbb, 0xbf, 65] }, { bytes: [0xc3] }, { bytes: [0xbc, 0xff, 0xf0, 0x9f] }, { repeat: "x", times: 7999 }, { repeat: "😀", times: 2000 }, { repeat: "a", times: 524288 }, { repeat: "ü", times: 4000 }]);
  const response = () => pick<any>([
    { status: 200, statusText: "OK", chunks: many(upto(5), chunk) },
    { status: 200, statusText: "OK", chunks: many(upto(4), chunk), then: pick([undefined, "socket hang up", "the read was aborted"]) },
    { status: 200, statusText: "OK", chunks: null },
    { status: pick([404, 500, 199, 300, 304]), statusText: pick(["Not Found", ""]), chunks: pick([[], null]) },
    { status: pick([301, 302, 303, 307, 308]), statusText: "Moved", location: pick(["/next", "https://other.example/x", "http://internal.example/", "http://127.0.0.1/", "", "http://[bad", "ftp://files.example/"]), chunks: [] },
    { error: pick(["connect ECONNREFUSED", "This operation was aborted", "abort", "Aborted"]) },
  ]);
  for (let i = 0; i < 90; i++) {
    add("web", {
      tool: "web_fetch_url",
      input: { url: pick(["https://example.com/a", "  http://example.com  ", "HTTPS://Example.COM/b?q=1#f", "http://user:pw@example.com/", "https://internal.example/", "https://localhost/", "http://2130706433/", "https://unknown.example/"]) },
      dns: { "internal.example": [["10.0.0.7", 4]], "unknown.example": "getaddrinfo ENOTFOUND unknown.example" },
      responses: many(1 + upto(3), response),
    });
  }
  const anchor = () => {
    const cls = pick(["result__snippet", "result__snippet", "result__a", "RESULT__SNIPPET", "other"]);
    const inner = pick(["First <b>bold</b> one", "  spaced  ", "", "<b></b>", "two\nlines", "a < b", "ü 😀 &amp;", "\u00a0nbsp\u00a0", "<a>nested"]);
    return `<${pick(["a", "A"])}${pick([" ", " rel=\"x\" ", "\n"])}class="${cls}"${pick(["", " href=\"#\""])}>${inner}</${pick(["a", "A"])}>`;
  };
  for (let i = 0; i < 80; i++) {
    const page = many(upto(9), anchor).join("\n");
    add("web", {
      tool: "web_search",
      input: { query: pick(["typescript", "  a b&c=d?  ", "ü 😀", "!'()*~", "\ufeff x \u00a0", "#/%"]) },
      responses: [pick<any>([{ status: 200, chunks: [page] }, { status: 200, chunks: [{ bytes: [0xef, 0xbb, 0xbf] }, page] }, { status: 200, chunks: [page] }, { status: 503, chunks: [] }, { error: "getaddrinfo ENOTFOUND" }, { status: 200, then: "terminated" }])],
    });
  }
  return out;
}

function written(add: (op: string, input: any) => void) {
  add("declarations", {});
  for (const input of [{}, { message: "hi" }, { message: "" }, { message: 3 }, { message: "\ud800 ü" }]) add("plain", { tool: "echo", input });

  for (const tool of ["json_format", "json_query", "json_diff"]) {
    add("plain", { tool, input: {} });
    add("plain", { tool, input: { json: 3, a: 3, b: 3 } });
    add("plain", { tool, input: { json: "{}", a: "{}" } });
  }
  const nest = (n: number, leaf: string) => "[".repeat(n) + leaf + "]".repeat(n);
  const object = (n: number, leaf: string) => "{\"k\":".repeat(n) + leaf + "}".repeat(n);
  for (const n of [49, 50, 51, 52, 60]) {
    add("plain", { tool: "json_diff", input: { a: nest(n, "1"), b: nest(n, "2") } });
    add("plain", { tool: "json_diff", input: { a: object(n, "1"), b: object(n, "1") } });
  }
  const list = (n: number, f: (i: number) => string) => `[${Array.from({ length: n }, (_, i) => f(i)).join(",")}]`;
  add("plain", { tool: "json_diff", input: { a: list(7, (i) => nest(55, String(i))), b: list(7, (i) => nest(55, String(i + 1))) } });
  add("plain", { tool: "json_diff", input: { a: list(5, (i) => nest(55, String(i))), b: list(5, (i) => nest(55, String(i + 1))) } });
  for (const n of [999, 1000, 1001]) {
    add("plain", { tool: "json_diff", input: { a: list(n, () => "0"), b: list(n, () => "1") } });
    add("plain", { tool: "json_diff", input: { a: "[]", b: list(n, () => "0") } });
    add("plain", { tool: "json_diff", input: { a: list(n, () => "0"), b: "[]" } });
    add("plain", { tool: "json_diff", input: { a: "{}", b: `{${Array.from({ length: n }, (_, i) => `"k${i}":1`).join(",")}}` } });
  }
  add("plain", { tool: "json_diff", input: { a: list(1001, (i) => (i ? "0" : nest(55, "1"))), b: list(1001, (i) => (i ? "1" : nest(55, "2"))) } });
  add("plain", { tool: "json_format", input: { json: nest(200, "1"), minify: true } });
  add("plain", { tool: "json_format", input: { json: nest(20000, "1"), minify: true } });
  add("plain", { tool: "json_query", input: { json: "{\"a\":1}", path: "..." } });
  add("plain", { tool: "json_query", input: { json: "7", path: "." } });
  for (const path of ["constructor", "toString", "__proto__", "__proto__.__proto__", "__proto__.__proto__.x", "__proto__.constructor", "__proto__.zz", "__proto__.zz.y", "constructor.name", "toString[0]", "__proto__[0]", "valueOf"]) {
    add("plain", { tool: "json_query", input: { json: "{}", path } });
  }
  for (const [a, b] of [
    ["{}", "{\"constructor\":1}"], ["{\"constructor\":1}", "{}"], ["{}", "{\"__proto__\":{}}"], ["{}", "{\"__proto__\":{\"__proto__\":null,\"toString\":2,\"z\":3}}"],
    ["{\"__proto__\":[1]}", "{}"], ["{}", "{\"__proto__\":null}"], ["{}", "{\"__proto__\":1}"], ["{\"toString\":\"s\",\"10\":1,\"2\":2}", "{\"b\":1,\"1\":0}"],
  ]) add("plain", { tool: "json_diff", input: { a, b } });

  const gh = { stdout: "out\n", stderr: "", exit: 0 };
  for (const tool of ["gh_pr_status", "gh_issue_list", "gh_repo_view"]) {
    for (const [stdout, stderr, exit] of [["", "", 0], ["", "no auth\n", 1], ["said", "", 2], ["", "", 128]] as const) {
      add("gh", { tool, input: {}, project: "$T/project", gh: { stdout, stderr, exit } });
    }
    add("gh", { tool, input: { args: 5 }, project: null, gh });
    add("gh", { tool, input: {}, project: "$T/project", gh: null });
    add("gh", { tool, input: {}, project: "$T/missing", gh });
    add("gh", { tool, input: { args: "--jq \u0000" }, project: "$T/project", gh });
  }

  const tools = ["file_stats", "file_find_large", "file_line_search", "unity_find_scripts", "unity_list_scenes"];
  const world: [string, any][] = [
    ["project/dir/inner", null], ["project/.env", "TOKEN=in"], ["outside/secret.txt", "TOKEN=out"],
    ["project/link.txt", { link: "$T/outside/secret.txt" }], ["project/linked-dir", { link: "$T/outside" }],
  ];
  const paths = ["", ".", "dir", "missing", "..", "../outside", "$T/outside", "$T/project", ".env", "link.txt", "linked-dir", "/", "/etc/passwd", "a\u0000b", "dir/../dir", "dir/", "x\ud800"];
  for (const tool of tools) {
    const key = tool === "file_stats" ? "path" : "directory";
    add("files", { tool, files: [], input: {} });
    for (const path of paths) add("files", { tool, files: world, input: { [key]: path, pattern: "TOKEN" } });
    add("files", { tool, files: [], input: { [key]: ".", pattern: "x" }, project: "" });
    add("files", { tool, files: [], input: { [key]: ".", pattern: "x" }, project: "$T/nowhere" });
  }
  for (const times of [0, 1023, 1024, 1048576, 16 * 1024 * 1024, 16 * 1024 * 1024 + 1]) {
    add("files", { tool: "file_stats", files: [["project/big", { repeat: "a", times }]], input: { path: "big" } });
  }
  add("files", { tool: "file_stats", files: [["project/f", { bytes: [0xef, 0xbb, 0xbf, 0x61, 0xff, 0x20, 0xc3, 0x0a] }]], input: { path: "f" } });
  add("files", { tool: "file_line_search", files: [["project/f", { bytes: [0xef, 0xbb, 0xbf, 0x61, 0xff, 0x62] }]], input: { directory: ".", pattern: "a.b" } });
  for (const pattern of ["", "a".repeat(500), "a".repeat(501), "ü".repeat(500), "😀".repeat(251)]) {
    add("files", { tool: "file_line_search", files: [["project/f", "aaa"]], input: { directory: ".", pattern } });
  }
  add("files", { tool: "file_line_search", files: [], input: { directory: ".", pattern: "x" } });
  add("files", { tool: "file_line_search", files: [["project/f", { repeat: "M\n", times: 60 }]], input: { directory: ".", pattern: "M" } });
  add("files", { tool: "file_line_search", files: [["project/f", { repeat: "M\n", times: 50 }]], input: { directory: ".", pattern: "M" } });
  add("files", { tool: "file_line_search", files: [["project/f", "  " + "y".repeat(399) + "😀end  \n" + "z".repeat(400) + "\n" + "w".repeat(401)]], input: { directory: ".", pattern: "y|z|w" } });
  add("files", { tool: "file_line_search", files: [["project/f", "x".repeat(40)]], input: { directory: ".", pattern: "(x+x+)+y" } });
  add("files", { tool: "file_line_search", files: [["project/big.unity", { repeat: "TODO\n", times: 209716 }]], input: { directory: ".", pattern: "TODO" } });
  add("files", { tool: "file_line_search", files: [["project/d/big", { repeat: "a", times: 1048577 }]], input: { directory: ".", pattern: "q" } });
  add("files", { tool: "file_line_search", files: [["project/fits", { repeat: "a", times: 1048576 }]], input: { directory: ".", pattern: "q" } });
  // Seventeen files of one size: sixteen fit the total, whichever order they are walked in.
  add("files", { tool: "file_line_search", files: Array.from({ length: 17 }, (_, i) => [`project/m${i}`, { repeat: "a", times: 1048576 }]), input: { directory: ".", pattern: "q" } });

  add("files", { tool: "file_find_large", files: [["project/a", "1"]], input: { directory: ".", minSizeKb: -5 } });
  add("files", { tool: "file_find_large", files: Array.from({ length: 25 }, (_, i) => [`project/f${i}.bin`, { repeat: "a", times: 2000 + i }]), input: { directory: ".", minSizeKb: 1 } });
  const chain = (depth: number, leaf: string) => `project/${"d/".repeat(depth)}${leaf}`;
  for (const depth of [20, 21]) {
    add("files", { tool: "unity_find_scripts", files: [[chain(depth, "A.cs"), "x"]], input: { directory: "." } });
    add("files", { tool: "file_find_large", files: [[chain(depth, "a.bin"), "x"]], input: { directory: ".", minSizeKb: 0 } });
    add("files", { tool: "file_line_search", files: [[chain(depth, "a.txt"), "x"]], input: { directory: ".", pattern: "x" } });
  }
  add("files", { tool: "unity_find_scripts", files: [["project/b.cs", ""], ["project/B2.cs", ""], ["project/a/z.cs", ""], ["project/_x.cs", ""], ["project/ü.cs", ""], ["project/😀.cs", ""], ["project/\uff01.cs", ""], ["project/no.CS", ""], ["project/.cs", ""], ["project/x.cs.meta", ""], ["project/.git/h.cs", ""], ["project/node_modules/m.cs", ""]], input: { directory: "." } });
  add("files", { tool: "unity_list_scenes", files: [["project/Assets/Main.unity", ""], ["project/Assets/b.unity", ""], ["project/x.unitypackage", ""]], input: { directory: "Assets" } });

  for (const readOnly of [true, false]) add("create", { files: [], input: {}, hot: null, readOnly, read: [] });
  const skill = { name: "k", version: "1", description: "d", content: "c" };
  const md = ["project/skills/k/SKILL.md"];
  add("create", { files: [["project/skills/k/SKILL.md", "old"]], input: skill, hot: null, read: md });
  add("create", { files: [["project/skills/k/SKILL.md/x", ""]], input: skill, hot: null, read: [] });
  add("create", { files: [["project/skills/k", "a file"]], input: skill, hot: null, read: [] });
  add("create", { files: [["project/skills", "a file"]], input: skill, hot: null, read: [] });
  add("create", { files: [["project/skills/k/SKILL.md", { link: "$T/nowhere" }]], input: skill, hot: null, read: ["nowhere"] });
  add("create", { files: [], input: skill, hot: null, project: "$T/project/../project/", read: md });
  add("create", { files: [], input: { ...skill, inject: "always" }, hot: null, read: md });
  add("create", { files: [["project/skills/k/index.js", "export const tools = [];\n"]], input: { ...skill, inject: "always" }, hot: null, read: md });
  add("create", { files: [["project/skills/k/notes.md", "n"]], input: { ...skill, inject: "always" }, hot: null, read: md });
  for (const length of [50000, 50001]) add("create", { files: [], input: { ...skill, content: "x".repeat(length) }, hot: null, read: [] });
  add("create", { files: [], input: { ...skill, content: "😀".repeat(25001) }, hot: null, read: [] });
  add("create", { files: [], input: { ...skill, content: "\ud800x", description: "\udc00" }, hot: null, read: md });

  for (const url of [undefined, "", "   ", "file:///etc/passwd", "data:x", "javascript:alert(1)", "http//x", "http://", "http://[", " https://exa mple.com", "htTP://example.com", 7]) {
    add("web", { tool: "web_fetch_url", input: { url }, responses: [{ status: 200, statusText: "OK", chunks: ["x"] }] });
  }
  const ok = (chunks: any) => ({ status: 200, statusText: "OK", chunks });
  const hop = { status: 302, statusText: "Found", location: "https://example.com/loop", chunks: [] };
  for (const responses of [
    [ok([{ repeat: "x", times: 8000 }])], [ok([{ repeat: "x", times: 8001 }])], [ok([{ repeat: "x", times: 7999 }, "😀"])],
    [ok([{ repeat: "a", times: 1048576 }])], [ok([{ repeat: "a", times: 1048576 }, "b", "never"])], [ok([{ repeat: "a", times: 1048575 }, "ü"])],
    Array.from({ length: 7 }, () => hop),
    [{ stall: true }], [{ status: 200, statusText: "OK", chunks: ["a"], then: "stall" }],
  ]) add("web", { tool: "web_fetch_url", input: { url: "https://example.com/start" }, responses });
  for (const query of [undefined, "", " \u00a0 ", "a\ud800", 4]) add("web", { tool: "web_search", input: { query }, responses: [{ status: 200, chunks: [""] }] });
  add("web", { tool: "web_search", input: { query: "slow" }, responses: [{ stall: true }] });
  add("web", { tool: "web_search", input: { query: "slow body" }, responses: [{ status: 200, then: "stall" }] });
}
