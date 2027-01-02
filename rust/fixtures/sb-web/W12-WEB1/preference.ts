// Records what the original's `ProviderManager.setPreference` keeps, over its real preference
// store, for a chat and a model as a request body may hold them. From the repository root:
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W12-WEB1/preference.ts \
//     rust/fixtures/sb-web/W12-WEB1/preference.json
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";

const src = "../../../../src";
const load = async (path: string) => (await import(`${src}/${path}.js`)) as Record<string, any>;
(await load("utils/logger")).createLogger("error", join(tmpdir(), "record.log"));
const { ProviderManager } = await load("agents/providers/provider-manager");
const { ProviderPreferenceStore } = await load("agents/providers/provider-preferences");

const LISTED = ["a", "one/x", "y/z", "5"];
const chats = [7, -0.5, true, ["a"], ["a", "b"], [], {}, { k: 1 }, { "1": 1 }, "c\ud800", "__strada_global_default__", ["__strada_global_default__"]];
const models = [undefined, null, "", "a", "x", "z", "nope", 0, 5, false, true, ["a"], ["nope"], ["one", "x"], ["one/x"], [], [["a"]], [null], [5]];
const cases: [unknown, unknown, string[]][] = [
  ...chats.map((chat) => [chat, "a", LISTED] as [unknown, unknown, string[]]),
  ...models.flatMap((model) => [LISTED, []].map((listed) => ["c", model, listed] as [unknown, unknown, string[]])),
];

const recorded = [];
for (const [chat, model, listed] of cases) {
  const path = join(mkdtempSync(join(tmpdir(), "sb-pref-")), "p.db");
  const preferences = new ProviderPreferenceStore(path);
  preferences.initialize();
  const manager = Object.assign(Object.create(ProviderManager.prototype), {
    preferences,
    modelCatalog: { getProviderModels: () => listed.map((id) => ({ id })) },
  });
  let thrown: string | null = null;
  try {
    manager.setPreference(chat, "one", model, "strada-preference-bias");
  } catch (error) {
    thrown = `${(error as Error).name}: ${(error as Error).message}`;
  }
  const db = new Database(path, { readonly: true });
  const rows = db.prepare("SELECT chat_id, typeof(chat_id) AS chat_type, model, typeof(model) AS model_type FROM provider_preferences ORDER BY rowid").all();
  db.close();
  recorded.push({ chat, ...(model === undefined ? {} : { model }), listed, thrown, rows });
}
writeFileSync(process.env.SB_REPLAY_OUT!, `${JSON.stringify(recorded)}\n`);
process.exit(0);
