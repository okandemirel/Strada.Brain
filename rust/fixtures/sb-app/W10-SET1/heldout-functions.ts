// The functions setup, the doctor and boot share, over odd names, keys, results and pages.
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";

pin({ now: 1_700_000_000_000 });
const bin = join(process.env.HOME!, "bin");
mkdirSync(bin, { recursive: true });
for (const name of ["claude", "codex", "npm", "git", "gh", "which"]) {
  writeFileSync(join(bin, name), "#!/bin/sh\nexit 1\n");
  chmodSync(join(bin, name), 0o755);
}
process.env.PATH = `${bin}:/usr/bin:/bin`;
console.log = console.warn = console.error = () => {};

const sink: string[][] = [];
globalThis.fetch = (async (input: unknown, init: RequestInit = {}) => {
  const url = String(input);
  const headers = new Headers(init.headers);
  sink.push([url, init.method ?? "GET", headers.get("authorization") ?? headers.get("x-api-key") ?? ""]);
  const status = url.includes("deepseek") ? 401 : url.includes("groq") ? 500 : url.includes("mistral") ? 299 : 200;
  return new Response('{"data":[]}', { status, headers: { "content-type": "application/json" } });
}) as typeof fetch;

const NAMES = [
  "", ",", " , ", "kimi", " KIMI ,kimi", "Claude,claude,CLAUDE", "\u0130,i\u0307", "\ufeffkimi\u00a0,\u2003kimi", "a\nb,A\nB", "kimi;claude", "\u03a3\u03a3,\u03c3\u03c2",
  "constructor,toString,__proto__", "\u1680x\u180e", "K,k",
];
const KEYS: Record<string, string>[] = [
  {}, { claude: "" }, { anthropic: "a" }, { claude: "c", anthropic: "" }, { openrouter: "o", kimi: "k", openai: "p" }, { opencode: "z", opencode2: "", opencode3: "y" },
  { Kimi: "k", unknown: "u" }, { gemini: " " }, { ollama: "" },
];
const USED = ["ollama", "claude", "anthropic", "opencode", "opencode2", "kimi", "Kimi", "unknown", "", "constructor", "__proto__", "hasOwnProperty", "gemini", "OLLAMA"];
const failure = (providerId: string, detail = "it failed.") => ({ providerId, providerName: providerId.toUpperCase(), detail });
const VERDICTS: { passed: string[]; failures: ReturnType<typeof failure>[]; requested: string[] }[] = [
  { passed: [], failures: [], requested: [] },
  { passed: [], failures: [], requested: ["kimi"] },
  { passed: [], failures: [failure("kimi", " two  spaces "), failure("kimi", "")], requested: [] },
  { passed: ["kimi"], failures: [], requested: ["claude"] },
  { passed: [" Kimi ", "kimi", ""], failures: [failure(" KIMI"), failure("")], requested: ["", "  ", "kimi"] },
  { passed: ["kimi", "groq"], failures: [failure("claude"), failure("openai")], requested: [" Claude", "openai", "kimi", "groq"] },
  { passed: ["kimi"], failures: [failure("claude")], requested: ["kimi", "claude"] },
  { passed: ["kimi"], failures: [failure("claude")], requested: [] },
  { passed: ["kimi"], failures: [failure("", "nobody.")], requested: ["claude"] },
  { passed: ["", " "], failures: [], requested: ["kimi"] },
  { passed: ["a\"b"], failures: [failure("c\"d", "\u2003")], requested: ["c\"d"] },
];
const key = (apiKey: string) => ({ apiKey });
const PREFLIGHTS: { names: string[]; credentials: Record<string, Record<string, string>>; models?: Record<string, string>; baseUrls?: Record<string, string> }[] = [
  { names: [], credentials: {} },
  { names: ["", "  "], credentials: {} },
  { names: [" KIMI", "kimi", "Kimi "], credentials: { kimi: key("k1") } },
  { names: ["kimi"], credentials: { KIMI: key("k1") } },
  { names: ["kimi", "deepseek", "groq", "mistral", "together"], credentials: { kimi: key("k1"), deepseek: key("d1"), groq: key("g1"), mistral: key("m1"), together: key("") } },
  { names: ["nonsense", "constructor", "__proto__"], credentials: { nonsense: key("n1") }, baseUrls: { nonsense: "https://none.example/v1" } },
  { names: ["nonsense"], credentials: { nonsense: key("n1") }, models: { nonsense: "m" } },
  { names: ["kimi", "opencode"], credentials: { kimi: key("k1"), opencode: key("o1") }, models: { kimi: "", opencode: "a b" }, baseUrls: { kimi: "https://zen.example/v1/", opencode: "" } },
  { names: ["claude", "anthropic"], credentials: { claude: key("c1"), anthropic: {} } },
  { names: ["claude", "anthropic"], credentials: { claude: { anthropicAuthMode: "claude-subscription" }, anthropic: { anthropicAuthMode: "claude-subscription", anthropicAuthToken: "t1", apiKey: "c1" } } },
  { names: ["claude"], credentials: { claude: { anthropicAuthMode: "api-key", anthropicAuthToken: "t1", apiKey: "c1" } } },
  { names: ["claude"], credentials: { claude: { anthropicAuthToken: "t1" } } },
  { names: ["openai"], credentials: { openai: { openaiAuthMode: "api-key", apiKey: "p1" } } },
  { names: ["openai"], credentials: { openai: { openaiAuthMode: "chatgpt-subscription", apiKey: "p1", openaiChatgptAuthFile: "/nowhere/auth.json" } } },
  { names: ["openai"], credentials: { openai: { openaiAuthMode: "api-key", apiKey: "p1", openaiChatgptAuthFile: "/nowhere/auth.json" } } },
  { names: ["openai"], credentials: { openai: { openaiSubscriptionAccessToken: "opaque", openaiSubscriptionAccountId: "acc" } } },
  { names: ["openai"], credentials: { openai: { openaiSubscriptionAccessToken: "opaque" } } },
  { names: ["ollama", "gemini", "qwen", "minimax", "fireworks", "openrouter", "opencode2", "opencode3"], credentials: Object.fromEntries(["gemini", "qwen", "minimax", "fireworks", "openrouter", "opencode2", "opencode3"].map((name) => [name, key(`${name}-1`)])) },
];
const PAGES = [
  "", "<html></html>", "<HTML><HEAD></HEAD></HTML>", "<head></head><head></head>", "</head>", '<div id="root"></div>', '<div id="root" class="x"></div><div id="root"></div>', "<div id='root'></div>",
  '<html><head></head><body><div id="root"></div></body></html>', '<html><head></head><body><div class="a" id="root"></div></body></html>', '<div  id="root"></div>', '<head>$&$1$$</head>',
];

async function main() {
  const config = await import("../../../../src/core/provider-config.js");
  const { evaluateChainReadiness } = await import("../../../../src/core/chain-readiness.js");
  const { preflightResponseProviders, formatProviderPreflightFailures } = await import("../../../../src/core/response-provider-preflight.js");
  const wizard = await import("../../../../src/core/setup-wizard.js");
  const preflights = [];
  for (const { names, credentials, models, baseUrls } of PREFLIGHTS) {
    sink.length = 0;
    const result = await preflightResponseProviders(names, credentials as never, models, baseUrls);
    preflights.push({ names, credentials, models, baseUrls, result, called: [...sink] });
  }
  const out = {
    names: NAMES.map((chain) => ({ chain, names: config.normalizeProviderNames(chain) })),
    keys: KEYS.map((keys) => ({
      keys, detected: config.detectConfiguredProviderNames(keys),
      usable: USED.map((name) => ({ name, usable: config.hasUsableProviderConfig(name, keys) })),
    })),
    verdicts: VERDICTS.map(({ passed, failures, requested }) => ({
      passed, failures, requested, text: formatProviderPreflightFailures(failures),
      verdict: evaluateChainReadiness({ passedProviderIds: passed, failures }, { requestedProviderIds: requested }),
    })),
    preflights,
    pages: PAGES.map((html) => ({ html, marked: wizard.injectSetupModeMarker(html) })),
    urls: [[1, 0], [65535, 1.5], [3000, 1e21], [80, -1]].map(([port, bust]) => ({ port, bust, ready: wizard.buildSetupReadyUrl(port!), access: wizard.buildSetupAccessUrl(port!, bust) })),
  };
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify(out, null, 1) + "\n");
  process.exit(0);
}

void main();
