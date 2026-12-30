// The checker's odd inputs for the exported functions, recorded with
//   sh rust/fixtures/sb-app/W10-SET2/record.sh rust/fixtures/sb-app/W10-SET2/heldout-pure.ts \
//     rust/fixtures/sb-app/W10-SET2/pure/heldout.json
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import * as wizard from "../../../../src/core/terminal-wizard.ts";

const key = (name: string) => "sk-" + name + "-invented-000";
const base = { unityProjectPath: "/p", provider: "claude", embeddingProvider: "auto", channel: "web", language: "en" };

const answers: Record<string, unknown>[] = [
  { ...base, provider: "", language: "", channel: "", unityProjectPath: "" },
  { ...base, provider: " OpenAI ", apiKey: key("raw"), openaiAuthMode: "api-key" },
  { ...base, provider: "kimi", apiKey: "  " + key("k") + "\r\n", providerChain: [" ", "KIMI", "kimi ", "Ollama"] },
  { ...base, providerChain: ["claude"], providerAuthModes: { claude: "chatgpt-subscription" }, providerCredentials: { claude: "a#b" } },
  { ...base, providerChain: ["claude", "openai"], providerAuthModes: { claude: "claude-subscription", openai: "claude-subscription" }, providerCredentials: { claude: "\n", openai: key("o") } },
  { ...base, providerChain: ["openai"], providerAuthModes: { openai: "chatgpt-subscription" }, providerCredentials: { openai: key("o") }, embeddingApiKey: "  " },
  { ...base, providerChain: ["openai"], openaiAuthMode: "chatgpt-subscription", providerCredentials: { openai: key("o") } },
  { ...base, providerChain: ["openai"], openaiAuthMode: "chatgpt-subscription", embeddingProvider: "OPENAI", embeddingApiKey: " e'mb " },
  { ...base, providerChain: ["voyage", "claude"], providerCredentials: { voyage: "v" }, embeddingProvider: "Voyage", embeddingApiKey: "w" },
  { ...base, embeddingProvider: "voyage", embeddingApiKey: "w" },
  { ...base, embeddingProvider: "claude", apiKey: "c", stradaMcpAllowProjectLocal: false },
  { ...base, embeddingProvider: "deepseek", embeddingApiKey: " d\\e ", stradaMcpAllowProjectLocal: true },
  { ...base, embeddingProvider: "ollama", providerChain: ["gemini"], embeddingApiKey: "unused" },
  { ...base, providerChain: ["gemini"], providerCredentials: { gemini: "g" }, embeddingApiKey: "" , embeddingProvider: "gemini" },
  { ...base, providerChain: ["gemini", "qwen"], providerCredentials: { qwen: "q" }, embeddingProvider: "" },
  { ...base, providerChain: ["opencode"], opencodePlatform: " GO ", opencodeDefaultModel: " a/b:c-1.0_x\n" },
  { ...base, providerChain: ["opencode"], opencodePlatform: "gone", opencodeDefaultModel: "a b" },
  { ...base, providerChain: ["ollama", "minimax"], opencodeDefaultModel: "m", providerCredentials: { ollama: "o", minimax: "it's" } },
  { ...base, channel: " Telegram\n", channelCredentials: { TELEGRAM_BOT_TOKEN: "\"q\" 'r'", ALLOWED_TELEGRAM_USER_IDS: "1,\n2", DISCORD_BOT_TOKEN: "no" }, language: " E\nN " },
  { ...base, unityProjectPath: " C:\\Games\\new `x`  ", channel: "slack", channelCredentials: { SLACK_APP_TOKEN: "\ufeff x\ty \u2028 z" } },
  { ...base, unityProjectPath: "/a'b\"c`d" },
];

const credentials = [
  ["telegram", {}],
  [" TELEGRAM ", { TELEGRAM_BOT_TOKEN: "\r\n", ALLOWED_TELEGRAM_USER_IDS: "1" }],
  ["Slack", { SLACK_BOT_TOKEN: "x" }],
  ["discord", { DISCORD_BOT_TOKEN: "\u00a0" }],
  ["irc", {}],
  ["", {}],
] as const;

const rags = [
  { providerChain: [] },
  { providerChain: [" OLLAMA "] },
  { providerChain: ["claude", " Qwen"], providerCredentials: { qwen: " q " } },
  { providerChain: ["gemini", "openai"], providerCredentials: { openai: "o" } },
  { providerChain: ["gemini"], providerCredentials: { gemini: " \t" } },
  { providerChain: ["claude"], embeddingProvider: " AUTO " },
  { providerChain: ["claude"], embeddingProvider: "Together", providerCredentials: { together: "t" }, embeddingApiKey: "" },
  { providerChain: ["claude"], embeddingProvider: "Together", providerCredentials: { together: "t" } },
  { providerChain: ["claude"], embeddingProvider: "V\u0130" },
  { providerChain: ["claude"], embeddingProvider: "minimax" },
];

const owned = [
  [{}, {}],
  [{ RAG_ENABLED: " false " }, { EMBEDDING_PROVIDER: "auto" }],
  [{ RAG_ENABLED: "FALSE", EMBEDDING_PROVIDER: " " }, { EMBEDDING_PROVIDER: "auto" }],
  [{ EMBEDDING_PROVIDER: "Gemini" }, { EMBEDDING_PROVIDER: "gemini" }],
  [{ RAG_ENABLED: "false", EMBEDDING_PROVIDER: "a" }, { RAG_ENABLED: "false", EMBEDDING_PROVIDER: "b" }],
] as const;

const chains = [[], ["CLAUDE", " ollama ", "nope", ""], ["openai,kimi"]];
const platforms = [undefined, "", " Go ", "ZEN", "go2"];
const sanitized = ["\r\n", " a\r\nb ", "\ufeffx\u2028", "\u0085y"];

/** [preferred, attempts, free ports, other ports] */
const searches: [number, number, number[], number[] | undefined][] = [
  [65535, 3, [65537], undefined],
  [3000, 0, [5100], undefined],
  [5000, 100, [5100], undefined],
  [5001, 100, [5100, 5173], undefined],
  [3000, 2, [], [3000, 3001, 2999, 3002]],
  [1.5, 2, [3.5], [3.5]],
  [Number.NaN, 2, [5050], undefined],
];
async function search([preferred, attempts, free, others]: (typeof searches)[number]) {
  const asked: string[] = [];
  const answer = await wizard
    .findAvailableSetupWizardPort(preferred, attempts, async (port) => (asked.push(String(port)), free.includes(port)), others)
    .then(String, (error: Error) => error.message);
  return { search: [String(preferred), attempts, free, others ?? null], asked: asked.join(" "), answer };
}

/** What the browser is started with, by a program that writes its arguments down. */
async function browser(platform: string, program: string) {
  const bin = join(process.env.HOME!, `bin-${platform}`);
  const seen = join(bin, "seen");
  mkdirSync(bin);
  writeFileSync(join(bin, program), `#!/bin/sh\nprintf '%s\\n' "$@" > "${seen}.part"\n/bin/mv "${seen}.part" "${seen}"\n`);
  chmodSync(join(bin, program), 0o755);
  const before = { path: process.env.PATH, platform: process.platform };
  process.env.PATH = bin;
  Object.defineProperty(process, "platform", { value: platform });
  let url = "";
  await wizard.launchWebSetupWizard({
    requestedPort: 3000,
    findPort: async (port) => port,
    createWizard: () => ({ listen: async () => {}, waitForCompletion: async () => {} }) as never,
    waitForUrlReady: async (opened) => void (url = opened),
  });
  process.env.PATH = before.path;
  Object.defineProperty(process, "platform", { value: before.platform });
  while (!existsSync(seen)) spawnSync("sleep", ["0.05"]);
  const still = (text: string) => text.replace(/t=\d+/, "t=1");
  return { platform, url: still(url), program, args: still(readFileSync(seen, "utf8")).trimEnd().split("\n") };
}

// `link` leads to `real/inner`; `real/beside` and `next` each lie beside one end of it.
const root = join(realpathSync(process.env.HOME!), "tree");
for (const folder of ["real/inner", "real/beside", "next"]) mkdirSync(join(root, folder), { recursive: true });
writeFileSync(join(root, "file"), "");
symlinkSync("real/inner", join(root, "link"));
symlinkSync("loop", join(root, "loop"));
symlinkSync("gone", join(root, "dangling"));
const paths = [
  "/link", "/link/", "/link/..", "/link/../beside", "/link/../next", "/link/../../next", "/real/../next/.",
  "/none/../next", "/file", "/file/", "/file/.", "/file/..", "/file/../next", "/file/next", "/loop", "/dangling",
  "/dangling/..", "/next\0",
];

const attempt = (run: () => string) => {
  try {
    return run().replace(/(setup on )\S+/, "$1<TS>");
  } catch (error) {
    return `<threw> ${(error as Error).message}`;
  }
};

const log = console.log;
console.log = () => {};
const out = {
  env: answers.map((a) => ({ answers: a, text: attempt(() => wizard.generateEnvContent(a as never)) })),
  credentials: credentials.map(([channel, values]) => ({
    channel,
    values,
    fields: wizard.getChannelCredentialFields(channel).map((f) => f.envKey),
    error: wizard.validateChannelCredentials(channel, values).error ?? null,
  })),
  rag: rags.map((input) => ({ input, ...wizard.resolveRagSetup(input) })),
  owned: owned.map(([existing, generated]) => ({
    existing,
    generated,
    keys: [...wizard.terminalWizardOwnedEnvKeysFor(existing, generated)],
  })),
  defaults: [...wizard.TERMINAL_WIZARD_DEFAULT_ENV_KEYS],
  remaining: chains.map((chain) => ({ chain, left: wizard.getRemainingResponseProviderChoices(chain) })),
  opencode: platforms.map((p) => ({ platform: p ?? null, url: wizard.getOpencodeBaseUrl(p) })),
  sanitized: sanitized.map((text) => ({ text, clean: wizard.sanitizeEnvValue(text) })),
  paths: paths.map((path) => ({
    path,
    error: wizard.validateUnityPath(root + path).error?.replace(root, "<ROOT>") ?? null,
  })),
  ports: await Promise.all(searches.map(search)),
  browsers: [await browser("linux", "xdg-open"), await browser("darwin", "open"), await browser("win32", "cmd")],
};
console.log = log;
writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(out, null, 1) + "\n");
