import type { Scenario, Step } from "./world.js";

const route = (chat: string, text: string, more: Record<string, unknown> = {}): Step => ({ route: { chat, text, ...more } });
const held = (chat: string, text: string, more: Record<string, unknown> = {}): Step => ({ route: { chat, text, ...more }, nowait: true });
const wait = (ms: number): Step => ({ advance: ms });
const agents: Step = { agents: true };
const usd = (orch: number, input: number, output: number): Step => ({ usage: { orch, provider: "claude", model: "invented-1", input, output } });

const ticks = (step: Step): Step => ({ ...step, ticks: true });

const refused: Step[] = [{ ledgerRefuses: true }, { reports: { provider: "claude", model: "invented-1", input: 100000, output: 1000 } }];

export const scenarios: Scenario[] = [
  {
    name: "chats, conversations and channels: who is created and who is reused",
    steps: [
      route("c1", "hello"), route("c1", "again"), route("c2", "other"), wait(5),
      route("s-9", "with a conversation", { conv: "  conv-A  " }), route("s-10", "same conversation", { conv: "conv-A" }),
      route("c1", "other channel", { channel: "web" }), route("c3", "blank conversation", { conv: "   " }),
      agents,
    ],
  },
  {
    name: "two first messages at once make one agent",
    config: { submitter: "yes" },
    steps: [held("c1", "one"), held("c1", "two"), held("c2", "three"), wait(1), route("c1", "after"), agents],
  },
  {
    name: "two first messages at once through the orchestrator",
    steps: [{ hold: "handle" }, held("c1", "one"), held("c1", "two"), wait(1), { release: "handle" }, agents],
  },
  {
    name: "a persisted agent after a restart, two messages at once",
    steps: [route("c1", "one"), route("c2", "two"), { restart: true }, held("c1", "a"), held("c1", "b"), wait(1), route("c2", "c", { channel: "cli" }), route("c2", "moved", { conv: "c2" }), agents],
  },
  {
    name: "budget exceeded, stopped, restarted and capped",
    config: { defaultBudgetUsd: 0.01, submitter: "yes" },
    steps: [
      route("c1", "one"), route("c2", "two"), usd(1, 100000, 20000), route("c1", "over"), route("c1", "still over"), route("c2", "fine"),
      { budgetCap: [1, 50] }, route("c1", "raised"), agents,
      { stop: 1 }, route("c1", "stopped"), { start: 1 }, route("c1", "back"), { stop: 1, force: true }, agents, { start: 1 }, route("c1", "reloaded"),
      { stop: 7 }, { start: 7 }, { budgetCap: [7, 1] }, { budgetCap: [2, 0.0000001] }, usd(2, 10, 10), route("c2", "over now"), { spend: true },
    ],
  },
  {
    name: "idle eviction by the interval, and reload",
    config: { idleTimeoutMs: 10_000, submitter: "yes" },
    steps: [
      route("c1", "one"), wait(4000), route("c2", "two"), wait(5000), agents, wait(2000), agents, wait(10_000), agents,
      route("c1", "back"), agents,
    ],
  },
  {
    name: "a budget exceeded agent is evicted and comes back",
    config: { idleTimeoutMs: 1000, defaultBudgetUsd: 0.000001 },
    steps: [route("c1", "one"), usd(1, 1000, 1000), route("c1", "over"), wait(3000), agents, route("c1", "again"), agents],
  },
  {
    name: "busy agents are not evicted",
    config: { idleTimeoutMs: 1000 },
    steps: [{ hold: "handle" }, held("c1", "long"), wait(10), route("c2", "short"), wait(5000), agents, { release: "handle" }, wait(5000), agents],
  },
  {
    name: "active tasks keep agents, by agent id and by conversation",
    config: { idleTimeoutMs: 1000, submitter: "yes" },
    steps: [
      { taskManager: { listAll: true } }, route("c1", "one"), route("c2", "two"), route("c3", "three", { conv: "k3" }),
      { tasks: [{ chatId: "elsewhere", channelType: "cli", agent: 1 }, { chatId: "x", channelType: "cli", conversationId: " k3 " }] },
      wait(3000), agents, { stop: 1, force: true }, { stop: 3, force: true }, { stop: 2, force: true }, agents,
      { tasks: [] }, wait(2000), agents,
    ],
  },
  {
    name: "a task view without the list of all tasks, and one that throws",
    config: { idleTimeoutMs: 1000, submitter: "yes" },
    steps: [
      { taskManager: { listAll: false } }, route("c1", "one"), route("c2", "two"),
      { tasks: [{ chatId: "c2", channelType: "cli" }] }, wait(1500), agents,
      { tasks: [] }, { listThrows: true }, route("c9", "new"), wait(2000), agents, { stop: 3, force: true }, { listThrows: false }, wait(2000), agents,
    ],
  },
  {
    name: "maxConcurrent evicts the oldest idle, ties by insertion",
    config: { maxConcurrent: 3, idleTimeoutMs: 100_000 },
    steps: [
      route("c1", "one"), route("c2", "two"), route("c3", "three"), route("c4", "nobody is idle"), agents,
      wait(100_100), agents,
    ],
  },
  {
    name: "maxConcurrent with equal activity and with none past the timeout",
    config: { maxConcurrent: 2, idleTimeoutMs: 40 },
    steps: [
      { hold: "handle" }, held("a", "1"), held("b", "2"), wait(30), { release: "handle" }, wait(1),
      held("c", "3"), agents, route("b", "touch"), wait(100), route("d", "4"), agents,
    ],
  },
  {
    name: "a message for a key whose eviction still closes",
    config: { idleTimeoutMs: 1000 },
    steps: [route("c1", "one"), { hold: "dispose" }, wait(2500), agents, route("c1", "during"), agents, { release: "dispose" }, wait(10), agents],
  },
  {
    name: "bursts: window, reset, maximum, and attachments",
    config: { submitter: "yes", burstWindowMs: 500, maxBurst: 3 },
    steps: [
      route("c1", "first", { attachments: 1 }), wait(400), route("c1", "  second  ", { attachments: 2 }), wait(400), agents, wait(100),
      route("c1", "a"), route("c1", "b"), route("c1", "c"), wait(1), route("c1", "d"), wait(499), wait(1),
      route("c2", "lone"), wait(600),
    ],
  },
  {
    name: "queue notices and their cooldown",
    config: { submitter: "yes" },
    steps: [
      { taskManager: { listAll: true } }, route("c1", "first"), { tasks: [{ chatId: "c1", channelType: "cli" }] },
      route("c1", "queued"), wait(14_997), route("c1", "inside the cooldown"), route("c1", "at the end"), route("c1", "after"),
      { tasks: [{ chatId: "c1", channelType: "cli", conversationId: "other" }] }, route("c1", "another conversation"),
      { tasks: [{ chatId: "c2", channelType: "cli" }] }, route("c2", "bunu düzelt"), wait(15_000), { sendFails: true }, route("c2", "and the send fails"),
    ],
  },
  {
    name: "burst notices, queued and not",
    config: { submitter: "yes", burstWindowMs: 100, maxBurst: 5 },
    steps: [
      { taskManager: { listAll: true } }, route("c1", "one"), route("c1", "two"), wait(200),
      { tasks: [{ chatId: "c1", channelType: "cli" }] }, route("c1", "three"), route("c1", "four"), wait(200),
      route("c2", "şu dosya"), route("c2", "ekle mesaj"), wait(200),
      route("c3", "a"), wait(200), { tasks: [{ chatId: "c3", channelType: "cli" }] }, route("c3", "b"), wait(200),
    ],
  },
  {
    name: "a submitter that is still running",
    config: { submitter: "yes", burstWindowMs: 100, maxBurst: 5, idleTimeoutMs: 1000 },
    steps: [{ hold: "submit" }, route("c1", "one"), wait(200), route("c1", "two"), wait(200), agents, wait(2000), agents, { release: "submit" }],
  },
  {
    name: "stop with buffered messages",
    config: { submitter: "yes", burstWindowMs: 10_000, maxBurst: 9 },
    steps: [
      route("c1", "one\n\ttwo   three"), route("c1", "x".repeat(119) + "😀 tail"), route("c2", "lonely"),
      { stop: 1 }, wait(20_000), { stop: 2, force: true }, agents,
    ],
  },
  {
    name: "stop notice that cannot be sent",
    config: { submitter: "yes", burstWindowMs: 10_000, maxBurst: 9 },
    steps: [route("c1", "only one"), { sendFails: true }, { stop: 1, force: true }, agents],
  },
  {
    name: "shutdown with buffered messages and three agents",
    config: { submitter: "yes", burstWindowMs: 10_000, maxBurst: 9 },
    steps: [
      route("c1", "one"), route("c2", "two"), route("c1", "three"), route("c3", "four"), route("c2", "five"), route("c2", "six"),
      { hold: "dispose" }, { shutdown: true }, wait(50_000), { release: "dispose" }, agents,
    ],
  },
  {
    name: "setters before and after agents live",
    steps: [
      route("c1", "one"), { workspace: true }, { unified: { agentDefaultUsd: 2.5 } }, { commands: true }, route("c2", "two"), agents,
      route("c3", "/status"), route("c3", "/constructor a b"), route("c3", "   "), route("c3", "please help"), agents,
    ],
  },
  {
    name: "delegation tools and the unified ledger",
    steps: [
      { delegation: ["delegate_review", "delegate_test"] }, { unified: {} }, route("c1", "one"),
      usd(1, 100000, 1000), { usage: { orch: 1, provider: "ollama", input: 100, output: 100 } },
      { usage: { orch: 1, provider: "openai", input: 5000, output: 100 } }, route("c2", "two"), agents, { spend: true },
    ],
  },
  {
    name: "per-agent ledger rows",
    steps: [route("c1", "one"), usd(1, 100000, 1000), { usage: { orch: 1, provider: "openai", input: 5000, output: 100 } }, { spend: true }],
  },
  {
    name: "a listener of the budget event raises the cap: the answer names the new one",
    config: { defaultBudgetUsd: 0.02 },
    steps: [route("c1", "one"), usd(1, 60000, 9000), { raiseCapWhenExceeded: 12.5 }, route("c1", "two"), agents, route("c1", "three")],
  },
  {
    name: "how many ticks a call over live agents takes",
    config: { defaultBudgetUsd: 0.02 },
    steps: [
      route("c1", "one"), route("c2", "two"), ticks(route("c1", "three")), ticks(route("c7", "moved", { conv: "c1" })),
      { commands: true }, ticks(route("c2", "/tasks")), usd(1, 60000, 9000), ticks(route("c1", "over")),
      ticks({ stop: 2 }), ticks(route("c2", "stopped")), ticks({ start: 2 }), ticks({ stop: 5 }), ticks({ start: 5 }),
    ],
  },
  {
    name: "how many ticks a submitted message takes, with a notice and without",
    config: { submitter: "yes" },
    steps: [
      ticks({ shutdown: true }), { taskManager: { listAll: false } }, route("c1", "one"), ticks(route("c1", "two")),
      { tasks: [{ chatId: "c1", channelType: "cli" }] }, ticks(route("c1", "queued")), ticks(route("c1", "cooling down")),
      { hold: "submit" }, held("c1", "slow"), held("c1", "slower"), { release: "submit" }, { listThrows: true }, ticks(route("c1", "refused")),
    ],
  },
  {
    name: "how many ticks a buffered message takes, and a stop that drops it",
    config: { submitter: "yes", burstWindowMs: 200, maxBurst: 2 },
    steps: [
      route("c1", "one"), wait(300), ticks(route("c1", "two")), ticks({ stop: 1 }), ticks({ start: 1 }),
      ticks(route("c1", "three")), ticks(route("c1", "four")), route("c1", "five"), { sendFails: true }, ticks({ stop: 1 }),
    ],
  },
  {
    name: "memory counts and the configured cap",
    config: { maxMemoryEntries: 2 },
    steps: [route("c1", "one"), { notes: { orch: 1, count: 2 } }, route("c1", "two"), agents, { notes: { orch: 1, count: 2 } }, route("c1", "three"), route("c1", "four"), agents],
  },
  {
    name: "re-embed of rows written without the embedder",
    steps: [
      route("c1", "seed"), { notes: { orch: 1, count: 20 } }, route("c2", "seed"), { notes: { orch: 2, count: 2 } }, agents,
      { restart: { embedding: true } }, route("c1", "start"), route("c2", "start"), agents, wait(50), { reEmbedIdle: true }, agents,
      { restart: { embedding: true } }, route("c1", "nothing left"), { reEmbedIdle: true },
      { restart: true }, route("c1", "no embedder"),
    ],
  },
  {
    name: "a cost the unified ledger refuses reaches the request",
    steps: [{ unified: {} }, route("c1", "one"), ...refused, route("c1", "two"), agents],
  },
  {
    name: "a cost the per-agent ledger refuses reaches the request",
    steps: [route("c1", "one"), ...refused, route("c1", "two"), agents],
  },
];
