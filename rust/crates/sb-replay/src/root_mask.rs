//! A scenario's folder named in what was written, however deep in JSON it stands.

/// `text` with `root` replaced by `name`. On Windows the folder stands there with as many `\` to
/// a separator as the JSON around it has escaped it, or with `/`; the separators of the path that
/// follows it become `/`, as a recording made on Unix has them.
#[must_use]
pub fn mask_root(text: &str, root: &str, name: &str) -> String {
    if !cfg!(windows) {
        return text.replace(root, name);
    }
    windows(text, root, name)
}

fn windows(text: &str, root: &str, name: &str) -> String {
    let mut out = text.to_owned();
    for level in [8, 4, 2, 1] {
        let separator = "\\".repeat(level);
        let spelled = root.replace('\\', &separator);
        let mut parts = out.split(spelled.as_str());
        let mut masked = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            masked.push_str(name);
            push_slashed(&mut masked, part, &separator);
        }
        out = masked;
    }
    out.replace(&root.replace('\\', "/"), name)
}

/// `rest` with the separators of the path at its start as `/`. The path ends at a quote, a line
/// break, or a run of `\` of another length (an escape).
fn push_slashed(out: &mut String, rest: &str, separator: &str) {
    let mut rest = rest;
    loop {
        let after = rest.trim_start_matches('\\');
        if after != rest {
            // As long as the separator's run, and not escaping a quote.
            match rest.strip_prefix(separator) {
                Some(next) if next == after && !next.starts_with('"') => {
                    out.push('/');
                    rest = next;
                }
                _ => break,
            }
        } else {
            let mut chars = rest.chars();
            match chars.next() {
                Some(c) if c != '"' && c != '\n' => out.push(c),
                _ => break,
            }
            rest = chars.as_str();
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::windows;

    #[test]
    fn reads_the_folder_at_every_depth_of_escaping() {
        let root = r"C:\Temp\w";
        let text = concat!(
            r"C:\Temp\w\a\n.txt|",
            r#"{"p":"C:\\Temp\\w\\project/b","q":"C:\\Temp\\w\n\\"}"#,
            r"|C:/Temp/w/c",
        );
        assert_eq!(
            windows(text, root, "<root>"),
            concat!(
                "<root>/a/n.txt|",
                r#"{"p":"<root>/project/b","q":"<root>\n\\"}"#,
                "|<root>/c",
            )
        );
    }
}
