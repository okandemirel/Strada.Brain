//! `deflateSync(data, { level: 9 })` of Node 26, byte for byte. Node bundles zlib with a match
//! finder that hashes four bytes where stock zlib rolls a hash over three, so no crate gives the
//! same stream. This is level 9 of that code (lazy matching and the block coder) with window 15
//! and memory level 8. zlib is by Jean-loup Gailly and Mark Adler; the hash is Chromium's.

const W_SIZE: usize = 1 << 15;
const W_MASK: usize = W_SIZE - 1;
const HASH_SIZE: usize = 1 << 15;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const MIN_LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
const MAX_DIST: usize = W_SIZE - MIN_LOOKAHEAD;
const TOO_FAR: usize = 4096;
const GOOD_LENGTH: usize = 32;
const MAX_LAZY: usize = 258;
const NICE_LENGTH: usize = 258;
const MAX_CHAIN: usize = 4096;
/// Symbols a block holds before it is written.
const BLOCK_SYMBOLS: usize = (1 << 14) - 1;

const LITERALS: usize = 256;
const END_BLOCK: usize = 256;
const L_CODES: usize = LITERALS + 1 + 29;
const D_CODES: usize = 30;
const BL_CODES: usize = 19;
const HEAP_SIZE: usize = 2 * L_CODES + 1;
const MAX_BITS: usize = 15;
const MAX_BL_BITS: usize = 7;

const EXTRA_L: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const EXTRA_D: [u8; D_CODES] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const EXTRA_BL: [u8; BL_CODES] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];
const BL_ORDER: [usize; BL_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// One node of a Huffman tree: how often, the code and its length, and the parent.
#[derive(Clone, Copy, Default)]
struct Node {
    freq: u16,
    code: u16,
    len: u16,
    dad: u16,
}

/// The fixed tables of the format.
struct Tables {
    lcodes: Vec<Node>,
    dcodes: Vec<Node>,
    length_code: [u8; 256],
    base_length: [usize; 29],
    dist_code: [u8; 512],
    base_dist: [usize; D_CODES],
}

fn gen_codes(tree: &mut [Node], max_code: usize, bl_count: &[u16; MAX_BITS + 1]) {
    let mut next_code = [0_u16; MAX_BITS + 1];
    let mut code = 0_u32;
    for bits in 1..=MAX_BITS {
        code = (code + u32::from(bl_count[bits - 1])) << 1;
        next_code[bits] = code as u16;
    }
    for node in tree.iter_mut().take(max_code + 1) {
        let len = usize::from(node.len);
        if len == 0 {
            continue;
        }
        node.code = next_code[len].reverse_bits() >> (16 - len);
        next_code[len] = next_code[len].wrapping_add(1);
    }
}

impl Tables {
    fn new() -> Tables {
        let mut t = Tables {
            lcodes: vec![Node::default(); L_CODES + 2],
            dcodes: vec![Node::default(); D_CODES],
            length_code: [0; 256],
            base_length: [0; 29],
            dist_code: [0; 512],
            base_dist: [0; D_CODES],
        };
        let mut length = 0;
        for code in 0..28 {
            t.base_length[code] = length;
            for _ in 0..(1 << EXTRA_L[code]) {
                t.length_code[length] = code as u8;
                length += 1;
            }
        }
        // Length 258 has a code of its own.
        t.length_code[length - 1] = 28;
        let mut dist = 0;
        for code in 0..16 {
            t.base_dist[code] = dist;
            for _ in 0..(1 << EXTRA_D[code]) {
                t.dist_code[dist] = code as u8;
                dist += 1;
            }
        }
        dist >>= 7;
        for code in 16..D_CODES {
            t.base_dist[code] = dist << 7;
            for _ in 0..(1 << (EXTRA_D[code] - 7)) {
                t.dist_code[256 + dist] = code as u8;
                dist += 1;
            }
        }
        let mut bl_count = [0_u16; MAX_BITS + 1];
        for (n, node) in t.lcodes.iter_mut().enumerate() {
            node.len = match n {
                0..=143 | 280.. => 8,
                144..=255 => 9,
                _ => 7,
            };
            bl_count[usize::from(node.len)] += 1;
        }
        gen_codes(&mut t.lcodes, L_CODES + 1, &bl_count);
        for (n, node) in t.dcodes.iter_mut().enumerate() {
            node.len = 5;
            node.code = (n as u16).reverse_bits() >> 11;
        }
        t
    }

    fn d_code(&self, dist: usize) -> usize {
        usize::from(if dist < 256 {
            self.dist_code[dist]
        } else {
            self.dist_code[256 + (dist >> 7)]
        })
    }
}

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    hold: u64,
    count: u32,
}

impl Bits {
    fn send(&mut self, value: usize, length: u32) {
        self.hold |= (value as u64) << self.count;
        self.count += length;
        while self.count >= 8 {
            self.out.push(self.hold as u8);
            self.hold >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, node: Node) {
        self.send(usize::from(node.code), u32::from(node.len));
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.out.push(self.hold as u8);
        }
        self.hold = 0;
        self.count = 0;
    }
}

/// What the block coder keeps while it builds one tree.
struct Heap {
    heap: [usize; HEAP_SIZE],
    len: usize,
    max: usize,
    depth: [u8; HEAP_SIZE],
    bl_count: [u16; MAX_BITS + 1],
    opt_len: u64,
    static_len: u64,
}

impl Heap {
    fn smaller(&self, tree: &[Node], n: usize, m: usize) -> bool {
        tree[n].freq < tree[m].freq
            || (tree[n].freq == tree[m].freq && self.depth[n] <= self.depth[m])
    }

    fn down(&mut self, tree: &[Node], mut k: usize) {
        let v = self.heap[k];
        let mut j = k << 1;
        while j <= self.len {
            if j < self.len && self.smaller(tree, self.heap[j + 1], self.heap[j]) {
                j += 1;
            }
            if self.smaller(tree, v, self.heap[j]) {
                break;
            }
            self.heap[k] = self.heap[j];
            k = j;
            j <<= 1;
        }
        self.heap[k] = v;
    }

    fn bit_lengths(
        &mut self,
        tree: &mut [Node],
        max_code: usize,
        fixed: Option<&[Node]>,
        extra: &[u8],
        base: usize,
        max_length: usize,
    ) {
        self.bl_count = [0; MAX_BITS + 1];
        tree[self.heap[self.max]].len = 0;
        let mut overflow = 0_i32;
        for h in self.max + 1..HEAP_SIZE {
            let n = self.heap[h];
            let mut bits = usize::from(tree[usize::from(tree[n].dad)].len) + 1;
            if bits > max_length {
                bits = max_length;
                overflow += 1;
            }
            tree[n].len = bits as u16;
            if n > max_code {
                continue;
            }
            self.bl_count[bits] += 1;
            let xbits = if n >= base {
                u64::from(extra[n - base])
            } else {
                0
            };
            let f = u64::from(tree[n].freq);
            self.opt_len = self.opt_len.wrapping_add(f * (bits as u64 + xbits));
            if let Some(fixed) = fixed {
                self.static_len = self
                    .static_len
                    .wrapping_add(f * (u64::from(fixed[n].len) + xbits));
            }
        }
        if overflow == 0 {
            return;
        }
        while overflow > 0 {
            let mut bits = max_length - 1;
            while self.bl_count[bits] == 0 {
                bits -= 1;
            }
            self.bl_count[bits] -= 1;
            self.bl_count[bits + 1] += 2;
            self.bl_count[max_length] -= 1;
            overflow -= 2;
        }
        let mut h = HEAP_SIZE;
        for bits in (1..=max_length).rev() {
            let mut n = self.bl_count[bits];
            while n != 0 {
                h -= 1;
                let m = self.heap[h];
                if m > max_code {
                    continue;
                }
                if usize::from(tree[m].len) != bits {
                    let change = (bits as u64).wrapping_sub(u64::from(tree[m].len));
                    self.opt_len = self
                        .opt_len
                        .wrapping_add(change.wrapping_mul(u64::from(tree[m].freq)));
                    tree[m].len = bits as u16;
                }
                n -= 1;
            }
        }
    }

    /// Builds the codes of one tree from its frequencies; returns its largest used code.
    fn build(
        &mut self,
        tree: &mut [Node],
        fixed: Option<&[Node]>,
        elems: usize,
        extra: &[u8],
        base: usize,
        max_length: usize,
    ) -> usize {
        let mut max_code: Option<usize> = None;
        self.len = 0;
        self.max = HEAP_SIZE;
        for n in 0..elems {
            if tree[n].freq != 0 {
                self.len += 1;
                self.heap[self.len] = n;
                max_code = Some(n);
                self.depth[n] = 0;
            } else {
                tree[n].len = 0;
            }
        }
        while self.len < 2 {
            let node = match max_code {
                None => 0,
                Some(c) if c < 2 => c + 1,
                Some(_) => 0,
            };
            if max_code.is_none_or(|c| c < 2) {
                max_code = Some(node);
            }
            self.len += 1;
            self.heap[self.len] = node;
            tree[node].freq = 1;
            self.depth[node] = 0;
            self.opt_len = self.opt_len.wrapping_sub(1);
            if let Some(fixed) = fixed {
                self.static_len = self.static_len.wrapping_sub(u64::from(fixed[node].len));
            }
        }
        let max_code = max_code.unwrap_or(0);
        for n in (1..=self.len / 2).rev() {
            self.down(tree, n);
        }
        let mut node = elems;
        loop {
            let n = self.heap[1];
            self.heap[1] = self.heap[self.len];
            self.len -= 1;
            self.down(tree, 1);
            let m = self.heap[1];
            self.max -= 1;
            self.heap[self.max] = n;
            self.max -= 1;
            self.heap[self.max] = m;
            tree[node].freq = tree[n].freq.wrapping_add(tree[m].freq);
            self.depth[node] = self.depth[n].max(self.depth[m]) + 1;
            tree[n].dad = node as u16;
            tree[m].dad = node as u16;
            self.heap[1] = node;
            node += 1;
            self.down(tree, 1);
            if self.len < 2 {
                break;
            }
        }
        self.max -= 1;
        self.heap[self.max] = self.heap[1];
        self.bit_lengths(tree, max_code, fixed, extra, base, max_length);
        gen_codes(tree, max_code, &self.bl_count);
        max_code
    }
}

/// The runs of code lengths in a tree, as (symbol, extra value, extra bits).
fn runs(tree: &[Node], max_code: usize) -> Vec<(usize, usize, u32)> {
    let mut out = Vec::new();
    let mut prev_len: Option<u16> = None;
    let mut next_len = tree[0].len;
    let mut count = 0_usize;
    let (mut max_count, mut min_count) = if next_len == 0 { (138, 3) } else { (7, 4) };
    for n in 0..=max_code {
        let cur = next_len;
        next_len = if n < max_code {
            tree[n + 1].len
        } else {
            0xffff
        };
        count += 1;
        if count < max_count && cur == next_len {
            continue;
        }
        if count < min_count {
            out.extend(std::iter::repeat_n((usize::from(cur), 0, 0), count));
        } else if cur != 0 {
            if Some(cur) != prev_len {
                out.push((usize::from(cur), 0, 0));
                count -= 1;
            }
            out.push((16, count - 3, 2));
        } else if count <= 10 {
            out.push((17, count - 3, 3));
        } else {
            out.push((18, count - 11, 7));
        }
        count = 0;
        prev_len = Some(cur);
        (max_count, min_count) = if next_len == 0 {
            (138, 3)
        } else if cur == next_len {
            (6, 3)
        } else {
            (7, 4)
        };
    }
    out
}

struct Coder {
    tables: Tables,
    bits: Bits,
    ltree: Vec<Node>,
    dtree: Vec<Node>,
    /// (distance, length - 3), or (0, literal).
    symbols: Vec<(u16, u8)>,
}

impl Coder {
    fn new() -> Coder {
        let mut coder = Coder {
            tables: Tables::new(),
            bits: Bits::default(),
            ltree: Vec::new(),
            dtree: Vec::new(),
            symbols: Vec::with_capacity(BLOCK_SYMBOLS),
        };
        coder.init_block();
        coder
    }

    fn init_block(&mut self) {
        self.ltree = vec![Node::default(); HEAP_SIZE];
        self.dtree = vec![Node::default(); 2 * D_CODES + 1];
        self.ltree[END_BLOCK].freq = 1;
        self.symbols.clear();
    }

    /// True when the block is full.
    fn literal(&mut self, byte: u8) -> bool {
        self.symbols.push((0, byte));
        self.ltree[usize::from(byte)].freq += 1;
        self.symbols.len() == BLOCK_SYMBOLS
    }

    fn matched(&mut self, dist: usize, len: usize) -> bool {
        let lc = len - MIN_MATCH;
        self.symbols.push((dist as u16, lc as u8));
        self.ltree[usize::from(self.tables.length_code[lc]) + LITERALS + 1].freq += 1;
        self.dtree[self.tables.d_code(dist - 1)].freq += 1;
        self.symbols.len() == BLOCK_SYMBOLS
    }

    fn compress(&mut self, ltree: &[Node], dtree: &[Node]) {
        for &(dist, lc) in &self.symbols {
            let lc = usize::from(lc);
            if dist == 0 {
                self.bits.code(ltree[lc]);
                continue;
            }
            let code = usize::from(self.tables.length_code[lc]);
            self.bits.code(ltree[code + LITERALS + 1]);
            let extra = u32::from(EXTRA_L[code]);
            if extra != 0 {
                self.bits.send(lc - self.tables.base_length[code], extra);
            }
            let dist = usize::from(dist) - 1;
            let code = self.tables.d_code(dist);
            self.bits.code(dtree[code]);
            let extra = u32::from(EXTRA_D[code]);
            if extra != 0 {
                self.bits.send(dist - self.tables.base_dist[code], extra);
            }
        }
        self.bits.code(ltree[END_BLOCK]);
    }

    /// Writes the block as whichever of stored, fixed and dynamic is shortest.
    fn flush_block(&mut self, raw: Option<&[u8]>, stored_len: usize, last: bool) {
        let mut heap = Heap {
            heap: [0; HEAP_SIZE],
            len: 0,
            max: 0,
            depth: [0; HEAP_SIZE],
            bl_count: [0; MAX_BITS + 1],
            opt_len: 0,
            static_len: 0,
        };
        let mut ltree = std::mem::take(&mut self.ltree);
        let mut dtree = std::mem::take(&mut self.dtree);
        let lmax = heap.build(
            &mut ltree,
            Some(&self.tables.lcodes),
            L_CODES,
            &EXTRA_L,
            LITERALS + 1,
            MAX_BITS,
        );
        let dmax = heap.build(
            &mut dtree,
            Some(&self.tables.dcodes),
            D_CODES,
            &EXTRA_D,
            0,
            MAX_BITS,
        );
        let lruns = runs(&ltree, lmax);
        let druns = runs(&dtree, dmax);
        let mut bltree = vec![Node::default(); 2 * BL_CODES + 1];
        for &(symbol, _, _) in lruns.iter().chain(&druns) {
            bltree[symbol].freq += 1;
        }
        heap.build(&mut bltree, None, BL_CODES, &EXTRA_BL, 0, MAX_BL_BITS);
        let mut max_blindex = BL_CODES - 1;
        while max_blindex >= 3 && bltree[BL_ORDER[max_blindex]].len == 0 {
            max_blindex -= 1;
        }
        heap.opt_len = heap
            .opt_len
            .wrapping_add(3 * (max_blindex as u64 + 1) + 5 + 5 + 4);
        let mut opt_bytes = heap.opt_len.wrapping_add(3 + 7) >> 3;
        let static_bytes = heap.static_len.wrapping_add(3 + 7) >> 3;
        if static_bytes <= opt_bytes {
            opt_bytes = static_bytes;
        }
        let last_bit = usize::from(last);
        match raw {
            Some(raw) if stored_len as u64 + 4 <= opt_bytes => {
                self.bits.send(last_bit, 3);
                self.bits.align();
                self.bits
                    .out
                    .extend_from_slice(&(stored_len as u16).to_le_bytes());
                self.bits
                    .out
                    .extend_from_slice(&(!(stored_len as u16)).to_le_bytes());
                self.bits.out.extend_from_slice(raw);
            }
            _ if static_bytes == opt_bytes => {
                self.bits.send(2 + last_bit, 3);
                let lcodes = std::mem::take(&mut self.tables.lcodes);
                let dcodes = std::mem::take(&mut self.tables.dcodes);
                self.compress(&lcodes, &dcodes);
                self.tables.lcodes = lcodes;
                self.tables.dcodes = dcodes;
            }
            _ => {
                self.bits.send(4 + last_bit, 3);
                self.bits.send(lmax + 1 - 257, 5);
                self.bits.send(dmax, 5);
                self.bits.send(max_blindex + 1 - 4, 4);
                for &code in BL_ORDER.iter().take(max_blindex + 1) {
                    self.bits.send(usize::from(bltree[code].len), 3);
                }
                for &(symbol, value, extra) in lruns.iter().chain(&druns) {
                    self.bits.code(bltree[symbol]);
                    if extra != 0 {
                        self.bits.send(value, extra);
                    }
                }
                self.compress(&ltree, &dtree);
            }
        }
        self.init_block();
        if last {
            self.bits.align();
        }
    }
}

struct Deflate<'a> {
    input: &'a [u8],
    taken: usize,
    window: Vec<u8>,
    prev: Vec<u16>,
    head: Vec<u16>,
    strstart: usize,
    lookahead: usize,
    /// Start of the block in the window; negative once it slid out.
    block_start: i64,
    /// Positions behind `strstart` not yet in the hash table.
    insert: usize,
    match_start: usize,
    prev_length: usize,
    coder: Coder,
}

impl Deflate<'_> {
    fn insert_string(&mut self, at: usize) -> usize {
        let mut four = [0; 4];
        four.copy_from_slice(&self.window[at..at + 4]);
        let value = u32::from_le_bytes(four);
        let hash = (value.wrapping_mul(66521).wrapping_add(66521) >> 16) as usize;
        let slot = hash & (HASH_SIZE - 1);
        let found = self.head[slot];
        self.prev[at & W_MASK] = found;
        self.head[slot] = at as u16;
        usize::from(found)
    }

    fn fill_window(&mut self) {
        loop {
            let mut more = 2 * W_SIZE - self.lookahead - self.strstart;
            if self.strstart >= W_SIZE + MAX_DIST {
                self.window.copy_within(W_SIZE..2 * W_SIZE - more, 0);
                self.match_start = self.match_start.wrapping_sub(W_SIZE);
                self.strstart -= W_SIZE;
                self.block_start -= W_SIZE as i64;
                self.insert = self.insert.min(self.strstart);
                for slot in self.head.iter_mut().chain(self.prev.iter_mut()) {
                    *slot = slot.saturating_sub(W_SIZE as u16);
                }
                more += W_SIZE;
            }
            let rest = self.input.len() - self.taken;
            if rest == 0 {
                break;
            }
            let n = rest.min(more);
            let to = self.strstart + self.lookahead;
            self.window[to..to + n].copy_from_slice(&self.input[self.taken..self.taken + n]);
            self.taken += n;
            self.lookahead += n;
            if self.lookahead + self.insert > MIN_MATCH {
                let mut at = self.strstart - self.insert;
                while self.insert > 0 {
                    self.insert_string(at);
                    at += 1;
                    self.insert -= 1;
                    if self.lookahead + self.insert <= MIN_MATCH {
                        break;
                    }
                }
            }
            if self.lookahead >= MIN_LOOKAHEAD || self.taken == self.input.len() {
                break;
            }
        }
    }

    fn longest_match(&mut self, mut cur: usize) -> usize {
        let mut chain = MAX_CHAIN;
        let scan = self.strstart;
        let mut best = self.prev_length;
        let limit = scan.saturating_sub(MAX_DIST);
        if self.prev_length >= GOOD_LENGTH {
            chain >>= 2;
        }
        let nice = NICE_LENGTH.min(self.lookahead);
        let w = &self.window;
        loop {
            if w[cur + best - 1..=cur + best] == w[scan + best - 1..=scan + best]
                && w[cur..cur + 2] == w[scan..scan + 2]
            {
                let len = 2 + w[scan + 2..scan + MAX_MATCH]
                    .iter()
                    .zip(&w[cur + 2..cur + MAX_MATCH])
                    .take_while(|(a, b)| a == b)
                    .count();
                if len > best {
                    self.match_start = cur;
                    best = len;
                    if len >= nice {
                        break;
                    }
                }
            }
            cur = usize::from(self.prev[cur & W_MASK]);
            if cur <= limit {
                break;
            }
            chain -= 1;
            if chain == 0 {
                break;
            }
        }
        best.min(self.lookahead)
    }

    fn flush(&mut self, last: bool) {
        let stored_len = (self.strstart as i64 - self.block_start) as usize;
        let raw = usize::try_from(self.block_start)
            .ok()
            .map(|from| &self.window[from..from + stored_len]);
        self.coder.flush_block(raw, stored_len, last);
        self.block_start = self.strstart as i64;
    }

    fn run(&mut self) {
        let mut match_length = MIN_MATCH - 1;
        let mut available = false;
        loop {
            if self.lookahead < MIN_LOOKAHEAD {
                self.fill_window();
                if self.lookahead == 0 {
                    break;
                }
            }
            let mut head = 0;
            if self.lookahead >= MIN_MATCH {
                head = self.insert_string(self.strstart);
            }
            self.prev_length = match_length;
            let prev_match = self.match_start;
            match_length = MIN_MATCH - 1;
            if head != 0 && self.prev_length < MAX_LAZY && self.strstart - head <= MAX_DIST {
                match_length = self.longest_match(head);
                if match_length == MIN_MATCH && self.strstart - self.match_start > TOO_FAR {
                    match_length = MIN_MATCH - 1;
                }
            }
            if self.prev_length >= MIN_MATCH && match_length <= self.prev_length {
                let max_insert = self.strstart + self.lookahead - MIN_MATCH;
                let full = self
                    .coder
                    .matched(self.strstart - 1 - prev_match, self.prev_length);
                self.lookahead -= self.prev_length - 1;
                for _ in 0..self.prev_length - 2 {
                    self.strstart += 1;
                    if self.strstart <= max_insert {
                        self.insert_string(self.strstart);
                    }
                }
                available = false;
                match_length = MIN_MATCH - 1;
                self.strstart += 1;
                if full {
                    self.flush(false);
                }
            } else if available {
                if self.coder.literal(self.window[self.strstart - 1]) {
                    self.flush(false);
                }
                self.strstart += 1;
                self.lookahead -= 1;
            } else {
                available = true;
                self.strstart += 1;
                self.lookahead -= 1;
            }
        }
        if available {
            self.coder.literal(self.window[self.strstart - 1]);
        }
        self.flush(true);
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1_u32, 0_u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

/// The zlib stream of `data`.
pub(crate) fn deflate_level_9(data: &[u8]) -> Vec<u8> {
    let mut deflate = Deflate {
        input: data,
        taken: 0,
        // Room past the window for the four bytes the hash reads.
        window: vec![0; 2 * W_SIZE + 8],
        prev: vec![0; W_SIZE],
        head: vec![0; HASH_SIZE],
        strstart: 0,
        lookahead: 0,
        block_start: 0,
        insert: 0,
        match_start: 0,
        prev_length: MIN_MATCH - 1,
        coder: Coder::new(),
    };
    deflate.coder.bits.out.extend_from_slice(&[0x78, 0xda]);
    deflate.run();
    let mut out = deflate.coder.bits.out;
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}
