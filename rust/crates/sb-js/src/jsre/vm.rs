//! The backtracking matcher. All state lives on the heap or in fixed-size
//! local arrays: a register file and a stack of frames that hold both choice
//! points and the old values of registers written since (an undo log), so
//! that backtracking restores captures, loop counters and positions exactly.
//!
//! Before any of that is set up, a search looks for where a match can start
//! (only position 0 for a pattern anchored with `^`, only positions that
//! hold one of the units a match can begin with, none where fewer units are
//! left than any match needs), and a program without choices (a straight
//! run of units, fixed repeats and assertions) is checked without the
//! backtracking machine at all. A program whose choices the next unit
//! decides ([`Program::one_pass`]) runs in one pass, without frames. The
//! registers of a small program live on the Rust stack, and the frame stack
//! is only taken (from a per-thread spare) when the first frame is pushed,
//! so a match that never has to go back allocates nothing but its result.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::compiler::{
    CharSet, Guard, Inst, NO_GUARD, NO_REG, ONE_PASS_REGS, Program, Step, UNSET, Unit,
};
use super::parser::{Assertion, INFINITY};
use super::unicode::{
    canonicalize, fold, is_line_terminator, is_word_char, is_word_char_unicode_icase,
};

/// The most frames the backtracking stack may hold, 16 bytes each. V8 throws
/// "RangeError: Maximum call stack size exceeded" when its backtracking stack
/// (64 MB of 4-byte entries) runs out. What a pass of a loop costs there
/// follows V8's own analysis of the pattern (0, 2 or 5 entries for the literals
/// measured) and not the frames pushed here, so on inputs of millions of units
/// some patterns give up here earlier than in Node, and others later or never.
/// `tests/regex_depth.rs` lists what was measured.
// Changed for sb-js: upstream has `1 << 22`.
pub(super) const STACK_LIMIT: usize = 1 << 23;

/// The longest input the matcher accepts (positions are 32-bit).
pub(super) const MAX_INPUT: usize = (u32::MAX - 1) as usize;

/// Programs with at most this many registers keep them on the Rust stack
/// (every [`Program::one_pass`] program does).
const LOCAL_REGS: usize = ONE_PASS_REGS as usize;

/// Buffers larger than this (in elements) are not kept for the next match.
const KEEP: usize = 1 << 16;

thread_local! {
    static INTERRUPT: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// How many backtracks, or start positions, pass between two looks at the flag.
const INTERRUPT_EVERY: u32 = 1 << 12;

/// Ends the searches of this thread once `flag` is set, for a caller that would terminate a
/// worker thread. An ended search fails as one that ran out of stack; its result means nothing.
pub(super) fn set_interrupt(flag: Option<Arc<AtomicBool>>) {
    INTERRUPT.with(|held| *held.borrow_mut() = flag);
}

/// Counts a step and, now and then, asks whether this thread was told to stop.
#[inline]
fn tick(steps: &mut u32) -> Result<(), Overflow> {
    *steps = steps.wrapping_add(1);
    if (*steps).is_multiple_of(INTERRUPT_EVERY) && interrupted() {
        return Err(Overflow);
    }
    Ok(())
}

#[inline(never)]
fn interrupted() -> bool {
    INTERRUPT.with(|held| {
        held.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    })
}

#[derive(Clone, Copy)]
struct Frame {
    kind: u32,
    a: u32,
    b: u32,
    c: u32,
}

/// Resume at `a` with position `b`.
const F_BRANCH: u32 = 0;
/// `regs[a] = b`.
const F_RESTORE: u32 = 1;
/// A greedy forward run at `c` that can give back units down to `b`;
/// continues at `a`.
const F_GREEDY: u32 = 2;
/// A greedy backward run at `c` that can give back units up to `b`.
const F_GREEDY_BACK: u32 = 3;
/// A lazy run (instruction `a`) at position `b` after `c` units.
const F_LAZY: u32 = 4;
/// The body of a negative lookaround failed: resume at `a` with position `b`.
const F_NEG_LOOK: u32 = 5;
/// `regs[a..b] = UNSET`.
const F_CLEAR: u32 = 6;
/// [`F_GREEDY`] for a run with a `follow` guard: it gives back only to
/// positions the guard allows.
const F_GREEDY_SKIP: u32 = 7;

/// The stack overflowed (V8: RangeError).
pub(super) struct Overflow;

/// Capture positions of a successful match: index 0 is the whole match.
pub(super) type Captures = Vec<Option<(usize, usize)>>;

thread_local! {
    /// An empty frame stack with room, kept between matches.
    static FRAMES: Cell<Vec<Frame>> = const { Cell::new(Vec::new()) };
    /// Registers of programs too large for [`LOCAL_REGS`].
    static REGS: Cell<Vec<u32>> = const { Cell::new(Vec::new()) };
}

/// Searches for a match starting at `from` or later (only at `from` when
/// `sticky`) and returns its start and end. With `steps_back` (an
/// expression with the `g` or `y` flag) in Unicode mode, a `from` between
/// the two halves of a surrogate pair is tried from the pair first, as V8's
/// `OptionallyStepBackToLeadSurrogate` does: a search from there covers
/// every later position, a sticky match is then tried at `from` too.
#[inline(always)]
pub(super) fn find(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
    steps_back: bool,
) -> Result<Option<(usize, usize)>, Overflow> {
    if steps_back && prog.unicode && inside_pair(input, from) {
        return find_inside_pair(prog, input, from, sticky);
    }
    find_from(prog, input, from, sticky)
}

#[inline(never)]
fn find_inside_pair(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
) -> Result<Option<(usize, usize)>, Overflow> {
    let found = find_from(prog, input, from - 1, sticky)?;
    if found.is_some() || !sticky {
        return Ok(found);
    }
    find_from(prog, input, from, sticky)
}

#[inline(always)]
fn find_from(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
) -> Result<Option<(usize, usize)>, Overflow> {
    let mut seen = None;
    let Some(start) = first_start(prog, input, from, sticky, &mut seen)? else {
        return Ok(None);
    };
    match &prog.simple {
        Some(steps) => Ok(search_simple(prog, steps, input, start, sticky, seen)),
        None if prog.one_pass => Ok(find_one_pass(prog, input, start, sticky, seen)),
        None => find_vm(prog, input, start, sticky, seen),
    }
}

/// [`find`], with the groups of the match.
#[inline(always)]
pub(super) fn exec(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
    steps_back: bool,
) -> Result<Option<Captures>, Overflow> {
    if steps_back && prog.unicode && inside_pair(input, from) {
        return exec_inside_pair(prog, input, from, sticky);
    }
    exec_from(prog, input, from, sticky)
}

#[inline(never)]
fn exec_inside_pair(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
) -> Result<Option<Captures>, Overflow> {
    let found = exec_from(prog, input, from - 1, sticky)?;
    if found.is_some() || !sticky {
        return Ok(found);
    }
    exec_from(prog, input, from, sticky)
}

#[inline(always)]
fn exec_from(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
) -> Result<Option<Captures>, Overflow> {
    let mut seen = None;
    let Some(start) = first_start(prog, input, from, sticky, &mut seen)? else {
        return Ok(None);
    };
    match &prog.simple {
        Some(steps) => Ok(search_simple(prog, steps, input, start, sticky, seen)
            .map(|(start, end)| no_groups(prog.capture_count, start, end))),
        None if prog.one_pass => Ok(exec_one_pass(prog, input, start, sticky, seen)),
        None => exec_vm(prog, input, start, sticky, seen),
    }
}

/// Whether no match can start at `from` or later, known from the length of
/// the input alone: `from` is past the end, fewer units are left than any
/// match needs, or the pattern is anchored and `from` is not 0. An input
/// longer than [`MAX_INPUT`] is left to [`first_start`], which reports it.
/// In Unicode mode the checks are made from where [`find`] may step back to.
#[inline(always)]
pub(super) fn cannot_start(prog: &Program, input: &[u16], from: usize) -> bool {
    blocked(prog, input.len(), from) && !(prog.unicode && can_start_at_pair(prog, input, from))
}

#[inline(always)]
fn blocked(prog: &Program, len: usize, from: usize) -> bool {
    from > len || (len <= MAX_INPUT && (len - from < prog.min_len || (prog.anchored && from > 0)))
}

#[inline(never)]
fn can_start_at_pair(prog: &Program, input: &[u16], from: usize) -> bool {
    inside_pair(input, from) && !blocked(prog, input.len(), from - 1)
}

/// The checks before a search, and the first position where a match can
/// start (cheap enough to make before anything is set up).
#[inline(always)]
fn first_start(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
    seen: &mut Option<usize>,
) -> Result<Option<usize>, Overflow> {
    if from > input.len() {
        return Ok(None);
    }
    if input.len() > MAX_INPUT {
        return Err(Overflow);
    }
    Ok(next_start(prog, input, from, sticky, seen))
}

/// Whether `pos` falls between the two halves of a surrogate pair.
#[inline(always)]
pub(super) fn inside_pair(input: &[u16], pos: usize) -> bool {
    pos > 0
        && input
            .get(pos - 1)
            .is_some_and(|&c| (0xD800..0xDC00).contains(&c))
        && input
            .get(pos)
            .is_some_and(|&c| (0xDC00..0xE000).contains(&c))
}

/// The position after the character at `pos`: the next code point in
/// Unicode mode, the next code unit otherwise.
#[inline(always)]
pub(super) fn advance(prog: &Program, input: &[u16], pos: usize) -> usize {
    let next = pos.saturating_add(1);
    if prog.unicode && inside_pair(input, next) {
        next + 1
    } else {
        next
    }
}

/// The groups of a match by a program that sets none.
#[inline]
fn no_groups(capture_count: usize, start: usize, end: usize) -> Captures {
    if capture_count == 0 {
        return vec![Some((start, end))];
    }
    let mut caps: Captures = vec![None; capture_count + 1];
    if let Some(whole) = caps.first_mut() {
        *whole = Some((start, end));
    }
    caps
}

#[inline(never)]
fn find_vm(
    prog: &Program,
    input: &[u16],
    start: usize,
    sticky: bool,
    seen: Option<usize>,
) -> Result<Option<(usize, usize)>, Overflow> {
    with_regs(prog, |regs| {
        let mut stack = Vec::new();
        let found = search_vm(prog, input, start, sticky, seen, regs, &mut stack);
        release(stack);
        found
    })
}

#[inline(never)]
fn exec_vm(
    prog: &Program,
    input: &[u16],
    start: usize,
    sticky: bool,
    seen: Option<usize>,
) -> Result<Option<Captures>, Overflow> {
    with_regs(prog, |regs| {
        let mut stack = Vec::new();
        let found = search_vm(prog, input, start, sticky, seen, regs, &mut stack);
        release(stack);
        Ok(found?.map(|(start, end)| captures(prog.capture_count, regs, start, end)))
    })
}

/// Runs `f` with the registers of `prog`, the capture registers unset.
#[inline(always)]
fn with_regs<R>(prog: &Program, f: impl FnOnce(&mut [u32]) -> R) -> R {
    if prog.reg_count <= LOCAL_REGS {
        let mut local = [UNSET; LOCAL_REGS];
        f(local.get_mut(..prog.reg_count).unwrap_or_default())
    } else {
        with_heap_regs(prog.reg_count, |regs| f(regs))
    }
}

#[inline(never)]
fn with_heap_regs<R>(count: usize, f: impl FnOnce(&mut [u32]) -> R) -> R {
    let mut regs = REGS.try_with(Cell::take).unwrap_or_default();
    regs.clear();
    regs.resize(count, UNSET);
    let result = f(&mut regs);
    if regs.capacity() <= KEEP {
        let _ = REGS.try_with(|c| c.set(regs));
    }
    result
}

/// Gives a frame stack that was used back for the next match.
#[inline(always)]
fn release(stack: Vec<Frame>) {
    if stack.capacity() != 0 {
        keep_frames(stack);
    }
}

#[inline(never)]
fn keep_frames(mut stack: Vec<Frame>) {
    if stack.capacity() <= KEEP {
        stack.clear();
        let _ = FRAMES.try_with(|c| c.set(stack));
    }
}

/// The groups of the match from `start` to `end`, read from the registers.
#[inline]
fn captures(capture_count: usize, regs: &[u32], start: usize, end: usize) -> Captures {
    let mut caps: Captures = vec![None; capture_count + 1];
    if let Some(whole) = caps.first_mut() {
        *whole = Some((start, end));
    }
    let (pairs, _) = regs.get(2..).unwrap_or_default().as_chunks::<2>();
    for (slot, pair) in caps.iter_mut().skip(1).zip(pairs) {
        if let [s, e] = *pair
            && s != UNSET
            && e != UNSET
            && s <= e
        {
            *slot = Some((s as usize, e as usize));
        }
    }
    caps
}

#[inline(never)]
fn find_one_pass(
    prog: &Program,
    input: &[u16],
    start: usize,
    sticky: bool,
    seen: Option<usize>,
) -> Option<(usize, usize)> {
    let mut regs = [UNSET; LOCAL_REGS];
    search_one_pass(prog, input, start, sticky, seen, &mut regs)
}

#[inline(never)]
fn exec_one_pass(
    prog: &Program,
    input: &[u16],
    start: usize,
    sticky: bool,
    seen: Option<usize>,
) -> Option<Captures> {
    let mut regs = [UNSET; LOCAL_REGS];
    let (start, end) = search_one_pass(prog, input, start, sticky, seen, &mut regs)?;
    Some(captures(prog.capture_count, &regs, start, end))
}

/// The search for a program that never has to go back (see
/// [`Program::one_pass`]), with the registers unset.
fn search_one_pass(
    prog: &Program,
    input: &[u16],
    mut start: usize,
    sticky: bool,
    mut seen: Option<usize>,
    regs: &mut [u32; LOCAL_REGS],
) -> Option<(usize, usize)> {
    let mut starts: u32 = 0;
    loop {
        if let Some(end) = one_pass_at(prog, input, start, regs) {
            return Some((start, end));
        }
        if sticky || start >= input.len() {
            return None;
        }
        tick(&mut starts).ok()?;
        start = next_start(prog, input, start + 1, sticky, &mut seen)?;
        *regs = [UNSET; LOCAL_REGS];
    }
}

/// One attempt of a program that never has to go back (see
/// [`Program::one_pass`]). At each choice the guards decide, or one way
/// cannot fail. The one exception is a greedy loop whose exit cannot fail:
/// [`attempt`] keeps a frame for that exit when it enters the body, and a
/// failure in the body goes back to the latest such frame (every frame above
/// it would only fail, and once the exit is taken nothing fails). So this
/// keeps only the latest exit, with the registers as they were, and the
/// first failure without one ends the attempt, as it would in [`attempt`].
fn one_pass_at(
    prog: &Program,
    input: &[u16],
    start: usize,
    regs: &mut [u32; LOCAL_REGS],
) -> Option<usize> {
    let insts = prog.insts.as_slice();
    let sets = prog.sets.as_slice();
    let guards = prog.guards.as_slice();
    let mut pc: usize = 0;
    let mut pos: usize = start;
    let mut fallback: Option<(usize, usize)> = None;
    let mut saved = [UNSET; LOCAL_REGS];
    loop {
        let ok = match *insts.get(pc)? {
            Inst::Char { m, .. } => match input.get(pos) {
                Some(&c) if unit_matches(sets, m, c) => {
                    pos += 1;
                    pc += 1;
                    true
                }
                _ => false,
            },
            Inst::Save { reg } => {
                if let Some(slot) = regs.get_mut(reg as usize) {
                    *slot = pos as u32;
                }
                pc += 1;
                true
            }
            Inst::Run { m, min, max, .. } => {
                let rest = input.get(pos..).unwrap_or_default();
                let rest = if max >= INFINITY {
                    rest
                } else {
                    rest.get(..max as usize).unwrap_or(rest)
                };
                let n = match m {
                    Unit::Set(id) => sets.get(id as usize).map_or(0, |set| set.prefix_len(rest)),
                    _ => count_matching(sets, m, rest),
                };
                pos += n;
                pc += 1;
                n >= min as usize
            }
            Inst::Fork {
                next,
                alt,
                next_guard,
                alt_guard,
            } => {
                if allows(guards, next_guard, input, pos) {
                    pc = next as usize;
                    true
                } else if allows(guards, alt_guard, input, pos) {
                    pc = alt as usize;
                    true
                } else {
                    false
                }
            }
            Inst::Jump { to } => {
                pc = to as usize;
                true
            }
            Inst::Assert(a) => {
                pc += 1;
                assertion_holds(a, input, pos)
            }
            Inst::Clear { from, to } => {
                clear_regs(regs, from, to);
                pc += 1;
                true
            }
            Inst::LoopInit { reg } => {
                if let Some(slot) = regs.get_mut(reg as usize) {
                    *slot = 0;
                }
                pc += 1;
                true
            }
            Inst::LoopHead { reg, .. } => {
                let count = if reg == NO_REG {
                    0
                } else {
                    self::reg(regs, reg)
                };
                match enter_loop(prog, input, pc, pos, count, regs, &mut fallback, &mut saved) {
                    Some(next) => {
                        pc = next;
                        true
                    }
                    None => false,
                }
            }
            Inst::LoopTail {
                reg,
                pos_reg,
                min,
                head,
            } => {
                let count = if reg == NO_REG {
                    u32::MAX
                } else {
                    self::reg(regs, reg)
                };
                if pos_reg != NO_REG && count >= min && self::reg(regs, pos_reg) == pos as u32 {
                    false
                } else {
                    // The head's choice, made here rather than after one
                    // more dispatch, with the count it would read.
                    let count = match regs.get_mut(reg as usize) {
                        Some(slot) => {
                            *slot = count.saturating_add(1);
                            *slot
                        }
                        None if reg == NO_REG => 0,
                        None => UNSET,
                    };
                    let head = head as usize;
                    match enter_loop(
                        prog,
                        input,
                        head,
                        pos,
                        count,
                        regs,
                        &mut fallback,
                        &mut saved,
                    ) {
                        Some(next) => {
                            pc = next;
                            true
                        }
                        None => false,
                    }
                }
            }
            Inst::Match => return Some(pos),
            _ => return None,
        };
        if !ok {
            let (exit, at) = fallback.take()?;
            copy_regs(regs, &saved, prog.reg_count);
            pc = exit;
            pos = at;
        }
    }
}

/// `*dst = *src` for the registers of a program with `reg_count` of them
/// (most have at most 8).
#[inline(always)]
fn copy_regs(dst: &mut [u32; LOCAL_REGS], src: &[u32; LOCAL_REGS], reg_count: usize) {
    match (dst.first_chunk_mut::<8>(), src.first_chunk::<8>()) {
        (Some(d), Some(s)) if reg_count <= 8 => *d = *s,
        _ => *dst = *src,
    }
}

/// The choice the [`Inst::LoopHead`] at `head` makes in [`one_pass_at`]
/// after `count` iterations: where to go next, or `None` when neither way is
/// allowed. Entering the body of a greedy loop whose exit is allowed too
/// keeps that exit, with the registers, as the fallback.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn enter_loop(
    prog: &Program,
    input: &[u16],
    head: usize,
    pos: usize,
    count: u32,
    regs: &[u32; LOCAL_REGS],
    fallback: &mut Option<(usize, usize)>,
    saved: &mut [u32; LOCAL_REGS],
) -> Option<usize> {
    let Some(&Inst::LoopHead {
        min,
        max,
        greedy,
        exit,
        body_guard,
        exit_guard,
        ..
    }) = prog.insts.get(head)
    else {
        return None;
    };
    let guards = prog.guards.as_slice();
    let body_ok = (max >= INFINITY || count < max) && allows(guards, body_guard, input, pos);
    let exit_ok = count >= min && allows(guards, exit_guard, input, pos);
    match (body_ok, exit_ok) {
        (true, true) if greedy => {
            *fallback = Some((exit as usize, pos));
            copy_regs(saved, regs, prog.reg_count);
            Some(head + 1)
        }
        // Lazy: the exit cannot fail, so the body is never needed.
        (true, true) | (false, true) => Some(exit as usize),
        (true, false) => Some(head + 1),
        (false, false) => None,
    }
}

/// The first position at or after `from` (only `from` when `sticky`) where
/// a match can start; `from` is at most the length of the input. A search
/// that is not sticky also needs the program's needle (see
/// [`Program::needle`]) at or after that
/// position: `seen` keeps where it was last found.
#[inline(always)]
fn next_start(
    prog: &Program,
    input: &[u16],
    from: usize,
    sticky: bool,
    seen: &mut Option<usize>,
) -> Option<usize> {
    if (prog.anchored && from > 0) || input.len().saturating_sub(from) < prog.min_len {
        return None;
    }
    let start = match &prog.first {
        None => from,
        Some(first) if sticky => {
            return input
                .get(from)
                .is_some_and(|&c| first.contains(c))
                .then_some(from);
        }
        Some(first) => from + first.find_in(input.get(from..)?)?,
    };
    if !sticky
        && let Some(needle) = &prog.needle
        && seen.is_none_or(|at| at < start)
    {
        *seen = Some(needle.find(input, start)?);
    }
    Some(start)
}

/// The code point at `pos` and its length in units, reading forward.
#[inline(always)]
fn code_point_at(input: &[u16], pos: usize) -> Option<(u32, usize)> {
    let c = u32::from(*input.get(pos)?);
    if inside_pair(input, pos) {
        return None;
    }
    if (0xD800..0xDC00).contains(&c)
        && let Some(&t) = input.get(pos + 1)
        && (0xDC00..0xE000).contains(&t)
    {
        return Some((0x10000 + ((c - 0xD800) << 10) + (u32::from(t) - 0xDC00), 2));
    }
    Some((c, 1))
}

/// The code point that ends at `pos` and its length in units, reading
/// backward.
#[inline(always)]
fn code_point_before(input: &[u16], pos: usize) -> Option<(u32, usize)> {
    let c = u32::from(*input.get(pos.checked_sub(1)?)?);
    if inside_pair(input, pos) {
        return None;
    }
    if (0xDC00..0xE000).contains(&c)
        && let Some(&l) = pos.checked_sub(2).and_then(|i| input.get(i))
        && (0xD800..0xDC00).contains(&l)
    {
        return Some((0x10000 + ((u32::from(l) - 0xD800) << 10) + (c - 0xDC00), 2));
    }
    Some((c, 1))
}

#[inline(always)]
fn unit_matches(sets: &[CharSet], m: Unit, c: u16) -> bool {
    match m {
        Unit::One(a) => c == a,
        Unit::Two(a, b) => c == a || c == b,
        Unit::Set(id) => sets.get(id as usize).is_some_and(|s| s.contains(c)),
        Unit::Any => true,
    }
}

/// How many of the units of `units` from the start match `m`.
#[inline(always)]
fn count_matching(sets: &[CharSet], m: Unit, units: &[u16]) -> usize {
    match m {
        Unit::Any => units.len(),
        Unit::One(a) => units.iter().take_while(|&&c| c == a).count(),
        Unit::Two(a, b) => units.iter().take_while(|&&c| c == a || c == b).count(),
        Unit::Set(id) => match sets.get(id as usize) {
            Some(set) => set.prefix_len(units),
            None => 0,
        },
    }
}

/// How many of the units of `units` from the end match `m`.
#[inline]
fn count_matching_back(sets: &[CharSet], m: Unit, units: &[u16]) -> usize {
    match m {
        Unit::Any => units.len(),
        Unit::One(a) => units.iter().rev().take_while(|&&c| c == a).count(),
        Unit::Two(a, b) => units
            .iter()
            .rev()
            .take_while(|&&c| c == a || c == b)
            .count(),
        Unit::Set(id) => match sets.get(id as usize) {
            Some(set) => units.iter().rev().take_while(|&&c| set.contains(c)).count(),
            None => 0,
        },
    }
}

/// The units `m` can take going forward from `pos`: at most `limit`.
#[inline(always)]
fn run_forward(sets: &[CharSet], m: Unit, input: &[u16], pos: usize, limit: usize) -> usize {
    let rest = input.get(pos..).unwrap_or_default();
    count_matching(sets, m, rest.get(..limit).unwrap_or(rest))
}

/// The units `m` can take going backward from `pos`: at most `limit`.
#[inline]
fn run_backward(sets: &[CharSet], m: Unit, input: &[u16], pos: usize, limit: usize) -> usize {
    let before = input.get(..pos).unwrap_or_default();
    let from = before.len().saturating_sub(limit);
    count_matching_back(sets, m, before.get(from..).unwrap_or_default())
}

#[inline]
fn word_at(input: &[u16], i: Option<usize>) -> bool {
    i.and_then(|i| input.get(i))
        .is_some_and(|&c| is_word_char(c))
}

#[inline]
fn assertion_holds(a: Assertion, input: &[u16], pos: usize) -> bool {
    match a {
        Assertion::StartOfInput => pos == 0,
        Assertion::EndOfInput => pos == input.len(),
        _ => other_assertion_holds(a, input, pos),
    }
}

#[inline(never)]
fn other_assertion_holds(a: Assertion, input: &[u16], pos: usize) -> bool {
    match a {
        Assertion::StartOfInput => pos == 0,
        Assertion::EndOfInput => pos == input.len(),
        Assertion::StartOfLine => {
            pos == 0 || input.get(pos - 1).is_some_and(|&c| is_line_terminator(c))
        }
        Assertion::EndOfLine => input.get(pos).is_none_or(|&c| is_line_terminator(c)),
        Assertion::Boundary | Assertion::NonBoundary => {
            let before = word_at(input, pos.checked_sub(1));
            let after = word_at(input, Some(pos));
            (before != after) == (a == Assertion::Boundary)
        }
        Assertion::UnicodeBoundary | Assertion::UnicodeNonBoundary => {
            let word = |i: Option<usize>| {
                i.and_then(|i| input.get(i))
                    .is_some_and(|&c| is_word_char_unicode_icase(c))
            };
            let before = word(pos.checked_sub(1));
            let after = word(Some(pos));
            (before != after) == (a == Assertion::UnicodeBoundary)
        }
    }
}

/// A program without choices, from `start`: the end of its match.
#[inline(always)]
fn simple_at(steps: &[Step], sets: &[CharSet], input: &[u16], start: usize) -> Option<usize> {
    let mut pos = start;
    for step in steps {
        match *step {
            Step::Unit(m) => {
                let &c = input.get(pos)?;
                if !unit_matches(sets, m, c) {
                    return None;
                }
                pos += 1;
            }
            Step::Repeat(m, n) => {
                let end = pos.checked_add(n as usize)?;
                let units = input.get(pos..end)?;
                if count_matching(sets, m, units) != units.len() {
                    return None;
                }
                pos = end;
            }
            Step::Assert(a) => {
                if !assertion_holds(a, input, pos) {
                    return None;
                }
            }
        }
    }
    Some(pos)
}

/// The search for a program without choices, from a possible start.
#[inline(always)]
fn search_simple(
    prog: &Program,
    steps: &[Step],
    input: &[u16],
    mut start: usize,
    sticky: bool,
    mut seen: Option<usize>,
) -> Option<(usize, usize)> {
    let mut starts: u32 = 0;
    loop {
        if let Some(end) = simple_at(steps, &prog.sets, input, start) {
            return Some((start, end));
        }
        if sticky || start >= input.len() {
            return None;
        }
        tick(&mut starts).ok()?;
        start = next_start(prog, input, start + 1, sticky, &mut seen)?;
    }
}

/// The search with the backtracking machine, from a possible start, with
/// the capture registers unset. The registers then hold the groups of the
/// match.
fn search_vm(
    prog: &Program,
    input: &[u16],
    mut start: usize,
    sticky: bool,
    mut seen: Option<usize>,
    regs: &mut [u32],
    stack: &mut Vec<Frame>,
) -> Result<Option<(usize, usize)>, Overflow> {
    let len = input.len();
    // Only the capture registers need a value before a match starts: every
    // other register (loop counters, positions, lookaround state) is written
    // before it is read.
    let cap_regs = (2 * (prog.capture_count + 1)).min(regs.len());
    #[cfg(debug_assertions)]
    for r in regs.iter_mut().skip(cap_regs) {
        *r = 0x5A5A_5A5A;
    }
    let mut starts: u32 = 0;
    loop {
        if let Some(end) = attempt(prog, input, start, regs, stack)? {
            return Ok(Some((start, end)));
        }
        if sticky || start >= len {
            return Ok(None);
        }
        tick(&mut starts)?;
        match next_start(prog, input, start + 1, sticky, &mut seen) {
            Some(next) => start = next,
            None => return Ok(None),
        }
        if let Some(caps) = regs.get_mut(..cap_regs) {
            caps.fill(UNSET);
        }
        stack.clear();
    }
}

/// Whether the way a guard watches can succeed at `pos`.
#[inline(always)]
fn allows(guards: &[Guard], guard: u32, input: &[u16], pos: usize) -> bool {
    guard == NO_GUARD
        || guards
            .get(guard as usize)
            .is_none_or(|g| g.allows(input, pos))
}

#[inline(always)]
fn push(stack: &mut Vec<Frame>, kind: u32, a: u32, b: u32, c: u32) -> Result<(), Overflow> {
    if stack.len() == stack.capacity() {
        grow(stack)?;
    }
    stack.push(Frame { kind, a, b, c });
    Ok(())
}

/// Makes room for one more frame: the per-thread spare the first time, then
/// twice the room, up to [`STACK_LIMIT`] frames.
#[cold]
#[inline(never)]
fn grow(stack: &mut Vec<Frame>) -> Result<(), Overflow> {
    if stack.len() >= STACK_LIMIT {
        return Err(Overflow);
    }
    if stack.capacity() == 0 {
        let mut spare = FRAMES.try_with(Cell::take).unwrap_or_default();
        if spare.capacity() != 0 {
            spare.clear();
            *stack = spare;
            return Ok(());
        }
    }
    let target = stack.capacity().saturating_mul(2).clamp(64, STACK_LIMIT);
    stack.reserve_exact(target.saturating_sub(stack.len()));
    Ok(())
}

#[inline(always)]
fn reg(regs: &[u32], r: u32) -> u32 {
    regs.get(r as usize).copied().unwrap_or(UNSET)
}

/// Writes a register, remembering its old value while there is a frame to
/// go back to (with none, nothing can read the old value again).
#[inline(always)]
fn set_reg(regs: &mut [u32], stack: &mut Vec<Frame>, r: u32, v: u32) -> Result<(), Overflow> {
    let Some(slot) = regs.get_mut(r as usize) else {
        return Ok(());
    };
    let old = *slot;
    if old == v {
        return Ok(());
    }
    *slot = v;
    if stack.is_empty() {
        return Ok(());
    }
    push(stack, F_RESTORE, r, old, 0)
}

/// [`set_reg`], keeping the old value even with no frame to go back to.
fn keep_reg(regs: &mut [u32], stack: &mut Vec<Frame>, r: u32, v: u32) -> Result<(), Overflow> {
    let Some(slot) = regs.get_mut(r as usize) else {
        return Ok(());
    };
    let old = *slot;
    if old == v {
        return Ok(());
    }
    *slot = v;
    push(stack, F_RESTORE, r, old, 0)
}

fn clear_regs(regs: &mut [u32], from: u32, to: u32) {
    let to = (to as usize).min(regs.len());
    if let Some(regs) = regs.get_mut(from as usize..to) {
        regs.fill(UNSET);
    }
}

/// Runs the program from `start`; returns the end of the match.
fn attempt(
    prog: &Program,
    input: &[u16],
    start: usize,
    regs: &mut [u32],
    stack: &mut Vec<Frame>,
) -> Result<Option<usize>, Overflow> {
    let insts = prog.insts.as_slice();
    let sets = prog.sets.as_slice();
    let guards = prog.guards.as_slice();
    let len = input.len();
    let mut pc: usize = 0;
    let mut pos: usize = start;
    let mut steps: u32 = 0;
    loop {
        let Some(inst) = insts.get(pc) else {
            return Ok(None);
        };
        let ok = match *inst {
            Inst::Char { m, back: false } => match input.get(pos) {
                Some(&c) if unit_matches(sets, m, c) => {
                    pos += 1;
                    pc += 1;
                    true
                }
                _ => false,
            },
            Inst::Save { reg } => {
                set_reg(regs, stack, reg, pos as u32)?;
                pc += 1;
                true
            }
            Inst::Fork {
                next,
                alt,
                next_guard,
                alt_guard,
            } => {
                // A way its guard rules out would only fail: it is not tried.
                let next_ok = allows(guards, next_guard, input, pos);
                let alt_ok = allows(guards, alt_guard, input, pos);
                if next_ok {
                    if alt_ok {
                        push(stack, F_BRANCH, alt, pos as u32, 0)?;
                    }
                    pc = next as usize;
                    true
                } else if alt_ok {
                    pc = alt as usize;
                    true
                } else {
                    false
                }
            }
            Inst::Jump { to } => {
                pc = to as usize;
                true
            }
            Inst::Assert(a) => {
                pc += 1;
                assertion_holds(a, input, pos)
            }
            Inst::Run {
                m,
                min,
                max,
                greedy: true,
                back: false,
                possessive,
                follow,
            } => {
                let avail = len.saturating_sub(pos);
                let limit = if max >= INFINITY {
                    avail
                } else {
                    avail.min(max as usize)
                };
                let n = run_forward(sets, m, input, pos, limit);
                let min_n = min as usize;
                if n < min_n {
                    false
                } else {
                    if n > min_n && !possessive {
                        push(
                            stack,
                            if follow == NO_GUARD {
                                F_GREEDY
                            } else {
                                F_GREEDY_SKIP
                            },
                            pc as u32 + 1,
                            (pos + min_n) as u32,
                            (pos + n) as u32,
                        )?;
                    }
                    pos += n;
                    pc += 1;
                    true
                }
            }
            Inst::LoopInit { reg } => {
                set_reg(regs, stack, reg, 0)?;
                pc += 1;
                true
            }
            Inst::Clear { from, to } => {
                for r in from..to {
                    set_reg(regs, stack, r, UNSET)?;
                }
                pc += 1;
                true
            }
            Inst::LoopHead {
                reg,
                min,
                max,
                greedy,
                exit,
                body_guard,
                exit_guard,
            } => {
                let count = if reg == NO_REG {
                    0
                } else {
                    self::reg(regs, reg)
                };
                let body_ok =
                    (max >= INFINITY || count < max) && allows(guards, body_guard, input, pos);
                let exit_ok = count >= min && allows(guards, exit_guard, input, pos);
                if greedy {
                    if body_ok {
                        if exit_ok {
                            push(stack, F_BRANCH, exit, pos as u32, 0)?;
                        }
                        pc += 1;
                        true
                    } else if exit_ok {
                        pc = exit as usize;
                        true
                    } else {
                        false
                    }
                } else if exit_ok {
                    if body_ok {
                        push(stack, F_BRANCH, pc as u32 + 1, pos as u32, 0)?;
                    }
                    pc = exit as usize;
                    true
                } else if body_ok {
                    pc += 1;
                    true
                } else {
                    false
                }
            }
            Inst::LoopTail {
                reg,
                pos_reg,
                min,
                head,
            } => {
                let count = if reg == NO_REG {
                    u32::MAX
                } else {
                    self::reg(regs, reg)
                };
                if pos_reg != NO_REG && count >= min && self::reg(regs, pos_reg) == pos as u32 {
                    false
                } else {
                    if reg != NO_REG {
                        if pos_reg == NO_REG {
                            set_reg(regs, stack, reg, count.saturating_add(1))?;
                        } else {
                            // A body that can match empty repeats without
                            // reading below its minimum (`\1{99999999999}`):
                            // each such iteration keeps a frame, as each
                            // keeps an entry in V8, so that it runs out of
                            // stack as V8 does instead of running 2^31 times.
                            keep_reg(regs, stack, reg, count.saturating_add(1))?;
                        }
                    }
                    pc = head as usize;
                    true
                }
            }
            Inst::Match => return Ok(Some(pos)),
            _ => match rare_step(prog, input, regs, stack, pc, pos)? {
                Some((npc, npos)) => {
                    pc = npc;
                    pos = npos;
                    true
                }
                None => false,
            },
        };
        if ok {
            continue;
        }
        // Backtrack: pop frames until one says where to resume.
        tick(&mut steps)?;
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(None);
            };
            let f = *top;
            match f.kind {
                F_BRANCH | F_NEG_LOOK => {
                    stack.pop();
                    pc = f.a as usize;
                    pos = f.b as usize;
                    break;
                }
                F_RESTORE => {
                    stack.pop();
                    if let Some(slot) = regs.get_mut(f.a as usize) {
                        *slot = f.b;
                    }
                }
                F_GREEDY => {
                    let Some(np) = f.c.checked_sub(1) else {
                        stack.pop();
                        continue;
                    };
                    if np > f.b {
                        top.c = np;
                    } else {
                        stack.pop();
                    }
                    pc = f.a as usize;
                    pos = np as usize;
                    break;
                }
                _ => {
                    stack.pop();
                    if let Some((npc, npos)) = rare_frame(prog, input, regs, stack, f) {
                        pc = npc;
                        pos = npos;
                        break;
                    }
                }
            }
        }
    }
}

/// The instructions [`attempt`] leaves out of its loop: where to go on, or
/// `None` to backtrack.
#[inline(never)]
fn rare_step(
    prog: &Program,
    input: &[u16],
    regs: &mut [u32],
    stack: &mut Vec<Frame>,
    pc: usize,
    pos: usize,
) -> Result<Option<(usize, usize)>, Overflow> {
    let sets = prog.sets.as_slice();
    let Some(inst) = prog.insts.get(pc) else {
        return Ok(None);
    };
    Ok(match *inst {
        Inst::Char { m, back: true } => pos
            .checked_sub(1)
            .filter(|&i| input.get(i).is_some_and(|&c| unit_matches(sets, m, c)))
            .map(|np| (pc + 1, np)),
        Inst::Run {
            m,
            min,
            max,
            greedy,
            back,
            follow,
            ..
        } => {
            let min_n = min as usize;
            let avail = if back {
                pos
            } else {
                input.len().saturating_sub(pos)
            };
            if greedy {
                // Backward (forward greedy runs are in the main loop).
                let limit = if max >= INFINITY {
                    avail
                } else {
                    avail.min(max as usize)
                };
                let n = if back {
                    run_backward(sets, m, input, pos, limit)
                } else {
                    run_forward(sets, m, input, pos, limit)
                };
                if n < min_n {
                    None
                } else {
                    if n > min_n {
                        if back {
                            push(
                                stack,
                                F_GREEDY_BACK,
                                pc as u32 + 1,
                                (pos - min_n) as u32,
                                (pos - n) as u32,
                            )?;
                        } else {
                            push(
                                stack,
                                F_GREEDY,
                                pc as u32 + 1,
                                (pos + min_n) as u32,
                                (pos + n) as u32,
                            )?;
                        }
                    }
                    Some((pc + 1, if back { pos - n } else { pos + n }))
                }
            } else if avail < min_n {
                None
            } else {
                let n = if back {
                    run_backward(sets, m, input, pos, min_n)
                } else {
                    run_forward(sets, m, input, pos, min_n)
                };
                if n == min_n {
                    let np = if back { pos - min_n } else { pos + min_n };
                    match lazy_skip(prog, follow, m, max, input, np, min) {
                        Some((np, count)) => {
                            if count < max {
                                push(stack, F_LAZY, pc as u32, np as u32, count)?;
                            }
                            Some((pc + 1, np))
                        }
                        None => None,
                    }
                } else {
                    None
                }
            }
        }
        Inst::CodePoint { set, back } => {
            let read = if back {
                code_point_before(input, pos)
            } else {
                code_point_at(input, pos)
            };
            match (read, prog.cp_sets.get(set as usize)) {
                (Some((c, n)), Some(set)) if set.contains(c) => {
                    Some((pc + 1, if back { pos - n } else { pos + n }))
                }
                _ => None,
            }
        }
        Inst::BackRef {
            group,
            icase,
            back,
            unicode,
        } => back_ref_matches(input, regs, group, icase, back, unicode, pos)
            .filter(|&end| !(unicode && inside_pair(input, end)))
            .map(|end| (pc + 1, end)),
        Inst::LookStart { negative, reg, end } => {
            let height = stack.len() as u32;
            if let Some(slot) = regs.get_mut(reg as usize) {
                *slot = height;
            }
            if let Some(slot) = regs.get_mut(reg as usize + 1) {
                *slot = pos as u32;
            }
            if negative {
                push(stack, F_NEG_LOOK, end, pos as u32, 0)?;
            }
            Some((pc + 1, pos))
        }
        Inst::LookEnd {
            negative,
            reg,
            cap_from,
            cap_to,
        } => {
            let height = self::reg(regs, reg) as usize;
            if negative {
                unwind_to(regs, stack, height);
                None
            } else {
                stack.truncate(height);
                let np = self::reg(regs, reg + 1) as usize;
                if cap_from < cap_to {
                    push(stack, F_CLEAR, cap_from, cap_to, 0)?;
                }
                Some((pc + 1, np))
            }
        }
        // The main loop handles the others.
        _ => None,
    })
}

/// The frames [`attempt`] leaves out of its loop (already popped): where to
/// resume, or `None` to go on popping.
#[inline(never)]
fn rare_frame(
    prog: &Program,
    input: &[u16],
    regs: &mut [u32],
    stack: &mut Vec<Frame>,
    f: Frame,
) -> Option<(usize, usize)> {
    match f.kind {
        F_GREEDY_BACK => {
            let np = f.c.saturating_add(1);
            if np < f.b {
                stack.push(Frame { c: np, ..f });
            }
            Some((f.a as usize, np as usize))
        }
        F_CLEAR => {
            clear_regs(regs, f.a, f.b);
            None
        }
        F_GREEDY_SKIP => {
            let Some(&Inst::Run { follow, .. }) = prog.insts.get((f.a as usize).wrapping_sub(1))
            else {
                return None;
            };
            let guards = prog.guards.as_slice();
            let mut np = f.c;
            while np > f.b {
                np -= 1;
                if allows(guards, follow, input, np as usize) {
                    if np > f.b {
                        stack.push(Frame { c: np, ..f });
                    }
                    return Some((f.a as usize, np as usize));
                }
            }
            None
        }
        F_LAZY => {
            let Some(&Inst::Run {
                m,
                max,
                back,
                follow,
                ..
            }) = prog.insts.get(f.a as usize)
            else {
                return None;
            };
            let sets = prog.sets.as_slice();
            let (cur, count) = (f.b as usize, f.c);
            let next = if back {
                cur.checked_sub(1)
                    .filter(|&i| input.get(i).is_some_and(|&c| unit_matches(sets, m, c)))
            } else {
                input
                    .get(cur)
                    .filter(|&&c| unit_matches(sets, m, c))
                    .map(|_| cur + 1)
            };
            let (np, count) = lazy_skip(prog, follow, m, max, input, next?, count + 1)?;
            if count < max {
                stack.push(Frame {
                    kind: F_LAZY,
                    a: f.a,
                    b: np as u32,
                    c: count,
                });
            }
            Some((f.a as usize + 1, np))
        }
        _ => None,
    }
}

/// Where a lazy forward run at `pos` after `count` units next lets the way
/// on try, as few units on as its `follow` guard allows: the position and
/// the count there, or `None` when it cannot get to one.
#[inline]
fn lazy_skip(
    prog: &Program,
    follow: u32,
    m: Unit,
    max: u32,
    input: &[u16],
    pos: usize,
    count: u32,
) -> Option<(usize, u32)> {
    let Some(guard) = prog.guards.get(follow as usize) else {
        return Some((pos, count));
    };
    let sets = prog.sets.as_slice();
    let rest = input.get(pos..).unwrap_or_default();
    let window = rest
        .get(..max.saturating_sub(count) as usize)
        .unwrap_or(rest);
    let stop = |c: u16| guard.first.contains(c);
    let taken = match m {
        Unit::Set(id) => {
            let set = sets.get(id as usize)?;
            window.iter().position(|&c| stop(c) || !set.contains(c))
        }
        _ => window
            .iter()
            .position(|&c| stop(c) || !unit_matches(sets, m, c)),
    }
    .unwrap_or(window.len());
    let at = pos + taken;
    guard
        .allows(input, at)
        .then_some((at, count + taken as u32))
}

/// Undoes frames down to `height` (a negative lookaround whose body
/// matched).
fn unwind_to(regs: &mut [u32], stack: &mut Vec<Frame>, height: usize) {
    while stack.len() > height {
        let Some(f) = stack.pop() else { break };
        match f.kind {
            F_RESTORE => {
                if let Some(slot) = regs.get_mut(f.a as usize) {
                    *slot = f.b;
                }
            }
            F_CLEAR => clear_regs(regs, f.a, f.b),
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn back_ref_matches(
    input: &[u16],
    regs: &[u32],
    group: u32,
    icase: bool,
    back: bool,
    unicode: bool,
    pos: usize,
) -> Option<usize> {
    let s = reg(regs, 2 * group);
    let e = reg(regs, 2 * group + 1);
    if s == UNSET || e == UNSET || s > e {
        return Some(pos);
    }
    let captured = input.get(s as usize..e as usize)?;
    let n = captured.len();
    let (from, end) = if back {
        (pos.checked_sub(n)?, pos.checked_sub(n)?)
    } else {
        (pos, pos.checked_add(n)?)
    };
    let here = input.get(from..from + n)?;
    let same = if !icase {
        captured == here
    } else if unicode {
        same_folded(captured, here)
    } else {
        captured
            .iter()
            .zip(here)
            .all(|(&a, &b)| a == b || canonicalize(a) == canonicalize(b))
    };
    same.then_some(end)
}

/// Whether two texts of the same length are the same code points up to
/// Unicode mode's case folding.
fn same_folded(a: &[u16], b: &[u16]) -> bool {
    let mut i = 0;
    while let Some((x, n)) = code_point_at(a, i) {
        match code_point_at(b, i) {
            Some((y, m)) if m == n && (x == y || fold(x) == fold(y)) => i += n,
            _ => return false,
        }
    }
    true
}
