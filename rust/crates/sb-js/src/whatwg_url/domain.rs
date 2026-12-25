//! "Domain to ASCII" of the URL standard as Node 26.15.0 does it (`ada::idna::to_ascii`), step
//! for step: it differs from UTS #46 in when it normalizes, in its joiner and direction rules
//! and in the Unicode versions of its tables.

use icu_normalizer::properties::{
    CanonicalCombiningClassMapBorrowed, CanonicalCompositionBorrowed,
    CanonicalDecompositionBorrowed, Decomposed,
};
use icu_normalizer::uts46::Uts46MapperBorrowed;
use icu_properties::CodePointMapData;
use icu_properties::props::{BidiClass, GeneralCategory, GeneralCategoryGroup};

use super::tables::{
    JOINS_BOTH, JOINS_LEFT, JOINS_RIGHT, NO_COMBINING_CLASS, NO_DIRECTION, NO_MARK, NONSPACING,
    REFUSED, Ranges, UNCOMPOSED, VIRAMA,
};

/// The longest name, in bytes of UTF-8, that is taken.
const MAX_BYTES: usize = 16384;

fn within(ranges: Ranges, c: char) -> bool {
    let c = u32::from(c);
    ranges
        .get(ranges.partition_point(|&(_, hi)| hi < c))
        .is_some_and(|&(lo, _)| lo <= c)
}

// ── Mapping ────────────────────────────────────────────────────────────────

/// Every character mapped by itself; `None` where one is not allowed.
fn map(label: &[char]) -> Option<Vec<char>> {
    let mapper = Uts46MapperBorrowed::new();
    let mut out = Vec::with_capacity(label.len());
    for &c in label {
        if within(REFUSED, c) {
            return None;
        }
        for mapped in mapper.map_normalize(std::iter::once(c)) {
            if mapped == char::REPLACEMENT_CHARACTER {
                return None;
            }
            out.push(mapped);
        }
    }
    Some(out)
}

// ── Normalization ──────────────────────────────────────────────────────────

const LEADING: std::ops::Range<u32> = 0x1100..0x1113;
const VOWEL: std::ops::Range<u32> = 0x1161..0x1176;
const TRAILING: std::ops::Range<u32> = 0x11a8..0x11c3;
const SYLLABLE: std::ops::Range<u32> = 0xac00..0xd7a4;

fn is_in(range: std::ops::Range<u32>, c: Option<&char>) -> bool {
    c.is_some_and(|&c| range.contains(&u32::from(c)))
}

fn combining_class(c: char) -> u8 {
    if within(NO_COMBINING_CLASS, c) {
        return 0;
    }
    CanonicalCombiningClassMapBorrowed::new().get_u8(c)
}

fn composed(first: char, second: char) -> Option<char> {
    CanonicalCompositionBorrowed::new()
        .compose(first, second)
        .filter(|&c| !within(UNCOMPOSED, c))
}

fn decomposed(c: char) -> Decomposed {
    if within(UNCOMPOSED, c) {
        return Decomposed::Default;
    }
    CanonicalDecompositionBorrowed::new().decompose(c)
}

/// Whether a composition is found. A letter that is composed already hides a mark behind it
/// that would take the place of its own.
fn would_compose(label: &[char]) -> bool {
    let mut at = 0;
    while let Some(&current) = label.get(at) {
        let next = label.get(at + 1);
        if is_in(LEADING, Some(&current)) {
            if is_in(VOWEL, next) {
                return true;
            }
            at += 1;
            continue;
        }
        if is_in(SYLLABLE, Some(&current)) {
            // The original asks this of the syllables that have a trailing consonant.
            let trailed = !(u32::from(current) - SYLLABLE.start).is_multiple_of(28);
            if trailed && is_in(TRAILING, next) {
                return true;
            }
            at += 1;
            continue;
        }
        let mut previous = None;
        while let Some(&next) = label.get(at + 1) {
            let class = combining_class(next);
            if previous < Some(class) && composed(current, next).is_some() {
                return true;
            }
            if class == 0 {
                break;
            }
            previous = Some(class);
            at += 1;
        }
        at += 1;
    }
    false
}

fn is_already_nfc(label: &[char]) -> bool {
    let mut previous = 0;
    label.iter().all(|&c| {
        let class = combining_class(c);
        let ordered = class == 0 || previous <= class;
        previous = class;
        ordered && !matches!(decomposed(c), Decomposed::Singleton(_))
    }) && !would_compose(label)
}

fn decompose(c: char, out: &mut Vec<char>) {
    match decomposed(c) {
        Decomposed::Default => out.push(c),
        Decomposed::Singleton(one) => decompose(one, out),
        Decomposed::Expansion(first, second) => {
            decompose(first, out);
            out.push(second);
        }
    }
}

fn normalize(label: Vec<char>) -> Vec<char> {
    if is_already_nfc(&label) {
        return label;
    }
    let mut apart = Vec::with_capacity(label.len());
    label.into_iter().for_each(|c| decompose(c, &mut apart));
    for marks in apart.chunk_by_mut(|&a, &b| combining_class(a) != 0 && combining_class(b) != 0) {
        marks.sort_by_key(|&c| combining_class(c));
    }

    let mut out: Vec<char> = Vec::with_capacity(apart.len());
    let mut starter = None;
    let mut previous = None;
    for c in apart {
        let class = combining_class(c);
        if let Some(at) = starter
            && previous < Some(class)
            && let Some(first) = out.get_mut(at)
            && let Some(both) = composed(*first, c)
        {
            *first = both;
            continue;
        }
        if class == 0 {
            starter = Some(out.len());
            previous = None;
        } else {
            previous = Some(class);
        }
        out.push(c);
    }
    out
}

// ── Punycode ───────────────────────────────────────────────────────────────

const BASE: i32 = 36;
const T_MIN: i32 = 1;
const T_MAX: i32 = 26;

fn adapt(delta: i32, count: i32, first: bool) -> i32 {
    let mut delta = if first { delta / 700 } else { delta / 2 };
    delta += delta / count;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + 38)
}

fn threshold(k: i32, bias: i32) -> i32 {
    (k - bias).clamp(T_MIN, T_MAX)
}

fn punycode_decode(input: &str) -> Option<Vec<char>> {
    let (ascii, digits) = input.rsplit_once('-').unwrap_or(("", input));
    let mut out: Vec<char> = ascii.chars().collect();
    let mut digits = digits.chars();
    let (mut n, mut i, mut bias) = (128_i32, 0_i32, 72_i32);
    let mut left = !digits.as_str().is_empty();
    while left {
        let before = i;
        let mut weight = 1_i32;
        let mut k = BASE;
        loop {
            let digit = match digits.next()? {
                c @ 'a'..='z' => c as i32 - 'a' as i32,
                c @ '0'..='9' => c as i32 - '0' as i32 + 26,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(weight)?)?;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            weight = weight.checked_mul(BASE - t)?;
            k += BASE;
        }
        let count = i32::try_from(out.len()).ok()?.checked_add(1)?;
        bias = adapt(i - before, count, before == 0);
        n = n.checked_add(i / count)?;
        i %= count;
        // What is no character is refused by the mapping that follows.
        out.insert(i as usize, char::from_u32(n as u32)?);
        i += 1;
        left = !digits.as_str().is_empty();
    }
    // A label encoded twice.
    (!out.starts_with(&['x', 'n', '-', '-'])).then_some(out)
}

fn punycode_encode(label: &[char], out: &mut String) -> Option<()> {
    let digit = |d: i32| {
        char::from(if d < 26 {
            b'a' + d as u8
        } else {
            b'0' + (d - 26) as u8
        })
    };
    out.extend(label.iter().filter(|c| c.is_ascii()));
    let basic = label.iter().filter(|c| c.is_ascii()).count() as i32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128_i32, 0_i32, 72_i32, basic);
    while (done as usize) < label.len() {
        let next = label.iter().map(|&c| c as i32).filter(|&c| c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for &c in label {
            let c = c as i32;
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, done + 1, done == basic);
                delta = 0;
                done += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(())
}

// ── What a label may hold ──────────────────────────────────────────────────

fn is_mark(c: char) -> bool {
    !within(NO_MARK, c)
        && GeneralCategoryGroup::Mark.contains(CodePointMapData::<GeneralCategory>::new().get(c))
}

/// `None` for a character without a direction.
fn direction(c: char) -> Option<BidiClass> {
    if within(NONSPACING, c) {
        return Some(BidiClass::NonspacingMark);
    }
    (!within(NO_DIRECTION, c)).then(|| CodePointMapData::<BidiClass>::new().get(c))
}

/// The first joiner decides about the whole label, its direction included.
fn joiner_verdict(label: &[char]) -> Option<bool> {
    let at = label
        .iter()
        .position(|c| matches!(c, '\u{200c}' | '\u{200d}'))?;
    let (before, rest) = label.split_at(at);
    if before.last().is_some_and(|&c| within(VIRAMA, c)) {
        return Some(true);
    }
    let after = rest.get(1..).unwrap_or_default();
    Some(
        rest.first() == Some(&'\u{200c}')
            && before
                .iter()
                .any(|&c| within(JOINS_LEFT, c) || within(JOINS_BOTH, c))
            && after
                .iter()
                .any(|&c| within(JOINS_RIGHT, c) || within(JOINS_BOTH, c)),
    )
}

/// The rules of RFC 5893 for a label with a right-to-left character in it. Those characters in
/// one label ask nothing of the others.
fn direction_allows(label: &[char]) -> bool {
    use BidiClass as B;
    let directions: Vec<Option<B>> = label.iter().map(|&c| direction(c)).collect();
    let Some(last) = directions
        .iter()
        .rposition(|d| *d != Some(B::NonspacingMark))
    else {
        return false;
    };
    let holds = |class| directions.contains(&Some(class));
    if !(holds(B::RightToLeft) || holds(B::ArabicLetter) || holds(B::ArabicNumber)) {
        return true;
    }
    let neutral = |d: &Option<B>| {
        matches!(
            *d,
            Some(
                B::EuropeanNumber
                    | B::EuropeanSeparator
                    | B::CommonSeparator
                    | B::EuropeanTerminator
                    | B::OtherNeutral
                    | B::BoundaryNeutral
                    | B::NonspacingMark
            )
        )
    };
    match directions.first().copied().flatten() {
        // A left-to-right label may not hold the character that brought it here.
        Some(B::RightToLeft | B::ArabicLetter) => {
            let right = |d: &Option<B>| {
                matches!(*d, Some(B::RightToLeft | B::ArabicLetter | B::ArabicNumber))
            };
            directions.iter().all(|d| neutral(d) || right(d))
                && directions
                    .get(last)
                    .is_some_and(|d| right(d) || *d == Some(B::EuropeanNumber))
                && !(holds(B::EuropeanNumber) && holds(B::ArabicNumber))
        }
        _ => false,
    }
}

fn is_label_valid(label: &[char]) -> bool {
    if label.first().is_some_and(|&c| is_mark(c)) {
        return false;
    }
    joiner_verdict(label).unwrap_or_else(|| direction_allows(label))
}

/// Whether what a punycode label stands for is what it would be mapped to.
fn holds_its_own_form(punycode: &str) -> bool {
    punycode_decode(punycode).is_some_and(|label| {
        !label.iter().all(char::is_ascii)
            && map(&label).is_some_and(|mapped| mapped == label)
            && normalize(label.clone()) == label
            && is_label_valid(&label)
    })
}

/// ASCII is only lower-cased, so a name that merely looks like punycode (`xn--a`) passes where
/// every label is ASCII.
///
/// `written` is the name before its percent signs were decoded: one that needs no conversion
/// may be of any length.
#[allow(clippy::disallowed_methods)] // The limit is in bytes.
pub(super) fn domain_to_ascii(domain: &str, written: &str) -> Option<String> {
    let as_is = |b: u8| b.is_ascii_graphic() && !b.is_ascii_uppercase() && b != b'%';
    if domain.len() > MAX_BYTES && !(written.bytes().all(as_is) && !written.contains("xn-")) {
        return None;
    }
    if domain.is_ascii() {
        return Some(domain.to_ascii_lowercase());
    }
    let mapped = normalize(map(&domain.chars().collect::<Vec<_>>())?);
    let mut out = String::with_capacity(mapped.len());
    for (i, label) in mapped.split(|&c| c == '.').enumerate() {
        if i > 0 {
            out.push('.');
        }
        if label.iter().all(char::is_ascii) {
            let label: String = label.iter().collect();
            if label
                .strip_prefix("xn--")
                .is_some_and(|p| !holds_its_own_form(p))
            {
                return None;
            }
            out.push_str(&label);
        } else if !label.starts_with(&['x', 'n', '-', '-']) && is_label_valid(label) {
            out.push_str("xn--");
            punycode_encode(label, &mut out)?;
        } else {
            return None;
        }
    }
    Some(out)
}
