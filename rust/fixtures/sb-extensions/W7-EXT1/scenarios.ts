// The on-disk worlds: files to lay out, then calls made in order. `$T` is the world's folder.
export type Step = { op: string; [key: string]: unknown };
export interface Scenario { files: [string, string | null | { link: string }][]; steps: Step[] }

const md = (name: string, rest = "", body = "Body of " + name) => `---\nname: ${name}\nversion: 1.0.0\ndescription: Skill ${name}\n${rest}---\n\n${body}\n`;
const tool = (...tools: string[]) => `// SPEC ${JSON.stringify({ tools })}\nexport const tools = ${JSON.stringify(tools)}.map((name) => ({ name, description: name, inputSchema: {}, execute: async () => ({ content: "" }) }));\n`;
type Files = Scenario["files"];
const skill = (dir: string, name: string, rest = "", code: string | null = tool("run"), body?: string): Files => [
  [`${dir}/SKILL.md`, md(name, rest, body)],
  ...(code === null ? [] : ([[`${dir}/index.js`, code]] as Files)),
];
const load = (extra: Record<string, unknown> = {}): Step => ({ op: "loadAll", root: "ws", ...extra });
const S = "ws/skills";
const M = "home/skills";

export function scenarios(_inputs: unknown): [string, Scenario][] {
  const list: [string, Scenario][] = [];
  const add = (name: string, files: Files, steps: Step[]) => list.push([name, { files: [["ws", null], ["home", null], ...files], steps }]);

  add("discover", [
    ...skill(`${M}/zeta`, "zeta", "author: me\nhomepage: https://x.invalid\ntags: [a]\ncapabilities: [c1, c2]\ninject: always\ntriggers: [Go, No]\nrequires:\n  bins: [sh]\n  env: [HOME]\n"),
    ...skill(`${M}/alpha`, "alpha", "inject: sometimes\nrequires: x\ncapabilities: x\n"),
    ...skill(`${S}/alpha`, "alpha"),
    [`${M}/nomd/index.js`, tool("x")], [`${M}/noname/SKILL.md`, "---\nversion: 1\ndescription: d\n---\n"],
    [`${M}/nover/SKILL.md`, "---\nname: n\ndescription: d\n---\n"], [`${M}/plain/SKILL.md`, "no frontmatter"],
    [`${M}/zeroes/SKILL.md`, "---\nname: zeroes\nversion: 0\ndescription: false\n---\n"],
    [`${M}/file`, "not a folder"], [`${M}/linked`, { link: "../../extra/linked-target" }],
    ...skill("extra/linked-target", "linked"), ...skill("extra/one", "one"),
    [`${M}/dirmd/SKILL.md/x`, "y"],
  ], [
    { op: "discover", root: "ws", extra: ["extra", "nowhere"] },
    { op: "discover", root: "ws", extra: ["extra"], shadowed: true },
    { op: "discover", root: null, extra: [] },
    { op: "tools", name: "alpha" }, { op: "tools", name: "zeta" },
  ]);

  add("toolShapes", [
    ...skill(`${M}/noexport`, "noexport", "", "// SPEC {}\nexport const other = 1;\n"),
    ...skill(`${M}/dflt`, "dflt", "", `// SPEC ${JSON.stringify({ default: ["d"] })}\nexport default [{ name: "d", description: "d", inputSchema: {}, execute: async () => ({ content: "" }) }];\n`),
    ...skill(`${M}/throws`, "throws", "", "// SPEC {\"throws\":\"boom at import\"}\nthrow new Error(\"boom at import\");\n"),
    ...skill(`${M}/noentry`, "noentry", "", null),
    ...skill(`${M}/cased`, "cased", "", null), [`${M}/cased/Index.js`, tool("c")],
    ...skill(`${M}/two`, "two", "", tool("a", "b", "a")),
  ], [
    ...["noexport", "dflt", "throws", "noentry", "cased", "two"].map((name) => ({ op: "tools", name })),
    load({ registrar: true }), { op: "dispose" },
  ]);

  add("loadStates", [
    ["home/skills.json", JSON.stringify({ entries: { off: { enabled: false }, envy: { env: { SB_FROM_SKILL: "v", "BAD=": "x" } }, fine: { env: { SB_OK: "1", PATH: "/nope" }, config: { k: 1 } } } })],
    ...skill(`${M}/off`, "off"), ...skill(`${M}/fine`, "fine"), ...skill(`${M}/envy`, "envy"),
    ...skill(`${M}/gated`, "gated", "requires:\n  bins: [sb-absent-binary]\n  env: [SB_ABSENT]\n  config: [a.b, a.zz]\n"),
    ...skill(`${M}/shape`, "shape", "requires:\n  bins: gh\n  env: true\n"),
    ...skill(`${M}/arrayreq`, "arrayreq", "requires: [a]\n"),
    ...skill(`${M}/uneval`, "uneval", "requires:\n  config: [a.b]\n"),
    ...skill(`${M}/dep`, "dep", "requires:\n  skills: [fine]\n"),
    ...skill(`${M}/depgated`, "depgated", "requires:\n  skills: [gated]\n"),
    ...skill(`${M}/depchain`, "depchain", "requires:\n  skills: [depgated]\n"),
    ...skill(`${M}/depoff`, "depoff", "requires:\n  skills: [off, nothing]\n"),
    ...skill(`${M}/cyc-a`, "cyc-a", "requires:\n  skills: [cyc-b]\n"),
    ...skill(`${M}/cyc-b`, "cyc-b", "requires:\n  skills: [cyc-a]\n"),
    ...skill(`${M}/selfdep`, "selfdep", "requires:\n  skills: [selfdep]\n"),
    ...skill(`${M}/broken`, "broken", "", "// SPEC {\"throws\":\"broken tool\"}\nthrow new Error(\"broken tool\");\n"),
    ...skill(`${M}/needsbroken`, "needsbroken", "requires:\n  skills: [broken]\n"),
    ...skill(`${M}/badlist`, "badlist", "requires:\n  skills: fine\n"),
  ], [
    { op: "env", key: "PATH", quiet: true },
    load({ registrar: true, appConfig: { a: { b: 1 } } }),
    { op: "env", key: "SB_OK" }, { op: "env", key: "SB_FROM_SKILL" },
    { op: "dispose" }, { op: "env", key: "SB_OK" },
  ]);

  add("noAppConfig", [...skill(`${M}/cfg`, "cfg", "requires:\n  config: [a.b]\n")], [load()]);

  add("badConfigFile", [["home/skills.json", "{"], ...skill(`${M}/a`, "a")], [load({ registrar: true }), { op: "loadSingle", path: `${M}/a` }]);

  add("registrarRefuses", [...skill(`${M}/a`, "a"), ...skill(`${M}/b`, "b", "requires:\n  skills: [a]\n")], [
    load({ registrar: "refuse" }), { op: "dispose" },
  ]);
  add("registrarKeepsSome", [...skill(`${M}/a`, "a", "", tool("x", "y")), ...skill(`${M}/b`, "b", "", tool("x"))], [
    load({ registrar: "first" }), { op: "dispose" }, load({ registrar: "none" }),
  ]);

  add("trustFlow", [
    ...skill(`${S}/w`, "w", "inject: always\nrequires:\n  bins: [sh]\n"), [`${S}/w/lib/h.js`, "export const h = 1;\n"],
    ...skill(`${S}/shadow`, "shadow", "", tool("ws")), ...skill(`${M}/shadow`, "shadow", "", tool("managed")),
    ...skill(`${S}/usesw`, "usesw", "requires:\n  skills: [w]\n"),
    ...skill(`${S}/md`, "md", "inject: always\n", null),
  ], [
    load({ registrar: true }),
    { op: "assess", dir: `${S}/w`, name: "w" }, { op: "assessInject", dir: `${S}/w`, name: "w" },
    { op: "approve", dir: `${S}/w` }, { op: "assess", dir: `${S}/w`, name: "w" },
    { op: "rows" },
    { op: "dispose" }, load({ registrar: true }),
    { op: "write", path: `${S}/w/lib/h.js`, text: "export const h = 2;\n" },
    { op: "assess", dir: `${S}/w`, name: "w" },
    { op: "approveInject", dir: `${S}/md` }, { op: "assessInject", dir: `${S}/md`, name: "md" }, { op: "assess", dir: `${S}/md`, name: "md" },
    { op: "approve", dir: `${S}/md` },
    { op: "revoke", dir: `${S}/w` }, { op: "revoke", dir: `${S}/w` }, { op: "assess", dir: `${S}/w`, name: "w" },
    { op: "loadSingle", path: `${S}/w` }, { op: "approve", dir: `${S}/w` }, { op: "loadSingle", path: `${S}/w` }, { op: "loadSingle", path: `${S}/shadow` },
    { op: "rows" },
  ]);

  add("refusals", [
    ...skill(`${S}/out`, "out", "", "// SPEC {}\nimport x from '../shared/x.js';\nimport 'leftpad';\n"),
    ...skill(`${S}/link`, "link"), [`${S}/link/l.js`, { link: "../../../extra/x.js" }], [`${S}/link/aaa`, { link: "nowhere" }], ["extra/x.js", "1"],
    ...skill(`${S}/pkg`, "pkg"), [`${S}/pkg/package.json`, "{\"main\":\"../out/index.js\"}"],
    ...skill(`${S}/cased`, "cased", "", null), [`${S}/cased/INDEX.js`, "export const tools = [];\n"],
    ...skill(`${S}/git`, "git"), [`${S}/git/.git/x.js`, "1"], [`${S}/git/node_modules/.git/y`, "2"],
    [`${S}/empty/sub`, null],
    ...skill(`${S}/linkedir`, "linkedir", "", null), [`${S}/rootlink`, { link: "linkedir" }],
  ], [
    ...["out", "link", "pkg", "cased", "git", "empty", "rootlink", "missing"].flatMap((name) => [
      { op: "approve", dir: `${S}/${name}` }, { op: "assess", dir: `${S}/${name}`, name },
      { op: "approveInject", dir: `${S}/${name}` }, { op: "assessInject", dir: `${S}/${name}`, name },
    ]),
    { op: "rows" },
  ]);

  add("hashes", [
    ...skill(`${S}/h`, "h"), [`${S}/h/b.txt`, "b"], [`${S}/h/a/a.txt`, "a"], [`${S}/h/a-b`, "ab"], [`${S}/h/ä.txt`, "ä"], [`${S}/h/A.md`, "A"], [`${S}/h/_`, ""], [`${S}/h/𝒳`, "x"], [`${S}/h/￼`, "y"],
    [`${S}/h/e`, null], [`${S}/h/node_modules/p/i.js`, "p"],
  ], [
    { op: "scan", dir: `${S}/h` }, { op: "hash", dir: `${S}/h` },
    { op: "scan", dir: `${S}/h`, limits: { maxFiles: 3, maxBytes: 1e9, maxDepth: 12 } },
    { op: "scan", dir: `${S}/h`, limits: { maxFiles: 100, maxBytes: 20, maxDepth: 12 } },
    { op: "scan", dir: `${S}/h`, limits: { maxFiles: 100, maxBytes: 1e9, maxDepth: 0 } },
    { op: "hash", dir: `${S}/nothing` }, { op: "scan", dir: `${S}/h/b.txt` },
  ]);

  add("legacyJson", [
    ["home/trusted-skills.json", JSON.stringify({ version: 1, projects: { "/p": { "skills/a": { sha256: "ab", fileCount: 2, approvedAtIso: "2020-01-01T00:00:00.000Z" }, "skills/b": { sha256: 1 }, "skills/c": null, "skills/d": { sha256: "cd", fileCount: 1.5, approvedAtIso: "" }, "skills/e": { sha256: "" }, "skills/f": { sha256: "f", fileCount: -1, approvedAtIso: 3 } }, "/q": null, "/r": 3, "/s": [{ sha256: "arr" }] } })],
  ], ["/p", "/q", "/s", "/p"].map((project) => ({ op: "rows", project })));
  add("legacyBad", [["home/trusted-skills.json", "{"]], [{ op: "rows", project: "/p" }]);
  add("dbNotADatabase", [["home/trusted-skills.db", "nonsense ".repeat(200)], ...skill(`${S}/a`, "a")], [
    { op: "assess", dir: `${S}/a`, name: "a" }, { op: "approve", dir: `${S}/a` }, load(),
  ]);

  add("install", [...skill(`${M}/there`, "there"), [`${M}/afile`, "x"]], [
    { op: "install", name: "bad name", url: "https://x.invalid/a" }, { op: "install", name: "a", url: "ssh://x" },
    { op: "install", name: "there", url: "https://x.invalid/there" },
    { op: "install", name: "good", url: "https://x.invalid/good" },
    { op: "install", name: "nomd", url: "https://x.invalid/nomd" },
    { op: "install", name: "fail", url: "https://x.invalid/fail" },
    { op: "install", name: "failquiet", url: "https://x.invalid/quiet" },
    { op: "install", name: "nosha", url: "https://x.invalid/nosha" },
    { op: "readPin", dir: `${M}/good` }, { op: "drift", dir: `${M}/good`, name: "good" },
    { op: "write", path: `${M}/good/HEAD`, text: "2222222222222222222222222222222222222222\n" },
    { op: "drift", dir: `${M}/good`, name: "good" }, { op: "pull", dir: `${M}/good` },
    { op: "rm", path: `${M}/good/HEAD` }, { op: "drift", dir: `${M}/good`, name: "good" },
    { op: "drift", dir: `${M}/there`, name: "there" },
    { op: "write", path: "home/skills.json", text: "[" }, { op: "install", name: "late", url: "https://x.invalid/late" },
    { op: "discover", root: null, extra: [] },
  ]);

  add("pins", [["p/.strada-skill-pin.json", "{\"pinnedSha\":1,\"pinnedAtIso\":\"x\"}"], ["q/.strada-skill-pin.json", "{"], ["r/.strada-skill-pin.json", "null"], ["s/.strada-skill-pin.json", "{\"pinnedSha\":\"abc\",\"pinnedAtIso\":\"d\",\"x\":1}"]], [
    ...["p", "q", "r", "s", "none"].map((dir) => ({ op: "readPin", dir })),
    { op: "drift", dir: "s", name: "s" },
  ]);

  const good = { version: 2, skills: { a: { repo: "https://x.invalid/a", description: "d", tags: ["t"] } } };
  add("registry", [], [
    { op: "fetch", error: "offline" },
    { op: "fetch", status: 500, statusText: "Server Error", body: "" },
    { op: "fetch", status: 200, statusText: "OK", body: "{\"version\":\"1\",\"skills\":{}}" },
    { op: "fetch", status: 200, statusText: "OK", body: "null" },
    { op: "fetch", status: 200, statusText: "OK", body: JSON.stringify(good) },
    { op: "cache" },
    { op: "fetch", status: 200, statusText: "OK", body: JSON.stringify({ version: 3, skills: {} }) },
    { op: "fetch", status: 200, statusText: "OK", body: JSON.stringify({ version: 3, skills: {} }), force: true },
    { op: "age", path: "home/skill-registry.json", ms: 7200000 },
    { op: "fetch", error: "offline" },
    { op: "write", path: "home/skill-registry.json", text: "{" },
    { op: "fetch", error: "offline" },
  ]);

  add("projectFiles", [
    ["ws/a.txt", "one\ntwo needle\n"], ["ws/sub/b.txt", "needle 𝒳 " + "n".repeat(500)], ["ws/sub/deep/c.txt", "c"], ["ws/.env", "K=v"], ["ws/.ssh/id_rsa", "k"],
    ["ws/link.txt", { link: "a.txt" }], ["ws/out", { link: "../extra" }], ["extra/x.txt", "needle"], ["ws/node_modules/n/i.js", "needle"],
  ], [
    ...["a.txt", "sub", ".", "", "../extra/x.txt", ".ssh", ".env", "nope", "link.txt", "out/x.txt", "sub/../a.txt"].map((input) => ({ op: "resolve", input })),
    { op: "resolveNone" },
    { op: "walk", root: "ws" }, { op: "walk", root: "ws", limits: { maxDepth: 1, maxEntries: 100 } }, { op: "walk", root: "ws", limits: { maxDepth: 9, maxEntries: 2 } }, { op: "walk", root: "nope" },
    ...["ws/a.txt", "ws/sub", "ws/link.txt", "ws/nope"].map((path) => ({ op: "read", path, max: 1000 })), { op: "read", path: "ws/a.txt", max: 3 },
    { op: "search", pattern: "needle", files: ["ws/a.txt", "ws/sub/b.txt"], max: 10 },
    { op: "search", pattern: "e", files: ["ws/a.txt"], max: 1 },
    { op: "search", pattern: "(", files: ["ws/a.txt"], max: 1 },
  ]);
  return list;
}
