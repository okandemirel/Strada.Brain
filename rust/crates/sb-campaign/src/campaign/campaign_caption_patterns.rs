//! `campaign-caption.ts`: its module constants.
//! Generated from the original’s own constants (`.source` and `.flags` as Node has them);
//! `tests/patterns.rs` holds them against the recorded values.

use crate::re::js_regex;

pub(crate) const LABEL_WORDS: &[&str] = &["here", "s", "is", "it", "this", "the", "our", "my", "a", "attached", "attachment", "file", "doc", "document", "gdd", "game", "design", "for", "you", "please", "pls", "thanks", "thank", "hi", "hey", "hello", "see", "işte", "ekte", "ektedir", "ek", "bu", "şu", "bizim", "benim", "dosya", "dosyası", "dosyam", "belge", "belgesi", "doküman", "dokümanı", "dokümanımız", "oyun", "oyunun", "oyunumuzun", "tasarım", "tasarımı", "bak", "al", "buyur", "buyurun", "selam", "merhaba", "lütfen", "teşekkürler", "si"];
js_regex!(SAYS_SOMETHING_ELSE_RE, r#"\?|^\s*(?:what|how|why|when|where|which|who|is|are|does|do|did|can|could|should|would|will|any)(?![\p{L}])|(?<![\p{L}])(?:not|never|dont|\p{L}+n['’]t|wait|hold\s+off|later|yet|broken|bug|crash\p{L}*|fail\p{L}*|errors?|freez\p{L}*|slow\p{L}*|stutter\p{L}*|sluggish|lag\p{L}*|add|change|remove|delete|improve|optimi[sz]e|refactor|run|test|debug|investigate|explain|tell|compare|answer|look)(?![\p{L}])|(?<![\p{L}])(?:m[ıiuü](?:s[ıiuü]n(?:[ıiuü]z)?|y[ıiuü]z)?|ne|neden|nasıl|niye|kaç|hangi|nerede|henüz|bekle|başlama\p{L}*|yapma\p{L}*|bozuk|hata\p{L}*|çök\p{L}*|donuyor|çalışmıyor|açılmıyor|taşıyor|yavaş\p{L}*|ekle\p{L}*|değiştir\p{L}*|kaldır\p{L}*|iyileştir\p{L}*|hızlandır\p{L}*|çalıştır\p{L}*|anlat\p{L}*|açıkla\p{L}*|karşılaştır\p{L}*)(?![\p{L}])"#, "iu");
