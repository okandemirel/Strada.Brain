//! `vault/symbol-extractor/markdown-extractor.ts`.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput, ISymbolExtractor,
};
use sb_contracts::vault::vault_interface::{SymbolKind, VaultSymbol, VaultWikilink};
use sb_js::json::{Object, Value};
use sb_js::jsre::{self, Match, RegExp};
use sb_js::{JsError, JsString, trim_units};

use super::loader::{line_count, thrown};

const WIKILINK: &str = r"\[\[([^\]|]+)(?:\|[^\]]+)?\]\]";
const FENCE: &str = r"```[\s\S]*?```";
const FRONTMATTER: &str = r"^---\r?\n([\s\S]*?)\r?\n---";
const TAG: &str = r"(?:^|\s)(#[\w\-/]+)";

fn all(pattern: &str, text: &[u16]) -> Result<Vec<Match>, JsError> {
    let mut regex = RegExp::from_str(pattern, "g")?;
    let mut found = Vec::new();
    while let Some(m) = regex.try_exec(text)? {
        if m.index == m.end {
            regex.last_index = regex.advance_index(text, regex.last_index);
        }
        found.push(m);
    }
    Ok(found)
}

fn trimmed(units: &[u16]) -> JsString {
    JsString::from_units(trim_units(units).to_vec())
}

fn front_match(content: &[u16]) -> Result<Option<Match>, JsError> {
    RegExp::from_str(FRONTMATTER, "")?.try_exec(content)
}

fn frontmatter(content: &[u16]) -> Result<Option<Object>, JsError> {
    let Some(yaml) = front_match(content)?.and_then(|m| m.group(content, 1).map(<[u16]>::to_vec))
    else {
        return Ok(None);
    };
    let mut out = Object::new();
    for line in yaml.split(|&u| u == u16::from(b'\n')) {
        let Some(colon) = line.iter().position(|&u| u == u16::from(b':')) else {
            continue;
        };
        let (key, rest) = line.split_at(colon);
        let key = trimmed(key);
        let value = trimmed(rest.get(1..).unwrap_or_default());
        let mut value = value.units();
        // Surrounding quotes, a lone quote included.
        for quote in *b"\"'" {
            let quote = u16::from(quote);
            if value.first() == Some(&quote) && value.last() == Some(&quote) {
                let end = value.len().saturating_sub(1);
                value = value.get(1..end).unwrap_or_default();
                break;
            }
        }
        // Assigning a string to `__proto__` of an object literal does nothing.
        if !key.is_empty() && key != "__proto__" {
            out.insert(key, Value::from(JsString::from_units(value.to_vec())));
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

fn tags(content: &[u16]) -> Result<Option<Vec<String>>, JsError> {
    // Frontmatter and code fences are not scanned.
    let body = match front_match(content)? {
        Some(m) => content.get(m.end..).unwrap_or_default(),
        None => content,
    };
    let body = jsre::try_replace(body, &mut RegExp::from_str(FENCE, "g")?, &[])?;
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for m in all(TAG, &body)? {
        let tag = trimmed(m.group(&body, 1).unwrap_or_default()).to_string_lossy();
        if seen.insert(tag.clone()) {
            found.push(tag);
        }
    }
    Ok((!found.is_empty()).then_some(found))
}

fn extract_now(input: &ExtractInput) -> Result<ExtractOutput, JsError> {
    let content = input.content.units();
    let name = input.path.rsplit('/').next().unwrap_or(&input.path);
    let symbols = vec![VaultSymbol {
        symbol_id: format!("markdown::{}", input.path),
        path: input.path.clone(),
        kind: SymbolKind::from("note"),
        name: name.to_owned(),
        display: input.path.clone(),
        start_line: 1.0,
        end_line: line_count(content),
        doc: None,
    }];

    // Fenced blocks become their newlines, so that no link is read out of one.
    let mut stripped = Vec::with_capacity(content.len());
    let mut from = 0;
    for fence in all(FENCE, content)? {
        stripped.extend_from_slice(content.get(from..fence.index).unwrap_or_default());
        let block = fence.as_slice(content);
        stripped.extend(block.iter().filter(|&&u| u == u16::from(b'\n')));
        from = fence.end;
    }
    stripped.extend_from_slice(content.get(from..).unwrap_or_default());

    let mut seen = HashSet::new();
    let mut wikilinks = Vec::new();
    for m in all(WIKILINK, &stripped)? {
        let target = trimmed(m.group(&stripped, 1).unwrap_or_default());
        if seen.insert(target.clone()) {
            wikilinks.push(VaultWikilink {
                from_note: input.path.clone(),
                target: target.to_string_lossy(),
                resolved: false,
                original_target: None,
            });
        }
    }

    Ok(ExtractOutput {
        symbols,
        edges: Vec::new(),
        wikilinks,
        frontmatter: frontmatter(content)?,
        tags: tags(content)?,
    })
}

pub struct MarkdownSymbolExtractor;

#[async_trait::async_trait(?Send)]
impl ISymbolExtractor for MarkdownSymbolExtractor {
    fn lang(&self) -> ExtractLang {
        ExtractLang::Markdown
    }

    async fn extract(&self, input: ExtractInput) -> Result<ExtractOutput, AppError> {
        extract_now(&input).map_err(thrown)
    }
}
