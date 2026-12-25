//! `.unity` and `.prefab` files, split into their component documents.

use sb_js::JsError;
use sb_js::number::number_to_string;

use crate::re::group;
use crate::text::split_lines;

use super::project_files::UNITY_BUILT_IN_GUIDS;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnityDocument {
    pub class_name: String,
    pub lines: Vec<String>,
    /// The `&<fileId>` anchor, which is how a component names its `GameObject`.
    pub file_id: Option<String>,
}

#[derive(Default)]
struct Open {
    class_name: Option<String>,
    lines: Vec<String>,
    stripped: bool,
    file_id: Option<String>,
}

impl Open {
    fn flush(&mut self, docs: &mut Vec<UnityDocument>) {
        // A `stripped` document is a prefab component the scene references, not a component of
        // its own.
        let class_name = self.class_name.take();
        let lines = std::mem::take(&mut self.lines);
        let file_id = self.file_id.take();
        if let Some(class_name) = class_name
            && !self.stripped
        {
            docs.push(UnityDocument {
                class_name,
                lines,
                file_id,
            });
        }
    }
}

/// Unity writes `--- !u!<classId> &<fileId>` and then the class name on its own line.
pub fn parse_unity_documents(text: &str) -> Result<Vec<UnityDocument>, JsError> {
    let mut docs = Vec::new();
    let mut open = Open::default();
    for line in split_lines(text) {
        if line.starts_with("--- !u!") {
            open.flush(&mut docs);
            open.class_name = Some(String::new());
            open.stripped = re!(r"\sstripped\s*$", "").test(line)?;
            open.file_id = re!(r"&(\d+)", "").group(line)?;
            continue;
        }
        match &mut open.class_name {
            Some(name) if name.is_empty() => {
                *name = re!(r"^([A-Za-z_][A-Za-z0-9_]*):\s*$", "")
                    .group(line)?
                    .unwrap_or_else(|| "?".to_owned());
            }
            Some(_) => open.lines.push(line.to_owned()),
            None => {}
        }
    }
    open.flush(&mut docs);
    Ok(docs)
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnityRef {
    pub file_id: f64,
    pub guid: Option<String>,
}

pub(crate) fn parse_ref(value: &str) -> Result<Option<UnityRef>, JsError> {
    let re = re!(
        r"\{fileID:\s*(-?\d+)(?:,\s*guid:\s*([0-9a-fA-F]{32}))?",
        "u"
    );
    Ok(re.exec(value)?.map(|m| UnityRef {
        file_id: group(&m, 1)
            .and_then(|n| n.parse().ok())
            .unwrap_or(f64::NAN),
        guid: group(&m, 2).map(|g| g.to_ascii_lowercase()),
    }))
}

/// How one serialized reference resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceSource {
    Project,
    BuiltIn,
    None,
}

pub(crate) fn is_built_in_guid(guid: &str) -> bool {
    UNITY_BUILT_IN_GUIDS.contains(&guid) || guid.as_bytes() == [b'0'; 32]
}

pub fn classify_ref(reference: &UnityRef) -> ReferenceSource {
    match reference.guid.as_deref().filter(|g| !g.is_empty()) {
        None if reference.file_id == 0.0 => ReferenceSource::None,
        None => ReferenceSource::BuiltIn,
        Some(guid) if is_built_in_guid(guid) => ReferenceSource::BuiltIn,
        Some(_) => ReferenceSource::Project,
    }
}

/// The handful of built-in fileIDs worth naming; anything else is reported by its number.
pub(crate) fn describe_built_in(reference: &UnityRef) -> String {
    let id = reference.file_id;
    let named = [
        (10303.0, "Default-Material"),
        (10202.0, "built-in Cube mesh"),
        (10207.0, "built-in Sphere mesh"),
    ];
    named.iter().find(|(known, _)| *known == id).map_or_else(
        || format!("built-in fileID {}", number_to_string(id)),
        |(_, name)| (*name).to_owned(),
    )
}
