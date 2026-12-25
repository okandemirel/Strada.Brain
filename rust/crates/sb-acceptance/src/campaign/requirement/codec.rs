//! The identity tail of `campaign/requirement-identity.ts`: the identity rides in the persisted
//! requirement string.

use sb_js::number::{number_to_string, to_number};
use sb_js::{JsError, JsString, trim_units};

/// One requirement's identity. Its text may end in half a surrogate pair: the audit cuts what a
/// model wrote at a length. The other fields are minted here or by git.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequirementIdentity {
    /// `req-<ordinal>-<wording fingerprint>`: the requirement as worded.
    pub id: String,
    /// The requirement's text, with no identity tail.
    pub text: JsString,
    /// Id of the first ancestor: the requirement across rewordings.
    pub lineage: String,
    pub gdd_sha256: Option<String>,
    pub gdd_revision: Option<f64>,
    pub supersedes: Option<Vec<String>>,
    pub evidence_carried: Option<bool>,
    /// The project revision the carried evidence was measured on.
    pub carried_at_revision: Option<String>,
    pub reopened: Option<bool>,
}

fn tail() -> crate::re::Pattern {
    re!(r"\s*⟦(rid:[^⟧]*)⟧\s*$", "u")
}

/// The requirement as a person or a model must see it: the text without any identity tail.
pub fn requirement_text(encoded: impl Into<JsString>) -> Result<JsString, JsError> {
    let shown = tail().replace_u(encoded.into().units(), "")?;
    Ok(JsString::from_units(trim_units(&shown).to_vec()))
}

/// A list of requirements as a person or a model must see it.
pub fn requirement_texts(encoded: &[JsString]) -> Result<Vec<JsString>, JsError> {
    encoded.iter().map(requirement_text).collect()
}

/// A persisted requirement string: its text, and the identity it carries when it carries one.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedRequirement {
    pub text: JsString,
    pub identity: Option<RequirementIdentity>,
}

/// The identity carried by a persisted requirement string, when it carries one.
pub fn decode_requirement(encoded: impl Into<JsString>) -> Result<DecodedRequirement, JsError> {
    let encoded = encoded.into();
    let found = tail().exec_u(encoded.units())?;
    let text = requirement_text(&encoded)?;
    let Some(found) = found else {
        return Ok(DecodedRequirement {
            text,
            identity: None,
        });
    };
    let body = found.group(encoded.units(), 1).unwrap_or_default();
    let body = String::from_utf16_lossy(trim_units(body));
    let mut fields: Vec<(String, String)> = Vec::new();
    for part in re!(r"\s+", "u").split(&body)? {
        if let Some((key, value)) = part.split_once(':')
            && !key.is_empty()
        {
            fields.retain(|(k, _)| k != key);
            fields.push((key.to_string(), value.to_string()));
        }
    }
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let Some(id) = get("rid").filter(|id| !id.is_empty()) else {
        return Ok(DecodedRequirement {
            text,
            identity: None,
        });
    };
    let mut gdd = get("gdd").map(|g| g.split('@'));
    let sha = gdd.as_mut().and_then(Iterator::next);
    let rev = gdd.as_mut().and_then(Iterator::next);
    let identity = RequirementIdentity {
        id: id.to_string(),
        text: text.clone(),
        lineage: get("lin").unwrap_or(id).to_string(),
        gdd_sha256: sha.filter(|s| !s.is_empty()).map(str::to_string),
        gdd_revision: rev
            .filter(|r| !r.is_empty())
            .map(to_number)
            .filter(|r| r.is_finite()),
        supersedes: get("sup")
            .map(|s| {
                s.split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .filter(|s| !s.is_empty()),
        evidence_carried: (get("carry") == Some("1")).then_some(true),
        carried_at_revision: get("tree").filter(|t| !t.is_empty()).map(str::to_string),
        reopened: (get("reopen") == Some("1")).then_some(true),
    };
    Ok(DecodedRequirement {
        text,
        identity: Some(identity),
    })
}

/// The requirement text plus its identity, as one persistable string.
pub fn encode_requirement(identity: &RequirementIdentity) -> Result<JsString, JsError> {
    let mut parts = vec![
        format!("rid:{}", identity.id),
        format!("lin:{}", identity.lineage),
    ];
    if let Some(sha) = identity.gdd_sha256.as_deref().filter(|s| !s.is_empty()) {
        // The full sha, never a prefix.
        let revision = identity
            .gdd_revision
            .map(|r| format!("@{}", number_to_string(r)))
            .unwrap_or_default();
        parts.push(format!("gdd:{sha}{revision}"));
    }
    if let Some(sup) = identity.supersedes.as_ref().filter(|s| !s.is_empty()) {
        parts.push(format!("sup:{}", sup.join(",")));
    }
    if identity.evidence_carried == Some(true) {
        parts.push("carry:1".to_string());
    }
    if let Some(tree) = identity
        .carried_at_revision
        .as_deref()
        .filter(|t| !t.is_empty())
    {
        parts.push(format!("tree:{tree}"));
    }
    if identity.reopened == Some(true) {
        parts.push("reopen:1".to_string());
    }
    let mut encoded = requirement_text(&identity.text)?;
    encoded.push_str(&format!(" ⟦{}⟧", parts.join(" ")));
    Ok(encoded)
}

/// Every identity a set of persisted requirement strings carries.
pub fn decode_identities(encoded: &[JsString]) -> Result<Vec<RequirementIdentity>, JsError> {
    let mut out = Vec::new();
    for raw in encoded {
        out.extend(decode_requirement(raw)?.identity);
    }
    Ok(out)
}
