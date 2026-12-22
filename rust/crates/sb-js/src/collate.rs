//! `a.localeCompare(b)` without arguments: the root collation, as ICU orders it for `en-US`.

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::{Collator, CollatorBorrowed};

static ROOT: LazyLock<Option<CollatorBorrowed<'static>>> =
    LazyLock::new(|| Collator::try_new(Default::default(), Default::default()).ok());

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    // The data is compiled in, so the collator is always there.
    ROOT.as_ref()
        .map_or_else(|| crate::cmp16(a, b), |c| c.compare(a, b))
}
