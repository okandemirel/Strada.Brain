//! `campaign-attached-design.ts`: its module constants.
//! Generated from the original’s own constants (`.source` and `.flags` as Node has them);
//! `tests/patterns.rs` holds them against the recorded values.

use crate::re::js_regex;

js_regex!(
    NAMES_THE_GAME_RE,
    r#"(?<![\p{L}])(?:game|oyun\p{L}*)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    WORK_ON_DOCUMENT_RE,
    r#"(?<![\p{L}])(?:fix|correct|proofread|typos?|review|summari[sz]e|summary|translate|update|edit|check|read|reword|rewrite|shorten|comment\s+on|feedback)(?![\p{L}])|(?<![\p{L}])(?:düzelt|güncelle|özet|çevir|[iİ]ncele|kontrol\s+e|gözden\s+geçir|kısalt|düzenle|yazım\s+hata|yeniden\s+yaz|oku(?:r|yun(?:uz)?|yabilir|yup)?(?![\p{L}]))"#,
    "iu"
);
pub(crate) const GENERIC_NAME_WORDS: &[&str] = &[
    "the", "gdd", "game", "design", "doc", "document", "oyun", "tasarım",
];
js_regex!(
    DROPS_NEXT_RE,
    r#"(?<![\p{L}])(?:ignore|disregard|skip|forget(?:\s+about)?|except|excluding|without|no|not|instead\s+of|rather\s+than|(?:do\s+not|don['’]?t)\s+(?:use|read|open|build|work|start))\s+(?:(?:everything|anything|all|what(?:ever)?\s+is)\s+(?:in|of|inside|from)\s+|from\s+)?(?:(?:the|that|this|my|our|these|those)\s+)?(?:(?:attached|other)\s+)?$"#,
    "u"
);
js_regex!(
    DENIED_RE,
    r#"(?<![\p{L}])(?:do\s+not|don['’]?t|never)\s+$"#,
    "u"
);
js_regex!(
    ENDS_THE_OBJECT_RE,
    r#"^(?:\s+(?:file|document|doc|attachment))?\s*(?:$|[.,;:!?)—–]|(?:and|but|then)(?![\p{L}]))"#,
    "u"
);
js_regex!(
    DROPS_PREVIOUS_RE,
    r#"^(?:['’]\p{L}+)?(?:\s+(?:dosya|belge|doküman)\p{L}*)?\s+(?:kullanma|dikkate\s+alma|yok\s*say|görmezden|hariç)"#,
    "u"
);
