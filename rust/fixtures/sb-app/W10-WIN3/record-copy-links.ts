// Records the links that `cpSync(package, backup, { recursive: true })`, the updater's copy of the
// installed package, leaves in the copy, and what `rmSync` takes away of a package that is itself
// a link. `$R` is the case's folder; the separators are the system's own.
import { cpSync, existsSync, mkdirSync, mkdtempSync, readlinkSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-app/W10-WIN3/copy-links");

interface World {
  files: string[];
  /** Path -> target; `$R` in a target is the case's folder. */
  links: Record<string, string>;
}

function inWorld(world: World, call: (root: string) => unknown): unknown {
  const root = realpathSync.native(mkdtempSync(join(tmpdir(), "links-")));
  try {
    for (const file of world.files) {
      mkdirSync(dirname(join(root, file)), { recursive: true });
      writeFileSync(join(root, file), file);
    }
    for (const [at, to] of Object.entries(world.links)) symlinkSync(to.replace("$R", root), join(root, at));
    return call(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function copy(name: string, world: World): void {
  const ask = Object.keys(world.links).filter((at) => at === "pkg" || at.startsWith("pkg/"));
  record.case(name, "copy", { ...world, ask }, () =>
    inWorld(world, (root) => {
      cpSync(join(root, "pkg"), join(root, "copy"), { recursive: true });
      return ask.map((at) => {
        const link = join(root, at.replace("pkg", "copy"));
        return [readlinkSync(link).replaceAll(root, "$R"), existsSync(link)];
      });
    }),
  );
}

const files = ["pkg/package.json", "pkg/lib/deep/f", "far/f"];
copy("a file beside", { files, links: { "pkg/l": "package.json" } });
copy("a folder beside", { files, links: { "pkg/l": "lib" } });
copy("a folder above", { files, links: { "pkg/lib/l": ".." } });
copy("outside the package", { files, links: { "pkg/lib/l": "../../far/f" } });
copy("an absolute file", { files, links: { "pkg/l": "$R/far/f" } });
copy("an absolute folder", { files, links: { "pkg/l": "$R/far" } });
copy("through another link", { files, links: { "pkg/a": "lib", "pkg/b": "a/deep/f" } });
copy("to nothing", { files, links: { "pkg/l": "gone/away" } });
copy("to nothing, absolute", { files, links: { "pkg/l": "$R/gone/away" } });
copy("the package is a link", { files: ["src/package.json"], links: { pkg: "src" } });
copy("the package is an absolute link", { files: ["src/package.json"], links: { pkg: "$R/src" } });

for (const [name, to] of [["a linked folder", "src"], ["a linked file", "src/f"], ["a link to nothing", "gone"]] as const) {
  const world: World = { files: ["src/f"], links: { pkg: to } };
  record.case(`remove: ${name}`, "remove", world, () =>
    inWorld(world, (root) => {
      rmSync(join(root, "pkg"), { recursive: true, force: true });
      let there = true;
      try {
        readlinkSync(join(root, "pkg"));
      } catch {
        there = false;
      }
      return [there, existsSync(join(root, "src", "f"))];
    }),
  );
}
record.write();
