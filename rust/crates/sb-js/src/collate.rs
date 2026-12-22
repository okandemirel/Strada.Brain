//! `a.localeCompare(b)` without arguments: the root collation, as ICU orders it for `en-US`.
//!
//! The compiled ICU4X data orders Han ideographs by code point, ICU4C (and so Node) by radical
//! and stroke. `collate/han.bin` (`scripts/han-order.mjs`) has Node's order: each ideograph is
//! swapped for the one whose code point stands where Node puts it, which leaves every primary
//! weight comparison as Node's, and the levels below are read from the text as it is.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::LazyLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};

fn collator(strength: Option<Strength>) -> Option<CollatorBorrowed<'static>> {
    let mut options = CollatorOptions::default();
    options.strength = strength;
    Collator::try_new(Default::default(), options).ok()
}

static ROOT: LazyLock<Option<CollatorBorrowed<'static>>> = LazyLock::new(|| collator(None));
static PRIMARY: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| collator(Some(Strength::Primary)));

/// What each character with Han primary weights is compared as.
struct Han {
    lowest: char,
    proxies: HashMap<char, Box<str>>,
}

static HAN: LazyLock<Han> = LazyLock::new(|| Han::read(include_bytes!("collate/han.bin")));

/// The order the collator itself gives ideographs: the unified block with the unified
/// compatibility ideographs first, then the extensions, each by code point.
fn by_code_point(c: &char) -> (bool, char) {
    (
        !matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'),
        *c,
    )
}

impl Han {
    fn read(data: &[u8]) -> Self {
        let number = |at: &[u8]| {
            at.iter()
                .rev()
                .fold(0_u32, |n, &byte| (n << 8) | u32::from(byte))
        };
        let (head, body) = data.split_at_checked(8).unwrap_or_default();
        let (count, variants) = head.split_at_checked(4).unwrap_or_default();
        let (count, variants) = (number(count) as usize, number(variants) as usize);
        let mut words = body.as_chunks::<3>().0.iter().map(|word| number(word));
        let mut scalar = move || words.next().and_then(char::from_u32);
        let ordered: Vec<char> = std::iter::from_fn(&mut scalar).take(count).collect();
        let mut slots = ordered.clone();
        slots.sort_unstable_by_key(by_code_point);
        let mut proxies: HashMap<char, Box<str>> = ordered
            .iter()
            .zip(&slots)
            .map(|(&c, slot)| (c, slot.to_string().into_boxed_str()))
            .collect();
        for _ in 0..variants {
            let Some(c) = scalar() else { break };
            let length = scalar().map_or(0, u32::from);
            let parts: String = (0..length)
                .filter_map(|_| scalar())
                .map(|part| {
                    proxies
                        .get(&part)
                        .map_or_else(|| part.to_string(), ToString::to_string)
                })
                .collect();
            proxies.insert(c, parts.into_boxed_str());
        }
        let lowest = proxies.keys().copied().min().unwrap_or(char::MAX);
        Han { lowest, proxies }
    }

    /// `text` with its Han characters swapped, borrowed when it has none.
    fn proxy<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !text
            .chars()
            .any(|c| c >= self.lowest && self.proxies.contains_key(&c))
        {
            return Cow::Borrowed(text);
        }
        let mut out = String::new();
        for c in text.chars() {
            match self.proxies.get(&c) {
                Some(proxy) => out.push_str(proxy),
                None => out.push(c),
            }
        }
        Cow::Owned(out)
    }
}

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    // The data is compiled in, so the collators are always there.
    let (Some(root), Some(primary)) = (ROOT.as_ref(), PRIMARY.as_ref()) else {
        return crate::cmp16(a, b);
    };
    // Every character with Han weights is past this, so most text is not looked up at all.
    let may_have_han = |text: &str| text.chars().any(|c| c >= '\u{2E80}');
    if may_have_han(a) || may_have_han(b) {
        let (proxy_a, proxy_b) = (HAN.proxy(a), HAN.proxy(b));
        if matches!(proxy_a, Cow::Owned(_)) || matches!(proxy_b, Cow::Owned(_)) {
            let order = primary.compare(&proxy_a, &proxy_b);
            if order != Ordering::Equal {
                return order;
            }
        }
    }
    root.compare(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_han_character_is_past_the_quick_check() {
        assert!(HAN.lowest >= '\u{2E80}', "{:?}", HAN.lowest);
        assert_eq!(HAN.proxies.len(), 101_997 + 1_567);
    }
}
