//! `campaign/comparison-reader.ts`: which way a figure bounds, the one place a comparison and its
//! negation are read, in a design document's own words.

use std::cell::{OnceCell, RefCell};

use sb_js::{JsError, JsString, Regex};
use sb_values::campaign::negation_scope::{Governed, negation_before};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundSide {
    Min,
    Max,
    Eq,
    /// A comparison is there and its direction cannot be told.
    Unclear,
}

impl BoundSide {
    pub fn as_str(self) -> &'static str {
        match self {
            BoundSide::Min => "min",
            BoundSide::Max => "max",
            BoundSide::Eq => "eq",
            BoundSide::Unclear => "unclear",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bound {
    pub side: BoundSide,
    /// The figure itself is outside the bound ("more than 5" excludes 5).
    pub strict: bool,
}

struct Phrases {
    side: BoundSide,
    strict: bool,
    words: &'static [&'static str],
}

/// Comparisons written before the figure.
const BEFORE: [Phrases; 5] = [
    Phrases {
        side: BoundSide::Min,
        strict: true,
        words: &[
            ">",
            r"more\s+than",
            r"greater\s+than",
            r"longer\s+than",
            r"higher\s+than",
            r"later\s+than",
            "over",
            "above",
            "beyond",
            "exceed(?:s|ed|ing)?",
            r"in\s+excess\s+of",
            r"mehr\s+als",
            "über",
            r"más\s+de",
            r"por\s+encima\s+de",
            r"plus\s+de",
        ],
    },
    Phrases {
        side: BoundSide::Max,
        strict: true,
        words: &[
            "<",
            r"less\s+than",
            r"fewer\s+than",
            r"shorter\s+than",
            r"lower\s+than",
            r"earlier\s+than",
            "under",
            "below",
            "beneath",
            r"weniger\s+als",
            "unter",
            r"menos\s+de",
            r"por\s+debajo\s+de",
            r"moins\s+de",
        ],
    },
    Phrases {
        side: BoundSide::Min,
        strict: false,
        words: &[
            "≥",
            ">=",
            r"at\s+least",
            "minimum",
            r"min\.?",
            r"en\s+az",
            "asgari",
            "mindestens",
            "wenigstens",
            r"al\s+menos",
            r"como\s+mínimo",
            r"au\s+moins",
            r"au\s+minimum",
        ],
    },
    Phrases {
        side: BoundSide::Max,
        strict: false,
        words: &[
            "≤",
            "<=",
            r"at\s+most",
            r"up\s+to",
            "maximum",
            r"max\.?",
            "within",
            r"en\s+fazla",
            r"en\s+çok",
            "azami",
            "höchstens",
            "maximal",
            r"bis\s+zu",
            r"como\s+máximo",
            "hasta",
            r"au\s+plus",
            r"au\s+maximum",
            "jusqu['’]à",
        ],
    },
    Phrases {
        side: BoundSide::Eq,
        strict: false,
        words: &[
            "==",
            "=",
            "exactly",
            "precisely",
            r"tam\s+olarak",
            "tam",
            "genau",
            "exactamente",
            "exactement",
        ],
    },
];

/// What may stand between the words and the figure: "a minimum duration of about 90".
const FILLER: &str = r"(?:\s*(?:of|duration|length|time|for|a|an|full|about|around|roughly|approximately|only|just)(?![\p{L}])|\s*[~≈%])*\s*";

/// A unit or counted noun standing between the figure and what follows it, with any case suffix.
const UNIT_AFTER: &str = r"(?:['’]\p{L}+)?(?:\s*(?:%|fps|frames?\s+per\s+second|ms|sn|s|secs?|seconds?|min(?:ute)?s?|hours?|levels?|stages?|kare|saniye\p{L}*|dakika\p{L}*|bölüm\p{L}*|seviye\p{L}*)(?![\p{L}])(?:['’]\p{L}+)?)?";
/// Not the prefix of the NEXT figure: in "12 levels at least 3 of which…" "at least" belongs to 3.
const NOT_BEFORE_A_FIGURE: &str = r"(?![\p{L}])(?!\s*(?:of\s+)?\d)";

/// Turkish: the comparison follows the figure and its verb may negate it.
const TURKISH_ABLATIVE: &str =
    r"(?:['’]?[dt][ae]n|(?:['’]\p{L}+)?\s*[\p{L}%]+?['’]?[dt][ae]n)\s+(?:daha\s+)?";

fn regex(source: &str, flags: &str) -> Result<Regex, JsError> {
    Regex::new(source, flags)
}

struct Patterns {
    before: Vec<Regex>,
    opens_the_next_bound: Regex,
    after: Vec<(BoundSide, Regex)>,
    joined: Regex,
    turkish: Vec<(BoundSide, Regex)>,
    turkish_pass: Regex,
    turkish_negative: Regex,
    turkish_negative_beside: Regex,
    turkish_clause_end: Regex,
    gold: Regex,
}

impl Patterns {
    fn new() -> Result<Self, JsError> {
        let mut symbol = regex(r"^[<>≤≥=]", "u")?;
        let mut before = Vec::with_capacity(BEFORE.len());
        for p in &BEFORE {
            let mut words = Vec::with_capacity(p.words.len());
            for w in p.words {
                symbol.set_last_index(0);
                words.push(if symbol.test(w)? {
                    (*w).to_owned()
                } else {
                    format!(r"(?<![\p{{L}}\p{{N}}_]){w}")
                });
            }
            before.push(regex(&format!("(?:{}){FILLER}$", words.join("|")), "iu")?);
        }
        let all_words: Vec<&str> = BEFORE
            .iter()
            .flat_map(|p| p.words.iter().copied())
            .collect();
        // "60 seconds and UP TO 4 players": the words after "and" open the next figure's bound.
        let opens_the_next_bound = regex(
            &format!(
                r"^(?:(?:up\s+to|(?:more|greater|higher|longer)\s+than)(?!\p{{L}})|(?:{}){FILLER}\d)",
                all_words.join("|")
            ),
            "iu",
        )?;
        let suffix = |body: &str| regex(&format!(r"^{UNIT_AFTER}\s*(?:{body})"), "iu");
        let after = vec![
            (
                BoundSide::Min,
                suffix(&format!(
                    r"(?:(?:or|and)\s+(?:more|higher|above|over|greater|longer|up)|at\s+least|minimum){NOT_BEFORE_A_FIGURE}"
                ))?,
            ),
            (
                BoundSide::Max,
                suffix(&format!(
                    r"(?:or\s+(?:fewer|less|lower|below|under|shorter)|at\s+most|maximum|max|tops){NOT_BEFORE_A_FIGURE}"
                ))?,
            ),
            (
                BoundSide::Min,
                suffix(
                    r"(?:ve\s+(?:üzeri|üstü|yukarısı)|(?:veya|ya\s+da)\s+daha\s+(?:fazla|çok|uzun|yüksek))(?!\p{L})",
                )?,
            ),
            (
                BoundSide::Max,
                suffix(
                    r"(?:ve\s+(?:altı|aşağısı)|(?:veya|ya\s+da)\s+daha\s+(?:az|kısa|düşük))(?!\p{L})",
                )?,
            ),
            (
                BoundSide::Max,
                suffix(r"(?:nicht|niemals|nie)\s+überschreiten")?,
            ),
            (
                BoundSide::Min,
                suffix(r"(?:nicht|niemals|nie)\s+unterschreiten")?,
            ),
        ];
        let joined = suffix(r"(?:or|and)\s+")?;
        let turkish_noun = format!(r"{UNIT_AFTER}(?:\s+(?:sınır|değer)\p{{L}}*)?\s+");
        let turkish = vec![
            (
                BoundSide::Min,
                regex(
                    &format!(r"^{TURKISH_ABLATIVE}(?:fazla|çok|uzun|yüksek|büyük|geç)(?!\p{{L}})"),
                    "iu",
                )?,
            ),
            (
                BoundSide::Max,
                regex(
                    &format!(r"^{TURKISH_ABLATIVE}(?:az|kısa|düşük|küçük|erken)(?!\p{{L}})"),
                    "iu",
                )?,
            ),
            (
                BoundSide::Min,
                regex(
                    &format!(r"^{turkish_noun}(?:üstün|üzerin)(?:de(?!n)|e)\p{{L}}*"),
                    "iu",
                )?,
            ),
            (
                BoundSide::Max,
                regex(&format!(r"^{turkish_noun}altın[ad]\p{{L}}*"), "iu")?,
            ),
        ];
        Ok(Self {
            before,
            opens_the_next_bound,
            after,
            joined,
            turkish,
            // "geçmemeli", "aşamaz": to pass the figure, denied. Not "aşama", a stage.
            turkish_pass: regex(
                &format!(
                    r"^{UNIT_AFTER}\s+(?=(?!aşama(?![zm]))(?:geç|aş)(?:[ae]?m[ae]z|m[ae](?:l[ıi]|m[ae]|s[ıi]|d[ae]n|y[ae]|y[ıi]n)))"
                ),
                "iu",
            )?,
            // A negative verb on any stem, or "değil". Never "olmalı" or "olması".
            turkish_negative: regex(
                r"(?<!\p{L})(?:\p{L}{2,}?(?:m[ae]z(?!\p{L})|m[ae]zl[ae]r(?!\p{L})|m[ae]m[ae](?:l[ıi]|s[ıi])|m[ae]s[ıi]n(?:l[ae]r)?(?!\p{L})|m[ae]y(?:[ae]c[ae]|[ıi]n)|m[ıiuü]yor)\p{L}*|değil\p{L}*)",
                "iu",
            )?,
            // "düşmeden", "kısa olmayan": negative only as the comparison's own verb.
            turkish_negative_beside: regex(
                r"^\s*(?:asla\s+)?\p{L}{2,}?(?:m[ae]d[ae]n|m[ae]yan|m[ae]yen|m[ae]ks[ıi]z[ıi]n)(?!\p{L})",
                "iu",
            )?,
            // Where the comparison's clause ends.
            turkish_clause_end: regex(
                r"[.;,!?\n]|\d|(?<!\p{L})(?:ise|alan|olan|kalan|ama|fakat|ancak|çünkü|\p{L}+(?:[ıiuüae]rs[ae]|[ıiuü]nc[ae]|rken))(?!\p{L})|(?<=(?<!\p{L})(?:olur|sürer|kalır|çalışır|çıkar|geçer|gelir|aşar|düşer|\p{L}+(?:m[ae]l[ıi]|yor|[ae]c[ae]k|[ıiuü]l[ıi]r))\s+)ve(?!\p{L})",
                "iu",
            )?,
            // "30 altına satılır" sells for thirty gold.
            gold: regex(r"^\s+altına(?!\s+(?:asla\s+)?(?:düş|in))", "iu")?,
        })
    }

    fn turkish_after(&mut self, after: &[u16]) -> Result<Option<Bound>, JsError> {
        if self.gold.engine().try_test(after)? {
            return Ok(None);
        }
        let mut found: Option<(BoundSide, &[u16])> = None;
        for (side, re) in &mut self.turkish {
            if let Some(m) = re.engine().try_exec(after)? {
                found = Some((*side, after.get(m.end - m.index..).unwrap_or_default()));
                break;
            }
        }
        if found.is_none()
            && let Some(pass) = self.turkish_pass.engine().try_exec(after)?
        {
            found = Some((
                BoundSide::Min,
                after.get(pass.end - pass.index..).unwrap_or_default(),
            ));
        }
        let Some((side, rest)) = found else {
            return Ok(None);
        };
        let end = self.turkish_clause_end.engine().try_exec(rest)?;
        let clause = end.map_or(rest, |m| rest.get(..m.index).unwrap_or_default());
        if !self.turkish_negative.engine().try_test(clause)?
            && !self.turkish_negative_beside.engine().try_test(clause)?
        {
            return Ok(Some(Bound { side, strict: true }));
        }
        Ok(Some(Bound {
            side: if side == BoundSide::Min {
                BoundSide::Max
            } else {
                BoundSide::Min
            },
            strict: false,
        }))
    }

    fn read(&mut self, before: &[u16], after: &[u16]) -> Result<Option<Bound>, JsError> {
        let mut found: Option<(BoundSide, bool, usize)> = None;
        for (p, re) in BEFORE.iter().zip(&mut self.before) {
            let at = re.engine().try_exec(before)?.map(|m| m.index);
            // The longest phrase is the one that starts first: ">=" before "=".
            if let Some(at) = at
                && found.is_none_or(|(_, _, first)| at < first)
            {
                found = Some((p.side, p.strict, at));
            }
        }
        if let Some((side, strict, at)) = found {
            let head = JsString::from_units(before.get(..at).unwrap_or_default().to_vec());
            let denial = negation_before(&head, Governed::Bound);
            if denial.negated && side != BoundSide::Eq && strict {
                let side = if side == BoundSide::Min {
                    BoundSide::Max
                } else {
                    BoundSide::Min
                };
                return Ok(Some(Bound {
                    side,
                    strict: false,
                }));
            }
            // "not at least 5" says neither which way nor how far.
            if denial.negated && denial.adjacent {
                return Ok(Some(Bound {
                    side: BoundSide::Unclear,
                    strict: false,
                }));
            }
            return Ok(Some(Bound { side, strict }));
        }
        if let Some(joined) = self.joined.engine().try_exec(after)?
            && self
                .opens_the_next_bound
                .engine()
                .try_test(after.get(joined.end - joined.index..).unwrap_or_default())?
        {
            return self.turkish_after(after);
        }
        for (side, re) in &mut self.after {
            if re.engine().try_test(after)? {
                return Ok(Some(Bound {
                    side: *side,
                    strict: false,
                }));
            }
        }
        self.turkish_after(after)
    }
}

thread_local! {
    static PATTERNS: OnceCell<RefCell<Patterns>> = const { OnceCell::new() };
}

/// The bound the words around a figure put on it, or `None` when they state no comparison.
/// `before` ends where the figure starts, `after` starts where it ends.
pub fn read_bound(before: &[u16], after: &[u16]) -> Result<Option<Bound>, JsError> {
    PATTERNS.with(|cell| {
        let patterns = match cell.get() {
            Some(p) => p,
            None => {
                let built = RefCell::new(Patterns::new()?);
                cell.get_or_init(|| built)
            }
        };
        patterns.borrow_mut().read(before, after)
    })
}
