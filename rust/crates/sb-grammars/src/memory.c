/* Parsing under a ceiling, as under the heap of web-tree-sitter.wasm, which cannot grow past
 * 2 GiB: there a failed allocation aborts in the middle of whatever tree-sitter is doing. One
 * step of its error recovery can ask for gigabytes, so nothing short of the allocation itself
 * bounds it. The allocation that would pass the limit jumps out of the parse, over C frames
 * only, and every block the parse holds is freed.
 *
 * The hooks allocate with libc's own functions, as tree-sitter does by default, and put nothing
 * in front of a block: one made before they are installed may be freed by them, and back. */
#include <setjmp.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#include "tree_sitter/api.h"

#ifdef _MSC_VER
#define SB_THREAD __declspec(thread)
#else
#define SB_THREAD _Thread_local
#endif

/* A block of the running parse and the bytes asked for it. */
typedef struct {
  void *block;
  size_t size;
} Slot;

typedef struct {
  jmp_buf stop;
  int running;
  size_t limit;
  size_t held;
  size_t peak;
  /* Open addressing with linear probing; `capacity` is a power of two. */
  Slot *slots;
  size_t capacity;
  size_t used;
} Parse;

/* Not a local of `sb_ts_parse`: a local changed after `setjmp` is lost by `longjmp`. */
static SB_THREAD Parse parse;
static SB_THREAD ptrdiff_t live_blocks;

static void out_of_memory(size_t asked) {
  fprintf(stderr, "tree-sitter failed to allocate %zu bytes\n", asked);
  abort();
}

static size_t home(const void *block, size_t capacity) {
  uint64_t mixed = (uint64_t)(uintptr_t)block * UINT64_C(0x9E3779B97F4A7C15);
  return (size_t)(mixed >> 32) & (capacity - 1);
}

/* The slot of `block`, or the free one where it would go. */
static size_t find(const void *block) {
  size_t at = home(block, parse.capacity);
  while (parse.slots[at].block && parse.slots[at].block != block) {
    at = (at + 1) & (parse.capacity - 1);
  }
  return at;
}

static void grow(void) {
  Slot *old = parse.slots;
  size_t before = parse.capacity;
  parse.capacity = before ? before * 2 : 1024;
  parse.slots = calloc(parse.capacity, sizeof(Slot));
  if (!parse.slots) out_of_memory(parse.capacity * sizeof(Slot));
  for (size_t i = 0; i < before; i++) {
    if (old[i].block) parse.slots[find(old[i].block)] = old[i];
  }
  free(old);
}

static void remember(void *block, size_t size) {
  if (!parse.running || !block) return;
  if (2 * (parse.used + 1) > parse.capacity) grow();
  Slot *slot = &parse.slots[find(block)];
  slot->block = block;
  slot->size = size;
  parse.used++;
  parse.held += size;
  if (parse.held > parse.peak) parse.peak = parse.held;
}

static size_t size_of(const void *block) {
  if (!parse.running || !block || !parse.capacity) return 0;
  return parse.slots[find(block)].size;
}

static void forget(const void *block) {
  if (!parse.running || !block || !parse.capacity) return;
  size_t gap = find(block);
  if (!parse.slots[gap].block) return;
  parse.held -= parse.slots[gap].size;
  parse.used--;
  /* Close the gap, so that no probe stops short of a block further on. */
  size_t mask = parse.capacity - 1;
  for (size_t at = (gap + 1) & mask; parse.slots[at].block; at = (at + 1) & mask) {
    size_t wanted = home(parse.slots[at].block, parse.capacity);
    if (((at - wanted) & mask) >= ((at - gap) & mask)) {
      parse.slots[gap] = parse.slots[at];
      gap = at;
    }
  }
  parse.slots[gap].block = NULL;
  parse.slots[gap].size = 0;
}

/* Leaves the parse if a block of `size` in the place of one of `old` is more than it may hold. */
static void charge(size_t old, size_t size) {
  if (parse.running && size > old && size - old > parse.limit - parse.held) {
    longjmp(parse.stop, 1);
  }
}

void *sb_ts_malloc(size_t size) {
  charge(0, size);
  void *block = malloc(size);
  if (!block && size > 0) out_of_memory(size);
  if (block) live_blocks++;
  remember(block, size);
  return block;
}

void *sb_ts_calloc(size_t count, size_t size) {
  size_t bytes = size && count > SIZE_MAX / size ? SIZE_MAX : count * size;
  charge(0, bytes);
  void *block = calloc(count, size);
  if (!block && bytes > 0) out_of_memory(bytes);
  if (block) live_blocks++;
  remember(block, bytes);
  return block;
}

void *sb_ts_realloc(void *old, size_t size) {
  charge(size_of(old), size);
  /* While `old` is still the address of a block. */
  forget(old);
  int was_a_block = old != NULL;
  void *block = realloc(old, size);
  if (!block && size > 0) out_of_memory(size);
  live_blocks += (block != NULL) - was_a_block;
  remember(block, size);
  return block;
}

void sb_ts_free(void *block) {
  if (block) live_blocks--;
  forget(block);
  free(block);
}

ptrdiff_t sb_ts_live_blocks(void) { return live_blocks; }

typedef struct {
  const uint16_t *units;
  size_t length;
  size_t chunk;
} Source;

/* `byte` is even: the lexer counts bytes of UTF-16. */
static const char *read_chunk(void *payload, uint32_t byte, TSPoint point, uint32_t *bytes_read) {
  const Source *source = payload;
  (void)point;
  size_t at = byte / 2;
  if (at >= source->length) {
    *bytes_read = 0;
    return "";
  }
  size_t rest = source->length - at;
  *bytes_read = (uint32_t)(2 * (rest < source->chunk ? rest : source->chunk));
  return (const char *)(source->units + at);
}

/* The tree of a fresh parser, lexing `chunk` units at a time; NULL when the parse would hold
 * more than `limit` bytes at once. `peak` is the most it held. */
TSTree *sb_ts_parse(const TSLanguage *language, const uint16_t *units, size_t length,
                    size_t chunk, size_t limit, size_t *peak) {
  Source source = {units, length, chunk};
  TSInput input = {&source, read_chunk, TSInputEncodingUTF16LE, NULL};
  TSTree *tree = NULL;

  parse.limit = limit;
  parse.held = 0;
  parse.peak = 0;
  parse.used = 0;
  parse.capacity = 0;
  parse.slots = NULL;
  parse.running = 1;

  if (setjmp(parse.stop) == 0) {
    TSParser *parser = ts_parser_new();
    if (!ts_parser_set_language(parser, language)) {
      fputs("the grammar is not of a version tree-sitter reads\n", stderr);
      abort();
    }
    tree = ts_parser_parse(parser, NULL, input);
    ts_parser_delete(parser);
  } else {
    tree = NULL;
    for (size_t i = 0; i < parse.capacity; i++) {
      if (parse.slots[i].block) {
        live_blocks--;
        free(parse.slots[i].block);
      }
    }
  }

  parse.running = 0;
  free(parse.slots);
  parse.slots = NULL;
  parse.capacity = 0;
  *peak = parse.peak;
  return tree;
}
