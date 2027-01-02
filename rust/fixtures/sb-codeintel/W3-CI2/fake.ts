// A git that answers from the disk, for the pipeline and the sync command: `.githash` is HEAD,
// and a clone copies `$FAKE_GIT_REPOS/<name of the URL>`. `$FAKE_GIT_REPOS/hook` runs first.
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";

export const GIT = `#!/bin/sh
if [ -f "$FAKE_GIT_REPOS/hook" ]; then . "$FAKE_GIT_REPOS/hook"; fi
if [ "$1" = "-C" ]; then cd "$2" || exit 128; shift 2; fi
case "$1" in
  rev-parse) if [ -f .githash ]; then cat .githash; exit 0; fi; echo "fatal: not a git repository" >&2; exit 128;;
  clone) name=$(basename "$6" .git 2>/dev/null); name=$(basename "$5" .git); src="$FAKE_GIT_REPOS/$name"
    if [ -d "$src" ]; then mkdir -p "$6" && cp -R "$src"/. "$6"/; exit 0; fi
    echo "fatal: unable to access '$5': offline ($GIT_ALLOW_PROTOCOL)" >&2; exit 128;;
esac
exit 1
`;

export function fakeGit(): void {
  const bin = mkdtempSync(join(tmpdir(), "fake-"));
  writeFileSync(join(bin, "git"), GIT);
  chmodSync(join(bin, "git"), 0o755);
  // Windows starts no script: `tests/win_git/shim.rs`, built, runs it. Without it the real git
  // would answer, and go to the network.
  if (process.platform === "win32") copyFileSync(process.env.SB_GIT_SHIM!, join(bin, "git.exe"));
  process.env.PATH = `${bin}${delimiter}${process.env.PATH}`;
}

/** A file of a tree: a link (`->`), bytes (`hex:`), a text and many `é` (`*count*`), or text. */
export function put(full: string, content: string): void {
  mkdirSync(dirname(full), { recursive: true });
  const long = /^\*(\d+)\*([^]*)$/.exec(content);
  if (content.startsWith("->")) symlinkSync(content.slice(2), full);
  else if (long) writeFileSync(full, long[2] + "é".repeat(Number(long[1])));
  else writeFileSync(full, content.startsWith("hex:") ? Buffer.from(content.slice(4), "hex") : content);
}

export function write(root: string, files: Record<string, string>): void {
  for (const [path, content] of Object.entries(files)) {
    put(join(root, path), content);
  }
}

/** Disk steps both recorders take. */
export function disk(root: string, op: string, a: any[]): boolean {
  if (op === "write") write(root, { [a[0]]: a[1] });
  else if (op === "remove") rmSync(join(root, a[0]), { recursive: true, force: true });
  else if (op === "age") {
    const then = new Date(Date.now() - a[1]);
    utimesSync(join(root, a[0]), then, then);
  } else return false;
  return true;
}
