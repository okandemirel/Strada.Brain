//! The original's answers, one process per environment (`fixtures/sb-app/W12-MAC1/colors.ts`).

use std::ffi::OsString;

#[test]
fn colours_are_on_where_the_original_has_them_on() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-MAC1/colors.json"
    );
    let text = sb_replay::read_to_string(std::path::Path::new(path)).expect("fixture");
    let cases = sb_js::json::parse(&text).expect("json");
    let cases = cases.as_array().expect("cases");
    assert!(cases.len() > 40);
    for case in cases {
        let env = case
            .as_object()
            .and_then(|c| c.get("env"))
            .and_then(|e| e.as_object());
        let env = env.expect("env");
        let var = |name: &str| -> Option<OsString> {
            Some(env.get(name)?.as_str()?.to_string_lossy().into())
        };
        let dim = case
            .as_object()
            .and_then(|c| c.get("dim"))
            .and_then(|d| d.as_str());
        let coloured = dim.expect("dim").to_string_lossy().contains('\u{1b}');
        assert_eq!(super::enabled(var, false), coloured, "{env:?}");
    }
}
