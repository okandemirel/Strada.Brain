import path from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";

/**
 * The post-publish check (scripts/release/verify-installed-shrinkwrap.mjs):
 * an install that ignored the shipped npm-shrinkwrap.json still succeeds, so
 * the publish workflow compares the installed tree with it path by path.
 * Loaded through a non-literal specifier, like the other .mjs CI scripts.
 */
interface ShrinkwrapEntry {
  version?: string;
  dev?: boolean;
  devOptional?: boolean;
  optional?: boolean;
  link?: boolean;
}

interface VerifyModule {
  compareInstallToShrinkwrap: (
    shrinkwrap: { packages?: Record<string, ShrinkwrapEntry> },
    installedVersion: (location: string) => string | null,
  ) => { checked: number; problems: string[] };
}

const modulePath = pathToFileURL(
  path.join(process.cwd(), "scripts", "release", "verify-installed-shrinkwrap.mjs"),
).href;
const { compareInstallToShrinkwrap } = (await import(modulePath)) as VerifyModule;

const shrinkwrap = {
  packages: {
    "": { version: "1.2.3" },
    "node_modules/uuid": { version: "11.1.1" },
    "node_modules/discord.js": { version: "14.26.4" },
    "node_modules/vitest": { version: "3.0.0", dev: true },
    "node_modules/@esbuild/darwin-arm64": { version: "0.28.1", optional: true },
    "node_modules/fsevents": { version: "2.3.3", devOptional: true },
  },
};

const installed = (versions: Record<string, string>) => (location: string) => versions[location] ?? null;

describe("compareInstallToShrinkwrap", () => {
  it("passes a tree that matches every pinned runtime package", () => {
    expect(compareInstallToShrinkwrap(shrinkwrap, installed({
      "node_modules/uuid": "11.1.1",
      "node_modules/discord.js": "14.26.4",
    }))).toEqual({ checked: 2, problems: [] });
  });

  it("names a package the install resolved past the shrinkwrap (the dropped-override case)", () => {
    const { problems } = compareInstallToShrinkwrap(shrinkwrap, installed({
      "node_modules/uuid": "10.0.0",
      "node_modules/discord.js": "14.26.4",
    }));
    expect(problems).toEqual(["node_modules/uuid: installed 10.0.0, the shrinkwrap pins 11.1.1"]);
  });

  it("names a pinned runtime package that is missing", () => {
    const { problems } = compareInstallToShrinkwrap(shrinkwrap, installed({ "node_modules/uuid": "11.1.1" }));
    expect(problems).toEqual(["node_modules/discord.js: missing (the shrinkwrap pins 14.26.4)"]);
  });

  it("skips dev entries and tolerates absent optional ones, but checks an optional one that is present", () => {
    const base = { "node_modules/uuid": "11.1.1", "node_modules/discord.js": "14.26.4" };
    expect(compareInstallToShrinkwrap(shrinkwrap, installed(base)).problems).toEqual([]);
    const { problems } = compareInstallToShrinkwrap(shrinkwrap, installed({
      ...base,
      "node_modules/@esbuild/darwin-arm64": "0.27.0",
    }));
    expect(problems).toEqual(["node_modules/@esbuild/darwin-arm64: installed 0.27.0, the shrinkwrap pins 0.28.1"]);
  });
});
