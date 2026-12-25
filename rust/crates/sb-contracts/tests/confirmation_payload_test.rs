//! `src/channels/confirmation-payload.test.ts`. The Slack blocks case belongs to the unit that
//! ports `channels/slack/blocks.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::channels::confirmation_payload::{
    ConfirmationChoice, confirmation_option_at, decode_confirmation_choice,
    encode_confirmation_choice, fit_text, short_confirmation_id,
};
use sb_js::JsString;

#[test]
fn fits_telegrams_64_byte_callback_data_and_discords_100_char_custom_id_for_any_option() {
    let id = short_confirmation_id("0f8fad5b-d9cb-469f-a165-70867728950e");
    for index in 0..25_u8 {
        let data = encode_confirmation_choice(&id, f64::from(index));
        // `Buffer.byteLength(data, "utf8")`.
        #[allow(clippy::needless_as_bytes)]
        let bytes = data.as_bytes().len();
        assert!(bytes <= 64);
        assert_eq!(
            decode_confirmation_choice(&data),
            Some(ConfirmationChoice {
                confirm_id: id.clone(),
                index: f64::from(index),
            })
        );
    }
}

#[test]
fn maps_an_index_back_to_its_option_and_refuses_anything_else() {
    let options = ["Yes", "No"];
    assert_eq!(confirmation_option_at(&options, 1.0), Some(&"No"));
    assert_eq!(confirmation_option_at(&options, 2.0), None);
    assert_eq!(confirmation_option_at(&options, -1.0), None);
    for bad in ["confirm_abc:Yes", "confirm_abc:1.5", ":1"] {
        assert_eq!(decode_confirmation_choice(bad), None, "{bad}");
    }
}

#[test]
fn fit_text_never_exceeds_the_limit_or_splits_a_surrogate_pair() {
    assert_eq!(fit_text(&"short".into(), 10.0), "short");
    let long = format!("{}{}", "a".repeat(3), "😀".repeat(10));
    let fitted = fit_text(&JsString::from(long.as_str()), 6.0);
    assert!(fitted.len() <= 6);
    let units = fitted.units();
    assert_eq!(units.last(), Some(&0x2026));
    let before = units.iter().rev().nth(1).copied().unwrap();
    assert!(!(0xd800..=0xdbff).contains(&before));
}
