// What a run stamps and draws, for the proof that both can be pinned.
import { randomUUID } from "node:crypto";
import { statSync } from "node:fs";

console.log(Date.now(), new Date().toISOString(), Math.random(), randomUUID());
// Dates made natively, and `Date` called as a function, work as they did.
console.log(
  typeof Date(),
  Date() === new Date().toString(),
  statSync(".").mtime instanceof Date,
  structuredClone(new Date()) instanceof Date,
  Date.name,
  new Date().constructor === Date,
);
console.log(new Date("2020-01-02T03:04:05Z").getTime());
