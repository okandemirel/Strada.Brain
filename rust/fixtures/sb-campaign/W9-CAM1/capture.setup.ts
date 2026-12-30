// Records what the original's own tests ask of the campaign modules, and what it answers, one
// fixture per test file, each case under the test's name. Run through capture.config.ts.
import { createHash } from "node:crypto";
import { basename, join } from "node:path";
import { afterAll, expect, vi } from "vitest";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const held = vi.hoisted(() => ({ cases: [] as { name: string; op: string; input: unknown; out: unknown }[], counts: new Map<string, number>(), depth: 0 }));

const keep = (op: string, input: unknown, out: unknown) => {
  const test = expect.getState().currentTestName ?? "(load)";
  const n = held.counts.get(test) ?? 0;
  held.counts.set(test, n + 1);
  held.cases.push({ name: `${test} #${n}`, op, input, out });
};
const long = (s: string) => (s.length > 6000 ? { sha256: createHash("sha256").update(s, "utf8").digest("hex"), length: s.length } : s);
const message = (msg: any) => ({
  text: msg.text,
  ...(msg.attachments ? { attachments: msg.attachments.map((a: any) => ({ type: a.type, name: a.name, ...(a.data ? { b64: a.data.toString("base64") } : {}) })) } : {}),
});
const scope = (s: any) => JSON.parse(JSON.stringify(s));

vi.mock("../../../../src/campaign/campaign-intake.js", async (original) => {
  const real: any = await original();
  return {
    ...real,
    detectCampaignIntent: (msg: any) => {
      const out = real.detectCampaignIntent(msg);
      keep("intent", message(msg), out);
      return out;
    },
  };
});

vi.mock("../../../../src/campaign/campaign-planner.js", async (original) => {
  const real: any = await original();
  const sync = (name: string, op: string, input: (...args: any[]) => unknown, output: (out: any) => unknown = (o) => o) =>
    (...args: any[]) => {
      const out = real[name](...args);
      keep(op, input(...args), output(out));
      return out;
    };

  /** The provider as the planner sees it, keeping what was sent and what came back. */
  const watched = (provider: any, calls: unknown[], replies: unknown[]) => {
    if (!provider) return provider;
    const through = async (system: string, messages: any[], options: any, run: () => Promise<any>, streamed: () => string) => {
      calls.push({ system: long(system), user: long(messages[0].content), maxTokens: options?.maxTokens ?? null });
      try {
        const response = await run();
        replies.push({ text: response.text && response.text.length > 0 ? response.text : streamed() });
        return response;
      } catch (err) {
        replies.push({ error: (err as Error).message });
        throw err;
      }
    };
    return new Proxy(provider, {
      get(target, key) {
        const value = target[key];
        if (key === "chat") return (s: string, m: any[], t: unknown, o: any) => through(s, m, o, () => value.call(target, s, m, t, o), () => "");
        if (key === "chatStream" && typeof value === "function") {
          return (s: string, m: any[], t: unknown, chunk: (c: string) => void, o: any) => {
            let seen = "";
            return through(s, m, o, () => value.call(target, s, m, t, (c: string) => { if (c) seen += c; chunk(c); }, o), () => seen);
          };
        }
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  };

  class Watched extends real.CampaignPlanner {
    async observed(op: string, input: Record<string, unknown>, run: () => Promise<unknown>, output: (out: any) => unknown = (o) => o) {
      // A method the planner calls on itself is not a case of its own.
      if (held.depth > 0) return run();
      const self = this as any;
      const provider = self.provider;
      const calls: unknown[] = [];
      const replies: unknown[] = [];
      self.provider = watched(provider, calls, replies);
      held.depth++;
      const given = { ...input, replies, none: !provider };
      try {
        const out = await run();
        keep(op, given, { ok: output(out), calls });
        return out;
      } catch (err) {
        keep(op, given, { error: (err as Error).message, calls });
        throw err;
      } finally {
        held.depth--;
        self.provider = provider;
      }
    }
    planMilestones(gdd: string, gddPath?: string, styleNote?: string, options: any = {}) {
      return this.observed("plan", { gdd, gddPath, styleNote, scopeGate: options.scopeGate }, () => super.planMilestones(gdd, gddPath, styleNote, options));
    }
    gddForPlanning(gdd: string) {
      return this.observed("brief", { gdd }, () => (real.CampaignPlanner.prototype as any).gddForPlanning.call(this, gdd), (o) => ({ ...o, text: long(o.text) }));
    }
    auditCoverage(gdd: string, milestones: any, options: any = {}) {
      return this.observed("audit", { gdd, milestones, options }, () => super.auditCoverage(gdd, milestones, options));
    }
    resolveCoverageGaps(gdd: string, requirements: string[], milestones: any, options?: any) {
      return this.observed("resolve", { gdd, requirements, milestones, options }, () => super.resolveCoverageGaps(gdd, requirements, milestones, options));
    }
    complete(system: string, user: string) {
      return this.observed("complete", { system, user }, () => super.complete(system, user));
    }
  }

  return {
    ...real,
    CampaignPlanner: Watched,
    plannerSystem: sync("plannerSystem", "system", (s, saved = true, gate = "off") => ({ scope: scope(s), saved, gate }), long),
    groupHeadingsIntoMilestones: sync("groupHeadingsIntoMilestones", "group", (s) => ({ scope: scope(s) })),
    looksLikeJsonEcho: sync("looksLikeJsonEcho", "echo", (t) => ({ texts: [t] }), (o) => [o]),
    quoteIsAbout: sync("quoteIsAbout", "about", (requirement, f) => ({ requirement, facts: [f] }), (o) => [o]),
    quotableFactsOf: sync("quotableFactsOf", "quotable", (milestones) => ({ milestones: [...milestones] })),
    closingFact: sync("closingFact", "closing", (requirement, facts) => ({ requirement, facts }), (o) => o ?? null),
    namesContent: sync("namesContent", "names", (line) => ({ line })),
    requirementTokens: sync("requirementTokens", "tokens", (text) => ({ text })),
    windowGdd: sync("windowGdd", "window", (gdd, cap) => ({ gdd, cap }), long),
    splitGddSections: sync("splitGddSections", "split", (gdd, size, max) => ({ gdd, size, max }), (o) => o.map((c: any) => ({ heading: c.heading, text: long(c.text) }))),
    balancedJsonObjects: sync("balancedJsonObjects", "balanced", (text) => ({ text })),
  };
});

afterAll(() => {
  if (held.cases.length === 0) return;
  const file = basename(expect.getState().testPath!, ".test.ts");
  const record = recorder(`sb-campaign/W9-CAM1 (${file}.test.ts)`);
  for (const c of held.cases) record.case(c.name, c.op, c.input, () => c.out);
  record.write(join(import.meta.dirname, `tests-${file.replace(/^campaign-/, "")}.json`));
});
