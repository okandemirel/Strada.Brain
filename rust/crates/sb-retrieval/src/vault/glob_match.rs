//! `vault/glob-match.ts`: path globs for `pathGlob`, matched in one walk per token.
//!
//! `**` matches any run of characters including `/` (and `**/` also no directory at all), `*`
//! any run without `/`, `?` any one character. Everything else is literal. Characters are UTF-16
//! code units.

use sb_js::JsString;

use super::error::VaultError;

pub const MAX_PATH_GLOB_LENGTH: usize = 256;

const STAR: u16 = b'*' as u16;
const SLASH: u16 = b'/' as u16;
const QUESTION: u16 = b'?' as u16;

#[derive(Clone, Copy)]
enum Token {
    Literal(u16),
    AnyChar,
    Star,
    Globstar,
    GlobstarDir,
}

fn tokenize(glob: &[u16]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut units = glob.iter().copied().peekable();
    while let Some(c) = units.next() {
        tokens.push(match c {
            STAR => {
                if units.next_if_eq(&STAR).is_none() {
                    Token::Star
                } else {
                    while units.next_if_eq(&STAR).is_some() {}
                    if units.next_if_eq(&SLASH).is_some() {
                        Token::GlobstarDir
                    } else {
                        Token::Globstar
                    }
                }
            }
            QUESTION => Token::AnyChar,
            other => Token::Literal(other),
        });
    }
    tokens
}

/// A compiled glob over `/`-separated paths.
pub struct PathGlob(Vec<Token>);

impl PathGlob {
    pub fn matches(&self, path: &JsString) -> bool {
        match_tokens(&self.0, path.units())
    }

    pub fn matches_str(&self, path: &str) -> bool {
        match_tokens(&self.0, &path.encode_utf16().collect::<Vec<_>>())
    }
}

/// `compilePathGlob`.
pub fn compile_path_glob(glob: &JsString) -> Result<PathGlob, VaultError> {
    if glob.len() > MAX_PATH_GLOB_LENGTH {
        return Err(VaultError::failed(format!(
            "pathGlob is too long ({} characters, max {MAX_PATH_GLOB_LENGTH})",
            glob.len()
        )));
    }
    Ok(PathGlob(tokenize(glob.units())))
}

/// `reach[i]`: the tokens so far can consume `path[0, i)`.
fn match_tokens(tokens: &[Token], path: &[u16]) -> bool {
    let n = path.len();
    let mut reach = vec![false; n + 1];
    if let Some(first) = reach.first_mut() {
        *first = true;
    }
    for token in tokens {
        let mut next = vec![false; n + 1];
        match *token {
            Token::Literal(want) => {
                for ((here, unit), after) in reach.iter().zip(path).zip(next.iter_mut().skip(1)) {
                    *after = *here && *unit == want;
                }
            }
            Token::AnyChar => {
                for (here, after) in reach.iter().take(n).zip(next.iter_mut().skip(1)) {
                    *after = *here;
                }
            }
            Token::Star | Token::Globstar | Token::GlobstarDir => {
                // What stands before position `i`: nothing before the first.
                let before = std::iter::once(None).chain(path.iter().map(|u| Some(*u)));
                let mut running = false;
                for ((here, out), previous) in reach.iter().zip(next.iter_mut()).zip(before) {
                    let after_slash = previous == Some(SLASH);
                    match *token {
                        Token::Star => {
                            running = *here || (running && !after_slash);
                            *out = running;
                        }
                        Token::Globstar => {
                            running |= *here;
                            *out = running;
                        }
                        // Zero directories, or any run that ends with `/`.
                        _ => {
                            *out = *here || (running && after_slash);
                            running |= *here;
                        }
                    }
                }
            }
        }
        if !next.contains(&true) {
            return false;
        }
        reach = next;
    }
    reach.last() == Some(&true)
}
