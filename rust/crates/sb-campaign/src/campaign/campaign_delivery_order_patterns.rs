//! `campaign-delivery-order.ts`: its patterns.
//! Generated from the original’s own constants (`.source` and `.flags` as Node has them);
//! `tests/patterns.rs` holds them against the recorded values.

use crate::re::js_regex;

js_regex!(
    BUILD_RE,
    r#"^(?:(?:hey|hi|hello|ok|okay|so|now|please|pls|plz|kindly|just|(?:can|could|would|will) you|i (?:want|need|would like) you to|i d like you to|let s) )*(?:build|make|develop|implement|do)(?: (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?)?(?: (?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet)))*$"#,
    "u"
);
js_regex!(
    TURNED_INTO_RE,
    r#"^(?:(?:hey|hi|hello|ok|okay|so|now|please|pls|plz|kindly|just|(?:can|could|would|will) you|i (?:want|need|would like) you to|i d like you to|let s) )*turn (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)? into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)(?: (?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet)))*$"#,
    "u"
);
js_regex!(
    ATTACHED_RE,
    r#"^(?:(?:i (?:have )?)?attached (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|ekte (?:gdd|tasarım(?: dokümanı)?) var)$"#,
    "u"
);
js_regex!(
    WANTED_BUILT_RE,
    r#"^(?:i (?:want|need|would like)|i d like) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)? (?:built|made|developed|implemented|created)(?: (?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet)))*$"#,
    "u"
);
js_regex!(
    DELIVERY_RE,
    r#"^(?:(?:hey|hi|hello|ok|okay|so|now|please|pls|plz|kindly|just|(?:can|could|would|will) you|i (?:want|need|would like) you to|i d like you to|let s) )*(?:(?:test|install|ship|deploy|put|load|run|launch|build|deliver)(?: (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?)?|fix (?:(?:any|all|the) )?bugs)(?: (?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet)))*$"#,
    "u"
);
js_regex!(
    EXTENT_ONLY_RE,
    r#"^(?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet))(?: (?:into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|(?:from|in|per|using|following|based on|according to) (?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?|(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet)))*$"#,
    "u"
);
js_regex!(
    TR_CLAUSE_RE,
    r#"^(?:(?:(?:yap|yapıp|yapar mısın|yapabilir misin|geliştir|geliştirip|geliştirir misin|geliştirebilir misin|kodla|kodlayıp|uygula|uygulayıp|inşa et|inşa edip|hayata geçir|hayata geçirip)|(?:test et|test edip|build et|build edip|derle|derleyip|kur|kurup|kurar mısın|yükle|yükleyip|yükler misin|çalıştır|hataları düzelt|hataları düzeltip)|(?:bunu|şunu|onu|bu|şu|oyunu|oyunun|oyunumuzu|oyun|gdd|yi|yı|deki|ye|göre|işte|ekteki|tasarımı|tasarım|dokümanı|dokümandaki|dosyayı|belgeyi|hepsini|tamamını|baştan sona|sıfırdan|lütfen|hemen|tamamen|eksiksiz|artık|şimdi|bana|benim|cihaza|cihazıma|telefona|telefonuma|telefonumda|telefonda)) )+$"#,
    "u"
);
js_regex!(
    TR_HAS_VERB_RE,
    r#"(?:^| )(?:(?:yap|yapıp|yapar mısın|yapabilir misin|geliştir|geliştirip|geliştirir misin|geliştirebilir misin|kodla|kodlayıp|uygula|uygulayıp|inşa et|inşa edip|hayata geçir|hayata geçirip)|(?:test et|test edip|build et|build edip|derle|derleyip|kur|kurup|kurar mısın|yükle|yükleyip|yükler misin|çalıştır|hataları düzelt|hataları düzeltip))(?= |$)"#,
    "u"
);
js_regex!(
    TR_HAS_BUILD_RE,
    r#"(?:^| )(?:yap|yapıp|yapar mısın|yapabilir misin|geliştir|geliştirip|geliştirir misin|geliştirebilir misin|kodla|kodlayıp|uygula|uygulayıp|inşa et|inşa edip|hayata geçir|hayata geçirip)(?= |$)"#,
    "u"
);
js_regex!(
    MAY_ELABORATE_THE_DOCUMENT_RE,
    r#"^(?:(?:please|lütfen) )*(?:develop (?:(?:this|that|the|our|my) )?(?:attached )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc)|(?:(?:bu|şu|ekteki) )?(?:gdd(?: yi)?|tasarımı|dokümanı|dosyayı|belgeyi) (?:yap|geliştir|geliştirir misin|geliştirebilir misin))(?: (?:please|lütfen))*$"#,
    "u"
);
js_regex!(
    POLITE_RE,
    r#"(?:^|\s)(?:(?:can|could|would|will)\s+you|mısın|misin)"#,
    "u"
);
js_regex!(
    STEP_BREAK_RE,
    r#"[.,;:!?()\n—–&+]+|(?<![\p{L}])(?:and|then|also|ve|sonra|ardından)(?![\p{L}])"#,
    "u"
);
js_regex!(
    DELIVERY_STEPS_RE,
    r#"(?<![\p{L}])(?:test\s+(?:it|everything|edip|et)|test(?=\s*(?:,|and(?![\p{L}])|$))|(?:run|check)\s+(?:it\s+)?on\s+(?:my|the)\s+(?:phone|device)|fix\s+(?:(?:any|all|the)\s+)?bugs|hataları\s+düzelt(?:ip)?)(?![\p{L}])"#,
    "giu"
);
