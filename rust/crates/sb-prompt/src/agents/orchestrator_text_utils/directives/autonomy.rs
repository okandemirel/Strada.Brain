//! Whether a message is an instruction to work autonomously, or to stop.
//!
//! Natural-language autonomy turns write confirmations off for 24 h and is stored in the
//! profile, so it must come from an instruction, not a mention: a whole sentence must be the
//! directive, with only courtesy words before and scope words after. The mode forms count only
//! as the message's opening sentence; a grant addressed to the assistant counts anywhere.

use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString, unicode};

use crate::js;

const LEAD: &str = r"(?:please|pls|ok(?:ay)?|alright|yes|hi|hello|hey|now|so|just|also|go\s+ahead\s+and|i\s+want\s+you\s+to|from\s+now\s+on|for\s+(?:this|the\s+rest\s+of\s+(?:this|the))\s+(?:task|session|conversation|chat|project)|l[üu]tfen|art[ıi]k|bundan\s+sonra|[şs]imdi|hemen|tamam|peki|evet|hadi|merhaba|selam|bu\s+(?:(?:g[öo]rev|i[şs]|oturum|konu[şs]ma|proje)\s+i[çc]in|g[öo]revde|oturumda|konu[şs]mada|projede))";
const TAIL: &str = r"(?:please|now|right\s+now|from\s+now\s+on|for\s+(?:this|the\s+rest\s+of\s+(?:this|the))\s+(?:task|session|conversation|chat|project)|l[üu]tfen|art[ıi]k|hemen|[şs]imdi|bundan\s+sonra|bu\s+(?:g[öo]rev|i[şs]|oturum|konu[şs]ma|proje)\s+i[çc]in)";
const JOIN: &str = r"(?:\s*,\s*|\s+)(?:and\s+then|and|then|ve|sonra|ard[ıi]ndan)\s+|\s*,\s*";
const GRANT: &str = r"(?:you\s+have|i\s+give\s+you|i\s+grant\s+you)\s+full\s+(?:autonomy|authority)|sana\s+tam\s+yetki\s+ver(?:iyorum|dim)|tam\s+yetkilisin|tam\s+yetkiyle\s+(?:ilerle(?:yin)?|devam\s+(?:et|edin)|[çc]al[ıi][şs](?:[ıi]n)?)";
const MODE: &str = r"(?:enable|activate|turn\s+on|switch\s+to|use|take)\s+full\s+(?:autonomy|authority)|tam\s+yetki\s+ver(?:iyorum|dim)|(?:enable|activate|turn\s+on|switch\s+on|switch\s+to|go\s+into|enter|use|start)\s+(?:the\s+)?(?:autonomous\s+mode|autonomy(?:\s+mode)?)|(?:turn|switch)\s+(?:the\s+)?autonomous\s+mode\s+on|go\s+(?:fully\s+)?autonomous|(?:work|proceed|continue)\s+(?:fully\s+)?autonomously|(?:otonom|autonom)(?:\s+(?:mod(?:u|unu|una|a|da|unda)?|olarak))?\s+(?:a[çc](?:[ıi]n)?|aktif\s+(?:et|edin)|aktifle[şs]tir(?:in)?|etkinle[şs]tir(?:in)?|ba[şs]lat(?:[ıi]n)?|ge[çc](?:in|elim)?|[çc]al[ıi][şs](?:[ıi]n|al[ıi]m|abilirsin(?:iz)?)?|ilerle(?:yin|yelim|yebilirsin(?:iz)?)?|devam\s+(?:et|edin))|(?:otonom|autonom)\s+mod(?:u|unu)?\s+(?:aktif|etkin|a[çc][ıi]k)\s+olsun|(?:proceed|continue|keep\s+going|go\s+ahead)\s+without\s+(?:asking(?:\s+me)?\s+for|waiting\s+for)\s+(?:approval|confirmation|permission)|(?:onay|approval|izin)\s+(?:sormadan|istemeden|beklemeden)\s+(?:ilerle(?:yin)?|devam\s+(?:et|edin)|[çc]al[ıi][şs](?:[ıi]n)?)";
/// The directive is one short sentence: longer ones are not matched at all.
pub(super) const SENTENCE_MAX_CHARS: usize = 200;
const DISABLE: &str = r"(?:\b(?:autonom|otonom|autonomous)\b.*\b(?:kapat|kapa|disable|turn\s+off|devre\s+dışı|devre\s+disi|çalışma|calisma)\b|\b(?:onay|approval)\b.*\b(?:sor|iste|ask\s+first|require)\b)";

/// A sentence that is nothing but `directive`, with the words allowed around it.
pub(super) fn sentence_re(directive: &str) -> Result<RegExp, JsError> {
    let segment = format!(r"(?:{LEAD}[\s,]+)*(?:{directive})(?:,?\s+{TAIL})*");
    RegExp::from_str(&format!("^{segment}(?:(?:{JOIN}){segment})*$"), "iu")
}

thread_local! {
    static OPENING: std::cell::OnceCell<Result<RegExp, JsError>> = const { std::cell::OnceCell::new() };
    static GRANTED: std::cell::OnceCell<Result<RegExp, JsError>> = const { std::cell::OnceCell::new() };
    static LEAD_ONLY: std::cell::OnceCell<Result<RegExp, JsError>> = const { std::cell::OnceCell::new() };
}

/// `text.normalize("NFC").replace(/İ/gu, "i")`: "İ" has no simple case folding, so `/i` never
/// matches it to "i".
pub(super) fn normalized(text: &JsString) -> Result<JsString, JsError> {
    let text = unicode::normalize_js(text, unicode::Form::Nfc);
    js::replace(&js::re("İ", "gu")?, &text, "i")
}

/// The sentences of a normalized text, each as it was cut.
pub(super) fn sentences(text: &JsString) -> Result<Vec<JsString>, JsError> {
    js::all_matches(&js::re(r"[^.!?\n]+[.!?]*", "gu")?, text)
}

/// A sentence without its closing punctuation; a "?" stays, so a question never counts.
pub(super) fn bare(sentence: &JsString) -> Result<JsString, JsError> {
    js::replace(&js::re(r"[\s.!…]+$", "u")?, &js::trim(sentence), "")
}

pub fn is_autonomy_enable_directive(text: &JsString) -> Result<bool, JsError> {
    let opening_re = OPENING.with(|c| {
        c.get_or_init(|| sentence_re(&format!("{GRANT}|{MODE}")))
            .clone()
    })?;
    let grant_re = GRANTED.with(|c| c.get_or_init(|| sentence_re(GRANT)).clone())?;
    let lead_only = LEAD_ONLY.with(|c| {
        c.get_or_init(|| RegExp::from_str(&format!(r"^{LEAD}(?:[\s,]+{LEAD})*$"), "iu"))
            .clone()
    })?;
    let mut opening = true;
    for raw in sentences(&normalized(text)?)? {
        if raw.len() > SENTENCE_MAX_CHARS {
            opening = false;
            continue;
        }
        let sentence = bare(&raw)?;
        let directive = if opening { &opening_re } else { &grant_re };
        if js::test(directive, &sentence)? {
            return Ok(true);
        }
        if !js::test(&lead_only, &sentence)? {
            opening = false;
        }
    }
    Ok(false)
}

pub(super) fn is_autonomy_disable_directive(text: &JsString) -> Result<bool, JsError> {
    js::test(&js::re(DISABLE, "iu")?, text)
}
