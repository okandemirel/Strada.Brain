//! Reconciliation across GDD revisions of `campaign/requirement-identity.ts`.

use std::collections::{HashMap, HashSet};

use sb_js::{JsError, JsString};

use super::codec::{RequirementIdentity, encode_requirement, requirement_text};
use super::fingerprint::{
    content_fingerprint, mint_requirement_id, subject_fingerprint, wording_fingerprint,
};
use super::normalize::content_tokens;

/// How much of the smaller token set two wordings must share before a positional match is
/// believed to be the same requirement reworded.
const REWORD_OVERLAP: f64 = 0.5;
const REWORD_MIN_SHARED: usize = 2;

/// The GDD revision the requirements came from.
#[derive(Clone, Debug, Default)]
pub struct GddRevision {
    pub sha256: Option<String>,
    pub revision: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct ReconcileInput {
    /// Identities the campaign already holds.
    pub previous: Vec<RequirementIdentity>,
    /// The requirements of the revision being reconciled, in document order.
    pub texts: Vec<JsString>,
    pub gdd: Option<GddRevision>,
    /// Ids the campaign has proven closed.
    pub proven: HashSet<String>,
    /// The project revision those closures were read on.
    pub proven_at_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconcileResult {
    /// One identity per input text, in the same order.
    pub identities: Vec<RequirementIdentity>,
    /// Previously known requirements this revision no longer asks for.
    pub retired: Vec<RequirementIdentity>,
    /// Identities whose proven predecessor's closure was dropped as non-cosmetic.
    pub reopened: Vec<RequirementIdentity>,
}

/// [`identify_requirements`]' answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Identified {
    pub encoded: Vec<JsString>,
    pub result: ReconcileResult,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cosmetic,
    Reworded,
    New,
}

/// The first unclaimed known requirement that `matches`.
fn find_free<'a>(
    previous: &'a [RequirementIdentity],
    claimed: &HashSet<String>,
    matches: impl Fn(&RequirementIdentity) -> Result<bool, JsError>,
) -> Result<Option<&'a RequirementIdentity>, JsError> {
    for p in previous.iter().filter(|p| !claimed.contains(&p.id)) {
        if matches(p)? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

/// The distinct tokens of a text, in order.
fn token_set(text: &str) -> Result<Vec<String>, JsError> {
    let mut seen = HashSet::new();
    let mut tokens = content_tokens(text)?;
    tokens.retain(|t| seen.insert(t.clone()));
    Ok(tokens)
}

struct Minting<'a> {
    input: &'a ReconcileInput,
    used_ids: HashMap<String, String>,
    reopened: Vec<RequirementIdentity>,
}

impl Minting<'_> {
    fn mint(
        &mut self,
        text: &JsString,
        ordinal: f64,
        wording: &str,
        predecessor: Option<&RequirementIdentity>,
        kind: Kind,
    ) -> Result<RequirementIdentity, JsError> {
        let minted = mint_requirement_id(&text.to_string_lossy(), ordinal)?;
        let mut id = minted.clone();
        // An id is never reused for a different requirement.
        let mut bump = 2u64;
        while self.used_ids.get(&id).is_some_and(|w| w != wording) {
            id = format!("{minted}-{bump}");
            bump += 1;
        }
        let proven = predecessor.is_some_and(|p| self.input.proven.contains(&p.id));
        let carried = kind == Kind::Cosmetic && proven;
        let reopens = kind == Kind::Reworded && proven;
        let gdd = self.input.gdd.as_ref();
        let identity = RequirementIdentity {
            id: id.clone(),
            text: text.clone(),
            lineage: predecessor.map_or_else(|| id.clone(), |p| p.lineage.clone()),
            gdd_sha256: gdd.and_then(|g| g.sha256.clone()),
            gdd_revision: gdd.and_then(|g| g.revision),
            supersedes: predecessor.map(|p| vec![p.id.clone()]),
            evidence_carried: carried.then_some(true),
            carried_at_revision: self
                .input
                .proven_at_revision
                .clone()
                .filter(|r| carried && !r.is_empty()),
            reopened: reopens.then_some(true),
        };
        self.used_ids.insert(id, wording.to_string());
        if reopens {
            self.reopened.push(identity.clone());
        }
        Ok(identity)
    }
}

/// Gives every requirement of a revision its identity, carrying forward what the campaign
/// already knows: the same wording keeps its id; a cosmetic rewording gets a new id in the same
/// lineage and carries proof; a rediagnosed subject or an overlapping positional match gets a
/// new id in the same lineage and reopens a proven one; anything else is new. Each known
/// requirement is claimed at most once.
pub fn reconcile_requirements(input: &ReconcileInput) -> Result<ReconcileResult, JsError> {
    let previous = &input.previous;
    let mut claimed: HashSet<String> = HashSet::new();
    let mut identities = Vec::new();
    let mut minting = Minting {
        input,
        used_ids: HashMap::new(),
        reopened: Vec::new(),
    };

    for (index, raw) in input.texts.iter().enumerate() {
        let text = requirement_text(raw)?;
        let ordinal = (index + 1) as f64;
        let read = text.to_string_lossy();
        let wording = wording_fingerprint(&read)?;
        let content = content_fingerprint(&read)?;
        let subject = subject_fingerprint(&read)?;

        // 1 — the same wording.
        if let Some(same) = find_free(previous, &claimed, |p| {
            Ok(wording_fingerprint(&p.text.to_string_lossy())? == wording)
        })? {
            claimed.insert(same.id.clone());
            identities.push(RequirementIdentity {
                text,
                ..same.clone()
            });
            minting.used_ids.insert(same.id.clone(), wording);
            continue;
        }

        // 2 — a provably cosmetic rewording.
        let mut found = find_free(previous, &claimed, |p| {
            Ok(content_fingerprint(&p.text.to_string_lossy())? == content)
        })?
        .map(|p| (p, Kind::Cosmetic));

        // 3a — the same subject, rediagnosed.
        if found.is_none() && subject.is_some() {
            found = find_free(previous, &claimed, |p| {
                Ok(subject_fingerprint(&p.text.to_string_lossy())? == subject)
            })?
            .map(|p| (p, Kind::Reworded));
        }

        // 3b — the requirement that sat at this position, when the two wordings still overlap
        // enough to be the same ask.
        if found.is_none()
            && let Some(at_position) = previous.get(index)
            && !claimed.contains(&at_position.id)
        {
            let mine = token_set(&read)?;
            let theirs: HashSet<String> = content_tokens(&at_position.text.to_string_lossy())?
                .into_iter()
                .collect();
            let shared = mine.iter().filter(|t| theirs.contains(*t)).count();
            let smaller = mine.len().min(theirs.len());
            if smaller > 0
                && shared >= REWORD_MIN_SHARED
                && shared as f64 / smaller as f64 >= REWORD_OVERLAP
            {
                found = Some((at_position, Kind::Reworded));
            }
        }

        // 4 — new.
        let (predecessor, kind) = match found {
            Some((p, kind)) => {
                claimed.insert(p.id.clone());
                (Some(p), kind)
            }
            None => (None, Kind::New),
        };
        identities.push(minting.mint(&text, ordinal, &wording, predecessor, kind)?);
    }

    let retired = previous
        .iter()
        .filter(|p| !claimed.contains(&p.id))
        .cloned()
        .collect();
    Ok(ReconcileResult {
        identities,
        retired,
        reopened: minting.reopened,
    })
}

/// Reconciles a revision's requirements and hands back the persistable strings in the same
/// order.
pub fn identify_requirements(input: &ReconcileInput) -> Result<Identified, JsError> {
    let result = reconcile_requirements(input)?;
    let encoded = result
        .identities
        .iter()
        .map(encode_requirement)
        .collect::<Result<_, _>>()?;
    Ok(Identified { encoded, result })
}
