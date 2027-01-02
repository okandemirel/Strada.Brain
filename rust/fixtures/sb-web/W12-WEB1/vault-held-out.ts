// Records the query a vault is handed for filters of odd strings and values, by the dashboard's
// search route and by the `vault_search` tool. All data is invented. From the repository root:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-WEB1/vault-held-out.ts \
//     rust/fixtures/sb-web/W12-WEB1/vault-held-out.json
import { writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";

const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
(await load("utils/logger")).createLogger("error", join(tmpdir(), "record.log"));
const { handleVaultRoutes } = await load("dashboard/server-vault-routes");
const { VaultRegistry } = await load("vault/vault-registry");
const { VaultSearchTool } = await load("agents/tools/vault-search-tool");

const registry = new VaultRegistry();
let asked: string | null = null;
registry.register({
  id: "generic:22222222", kind: "framework", rootPath: "/invented",
  init: async () => {}, dispose: async () => {}, onUpdate: () => () => {},
  query: async (q: unknown) => { asked = JSON.stringify(q); return { hits: [], budgetUsed: 0, truncated: false }; },
});
const routed = (body: string) => new Promise<number>((done) => {
  let status = 0;
  const res = {
    headersSent: false, setHeader() {}, getHeader() { return undefined; },
    writeHead(code: number) { status = code; return this; },
    end() { done(status || 200); },
  };
  const req = Object.assign(Readable.from([Buffer.from(body)]), { headers: {}, socket: { remoteAddress: "127.0.0.1" } });
  handleVaultRoutes("/api/vaults/generic%3A22222222/search", "POST", req, res, { vaultRegistry: registry });
});

const lists = [
  '["\\ufeff\\ud800\\u00a0"]', '["\\ud83d","\\ude00"]', '["\\ud83d \\ude00","\\u2028\\udfff\\u2029x"]', '["\\udc00\\udc00","\\udc00\\udc00"]',
  '[["\\ud800"],{"a":"\\ud800"},"csharp",true,null]', '[" ","\\u3000"]', '[]', '"\\ud800"', '{"0":"\\ud800","length":1}', 'null', '["CSharp","\\ufffd","\\ud800"]',
  '["\\u0000\\ud800\\u0000","\\u180e\\udbff"]',
];
const filters = lists.flatMap((list, i) => [`"langFilter":${list}`, `"focusFiles":${list}`, `"focusFiles":${list},"langFilter":${lists[(i + 1) % lists.length]}`]);
const cases = [];
for (const filter of [...filters, '"pathGlob":["\\ud800"]', '"pathGlob":"\\ufeff\\ud800**\\udc00 "', '"topK":"3","budgetTokens":"\\ud800"']) {
  asked = null;
  const body = `{"text":"held \\udc00 out",${filter}}`;
  const status = await routed(body);
  const route = asked;
  asked = null;
  const input = `{"query":" held \\udc00 out",${filter}}`;
  const result = await new VaultSearchTool().execute(JSON.parse(input), { vaultRegistry: registry });
  cases.push({ body, status, route, input, tool: asked, content: result.content });
}
writeFileSync(process.env.SB_REPLAY_OUT!, `${JSON.stringify(cases, null, 1)}\n`);
process.exit(0);
