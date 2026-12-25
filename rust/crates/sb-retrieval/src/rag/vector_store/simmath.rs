//! `VectorOps`: cosine similarity over float32 vectors and the choice of the best `k`.

/// Sums in the order of the original's unrolled loop. A place `b` does not have is NaN.
fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    let at = |v: &[f32], i: usize| v.get(i).map_or(f64::NAN, |&x| f64::from(x));
    let len = a.len();
    let blocks = len - len % 4;
    let (mut dot, mut norm_a, mut norm_b) = (0.0_f64, 0.0_f64, 0.0_f64);

    let mut i = 0;
    while i < blocks {
        let (a0, a1, a2, a3) = (at(a, i), at(a, i + 1), at(a, i + 2), at(a, i + 3));
        let (b0, b1, b2, b3) = (at(b, i), at(b, i + 1), at(b, i + 2), at(b, i + 3));
        dot += a0 * b0 + a1 * b1 + a2 * b2 + a3 * b3;
        norm_a += a0 * a0 + a1 * a1 + a2 * a2 + a3 * a3;
        norm_b += b0 * b0 + b1 * b1 + b2 * b2 + b3 * b3;
        i += 4;
    }
    for i in blocks..len {
        let (x, y) = (at(a, i), at(b, i));
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }

    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a.sqrt() * norm_b.sqrt())
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Scored {
    pub idx: usize,
    pub score: f64,
}

/// The `top_k` most similar of `vectors`, best first.
pub(super) fn batch_cosine_similarity<'a>(
    query: &[f32],
    vectors: impl Iterator<Item = &'a [f32]>,
    top_k: f64,
) -> Vec<Scored> {
    let scores: Vec<Scored> = vectors
        .enumerate()
        .map(|(idx, v)| Scored {
            idx,
            score: cosine_similarity(query, v),
        })
        .collect();
    partial_sort(scores, top_k)
}

fn best_first(items: &mut [Scored]) {
    sb_js::sort_by(items, |a, b| b.score - a.score);
}

fn partial_sort(mut scores: Vec<Scored>, k: f64) -> Vec<Scored> {
    // Asked for all of them, the caller still expects them best first.
    if k >= scores.len() as f64 {
        best_first(&mut scores);
        return scores;
    }
    if k <= 50.0 {
        return heap_select(&scores, k);
    }
    best_first(&mut scores);
    // `slice(0, k)` cuts the fraction off, and NaN is 0.
    scores.truncate(k as usize);
    scores
}

/// A min-heap of the `k` best seen; which of two equal scores stays is its doing.
fn heap_select(items: &[Scored], k: f64) -> Vec<Scored> {
    let mut heap: Vec<Scored> = Vec::new();
    for &item in items {
        if (heap.len() as f64) < k {
            heap.push(item);
            let last = heap.len() - 1;
            heapify_up(&mut heap, last);
        } else if heap.first().is_some_and(|top| item.score > top.score) {
            if let Some(top) = heap.first_mut() {
                *top = item;
            }
            heapify_down(&mut heap, k);
        }
    }
    best_first(&mut heap);
    heap
}

fn heapify_up(heap: &mut [Scored], mut i: usize) {
    while i > 0 {
        let parent = (i - 1) / 2;
        let (Some(p), Some(c)) = (heap.get(parent), heap.get(i)) else {
            break;
        };
        if p.score <= c.score {
            break;
        }
        heap.swap(parent, i);
        i = parent;
    }
}

/// From the top; `k` is the size the original passes, which the heap has reached.
fn heapify_down(heap: &mut [Scored], k: f64) {
    let mut i = 0_usize;
    loop {
        let mut smallest = i;
        let left = 2 * i + 1;
        let right = 2 * i + 2;
        let score = |at: usize| heap.get(at).map(|item| item.score);
        if (left as f64) < k && score(left).zip(score(i)).is_some_and(|(l, c)| l < c) {
            smallest = left;
        }
        if (right as f64) < k
            && score(right)
                .zip(score(smallest))
                .is_some_and(|(r, s)| r < s)
        {
            smallest = right;
        }
        if smallest == i {
            break;
        }
        heap.swap(i, smallest);
        i = smallest;
    }
}
