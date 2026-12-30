// The checker's runs, recorded with SB_CASES=./heldout-cases.ts. A line that ends in `<END>` is
// sent without a newline and ends the input.
import type { Case } from "./cases.ts";

const key = (name: string) => "sk-" + name + "-invented-000";

const project = (deps = "{}"): Record<string, string> => ({
  "Game/Packages/manifest.json": `{"dependencies":${deps}}\n`,
  "Game/Assets/.keep": "",
});

const METHOD = "  Choose [1/2] (default: 1): ";
const UNITY = "? Unity project path: ";
const INSTALL = "Install Strada.MCP now? [Y/n]: ";
const WHERE = "(default: packages): ";
const TRUST = "load its Unity tools? [Y/n]: ";
const PROVIDERS = "[default: claude]: ";
const MORE = "multi-agent orchestration? [y/N]: ";
const ADD = "? Additional response provider (";
const CLAUDE_MODE = "(api-key/claude-subscription) [default: api-key]: ";
const OPENAI_MODE = "(api-key/chatgpt-subscription) [default: api-key]: ";
const EMBEDDING = "? Embedding provider (";
const CHANNEL = "? Default channel (";
const LANGUAGE = "? Language (";
const UPDATE = "Update it? Keys you added by hand are kept. [y/N]: ";
const INSTEAD = "Continue with terminal setup instead? [Y/n]: ";

type Steps = Case["steps"];
const start: Steps = [[UNITY, "<DIR>/Game"], [INSTALL, "n"]];
const labels = {
  openai: "OpenAI", deepseek: "DeepSeek", kimi: "Kimi", qwen: "Qwen", gemini: "Gemini", groq: "Groq",
  mistral: "Mistral", together: "Together", fireworks: "Fireworks", minimax: "MiniMax", opencode: "OpenCode",
};
const every = [...Object.keys(labels), "ollama"];

const heldout: Case[] = [
  { name: "the last answer has no newline", steps: [[METHOD, "2<END>"]] },
  { name: "the path has no newline", mode: "terminal", files: project(), steps: [[UNITY, "<DIR>/Game<END>"]] },
  {
    name: "a comma alone is an empty chain",
    mode: "terminal",
    files: project(),
    steps: [...start, [PROVIDERS, ","], [EMBEDDING, ""], [CHANNEL, ""], [LANGUAGE, ""]],
  },
  {
    name: "other line ends, a path with dots, units of an answer",
    mode: "terminal",
    files: project(),
    steps: [
      [UNITY, "<DIR>/none/../Game"],
      [UNITY, " <DIR>/Game/Assets/..//\r"],
      [INSTALL, "n\u2028y"],
      [PROVIDERS, "K\u0130M\u0130"],
      [PROVIDERS, "\u00a0Groq\ufeff, MISTRAL\r"],
      ["? Groq API key: ", key("groq") + "\u2029lost"],
      ["? Mistral API key: ", "a b\tc \"d\""],
      [EMBEDDING, "Qwen"],
      ["? Qwen embedding API key: ", "\u{1F989}\u{1F989}\u{1F989}"],
      ["? Qwen embedding API key: ", "\u{1F989}\u{1F989}\u{1F989}\u{1F989}"],
      [CHANNEL, "slack"],
      ["(xoxb-...): ", "a\\nb $HOME # `c`"],
      ["(socket mode)): ", "it's \"both\""],
      [LANGUAGE, "FR"],
    ],
  },
  {
    name: "every provider added one by one",
    mode: "terminal",
    files: project(),
    steps: [
      ...start,
      [PROVIDERS, "claude"],
      ...every.flatMap((name): Steps => [[MORE, "y"], [ADD, name]]),
      [CLAUDE_MODE, "API-KEY"],
      ["? Claude API key: ", key("refused")],
      [OPENAI_MODE, "api-key"],
      ...Object.entries(labels).map(([name, label]): [string, string] => [
        `? ${label} API key: `,
        name === "groq" || name === "openai" ? key("refused") : key(name),
      ]),
      [EMBEDDING, ""],
      [CHANNEL, ""],
      [LANGUAGE, ""],
    ],
  },
  {
    name: "openai subscription alone, never signed in",
    mode: "terminal",
    files: project(),
    steps: [...start, [PROVIDERS, "openai"], [MORE, ""], [OPENAI_MODE, "ChatGPT-Subscription"], [EMBEDDING, ""], ["? OpenAI embedding API key: ", key("embed")], [CHANNEL, ""], [LANGUAGE, ""]],
  },
  {
    name: "claude subscription refused",
    mode: "terminal",
    files: project(),
    steps: [...start, [PROVIDERS, "claude"], [MORE, "yep"], [CLAUDE_MODE, "claude-subscription"], ["? Claude auth token: ", "refused-invented-0"], [EMBEDDING, "ollama"], [CHANNEL, ""], [LANGUAGE, ""]],
  },
  {
    name: "claude subscription over a file of another channel, rag stays off",
    mode: "terminal",
    files: {
      ...project(),
      "home/.strada/.env":
        "\ufeff# mine\r\nexport RAG_ENABLED = 'false'\r\nEMBEDDING_MODEL=\"kept # one\"\r\nTELEGRAM_BOT_TOKEN=1:gone\r\nMINE=1\r\nMINE=2\r\nANTHROPIC_API_KEY=gone\r\nLOG_LEVEL=debug\r\nSTRADA_BUDGET_DAILY_USD=2.5\r\n",
    },
    steps: [...start, [PROVIDERS, "claude,kimi"], [CLAUDE_MODE, "claude-subscription"], ["? Claude auth token: ", "tok-invented-0123456789"], ["? Kimi API key: ", key("kimi")], [EMBEDDING, "auto"], [CHANNEL, ""], [LANGUAGE, ""], [UPDATE, "Y"]],
  },
  {
    name: "an empty file is updated",
    mode: "terminal",
    files: { ...project(), "home/.strada/.env": "" },
    steps: [...start, [PROVIDERS, "ollama,ollama"], [PROVIDERS, "ollama,"], [MORE, ""], [EMBEDDING, ""], [CHANNEL, ""], [LANGUAGE, ""], [UPDATE, "y"]],
  },
  {
    name: "three blank tokens",
    mode: "terminal",
    files: project(),
    steps: [...start, [PROVIDERS, "ollama"], [MORE, ""], [EMBEDDING, ""], [CHANNEL, "discord"], ["Reset Token): ", ""], ["Reset Token): ", " "], ["Reset Token): ", "\t"]],
  },
  {
    name: "strada mcp installed into assets from another address, trusted beforehand",
    mode: "terminal",
    env: { STRADA_MCP_REPO_URL: "https://example.invalid/mcp.git", STRADA_MCP_ALLOW_PROJECT_LOCAL: " On ", STRADA_MCP_PATH: "" },
    files: { ...project(), "Game/.git/HEAD": "ref: refs/heads/main\n" },
    steps: [[UNITY, "<DIR>/Game/"], [INSTALL, "no"], [WHERE, " ASSETS "], [PROVIDERS, null]],
  },
  {
    name: "versions that are no text",
    mode: "terminal",
    env: { STRADA_MCP_PATH: "<DIR>/mcp" },
    files: {
      ...project('{"com.strada.core":"file:Submodules/Strada.Core","com.strada.modules":"file:Submodules/Strada.Modules"}'),
      "Game/Packages/Submodules/Strada.Core/package.json": '{"name":"com.strada.core","version":1.50}',
      "Game/Packages/Submodules/Strada.Modules/package.json": '{"name":"com.strada.modules","version":[1,null,{"a":2}]}',
      "mcp/package.json": '{"name":"strada-mcp","version":null}',
    },
    steps: [[UNITY, "<DIR>/Game"], [PROVIDERS, null]],
  },
  {
    name: "input ends at the trust question",
    mode: "terminal",
    env: { STRADA_MCP_ALLOW_PROJECT_LOCAL: "enabled" },
    files: { ...project(), "Game/Packages/Submodules/Strada.MCP/package.json": '{"name":"strada-mcp","version":""}' },
    steps: [[UNITY, "<DIR>/Game"], [TRUST, "n<END>"]],
  },
  {
    name: "portal installed but not built, build fails",
    mode: "web",
    env: { SB_NPM_BUILD: "3" },
    portal: { "node_modules/.keep": "", "dist/index.html": "x", "dist/assets/app.js.map": "" },
    steps: [[INSTEAD, "n"]],
  },
  { name: "no npm on the path", env: { PATH: "<DIR>/none" }, steps: [[METHOD, "3"], [INSTEAD, null]] },
  {
    name: "a portal of styles alone, no browser to open",
    env: { PATH: "<DIR>/none" },
    portal: { "dist/index.html": "<html><head></head><body></body></html>\n", "dist/assets/site.css": "" },
    kill: true,
    steps: [[METHOD, "web"], ["  Please open: ", "ignored"]],
  },
  {
    name: "three paths that are no folder",
    mode: "terminal",
    files: { "file.txt": "x" },
    steps: [[UNITY, "/none/.."], [UNITY, "<DIR>/file.txt/"], [UNITY, "~/Game"]],
  },
  { name: "web port below zero", mode: "web", built: true, env: { SETUP_WIZARD_PORT: " -1.5" }, steps: [] },
  {
    name: "web port zero",
    mode: "web",
    built: true,
    env: { SETUP_WIZARD_PORT: "0x1F90" },
    kill: true,
    steps: [["didn't open automatically)", "ignored"], ["<commands>", "xdg-open"]],
  },
];
export { heldout as cases };
