/**
 * Turkish states the comparison after the figure and denies it in the verb,
 * whatever the verb and however far away. The figure is always 30.
 */
import { describe, expect, it } from "vitest";
import { readBound, type BoundSide } from "./comparison-reader.js";

function read(phrase: string): { side: string; strict: boolean } | undefined {
  const at = phrase.indexOf("_");
  return readBound(phrase.slice(0, at), phrase.slice(at + 1));
}

describe("a Turkish comparison with a denied verb turns", () => {
  it.each<[string, BoundSide]>([
    ["_ fps'in altına düşmemesi gerekir", "min"],
    ["_ fps'ten az olmaması gerekiyor", "min"],
    ["_ fps'in altında çalışmamalı", "min"],
    ["_ fps altına düşmeden çalışmalı", "min"],
    ["_ saniyeden kısa sürmeyecek", "min"],
    ["_'dan az gösterilemez", "min"],
    ["_'dan fazla düşman olmaması gerekir", "max"],
    ["_'dan fazla düşman gösterilmemeli", "max"],
    ["_'dan fazla eşya tutulamaz", "max"],
    ["_'dan fazla düşman aynı anda asla bulunmamalı", "max"],
    ["_'dan fazla kart oyuncunun elinde hiçbir zaman yer almamalı", "max"],
    ["_'dan fazla taş gösterilmez", "max"],
    ["_'dan fazla sandık sahneden çıkarılmamalı", "max"],
    ["_ saniyeden uzun sürmesin", "max"],
    ["_ saniyeyi geçmemesi gerekir", "max"],
    ["_'dan fazla kart ve jeton olmamalı", "max"],
  ])("%s → %s", (phrase, side) => {
    expect(read(phrase)).toEqual({ side, strict: false });
  });

  it.each<[string, BoundSide]>([
    ["_'dan fazla olması gerekir", "min"],
    ["_'dan fazla düşman gösterilmeli", "min"],
    ["_ fps'in üzerinde çalışmalı", "min"],
    ["_ saniyeyi geçmesi gerekir", "min"],
    ["_ saniyeden kısa tamamlanmalı", "max"],
    ["_ fps'in altına düşmesi bir hatadır", "max"],
    ["_ saniyeden uzun sürer ve oyuncu sıkılmaz", "min"],
    ["_'dan fazla puan toplar ama elenmez", "min"],
    ["_'dan fazla olur fakat kaybolmaz", "min"],
    // The denial belongs to another clause.
    ["_'dan fazla düşman olursa oyun kolaylaşmaz", "min"],
    ["_'dan fazla puan alan oyuncu elenmez", "min"],
    ["_ saniyeden uzun süre hasar almadan kalan oyuncu kazanır", "min"],
  ])("%s → %s", (phrase, side) => {
    expect(read(phrase)).toEqual({ side, strict: true });
  });

  it("a stage is not the verb to pass", () => {
    expect(read("_ aşamalı bir bölüm")).toBeUndefined();
  });
});
