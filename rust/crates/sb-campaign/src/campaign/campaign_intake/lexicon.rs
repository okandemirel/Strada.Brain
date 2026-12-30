//! `campaign-intake.ts`: its module constants.
//! Generated from the original’s own constants (`.source` and `.flags` as Node has them);
//! `tests/patterns.rs` holds them against the recorded values.

use crate::re::js_regex;

js_regex!(TR_WISH_RE, r#"m[ae]k\s+isti"#, "iu");
js_regex!(
    BUILD_INTENT_RE,
    r#"(?<![\wçğıöşüÇĞİÖŞÜ])(baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan|build\s+(this|the|a|my)\s+game|make\s+(this|the|a|my)\s+game|develop\s+(this|the|a|my)\s+game|oyunu?n?u?\s+(yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun(?:u|unu)\s+(?:yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)|oyun(?:u|unu)\s+["'\x60“‘”’]*(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun\s+(yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?))(?![\wçğıöşüÇĞİÖŞÜ])"#,
    "i"
);
js_regex!(
    GDD_ACRONYM_RE,
    r#"(?:(?<![\p{L}\p{N}])(?:gdd|Gdd|GDD)|(?<=\p{Ll})(?:Gdd|GDD))s?(?![\p{L}])"#,
    "u"
);
js_regex!(
    GDD_SPELLED_RE,
    r#"(?<![\p{L}\p{N}])game[\s_-]*design[\s_-]*doc(?:ument)?s?(?![\p{L}])"#,
    "iu"
);
js_regex!(
    GDD_REFERENCES_RES_0,
    r#"(?:(?<![\p{L}\p{N}])(?:gdd|Gdd|GDD)|(?<=\p{Ll})(?:Gdd|GDD))s?(?![\p{L}])"#,
    "gu"
);
js_regex!(
    GDD_REFERENCES_RES_1,
    r#"(?<![\p{L}\p{N}])game[\s_-]*design[\s_-]*doc(?:ument)?s?(?![\p{L}])"#,
    "giu"
);
pub(crate) const GDD_REFERENCES_RES: [&crate::re::Key; 2] =
    [&GDD_REFERENCES_RES_0, &GDD_REFERENCES_RES_1];
js_regex!(
    DOCUMENT_NAME_EXTENSION_RE,
    r#"\.(?:md|markdown|txt|docx|odt|rtf|pdf|pptx|xlsx|html?|pages|gdoc|epub|doc|ppt|xls|od[ps]|key|numbers)$"#,
    "iu"
);
js_regex!(FILE_TOKEN_RE, r#"[^\s"'`“”‘’()<>,;:!?]+"#, "gu");
js_regex!(
    FILE_EXTENSION_RE,
    r#"\.(?=\p{N}*\p{L})[\p{L}\p{N}]{1,8}$"#,
    "u"
);
pub(crate) const MIN_IDEA_LENGTH: usize = 40;
js_regex!(
    A_NEW_GAME_RE,
    r#"(?<![\p{L}])(?:a|an)\s+(?:[\p{L}\p{N}-]+,?\s+){0,4}?game(?=\s*(?:$|[:.,;!?()—–])|\s+(?:where|about|in|with|like|that|which|set|called|named|from|for|featuring|based|of|end)(?![\p{L}]))|(?<![\p{L}])bir\s+(?:[\p{L}\p{N}-]+,?\s+){0,4}?oyunu?(?=\s*(?:$|[:.,;!?()—–])|\s+(?:istiyor|yap|geliştir|tasarla|kodla|yaz|olsun|hayal))|^\s*(?:(?:şu|bu)\s+)?oyunu?\s+(?:yap|geliştir|kodla|yaz)\p{L}*\s*:"#,
    "iu"
);
js_regex!(
    QUOTED_DOCUMENT_PATH_RE,
    r#"(?:^|[\s(:])["'\x60“‘]([^"'\x60“”‘’\n]+\.(?:md|markdown|txt|docx|odt|rtf|pdf|pptx|xlsx))["'\x60”’]"#,
    "giu"
);
js_regex!(
    DOCUMENT_PATH_RE,
    r#"(?:^|[\s"'\x60(:“‘<])((?:[a-z]:[\\/]|[\\/])?(?:[\p{L}\p{N}_.~+&@-]+[\\/])*[\p{L}\p{N}_.~+&@-]+(?:\s?\([\p{L}\p{N}_. -]{1,24}\))?\.(?:md|markdown|txt|docx|odt|rtf|pdf|pptx|xlsx))(?=$|[\s"'\x60),.:;!?”’>#])"#,
    "giu"
);
js_regex!(
    LINK_RE,
    r#"(?:^|[\s"'`(:“‘<])((?:https?|ftp|file):\/\/[^\s"'`<>()“”‘’]+)"#,
    "giu"
);
pub(crate) const SENTENCE_PUNCTUATION: &str = r#".,;:!?"#;
js_regex!(
    NAME_TOKEN_RE,
    r#"(?:^|[\s"'\x60(:“‘<])((?:[a-z]:[\\/])?(?!\[)[^\s"'\x60“”‘’()<>:,;!?]*[^\s"'\x60“”‘’()<>:,;!?.])(?=$|[\s"'\x60),.:;!?”’>])"#,
    "giu"
);
js_regex!(
    GDD_ENDS_NAME_RE,
    r#"[\p{L}\p{N}][_-]?(?:gdd|game[_-]*design[_-]*doc(?:ument)?)s?(?:[_-]?v?\d+)?$|^(?:gdd|game[_-]*design[_-]*doc(?:ument)?)s?_"#,
    "iu"
);
pub(crate) const NOT_A_DESIGN_WORDS: &[&str] = &[
    "style",
    "styles",
    "stylesheet",
    "styleguide",
    "stil",
    "changelog",
    "license",
    "licence",
    "contributing",
];
pub(crate) const BUILD_INSTRUCTION_WORDS: &[&str] = &[
    "build",
    "builds",
    "release",
    "releases",
    "deploy",
    "deployment",
    "ci",
    "checklist",
    "packaging",
    "compile",
];
js_regex!(
    SPLIT_PATH_HEAD_RE,
    r#"(?:^|[\s"'`(:“‘])((?:[a-z]:[\\/]|[\\/]|~[\\/])?(?:[\p{L}\p{N}_.~-]+[\\/])+[\p{L}\p{N}_~-]+(?:\s+(?!(?:and|or|ve|veya|ile|in|from|at|the|then|to|of|for)\s)[\p{L}\p{N}_~-]+){0,3})\s+$"#,
    "iu"
);
js_regex!(
    NAME_WORD_BEFORE_RE,
    r#"(?<![^\s"'`(:“‘])(\p{Lu}[\p{L}\p{N}_~+&-]*) $"#,
    "u"
);
pub(crate) const SENTENCE_WORDS: &[&str] = &[
    "build",
    "make",
    "develop",
    "implement",
    "use",
    "using",
    "read",
    "open",
    "see",
    "follow",
    "following",
    "please",
    "game",
    "the",
    "this",
    "that",
    "my",
    "our",
    "a",
    "an",
    "in",
    "from",
    "at",
    "per",
    "of",
    "for",
    "to",
    "and",
    "or",
    "with",
    "it",
    "is",
    "now",
    "then",
    "so",
    "ok",
    "okay",
    "hey",
    "hi",
    "also",
    "just",
    "bu",
    "şu",
    "oyunu",
    "oyun",
    "yap",
    "ve",
    "ile",
    "lütfen",
    "tasarım",
];
js_regex!(
    LEADS_INTO_NAME_RE,
    r#"(?:(?<![\p{L}])(?:in|from|at|per|using|following|with|of|on|the|my|our|this)\s|[:("'\x60“‘]\s*)$"#,
    "iu"
);
js_regex!(
    TOPIC_SUFFIX_RE,
    r#"^(?:['’]|\s+(?:oyun|dosya|belge|ile)(?![\p{L}]))"#,
    "iu"
);
pub(crate) const BEFORE_WINDOW: usize = 256;
js_regex!(
    WHOLE_GAME_BUILD_RE,
    r#"(?<![\p{L}\p{N}_])(?:build|develop)\s+(?:this|the|a|my)\s+game(?![\p{L}\p{N}_'’])(?!\s+(?:further|more|beyond|better)(?![\p{L}]))|(?<![\p{L}\p{N}_])make\s+(?:this|the|a|my)\s+game(?=(?:\s*\([^()\n]*\))?(?:\s*(?:$|[:.,;!?)—–])|\s+(?:in|from|at|per|using|with|following|about|where|set|called|named|that|which|for|exactly|fully|completely|(?:described|defined|outlined|specified|documented|written)\s+in|based\s+on|according\s+to|as\s+(?:described|specified|defined|outlined|written)|end[- ]?to[- ]?end)(?![\p{L}])))|(?<![\p{L}\p{N}_])(?:build|implement)\s+(?:the|this|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?)(?![\p{L}\p{N}_'’])(?=\s*(?:$|[:.,;!?()—–]|-\s)|\s+(?:in|at|from|per|for|on|with|now|please|fully|completely|exactly|today|first|as|and|then|so|end[- ]?to[- ]?end|from\s+scratch)(?![\p{L}]))|(?<![\p{L}\p{N}_])GDD['’]y[iı](?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:uygula|hayata\s+geçir|kodla)(?![\p{L}\p{N}_])|(?<![\p{L}\p{N}_])(?:oyun(?:u|unu)?(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun(?:u|unu)(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)|oyun(?:u|unu)\s+["'\x60“‘”’]*(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?))(?![\p{L}\p{N}_])"#,
    "iu"
);
js_regex!(
    TURNS_DOWN_RE,
    r#"(?<![\p{L}])(?:not|never|dont|cannot|rather\s+than|instead\s+of|\p{L}+n['’]t)(?![\p{L}])"#,
    "giu"
);
js_regex!(
    ASKS_ABOUT_RE,
    r#"(?<![\p{L}])(?:if|unless|whether|how|why|what|which|where|when|whenever|while|every\s+time|each\s+time)(?![\p{L}])"#,
    "giu"
);
js_regex!(
    QUESTION_OPENER_RE,
    r#"^\s*(?:(?:hey|so|ok(?:ay)?|wait|well|also|now)\s+)*(?:should|shall|did|does|do|is|are|was|were|am|have|has|had|may|might|must|(?:can|could|would|will)(?!\s+(?:you|u|ya)(?![\p{L}])))(?![\p{L}])"#,
    "iu"
);
js_regex!(
    DANGLING_NOT_RE,
    r#"(?<![\p{L}])(?:not|never|dont|\p{L}+n['’]t)\s*[,—–(]"#,
    "giu"
);
js_regex!(
    POLITE_REQUEST_RE,
    r#"^\s*(?:(?:hey|hi|ok(?:ay)?|so|now|alright|also|well)[\s,!]+)*(?:(?:please|pls|plz|kindly|lütfen)(?![\p{L}])|(?:(?:please|pls|plz)[\s,]+)?(?:can|could|would|will)\s+(?:you|u|ya)(?![\p{L}]))"#,
    "iu"
);
js_regex!(PAUSE_RE, r#"[,;—–]|\s-\s"#, "gu");
js_regex!(
    CLAUSE_BREAK_RE,
    r#"[,;:()[\]—–\n]|[.!?](?=\s|$)|\s-\s|(?<![\p{L}])(?:and|but|then|or|ve|ama|fakat|sonra)(?![\p{L}])"#,
    "giu"
);
js_regex!(
    SENTENCE_BREAK_RE,
    r#"[.!?](?=["'\x60”’)\]]*(?:\s|$))|\n"#,
    "gu"
);
js_regex!(
    TENTATIVE_REQUEST_RE,
    r#"^\s*(?:(?:hey|hi|hello|so|ok(?:ay)?|well|also|now)[\s,!]+)*(?:i(?:\s+was|\s+am|['’]m)?\s+wonder(?:ing)?\s+(?:if|whether)\s+(?:you|u|we)\s+(?:could|can|would|might)|(?:is|would)\s+it\s+(?:be\s+)?possible\s+(?:for\s+(?:you|us|me)\s+)?to|what\s+i(?:['’]d|\s+would)?\s+(?:want|like)\s+is\s+(?:for\s+(?:you|us)\s+)?to|(?:can|could)\s+we)(?:\s+(?:please|maybe|perhaps))?\s*$"#,
    "iu"
);
js_regex!(
    ORDER_OPENER_RE,
    r#"^[^\p{L}\p{N}]*(?:(?:hey|hi|hello|ok(?:ay)?|so|now|alright|also|well|just|then|go|please|pls|plz|kindly)[^\p{L}\p{N}]+)*(?:(?:(?:can|could|would|will)\s+(?:you|u|ya)|i(?:\s+(?:want|need|would\s+like)|['’]d\s+like)\s+you\s+to|let['’]?s|let\s+us|help\s+me(?:\s+to)?)\s+(?:(?:please|pls|plz|kindly|just|now)\s+)*)?$"#,
    "iu"
);
pub(crate) const ORDER_OPENER_MAX: usize = 80;
js_regex!(
    ENGLISH_BUILD_VERB_RE,
    r#"^(?:build|develop|make|implement)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    WHOLE_GAME_BUILDS_RE,
    r#"(?<![\p{L}\p{N}_])(?:build|develop)\s+(?:this|the|a|my)\s+game(?![\p{L}\p{N}_'’])(?!\s+(?:further|more|beyond|better)(?![\p{L}]))|(?<![\p{L}\p{N}_])make\s+(?:this|the|a|my)\s+game(?=(?:\s*\([^()\n]*\))?(?:\s*(?:$|[:.,;!?)—–])|\s+(?:in|from|at|per|using|with|following|about|where|set|called|named|that|which|for|exactly|fully|completely|(?:described|defined|outlined|specified|documented|written)\s+in|based\s+on|according\s+to|as\s+(?:described|specified|defined|outlined|written)|end[- ]?to[- ]?end)(?![\p{L}])))|(?<![\p{L}\p{N}_])(?:build|implement)\s+(?:the|this|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?)(?![\p{L}\p{N}_'’])(?=\s*(?:$|[:.,;!?()—–]|-\s)|\s+(?:in|at|from|per|for|on|with|now|please|fully|completely|exactly|today|first|as|and|then|so|end[- ]?to[- ]?end|from\s+scratch)(?![\p{L}]))|(?<![\p{L}\p{N}_])GDD['’]y[iı](?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:uygula|hayata\s+geçir|kodla)(?![\p{L}\p{N}_])|(?<![\p{L}\p{N}_])(?:oyun(?:u|unu)?(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun(?:u|unu)(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)|oyun(?:u|unu)\s+["'\x60“‘”’]*(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?))(?![\p{L}\p{N}_])"#,
    "giu"
);
js_regex!(
    BUILD_INTENTS_RE,
    r#"(?<![\wçğıöşüÇĞİÖŞÜ])(baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan|build\s+(this|the|a|my)\s+game|make\s+(this|the|a|my)\s+game|develop\s+(this|the|a|my)\s+game|oyunu?n?u?\s+(yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun(?:u|unu)\s+(?:yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)|oyun(?:u|unu)\s+["'\x60“‘”’]*(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun\s+(yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?))(?![\wçğıöşüÇĞİÖŞÜ])"#,
    "gi"
);
js_regex!(
    BUILD_REPORTED_RE,
    r#"^\s+(?:in|from|at|per|using|following|with)(?:\s*["'\x60“‘]?\s{3,}["'\x60”’]?|\s+(?:the|this|that|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?|design(?:\s+doc(?:ument)?)?))\s+(?:fail(?:s|ed)|crash(?:es|ed)|breaks|freezes|hangs|(?:doesn|didn|won|isn)['’]?t|(?:does|did|will|is)\s+not)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    GAME_MADE_INTO_RE,
    r#"^\s+(?:in|from|at|per|using|following|with)(?:\s*["'\x60“‘]?\s{3,}["'\x60”’]?|\s+(?:the|this|that|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?|design(?:\s+doc(?:ument)?)?))\s+(?:faster|slower|better|harder|easier|smoother|bigger|smaller|longer|shorter|more|less|run)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    TR_MADE_INTO_OR_FIXED_RE,
    r#"(?<![\p{L}])(?:daha\s+\p{L}+\s+(?:olsun|yap|olmalı)|düzelt(?:\p{L}*)?|onar(?:\p{L}*)?|hızlandır(?:\p{L}*)?|iyileştir(?:\p{L}*)?|optimize\s+et(?:\p{L}*)?)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    BUILDS_FROM_NEXT_RE,
    r#"(?:(?<![\p{L}\p{N}_])(?:build|develop|make)\s+(?:this|the|a|my)\s+game(?![\p{L}\p{N}_'’])|(?<gdd>(?<![\p{L}\p{N}_])(?:build|implement)\s+(?:the|this|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?)(?![\p{L}\p{N}_'’])|(?<![\p{L}\p{N}_])GDD['’]y[iı](?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:uygula|hayata\s+geçir|kodla)(?![\p{L}\p{N}_]))|(?<![\p{L}\p{N}_])(?:oyun(?:u|unu)?(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|oyun(?:u|unu)(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)|oyun(?:u|unu)\s+["'\x60“‘”’]*(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?))(?![\p{L}\p{N}_]))(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))*(?:\s*[:(]|\s+(?:in|from|at|per|using|following|with|(?:described|defined|outlined|specified|documented|written)\s+in|based\s+on|according\s+to|as\s+(?:described|specified|defined|outlined|written)\s+in))(?:\s+(?:the|this|that|my|our))?(?:\s+(?:(?<calledGdd>GDD|game\s+design\s+doc(?:ument)?)|design(?:\s+doc(?:ument)?)?|document|doc|spec(?:ification)?|file)(?:\s+(?:at|in)|\s*:)?)?\s*["'\x60“‘(<]?$"#,
    "iu"
);
js_regex!(
    BUILDS_FROM_PREVIOUS_RE,
    r#"^["'\x60”’)]*\s*(?:[:—–]|\s-)\s*(?:(?:now|please|so|ok(?:ay)?|then)[\s,]+)*((?<![\p{L}\p{N}_])(?:build|develop|make)\s+(?:this|the|a|my)\s+game(?![\p{L}\p{N}_'’])|(?<![\p{L}\p{N}_])(?:build|implement)\s+(?:the|this|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?)(?![\p{L}\p{N}_'’]))(?:\s+(?:(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan)|from\s+(?:it|this|that)|now|please))*\s*(?:[.!]|$)"#,
    "iu"
);
js_regex!(
    GAME_IN_PREVIOUS_RE,
    r#"^(?:['’](?:[dt][ae]ki|[dt][ae]n|y?[ae]\s+göre|y?[ıiuü]\s+kullanarak)|\s+(?:dosya|belge|doküman|döküman)s[ıi]n(?:[dt][ae]ki|[dt][ae]n|[ae]\s+göre|[ıi]\s+kullanarak)|\s+içindeki|\s+ile)?\s+(?:bu\s+|şu\s+)?oyun(?:u|unu)(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)(?![\p{L}\p{N}_])"#,
    "iu"
);
js_regex!(
    GAME_BEFORE_RE,
    r#"(?<![\p{L}\p{N}_])(?:bu\s+|şu\s+)?oyun(?:u|unu)\s+["'\x60“‘]?$"#,
    "iu"
);
js_regex!(
    BY_DOCUMENT_AFTER_RE,
    r#"^["'\x60”’]?(?:['’](?:y?[ae]\s+göre|[dt][ae]n)|\s+(?:dosya|belge|doküman|döküman)s[ıi]n(?:[ae]\s+göre|[dt][ae]n))(?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:(?:yap(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yaz(?:ın(?:ız)?|ıver(?:in)?|alım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?|yazar\s+mısın(?:ız)?|geliştir(?:in(?:iz)?|elim|sene|mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz))?|inşa\s+(?:et|edin(?:iz)?|edelim|etsene|et(?:mek\s+isti(?:yorum|yoruz)|men(?:iz)?i\s+isti(?:yorum|yoruz)))|kodla(?:yın(?:ız)?|yalım|sana|mak\s+isti(?:yorum|yoruz)|man(?:ız)?ı\s+isti(?:yorum|yoruz))?)|yapar\s+mısın(?:ız)?|yapabilir\s+misin(?:iz)?)(?![\p{L}\p{N}_])"#,
    "iu"
);
js_regex!(
    GDD_NAMES_NEXT_RES_0,
    r#"(?:(?:(?<![\p{L}\p{N}])(?:gdd|Gdd|GDD)|(?<=\p{Ll})(?:Gdd|GDD))s?(?![\p{L}]))(?:['’]\p{L}+)?(?:\s+(?:dosya(?:sı)?|belge(?:si)?|file|document|doc))?(?:\s+(?:is\s+(?:at|in)|at|in|is)|\s*[:=(—–-])?\s*["'\x60“‘(<]?$"#,
    "u"
);
js_regex!(
    GDD_NAMES_NEXT_RES_1,
    r#"(?:(?<![\p{L}\p{N}])game[\s_-]*design[\s_-]*doc(?:ument)?s?(?![\p{L}]))(?:['’]\p{L}+)?(?:\s+(?:dosya(?:sı)?|belge(?:si)?|file|document|doc))?(?:\s+(?:is\s+(?:at|in)|at|in|is)|\s*[:=(—–-])?\s*["'\x60“‘(<]?$"#,
    "iu"
);
pub(crate) const GDD_NAMES_NEXT_RES: [&crate::re::Key; 2] =
    [&GDD_NAMES_NEXT_RES_0, &GDD_NAMES_NEXT_RES_1];
js_regex!(
    DESIGN_NAMES_NEXT_RE,
    r#"(?:^|[,;:(—–]\s*|[.!?]\s+|(?<![\p{L}])(?:and|ve)\s+)(?:(?:the|its|our|my)\s+)?(?:(?:game\s+)?design(?:\s+(?:doc(?:ument)?|file|spec))?\s*(?:(?:is|lives|sits)(?:\s+(?:in|at))?|at|in|[:=—–])|(?:oyunun\s+)?tasarım(?:ı)?(?:\s+(?:dosyası|belgesi))?\s*[:=—–]?)\s*["'\x60“‘(<]?$"#,
    "iu"
);
js_regex!(
    NAMED_TOGETHER_RE,
    r#"^\s*["'`”’)]?\s*(?:,\s*(?:(?:and|or|ve|veya)\s+)?|\s+(?:and|or|ve|veya|&|\+)\s+)["'`“‘(]?$"#,
    "iu"
);
js_regex!(
    TURNS_AWAY_BEFORE_RE,
    r#"(?<![\p{L}])(?:ignore|skip|except|excluding|without|no|forget|disregard|lost|deleted|removed|misplaced)(?![\p{L}])"#,
    "giu"
);
js_regex!(
    TURNS_AWAY_AFTER_RE,
    r#"(?<![\p{L}])(?:outdated|obsolete|deprecated|superseded|stale|old|wrong|retired|ignored?|eski|geçersiz|değil|yerine|hariç|kullanma\p{L}*|görmezden|dikkate\s+alma\p{L}*|yok|olmadan|unut\p{L}*|(?<=['’])s[ıiuü]z)(?![\p{L}])"#,
    "giu"
);
js_regex!(
    NOT_THERE_AFTER_RE,
    r#"(?<![\p{L}])(?:\p{L}+n['’]t|(?:is|are|was|were|has|have|had|does|do|did)\s+not|never|lost|deleted|removed|missing|gone|\p{L}+m[ae](?:d[ıi]|m[ıi]ş)\p{L}*|kayıp|kayb(?:ol|et)\p{L}*|sil(?:in|di)\p{L}*)(?![\p{L}])"#,
    "giu"
);
js_regex!(BESIDE_A_COLON_RE, r#"^[\s"'\x60“”‘’(<>]*$"#, "u");
js_regex!(
    ENDS_ITS_CLAUSE_RE,
    r#"^["'\x60”’>]*(?:#[^\s,;)]*)?(?:['’]\p{L}+)?(?:[^\S\n]+(?:(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan)|now|please|lütfen|hemen|şimdi|içinde|for\s+(?:android|ios|iphone|ipad|mobile|pc|mac(?:os)?|windows|linux|desktop|web(?:gl)?|the\s+web|browsers?|steam|switch|consoles?|me|us))(?![\p{L}]))*[^\S\n]*(?:$|[\n.!?,;)—–]|-\s|(?:and|then|but|or|ve|sonra|ama|fakat)(?![\p{L}]))"#,
    "iu"
);
js_regex!(
    DEFECT_REPORTED_RE,
    r#"(?:\b(?:it|that|this|the\s+(?:game|build|app|apk|player|scene|editor)|everything|nothing)\b[^.!?\n]{0,60}?\b(?:crash(?:es|ed|ing)?|fail(?:s|ed|ing)?|freez(?:es|ed|ing)|hangs?|hung|break(?:s|ing)?|broke(?:n)?|errors?\s+out|won['’]?t\s+(?:start|build|open|run|compile)|does(?:n['’]?t| not)\s+(?:start|build|open|run|compile|work))\b|(?<![\p{L}])(?:çöküyor|çöktü|çökme|donuyor|dondu|açılmıyor|çalışmıyor|derlenmiyor|başarısız\s+oluyor|hata\s+(?:veriyor|alıyorum|var))(?![\p{L}]))"#,
    "iu"
);
pub(crate) const DESIGN_WORDS: &[&str] = &[
    "design",
    "gamedesign",
    "tasarım",
    "tasarımı",
    "tasarim",
    "tasarimi",
];
pub(crate) const GAME_WORDS: &[&str] = &["game", "oyun", "oyunun"];
pub(crate) const DOCUMENT_WORDS: &[&str] =
    &["doc", "document", "belge", "belgesi", "doküman", "dokümanı"];
js_regex!(
    SAYS_WHAT_IT_HOLDS_RE,
    r#"^["'\x60”’)]*\s*(?:\(\s*(?:it|this|that)\s+)?(?:is|was|has|have|holds?|contains?|carries|covers|describes?|documents?|spells\s+out|sets\s+out|lays\s+out|says)(?![\p{L}])"#,
    "iu"
);
js_regex!(
    BUILDS_THE_GDD_RE,
    r#"(?<![\p{L}\p{N}_])(?:build|implement)\s+(?:the|this|my|our)\s+(?:GDD|game\s+design\s+doc(?:ument)?)(?![\p{L}\p{N}_'’])|(?<![\p{L}\p{N}_])GDD['’]y[iı](?:\s+(?:baştan\s+sona|end[- ]?to[- ]?end|from\s+scratch|sıfırdan))?\s+(?:uygula|hayata\s+geçir|kodla)(?![\p{L}\p{N}_])"#,
    "giu"
);
js_regex!(
    INLINE_DESIGN_MARKER_RES_0,
    r#"(?:(?:(?<![\p{L}\p{N}])(?:gdd|Gdd|GDD)|(?<=\p{Ll})(?:Gdd|GDD))s?(?![\p{L}]))\s*[:\-—]\s*"#,
    "u"
);
js_regex!(
    INLINE_DESIGN_MARKER_RES_1,
    r#"(?:(?<![\p{L}\p{N}])game[\s_-]*design[\s_-]*doc(?:ument)?s?(?![\p{L}]))\s*[:\-—]\s*"#,
    "iu"
);
pub(crate) const INLINE_DESIGN_MARKER_RES: [&crate::re::Key; 2] =
    [&INLINE_DESIGN_MARKER_RES_0, &INLINE_DESIGN_MARKER_RES_1];
