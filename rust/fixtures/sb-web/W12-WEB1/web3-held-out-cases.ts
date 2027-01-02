// More servers and requests for `../W10-WEB3/record-held-out.ts`, of the kinds `web3-cases.ts`
// has: names quoted out of a list, deep lists, a provider whose own name holds half of a
// character, and a persona's identity. All data is invented. From the repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 node --import tsx \
//     rust/fixtures/sb-web/W10-WEB3/record-held-out.ts rust/fixtures/sb-web/W12-WEB1/web3-held-out.json \
//     ../W12-WEB1/web3-held-out-cases.ts
type Json = any;
type Step = Record<string, Json>;

const post = (path: string, body: string, headers: Json[] = []): Step =>
  ({ method: "POST", path, headers: [["Content-Type", "application/json"], ...headers], body });
const hook = (body: string, source: Json[] = []) => post("/api/webhook", body, [["X-Webhook-Secret", "the-hook-secret"], ...source]);
const set = (table: Record<string, Json>): Step => ({ table });
const returns = (value?: Json) => (value === undefined ? {} : { returns: value });
const nested = (depth: number, inside: string) => "[".repeat(depth) + inside + "]".repeat(depth);

const webhook: Step[] = [
  ...['["first"]', "5", "true", '["\\ud800"]', '[["a"],"\\udc00"]', '"\\ud800"', '" first"', "{}", '{"toString":1}', "0", '""', "null"].map((trigger) => hook(`{"action":"go","trigger":${trigger}}`)),
  { hook: "first" },
  ...["[1]", '"text"', "7", '{"__proto__":{"action":"x"}}', '{"action":"a","action":0}'].map((body) => hook(body)),
  ...[nested(4000, '"\\ud800"'), '[{"valueOf":1},"\\udc00",[[],[null]]]', "1e-7", '"\\ufffd\\ud800"'].flatMap((action) => [hook(`{"action":${action}}`, [["X-Webhook-Source", "lab"]]), { hook: "first" }]),
  hook(`{"action":"go","trigger":${nested(4000, "5")}}`),
  hook('{"action":1,"context":{"deep":[1]}}', [["X-Webhook-Source", ""]]), hook('{"action":2}'), { hook: "first" }, { hook: "first" },
];

const switching: Step[] = [
  ...[
    '{"chatId":"c","provider":"p\\ud800"}', '{"chatId":"c","provider":"p\\ufffd"}', '{"chatId":"c","provider":"\\ufffd"}', '{"chatId":"c","provider":["p\\ud800"]}',
    '{"chatId":"c","provider":{"toString":1}}', '{"chatId":{"toString":1},"provider":"one"}', '{"chatId":"c","provider":"one","userId":5}', '{"chatId":"c","provider":"one","userId":"","conversationId":["x"]}',
    '{"chatId":"c","provider":"one","userId":"u","conversationId":5}', '{"chatId":"c","provider":"one","userId":null,"conversationId":"\\ufeff k \\u2003"}',
    '{"chatId":" c ","provider":"one"}', '{"chatId":"c","provider":"one","model":{"a":1}}', '{"chatId":"c","provider":"one","model":{"toString":1}}', '{"chatId":"c","provider":"one","model":[["a"]]}',
    '{"chatId":"c","provider":"one","model":["a","b"]}', '{"chatId":"c","provider":"one","model":"a\\ud800"}', '{"chatId":"c","provider":"one","model":null}', '{"chatId":"c","provider":"one","model":""}',
    '{"chatId":"c","provider":"one","selectionMode":["strada-hard-pin"]}', '{"chatId":"c","provider":"one","hardPin":"true"}', '{"chatId":"c","provider":"one","selectionMode":"strada-hard-pin","model":5}',
    `{"chatId":${JSON.stringify(["a".repeat(200)])},"provider":"one"}`, `{"chatId":"c","provider":"one","userId":${JSON.stringify(["a".repeat(200)])}}`, `{"chatId":"c","provider":"one","userId":"${"\\ud800".repeat(128)}"}`,
    `{"chatId":"c","provider":"one","userId":"${"\\ud800".repeat(129)}"}`, '{"chatId":"c","provider":"","model":"a"}', "[]",
  ].map((body) => post("/api/providers/switch", body)),
  set({ "providers.setPreference": { throws: "no \ufffd" } }),
  post("/api/providers/switch", '{"chatId":"c","provider":"p\\ud800","model":["m"]}'),
];

const persona: Step[] = [
  '{"profile":"calm","chatId":"c\\ud800"}', '{"profile":"calm","chatId":"c","userId":" \\udc00 "}', '{"profile":"calm","conversationId":"\\ud83d","userId":5}', `{"profile":"calm","chatId":"${"\\ud800".repeat(129)}"}`, '{"profile":"calm\\ud800","chatId":"c"}',
].map((body) => post("/api/personality/switch", body));

const control: Step[] = [
  set({ "heartbeat.fireNow": returns({ status: "refused", gate: "not_due", reason: "r\ufffd" }) }),
  post("/api/daemon/trigger", '{"name":"a\\ud800"}'),
  set({ "heartbeat.fireNow": returns({ status: "submitted", taskId: "t" }) }),
  post("/api/daemon/trigger", '{"name":"\\udc00"}'), post("/api/daemon/trigger", '{"name":["a"]}'),
  post("/api/daemon/circuit/reset", '{"name":"x\\ud800"}'), post("/api/daemon/circuit/reset", '{"name":"x\\ufffd"}'),
  set({ "engine.undo": returns() }),
  post("/api/consolidation/undo", '{"logId":"l\\udc00"}'),
  set({ "engine.undo": { throws: "Consolidation log entry is already undone" } }),
  post("/api/consolidation/undo", '{"logId":"l\\udc00"}'),
];

export const servers = [
  { name: "webhook names and lists", setup: { services: [], webhooks: ["first", "second"] }, steps: webhook },
  { name: "provider names", setup: { services: ["providers"], table: {
    "providers.listAvailable": returns([{ name: "one" }, { name: "p\ud800" }]), "providers.setPreference": returns(),
  } }, steps: switching },
  { name: "persona identities", setup: { services: ["souls", "users"], table: {
    "souls.getProfiles": returns(["calm"]), "users.setActivePersona": returns(),
  } }, steps: persona },
  { name: "more ids", setup: { services: ["cli", "heartbeat", "looping", "queue", "tiers", "engine"], breakers: [["x\ufffd", 0]], databases: { daemon: [] } }, steps: control },
];
