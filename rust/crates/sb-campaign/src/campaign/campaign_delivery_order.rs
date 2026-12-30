//! `campaign/campaign-delivery-order.ts`: an order to build what is attached, delivery steps
//! included. A closed vocabulary: every part of the caption must be a build, a delivery step or
//! a label, and at least one a build.

use sb_js::{JsError, trim_units};

pub(crate) use super::campaign_delivery_order_patterns::DELIVERY_STEPS_RE;
use super::campaign_delivery_order_patterns::{
    ATTACHED_RE, BUILD_RE, DELIVERY_RE, EXTENT_ONLY_RE, MAY_ELABORATE_THE_DOCUMENT_RE, POLITE_RE,
    STEP_BREAK_RE, TR_CLAUSE_RE, TR_HAS_BUILD_RE, TR_HAS_VERB_RE, TURNED_INTO_RE, WANTED_BUILT_RE,
};
use crate::re::{Rx, js_regex};
use crate::units::includes;

js_regex!(HAVE_RE, r"['’]ve(?![\p{L}])", "gu");
js_regex!(MARKS_RE, r"['’-]", "g");
js_regex!(GO_AHEAD_RE, r"(?<![\p{L}])go ahead and(?![\p{L}])", "gu");
js_regex!(SPACES_RE, r"\s+", "g");

/// Whether the caption, lower-cased and without the file's name, is an order to build and
/// deliver. `is_label` says a part only names the attachment ("here is the GDD").
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn is_delivery_order(
    caption: &[u16],
    is_label: &dyn Fn(&[Vec<u16>]) -> bool,
) -> Result<bool, JsError> {
    if includes(caption, "?") && !POLITE_RE.test(caption)? {
        return Ok(false);
    }
    let text = HAVE_RE.sub(caption, " have")?; // "I've": "ve" alone is Turkish "and"
    let text = MARKS_RE.sub(&text, " ")?;
    let text = GO_AHEAD_RE.sub(&text, " ")?;
    let mut steps = Vec::new();
    for step in STEP_BREAK_RE.split(&text)? {
        let step = SPACES_RE.sub(trim_units(&step), " ")?;
        if !step.is_empty() {
            steps.push(step);
        }
    }
    if let [only] = steps.as_slice()
        && MAY_ELABORATE_THE_DOCUMENT_RE.test(only)?
    {
        return Ok(false);
    }
    let mut builds = false;
    for step in &steps {
        let mut spaced = step.clone();
        spaced.push(u16::from(b' '));
        let turkish = TR_CLAUSE_RE.test(&spaced)? && TR_HAS_VERB_RE.test(step)?;
        if BUILD_RE.test(step)?
            || TURNED_INTO_RE.test(step)?
            || WANTED_BUILT_RE.test(step)?
            || (turkish && TR_HAS_BUILD_RE.test(step)?)
        {
            builds = true;
        } else if !turkish
            && !DELIVERY_RE.test(step)?
            && !EXTENT_ONLY_RE.test(step)?
            && !ATTACHED_RE.test(step)?
        {
            let words: Vec<Vec<u16>> = step
                .split(|&u| u == u16::from(b' '))
                .map(<[u16]>::to_vec)
                .collect();
            if !is_label(&words) {
                return Ok(false);
            }
        }
    }
    Ok(builds)
}
