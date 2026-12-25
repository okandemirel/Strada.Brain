// Scenarios chosen by hand: the refusals, the files that do not fit, the older format and the
// calls that overlap.
import { chunkOf, entry } from "./random-steps.js";
import type { Step } from "./world.js";

const vec = (seed: number, n = 4) => Array.from({ length: n }, (_, i) => Math.sin(seed * 31 + i * 7) / 3);
const entries = (count: number, dims = 4, from = 0) =>
  Array.from({ length: count }, (_, i) => entry(`c${i + from}`, vec(i + from + 1, dims), `/p/f${(i + from) % 3}.cs`));
const f32 = (rows: number[][]) => Buffer.from(new Float32Array(rows.flat()).buffer).toString("hex");
const cfg = (extra: Record<string, unknown> = {}) => ({ dimensions: 4, maxElements: 500, ...extra });
const open = (extra: Record<string, unknown> = {}): Step[] => [["new", cfg(extra)], ["initialize"]];
const reopen = (extra: Record<string, unknown> = {}): Step[] => [...open(extra), ["stats"], ["search", vec(2), 3]];
const saved = (extra: Record<string, unknown> = {}, count = 4): Step[] => [
  ...open(extra),
  ["upsert", entries(count)],
  ["shutdown"],
];

export function fixedScenarios(): [string, Step[]][] {
  const out: [string, Step[]][] = [];
  const add = (name: string, ...steps: (Step | Step[])[]) =>
    out.push([name, steps.flatMap((s) => (typeof s[0] === "string" ? [s as Step] : (s as Step[])))]);

  add("uninitialized", ["new", cfg()], ["upsert", entries(1)], ["replaceAll", []], ["remove", ["a"]], ["removeByFile", "x"],
    ["search", vec(1), 3], ["count"], ["stats"], ["memory"], ["rebuild"], ["save"], ["shutdown"], ["resetDimensions", 8],
    ["load"], ["upsertBatch", []], ["upsertBatch", entries(1)], ["has", "c0"], ["ids_of", "x"], ["files_of"]);
  add("empty-calls", open(), ["upsert", []], ["upsertBatch", []], ["remove", []], ["replaceAll", []], ["search", vec(1), 3],
    ["initialize"], ["save"], ["files"], reopen());
  add("default-config", ["new", {}], ["initialize"], ["stats"], ["shutdown"], ["files"]);
  add("undefined-members", ["new", { dimensions: 4, quantization: null, M: null }], ["initialize"], ["upsert", entries(2)],
    ["stats"], ["shutdown"], ["files"]);
  add("capacity", open({ maxElements: 3 }), ["upsert", entries(2)], ["upsert", entries(2, 4, 2)], ["upsertBatch", entries(2, 4, 4)],
    ["upsert", entries(1)], ["stats"], ["upsert", entries(1, 4, 1)], ["replaceAll", entries(5)], ["stats"], reopen({ maxElements: 2 }));
  add("wrong-width", open(), ["upsert", [entry("a", vec(1)), entry("b", [1, 2])]], ["count"], ["stats"], ["upsert", [entry("a", [1])]],
    ["count"], ["has", "a"], ["search", [1, 2], 3], ["search", [1, 2], 3], ["search", [1], 3], ["search", [1, 2], 3]);
  add("wrong-width-quantized", open({ quantization: "scalar" }), ["upsertBatch", [...entries(2), entry("z", [1])]], ["stats"], ["memory"]);
  add("binary-nine", open({ dimensions: 9, quantization: "binary" }), ["upsert", entries(3, 9)], ["stats"], ["memory"], ["shutdown"], reopen({ dimensions: 9, quantization: "binary" }));
  add("product", open({ quantization: "product" }), ["upsert", entries(2)], ["stats"], ["count"], ["upsert", entries(1)], ["stats"],
    ["shutdown"], ["files"], ["new", cfg({ quantization: "product" })], ["initialize"], ["count"]);
  add("unknown-quantization", open({ quantization: "tiny" }), ["upsert", entries(2)], ["stats"], ["memory"]);
  add("repeated-id-in-batch", open({ quantization: "scalar" }), ["upsertBatch", [entry("a", vec(1)), entry("b", vec(2)), entry("a", vec(3))]],
    ["stats"], ["search", vec(1), 10], ["ids_of", "f.cs"], ["idle"], ["shutdown"], ["files"]);
  add("nan-and-infinity", open(), ["upsert", [entry("inf", [1e200, 1e200, 0, 0]), entry("big", [1e308, 0, 0, 0]), entry("zero", [0, 0, 0, 0])]],
    ["search", [1, 0, 0, 0], 3], ["shutdown"], ["files"], reopen());
  for (const metric of ["cosine", "l2", "ip"]) {
    add(`ties-${metric}`, open({ metric }), ["upsert", [entry("b", [1, 0, 0, 0]), entry("a", [1, 0, 0, 0]), entry("c", [0, 1, 0, 0]), entry("d", [1, 0, 0, 0])]],
      ["search", [1, 0, 0, 0], 3], ["remove", ["a"]], ["upsert", [entry("a", [1, 0, 0, 0])]], ["search", [1, 0, 0, 0], 4], ["idle"]);
  }
  for (const serializer of [false, true]) {
    const s: Step[] = serializer ? [["serializer"]] : [];
    add(`compaction-${serializer}`, open({ quantization: "scalar" }), s, ["upsert", entries(10)], ["remove", ["c1", "c2", "c3", "c4"]],
      ["stats"], ["idle"], ["stats"], ["removeByFile", "/p/f0.cs"], ["removeByFile", "/p/f1.cs"], ["idle"], ["stats"], ["shutdown"], ["files"]);
    add(`compaction-overlap-${serializer}`, open(), s, ["upsert", entries(300)],
      ["par", [["remove", entries(200).map((e) => e.id)], ["upsertBatch", entries(300, 4, 300)], ["save"], ["upsert", entries(2, 4, 900)]]],
      ["idle", 100], ["count"], ["stats"], ["shutdown"], ["files"]);
  }
  add("overlap-save", open(), ["par", [["upsertBatch", entries(300)], ["save"], ["remove", ["c1"]], ["upsert", entries(1, 4, 400)], ["save"], ["rebuild"]]],
    ["idle"], ["count"], ["files"]);
  add("overlap-rebuild", open(), ["upsert", entries(200)], ["par", [["rebuild"], ["remove", ["c1"]], ["upsert", [entry("c2", vec(9))]], ["rebuild"], ["shutdown"]]],
    ["idle"], ["count"], ["files"]);
  add("overlap-replace", open(), ["par", [["upsertBatch", entries(300)], ["replaceAll", entries(2, 4, 700)]]], ["count"], ["stats"], ["idle"]);
  add("overlap-clear", open(), ["par", [["upsertBatch", entries(300)], ["resetDimensions", 8], ["clear"]]], ["count"], ["stats"], ["idle"]);
  add("overlap-shutdown", open(), ["par", [["upsertBatch", entries(300)], ["shutdown"]]], ["files"]);
  add("reset", open(), ["upsert", entries(3)], ["resetDimensions", 8], ["stats"], ["upsert", entries(2, 8)], ["search", vec(1), 2],
    ["search", vec(1, 8), 2], ["resetDimensions", -1], ["resetDimensions", 2.5], ["shutdown"], reopen({ dimensions: 8 }));
  add("clear", open(), ["upsert", entries(3)], ["clear"], ["count"], ["search", vec(1), 2], ["remove", ["c0"]], ["initialize"], ["count"]);
  add("save-elsewhere", open(), ["upsert", entries(3)], ["save", "other/deep"], ["upsert", entries(1, 4, 5)], ["load", "other/deep"], ["count"], ["load", "missing"], ["files"]);

  // Files that do not fit.
  add("truncated-sidecar", saved(), ["truncate", "vectors.f64", 5], reopen(), ["files"]);
  add("short-sidecar", saved(), ["write", "vectors.f64", "hex", "31465653"], reopen());
  add("bad-magic", saved(), ["write", "vectors.f64", "hex", "000000000400000000000000"], reopen());
  add("other-width-sidecar", saved(), reopen({ dimensions: 8 }));
  add("other-width-no-sidecar", saved(), ["delete", "vectors.f64"], reopen({ dimensions: 2 }));
  add("no-sidecar", saved(), ["delete", "vectors.f64"], reopen(), ["rebuild"], ["count"]);
  add("sidecar-is-a-folder", saved(), ["delete", "vectors.f64"], ["mkdir", "vectors.f64"], reopen());
  add("metadata-is-a-folder", saved(), ["delete", "metadata.json"], ["mkdir", "metadata.json"], reopen());
  add("only-index", saved(), ["delete", "metadata.json"], reopen(), ["files"]);
  for (const [i, text] of ["", "{", "null", "5", '"abc"', "[]", "{}", '{"chunks":5}', '{"chunks":true}', '{"chunks":{}}', '{"chunks":[5]}',
    '{"chunks":["ab"]}', '{"chunks":[null]}', '{"chunks":"ab"}', '{"deletedIndices":7}', '{"nextIndex":5}', '{"config":{"dimensions":"4","maxElements":"900","note":"kept"},"nextIndex":2}',
    '{"config":{"dimensions":"x","maxElements":null}}', '{"config":{"maxElements":"y"}}', '{"vectorsByIndex":5}'].entries()) {
    add(`metadata-${i}`, saved(), ["delete", "vectors.f64"], ["write", "metadata.json", "text", text], reopen(), ["shutdown"], ["files"]);
  }
  add("hnswlib-written", saved(), ["rewriteMetadata", [["indexFormat", "hnswlib"]]], ["write", "hnsw.index", "hex", "00ff10"], reopen(), ["shutdown"], ["files"]);
  add("older-metadata", saved({ quantization: "scalar" }), ["rewriteMetadata", [["indexFormat", "@delete"], ["vectorsFormat", "@delete"]]], reopen({ quantization: "scalar" }), ["shutdown"], ["files"]);
  add("inline-vectors", saved(), ["delete", "vectors.f64"],
    ["rewriteMetadata", [["vectorsByIndex", [[0, vec(1)], [1, vec(2)], [2, vec(3)], [3, ["1", null, true, 2]]]], ["vectorsFormat", "@delete"]]],
    reopen(), ["shutdown"], ["files"]);
  add("inline-short-vector", saved(), ["delete", "vectors.f64"], ["rewriteMetadata", [["vectorsByIndex", [[0, [1]]]]]], reopen());
  add("deleted-kept", saved(), ["rewriteMetadata", [["deletedIndices", [1, 2]]]], reopen(), ["count"], ["shutdown"], ["files"]);
  add("too-many-for-capacity", saved({}, 6), ["rewriteMetadata", [["config", { dimensions: 4, maxElements: 2 }]]], reopen({ maxElements: 1 }), ["shutdown"], ["files"]);

  add("deleted-null", saved(), ["rewriteMetadata", [["deletedIndices", [null, 2]]]], reopen(), ["ids_of", "/p/f0.cs"], ["shutdown"], ["files"]);
  add("deleted-undefined", open({ quantization: "scalar" }), ["upsert", entries(20)],
    ["par", [["upsert", entries(2)], ["remove", ["c1"]]]], ["idle"], ["shutdown"], ["files"], reopen({ quantization: "scalar" }));
  // Not-a-numbers with other bits than the usual one, which `ip` stores as they are.
  add("sidecar-nan-bits", saved({ metric: "ip" }, 1), ["write", "vectors.f64", "hex",
    "3146565304000000010000000000000000000000" + "0000f8ff" + "123456789abcf87f" + "010000000000f07f" + "0000000000000080"],
    reopen({ metric: "ip" }), ["shutdown"], ["files"]);

  // The older format.
  const legacy = (chunks: string, vectors: string): Step[] => [["write", "chunks.json", "text", chunks], ["write", "vectors.bin", "hex", vectors]];
  const rows = [vec(1), vec(2), vec(3)];
  const list = JSON.stringify([chunkOf("a", "f.cs"), chunkOf("b", "g.cs"), chunkOf("a", "h.cs")]);
  add("legacy", legacy(list, f32(rows)), reopen(), ["ids_of", "f.cs"], ["files"], ["save"], ["files"], ["shutdown"], reopen());
  add("legacy-quantized", legacy(list, f32(rows)), reopen({ quantization: "scalar" }), ["memory"], ["shutdown"], reopen({ quantization: "scalar" }));
  add("legacy-incomplete", legacy(list, f32(rows.slice(0, 2)) + "0000"), reopen(), ["shutdown"], ["files"]);
  add("legacy-holes", legacy(JSON.stringify([null, 0, "", false, chunkOf("d", "f.cs")]), f32([vec(1), vec(2), vec(3), vec(4), vec(5)])), reopen(), ["ids_of", "f.cs"]);
  for (const [i, text] of ["[]", "null", "{}", "7", "{", '"abc"'].entries()) {
    add(`legacy-odd-${i}`, legacy(text, f32(rows)), reopen(), ["files"], ["upsert", entries(1)], ["count"]);
  }
  add("legacy-public", open(), ["upsert", entries(2, 4, 20)], ["migrate", "old"], legacy(list, f32(rows)), ["migrate"], ["count"], ["search", vec(2), 9],
    ["ids_of", "h.cs"], ["files"], ["rebuild"], ["count"]);

  const nameless = { ...chunkOf("x", "f.cs"), id: undefined };
  const named = Array.from({ length: 8 }, (_, i) => chunkOf(`n${i}`, "n.cs"));
  add("legacy-no-id", legacy(JSON.stringify([chunkOf("a", "f.cs"), nameless, chunkOf("a", "g.cs"), nameless, ...named]), f32(Array.from({ length: 12 }, (_, i) => vec(i + 1)))),
    reopen(), ["ids_of", "f.cs"], ["rebuild"], ["count"], ["shutdown"], ["files"], reopen(), ["removeByFile", "f.cs"], ["idle"], ["shutdown"], ["files"]);
  // Two copies are kept or one, as the clock has it: they are not compared.
  add("legacy-twice-at-once", open(), legacy(list, f32(rows)), ["par", [["migrate"], ["migrate"]]], ["count"],
    ["delete", "legacy-backup"]);

  // The flat store.
  const flat = (dims = 4): Step[] => [["newFlat", dims], ["initialize"]];
  const filled: Step[] = [...flat(), ["upsert", entries(4)], ["shutdown"]];
  const again: Step[] = [...flat(), ["count"], ["search", vec(2), 3], ["files"]];
  add("flat-empty", flat(), ["search", vec(1), 3], ["upsert", []], ["remove", []], ["removeByFile", "x"], ["shutdown"], ["files"]);
  add("flat-reload", filled, again);
  add("flat-only-one-file", filled, ["delete", "vectors.bin"], again);
  add("flat-no-manifest", filled, ["delete", "store-manifest.json"], again);
  add("flat-wrong-size", filled, ["truncate", "vectors.bin", 3], again);
  add("flat-other-dimensions", filled, ["newFlat", 8], ["initialize"], ["count"], ["files"]);
  add("flat-not-a-list", filled, ["write", "chunks.json", "text", "{}"], again);
  add("flat-bad-json", filled, ["write", "chunks.json", "text", "[1,"], again);
  add("flat-null-chunk", filled, ["write", "chunks.json", "text", "[null]"], ["write", "vectors.bin", "hex", "00".repeat(16)], ["delete", "store-manifest.json"], again);
  add("flat-other-save", filled, ["write", "vectors.bin", "hex", "00".repeat(64)], again);
  add("flat-manifest-null", filled, ["write", "store-manifest.json", "text", "null"], again);
  add("flat-manifest-bad", filled, ["write", "store-manifest.json", "text", "{x"], again);
  add("flat-manifest-empty", filled, ["write", "store-manifest.json", "text", "{}"], again);
  add("flat-chunks-folder", filled, ["delete", "chunks.json"], ["mkdir", "chunks.json"], again);
  add("flat-remove-unknown", flat(), ["upsert", entries(3)], ["remove", ["zz"]], ["count"], ["ids_of", "/p/f0.cs"], ["remove", ["c0", "zz", "yy"]],
    ["ids_of", "/p/f0.cs"], ["search", vec(1), 5], ["remove", ["c0", "c1", "c2", "a", "b"]], ["count"], ["shutdown"], ["files"]);
  add("flat-duplicate-ids", flat(), ["upsert", [entry("a", vec(1)), entry("b", vec(2)), entry("a", vec(3))]], ["search", vec(3), 9],
    ["remove", ["a"]], ["count"], ["search", vec(2), 9], ["shutdown"], again);
  add("flat-entry-id-differs", flat(), ["upsert", [{ ...entry("a", vec(1)), id: "other" }, entry("b", vec(2))]], ["ids_of", "f.cs"],
    ["removeByFile", "f.cs"], ["count"], ["ids_of", "f.cs"], ["has", "a"], ["has", "other"]);
  add("flat-move-file", flat(), ["upsert", [entry("a", vec(1), "x.cs")]], ["upsert", [entry("a", vec(2), "y.cs")]], ["ids_of", "x.cs"], ["ids_of", "y.cs"], ["files_of"]);
  add("flat-vector-widths", flat(), ["upsert", [entry("a", vec(1)), entry("b", [1, 2])]], ["upsert", [entry("a", [9, 9, 9, 9, 9, 9])]],
    ["search", vec(1), 5], ["search", [1], 5], ["search", vec(1, 6), 5], ["upsert", [entry("c", [1, 2, 3, 4, 5])]], ["count"], ["has", "c"], ["shutdown"], ["files"]);
  const lots = Array.from({ length: 130 }, (_, i) => entry(`k${i}`, [1 + (i % 5), i % 3, i % 7, 1], "f.cs"));
  add("flat-heap-ties", flat(), ["upsert", lots], ["search", [1, 1, 1, 1], 7], ["search", [3, 1, 0, 1], 50], ["search", [3, 1, 0, 1], 51],
    ["search", [1, 1, 1, 1], 129], ["search", [1, 1, 1, 1], 130], ["search", [0, 0, 0, 0], 4], ["search", [1, 2, 3, 4], 4.5]);
  add("flat-batches", flat(), ["upsert", entries(2100)], ["count"], ["search", vec(5), 3]);
  add("flat-delayed-save", flat(), ["upsert", entries(2)], ["files"], ["idle", 5300], ["files"], ["upsert", entries(1, 4, 7)], ["idle", 5300], ["files"]);
  add("flat-save-after-shutdown", flat(), ["upsert", entries(2)], ["shutdown"], ["upsert", entries(1, 4, 7)], ["idle", 5300], ["files"], ["shutdown"], ["files"]);
  add("flat-save-fails", flat(), ["upsert", entries(2)], ["delete", "."], ["shutdown"]);
  return out;
}
