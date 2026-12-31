/**
 * The files a repository-wide guard reads: every file git would publish from
 * this checkout. Shared by the universality guard (src/universality.test.ts)
 * and the provider-key guard (src/tests/provider-key-literals.test.ts).
 */
import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";
import * as zlib from "node:zlib";
import { REPO_ROOT } from "./local-fixtures.js";

/**
 * Tracked files, and new ones not ignored, so a file nobody has added yet is
 * read too, and an ignored one (.env) never is. Regular files only: a
 * submodule is its own repository, and a symlink (a worktree's node_modules)
 * points outside this one. Undefined when git cannot list them.
 */
export function publishableFiles(root: string = REPO_ROOT): string[] | undefined {
  try {
    const out = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    return [...new Set(out.split("\0").filter(Boolean))].filter((f) => {
      try {
        return lstatSync(join(root, f)).isFile();
      } catch {
        return false;
      }
    });
  } catch {
    return undefined;
  }
}

/**
 * A publishable file's text, or undefined for a binary file (one holding a NUL). A `.zst` file
 * (a large recorded fixture of rust/) is unpacked and its text read: what it holds is committed
 * text all the same. A Node without zstd cannot see it and says so.
 */
export function readPublishableText(file: string, root: string = REPO_ROOT): string | undefined {
  let bytes = readFileSync(join(root, file));
  if (file.endsWith(".zst")) {
    if (typeof zlib.zstdDecompressSync !== "function") {
      throw new Error(`${file}: this Node has no zstd (22.15 or newer has); the guard cannot read it`);
    }
    bytes = zlib.zstdDecompressSync(bytes);
  }
  const text = bytes.toString("utf8");
  return text.includes("\0") ? undefined : text;
}
