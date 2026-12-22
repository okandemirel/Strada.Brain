//! `Array.prototype.sort`, step for step as V8 runs it.
//!
//! Vendored from `crates/js-compat/src/json.rs` of rust-anything (MIT, `jsre/LICENSE-MIT`),
//! renamed `sort_by`; the one change in behaviour is marked in `TimSort::sort`.

/// JS `Array.prototype.sort(compare)`, as V8 runs it: V8's TimSort, step for step, with a
/// comparator result of NaN read as 0. With a consistent comparator any stable sort agrees with JS;
/// with one that returns NaN or contradicts itself, this gives the order V8 gives, and never
/// panics.
pub fn sort_by<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> f64) {
    let n = items.len();
    if n < 2 {
        return;
    }
    let mut order: Vec<usize> = (0..n).collect();
    {
        let mut cmp = |a: usize, b: usize| {
            let v = compare(&items[a], &items[b]);
            if v.is_nan() { 0.0 } else { v }
        };
        TimSort {
            cmp: &mut cmp,
            min_gallop: MIN_GALLOP,
            runs: Vec::new(),
        }
        .sort(&mut order);
    }
    let mut placed = vec![false; n];
    for start in 0..n {
        if placed[start] {
            continue;
        }
        let mut i = start;
        loop {
            placed[i] = true;
            let j = order[i];
            if j == start {
                break;
            }
            items.swap(i, j);
            i = j;
        }
    }
}

const MIN_GALLOP: usize = 7;

enum MergeEnd {
    Done,
    CopyLast,
}

struct TimSort<'a> {
    cmp: &'a mut dyn FnMut(usize, usize) -> f64,
    min_gallop: usize,
    runs: Vec<(usize, usize)>,
}

impl TimSort<'_> {
    fn lt(&mut self, a: usize, b: usize) -> bool {
        (self.cmp)(a, b) < 0.0
    }

    fn sort(&mut self, a: &mut [usize]) {
        let n = a.len();
        // V8 14.6 (Node 26) insertion-sorts an array under eight long without looking for runs;
        // this is the one change to the vendored code.
        if n < 8 {
            self.binary_insertion(a, 0, 0, n);
            return;
        }
        let min_run = {
            let (mut n, mut r) = (n, 0);
            while n >= 64 {
                r |= n & 1;
                n >>= 1;
            }
            n + r
        };
        let (mut low, mut remaining) = (0, n);
        while remaining != 0 {
            let mut run = self.count_run(a, low, low + remaining);
            if run < min_run {
                let forced = min_run.min(remaining);
                self.binary_insertion(a, low, low + run, low + forced);
                run = forced;
            }
            self.runs.push((low, run));
            self.merge_collapse(a);
            low += run;
            remaining -= run;
        }
        while self.runs.len() > 1 {
            let mut i = self.runs.len() - 2;
            if i > 0 && self.runs[i - 1].1 < self.runs[i + 1].1 {
                i -= 1;
            }
            self.merge_at(a, i);
        }
    }

    fn count_run(&mut self, a: &mut [usize], first: usize, high: usize) -> usize {
        let low = first + 1;
        if low == high {
            return 1;
        }
        let mut run = 2;
        let descending = self.lt(a[low], a[low - 1]);
        let mut previous = a[low];
        for &current in &a[low + 1..high] {
            let less = self.lt(current, previous);
            if descending != less {
                break;
            }
            previous = current;
            run += 1;
        }
        if descending {
            a[first..first + run].reverse();
        }
        run
    }

    fn binary_insertion(&mut self, a: &mut [usize], low: usize, start: usize, high: usize) {
        let start = if low == start { start + 1 } else { start };
        for at in start..high {
            let pivot = a[at];
            let (mut left, mut right) = (low, at);
            while left < right {
                let mid = left + ((right - left) >> 1);
                if self.lt(pivot, a[mid]) {
                    right = mid;
                } else {
                    left = mid + 1;
                }
            }
            a.copy_within(left..at, left + 1);
            a[left] = pivot;
        }
    }

    fn invariant(&self, n: usize) -> bool {
        n < 2 || self.runs[n - 2].1 > self.runs[n - 1].1 + self.runs[n].1
    }

    fn merge_collapse(&mut self, a: &mut [usize]) {
        while self.runs.len() > 1 {
            let mut n = self.runs.len() - 2;
            if !self.invariant(n + 1) || !self.invariant(n) {
                if self.runs[n - 1].1 < self.runs[n + 1].1 {
                    n -= 1;
                }
                self.merge_at(a, n);
            } else if self.runs[n].1 <= self.runs[n + 1].1 {
                self.merge_at(a, n);
            } else {
                break;
            }
        }
    }

    fn merge_at(&mut self, a: &mut [usize], i: usize) {
        let (base_a, len_a) = self.runs[i];
        let (base_b, len_b) = self.runs[i + 1];
        self.runs[i].1 = len_a + len_b;
        self.runs.remove(i + 1);
        let k = self.gallop_right(a, a[base_b], base_a, len_a, 0);
        let (base_a, len_a) = (base_a + k, len_a - k);
        if len_a == 0 {
            return;
        }
        let len_b = self.gallop_left(a, a[base_a + len_a - 1], base_b, len_b, len_b - 1);
        if len_b == 0 {
            return;
        }
        if len_a <= len_b {
            self.merge_low(a, base_a, len_a, base_b, len_b);
        } else {
            self.merge_high(a, base_a, len_a, base_b, len_b);
        }
    }

    fn gallop_left(
        &mut self,
        array: &[usize],
        key: usize,
        base: usize,
        length: usize,
        hint: usize,
    ) -> usize {
        let (mut last, mut offset) = (0, 1);
        let (mut lo, mut hi);
        if self.lt(array[base + hint], key) {
            let max = length - hint;
            while offset < max {
                if !self.lt(array[base + hint + offset], key) {
                    break;
                }
                last = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max);
            lo = last + hint + 1;
            hi = offset + hint;
        } else {
            let max = hint + 1;
            while offset < max {
                if self.lt(array[base + hint - offset], key) {
                    break;
                }
                last = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max);
            lo = hint + 1 - offset;
            hi = hint - last;
        }
        while lo < hi {
            let m = lo + ((hi - lo) >> 1);
            if self.lt(array[base + m], key) {
                lo = m + 1;
            } else {
                hi = m;
            }
        }
        hi
    }

    fn gallop_right(
        &mut self,
        array: &[usize],
        key: usize,
        base: usize,
        length: usize,
        hint: usize,
    ) -> usize {
        let (mut last, mut offset) = (0, 1);
        let (mut lo, mut hi);
        if self.lt(key, array[base + hint]) {
            let max = hint + 1;
            while offset < max {
                if !self.lt(key, array[base + hint - offset]) {
                    break;
                }
                last = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max);
            lo = hint + 1 - offset;
            hi = hint - last;
        } else {
            let max = length - hint;
            while offset < max {
                if self.lt(key, array[base + hint + offset]) {
                    break;
                }
                last = offset;
                offset = (offset << 1) + 1;
            }
            offset = offset.min(max);
            lo = last + hint + 1;
            hi = offset + hint;
        }
        while lo < hi {
            let m = lo + ((hi - lo) >> 1);
            if self.lt(key, array[base + m]) {
                hi = m;
            } else {
                lo = m + 1;
            }
        }
        hi
    }

    fn merge_low(
        &mut self,
        a: &mut [usize],
        base_a: usize,
        len_a: usize,
        base_b: usize,
        len_b: usize,
    ) {
        let tmp: Vec<usize> = a[base_a..base_a + len_a].to_vec();
        let (mut len_a, mut len_b) = (len_a, len_b);
        let (mut dest, mut ct, mut cb) = (base_a, 0, base_b);
        a[dest] = a[cb];
        dest += 1;
        cb += 1;
        len_b -= 1;
        let end = 'merge: {
            if len_b == 0 {
                break 'merge MergeEnd::Done;
            }
            if len_a == 1 {
                break 'merge MergeEnd::CopyLast;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                loop {
                    if self.lt(a[cb], tmp[ct]) {
                        a[dest] = a[cb];
                        dest += 1;
                        cb += 1;
                        wins_b += 1;
                        len_b -= 1;
                        wins_a = 0;
                        if len_b == 0 {
                            break 'merge MergeEnd::Done;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    } else {
                        a[dest] = tmp[ct];
                        dest += 1;
                        ct += 1;
                        wins_a += 1;
                        len_a -= 1;
                        wins_b = 0;
                        if len_a == 1 {
                            break 'merge MergeEnd::CopyLast;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                let mut first = true;
                while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                    first = false;
                    min_gallop = min_gallop.saturating_sub(1).max(1);
                    self.min_gallop = min_gallop;
                    wins_a = self.gallop_right(&tmp, a[cb], ct, len_a, 0);
                    if wins_a > 0 {
                        a[dest..dest + wins_a].copy_from_slice(&tmp[ct..ct + wins_a]);
                        dest += wins_a;
                        ct += wins_a;
                        len_a -= wins_a;
                        if len_a == 1 {
                            break 'merge MergeEnd::CopyLast;
                        }
                        if len_a == 0 {
                            break 'merge MergeEnd::Done;
                        }
                    }
                    a[dest] = a[cb];
                    dest += 1;
                    cb += 1;
                    len_b -= 1;
                    if len_b == 0 {
                        break 'merge MergeEnd::Done;
                    }
                    wins_b = self.gallop_left(a, tmp[ct], cb, len_b, 0);
                    if wins_b > 0 {
                        a.copy_within(cb..cb + wins_b, dest);
                        dest += wins_b;
                        cb += wins_b;
                        len_b -= wins_b;
                        if len_b == 0 {
                            break 'merge MergeEnd::Done;
                        }
                    }
                    a[dest] = tmp[ct];
                    dest += 1;
                    ct += 1;
                    len_a -= 1;
                    if len_a == 1 {
                        break 'merge MergeEnd::CopyLast;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            MergeEnd::Done => a[dest..dest + len_a].copy_from_slice(&tmp[ct..ct + len_a]),
            MergeEnd::CopyLast => {
                a.copy_within(cb..cb + len_b, dest);
                a[dest + len_b] = tmp[ct];
            }
        }
    }

    fn merge_high(
        &mut self,
        a: &mut [usize],
        base_a: usize,
        len_a: usize,
        base_b: usize,
        len_b: usize,
    ) {
        let tmp: Vec<usize> = a[base_b..base_b + len_b].to_vec();
        let (mut len_a, mut len_b) = (len_a, len_b);
        let at = |i: isize| usize::try_from(i).unwrap_or(0);
        let mut dest = isize::try_from(base_b + len_b).unwrap_or(isize::MAX) - 1;
        let mut ct = isize::try_from(len_b).unwrap_or(isize::MAX) - 1;
        let mut ca = isize::try_from(base_a + len_a).unwrap_or(isize::MAX) - 1;
        let step = |n: usize| isize::try_from(n).unwrap_or(isize::MAX);
        a[at(dest)] = a[at(ca)];
        dest -= 1;
        ca -= 1;
        len_a -= 1;
        let end = 'merge: {
            if len_a == 0 {
                break 'merge MergeEnd::Done;
            }
            if len_b == 1 {
                break 'merge MergeEnd::CopyLast;
            }
            let mut min_gallop = self.min_gallop;
            loop {
                let (mut wins_a, mut wins_b) = (0, 0);
                loop {
                    if self.lt(tmp[at(ct)], a[at(ca)]) {
                        a[at(dest)] = a[at(ca)];
                        dest -= 1;
                        ca -= 1;
                        wins_a += 1;
                        len_a -= 1;
                        wins_b = 0;
                        if len_a == 0 {
                            break 'merge MergeEnd::Done;
                        }
                        if wins_a >= min_gallop {
                            break;
                        }
                    } else {
                        a[at(dest)] = tmp[at(ct)];
                        dest -= 1;
                        ct -= 1;
                        wins_b += 1;
                        len_b -= 1;
                        wins_a = 0;
                        if len_b == 1 {
                            break 'merge MergeEnd::CopyLast;
                        }
                        if wins_b >= min_gallop {
                            break;
                        }
                    }
                }
                min_gallop += 1;
                let mut first = true;
                while wins_a >= MIN_GALLOP || wins_b >= MIN_GALLOP || first {
                    first = false;
                    min_gallop = min_gallop.saturating_sub(1).max(1);
                    self.min_gallop = min_gallop;
                    let k = self.gallop_right(a, tmp[at(ct)], base_a, len_a, len_a - 1);
                    wins_a = len_a - k;
                    if wins_a > 0 {
                        dest -= step(wins_a);
                        ca -= step(wins_a);
                        a.copy_within(at(ca + 1)..at(ca + 1) + wins_a, at(dest + 1));
                        len_a -= wins_a;
                        if len_a == 0 {
                            break 'merge MergeEnd::Done;
                        }
                    }
                    a[at(dest)] = tmp[at(ct)];
                    dest -= 1;
                    ct -= 1;
                    len_b -= 1;
                    if len_b == 1 {
                        break 'merge MergeEnd::CopyLast;
                    }
                    let k = self.gallop_left(&tmp, a[at(ca)], 0, len_b, len_b - 1);
                    wins_b = len_b - k;
                    if wins_b > 0 {
                        dest -= step(wins_b);
                        ct -= step(wins_b);
                        let (to, from) = (at(dest + 1), at(ct + 1));
                        a[to..to + wins_b].copy_from_slice(&tmp[from..from + wins_b]);
                        len_b -= wins_b;
                        if len_b == 1 {
                            break 'merge MergeEnd::CopyLast;
                        }
                        if len_b == 0 {
                            break 'merge MergeEnd::Done;
                        }
                    }
                    a[at(dest)] = a[at(ca)];
                    dest -= 1;
                    ca -= 1;
                    len_a -= 1;
                    if len_a == 0 {
                        break 'merge MergeEnd::Done;
                    }
                }
                min_gallop += 1;
                self.min_gallop = min_gallop;
            }
        };
        match end {
            MergeEnd::Done => {
                if len_b > 0 {
                    let to = at(dest - (step(len_b) - 1));
                    a[to..to + len_b].copy_from_slice(&tmp[..len_b]);
                }
            }
            MergeEnd::CopyLast => {
                dest -= step(len_a);
                ca -= step(len_a);
                a.copy_within(at(ca + 1)..at(ca + 1) + len_a, at(dest + 1));
                a[at(dest)] = tmp[at(ct)];
            }
        }
    }
}
