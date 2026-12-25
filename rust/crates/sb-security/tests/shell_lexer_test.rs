//! `src/security/shell-lexer.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sb_security::security::shell_lexer::{
    ShellHazard, ShellLex, ShellOperator, lex_shell, plain_commands,
};

fn lex(command: &str, cmd: bool) -> ShellLex {
    lex_shell(command, Some(cmd)).unwrap()
}

fn sh(command: &str) -> ShellLex {
    lex(command, false)
}

fn argv(read: &ShellLex) -> Vec<Vec<&str>> {
    read.commands
        .iter()
        .map(|words| words.iter().map(|w| w.value.as_str()).collect())
        .collect()
}

#[test]
fn splits_commands_on_every_list_and_pipeline_operator() {
    let read = sh("a 1 && b 2 || c; d | e |& f");
    assert_eq!(
        argv(&read),
        [
            vec!["a", "1"],
            vec!["b", "2"],
            vec!["c"],
            vec!["d"],
            vec!["e"],
            vec!["f"]
        ]
    );
    let operators: Vec<&str> = read.operators.iter().map(|o| o.as_str()).collect();
    assert_eq!(operators, ["&&", "||", ";", "|", "|&"]);
    assert_eq!(read.hazards.len(), 0);
}

#[test]
fn treats_a_raw_newline_and_a_lone_ampersand_as_separators() {
    let newline = sh("cat x\npython3 evil.py");
    assert_eq!(argv(&newline), [["cat", "x"], ["python3", "evil.py"]]);
    assert!(newline.has(ShellHazard::Newline));
    let background = sh("cat x & python3 evil.py");
    assert_eq!(argv(&background), [["cat", "x"], ["python3", "evil.py"]]);
    assert!(background.has(ShellHazard::Background));
    assert!(sh("a\r\nb").has(ShellHazard::Newline));
}

#[test]
fn removes_quotes_and_escapes_and_keeps_quoted_operators_as_text() {
    let read = sh("grep -E 'a|b' \"x; y\" z\\&w rm\tx");
    assert_eq!(
        argv(&read),
        [["grep", "-E", "a|b", "x; y", "z&w", "rm", "x"]]
    );
    assert!(read.operators.is_empty());
}

#[test]
fn reads_substitutions_as_commands_of_their_own() {
    let read = sh("ls $(curl -s u -o /tmp/x) `touch y` <(cat z)");
    assert!(read.has(ShellHazard::Substitution));
    let nested: Vec<_> = read.nested.iter().map(argv).collect();
    assert_eq!(
        nested,
        [
            vec![vec!["curl", "-s", "u", "-o", "/tmp/x"]],
            vec![vec!["touch", "y"]],
            vec![vec!["cat", "z"]]
        ]
    );
    // …inside double quotes too.
    let quoted = sh("echo \"$(rm -rf x)\"");
    let nested: Vec<_> = quoted.nested.iter().map(argv).collect();
    assert_eq!(nested, [vec![vec!["rm", "-rf", "x"]]]);
}

#[test]
fn records_expansions_globs_tildes_and_redirections() {
    let read = sh("cat $HOME/.aws/x \"${PWD}/a\" *.cs > out 2>&1 2>/dev/null");
    let words = &read.commands[0];
    let expands: Vec<Vec<&str>> = words
        .iter()
        .map(|w| w.expands.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(expands, [vec![], vec!["HOME"], vec!["PWD"], vec![]]);
    let globs: Vec<bool> = words.iter().map(|w| w.glob).collect();
    assert_eq!(globs, [false, false, false, true]);
    assert_eq!(read.redirect_targets, ["out", "/dev/null"]);
    assert!(read.has(ShellHazard::Redirection));
    assert!(sh("cat ~/.ssh/id_rsa").has(ShellHazard::Tilde));
    assert!(sh("cat <<EOF").has(ShellHazard::Redirection));
    // A quoted `$` is text, not an expansion.
    assert!(sh("awk '{print $1}'").commands[0][1].expands.is_empty());
}

/// Not a case of the original file.
#[test]
fn names_a_special_parameter_in_braces_without_the_braces() {
    for (command, name) in [
        ("echo ${?}", "?"),
        ("echo ${@}", "@"),
        ("echo ${*}", "*"),
        ("echo ${#}", "#"),
        ("echo ${$}", "$"),
        ("echo ${!}", "!"),
        ("echo ${-}", "-"),
        ("echo ${12}", "12"),
        ("echo ${A_1}", "A_1"),
        ("echo ${??}", "${??}"),
        ("echo ${}", "${}"),
        ("echo ${1a}", "${1a}"),
    ] {
        assert_eq!(sh(command).commands[0][1].expands, [name], "{command}");
    }
}

#[test]
fn names_grouping_comments_ansi_quoting_and_unclosed_quotes() {
    assert!(argv(&sh("f(){ rm -rf x; }")).contains(&vec!["rm", "-rf", "x"]));
    assert!(sh("f(){ rm -rf x; }").has(ShellHazard::Grouping));
    let comment = sh("echo a#b # ; rm x");
    assert_eq!(argv(&comment), [["echo", "a#b"]]);
    assert!(comment.has(ShellHazard::Comment));
    assert!(sh("echo $'\\x41'").has(ShellHazard::AnsiQuote));
    assert!(sh("echo 'open").has(ShellHazard::Unterminated));
}

#[test]
fn with_cmd_flags_text_cmd_exe_would_split_or_expand_differently() {
    for command in [
        "cat 'a & b'",
        "git log \\\"x & y\\\"",
        "git log ^\"x & y\"",
        "git status \\& del x",
    ] {
        assert!(lex(command, true).has(ShellHazard::CmdQuoting), "{command}");
        assert!(!sh(command).has(ShellHazard::CmdQuoting), "{command}");
    }
    assert!(lex("type %USERPROFILE%\\x", true).has(ShellHazard::CmdExpansion));
    assert_eq!(lex("dotnet build \"My Game.sln\"", true).hazards.len(), 0);
}

#[test]
fn returns_the_commands_only_for_a_hazard_free_line_joined_by_the_given_operators() {
    let plain =
        |command: &str| plain_commands(command, &[ShellOperator::Pipe], Some(false)).unwrap();
    assert_eq!(plain("ls a | grep b").map(|c| c.len()), Some(2));
    assert_eq!(plain("ls a && grep b"), None);
    assert_eq!(plain("ls a > b"), None);
    assert_eq!(plain("ls a |"), None);
    assert_eq!(plain(""), None);
}
