// More campaign rows nothing writes, recorded as `status.ts` records its own. From the
// repository root:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-WEB1/status-held-out.ts \
//     rust/fixtures/sb-web/W12-WEB1/status-held-out.json
import { ladder, one, record, row } from "./status-run.js";

const late = (json: string, over = {}) => one(`ladder ${json}`, { milestones_json: ladder(json), current_milestone: "0", ...over });
const hex = (text: string) => `X'${Buffer.from(text).toString("hex")}'`;
const short = (value: string) => (value.length > 40 ? `${value.slice(0, 30)}… of ${value.length}` : value);

const cases = [
  // The error of a row is cut in bytes where it is a blob, and an empty blob is one.
  ...[
    "X''", hex("é".repeat(100)), hex("a".repeat(119) + "éb"), "X'ff61'", hex("a".repeat(130)), "X'f09f98'", "CAST(X'ff61c3' AS TEXT)",
    "'a' || char(0) || 'b'", `'${"é".repeat(130)}'`,
  ].flatMap((error) => [
    one(`terminal error ${short(error)}`, { state: "'done'", last_error: error }),
    one(`revive error ${short(error)}`, { state: "'failed'", auto_revive_at: "1", last_error: error }),
  ]),
  ...[
    '[{"title":{"toString":1}}]', '[{"status":[{"toString":0}]}]', '[{"title":"ok","status":{"toString":null}}]', '[{"title":{"valueOf":1}}]',
    '[{"title":[[[]]]}]', '[{"title":[null,[1,null]]}]', '[{"title":["\\ud800"],"status":[["\\udc00"],"b"]}]', '[{"title":1e400,"status":-0}]',
    '[{"title":1e21,"status":0.1}]', '[{"title":"a","title":"b"}]', '[{"__proto__":{"title":"p"}}]', '[[{"title":"x"}]]', '[{"title":false,"status":true}]',
    " [ {} ] ", '{"length":3,"0":{"title":"t"}}',
  ].map((json) => late(json)),
  { ...late('[{"title":{"toString":1}},{}]', { state: "'done'" }), name: "title that throws, of a finished campaign" },
  ...[900, 1100, 3000].map((depth) => ({ ...late(`[{"title":${"[".repeat(depth)}"x"${"]".repeat(depth)}}]`), name: `title ${depth} arrays deep` })),
  ...[hex('[{"title":"blob"}]'), "X'efbbbf5b5d'", "X'ff5b5d'"].map((blob) => one(`ladder blob ${blob}`, { milestones_json: blob, current_milestone: "0" })),
  ...[
    "' 1'", "'01'", "'1.0'", "'+1'", "'1e0'", "'0x1'", "'length'", "'-1'", "X''", "X'30'", "X'3030'", "1e300", "-1e300", "0.5", "9007199254740993", "-9e999",
    "'1' || char(0)", "'18446744073709551616'", "X'ff'", "'__proto__'", "'-0'", "0.0",
  ].map((at) => one(`milestone index ${at}`, { current_milestone: at })),
  ...["X''", "X'2031'", "'0x10'", "' '", "-5", "9007199254740993", "'1e3'", "'Infinity'", "'1_0'", "X'ff'", "1799999999999.5", "'12' || char(0)"].map((at) => one(`updated ${at}`, { updated_at: at })),
  ...["X''", "X'00'", "CAST(X'ff' AS TEXT)", "'é\u{1F600}'", "1e21", "-0.0", "9007199254740993", "9e999", "0.1", "X'ff'"].map((id) => one(`id ${id}`, { id })),
  ...["X'31'", "'1'", "1800000000000", "1799999999999.5", "9007199254740993", "-9e999", "NULL"].map((at) => one(`auto revive ${at}`, { state: "'failed'", auto_revive_at: at })),
  ...["X''", "' '", "char(65279)"].flatMap((value) => ["pending_coverage_gaps", "verified_sessions", "requirements_json", "plan_coverage", "independent_review"].map((column) => (
    { name: `${column} ${value}`, statements: [row("a"), `UPDATE campaigns SET ${column} = ${value}`] }
  ))),
  { name: "two appointments, two finished", statements: [row("a", { state: "'failed'", auto_revive_at: "1" }), row("b", { state: "'failed'", auto_revive_at: "2" }), row("c", { state: "'cancelled'" }), row("d", { state: "'done'" })] },
  { name: "last finished of text, blob and number", statements: [row("a", { state: "'done'", updated_at: "'x'" }), row("b", { state: "'done'", updated_at: "X'01'" }), row("c", { state: "'cancelled'" })] },
  { name: "unreadable failed row without an appointment", statements: [row("a"), row("b", { state: "'failed'" }), "UPDATE campaigns SET requirements_json = X'00' WHERE id = 'b'"] },
  { name: "unreadable older finished row", statements: [row("a", { state: "'done'", updated_at: "9" }), row("b", { state: "'done'" }), "UPDATE campaigns SET requirements_json = X'00' WHERE id = 'a'"] },
  { name: "unreadable finished row behind an active one", statements: [row("a", { state: "'done'" }), row("b"), "UPDATE campaigns SET requirements_json = X'00' WHERE id = 'a'"] },
  { name: "no requirements column", statements: ["ALTER TABLE campaigns DROP COLUMN requirements_json", row("a")] },
  ...["milestones_json", "current_milestone", "last_error"].map((column) => ({
    name: `no ${column} column`,
    statements: [`ALTER TABLE campaigns DROP COLUMN ${column}`, "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, created_at, updated_at) VALUES ('a', 'c', 'cli', 'u', '/p', 'executing', 1, 2)",
      ...(column === "milestones_json" ? [] : [`UPDATE campaigns SET milestones_json = ${ladder('[{"title":"t"},{}]')}`])],
  })),
  { name: "no table", statements: ["DROP TABLE campaigns"] },
];

void record(cases);
