/**
 * Ordinary ways of writing a bound, English and Turkish, in both directions.
 * The figure is always 30; `_` marks where it stands.
 */
import { describe, expect, it } from "vitest";
import { readBound, type BoundSide } from "./comparison-reader.js";

type Row = [phrase: string, side: BoundSide | "unclear" | "none", strict?: boolean];

const ENGLISH: Row[] = [
  ["at least _", "min"],
  ["a minimum of _", "min"],
  ["_ or more", "min"],
  ["_ seconds or more", "min"],
  ["more than _", "min", true],
  ["over _", "min", true],
  ["longer than _ seconds", "min", true],
  ["at most _", "max"],
  ["up to _", "max"],
  ["_ or fewer", "max"],
  ["_ seconds maximum", "max"],
  ["less than _", "max", true],
  ["fewer than _", "max", true],
  ["under _", "max", true],
  ["below _", "max", true],
  ["_ seconds or longer", "min"],
  ["_ or above", "min"],
  // The words after "and" open the next figure's bound.
  ["_ seconds and up to 4 players can join", "none"],
  ["_ seconds and up to four players can join", "none"],
  ["_ levels and more than 40 enemies", "none"],
  ["_ seconds and over 3 rounds", "none"],
  ["_ seconds or less than 90 with a boost", "none"],
  ["_ seconds and at least 3 coins", "none"],
  // Denied: the direction turns and the figure is allowed.
  ["no fewer than _", "min"],
  ["not fewer than _", "min"],
  ["no less than _", "min"],
  ["run at no less than _", "min"],
  ["never below _", "min"],
  ["must never drop below _", "min"],
  ["must not drop below _", "min"],
  ["cannot fall under _", "min"],
  ["don't let the frame rate drop below _", "min"],
  ["should not, at any point, dip below _", "min"],
  ["no round is shorter than _ seconds", "min"],
  ["without ever dropping below _", "min"],
  ["no more than _", "max"],
  ["not more than _", "max"],
  ["never more than _", "max"],
  ["there must never be more than _", "max"],
  ["must not go over _", "max"],
  ["must not exceed _", "max"],
  ["never exceeds _", "max"],
  ["can't take longer than _", "max"],
  ["no level may last longer than _", "max"],
  ["not above _", "max"],
  // A denial that is about something else.
  ["players with no boosters need more than _", "min", true],
  ["without boosters a run lasts over _", "min", true],
  ["there is no timer and a run lasts more than _", "min", true],
  ["if you do not hurry, a run lasts over _", "min", true],
  ["not only more than _", "min", true],
  // The negator governs another verb or noun, not the comparison.
  ["a player who has not died earns more than _", "min", true],
  ["a player who has no lives left waits over _", "min", true],
  ["you will never get bored with more than _", "min", true],
  ["players who do not pay still get over _", "min", true],
  ["no two of the more than _", "min", true],
  // Its own verb, an object of it, or a coordinated one.
  ["the list must not contain rounds longer than _", "max"],
  ["does not take the player longer than _", "max"],
  ["is not allowed to hold more than _", "max"],
  ["should not be able to carry more than _", "max"],
  ["do not pause or drop below _", "min"],
  ["under no circumstances exceed _", "max"],
  ["avoid rounds longer than _", "max"],
  ["players should not be forced to watch ads longer than _", "max"],
  ["it is not acceptable to drop below _", "min"],
  ["players who do not play still see more than _", "min", true],
  ["a player who does not have a key waits over _", "min", true],
  ["players that do not use a booster get over _", "min", true],
  ["players that do not use boosters get over _", "min", true],
  ["a level that does not contain a round longer than _", "max"],
  // "that" before a new subject is no relative pronoun.
  ["make sure that loading does not keep the player waiting longer than _", "max"],
  ["ensure that a wave does not send the player back more than _", "max"],
  ["check that the game does not make the player wait longer than _", "max"],
  ["the trap must not throw the player back more than _", "max"],
  ["rounds that do not use a booster last over _", "min", true],
  ["a player who does not have more than _", "max"],
  // An aside between the negator and its verb.
  ["must not, in any level, exceed _", "max"],
  ["must not, on a slow phone, drop below _", "min"],
  ["should never, even late in the game, be longer than _", "max"],
  ["if it does not, the round lasts over _", "min", true],
  // Nothing to tell the direction by.
  ["not at least _", "unclear"],
  ["there are _ of them", "none"],
  ["level _", "none"],
  ["12 levels at least _ of which are hidden", "min"],
];

const TURKISH: Row[] = [
  ["en az _", "min"],
  ["asgari _", "min"],
  ["_ veya daha fazla", "min"],
  ["_ ve üzeri", "min"],
  ["_'dan fazla olmalı", "min", true],
  ["_ saniyeden uzun olmalı", "min", true],
  ["_'un üzerinde olmalı", "min", true],
  ["_ saniyeyi geçmeli", "min", true],
  ["en fazla _", "max"],
  ["en çok _", "max"],
  ["_ veya daha az", "max"],
  ["_ ve altı", "max"],
  ["_'dan az olmalı", "max", true],
  ["_ saniyeden kısa olmalı", "max", true],
  ["_ fps'in altında olmalı", "max", true],
  // Denied by the verb that follows.
  ["_'un altına düşmesin", "min"],
  ["_ fps'in altına asla düşmemeli", "min"],
  ["_ FPS'nin altına inmemeli", "min"],
  ["_'dan az olmamalı", "min"],
  ["_ saniyeden kısa olamaz", "min"],
  ["_'dan fazla olmasın", "max"],
  ["_'ten fazla düşman olmamalı", "max"],
  ["_ saniyeden uzun sürmemeli", "max"],
  ["_'un üstüne çıkmamalı", "max"],
  ["_ saniyeyi geçmemeli", "max"],
  ["_ saniyeyi aşamaz", "max"],
  ["_ altına düşmesin", "min"],
  // Gold, and "out of": no bound.
  ["_ altına satılır", "none"],
  ["_ üzerinden hesaplanır", "none"],
];

const OTHER: Row[] = [
  ["nicht mehr als _", "max"],
  ["nie unter _", "min"],
  ["_ fps nicht unterschreiten", "min"],
  ["no más de _", "max"],
  ["no menos de _", "min"],
  ["pas plus de _", "max"],
  ["≥ _", "min"],
  [">= _", "min"],
  ["<= _", "max"],
  ["> _", "min", true],
  ["= _", "eq"],
];

function read(phrase: string): { side: string; strict: boolean } | undefined {
  // The LAST 30 is the figure: an earlier one is part of the sentence.
  const marked = phrase.includes("_") ? phrase : `${phrase} _`;
  const at = marked.lastIndexOf("_");
  return readBound(marked.slice(0, at), marked.slice(at + 1));
}

describe.each([["English", ENGLISH], ["Turkish", TURKISH], ["other", OTHER]])("readBound — %s", (_name, rows) => {
  it.each(rows)("%s → %s", (phrase, side, strict = false) => {
    const bound = read(phrase);
    if (side === "none") expect(bound).toBeUndefined();
    else expect(bound).toEqual({ side, strict });
  });
});
