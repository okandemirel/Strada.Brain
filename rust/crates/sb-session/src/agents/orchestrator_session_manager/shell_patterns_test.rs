//! Every hand-copied pattern must be one the engine takes: a bad one panics at its first use.

#[test]
fn every_pattern_of_the_inference_compiles() {
    let source = include_str!("shell_write_inference.rs");
    let mut found = 0;
    for part in source.split("re!(").skip(1) {
        let part = part.trim_start();
        let (quote, end) = match part.strip_prefix("r#\"") {
            Some(rest) => (rest, "\"#"),
            None => match part.strip_prefix("r\"") {
                Some(rest) => (rest, "\""),
                None => continue,
            },
        };
        let Some((pattern, rest)) = quote.split_once(end) else {
            continue;
        };
        let flags = rest.split('"').nth(1).unwrap_or_default();
        assert!(
            sb_js::Regex::new(pattern, flags).is_ok(),
            "{pattern} /{flags}"
        );
        found += 1;
    }
    assert!(found > 50, "only {found} patterns found");
}
