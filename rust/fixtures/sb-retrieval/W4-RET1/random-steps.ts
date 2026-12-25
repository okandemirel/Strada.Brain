// Seeded sequences of calls on one store.
import type { Step } from "./world.js";

export function chunkOf(id: string, file: string, extra: Record<string, unknown> = {}) {
  return {
    id,
    filePath: file,
    content: `class ${id} {}`,
    startLine: 1,
    endLine: 1,
    kind: "class",
    contentHash: `h-${id}`,
    indexedAt: 1_700_000_000_000,
    language: "csharp",
    ...extra,
  };
}

export function entry(id: string, vector: number[], file = "f.cs", extra: Record<string, unknown> = {}) {
  return { id, vector, chunk: chunkOf(id, file, extra), addedAt: 1, accessCount: 0 };
}

/** Lists of calls that run at once, some of them a few turns after the others. */
export function overlapSteps(rnd: () => number): Step[] {
  const int = (n: number) => Math.floor(rnd() * n);
  const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
  const vector = () => Array.from({ length: 3 }, () => Math.round((rnd() - 0.5) * 100) / 32);
  const id = () => `c${int(150)}`;
  const file = () => `/p/f${int(3)}.cs`;
  const many = (n: number) => Array.from({ length: n }, () => ({ ...entry(id(), vector()), chunk: { id: id(), filePath: file(), content: "x" } }));
  const size = () => pick([0, 1, 2, 5, 127, 128, 129]);
  const one = (): Step =>
    pick<() => Step>([
      () => ["upsert", many(size())],
      () => ["upsertBatch", many(size())],
      () => ["replaceAll", many(size())],
      () => ["remove", Array.from({ length: pick([0, 1, 5, 90]) }, id)],
      () => ["removeByFile", file()],
      () => ["rebuild"],
      () => ["save"],
      () => ["stats"],
      () => ["search", vector(), 3],
      () => ["tick", int(12)],
      () => ["load"],
      () => ["clear"],
      () => ["shutdown"],
      () => ["initialize"],
      () => ["resetDimensions", 3],
    ])();
  const config: Record<string, unknown> = { dimensions: 3, maxElements: pick([400, 2000]), metric: pick(["cosine", "l2", "ip"]) };
  if (rnd() < 0.7) config.quantization = pick(["scalar", "binary", "product"]);
  const steps: Step[] = [["new", config], ["initialize"]];
  if (rnd() < 0.4) steps.push(["serializer"]);
  steps.push(["upsert", many(size())]);
  for (let i = 0; i < 2; i++) {
    const lists = Array.from({ length: 2 + int(4) }, (): Step => ["seq", Array.from({ length: 1 + int(5) }, one)]);
    steps.push(["par", lists], ["idle", 100], ["stats"]);
  }
  steps.push(["shutdown"], ["files"], ["new", config], ["initialize"], ["stats"], ["search", vector(), 5]);
  return steps;
}

export function randomSteps(rnd: () => number, kind: "flat" | "hnsw"): Step[] {
  const int = (n: number) => Math.floor(rnd() * n);
  const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
  const dims = pick([3, 4, 6, 9]);
  const value = () => pick([0, 1, -1, 0.5, (rnd() - 0.5) * 2, (rnd() - 0.5) * 2, (rnd() - 0.5) * 2, 1e-30, 3]);
  const vector = (n = dims) => (rnd() < 0.08 ? new Array(n).fill(0) : Array.from({ length: n }, value));
  const id = () => `c${int(10)}`;
  const file = () => `/p/f${int(3)}.cs`;
  const one = () => {
    const extra: Record<string, unknown> = {};
    if (rnd() < 0.2) extra.fileContentHash = pick(["x", "y"]);
    if (rnd() < 0.15) extra.symbol = "Sym\ud800é";
    if (rnd() < 0.1) extra.custom = { z: [1, null], a: "b" };
    if (rnd() < 0.1) extra.namespace = null;
    const odd = rnd() < (kind === "flat" ? 0.04 : 0.02);
    return entry(id(), vector(odd ? dims + pick([-1, 1, 2]) : dims), file(), extra);
  };
  const many = (n: number) => Array.from({ length: n }, one);
  const k = () => pick([0, 1, 2, 3, 5, 100, -1, 2.5]);
  const query = () => vector(rnd() < 0.08 ? dims + 1 : dims);
  const common = (): Step =>
    pick<() => Step>([
      () => ["search", query(), k()],
      () => ["search", query(), k()],
      () => ["count"],
      () => ["has", id()],
      () => ["ids_of", file()],
      () => ["files_of"],
      () => ["remove", Array.from({ length: int(3) }, id)],
      () => ["removeByFile", file()],
      () => ["upsert", many(int(5))],
      () => ["upsert", many(int(5))],
    ])();
  const steps: Step[] = [];
  if (kind === "flat") {
    steps.push(["newFlat", dims], ["initialize"], ["upsert", many(int(8))]);
    for (let i = 0, n = 4 + int(12); i < n; i++) {
      if (rnd() < 0.15) steps.push(["shutdown"], ["files"], ["newFlat", dims], ["initialize"]);
      else steps.push(common());
    }
    steps.push(["search", query(), 100], ["shutdown"], ["files"], ["newFlat", dims], ["initialize"], ["count"], ["search", query(), 3]);
    return steps;
  }
  const config: Record<string, unknown> = { dimensions: dims, maxElements: pick([500, 500, 500, 12]) };
  if (rnd() < 0.7) config.metric = pick(["cosine", "l2", "ip"]);
  if (rnd() < 0.7) config.quantization = pick(["none", "scalar", "binary", "binary", "scalar", "product"]);
  if (rnd() < 0.2) config.M = pick([4, 32]);
  if (rnd() < 0.1) config.seed = 7;
  steps.push(["new", config], ["initialize"]);
  if (rnd() < 0.2) steps.push(["serializer"]);
  steps.push([pick(["upsert", "upsertBatch"]), many(int(9))]);
  for (let i = 0, n = 5 + int(14); i < n; i++) {
    steps.push(
      rnd() < 0.55
        ? common()
        : pick<() => Step>([
            () => ["upsertBatch", many(int(6))],
            () => ["replaceAll", many(int(5))],
            () => ["stats"],
            () => ["memory"],
            () => ["rebuild"],
            () => ["save"],
            () => ["idle"],
            () => ["dimensions"],
            () => ["resetDimensions", pick([dims, dims + 1, 0, 1.5])],
          ])(),
    );
    if (rnd() < 0.1) steps.push(["idle"], ["shutdown"], ["files"], ["new", config], ["initialize"], ["stats"]);
  }
  steps.push(["idle"], ["stats"], ["search", query(), 100], ["shutdown"], ["files"], ["new", config], ["initialize"], ["stats"], ["search", query(), 3], ["idle"]);
  return steps;
}
