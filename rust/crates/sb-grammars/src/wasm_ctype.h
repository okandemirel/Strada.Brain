/*
 * In Node the external scanners call the character classes of the WebAssembly runtime
 * (musl's). The host's differ outside ASCII and with the platform, so the scanners are compiled
 * against tables taken from that runtime.
 */
#ifndef SB_WASM_CTYPE_H
#define SB_WASM_CTYPE_H

#include <stdint.h>
#include <wctype.h> /* first, so that the renames below do not reach its declarations */

int sb_iswspace(int32_t c);
int sb_iswalpha(int32_t c);
int sb_iswdigit(int32_t c);

#undef iswspace
#undef iswalpha
#undef iswdigit
#define iswspace(c) sb_iswspace(c)
#define iswalpha(c) sb_iswalpha(c)
#define iswdigit(c) sb_iswdigit(c)

#endif
