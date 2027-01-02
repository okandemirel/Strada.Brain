// Servers and requests for `../W10-WEB3/record-held-out.ts`: values that are not text, and text
// holding half of a character, in what the webhook, provider switch, trigger, circuit reset,
// tier and consolidation undo routes hand on. All data is invented. From the repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" TZ=UTC LANG=en_US.UTF-8 node --import tsx \
//     rust/fixtures/sb-web/W10-WEB3/record-held-out.ts rust/fixtures/sb-web/W12-WEB1/web3.json \
//     ../W12-WEB1/web3-cases.ts
type Json = any;
type Step = Record<string, Json>;

const post = (path: string, body: string, headers: Json[] = []): Step =>
  ({ method: "POST", path, headers: [["Content-Type", "application/json"], ...headers], body });
const hook = (body: string) => post("/api/webhook", body, [["X-Webhook-Secret", "the-hook-secret"]]);
const set = (table: Record<string, Json>): Step => ({ table });
const returns = (value?: Json) => (value === undefined ? {} : { returns: value });

// What `${action}` makes of each value: the description is read after every request.
const webhook: Step[] = [
  "5", "0", "-0", "false", "true", "1e21", "[]", '["a",[null,2]]', '["\\ud800","x"]', "{}", '{"b":1}', '"\\udc00 tail"', "null",
].flatMap((action) => [hook(`{"action":${action},"trigger":"first"}`), { hook: "first" }]);
// A context of any kind is taken.
webhook.push(...["5", '"c"', "null", "[1]", "0", '{"k":"\\ud800"}'].map((context) => hook(`{"action":"go","context":${context},"trigger":"first"}`)), { hook: "first" });

const switching: Step[] = [
  ...[
    '{"chatId":7,"provider":"one"}', '{"chatId":["a","b"],"provider":"one","model":"m"}', '{"chatId":true,"provider":"one"}',
    '{"chatId":{"k":1},"provider":"one"}', '{"chatId":"c\\ud800","provider":"one","model":"m"}', '{"chatId":"c","provider":"one","userId":"\\udc00 "}',
    '{"chatId":"c","provider":"one","conversationId":" \\ud800"}', '{"chatId":"c","provider":"one","model":0}', '{"chatId":"c","provider":"one","model":false}',
    '{"chatId":"c","provider":"one","model":5}', '{"chatId":"c","provider":"one","model":["a"]}', '{"chatId":"c","provider":"one","model":true}',
    '{"chatId":"c","provider":["one"]}', '{"chatId":"c","provider":5}', '{"chatId":"c","provider":"\\ud800"}',
  ].map((body) => post("/api/providers/switch", body)),
];

const control: Step[] = [
  set({ "heartbeat.fireNow": returns({ status: "not_found" }) }),
  post("/api/daemon/trigger", '{"name":"\\ud800"}'), post("/api/daemon/trigger", '{"name":"n\\udc00y"}'),
  post("/api/daemon/circuit/reset", '{"name":"\\ud800"}'), post("/api/daemon/circuit/reset", '{"name":"\\ufffd"}'),
  post("/api/delegations/tier", '{"type":"a\\ud800","tier":"cheap"}'),
  set({ "engine.undo": { throws: "Consolidation log entry not found: \ud800" } }),
  post("/api/consolidation/undo", '{"logId":"\\ud800"}'),
];

export const servers = [
  { name: "webhook values", setup: { services: [], webhooks: ["first", "second"] }, steps: webhook },
  { name: "switch values", setup: { services: ["providers"], table: {
    "providers.listAvailable": returns([{ name: "one" }]), "providers.setPreference": returns(),
  } }, steps: switching },
  { name: "ids", setup: { services: ["cli", "heartbeat", "looping", "queue", "tiers", "engine"], breakers: [["\ufffd", 0]], databases: { daemon: [] } }, steps: control },
];
