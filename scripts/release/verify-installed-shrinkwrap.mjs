#!/usr/bin/env node
/**
 * After a publish: did the registry install honour the npm-shrinkwrap.json the
 * package shipped?
 *
 * npm drops a published package's `overrides`, so the shrinkwrap is the only
 * thing that carries the uuid pins for the botbuilder chain and the
 * esbuild/undici/protobufjs/sharp floors into a consumer's install
 * (scripts/ci/check-publish-lock.mjs). Two things can lose it silently: a
 * `files` allowlist that leaves the shrinkwrap out of the tarball, and an
 * install path that ignores it (a local tarball install does — npm reads a
 * dependency's shrinkwrap only when the registry flags it). Either way the
 * install still succeeds. This compares what actually landed on disk with what
 * the shrinkwrap pins, path by path.
 *
 * Usage: node scripts/release/verify-installed-shrinkwrap.mjs <installed package dir>
 *   e.g. <prefix>/lib/node_modules/strada-brain after `npm install -g --prefix <prefix>`
 */

import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * @typedef {{ version?: string; dev?: boolean; devOptional?: boolean; optional?: boolean; link?: boolean }} ShrinkwrapEntry
 */

/**
 * Compare an installed tree with the shrinkwrap it shipped.
 *
 * Dev-only entries are not installed for a consumer and are skipped. Optional
 * entries (platform binaries, for example) may be absent, but when present they
 * must match. Everything else must be present at the pinned version.
 *
 * @param {{ packages?: Record<string, ShrinkwrapEntry> }} shrinkwrap
 * @param {(location: string) => string | null} installedVersion version at <dir>/<location>, null when absent
 * @returns {{ checked: number; problems: string[] }}
 */
export function compareInstallToShrinkwrap(shrinkwrap, installedVersion) {
  const problems = [];
  let checked = 0;
  for (const [location, entry] of Object.entries(shrinkwrap.packages ?? {})) {
    if (location === "" || entry.dev || entry.link || !entry.version) continue;
    const found = installedVersion(location);
    if (found === null) {
      if (!entry.optional && !entry.devOptional) {
        problems.push(`${location}: missing (the shrinkwrap pins ${entry.version})`);
      }
      continue;
    }
    checked += 1;
    if (found !== entry.version) {
      problems.push(`${location}: installed ${found}, the shrinkwrap pins ${entry.version}`);
    }
  }
  return { checked, problems };
}

/* c8 ignore start — CLI wiring; the comparison is unit-tested */
function readVersion(file) {
  try {
    const parsed = JSON.parse(readFileSync(file, "utf8"));
    return typeof parsed.version === "string" ? parsed.version : null;
  } catch {
    return null;
  }
}

function main(argv) {
  const dir = argv[0];
  if (!dir) {
    console.error("usage: verify-installed-shrinkwrap.mjs <installed package dir>");
    return 2;
  }
  const shrinkwrapPath = path.join(dir, "npm-shrinkwrap.json");
  if (!existsSync(shrinkwrapPath)) {
    console.error(`${shrinkwrapPath} does not exist: the published package carries no shrinkwrap, so its overrides were dropped.`);
    return 1;
  }
  const shrinkwrap = JSON.parse(readFileSync(shrinkwrapPath, "utf8"));
  const { checked, problems } = compareInstallToShrinkwrap(shrinkwrap, (location) =>
    readVersion(path.join(dir, location, "package.json")),
  );
  if (checked === 0) {
    console.error(`No shrinkwrap entry was found installed under ${dir}: nothing was compared.`);
    return 1;
  }
  if (problems.length > 0) {
    console.error(`The installed tree differs from the shipped shrinkwrap in ${problems.length} place(s):`);
    for (const problem of problems.slice(0, 50)) console.error(`  ${problem}`);
    return 1;
  }
  console.log(`The installed tree matches the shipped shrinkwrap (${checked} packages compared).`);
  return 0;
}

function isDirectExecution() {
  if (process.argv[1] === undefined) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isDirectExecution()) process.exitCode = main(process.argv.slice(2));
/* c8 ignore stop */
