// What zod says about values held to the app's schemas and to schemas drawn from the methods the
// app uses. A schema goes into the fixture as data; functions given to `refine`, `superRefine`,
// `transform` and `preprocess` are replaced by the named stand-ins below, on both sides.
import { z } from "zod";
import { recorder, random } from "../../crates/sb-replay/node/recorder.mjs";
import { configSchema, mcpServerEntrySchema } from "../../../src/config/config-schema.js";
import { campaignSchemaFields } from "../../../src/config/campaign-settings.js";
import { bindHostSchema } from "../../../src/config/bind-host.js";
import { llmDecompositionSchema, goalBlockSchema } from "../../../src/goals/types.js";
import * as chains from "../../../src/learning/chains/chain-types.js";
import { styleProfileSchema } from "../../../src/agents/style/style-profile.js";
import { milestonePlanSchema, milestoneLadderSchema } from "../../../src/campaign/types.js";

const record = recorder("sb-js zod");
const next = random(Number(process.env.SB_SEED ?? 41));
const pick = <T>(list: readonly T[]): T => list[Math.floor(next() * list.length)]!;
const chance = (p: number): boolean => next() < p;
const times = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

type Check = [string, ...unknown[]];
interface Desc {
  t: string;
  c?: Check[];
  [key: string]: any;
}

// ---- stand-ins ---------------------------------------------------------------------------

const list = (s: unknown): string[] => String(s).split(",").map((x) => x.trim()).filter(Boolean);
const bool = (byDefault: boolean) => (s: any, ctx: any) => {
  const n = String(s).trim().toLowerCase();
  if (n === "") return byDefault;
  if (["true", "1", "yes", "on"].includes(n)) return true;
  if (["false", "0", "no", "off"].includes(n)) return false;
  ctx.addIssue({ code: z.ZodIssueCode.custom, message: `bad boolean ${n}` });
  return z.NEVER;
};
const transforms: Record<string, (v: any, ctx: any) => any> = {
  id: (v) => v,
  float: (s) => parseFloat(s),
  int: (s) => parseInt(s, 10),
  number: (s) => (s === undefined || String(s).trim() === "" ? undefined : Number(s)),
  trimmed: (s) => (s === undefined ? undefined : String(s).trim() || undefined),
  "bool:true": bool(true),
  "bool:false": bool(false),
  list: (s) => list(s),
  numlist: (s) => list(s).map(Number),
  json: (s) => {
    try {
      return JSON.parse(s);
    } catch {
      return [0.15, 0.25, 0.15, 0.3, 0.15];
    }
  },
  unbool: (v) => (typeof v === "boolean" ? String(v) : v),
};
const refines: Record<string, (v: any) => boolean> = {
  truthy: (v) => !!v,
  never: () => false,
  short: (v) => String(v).length < 5,
  nodots: (v) => String(v) !== "." && String(v) !== "..",
};
const superRefines: Record<string, (v: any, ctx: any) => void> = {
  letters: (v, ctx) => {
    const text = String(v);
    if (text.includes("x")) ctx.addIssue({ code: "custom", message: "has x" });
    if (text.includes("y")) ctx.addIssue({ code: "custom", message: "has y", path: ["y", 0] });
  },
};

// ---- a description to a zod schema -------------------------------------------------------

function build(d: Desc): any {
  let s: any;
  switch (d.t) {
    case "string": s = z.string(); break;
    case "number": s = z.number(); break;
    case "coerce": s = z.coerce.number(); break;
    case "boolean": s = z.boolean(); break;
    case "unknown": s = z.unknown(); break;
    case "literal": s = z.literal(d.v); break;
    case "enum": s = z.enum(d.v); break;
    case "object": {
      const shape = Object.fromEntries(d.shape.map(([k, v]: [string, Desc]) => [k, build(v)]));
      s = d.mode === "loose" ? z.looseObject(shape) : d.mode === "strict" ? z.object(shape).strict() : z.object(shape);
      break;
    }
    case "array": s = z.array(build(d.of)); break;
    case "record": s = z.record(build(d.k), build(d.of)); break;
    case "union": s = z.union(d.o.map(build) as any); break;
    case "du": s = z.discriminatedUnion(d.key, d.o.map(build) as any); break;
    case "optional": s = build(d.of).optional(); break;
    case "nullable": s = build(d.of).nullable(); break;
    case "default": s = build(d.of).default(d.v); break;
    case "prefault": s = build(d.of).prefault(d.v); break;
    case "pipe": s = build(d.a).pipe(build(d.b)); break;
    case "transform": s = z.transform(transforms[d.fn]!); break;
    case "preprocess": s = z.preprocess(transforms[d.fn]!, build(d.of)); break;
    case "ipv4": s = z.ipv4(); break;
    case "ipv6": s = z.ipv6(); break;
    case "extend": s = build(d.of).extend(Object.fromEntries(d.shape.map(([k, v]: [string, Desc]) => [k, build(v)]))); break;
    default: throw new Error(`no schema ${d.t}`);
  }
  for (const [name, ...a] of d.c ?? []) {
    const message = (at: number) => (a[at] === null || a[at] === undefined ? undefined : (a[at] as string));
    switch (name) {
      case "min": s = s.min(a[0], message(1)); break;
      case "max": s = s.max(a[0], message(1)); break;
      case "length": s = s.length(a[0], message(1)); break;
      case "int": s = s.int(message(0)); break;
      case "positive": s = s.positive(message(0)); break;
      case "nonnegative": s = s.nonnegative(message(0)); break;
      case "regex": s = s.regex(new RegExp(a[0] as string, a[1] as string), message(2)); break;
      case "startsWith": s = s.startsWith(a[0], message(1)); break;
      case "url": s = s.url(message(0)); break;
      case "trim": s = s.trim(); break;
      case "refine": s = s.refine(refines[a[0] as string]!, message(1)); break;
      case "superRefine": s = s.superRefine(superRefines[a[0] as string]!); break;
      default: throw new Error(`no check ${name}`);
    }
  }
  return s;
}

// ---- a zod schema of the app to a description --------------------------------------------

/** Which stand-in behaves most like a function of the app, told by what it gives. */
function standIn(fn: (v: any, ctx: any) => any): string {
  const probe = (v: any): unknown => {
    try {
      return fn(v, { addIssue: () => {} });
    } catch {
      return undefined;
    }
  };
  if (probe(true) === "true") return "unbool";
  const read = probe("[7]");
  if (Array.isArray(read) && read[0] === 7) return "json";
  if (probe("12.5") === 12.5 && probe("7abc") === 7) return "float";
  if (probe("12.5") === 12 && probe("7abc") === 7) return "int";
  if (probe("12.5") === 12.5) return "number";
  if (probe("true") === true && probe("false") === false) return probe("") === true ? "bool:true" : "bool:false";
  const parts = probe("1, 2");
  if (Array.isArray(parts)) return typeof parts[0] === "number" ? "numlist" : "list";
  if (probe("  a ") === "a") return "trimmed";
  return "id";
}

function describe(schema: any): Desc {
  const def = schema._zod.def;
  const checks: Check[] = [];
  const said = (d: any): string | null => {
    const made = d.error?.({});
    return made === undefined ? null : typeof made === "string" ? made : made.message;
  };
  const out: Desc = { t: def.type };
  switch (def.type) {
    case "string":
      if (def.format === "url") checks.push(["url", said(def)]);
      else if (def.format === "ipv4" || def.format === "ipv6") out.t = def.format;
      else if (def.format !== undefined) throw new Error(`format ${def.format}`);
      break;
    case "number":
      if (def.coerce) out.t = "coerce";
      break;
    case "boolean":
    case "unknown":
      break;
    case "literal":
      out.v = def.values[0];
      break;
    case "enum":
      out.v = Object.values(def.entries);
      break;
    case "object": {
      out.shape = Object.entries(def.shape).map(([k, v]) => [k, describe(v)]);
      const rest = def.catchall?._zod.def.type;
      out.mode = rest === "never" ? "strict" : rest === "unknown" ? "loose" : "strip";
      break;
    }
    case "array":
      out.of = describe(def.element);
      break;
    case "record":
      out.k = describe(def.keyType);
      out.of = describe(def.valueType);
      break;
    case "union":
      out.o = def.options.map(describe);
      if (def.discriminator !== undefined) {
        out.t = "du";
        out.key = def.discriminator;
      }
      break;
    case "optional":
    case "nullable":
      out.of = describe(def.innerType);
      break;
    case "default":
    case "prefault":
      out.of = describe(def.innerType);
      out.v = def.defaultValue;
      break;
    case "pipe":
      if (def.in._zod.def.type === "transform") {
        out.t = "preprocess";
        out.fn = standIn(def.in._zod.def.transform);
        out.of = describe(def.out);
      } else {
        out.a = describe(def.in);
        out.b = describe(def.out);
      }
      break;
    case "transform":
      out.fn = standIn(def.transform);
      break;
    default:
      throw new Error(`def ${def.type}`);
  }
  for (const check of def.checks ?? []) {
    const c = check._zod.def;
    if (c === def) continue;
    if (c.type === "custom" && typeof c.fn === "function") checks.push(["refine", "truthy", said(c)]);
    else if (c.check === "min_length") checks.push(["min", c.minimum, said(c)]);
    else if (c.check === "max_length") checks.push(["max", c.maximum, said(c)]);
    else if (c.check === "length_equals") checks.push(["length", c.length, said(c)]);
    else if (c.check === "greater_than") {
      if (!c.inclusive && c.value !== 0) throw new Error("gt");
      checks.push(c.inclusive ? ["min", c.value, said(c)] : ["positive", said(c)]);
    } else if (c.check === "less_than") {
      if (!c.inclusive) throw new Error("lt");
      checks.push(["max", c.value, said(c)]);
    } else if (c.check === "number_format" && c.format === "safeint") checks.push(["int", said(c)]);
    else if (c.check === "string_format" && c.format === "regex")
      checks.push(["regex", c.pattern.source, c.pattern.flags, said(c)]);
    else if (c.check === "string_format" && c.format === "starts_with") checks.push(["startsWith", c.prefix, said(c)]);
    else if (c.check === "string_format" && c.format === "url") checks.push(["url", said(c)]);
    else if (c.check === "overwrite" && c.tx(" a ") === "a") checks.push(["trim"]);
    else if (c.check === undefined || c.check === "custom") checks.push(["superRefine", "letters"]);
    else throw new Error(`check ${c.check} ${c.format}`);
  }
  if (checks.length) out.c = checks;
  return out;
}

// ---- schemas the app keeps to itself, written out ----------------------------------------

const S = (...c: Check[]): Desc => ({ t: "string", c });
const N = (...c: Check[]): Desc => ({ t: "number", c });
const B: Desc = { t: "boolean" };
const U: Desc = { t: "unknown" };
const O = (shape: Record<string, Desc>, mode = "strip", ...c: Check[]): Desc => ({ t: "object", shape: Object.entries(shape), mode, c });
const A = (of: Desc, ...c: Check[]): Desc => ({ t: "array", of, c });
const R = (of: Desc): Desc => ({ t: "record", k: S(), of });
const opt = (of: Desc): Desc => ({ t: "optional", of });
const nullish = (of: Desc): Desc => opt({ t: "nullable", of });
const def = (of: Desc, v: unknown): Desc => ({ t: "default", of, v });
const E = (...v: string[]): Desc => ({ t: "enum", v });
const L = (v: unknown): Desc => ({ t: "literal", v });
const Un = (...o: Desc[]): Desc => ({ t: "union", o });

const toolCall = O({ id: S(), name: S(), input: R(U) });
const contentBlock = Un(
  O({ type: L("text"), text: S() }),
  O({ type: L("tool_use"), id: S(), name: S(), input: R(U) }),
  O({ type: L("tool_result"), tool_use_id: S(), content: S(), is_error: opt(B) }),
  O({ type: L("image"), source: U }),
);
const message = Un(
  O({ role: L("user"), content: Un(S(), A(contentBlock)) }),
  O({ role: L("assistant"), content: S(), tool_calls: opt(A(toolCall)) }),
);
const count = N(["int", null], ["nonnegative", null]);
const feed: Desc = nullish(N(["nonnegative", null]));
const written: Record<string, Desc> = {
  transcript: O({ version: L(1), sessions: A(O({ id: S(), turns: A(O({ messages: A(message), liveCut: opt(B), tokens: opt(count) })) })) }),
  row: O({
    instanceId: S(["max", 200, null], ["regex", "^[A-Za-z0-9][A-Za-z0-9._-]*$", "", null], ["refine", "nodots", "must not be . or .."]),
    repo: S(["max", 200, null], ["regex", "^[A-Za-z0-9._-]+\\/[A-Za-z0-9._-]+$", "", null], ["refine", "truthy", "owner and name must not be . or .."]),
    baseCommit: S(["regex", "^[0-9a-fA-F]{7,40}$", "", "must be a 7-40 character hex commit id"]),
    problemStatement: S(),
    testPatch: S(["superRefine", "letters"]),
    failToPass: A(S()),
  }),
  feed: O({ models: R(U), id: nullish(S(["min", 1, null])), cost: nullish(O({ input: feed, output: feed })), modalities: nullish(O({ input: nullish(A(S())) })) }),
  operator: O({ baseUrl: S(["refine", "truthy", null]), pid: N(["int", null], ["positive", null]), token: S(["min", 32, null], ["max", 256, null]) }),
  budget: O({
    warnPct: opt(N(["min", 0.1, "warnPct must be between 0.1 and 0.99"], ["max", 0.99, "warnPct must be between 0.1 and 0.99"])),
    subLimits: opt(O({ verificationPct: opt(N(["min", 0, null], ["max", 1, null])) }, "strict")),
    interactiveTokenBudget: opt(N(["min", -1, null])),
  }),
  visibility: O({ decision: opt(U), reason: opt(U), recommendedNextAction: opt(U) }, "loose"),
  discriminated: { t: "du", key: "kind", o: [O({ kind: L("a"), n: N() }), O({ kind: E("b", "c"), s: S() })] },
  host: S(["url", null], ["startsWith", "https://", null]),
  five: { t: "pipe", a: { t: "pipe", a: S(), b: { t: "transform", fn: "numlist" } }, b: A(N(), ["length", 5, null]) },
  flag: { t: "preprocess", fn: "unbool", of: { t: "pipe", a: S(), b: { t: "transform", fn: "bool:true" } } },
  flags: O({ on: { t: "preprocess", fn: "unbool", of: { t: "pipe", a: S(), b: { t: "transform", fn: "bool:false" } } }, port: def({ t: "coerce", c: [["int", null], ["positive", null]] }, 30000) }),
};

const app: Record<string, Desc> = {
  ...Object.fromEntries(Object.entries(written)),
  config: describe(configSchema),
  mcpServer: describe(mcpServerEntrySchema),
  campaign: describe(z.object(campaignSchemaFields)),
  bindHost: describe(bindHostSchema),
  decomposition: describe(llmDecompositionSchema),
  goalBlock: describe(goalBlockSchema),
  style: describe(styleProfileSchema),
  plan: describe(milestonePlanSchema),
  ladder: describe(milestoneLadderSchema),
};
for (const [name, value] of Object.entries(chains)) {
  if (name.endsWith("Schema")) app[name] = describe(value);
}

// ---- values ------------------------------------------------------------------------------

const words = [
  "", " ", "  a  ", "a", "b", "c", "abc", "x", "xy", "y", ".", "..", "a..b", "true", "false", " YES ", "off", "maybe",
  "0", "1", "-1", "12.5", "7abc", "1e400", "NaN", "Infinity", "0x1F", "1_000", "1,2,3,4,5", "1, ,2", "a,b", "owner/name",
  "a/..", "deadbeef", "DEADBEEF00", "http://x.y", "https://example.com/p?q=1", " https://a.b/c\t", "http:example.com",
  "https://", "file:///tmp/x", "file://host/c:/x", "mailto:a@b.c", "not a url", "://x", "http://[::1]:80/", "http://1.2.3.4.5/",
  "http://exa mple.com", "http://%41.com", "https://xn--a/", "ws://a:99999", "127.0.0.1", "0.0.0.0", "256.1.1.1",
  "01.2.3.4", "::1", "fe80::1%en0", "::ffff:1.2.3.4", "::ffff:01.2.3.4", "1::2::3", "[::1]", "localhost", "a-b.example",
  "-a", "my_host", "é", "\u{1f600}", "\u{1f600}\u{1f600}", "\ud800", "a\nb", "a\"b\\c", "auto", "provider:model", "a b",
];
const numbers = [0, -0, 1, -1, 2, 5, 10, 50, 99, 100, 0.5, -0.5, 1.5, 0.099, 0.1, 0.99, 1.01, 2000, 2001, 65535, 65536,
  1e21, 1e-7, 2 ** 53 - 1, 2 ** 53, -(2 ** 53), 1e300, NaN, Infinity, -Infinity];
const fitting = [
  "#a1b2c3", "#FF00aa", "0.2,0.2,0.2,0.2,0.2", "[1,2,3,4,5]", "[1,\"a\"]", "{}", "3", "5", "7", "60", "100", "400", "1000", "3100", "5000", "10000", "60000",
  "600000", "3600000", "0.05", "0.3", "0.6", "0.7", "0.9", "4096", "/tmp/project", "sk-test", "x".repeat(40),
];
const odd = [undefined, null, true, false, 0, 7, "", "a", [], {}, ["1"], [1, 2], { a: 1 }, NaN];
const keys = ["a", "b", "id", "type", "kind", "y", "extra", "1", "10", "with space", "a.b", "é", "", "constructor"];

/** A string of exactly `length` units, or close to it. */
function sized(length: number): string {
  const unit = pick(["a", "a", "1", "\u{1f600}", "é"]);
  return unit.repeat(Math.max(0, Math.ceil(length / unit.length) - (chance(0.3) ? 1 : 0)));
}

function junk(depth: number): unknown {
  if (depth > 2 || chance(0.7)) return chance(0.5) ? pick(words) : chance(0.5) ? pick(numbers) : pick(odd);
  if (chance(0.4)) return times(Math.floor(next() * 4), () => junk(depth + 1));
  return Object.fromEntries(times(Math.floor(next() * 4), () => [pick(keys), junk(depth + 1)]));
}

/** A value that may well pass: `wild` is how often each part is something else. */
function value(d: Desc, depth: number, wild: number): unknown {
  if (chance(wild)) return junk(depth);
  const bounds = (d.c ?? []).filter((c) => ["min", "max", "length"].includes(c[0])).map((c) => c[1] as number);
  const near = () => pick(bounds) + pick([-1, 0, 0, 1]);
  switch (d.t) {
    case "string":
    case "ipv4":
    case "ipv6": {
      if (bounds.length && chance(0.4)) return sized(Math.min(near(), 3000));
      const start = d.c?.find((c) => c[0] === "startsWith");
      if (start && chance(0.6)) return (start[1] as string) + pick(["", "a.b", "[::1]", " "]);
      return pick(words);
    }
    case "number":
    case "coerce":
      if (bounds.length && chance(0.5)) return near() + pick([0, 0, 0.5, -0.5]);
      return d.t === "coerce" && chance(0.4) ? pick(words) : pick(numbers);
    case "boolean": return chance(0.5);
    case "unknown": return junk(depth);
    case "literal": return d.v;
    case "enum": return pick(d.v as string[]);
    case "object": {
      const size = d.shape.length;
      // A large shape is given a few of its keys, or all but a few.
      const keep = size > 30 ? pick([0.02, 0.1, 0.95]) : pick([0.5, 0.9, 1, 1]);
      const inside = size > 30 ? pick([0.02, 0.3, 0.6]) : wild;
      const out: [string, unknown][] = [];
      for (const [key, sub] of d.shape as [string, Desc][]) {
        if (chance(keep)) out.push([key, value(sub, depth + 1, inside)]);
      }
      while (chance(0.15)) out.push([pick(keys), junk(depth + 1)]);
      return Object.fromEntries(out);
    }
    case "array": {
      const want = bounds.length && chance(0.6) ? Math.max(0, Math.min(near(), 120)) : depth > 3 ? 0 : Math.floor(next() * 3);
      return times(want, () => value(d.of, depth + 1, want > 8 ? 0.02 : wild));
    }
    case "record":
      return Object.fromEntries(times(Math.floor(next() * 3), () => [pick(keys), value(d.of, depth + 1, wild)]));
    case "union":
    case "du": return value(pick(d.o as Desc[]), depth, wild);
    case "optional": return chance(0.3) ? undefined : value(d.of, depth, wild);
    case "nullable": return chance(0.3) ? null : value(d.of, depth, wild);
    case "default":
    case "prefault": return chance(0.3) ? undefined : value(d.of, depth, wild);
    case "pipe": return value(d.a, depth, wild);
    case "preprocess": return chance(0.3) ? chance(0.5) : value(d.of, depth, wild);
    case "transform": return pick(words);
    default: throw new Error(`no value for ${d.t}`);
  }
}

const built = new Map<Desc, any>();
const made = (d: Desc): any => built.get(d) ?? built.set(d, build(d)).get(d);
const passes = (d: Desc, v: unknown): boolean => made(d).safeParse(v).success;

const candidates: unknown[] = [...words, ...fitting, ...numbers, true, false, null];

/** A value that passes, as far as trying finds one. */
function fit(d: Desc, depth: number): unknown {
  switch (d.t) {
    case "object": {
      const out: [string, unknown][] = [];
      for (const [key, sub] of d.shape as [string, Desc][]) {
        if (passes(sub, undefined) && chance(d.shape.length > 30 ? 0.97 : 0.4)) continue;
        out.push([key, fit(sub, depth + 1)]);
      }
      return Object.fromEntries(out);
    }
    case "array": {
      const bounds = (d.c ?? []).filter((c) => ["min", "max", "length"].includes(c[0])).map((c) => c[1] as number);
      const low = (d.c ?? []).find((c) => c[0] === "min" || c[0] === "length")?.[1] as number | undefined;
      const want = Math.min(low ?? (depth > 4 ? 0 : Math.floor(next() * 3)), bounds.length ? Math.max(...bounds) : 3);
      return times(want, () => fit(d.of, depth + 1));
    }
    case "record": return chance(0.5) ? {} : { [pick(["a", "b", "extra"])]: fit(d.of, depth + 1) };
    case "union":
    case "du": return fit(pick(d.o as Desc[]), depth);
    case "optional":
    case "nullable":
    case "default":
    case "prefault": return fit(d.of, depth);
    default: {
      for (let i = 0; i < 12; i++) {
        const v = value(d, depth, i < 6 ? 0 : 0.6);
        if (passes(d, v)) return v;
      }
      const from = Math.floor(next() * candidates.length);
      for (let i = 0; i < candidates.length; i++) {
        const v = candidates[(from + i) % candidates.length];
        if (passes(d, v)) return v;
      }
      return value(d, depth, 0);
    }
  }
}

/** A value that passes but for at most a part or two. */
function nearly(d: Desc): unknown {
  const v = fit(d, 0);
  if (v === null || typeof v !== "object" || Array.isArray(v) || chance(0.6)) return v;
  const entries = Object.entries(v);
  for (let i = pick([1, 1, 2]); i > 0; i--) {
    if (entries.length && chance(0.8)) pick(entries)[1] = junk(1);
    else entries.push([pick(keys), junk(1)]);
  }
  return Object.fromEntries(entries);
}

// ---- drawn schemas -------------------------------------------------------------------------

const said = () => (chance(0.2) ? pick(["too much", "needs {a}", ""]) : null);

function leaf(): Desc {
  switch (Math.floor(next() * 8)) {
    case 0: {
      const c: Check[] = times(Math.floor(next() * 4), (): Check =>
        pick<() => Check>([
          () => ["min", pick([0, 1, 2, 3, 5]), said()],
          () => ["max", pick([0, 1, 2, 4, 8]), said()],
          () => ["length", pick([1, 2, 4]), said()],
          () => ["regex", pick(["^a+$", "x|y", "^\\d+$", "^.{2}$", "a/b\\."]), pick(["", "i"]), said()],
          () => ["startsWith", pick(["a", "https://", ""]), said()],
          () => ["url", said()],
          () => ["trim"],
          () => ["refine", pick(["truthy", "never", "short", "nodots"]), said()],
          () => ["superRefine", "letters"],
        ])(),
      );
      return S(...c);
    }
    case 1: {
      const c: Check[] = times(Math.floor(next() * 4), (): Check =>
        pick<() => Check>([
          () => ["min", pick([-1, 0, 0.1, 5]), said()],
          () => ["max", pick([0, 0.99, 10, 1e21]), said()],
          () => ["int", said()],
          () => ["positive", said()],
          () => ["nonnegative", said()],
          () => ["refine", pick(["truthy", "never", "short"]), said()],
        ])(),
      );
      return { t: chance(0.25) ? "coerce" : "number", c };
    }
    case 2: return B;
    case 3: return U;
    case 4: return L(pick<unknown>(["a", 1, true, "text", null]));
    case 5: return E(...pick([["a"], ["a", "b"], ["x", "y", "z"]]));
    case 6: return chance(0.5) ? { t: "ipv4" } : { t: "ipv6" };
    default: return S();
  }
}

function drawn(depth: number): Desc {
  if (depth > 2 || chance(0.35)) return leaf();
  const shape = (): Record<string, Desc> =>
    Object.fromEntries(times(1 + Math.floor(next() * 3), () => [pick(["a", "b", "c", "d", "with space", "a.b", "é"]), drawn(depth + 1)]));
  switch (Math.floor(next() * 11)) {
    case 0: return O(shape(), pick(["strip", "strict", "loose"]), ...(chance(0.15) ? [["superRefine", "letters"] as Check] : []));
    case 1: return A(drawn(depth + 1), ...(chance(0.4) ? [[pick(["min", "max", "length"]), pick([0, 1, 2]), said()] as Check] : []));
    case 2: return { t: "record", k: chance(0.6) ? S() : S(["regex", "^[a-z]+$", "", said()], ["min", 1, said()]), of: drawn(depth + 1) };
    case 3: return Un(...times(2 + Math.floor(next() * 2), () => drawn(depth + 1)));
    case 4: return opt(drawn(depth + 1));
    case 5: return nullish(drawn(depth + 1));
    case 6: {
      const of = drawn(depth + 1);
      return { t: pick(["default", "prefault"]), of, v: pick<unknown>(["a", "7", 3, "", true, [], {}, null]) };
    }
    case 7: return { t: "pipe", a: chance(0.7) ? { t: "pipe", a: S(), b: { t: "transform", fn: pick(["id", "float", "int", "number", "trimmed", "bool:true", "list", "numlist"]) } } : drawn(depth + 1), b: drawn(depth + 1) };
    case 8: return { t: "preprocess", fn: "unbool", of: drawn(depth + 1) };
    case 9: return { t: "du", key: "kind", o: [O({ kind: L("a"), ...shape() }), O({ kind: E("b", "c"), ...shape() }, "strict")] };
    default: return opt({ t: pick(["default", "prefault"]), of: drawn(depth + 1), v: pick<unknown>(["a", 3, ""]) });
  }
}

// ---- cases ---------------------------------------------------------------------------------

function run(schema: any, input: unknown): unknown {
  const result = schema.safeParse(input);
  if (result.success) return { ok: result.data };
  const { error } = result;
  // The app joins paths itself in most places it shows an issue.
  const paths = error.issues.map((i: any) => i.path.join("."));
  return { issues: error.issues, message: error.message, pretty: z.prettifyError(error), paths };
}

function cases(name: string, d: Desc, count: number, wild: () => number): void {
  record.case(`schema ${name}`, "schema", [name, d], () => null);
  const schema = build(d);
  for (let i = 0; i < count; i++) {
    const input = i === 0 ? {} : i === 1 ? undefined : i % 2 === 0 ? nearly(d) : value(d, 0, wild());
    record.case(`${name} ${i}`, "parse", [name, input], () => run(schema, input));
  }
}

for (const [name, d] of Object.entries(app)) {
  cases(name, d, name === "config" || name === "ladder" ? 30 : 60, () => pick([0, 0.02, 0.1, 0.3]));
}
for (let i = 0; i < 600; i++) {
  const d = drawn(0);
  cases(`drawn${i}`, d, 8, () => pick([0, 0.1, 0.4, 1]));
}

// Edges a drawn value rarely reaches.
function fixed(name: string, d: Desc, inputs: unknown[]): void {
  record.case(`schema ${name}`, "schema", [name, d], () => null);
  const schema = build(d);
  inputs.forEach((input, i) => record.case(`${name} ${i}`, "parse", [name, input], () => run(schema, input)));
}
fixed("paths", R(O({ d: N(), "a b": N(), "x.y": R(N()) })), [
  { "": { d: "x" } },
  { "": { "x.y": { "": "1" } } },
  { "a\ud800": {}, é: { d: 1, "a b": "2" } },
  { "1": { d: null }, $_9: {} },
]);
fixed("urls", S(["url", null]), [
  "http://xn--a", "http://XN--A.b/", "http://é.xn--a", "http://xn--a.é", "http://xn--a.1", "a://@", "a://@h", "a://u@",
  "a:/@", "a://:80", "http://a@", "git+ssh://@", "git+ssh://@\u0000", "file:@", "file:////@:80", "http:///\u3002@xn--a", "http://\u00e9@xn--a", "ws://$\\@/x", "file://\uff21.xn--", "ws://xn--a\u00ad\\", "ht\ttp://x.y", " \u0000https://x.y\u001f ", "http://[::1]", "http://[::g]",
]);
fixed("v6", { t: "ipv6" }, ["::", "::1", "::1\n", "::@1\\", "1:2:3:4:5:6:7:8", "::1.2.3.4", "::1.2.3.04", "fe80::1%25en0", ""]);
fixed("capped", A(S(), ["max", 2, null], ["min", 1, null]), [[1, 2, 3], [1, 2], [], "abc", "a", {}, { length: 9 }]);
fixed("cappedExact", A(N(), ["length", 2, null], ["max", 1, null]), [["a", "b", "c"], ["a", "b"], ["a"], []]);
fixed("lateCap", A(N(), ["refine", "never", null], ["max", 1, null]), [["a", "b"], [1, 2]]);
fixed("lengthless", S(["min", 2, null], ["max", 3, null]), [{ length: 1 }, { length: "9" }, { length: [] }, ["a"], 5, null]);
fixed("numbers", { t: "coerce", c: [["int", null], ["positive", null], ["max", 10, null]] }, [
  [], [null], [[5]], [true], ["0x10"], [1, 2], {}, { toString: 1 }, null, "", " 3 ", 2 ** 60, -(2 ** 60), 1.5,
]);

fixed("extended", { t: "extend", of: O({ a: S(), b: N() }, "strict"), shape: Object.entries({ c: B, a: N() }) }, [
  {}, { a: 1, b: 2, c: true }, { a: "1", b: "2", d: 3 }, { c: 1, b: 2, a: 3 },
]);


// A shape written as pairs keeps the order it is declared in; the object made of it does not,
// where a key reads as an array index.
const P = (mode: string, ...shape: [string, Desc][]): Desc => ({ t: "object", shape, mode, c: [] });
const declared = ["b", "2", "10", "a", "02", "-1", "4294967295", "4294967294", "0", "1.5"];
fixed("indexKeys", P("strip", ...declared.map((k): [string, Desc] => [k, S()])), [{}, Object.fromEntries(declared.map((k) => [k, "v"]))]);
fixed("indexKeysStrict", P("strict", ["b", S()], ["2", N()]), [{}, { z: 1, "7": 1, "3": 1, b: "", "2": 0 }]);
fixed("indexKeysLoose", P("loose", ["b", S()], ["2", N()]), [{ z: 1, "7": 1, "3": 1, b: "", "2": 0 }]);
fixed("indexExtend", { t: "extend", of: P("strip", ["b", S()], ["5", S()]), shape: [["z", S()], ["3", S()], ["b", N()], ["0", B]] }, [{}, { b: 1 }]);
for (const [name, values] of [["indexEnum", ["a", "2", "b", "1", "01"]], ["indexEnumTwo", ["a", "2"]], ["twiceEnum", ["a", "a"]], ["twiceEnumTwo", ["b", "a", "b"]]] as const) {
  fixed(name, E(...values), [0, "2", "z", null]);
}
fixed("indexTags", { t: "du", key: "kind", o: [O({ kind: E("b", "9") }), O({ kind: E("c", "1") })] }, [{ kind: "z" }, {}, { kind: "1" }]);

// A union of one is its option; a union of more drops what it was handed when an option passes.
const strictNothing = O({}, "strict");
const after = (b: Desc): Desc => ({ t: "pipe", a: strictNothing, b });
const never: Check = ["refine", "never", "no"];
const unions: [string, Desc][] = [
  ["oneString", Un(S())],
  ["oneChecked", Un(S(["min", 2, null]))],
  ["oneOuterCheck", { t: "union", o: [S()], c: [never] }],
  ["oneObject", Un(O({ a: S() }))],
  ["pipedOne", after(Un(U))],
  ["pipedTwo", after(Un(U, S()))],
  ["pipedSecond", after(Un(S(), U))],
  ["pipedTwoChecked", after({ t: "union", o: [U, S()], c: [never] })],
  ["pipedOneChecked", after({ t: "union", o: [U], c: [never] })],
  ["pipedNone", after(Un(S(), N()))],
  ["pipedOnlyLive", after(Un(O({}, "strip", never), S()))],
  ["pipedOptional", after(opt(Un(U, S())))],
  ["pipedDefault", after(def(Un(U, S()), 1))],
  ["pipedTwice", after(after(Un(U, S())))],
  ["pipedThenObject", after({ t: "pipe", a: Un(U, S()), b: O({ z: N() }) })],
  ["keyedUnion", O({ k: after(Un(U, S())), j: after(Un(U)) })],
];
for (const [name, d] of unions) fixed(name, d, [{}, { q: 1 }, 1, "a", "abc", undefined, { a: "x", q: 1 }]);

// `.length` compares the property as it is, `.min` and `.max` convert it; none of them looks at
// a property that holds `undefined`.
const measured = [
  { length: "5" }, { length: [5] }, { length: "6" }, { length: "4" }, { length: 5 }, { length: 1 }, { length: 7 },
  { length: null }, { length: undefined }, { length: true }, { length: "abc" }, { length: {} }, { length: "" },
  { length: NaN }, {}, null, undefined, "abcde", "a", ["a"],
];
for (const [name, checks] of [["exactFive", [["length", 5, null]]], ["exactOne", [["length", 1, null]]], ["atMost", [["max", 1, null]]], ["atLeast", [["min", 5, null]]], ["both", [["min", 1, null], ["length", 5, null], ["max", 6, null]]]] as [string, Check[]][]) {
  fixed(`${name}String`, S(...checks), measured);
  fixed(`${name}Array`, A(S(), ...checks), measured);
}

// Text that UTF-8 cannot hold, in every wording that quotes what it was given.
const lone = "\ud800";
fixed("loneKeys", strictNothing, [{ [lone]: 1 }, { "\udc00x": 1, "a\ud800b": 2, "\u{1f600}": 3 }]);
fixed("loneLiteral", L(`a${lone}`), [0]);
fixed("loneEnum", E(lone, "a"), [0]);
fixed("loneTags", { t: "du", key: "kind", o: [O({ kind: L(lone) }), O({ kind: L("b") })] }, [{ kind: "z" }]);

// The stand-ins on what is not a string.
const unlike = [1, 0, true, false, null, undefined, "", "  ", " 5 ", [], ["5"], [1, 2], {}, { a: 1 }, "null"];
for (const fn of ["id", "float", "int", "number", "trimmed", "bool:true", "bool:false", "list", "numlist", "json"]) {
  fixed(`bare ${fn}`, { t: "transform", fn }, unlike);
  fixed(`keyed ${fn}`, O({ a: { t: "transform", fn } }), [{}, { a: 1 }, { a: undefined }, { a: " x " }]);
}
// A key that UTF-8 cannot hold, as a step of an issue's path.
fixed("lonePath", R(S(), N()), [{ [lone]: "x" }, { [`a${lone}b`]: "x", "\udc00": "y" }]);
fixed("lonePathKey", R(S(["min", 2, null]), N()), [{ [lone]: 1 }, { "\udc00": "x" }]);
fixed("lonePathNested", O({ a: R(S(), N()) }, "strict"), [{ a: { [lone]: "x" }, [lone]: 1 }]);
record.write();
