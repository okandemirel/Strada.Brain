// The stored form of the recorded fixtures: a `.json` larger than LIMIT bytes lies there as
// `<name>.json.zst`, and a smaller one as readable text. Every reader and writer names the
// `.json` and finds either form (in Rust: `sb_replay::read`). The bytes are never changed.
//
//   node rust/crates/sb-replay/node/pack.mjs [file or folder]...   pack and unpack as the limit
//                                                                says (default: rust/fixtures)
//   node rust/crates/sb-replay/node/pack.mjs --unpack <file>       one fixture's text, to stdout
//   node rust/crates/sb-replay/node/pack.mjs --list                the hash and case count of the
//                                                                unpacked bytes of every file
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { constants, zstdCompressSync, zstdDecompressSync } from "node:zlib";

/** `PACK_OVER` of the Rust side. */
export const LIMIT = 100 * 1024;
const ZST = ".zst";

export const compress = (bytes) => zstdCompressSync(bytes, { params: { [constants.ZSTD_c_compressionLevel]: 19 } });

/** `path` is the name without `.zst`. The file that holds it, or undefined. */
function storedAs(path) {
  const plain = existsSync(path);
  const packed = existsSync(path + ZST);
  if (plain && packed) throw new Error(`${path}: both forms are there`);
  return plain ? path : packed ? path + ZST : undefined;
}

export const existsFixture = (path) => storedAs(String(path)) !== undefined;

export function readFixture(path) {
  const name = String(path instanceof URL ? fileURLToPath(path) : path);
  const file = storedAs(name) ?? name;
  const bytes = readFileSync(file);
  return file.endsWith(ZST) ? zstdDecompressSync(bytes) : bytes;
}

export const readFixtureText = (path) => readFixture(path).toString("utf8");

/** Stores the bytes of the `.json` file `path` in their form and removes the other one. */
export function writeFixture(path, data) {
  const bytes = Buffer.from(data);
  const [file, other] = bytes.length > LIMIT ? [path + ZST, path] : [path, path + ZST];
  writeFileSync(file, file.endsWith(ZST) ? compress(bytes) : bytes);
  rmSync(other, { force: true });
}

/** Every file below `path` (a file is its own list), in byte order. */
export function files(path) {
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path, { withFileTypes: true })
    .flatMap((entry) => files(join(path, entry.name)))
    .sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
}

/** Brings the `.json` files of `path` into their form. A plain file wins over an old packed one. */
export function settle(path) {
  let changed = 0;
  const names = existsSync(path) ? files(path) : [path + ZST];
  for (const file of names) {
    const name = file.endsWith(ZST) ? file.slice(0, -ZST.length) : file;
    if (!name.endsWith(".json")) continue;
    const plain = file === name;
    // The packed twin of a plain file is old: the plain one was written last.
    if (!plain && existsSync(name)) continue;
    const bytes = plain ? readFileSync(file) : zstdDecompressSync(readFileSync(file));
    const large = bytes.length > LIMIT;
    if (plain === large) {
      writeFixture(name, bytes);
      changed += 1;
    } else if (plain) {
      rmSync(name + ZST, { force: true });
    }
  }
  return changed;
}

function list(root) {
  return files(root).map((file) => {
    const name = file.endsWith(ZST) ? file.slice(0, -ZST.length) : file;
    const bytes = file === name ? readFileSync(file) : zstdDecompressSync(readFileSync(file));
    let cases = "-";
    if (name.endsWith(".json")) {
      try {
        const held = JSON.parse(bytes.toString("utf8"));
        if (Array.isArray(held?.cases)) cases = held.cases.length;
      } catch {
        cases = "not-json";
      }
    }
    const hash = createHash("sha256").update(bytes).digest("hex");
    return `${hash} ${cases} ${relative(root, name).split(sep).join("/")}`;
  });
}

// Real paths: a checkout reached through a link (`/tmp` of macOS) is still this script.
const here = realpathSync(fileURLToPath(import.meta.url));
if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === here) {
  const fixtures = fileURLToPath(new URL("../../../fixtures", import.meta.url));
  const [first, ...rest] = process.argv.slice(2);
  if (first === "--list") {
    console.log(list(rest[0] ? resolve(rest[0]) : fixtures).join("\n"));
  } else if (first === "--unpack") {
    if (rest.length !== 1) throw new Error("usage: pack.mjs --unpack <file>");
    process.stdout.write(readFixture(resolve(rest[0].replace(/\.zst$/, ""))));
  } else {
    const paths = first === undefined ? [fixtures] : [first, ...rest].map((path) => resolve(path.replace(/\.zst$/, "")));
    console.log(`pack: ${paths.reduce((sum, path) => sum + settle(path), 0)} file(s) changed form`);
  }
}
