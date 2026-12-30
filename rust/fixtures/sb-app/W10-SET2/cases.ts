// The recorded runs. A step is [text to wait for, line to send]; `null` ends the input.
export interface Case {
  name: string;
  mode?: "terminal" | "web";
  env?: Record<string, string>;
  files?: Record<string, string>;
  built?: boolean;
  /** Files under `web-portal` of the install. */
  portal?: Record<string, string>;
  occupy?: boolean;
  kill?: boolean;
  steps: [string, string | null][];
}

const key = (name: string) => "sk-" + name + "-invented-000";

const project = (deps = "{}"): Record<string, string> => ({
  "Game/ProjectSettings/ProjectVersion.txt": "m_EditorVersion: 6000.0.1f1\n",
  "Game/Packages/manifest.json": `{"dependencies":${deps}}\n`,
  "Game/Assets/.keep": "",
});

const METHOD = "  Choose [1/2] (default: 1): ";
const UNITY = "? Unity project path: ";
const INSTALL = "Install Strada.MCP now? [Y/n]: ";
const PROVIDERS = "[default: claude]: ";
const MORE = "multi-agent orchestration? [y/N]: ";
const ADD = "? Additional response provider (";
const CLAUDE_MODE = "(api-key/claude-subscription) [default: api-key]: ";
const OPENAI_MODE = "(api-key/chatgpt-subscription) [default: api-key]: ";
const EMBEDDING = "? Embedding provider (";
const CHANNEL = "? Default channel (";
const LANGUAGE = "? Language (";
const UPDATE = "Update it? Keys you added by hand are kept. [y/N]: ";
const DONE = "   3) Then use either";

/** Unity project and no MCP install, then one Claude key and nothing added. */
const claude = (): [string, string][] => [
  [UNITY, "<DIR>/Game"],
  [INSTALL, "n"],
  [PROVIDERS, ""],
  [MORE, ""],
  [CLAUDE_MODE, ""],
  ["? Claude API key: ", key("ant")],
  [EMBEDDING, ""],
  [CHANNEL, ""],
  [LANGUAGE, ""],
];
const kimi = (answer = key("kimi")): [string, string][] => [
  [UNITY, "<DIR>/Game"],
  [INSTALL, "n"],
  [PROVIDERS, "kimi"],
  [MORE, "n"],
  ["? Kimi API key: ", answer],
  [EMBEDDING, ""],
  [CHANNEL, ""],
  [LANGUAGE, ""],
];

export const cases: Case[] = [
  { name: "input ends at the method", steps: [[METHOD, null]] },
  { name: "terminal from the method menu", files: project(), steps: [[METHOD, " 2 "], ...claude()] },
  { name: "terminal mode, claude key, new file", mode: "terminal", files: project(), steps: claude() },
  {
    name: "web by default, npm install fails, no terminal",
    env: { SB_NPM_INSTALL: "1" },
    steps: [[METHOD, ""], ["Continue with terminal setup instead? [Y/n]: ", " N "]],
  },
  {
    name: "web mode, build leaves no assets, terminal instead",
    mode: "web",
    files: project(),
    steps: [["Continue with terminal setup instead? [Y/n]: ", "yes please"], ...claude()],
  },
  {
    name: "web with dependencies present, build fails",
    mode: "web",
    env: { SB_NPM_BUILD: "1", SB_NPM_BUILDS: "1" },
    steps: [["Continue with terminal setup instead? [Y/n]: ", "n"]],
  },
  {
    name: "web built opens the browser",
    mode: "web",
    built: true,
    kill: true,
    steps: [["didn't open automatically)", "ignored"], ["<commands>", "xdg-open"]],
  },
  {
    name: "web built by npm, port taken",
    env: { SB_NPM_BUILDS: "1" },
    occupy: true,
    kill: true,
    steps: [[METHOD, "1"], ["didn't open automatically)", "ignored"], ["<commands>", "xdg-open"]],
  },
  { name: "web port that is no number", mode: "web", built: true, env: { SETUP_WIZARD_PORT: "abc" }, steps: [] },
  { name: "web port out of range", mode: "web", built: true, env: { SETUP_WIZARD_PORT: "70000px" }, steps: [] },
  {
    name: "every question refuses once",
    mode: "terminal",
    files: { ...project(), "file.txt": "x" },
    steps: [
      [UNITY, ""],
      [UNITY, "relative/path"],
      [UNITY, "  <DIR>/Game/  "],
      [INSTALL, "n"],
      [PROVIDERS, "claude, nope"],
      [PROVIDERS, "kimi,KIMI"],
      [PROVIDERS, " , Claude ,"],
      [MORE, "YES"],
      [ADD, ""],
      [ADD, "claude"],
      [ADD, " OpenAI "],
      [MORE, ""],
      [CLAUDE_MODE, "oauth"],
      [CLAUDE_MODE, "Claude-Subscription"],
      ["? Claude auth token: ", "short"],
      ["? Claude auth token: ", "  tok-invented-0123456789  "],
      [OPENAI_MODE, "key"],
      [OPENAI_MODE, ""],
      ["? OpenAI API key: ", "1234567"],
      ["? OpenAI API key: ", key("oa") + "'quote"],
      [EMBEDDING, "claude"],
      [EMBEDDING, "Gemini"],
      ["? Gemini embedding API key: ", ""],
      ["? Gemini embedding API key: ", "gem#invented\\key"],
      [CHANNEL, "irc"],
      [CHANNEL, "TELEGRAM"],
      ["Telegram bot token (from @BotFather, e.g. 123456:ABC-DEF...): ", "  "],
      ["Telegram bot token (from @BotFather, e.g. 123456:ABC-DEF...): ", "1:Ab#c"],
      ["everyone): ", "4,2"],
      [LANGUAGE, "xx"],
      [LANGUAGE, " TR "],
    ],
  },
  { name: "three bad paths", mode: "terminal", steps: [[UNITY, "a"], [UNITY, "/no/such/place"], [UNITY, "<DIR>/file.txt"]], files: { "file.txt": "x" } },
  {
    name: "three bad additions",
    mode: "terminal",
    files: project(),
    steps: [[UNITY, "<DIR>/Game"], [INSTALL, "n"], [PROVIDERS, ""], [MORE, "y"], [ADD, ""], [ADD, "Foo"], [ADD, "claude"]],
  },
  { name: "three bad languages", mode: "terminal", files: project(), steps: [...kimi().slice(0, 7), [LANGUAGE, "a"], [LANGUAGE, "b"], [LANGUAGE, "c"]] },
  {
    name: "existing file updated, hand keys kept",
    mode: "terminal",
    files: {
      ...project(),
      "home/.strada/.env":
        "# mine\nSTRADA_BUDGET_DAILY_USD=0\nDEEPSEEK_API_KEY=drop\nEMBEDDING_PROVIDER=ollama\nEMBEDDING_MODEL=bge-m3\nWEB_CHANNEL_PORT=4000\nMINE=1\n",
    },
    steps: [...kimi(), [UPDATE, " Y "]],
  },
  {
    name: "existing file kept",
    mode: "terminal",
    files: { ...project(), "home/.strada/.env": "MINE=1\n" },
    steps: [...kimi(), [UPDATE, "yes"]],
  },
  {
    name: "openai subscription with openai embeddings, others pass",
    mode: "terminal",
    files: project(),
    steps: [
      [UNITY, "<DIR>/Game"],
      [INSTALL, "n"],
      [PROVIDERS, "openai,gemini,ollama"],
      [OPENAI_MODE, "chatgpt-subscription"],
      ["? Gemini API key: ", key("gem")],
      [EMBEDDING, "openai"],
      ["? OpenAI embedding API key: ", key("embed")],
      [CHANNEL, "cli"],
      [LANGUAGE, "ja"],
    ],
  },
  {
    name: "slack, opencode, a chain with a refused key",
    mode: "terminal",
    files: project(),
    steps: [
      [UNITY, "<DIR>/Game"],
      [INSTALL, "n"],
      [PROVIDERS, "opencode,deepseek"],
      ["? OpenCode API key: ", key("oc")],
      ["? DeepSeek API key: ", key("refused")],
      [EMBEDDING, "auto"],
      [CHANNEL, "slack"],
      ["Slack bot token (xoxb-...): ", "xoxb-invented"],
      ["Slack app token (xapp-... (socket mode)): ", "xapp-invented"],
      [LANGUAGE, "de"],
    ],
  },
  {
    name: "discord, ollama alone",
    mode: "terminal",
    files: project(),
    steps: [
      [UNITY, "<DIR>/Game"],
      [INSTALL, "n"],
      [PROVIDERS, "ollama"],
      [MORE, "no"],
      [EMBEDDING, ""],
      [CHANNEL, "discord"],
      ["Reset Token): ", "disc-invented"],
      [LANGUAGE, ""],
    ],
  },
  { name: "no provider answers", mode: "terminal", files: project(), steps: kimi(key("refused")) },
  {
    name: "input ends during the probe",
    mode: "terminal",
    files: project(),
    steps: [...kimi(key("hang")), ["<requests>", "hanging"], ["Probing the provider chain", null]],
  },
  {
    name: "a second line of one write is lost",
    mode: "terminal",
    files: project(),
    steps: [[UNITY, "<DIR>/Game\nn"], [INSTALL, "n"], [PROVIDERS, "kimi\ny"], [MORE, null]],
  },
  {
    name: "strada mcp installed into packages",
    mode: "terminal",
    files: { ...project(), "Game/.git/HEAD": "ref: refs/heads/main\n" },
    steps: [[UNITY, "<DIR>/Game"], [INSTALL, ""], ["(default: packages): ", "here"], ["(default: packages): ", ""], ["load its Unity tools? [Y/n]: ", "n"], [PROVIDERS, null]],
  },
  {
    name: "strada mcp refused without a repository",
    env: { SB_GIT: "1" },
    mode: "terminal",
    files: project(),
    steps: [[UNITY, "<DIR>/Game"], [INSTALL, "y"], ["(default: packages): ", "assets"], [PROVIDERS, null]],
  },
  {
    name: "a project-local mcp copy is trusted",
    mode: "terminal",
    env: { STRADA_MCP_PATH: "<DIR>/Game/Packages/Submodules/Strada.MCP" },
    files: {
      ...project('{"com.strada.core":"file:Submodules/Strada.Core"}'),
      "Game/Packages/Submodules/Strada.Core/package.json": '{"name":"com.strada.core","version":"1.2.3"}',
      "Game/Packages/Submodules/Strada.MCP/package.json": '{"name":"strada-mcp","version":"0.4.0"}',
    },
    steps: [[UNITY, "<DIR>/Game"], ["load its Unity tools? [Y/n]: ", ""], [PROVIDERS, "kimi"], [MORE, "n"], ["? Kimi API key: ", key("kimi")], [EMBEDDING, "qwen"], ["? Qwen embedding API key: ", key("qwen")], [CHANNEL, ""], [LANGUAGE, ""]],
  },
  {
    name: "a configured mcp path that is none",
    mode: "terminal",
    env: { STRADA_MCP_PATH: "<DIR>/nowhere" },
    files: project(),
    steps: [[UNITY, "<DIR>/Game"], [INSTALL, "N"], [PROVIDERS, null]],
  },
  {
    name: "the env file cannot be written",
    mode: "terminal",
    files: { ...project(), "home/.strada/.env/inside": "x" },
    steps: [...kimi(), [UPDATE, "y"]],
  },
  {
    name: "a value with all three quotes",
    mode: "terminal",
    files: project(),
    steps: kimi("abc'def\"ghi`jkl"),
  },
];
