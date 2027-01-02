//! Widths of typed characters in the wizard's line editor that the recorded cases of
//! `w12_app2_line_editor.rs` do not meet (unit W12-APP2, F220.3).

use sb_app::core::terminal_wizard::line_editor::{Editor, Screen};

#[derive(Default)]
struct Written(String);

impl Screen for Written {
    fn write(&mut self, text: &str) {
        self.0.push_str(text);
    }
    fn columns(&self) -> Option<usize> {
        Some(80)
    }
    fn line(&mut self, _: String, _: bool) {}
    fn close(&mut self) {}
    fn suspend(&mut self) {}
}

/// How far Home goes back over a typed text, as Node 26.15.0 wrote it for each.
#[test]
fn home_goes_back_over_what_the_original_counts() {
    for (text, back) in [
        // Notes that NFC takes apart.
        ("a\u{1d15e}", 3),
        ("a\u{1d1c0}b", 4),
        // The one-character form of `ESC [`, whose sequences take no room.
        ("a\u{9b}31mb", 2),
        ("a\u{9b}12;3;qb", 2),
        ("a\u{9b}#;?12345b", 2),
        ("a\u{9b}1234:5678;99Qb", 3),
        ("a\u{9b}Qb", 3),
        ("a\u{9b}1_b", 3),
    ] {
        let mut editor = Editor::new(false);
        editor.feed(text, 0.0, &mut Written::default());
        let mut written = Written::default();
        editor.feed("\x1b[H", 0.0, &mut written);
        assert_eq!(written.0, format!("\x1b[{back}D"), "{text:?}");
    }
}

/// Where the cursor stands behind a question whose text sets a title, a link or a colour, as
/// Node 26.15.0 wrote it for each.
#[test]
fn a_question_is_as_wide_as_what_the_original_shows_of_it() {
    for (prompt, column) in [
        ("\x1b]0;title\x07ask> ", 6),
        ("\x1b]8;;http://a.b\x1b\\ask> ", 6),
        ("\x1b]0;title\u{9c}ask> ", 6),
        ("\u{9b}31mask> ", 6),
        ("\x1b[1;31mask> ", 6),
        // Without an end only its first characters are a sequence.
        ("\x1b]0;never ends> ", 12),
    ] {
        let mut written = Written::default();
        Editor::new(false).question(prompt, &mut written);
        let wanted = format!("\x1b[1G\x1b[0J{prompt}\x1b[{column}G");
        assert_eq!(written.0, wanted, "{prompt:?}");
    }
}
