// The inputs of `record-held-out.ts`: the steps of each case, in order.
import { createHash } from "node:crypto";

type Json = any;
const as = (id: string, token = `t-${id}`) => [["X-Strada-Profile-Id", id], ["X-Strada-Profile-Token", token]];
const req = (method: string, url: string, body?: Json, headers?: string[][], extra: Json = {}): Json =>
  ({ method, url, ...(headers ? { headers } : {}), ...(body === undefined ? {} : { body }), ...extra });
const get = (url: string, headers?: string[][]) => req("GET", url, undefined, headers);
const put = (url: string, body: Json, headers?: string[][]) => req("PUT", url, body, headers);
const silent = (step: Json) => ({ ...step, silent: true });
const C = "/api/canvas";
/** What the port logs differs: it names no owner that is not text, and no id with a lone surrogate. */
const unlogged = (step: Json) => ({ ...step, unlogged: true });
const row = (id: string, session: string, more: Record<string, string> = {}) => {
  const columns: Record<string, string> = { id, session_id: session, created_at: "1", updated_at: "1", ...more };
  return `INSERT INTO canvas_states (${Object.keys(columns).join(", ")}) VALUES (${Object.values(columns).join(", ")});`;
};

const segments = [
  "", "/", "?", "?x=1", "/?x", "/a/", "/a//", "/a?", "/a?x=/y/z", "/a?x?y", "/a#frag", "/a#frag/export", "/%61", "/%", "/%2", "/%zz", "/%2f", "/%2F", "/%5c", "/%00", "/a%00b",
  "/..", "/.", "/...", "/a..b", "/%2e%2e", "/a%2e.b", "/+", "/a%20b", "/%20", "/%0a", "/%0d%0a", "/%7f", "/%C3%A9", "/%c3%a9", "/%C3", "/%C3%28", "/%C0%80", "/%E0%80%80",
  "/%ED%A0%80", "/%ED%9F%BF", "/%EF%BF%BD", "/%EF%BB%BF", "/%F0%9F%98%80", "/%F4%90%80%80", "/%F8%88%80%80%80", "/%80", "/%FF", "/%25", "/%2525", "/%252F", "/\u00e9", "/\u00c3\u00a9", "/\u0085", "/\u00a0",
  "/'\"<>", "/a;b", "/a&b=c", "/:x", "/@", "/~", "/a|b", "/a\\b", "/{x}", "/[x]", "/^`",
  `/${"a".repeat(128)}`, `/${"a".repeat(129)}`, `/${"%F0%9F%98%80".repeat(64)}`, `/${"%F0%9F%98%80".repeat(65)}`, `/${"%C3%A9".repeat(128)}`, `/${"%C3%A9".repeat(129)}`,
  "/project", "/project/", "/project?x", "/project/x", "/project/x/", "/project/x/y", "/project/x?a/b", "/project/?x", "/project/%zz", "/project/%2F", "/project/..", "/project/%F0%9F%98%80", "/project/x/export",
  "/export", "//export", "/a/export", "/a/export/", "/a/export?x", "/a/export/export", "/export/export", "/%zz/export", "/a%2Fexport", "/project/export", "/..%2f..%2fetc", "s", "s/a", "-x", "%2Fa",
];
const urls = segments.flatMap((segment) => ["GET", "PUT", "DELETE", "POST", "HEAD"].map((method) =>
  req(method, `${C}${segment}`, method === "PUT" ? '{"shapes":[{"id":"a","type":"b"}]}' : undefined)));

// Each value stands in every member of a body in turn, for a canvas of its own.
const values = [
  "null", "true", "false", "0", "-0", "1", "2", "-1", "1.0", "1e0", "1.5", "0.1", "1e21", "1e-7", "123456789012", "3000000000", "2147483647", "2147483648", "9007199254740993", "9223372036854775807", "1e300", "1e999", "-1e999", "5e-324",
  '""', '"0"', '"1"', '" "', '"abc"', '"null"', '"[]"', '"{}"', '"12.50"', '"1e3"', '"0x10"', '"\\u0000"', '"a\\u0000b"', '"\\ud800"', '"\\udc00x"', '"\\ud83d\\ude00"', '"\\u2028<"',
  "[]", "{}", "[1]", '["a"]', "[[]]", "[null,1,\"x\",[],{}]", '{"a":1}', '{"b":1,"2":2,"1":3,"b":4}', '{"__proto__":{"id":"a"}}', '{"length":1}', '{"x":-0,"y":1e21,"z":0.1}', '{"type":"Buffer","data":[1,2]}', '{"toString":1}',
  '[{"id":"a","type":"t","from":"f","to":"g"}]', '"[{\\"id\\":\\"a\\",\\"type\\":\\"t\\",\\"from\\":\\"f\\",\\"to\\":\\"g\\",\\"n\\":1.0}]"', '"[1,"', '"\\ufeff[]"', '" [ ] "',
];
const members = ["id", "sessionId", "userId", "version", "shapes", "connections", "viewport", "createdAt", "updatedAt", "projectFingerprint"];
const typed = members.map((member) => ({
  name: `a ${member} of any type`,
  steps: values.flatMap((value, at) => {
    const url = `${C}/${member}-${at}`;
    const step = put(url, `{"${member}":${value}}`);
    // Each starts with no other row, so that the rows kept are its own.
    return [{ sql: "DELETE FROM canvas_states" }, step, step, get(url), req("POST", `${url}/export`)];
  }),
}));

const shape = '{"id":"a","type":"t"}';
const items = [
  shape, '{"type":"t","id":"a"}', '{"id":"","type":""}', '{"id":1,"type":"t"}', '{"id":"a","type":null}', '{"id":"a"}', '{"id":"\\ud800","type":"\\udfff"}', '["id","type"]', "null", "true", '"id"', "5", "[]", "{}",
  '{"id":"a","type":"t","from":"x","to":"y","9":1,"1":[1.0,-0,1e21,1e-7,123456789012345680000]}', '{"id":"a","from":"x","to":"y"}', '{"id":"a","from":"x"}', '{"id":"a","from":"x","to":3}', '{"__proto__":{"id":"a","type":"t"}}',
  '{"id":"a","id":"b","type":"t"}', '{"id":"a","type":"t","t":"\\u2028\\u0007\\/\\u00e9<&"}', '{"x":[[[[[[[[[[[[1]]]]]]]]]]]]}', '{"token":"x","password":"secret","id":3}',
];
const deep = (n: number, inner = "1") => [["{\"shapes\":[{\"id\":\"a\",\"type\":\"t\",\"x\":", 1], ["[", n], [inner, 1], ["]", n], ["}]}", 1]];
const bodies: Json[] = [
  "", " ", "{}", "[]", "5", "-1", '"text"', "true", '[{"version":1}]', '{"shapes":[]} ', '{"shapes":[]}x', "{'a':1}", "{a:1}", '{"a":1,}', "\ufeff{}", "undefined", "NaN", "{\"a\":\"\n\"}", "{\"a\":\"\\x\"}", '{"a":01}', "[", "nul",
  { hex: "ff" }, { hex: Buffer.from('{"shapes":[{"id":"').toString("hex") + "f09f98" + Buffer.from('","type":"').toString("hex") + "c3" + Buffer.from('"}]}').toString("hex") },
  { hex: Buffer.from('{"shapes":[]}', "utf16le").toString("hex") }, { hex: `efbbbf${Buffer.from("{}").toString("hex")}` },
  '{"__proto__":{"version":5}}', '{"version":0,"version":1}', '{"constructor":1,"shapes":{"length":1,"0":{"id":"a","type":"t"}}}',
  `{"shapes":[${items.join(",")}],"connections":[${items.join(",")}]}`,
  `{"connections":${JSON.stringify(`[${items.join(",")}]`)},"shapes":${JSON.stringify(`[${items.join(",")}]`)}}`,
  deep(200), deep(20_000), [["{\"shapes\":[{\"id\":1,\"x\":", 1], ["[", 3000], ["]", 3000], ["}]}", 1]],
  [["{\"shapes\":[{\"id\":2,\"text\":\"", 1], ["y", 3000], ["\"}]}", 1]],
  [["{\"viewport\":\"", 1], ["x", 1_048_576 - 15], ["\"}", 1]], [["{\"viewport\":\"", 1], ["x", 1_048_576 - 14], ["\"}", 1]],
];

const ownership = [
  "NULL", "''", "' '", "'p-owner'", "' p-owner '", "char(160) || 'p-guest' || char(65279)", "'p-guest'", "'P-Owner'", "'nobody'", "42", "'p-owner' || char(0)", "char(133) || 'p-owner'",
];
const callers: Json[] = [undefined, as("p-owner"), as("p-guest"), as("p-owner", "bad"), as("P-OWNER"), as("nobody"), [["x-strada-profile-id", "p-owner"]],
  [["x-strada-profile-token", "t-p-owner"]], as("  p-owner\t", " t-p-owner "), [...as("p-owner"), ...as("p-guest")], as(""), [["x-user-id", "p-owner"], ["authorization", "Bearer t-p-owner"]]];

const LOOSE = `CREATE TABLE canvas_states (id PRIMARY KEY, session_id, user_id, project_fingerprint, shapes, connections, viewport, version, created_at, updated_at);`;
const each = (session: string, headers?: string[][]) => [get(`${C}/${session}`, headers), req("POST", `${C}/${session}/export`, undefined, headers), get(`${C}/project/fp`, headers)];
const cells = (column: string, list: string[], table?: string) => ({
  name: `${column} holds anything${table ? ", in a table without types" : ""}`, ...(table ? { table } : {}),
  steps: list.flatMap((value) => [
    { sql: `DELETE FROM canvas_states; ${row("'k'", "'s'", { shapes: `'[]'`, project_fingerprint: "'fp'", ...(table ? { version: "1", connections: "'[]'" } : {}), [column]: value })}` },
    ...each("s"), put(`${C}/s`, `{"version":1,"shapes":[${shape}]}`), put(`${C}/s`, `{"projectFingerprint":"fp"}`), get(`${C}/s`), req("DELETE", `${C}/s`),
  ]),
});
const hexed = (text: string) => `x'${Buffer.from(text).toString("hex")}'`;
const corrupt = [
  "''", "' '", "'null'", "'5'", "'\"x\"'", "'[1,'", "'not json'", "'undefined'", "'{\"b\":1,\"1\":2}'", "'[1.0,1e999,-0]'", "'[\"\\ud800\"]'", "char(65279) || '[]'", "'[' || char(0) || ']'", "CAST(x'5b22ff225d' AS TEXT)", "12", "1.5", "x''",
  hexed("[1]"), hexed("oops"), "x'5b22ff225d'", hexed('{"type":"Buffer"}'), "x'efbbbf5b5d'", `'${"x".repeat(60)}'`, `'[${"1,".repeat(40)}'`,
];
const numbers = ["0", "-5", "2.5", "1e21", "9223372036854775807", "-9223372036854775808", "9007199254740993", "'abc'", "'7'", "'7.5'", "''", "x'35'", "9e999", "-0.0"];

// Requests drawn at random; `SB_SEED` draws others.
let state = Number(process.env["SB_SEED"] ?? 1);
const random = (n: number) => {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) % n;
};
const pick = <T>(list: readonly T[]): T => list[random(list.length)]!;
const text = () => Array.from({ length: random(5) }, () => pick(["a", "id", "type", " ", "\\u0000", "\\ud800", "\\udc00", "\\ud83d\\ude00", "\u00e9", "\ud83d\ude00", "\\n", "\\/", "\\\"", "\\\\", "\u2028", "0", "[", "."])).join("");
const drawn = (depth: number): string => {
  const kind = random(depth > 0 ? 9 : 5);
  if (kind < 3) return pick(values);
  if (kind === 3) return `${pick(["", "-"])}${random(1000)}${pick(["", ".5", ".25e3", "e-9", "E+2", "00000000000000000001"])}`;
  if (kind === 4) return `"${text()}"`;
  if (kind < 7) return `[${Array.from({ length: random(4) }, () => (random(2) ? pick(items) : drawn(depth - 1))).join(",")}]`;
  return `{${Array.from({ length: random(5) }, () => `"${pick(["id", "type", "from", "to", "1", "0", text()])}":${drawn(depth - 1)}`).join(",")}}`;
};
const drawnBody = () => {
  const whole = `{${Array.from({ length: random(6) }, () => `"${pick([...members, "version", "shapes", "connections"])}":${random(3) ? drawn(3) : pick(["1", "0", "2", "null", "[]", `[${shape}]`])}`).join(",")}}`;
  if (random(8)) return whole;
  const at = random(whole.length);
  return whole.slice(0, at) + pick(["", ",", "}", "]", "\"", "0", " ", "\\"]) + whole.slice(at + random(3));
};
const drawnUrl = () => `${C}/${Array.from({ length: 1 + random(3) }, () => pick(["a", "b", "%61", "%", "%2", "%C3", "%A9", "%2e", ".", "/", "?", "#", "%5C", "project/", "project", "/export", "fp", "+", "%F0%9F%98%80", "%00"])).join("")}`;
const drawnSteps = (n: number) => Array.from({ length: n }, () => {
  const url = random(2) ? drawnUrl() : `${C}/${pick(["a", "b", "project/fp", "p-owner"])}`;
  const who = random(3) ? undefined : pick(callers);
  switch (random(8)) {
    case 0: return { identities: pick([[], ["p-owner"], ["p-owner", "p-guest"], []]) };
    case 1: return req("DELETE", url, undefined, who);
    case 2: return req("POST", `${url}/export`, undefined, who);
    case 3: return get(url, who);
    case 4: return { sql: `UPDATE canvas_states SET ${pick(["shapes", "connections", "viewport", "user_id", "project_fingerprint", "updated_at"])} = ${pick([...corrupt, "'fp'", "'p-owner'"])}` };
    default: {
      const body = drawnBody();
      return { ...put(url, body, who), ...(["null", "false", "0", '""'].includes(body) ? { silent: true } : {}) };
    }
  }
});

export const canvasCases: Json[] = [
  { name: "urls", steps: urls },
  { name: "urls on a shared instance", steps: [{ identities: ["p-owner", "p-guest"] }, ...segments.flatMap((segment) => [get(`${C}${segment}`, as("p-guest")), req("DELETE", `${C}${segment}`)])] },
  { name: "no storage", steps: segments.slice(0, 12).flatMap((s) => [{ ...get(`${C}${s}`), without: true }, { ...put(`${C}${s}`, "{"), without: true }]) },
  { name: "other prefixes", steps: ["/api/canva", "/API/canvas/a", "/api//canvas/a", "/api/canvas%2Fa", "http://127.0.0.1/api/canvas/a", "/"].map((u) => get(u)) },
  ...typed,
  { name: "a body of any shape", steps: bodies.flatMap((body, at) => [{ sql: "DELETE FROM canvas_states" }, put(`${C}/b-${at}`, body), get(`${C}/b-${at}`)]) },
  { name: "a body that is falsy", steps: ["null", "0", "-0", "false", '""', " null "].map((body) => silent(put(`${C}/f`, body))) },
  { name: "a body that is too large", steps: [put(`${C}/big`, [["x", 1_048_577]]), put(`${C}/big`, [["{\"a\":\"", 1], ["é", 600_000], ["\"}", 1]]), put(`${C}/%zz`, "{"), get(`${C}/big`)] },
  { name: "the versions a save names", steps: [
    ...["0", "0", "1", "1", "2.0", "4", "3", "-0"].map((v) => put(`${C}/v`, `{"version":${v},"shapes":[${shape}],"createdAt":7}`)),
    req("DELETE", `${C}/v`), put(`${C}/v`, '{"version":9}'), put(`${C}/v`, '{"version":9}'), put(`${C}/v`, "{}"),
    // The key of another session's row is this session's name.
    { sql: `DELETE FROM canvas_states; ${row("'v'", "'other'")}` }, put(`${C}/v`, '{"version":0}'), put(`${C}/v`, '{"version":3}'), put(`${C}/v`, '{"version":1}'), put(`${C}/v`, "{}"), get(`${C}/v`), get(`${C}/other`),
    // Two rows of one session.
    { sql: `DELETE FROM canvas_states; ${row("'k2'", "'v'", { version: "5" })} ${row("'k1'", "'v'", { version: "6" })}` }, put(`${C}/v`, '{"version":6}'), put(`${C}/v`, '{"version":5}'), get(`${C}/v`), req("DELETE", `${C}/v`), req("DELETE", `${C}/v`),
    // A bad createdAt reaches SQLite only when a row is made.
    put(`${C}/w`, "{}"), put(`${C}/w`, '{"version":1,"createdAt":true}'), put(`${C}/w`, '{"version":0,"createdAt":true}'), put(`${C}/w`, '{"version":9,"createdAt":true}'), put(`${C}/w`, '{"createdAt":true}'), put(`${C}/w`, '{"createdAt":[]}'),
  ] },
  { name: "whose canvas it is", steps: [["p-owner", "p-guest"], ["p-owner"], [], "broken"].flatMap((identities) => [
    { identities },
    ...ownership.flatMap((owner) => [
      { sql: `DELETE FROM canvas_states; ${row("'k'", "'s'", { user_id: owner, project_fingerprint: "'fp'" })}` },
      ...(owner === "'p-owner'" ? callers : callers.slice(0, 3)).flatMap((who) => each("s", who)), put(`${C}/s`, '{"userId":"p-owner"}', as("p-guest")), put(`${C}/s`, '{"userId":"x"}', as("p-owner")), get(`${C}/s`, as("p-owner")), req("DELETE", `${C}/s`, undefined, as("p-guest")),
    ]).slice(0, identities === "broken" ? 30 : undefined),
    { sql: "DELETE FROM canvas_states" },
    ...callers.flatMap((who) => [get(`${C}/p-owner`, who), put(`${C}/p-owner`, "{}", who), put(`${C}/p-guest`, "{bad", who), req("DELETE", `${C}/p-owner`, undefined, who)]),
  ]) },
  { name: "a listing", steps: [
    { sql: [...Array(103).keys()].map((n) => row(`'k${n}'`, `'s${n}'`, { project_fingerprint: "'fp'", updated_at: `${(n * 37) % 103}`, user_id: n % 2 ? "'p-guest'" : "NULL", created_at: `${n}.5` })).join("") },
    get(`${C}/project/fp`), get(`${C}/project/f%70?x`), get(`${C}/project/FP`), { identities: ["p-owner", "p-guest"] }, get(`${C}/project/fp`, as("p-guest")), get(`${C}/project/fp`, as("p-owner")), get(`${C}/project/fp`),
    { sql: `DELETE FROM canvas_states; ${row("'k'", "''", { project_fingerprint: "''" })} ${row("'j'", hexed("p-guest"), { project_fingerprint: "'fp'" })} ${row("'i'", hexed("odd"), { project_fingerprint: "'fp'", user_id: "'p-guest'" })}` }, unlogged(get(`${C}/project/fp`, as("p-guest"))), get(`${C}/project/%20`), get(`${C}/`),
    { identities: [] }, get(`${C}/project/fp`),
  ] },
  cells("shapes", corrupt), cells("connections", corrupt), cells("viewport", ["NULL", ...corrupt]), cells("version", numbers), cells("created_at", numbers), cells("updated_at", numbers),
  cells("id", ["NULL", "''", "42", "x'00ff'", "x''", "'s'", "'a' || char(0) || 'b'"]), cells("user_id", ["NULL", "''", "42", "1.5", hexed("p-owner"), "x''"]), cells("project_fingerprint", ["NULL", hexed("fp"), "'fp '"]),
  cells("shapes", ["NULL", "5", "0", "1.5", "-0.0", "9e999", "x'5b5d'"], LOOSE), cells("connections", ["NULL", "0", "5", "9e999"], LOOSE), cells("viewport", ["NULL", "0", "0.0", "5", "9e999"], LOOSE),
  cells("version", ["NULL", "1.0", "'1'", "'a'"], LOOSE), cells("user_id", ["NULL", "0", "42", "''"], LOOSE), cells("id", ["NULL", "42", "4.5"], LOOSE), cells("created_at", ["NULL", "'x'"], LOOSE), cells("project_fingerprint", ["5"], LOOSE),
  { name: "a table without types: sessions", table: LOOSE, steps: [
    { sql: `${row("1", "NULL", { project_fingerprint: "'fp'" })} ${row("2", "42", { project_fingerprint: "'fp'" })} ${row("3", "4.5", { project_fingerprint: "5" })}` }, get(`${C}/project/fp`), get(`${C}/project/5`), get(`${C}/42`), get(`${C}/null`),
    { identities: ["42", "p-guest"] }, unlogged(get(`${C}/project/fp`, as("42"))), unlogged(get(`${C}/project/fp`, as("p-guest"))),
  ] },
  { name: "a listing over a row without a session", table: LOOSE, steps: [
    { sql: row("1", "NULL", { project_fingerprint: "'fp'" }) }, { identities: ["p-owner", "p-guest"] }, get(`${C}/project/fp`, as("p-guest")),
  ] },
  { name: "a table from before the version and the connections", table: `CREATE TABLE canvas_states (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, user_id TEXT, project_fingerprint TEXT, shapes TEXT NOT NULL DEFAULT '[]', viewport TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL); ${row("'k'", "'s'")}`,
    steps: [get(`${C}/s`), put(`${C}/s`, '{"version":1,"connections":[{"id":"c","from":"a","to":"b"}]}'), get(`${C}/s`)] },
  { name: "drawn at random", steps: drawnSteps(400) },
  { name: "a table that is gone", steps: [{ sql: "DROP TABLE canvas_states" }, ...each("s"), put(`${C}/s`, "{}"), put(`${C}/s`, '{"version":"x"}'), req("DELETE", `${C}/s`), { identities: ["p-owner", "p-guest"] }, ...each("s"), get(`${C}/p-owner`, as("p-owner"))] },
];

// Tables a store is opened over that are not the one it makes.
const COLUMNS = ["id PRIMARY KEY", "session_id", "user_id", "project_fingerprint", "shapes", "connections", "viewport", "version", "created_at", "updated_at"];
export const canvasTables = [
  LOOSE, LOOSE.replace(" PRIMARY KEY", ""), ...COLUMNS.map((column) => `CREATE TABLE canvas_states (${COLUMNS.filter((c) => c !== column).join(", ")})`),
  "CREATE VIEW canvas_states AS SELECT 1 AS id", "CREATE TABLE idx_canvas_session (a)", `${LOOSE} CREATE INDEX idx_canvas_project ON canvas_states(id)`,
];

// ---- change reviews -------------------------------------------------------------------------
const R = "/api/workspace/change-review";
const D = ".strada/lease-changes";
const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const A = "Assets/A.cs", B = "Assets/B.cs", G = "Assets/G.cs";
const change = {
  restore: (path: string, id = "r1") => ({ path, action: "restore", publishedHash: sha("run"), previousPath: `<root>/project/${D}/${id}/previous/${path}`, previousHash: sha("user"), previousBytes: 4 }),
  made: (path: string) => ({ path, action: "delete", publishedHash: sha("run") }),
  gone: (path: string, id = "r1") => ({ path, action: "restore-deleted", previousPath: `<root>/project/${D}/${id}/previous/${path}`, previousHash: sha("user") }),
};
const record = (more: Json = {}, id = "r1") => JSON.stringify({ version: 1, reviewId: id, projectRoot: "/elsewhere", leaseId: "l", createdAt: 5, changes: [change.restore(A, id), change.made(B), change.gone(G, id)], status: "open", ...more });
const seeded = (more: Json = {}, id = "r1") => ({ files: {
  [A]: "run", [B]: "run", [G]: null, [`${D}/${id}/previous/${A}`]: "user", [`${D}/${id}/previous/${G}`]: "user", [`${D}/${id}/decision.json`]: null, [`${D}/${id}/review.json`]: record(more, id),
} });
const left = (id = "r1") => ({ read: [A, B, G, `${D}/${id}/review.json`, `${D}/${id}/decision.json`] });
const decide = (body: Json, id = "r1", headers?: string[][]) => req("POST", `${R}/${id}/decisions`, typeof body === "string" || Array.isArray(body) ? body : JSON.stringify(body), headers);
const all = (decision: string, more: Json = {}) => ({ decisions: [A, B, G].map((path) => ({ path, decision })), ...more });
const raw = (onBlocked: string, decision = "undo") => `{"decisions":[${[A, B, G].map((p) => `{"path":"${p}","decision":"${decision}"}`).join(",")}],"onBlocked":${onBlocked}}`;
const blocked = ["null", "true", "false", "0", "1", '""', '"refuse"', '"skip"', '"SKIP"', '"skip "', "[]", "{}", '["skip"]', '["refuse"]', "[null]", '{"toString":1}', '{"toString":1,"valueOf":2}', '"\\ud800"'];

const oddDecisions = [
  "null", "5", '"text"', "[]", "{}", '{"length":1}', "[null]", "[1]", '["a"]', "[[]]", "[{}]", '[{"path":""}]', '[{"path":5,"decision":"keep"}]', '[{"path":"./","decision":"keep"}]', '[{"path":".\\\\","decision":"undo"}]', '[{"path":" ","decision":"keep"}]',
  `[{"path":"${A}"}]`, `[{"path":"${A}","decision":null}]`, `[{"path":"${A}","decision":"KEEP"}]`, `[{"path":"${A}","decision":["keep"]}]`, `[{"path":"${A}","decision":"keep"},{"path":"./${A}","decision":"undo"}]`,
  `[{"path":"Assets\\\\A.cs","decision":"undo"},{"path":".\\\\Assets\\\\B.cs","decision":"undo"},{"path":"${G}","decision":"undo","extra":1}]`, `[{"path":"././${A}","decision":"undo"}]`, `[{"path":"/${A}","decision":"undo"}]`, `[{"path":"assets/a.cs","decision":"undo"}]`,
  '[{"path":"a\\ud800","decision":"x"}]', '[{"path":"a\\ud800","decision":"keep"},{"path":"a\\udc00","decision":"keep"}]', '[{"path":"a\\ud800","decision":"keep"},{"path":"a\\ud800","decision":"keep"}]', '[{"path":"\\u0000","decision":"undo"}]',
  `[{"path":"${A}","decision":"keep"}]`, `[{"path":"${A}","decision":"undo"}]`, `[{"path":"${A}","decision":"keep"},{"path":"${B}","decision":"undo"}]`, `[{"path":"nope","decision":"keep"},{"path":"${A}","decision":"undo"},{"path":"nope2","decision":"undo"}]`,
];
const outcomes = [
  '{"replayed":0,"x":1,"decidedAt":"y","2":2,"1":1}', "[1,{\"a\":2}]", '"text"', "null", "5", "{}", '{"__proto__":{"a":1},"n":1.50}', '{"s":"\\ud800"}',
];
const outcome = (response: string, more = "", decisions = `[{"path":"${G}","decision":"undo"},{"path":"${A}","decision":"undo"},{"path":"${B}","decision":"undo"}]`) =>
  ({ files: { [`${D}/r1/decision.json`]: `{"version":1,"reviewId":"other","at":77,"decisions":${decisions}${more},"response":${response}}` } });
const reviewUrls = ["", "/", "?x=1", "?", "/?x", "x", "/r1", "/r1?x=/y", "/r1/", "/%72%31", "/%zz", "/%2e%2e", "/..", "/a..b", "/.a", "/-a", "/a%20b", "/%00", "/r1%2Fdecisions", "/none", "/decisions", "/R1x", `/${"a".repeat(128)}`, `/${"a".repeat(129)}`, "/%C3%A9", "/r1%0A",
  "/r1/decisions", "/r1/decisions/", "/r1/decisions?x", "//decisions", "/%zz/decisions", "/none/decisions", "/a%2Fb/decisions", "/decisions/decisions", "/r1/x", "/r1/decisions/decisions", "/r1#x", "/%F0%9F%98%80/decisions"];

export const reviewCases: Json[] = [
  { name: "urls", steps: [seeded(), ...reviewUrls.flatMap((u) => [get(`${R}${u}`), req("POST", `${R}${u}`, "[]"), req("PUT", `${R}${u}`, "{}"), req("HEAD", `${R}${u}`)]), { ...get(R), without: true }, get("/api/workspace/change-revie")] },
  { name: "who asks", steps: [seeded(), ...[["p-owner", "p-guest"], ["p-owner"], [], "broken"].flatMap((identities) => [{ identities }, ...callers.flatMap((who) => [get(R, who), get(`${R}/r1`, who), decide("[]", "r1", who), decide("{", "..", who)])])] },
  { name: "bodies", steps: [seeded(), ...["", " ", "{}", "[]", "5", "false", '"decisions"', "{bad", "\ufeff{}", '{"decisions":[]}', '{"Decisions":[{"path":"a","decision":"keep"}]}'].flatMap((b) => [decide(b), decide(b, "none"), decide(b, "a%20b")]),
    silent(decide("null")), silent(decide("null", "a%20b")), decide([["x", 32_769]]), decide([["{\"a\":\"", 1], ["x", 32_760], ["\"}", 1]]), decide([["{\"decisions\":[", 1], ["1,", 2000], ["1]}", 1]]), decide([["{\"decisions\":[", 1], ["1,", 1999], ["1]}", 1]]),
    ...oddDecisions.flatMap((d) => [seeded(), decide(`{"decisions":${d}}`), left()])] },
  { name: "every onBlocked", steps: blocked.flatMap((value) => [
    seeded(), decide(raw(value)), left(), decide(raw(value)), decide(all("undo")), decide(raw('"skip"')),
    seeded(), decide(raw(value, "keep")), decide(raw(value, "keep")), decide(all("keep")), left(),
    // One file moved on since the run.
    seeded(), { files: { [A]: "someone else" } }, decide(raw(value)), left(), decide(raw(value)),
  ]) },
  { name: "answers given before", steps: [...outcomes.flatMap((response) => [seeded(), outcome(response), decide(all("undo")), left()]),
    ...[',"onBlocked":"skip"', ',"onBlocked":"refuse"', ',"onBlocked":5'].flatMap((more) => [seeded(), outcome("{\"a\":1}", more), decide(all("undo")), decide(raw('"skip"')), decide(raw('["skip"]')), decide(raw('["refuse"]'))]),
    seeded(), outcome("{\"a\":1}", "", `[null,5,{"path":"${A}","decision":"undo"},{"path":"${B}","decision":"undo"},{"path":"${G}","decision":"undo"},{"path":"x"},{"path":3,"decision":"keep"}]`), decide(all("undo")),
    seeded(), outcome("{\"a\":1}", "", '[{"path":"\\ud800","decision":"keep"}]'), decide('{"decisions":[{"path":"\\ud800","decision":"keep"}]}'), decide('{"decisions":[{"path":"\\ufffd","decision":"keep"}]}'),
    seeded(), outcome("{\"a\":1}", "", '[{"path":"\\uffff","decision":"keep"},{"path":"\\ud83d\\ude00","decision":"keep"}]'), decide('{"decisions":[{"path":"\\ud83d\\ude00","decision":"keep"},{"path":"\\uffff","decision":"keep"}]}'),
    seeded(), { files: { [`${D}/r1/decision.json`]: "{" } }, decide(all("keep")), left()] },
  { name: "records of any shape", steps: [
    { status: "kept" }, { status: "odd" }, { status: "undone" }, { status: "partially-undone" }, { label: "a \ud83d\ude00" }, { label: 5 }, { createdAt: "5" }, { createdAt: 1.5 }, { createdAt: -0 }, { createdAt: 1e21 }, { version: 2 }, { reviewId: 5 }, { reviewId: "other" }, { reviewId: "../x" }, { reviewId: "" },
    { changes: {} }, { changes: [] }, { changes: [null, 5, "x", {}, { path: "a" }, { path: 5, action: "delete" }, { path: "a", action: "DELETE" }, change.made(B)] },
    { changes: [change.made("../out"), change.made("/etc/passwd"), change.made("C:\\x"), change.made("a/../b"), change.made(""), change.made("./Assets/B.cs"), change.made("Assets\\..\\B.cs"), change.made(".")] },
    { changes: [{ ...change.restore(A), previousPath: "/etc/passwd" }, { ...change.restore(B), previousPath: "relative" }, { ...change.restore(G), previousPath: undefined }] },
    { changes: [{ ...change.restore(A), previousHash: "bad" }] }, { changes: [{ ...change.restore(A), publishedHash: undefined }] }, { changes: [{ ...change.restore(A), publishedHash: sha("x") }] }, { changes: [{ ...change.restore(A), publishedHash: sha("x"), previousHash: sha("run") }] },
    { changes: [{ ...change.made(A), unrecoverable: "because" }] }, { changes: [{ ...change.made(A), unrecoverable: "" }] }, { changes: [change.made(A), change.made(A)] }, { changes: [change.gone(A), change.made("none.cs"), change.restore("none.cs")] },
    { history: { base: "a".repeat(40), head: "b".repeat(40), commits: ["c", "d"], paths: [] } }, { history: { base: "a".repeat(39), head: "b".repeat(40), commits: [], paths: [] } },
  ].flatMap((more) => [seeded(more), get(R), get(`${R}/r1`), decide(all("undo")), decide(all("keep")), left()]).concat([
    { files: { [`${D}/r1/review.json`]: "{" } }, get(R), get(`${R}/r1`), decide(all("undo")),
    { files: { [`${D}/r1/review.json`]: record().replace('"leaseId"', '"label":"\\ud800","leaseId"') } }, get(R),
    { files: { [`${D}/r1/review.json`]: record({ reviewId: "\ud800" }) } }, unlogged(get(R)),
  ]) },
  { name: "the newest open review", steps: [get(R), seeded({ createdAt: 5 }, "r1"), seeded({ createdAt: 9, status: "kept" }, "r2"), seeded({ createdAt: 7 }, "r3"), seeded({ createdAt: 6 }, "r4"), { files: { [`${D}/.hidden/review.json`]: record(), [`${D}/file`]: "x", [`${D}/empty/x`]: "x" } }, get(R),
    decide({ decisions: [A, B, G].map((path) => ({ path, decision: "keep" })) }, "r3"), get(R), left("r3"), decide(all("undo"), "r4"), get(R), left("r4")] },
];
