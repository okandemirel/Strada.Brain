// One case of the self-report and personality tools: mocked collaborators, a pinned clock, a
// run of calls, and what was answered, asked of the collaborators and logged, in order.
import { AgentStatusTool } from "../../../../../src/agents/tools/agent-status.js";
import { LearningStatsTool } from "../../../../../src/agents/tools/learning-stats.js";
import { buildSection, unavailableSection, checkToolRateLimit, resetToolRateLimit } from "../../../../../src/agents/tools/introspection-helpers.js";
import { SwitchPersonalityTool } from "../../../../../src/agents/tools/switch-personality.js";
import { CreatePersonalityTool } from "../../../../../src/agents/tools/create-personality.js";
import { getLogger } from "../../../../../src/utils/logger.js";

/** A collaborator that answers `value`, or throws `throws`. */
export interface Answer<T> { value?: T; throws?: string }

export interface ReportScenario {
  /** `Date.now()` at each call; the last one stays. */
  now?: number[];
  calls: Record<string, unknown>[];
  status?: {
    snapshot: Record<string, unknown>;
    count?: number;
    names?: string[];
    memory?: Answer<Record<string, unknown> | null>;
    identity?: Answer<Record<string, unknown> | null>;
    daemon?: Answer<Record<string, unknown> | null>;
  };
  learning?: { stats?: Answer<Record<string, number>>; aggregation?: Answer<Record<string, number>> };
  personality?: {
    tool: "switch_personality" | "create_personality";
    userId?: string;
    chatId?: string;
    loader?: { full: boolean; profiles?: Answer<string[]>; save?: Answer<boolean>; content?: Answer<string | null> };
    store?: { throws?: string };
  };
}

export const describe = (name: string) => {
  const tool: any =
    name === "agent_status" ? new AgentStatusTool({} as any, () => 0, () => [])
    : name === "learning_stats" ? new LearningStatsTool()
    : name === "switch_personality" ? new SwitchPersonalityTool()
    : new CreatePersonalityTool();
  return { name: tool.name, description: tool.description, inputSchema: tool.inputSchema };
};

const settle = <T>(answer: Answer<T> | undefined): T => {
  if (answer?.throws !== undefined) throw new Error(answer.throws);
  return answer?.value as T;
};

const thrown = (error: unknown) => ({ threw: { name: (error as Error).name, message: (error as Error).message } });

const toolFor = (scenario: ReportScenario, log: unknown[]): { tool: any; context: any } => {
  const context: any = { projectPath: "/w6/project", workingDirectory: "/w6/project", readOnly: false };
  const note = <T>(call: unknown[], value: () => T): T => {
    log.push(call);
    return value();
  };
  const status = scenario.status;
  if (status) {
    const metrics = {
      getSnapshot: (memory: unknown) => note(["getSnapshot", memory ?? null], () => status.snapshot),
    };
    const identity = status.identity && (() => note(["identity"], () => settle(status.identity) ?? undefined));
    const daemon = status.daemon && (() => note(["daemon"], () => {
      const value = settle(status.daemon) as any;
      return value ? { ...value, lastTick: value.lastTick === null ? null : new Date(value.lastTick) } : undefined;
    }));
    const memory = status.memory && (() => note(["memory"], () => settle(status.memory) ?? undefined));
    const tool = new AgentStatusTool(
      metrics as any,
      () => note(["count"], () => status.count ?? 0),
      () => note(["names"], () => status.names ?? []),
      memory as any, identity as any, daemon as any,
    );
    return { tool, context };
  }
  const learning = scenario.learning;
  if (learning) {
    const storage = learning.stats && { getStats: () => note(["getStats"], () => settle(learning.stats)) };
    const metrics = learning.aggregation && { getAggregation: (filter: unknown) => note(["getAggregation", filter], () => settle(learning.aggregation)) };
    return { tool: new LearningStatsTool(storage as any, metrics as any), context };
  }
  const p = scenario.personality!;
  if (p.userId !== undefined) context.userId = p.userId;
  if (p.chatId !== undefined) context.chatId = p.chatId;
  if (p.loader) {
    const loader = p.loader;
    context.soulLoader = {
      getProfiles: () => note(["getProfiles"], () => settle(loader.profiles) ?? []),
      ...(loader.full
        ? {
            saveProfile: async (name: string, content: string) => note(["saveProfile", name, content], () => settle(loader.save) ?? false),
            getProfileContent: async (name: string) => note(["getProfileContent", name], () => settle(loader.content) ?? null),
          }
        : {}),
    };
  }
  if (p.store) {
    const store = p.store;
    context.userProfileStore = {
      setActivePersona: (key: string, persona: string) => note(["setActivePersona", key, persona], () => void settle(store)),
    };
  }
  return { tool: p.tool === "switch_personality" ? new SwitchPersonalityTool() : new CreatePersonalityTool(), context };
};

/** Every line the tools logged, with an `Error` as its name and message and no absent member. */
const plain = (meta: Record<string, unknown>) =>
  Object.fromEntries(Object.entries(meta).filter(([, v]) => v !== undefined).map(([k, v]) =>
    [k, v instanceof Error ? { name: v.name, message: v.message } : v]));

export async function runReportScenario(scenario: ReportScenario): Promise<unknown> {
  const log: unknown[] = [];
  const logged: unknown[] = [];
  const logger = getLogger() as any;
  const { info, warn } = logger;
  logger.info = (message: string, meta: Record<string, unknown>) => logged.push({ level: "info", message, meta: plain(meta) });
  logger.warn = (message: string, meta: Record<string, unknown>) => logged.push({ level: "warn", message, meta: plain(meta) });
  const now = Date.now;
  for (const name of ["agent_status", "learning_stats"]) resetToolRateLimit(name);
  try {
    const { tool, context } = toolFor(scenario, log);
    const results: unknown[] = [];
    let clock = 1_700_000_000_000;
    for (const [at, input] of scenario.calls.entries()) {
      clock = scenario.now?.[at] ?? clock;
      Date.now = () => clock;
      try {
        results.push(await tool.execute(input, context));
      } catch (error) {
        results.push(thrown(error));
      }
    }
    return { results, calls: log, logged };
  } finally {
    Date.now = now;
    logger.info = info;
    logger.warn = warn;
  }
}

/** A run of calls of the limiter itself. */
export function runLimiter(steps: { now: number; name: string }[]): unknown {
  const now = Date.now;
  for (const name of new Set(steps.map((s) => s.name))) resetToolRateLimit(name);
  try {
    return steps.map((step) => {
      Date.now = () => step.now;
      return checkToolRateLimit(step.name) ?? null;
    });
  } finally {
    Date.now = now;
  }
}

export const runSection = (input: { heading: string; items?: string[]; reason?: string }) =>
  input.items ? buildSection(input.heading, input.items) : unavailableSection(input.heading, input.reason!);
