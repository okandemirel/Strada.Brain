//! `gdd_repository`: the design document a campaign carries, how it drifts, is amended,
//! drafted, named and persisted.

use std::fs;

use sb_acceptance::campaign::file_freshness::written_before;
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::requirement_ledger::describe_amendment;
use sb_js::path::{basename, extname, join};
use sb_js::{JsString, dir};
use sb_rt::Owned;
use sb_tools::agents::tools::document_text::{RICH_DOCUMENT_EXTENSIONS, extract_document_text};
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;

use super::super::gdd_repository::{
    Located, NAMED_TEXT_EXTENSIONS, drafted_gdd_paths, gdd_name_distance, is_gdd_name,
    locate_named_gdd, path_is_inside_project, read_gdd_bytes, read_gdd_file, sha256_of,
    write_new_file,
};
use super::super::manager::{info, warn};
use super::super::stubs_cam5::{Amended, NamedGdd};
use super::super::{CampaignCell, CampaignManager};
use crate::Error;
use crate::campaign::supplied_gdd_path::unused_docs_path;
use crate::re::{Rx, js_regex};
use crate::units::{js, lossy, units};

js_regex!(BACKSLASHES, r"\\", "g");
js_regex!(LAST_EXTENSION, r"\.[^.]+$", "");
js_regex!(NOT_WORD_RUN, r"[^\w-]+", "g");
js_regex!(EDGE_UNDERSCORES, r"^_+|_+$", "g");

impl CampaignManager {
    /// The GDD's text, however this campaign carries it: the document on disk, when there is
    /// one, then the intake copy.
    pub(crate) fn gdd_text_of(&self, campaign: Option<&Campaign>) -> Option<JsString> {
        let campaign = campaign?;
        let on_disk = campaign
            .gdd_path
            .as_deref()
            .filter(|p| !p.is_empty())
            .and_then(|p| read_gdd_file(&self.project_root, p));
        on_disk.or_else(|| campaign.gdd_text.clone())
    }

    /// The document a campaign task's runs are held to: the same text the delivery gate
    /// judges.
    pub fn design_doc_of(&self, campaign_id: &str) -> Result<RunDesignDoc, Error> {
        let campaign = self.storage.get(campaign_id)?;
        let campaign = campaign.as_ref().map(|c| &c.campaign);
        let Some(text) = self.gdd_text_of(campaign) else {
            return Ok(RunDesignDoc::default());
        };
        // THE FILE, only when it holds this very text.
        let path = campaign
            .and_then(|c| c.gdd_path.clone())
            .filter(|p| read_gdd_file(&self.project_root, p).as_ref() == Some(&text));
        Ok(RunDesignDoc {
            text: Some(text.to_string_lossy()),
            path,
        })
    }

    /// Is the GDD on disk still the document that was approved? Nothing when it is; otherwise
    /// the reason.
    pub(crate) fn gdd_drift_of(&self, campaign: &CampaignCell) -> Result<Option<String>, Error> {
        let Some(gdd_path) = campaign.with(|c| c.gdd_path.clone()) else {
            return Ok(None);
        };
        let Some(on_disk) = read_gdd_file(&self.project_root, &gdd_path) else {
            return Ok(Some(format!(
                "the approved GDD at {gdd_path} cannot be read, so nothing can be judged against it"
            )));
        };
        if campaign.with(|c| c.gdd_sha256.is_none()) {
            campaign.with(|c| {
                let approved = c.gdd_text.as_ref().unwrap_or(&on_disk);
                c.campaign.gdd_sha256 = Some(sha256_of(approved));
            });
            self.persist(campaign, false)?;
        }
        let now = sha256_of(&on_disk);
        let approved = campaign.with(|c| c.gdd_sha256.clone()).unwrap_or_default();
        if now == approved {
            return Ok(None);
        }
        Ok(Some(format!(
            "the GDD on disk ({gdd_path}) is not the approved document (approved {}, on disk {}): \
             the proofs would be judged against a document nobody approved — acknowledge the \
             amendment or restore the file",
            sb_js::slice16(&approved, 0, Some(8)),
            sb_js::slice16(&now, 0, Some(8)),
        )))
    }

    /// Take the GDD as it is on disk NOW as the approved document, and say what that did to
    /// the requirement rows.
    pub(crate) fn amend_approved_gdd(&self, campaign_id: &str) -> Result<Option<Amended>, Error> {
        let Some(campaign) = self.storage.get(campaign_id)? else {
            return Ok(None);
        };
        let Some(gdd_path) = campaign.gdd_path.clone() else {
            return Ok(None);
        };
        let campaign: CampaignCell = Owned::new(campaign);
        // A draft still in revision is approved at the gate, never through this side door.
        if self.is_idea_mode_before_approval(&campaign) {
            return Ok(None);
        }
        let Some(on_disk) = read_gdd_file(&self.project_root, &gdd_path) else {
            return Ok(None);
        };
        let hash = sha256_of(&on_disk);
        campaign.with(|c| {
            c.campaign.gdd_sha256 = Some(hash.clone());
            c.campaign.gdd_text = Some(on_disk);
            c.campaign.gdd_revision = Some(c.gdd_revision.unwrap_or(0.0) + 1.0);
        });
        // THE ROWS FOLLOW THE DOCUMENT in the same save.
        let amendment = if campaign.with(|c| c.requirements.is_some()) {
            self.call_read_ledger(&campaign)?.amendment
        } else {
            None
        };
        self.persist(&campaign, false)?;
        let note = match amendment {
            Some(amendment) => {
                let mut lines = vec![describe_amendment(&amendment)];
                lines.extend(self.call_awaiting_prompt_note(&campaign)?);
                Some(super::join_with(&lines, "\n"))
            }
            None => None,
        };
        Ok(Some(Amended {
            hash: campaign.with(|c| c.gdd_sha256.clone()).unwrap_or_default(),
            note: note.filter(|n| !n.is_empty()),
        }))
    }

    /// The GDD a draft just wrote: the path the draft NAMED when it is a GDD inside the
    /// project, otherwise a file written since the draft began.
    pub(crate) fn drafted_gdd_path(
        &self,
        draft_task_id: Option<&str>,
        output: &JsString,
    ) -> Result<Option<String>, Error> {
        let tail = output.slice(-2000, None);
        let named = match drafted_gdd_paths(&tail)?.pop() {
            Some(found) => Some(lossy(&BACKSLASHES.sub(found.units(), "/")?)),
            None => None,
        };
        if let Some(named) = named
            && is_gdd_name(basename(&named))?
            && read_gdd_file(&self.project_root, &named).is_some()
        {
            return Ok(Some(named));
        }
        let root_id = draft_task_id.map(|id| self.lineage_root_of(id));
        let drafted_since = match root_id {
            Some(root) => self.task_manager.get_status(&root)?.map(|t| t.created_at),
            None => None,
        };
        self.find_newest_gdd_path(drafted_since)
    }

    /// Newest, closest-named GDD under docs/.
    pub(crate) fn find_newest_gdd_path(
        &self,
        written_since: Option<f64>,
    ) -> Result<Option<String>, Error> {
        struct Candidate {
            rel: String,
            mtime: f64,
            distance: f64,
        }
        let docs = join(&[&self.project_root, "docs"]);
        if !std::path::Path::new(&docs).exists() {
            return Ok(None);
        }
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut stack = vec![(docs, 0_u32)];
        while let Some((at, depth)) = stack.pop() {
            let Ok(entries) = dir::read_dir_sorted(&at) else {
                continue;
            };
            for entry in entries {
                let full = join(&[&at, &entry.name]);
                if entry.kind == dir::Kind::Directory {
                    if depth < 3 && !entry.name.starts_with('.') && entry.name != "node_modules" {
                        stack.push((full, depth + 1));
                    }
                } else if is_gdd_name(&entry.name)? {
                    // vanished mid-scan
                    let Ok(meta) = fs::metadata(&full) else {
                        continue;
                    };
                    // `.split(sep).join("/")`.
                    let rel = sb_js::path::relative(&self.project_root, &full, || {
                        std::env::current_dir()
                            .map(|d| d.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
                    .replace(std::path::MAIN_SEPARATOR, "/");
                    // `statSync` threw or `gddNameDistance` did: the catch takes both.
                    let Ok(distance) = gdd_name_distance(&rel) else {
                        continue;
                    };
                    candidates.push(Candidate {
                        rel,
                        mtime: super::mtime_ms(&meta),
                        distance,
                    });
                }
            }
        }
        // AMONG THE FILES THE DRAFT WROTE, when the caller knows when it began; nothing
        // fresh: every candidate.
        if let Some(since) = written_since
            && candidates.iter().any(|c| !written_before(c.mtime, since))
        {
            candidates.retain(|c| !written_before(c.mtime, since));
        }
        candidates.sort_by(|a, b| {
            let order = a.distance - b.distance;
            let order = if order == 0.0 {
                b.mtime - a.mtime
            } else {
                order
            };
            order.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(candidates.into_iter().next().map(|c| c.rel))
    }

    /// The design a message named by its path, the text to build from and the path that holds
    /// it, or what to say instead.
    pub(crate) fn read_named_gdd(&self, named: &str) -> Result<NamedGdd, Error> {
        const NOT_INSTEAD: &str = "I am not starting from another design in the repo in its place.";
        let refusal = |text: String| Ok(NamedGdd::Refusal(JsString::from(text)));
        let unreadable = || {
            refusal(format!(
                "I could not read `{named}` — check the path, or share the document and I'll \
                 build from that. {NOT_INSTEAD}"
            ))
        };
        let source = match locate_named_gdd(&self.env, &self.project_root, named)? {
            Located::Link => {
                return refusal(format!(
                    "`{named}` is a link, and I build only from a design inside this project — \
                     download it into docs/, or share the file here. {NOT_INSTEAD}"
                ));
            }
            Located::Outside => {
                return refusal(format!(
                    "`{named}` is outside this project, and I build only from a design inside \
                     it — copy it into docs/, or share the file here. {NOT_INSTEAD}"
                ));
            }
            Located::Several(several) => {
                let listed: Vec<String> = several.iter().map(|rel| format!("`{rel}`")).collect();
                return refusal(format!(
                    "`{named}` could be any of {} — name the one to build from. {NOT_INSTEAD}",
                    listed.join(", ")
                ));
            }
            Located::Missing => return unreadable(),
            Located::Path(path) => path,
        };
        let extension = sb_js::to_lower_case(extname(&source));
        if extension.is_empty() || NAMED_TEXT_EXTENSIONS.contains(&extension.as_str()) {
            // A file with no extension is read as text only when it is text.
            return match read_gdd_file(&self.project_root, &source) {
                Some(text) if !text.is_empty() && !text.units().contains(&0) => {
                    Ok(NamedGdd::Read {
                        text,
                        path: source.clone(),
                        source,
                    })
                }
                _ => unreadable(),
            };
        }
        if !RICH_DOCUMENT_EXTENSIONS.contains(&extension.as_str()) {
            return refusal(format!(
                "`{source}` is not a format I read a design from — Markdown, TXT, PDF, Word, \
                 ODT, RTF, PowerPoint or Excel. Save it as one of those, or paste the design \
                 into the message. {NOT_INSTEAD}"
            ));
        }
        let Some(raw) = read_gdd_bytes(&self.project_root, &source) else {
            return unreadable();
        };
        let text = extract_document_text(&source, &raw)?;
        match text {
            Some(text) if !sb_js::trim(&text).is_empty() => Ok(NamedGdd::Read {
                text: JsString::from(text),
                // BESIDE THE SOURCE, UNDER ITS WHOLE NAME.
                path: format!("{source}.md"),
                source,
            }),
            _ => refusal(format!(
                "I found `{source}`, but no text could be read from it — paste the design into \
                 the message, or keep it as Markdown, TXT or a PDF with selectable text. \
                 {NOT_INSTEAD}"
            )),
        }
    }

    /// Write a supplied GDD into docs/. The project-relative path, or nothing when the write
    /// failed.
    pub(crate) fn persist_supplied_gdd(
        &self,
        gdd_text: &JsString,
        source_name: &str,
        held: Option<bool>,
    ) -> Result<Option<String>, Error> {
        match self.write_supplied_gdd(gdd_text, source_name, held) {
            Ok(written) => Ok(written),
            Err(error) => {
                warn(
                    "Could not persist supplied GDD into docs/",
                    [("error", error.into())],
                );
                Ok(None)
            }
        }
    }

    fn write_supplied_gdd(
        &self,
        gdd_text: &JsString,
        source_name: &str,
        held: Option<bool>,
    ) -> Result<Option<String>, String> {
        let thrown = |e: sb_js::JsError| e.message;
        let stem = LAST_EXTENSION
            .sub(&units(source_name), "")
            .map_err(thrown)?;
        let word = NOT_WORD_RUN.sub(&stem, "_").map_err(thrown)?;
        let trimmed = EDGE_UNDERSCORES.sub(&word, "").map_err(thrown)?;
        let base_name = if trimmed.is_empty() {
            "Imported_GDD".to_owned()
        } else {
            lossy(&trimmed)
        };
        let rel_path = if held == Some(true) {
            unused_docs_path(&self.project_root, &base_name, gdd_text)
        } else {
            format!("docs/{base_name}.md")
        };
        let abs_path = join(&[&self.project_root, &rel_path]);
        // The same containment every GDD write has.
        if !path_is_inside_project(&self.project_root, &rel_path) {
            warn(
                "The supplied GDD's docs/ path leaves the project; the text stands alone",
                [("relPath", rel_path.into())],
            );
            return Ok(None);
        }
        let current = fs::read(&abs_path)
            .ok()
            .map(|bytes| js(units(&String::from_utf8_lossy(&bytes))));
        if current.as_ref() != Some(gdd_text) {
            write_new_file(&abs_path, gdd_text)?;
            if let Some(current) = current {
                info(
                    "Supplied GDD replaced an older document of the same name in docs/",
                    [
                        ("relPath", rel_path.as_str().into()),
                        ("previousChars", (current.len() as f64).into()),
                        ("chars", (gdd_text.len() as f64).into()),
                    ],
                );
            }
        }
        Ok(Some(rel_path))
    }
}
