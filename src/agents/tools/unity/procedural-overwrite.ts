/**
 * The procedural path draws a flat stand-in, so it may only replace one: a
 * file that measures as a placeholder, or a shape this path drew itself.
 */

import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { isPlaceholderGradePng } from "../../autonomy/built-as-specified.js";
import { pngChunk } from "./png-chunk.js";

/** tEXt keyword under which a procedural render records the pixels it drew. */
const STAMP_KEY = "strada-procedural";
/** The closing IEND chunk: length, type and CRC, no data. */
const IEND_BYTES = 12;

/** Every chunk of a PNG as (type, data), stopping at the first that does not fit. */
function chunksOf(png: Buffer): Array<{ type: string; data: Buffer }> {
  const chunks: Array<{ type: string; data: Buffer }> = [];
  for (let at = 8; at + 12 <= png.length; ) {
    const length = png.readUInt32BE(at);
    if (at + 12 + length > png.length) break;
    chunks.push({ type: png.toString("ascii", at + 4, at + 8), data: png.subarray(at + 8, at + 8 + length) });
    at += 12 + length;
  }
  return chunks;
}

/** The stamp of these pixels: it stops matching as soon as the image is redrawn. */
function stampOf(chunks: ReadonlyArray<{ type: string; data: Buffer }>): Buffer {
  const hash = createHash("sha256");
  for (const chunk of chunks) if (chunk.type === "IDAT") hash.update(chunk.data);
  return Buffer.from(`${STAMP_KEY}\0${hash.digest("hex")}`, "latin1");
}

export function stampProcedural(png: Buffer): Buffer {
  const end = png.length - IEND_BYTES;
  return Buffer.concat([png.subarray(0, end), pngChunk("tEXt", stampOf(chunksOf(png))), png.subarray(end)]);
}

function isOwnRender(fullPath: string): boolean {
  try {
    const chunks = chunksOf(readFileSync(fullPath));
    const expected = stampOf(chunks);
    return chunks.some((chunk) => chunk.type === "tEXt" && chunk.data.equals(expected));
  } catch {
    return false;
  }
}

/** Why the procedural path must leave the file at `fullPath` alone, or undefined when it may write. */
export function keptArtRefusal(fullPath: string, relFile: string): string | undefined {
  if (!existsSync(fullPath) || isPlaceholderGradePng(fullPath) || isOwnRender(fullPath)) return undefined;
  return (
    `Error: ${relFile} already holds a file that is not a placeholder, so it was KEPT and nothing was written. ` +
    "A procedural shape is a stand-in: pass another name or path for one, or draw real art with provider \"local\"."
  );
}
