//! `src/channels/channel-spec.test.ts`.

use sb_values::channels::channel_spec::{
    describe_channel_spec, format_channel_spec, is_valid_channel_spec, parse_channel_spec,
};
use sb_values::common::constants::SupportedChannelType as C;

#[test]
fn parses_one_type_or_several_in_order_deduplicated_case_insensitive() {
    assert_eq!(parse_channel_spec(Some("web")), [C::Web]);
    assert_eq!(
        parse_channel_spec(Some("web,telegram")),
        [C::Web, C::Telegram]
    );
    assert_eq!(
        parse_channel_spec(Some(" Telegram + web , web ")),
        [C::Telegram, C::Web]
    );
    assert_eq!(
        format_channel_spec(&parse_channel_spec(Some("web , telegram"))),
        "web,telegram"
    );
}

#[test]
fn rejects_the_whole_spec_when_any_member_is_unknown_and_empty_specs() {
    assert_eq!(parse_channel_spec(Some("web,whatsapp")), []);
    assert_eq!(parse_channel_spec(Some("")), []);
    assert_eq!(parse_channel_spec(None), []);
    assert!(is_valid_channel_spec(Some("web,telegram")));
    assert!(!is_valid_channel_spec(Some("web,whatsapp")));
    assert!(!is_valid_channel_spec(Some(",")));
}

#[test]
fn describes_a_spec_with_the_members_labels() {
    assert_eq!(
        describe_channel_spec("web,telegram"),
        "Web dashboard + Telegram bot"
    );
    assert_eq!(describe_channel_spec("nope"), "nope");
}
