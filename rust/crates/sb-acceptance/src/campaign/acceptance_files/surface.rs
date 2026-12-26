//! What the test writer is shown: the game's public surface and how the harness runs a check.

use std::collections::HashSet;

use sb_js::{JsError, Regex, cmp16, len16, slice16, trim};
use sb_values::campaign::campaign_planner::requirement_tokens;

use super::AcceptanceFilesError;
use super::csharp::lexer::{scan_csharp, units, without_directives};
use super::unity_project::{
    InputInjection, InputRoute, read_text, resolve_root, scan_assemblies, walk_project,
};

/// The framework contracts a check reads the game through, whatever the game.
const STRADA_PLAY_SURFACE: &str = "\
// Strada.Core.Play (assembly Strada.Core): the game's own report; read the driver through the harness's Driver
public enum global::Strada.Core.Play.PlaythroughOutcome { None, Won, Lost, Ended }
public interface global::Strada.Core.Play.IActiveSession  // Service<global::Strada.Core.Play.IActiveSession>(), when the game registers it
  int ActiveSession { get; }
public interface global::Strada.Core.Play.ISessionCatalog  // Service<global::Strada.Core.Play.ISessionCatalog>(), when the game registers it
  int SessionCount { get; }";

struct SurfaceType {
    full_name: String,
    text: String,
}

/// `text.replace(/\s+/g, " ").trim()`.
fn squash(text: &str) -> Result<String, JsError> {
    Ok(trim(&re!(r"\s+", "g").replace(text, " ")?).to_owned())
}

fn without_attributes(text: &str) -> Result<String, JsError> {
    Ok(trim(&re!(r"^(?:\s*\[[^\]]*\])+", "").replace(text, "")?).to_owned())
}

/// The text before the first top-level `=` that is an initializer.
fn before_initializer(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 0_usize;
    for (i, &c) in bytes.iter().enumerate() {
        if b"([{<".contains(&c) {
            depth += 1;
        } else if b")]}>".contains(&c) {
            depth = depth.saturating_sub(1);
        } else if c == b'=' && depth == 0 {
            let next = bytes.get(i + 1);
            let prev = i.checked_sub(1).and_then(|p| bytes.get(p));
            if !matches!(next, Some(b'=' | b'>'))
                && !matches!(prev, Some(b'=' | b'!' | b'<' | b'>'))
            {
                return trim(text.get(..i).unwrap_or(text));
            }
        }
    }
    text
}

/// A member's signature: no body, no initializer; an expression-bodied property reads as
/// `{ get; }`.
fn member_signature(header: &str) -> Result<String, JsError> {
    let squashed = squash(&without_attributes(header)?)?;
    let h = before_initializer(&squashed);
    let Some((left, _)) = h.split_once("=>") else {
        return Ok(h.to_owned());
    };
    let left = trim(left);
    Ok(if left.contains('(') {
        left.to_owned()
    } else {
        format!("{left} {{ get; }}")
    })
}

struct TypeCtx {
    full_name: String,
    public: bool,
    interface: bool,
    enumeration: bool,
    header: String,
    members: Vec<String>,
}

enum Ctx {
    Namespace(String),
    Type(usize),
    Member {
        owner: usize,
        header: String,
        property: bool,
        accessors: Vec<String>,
    },
    Block,
}

#[derive(Default)]
struct Reader {
    stack: Vec<Ctx>,
    types: Vec<TypeCtx>,
    file_namespace: String,
}

fn joined(scope: &str, name: &str) -> String {
    if scope.is_empty() {
        name.to_owned()
    } else {
        format!("{scope}.{name}")
    }
}

/// The accessor a header names, when it is not narrowed by a modifier of its own.
fn open_accessor(found: Option<sb_js::Captures>) -> Option<String> {
    let found = found?;
    if crate::re::group(&found, 1).is_some_and(|m| !m.is_empty()) {
        return None;
    }
    crate::re::group(&found, 2)
}

impl Reader {
    fn scope_name(&self) -> String {
        let mut names = vec![self.file_namespace.as_str()];
        for ctx in &self.stack {
            match ctx {
                Ctx::Namespace(name) => names.push(name),
                Ctx::Type(at) => {
                    let full = &self.types[*at].full_name;
                    names.push(full.rsplit('.').next().unwrap_or(full));
                }
                _ => {}
            }
        }
        names.retain(|n| !n.is_empty());
        names.join(".")
    }

    fn is_public_member(&self, owner: usize, header: &str) -> Result<bool, JsError> {
        let owner = &self.types[owner];
        Ok(owner.public
            && if owner.interface {
                !re!(r"\b(?:private|protected|internal)\b", "").test(header)?
            } else {
                re!(r"\bpublic\b", "").test(header)?
            })
    }

    /// The index of the type `header` declares, which it records.
    fn type_declaration(&mut self, header: &str) -> Result<Option<usize>, JsError> {
        let wide = units(header);
        let decl = re!(
            r"(?:^|\s)(class|struct|interface|enum|record(?:\s+(?:class|struct))?)\s+([A-Za-z_]\w*)",
            ""
        )
        .exec_u(&wide)?;
        let Some(decl) = decl else { return Ok(None) };
        let (Some((at, _)), Some(kind), Some(name)) =
            (decl.get(0), decl.group(&wide, 1), decl.group(&wide, 2))
        else {
            return Ok(None);
        };
        let before = String::from_utf16_lossy(&wide[..at]);
        if before.contains('(') {
            return Ok(None);
        }
        let (kind, name) = (
            String::from_utf16_lossy(kind),
            String::from_utf16_lossy(name),
        );
        let full_name = joined(&self.scope_name(), &name);
        let outer_public = match self.stack.last() {
            Some(Ctx::Type(parent)) => self.types[*parent].public,
            _ => true,
        };
        let pattern = format!(r"\b{}\s+{name}\b", re!(r"\s+", "g").replace(&kind, r"\s+")?);
        let renamed =
            Regex::new(&pattern, "")?.replace(header, &format!("{kind} global::{full_name}"))?;
        self.types.push(TypeCtx {
            public: outer_public && re!(r"\bpublic\b", "").test(&before)?,
            interface: kind.contains("interface"),
            enumeration: kind == "enum",
            header: renamed,
            members: Vec::new(),
            full_name,
        });
        Ok(Some(self.types.len() - 1))
    }

    fn open(&mut self, raw: &str) -> Result<(), JsError> {
        let header = squash(&without_attributes(raw)?)?;
        match self.stack.last() {
            None | Some(Ctx::Namespace(_) | Ctx::Type(_)) => {
                let parent_type = match self.stack.last() {
                    Some(Ctx::Type(at)) => Some(*at),
                    _ => None,
                };
                let ns = re!(r"^namespace\s+([\w.]+)$", "").group(&header)?;
                if let Some(name) = ns
                    && parent_type.is_none()
                {
                    self.stack.push(Ctx::Namespace(name));
                    return Ok(());
                }
                if let Some(at) = self.type_declaration(&header)? {
                    self.stack.push(Ctx::Type(at));
                    return Ok(());
                }
                if let Some(owner) = parent_type
                    && !self.types[owner].enumeration
                    && !header.is_empty()
                    && self.is_public_member(owner, &header)?
                {
                    self.stack.push(Ctx::Member {
                        owner,
                        property: !header.contains('('),
                        header,
                        accessors: Vec::new(),
                    });
                    return Ok(());
                }
            }
            Some(Ctx::Member { .. }) => {
                let found = re!(
                    r"^((?:(?:private|protected|internal)\s+)*)(get|set|init|add|remove)$",
                    ""
                )
                .exec(&header)?;
                if let Some(name) = open_accessor(found)
                    && let Some(Ctx::Member { accessors, .. }) = self.stack.last_mut()
                {
                    accessors.push(name);
                }
            }
            Some(Ctx::Block) => {}
        }
        self.stack.push(Ctx::Block);
        Ok(())
    }

    fn close(&mut self, raw: &str) -> Result<(), JsError> {
        match self.stack.pop() {
            Some(Ctx::Type(at)) if self.types[at].enumeration => {
                let identifier = re!(r"^[A-Za-z_]\w*$", "");
                for member in raw.split(',') {
                    let squashed = squash(&without_attributes(member)?)?;
                    let name = re!(r"[\s=]", "").split(&squashed)?;
                    let name = name.into_iter().next().unwrap_or_default();
                    if identifier.test(&name)? {
                        self.types[at].members.push(name);
                    }
                }
            }
            Some(Ctx::Member {
                owner,
                header,
                property,
                accessors,
            }) => {
                // An initializer's or an expression body's braces are not the member's.
                let signature = member_signature(&header)?;
                let member = if signature != header {
                    signature
                } else if property {
                    let accessors: String = accessors.iter().map(|a| format!("{a}; ")).collect();
                    format!("{header} {{ {accessors}}}")
                } else {
                    header
                };
                self.types[owner].members.push(member);
            }
            _ => {}
        }
        Ok(())
    }

    fn statement(&mut self, raw: &str) -> Result<(), JsError> {
        let header = squash(raw)?;
        if header.is_empty() {
            return Ok(());
        }
        if matches!(
            self.stack.last(),
            None | Some(Ctx::Namespace(_) | Ctx::Type(_))
        ) {
            let ns = re!(r"^namespace\s+([\w.]+)$", "").group(&header)?;
            if let Some(name) = ns
                && self.stack.is_empty()
            {
                self.file_namespace = name;
                return Ok(());
            }
            // A declaration with no body: a positional record, or a delegate type.
            let decl = squash(&without_attributes(raw)?)?;
            if self.type_declaration(&decl)?.is_some() {
                return Ok(());
            }
            let in_type = matches!(self.stack.last(), Some(Ctx::Type(_)));
            if !in_type {
                self.delegate_type(&decl)?;
                return Ok(());
            }
        }
        match self.stack.last() {
            Some(&Ctx::Type(owner)) => {
                if !self.types[owner].enumeration
                    && self.is_public_member(owner, &without_attributes(&header)?)?
                {
                    let member = member_signature(&header)?;
                    self.types[owner].members.push(member);
                }
            }
            Some(Ctx::Member { .. }) => {
                let found = re!(
                    r"^((?:(?:private|protected|internal)\s+)*)(get|set|init|add|remove)\b",
                    ""
                )
                .exec(&without_attributes(&header)?)?;
                if let Some(name) = open_accessor(found)
                    && let Some(Ctx::Member { accessors, .. }) = self.stack.last_mut()
                {
                    accessors.push(name);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn delegate_type(&mut self, decl: &str) -> Result<(), JsError> {
        let wide = units(decl);
        let found =
            re!(r"\bdelegate\s+.+?\s([A-Za-z_]\w*)\s*(?:<[^()]*>)?\s*\(", "").exec_u(&wide)?;
        let Some(found) = found else { return Ok(()) };
        let (Some((start, end)), Some(name)) = (found.get(0), found.group(&wide, 1)) else {
            return Ok(());
        };
        if !re!(r"\bpublic\b", "").test_u(&wide[..start])? {
            return Ok(());
        }
        let whole = &wide[start..end];
        let at = start
            + whole
                .windows(name.len())
                .rposition(|w| w == name)
                .unwrap_or_default();
        let name = String::from_utf16_lossy(name);
        let scope = self.scope_name();
        let dotted = if scope.is_empty() {
            String::new()
        } else {
            format!("{scope}.")
        };
        self.types.push(TypeCtx {
            full_name: joined(&scope, &name),
            public: true,
            interface: false,
            enumeration: false,
            header: format!(
                "{}global::{dotted}{}",
                String::from_utf16_lossy(&wide[..at]),
                String::from_utf16_lossy(&wide[at..])
            ),
            members: Vec::new(),
        });
        Ok(())
    }
}

/// Public types and members of one C# file, by a brace-level reading of its declarations; no
/// body text survives.
fn public_types_of(source: &str) -> Result<Vec<SurfaceType>, JsError> {
    let code = without_directives(&scan_csharp(&units(source), false)?.code)?;
    let code = String::from_utf16_lossy(&code);
    let mut reader = Reader::default();
    let mut start = 0;
    for (i, c) in code.match_indices(['{', '}', ';']) {
        let segment = code.get(start..i).unwrap_or_default();
        match c {
            "{" => reader.open(segment)?,
            "}" => reader.close(segment)?,
            _ => reader.statement(segment)?,
        }
        start = i + 1;
    }
    Ok(reader
        .types
        .into_iter()
        .filter(|t| t.public)
        .map(|t| {
            let text = if t.enumeration {
                format!("{} {{ {} }}", t.header, t.members.join(", "))
            } else {
                let mut lines = vec![t.header];
                lines.extend(t.members.iter().map(|m| format!("  {m}")));
                lines.join("\n")
            };
            SurfaceType {
                full_name: t.full_name,
                text,
            }
        })
        .collect())
}

/// Stems for ranking, with an interface's `I` split off.
fn surface_tokens(text: &str) -> Result<Vec<String>, JsError> {
    let split = re!(r"(\p{Lu})(\p{Lu}\p{Ll})", "gu").replace(text, "$1 $2")?;
    Ok(requirement_tokens(&split))
}

const DEFAULT_CAP: usize = 16_000;

/// The project's public surface for the test writer: public type and member signatures of the
/// game's runtime assemblies, never a body, never test or editor code, never Assembly-CSharp,
/// plus Strada.Core.Play's contracts. Types sharing the most stems with the rows come first; what
/// the cap (16000 when `None`) leaves out is counted.
pub fn public_surface_digest(
    project_root: &str,
    rank_tokens: &[String],
    cap: Option<usize>,
) -> Result<String, AcceptanceFilesError> {
    let cap = cap.unwrap_or(DEFAULT_CAP);
    let root = resolve_root(project_root);
    let owners = scan_assemblies(&root)?.owners;
    // A script compiles into the assembly of the nearest asmdef (or asmref) above it.
    let in_game = |rel: &str| {
        let mut dir = rel.rsplit_once('/').map_or(rel, |(dir, _)| dir);
        loop {
            if let Some(owner) = owners.get(dir) {
                return owner.game;
            }
            let Some((above, _)) = dir.rsplit_once('/') else {
                return false;
            };
            dir = above;
        }
    };
    let rank: HashSet<&str> = rank_tokens.iter().map(String::as_str).collect();
    let mut types: Vec<(usize, SurfaceType)> = Vec::new();
    walk_project(&root, "Assets", &mut |rel, abs| {
        if !rel.ends_with(".cs") {
            return Ok(());
        }
        let mut folders: Vec<&str> = rel.split('/').collect();
        folders.pop();
        for folder in folders {
            if re!(r"^(?:editor|tests?)$", "i").test(folder)? {
                return Ok(());
            }
        }
        if !in_game(rel) {
            return Ok(());
        }
        let Some(text) = read_text(abs, 1_000_000) else {
            return Ok(());
        };
        for found in public_types_of(&text)? {
            let score = surface_tokens(&format!("{} {}", found.full_name, found.text))?
                .iter()
                .filter(|t| rank.contains(t.as_str()))
                .count();
            types.push((score, found));
        }
        Ok(())
    })?;
    types.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| cmp16(&a.1.full_name, &b.1.full_name))
    });

    let head = format!(
        "// Public surface of the game's runtime assemblies: signatures only, no bodies.\n\
         // Spell every type in a check from the root, as printed here: global::Namespace.Type.\n\
         \n\
         {STRADA_PLAY_SURFACE}"
    );
    if len16(&head) > cap {
        return Ok(slice16(&head, 0, Some(i64::try_from(cap).unwrap_or(i64::MAX))).into_owned());
    }
    let omitted_line = |n: usize| format!("\n\n// … {n} more type(s) not shown (cap)");
    let reserve = len16(&omitted_line(types.len()));
    let mut out = head;
    let mut omitted = 0;
    for (_, found) in &types {
        let block = format!("\n\n{}", found.text);
        if len16(&out) + len16(&block) + reserve > cap {
            omitted += 1;
        } else {
            out.push_str(&block);
        }
    }
    if omitted > 0 {
        out.push_str(&omitted_line(omitted));
    }
    Ok(out)
}

/// What the writer is told about the harness: how its parts are wrapped, what it may call, and
/// the rules `lint_acceptance_body` enforces.
pub fn harness_api_doc(injection: Option<&InputInjection>) -> String {
    let input = match injection {
        None => "Input goes through Input System device events when the project has the Input System with the new input handling, else through EventSystem pointer events (UI and raycast-hit objects only).".to_owned(),
        Some(i) if i.route == InputRoute::None => format!(
            "No input can be injected in this project: {}. An input row cannot be checked here — return it in \"unbound\" with missingObservable naming what is needed.",
            i.detail
        ),
        Some(i) => format!("Input in this project: {}.", i.detail),
    };
    include_str!("harness_api_doc.txt").replace("{input}", &input)
}
