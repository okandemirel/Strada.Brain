//! `gates::delivery`: what is measured of the tree before a delivery, and the prompts the
//! gates write their measurements into.

use std::fs;

use sb_acceptance::campaign::campaign_storage::AssumptionEntry;
use sb_acceptance::campaign::device_run::DEVICE_CAPTURE_DIR;
use sb_acceptance::campaign::file_freshness::written_before;
use sb_acceptance::campaign::gdd_platform::gdd_platform;
use sb_acceptance::campaign::model::{Campaign, CampaignMilestone};
use sb_acceptance::campaign::playmode_run::{
    PLAYMODE_RUN_RECORD_REL, PlaymodeRunEvidence, read_playmode_run, suite_disagrees_with_receipt,
};
use sb_acceptance::campaign::producer_evidence::{
    AskedMedium, EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceRefusal,
};
use sb_acceptance::campaign::project_identity::{identity_answers_spec, read_project_identity};
use sb_acceptance::campaign::visual_conformance::{art_direction_text, extract_look_description};
use sb_codeintel::intelligence::framework::process::exec_file_sync;
use sb_js::path::join;
use sb_js::{JsString, dir};
use sb_rt::{date_now, start};
use sb_verify::agents::autonomy::art_direction::asks_for_flat_art;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, PLACEHOLDER_GRADE_RULE, RuntimeSceneEvidence, assess_built_as_specified,
};
use sb_verify::agents::autonomy::gdd_dimensionality::describe_dimensionality;
use sb_verify::agents::autonomy::gdd_media::describe_media;
use sb_verify::agents::autonomy::spec_scope::assess_spec_scope_of_text;

use super::super::coverage::{coverage_gap_items, is_art_gap};
use super::super::gdd_repository::read_gdd_file;
use super::super::manager::warn;
use super::super::scope_service::CompileVerdict;
use super::super::transition::current_milestone;
use super::super::{CampaignCell, CampaignManager};
use super::ticket::{TicketBinding, TicketFailure};
use super::{cat, join_with, mtime_ms};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{js, sl, units};

/// Delimits the re-measured structure block so a resubmit replaces it.
const STRUCTURE_OPEN: &str = "<<MEASURED NOW — what the shipped scenes render>>";
const STRUCTURE_CLOSE: &str = "<</MEASURED NOW>>";
/// How much of the measurement the prompt carries before it says it trimmed.
const STRUCTURE_MAX_CHARS: usize = 3_400;

js_regex!(
    STRUCTURE_BLOCK,
    r"\n*<<MEASURED NOW — what the shipped scenes render>>[\s\S]*?<</MEASURED NOW>>",
    "g"
);
// "ALSO, ALREADY MEASURED: …" up to the next blank line.
js_regex!(
    LEGACY_STRUCTURE_SENTENCE,
    r"\n\nALSO, ALREADY MEASURED: [^\n]*(?:\n(?!\n)[^\n]*)*",
    "g"
);
js_regex!(
    STALE_REFUSAL_PARAGRAPH,
    r"\n\nDELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES:[\s\S]*?(?=\n\n|$)",
    "g"
);
js_regex!(
    REFUSAL_LINE,
    r"(THE GAME IS NOT BUILT AS THE GDD SPECIFIES:)[^\n]*",
    ""
);
js_regex!(INVENTORY_LINE, r"^Project (art|audio):", "");
js_regex!(CAPTURE_FILE, r"\.(png|jpg|mp4)$", "i");
js_regex!(LEDGER_UNRECORDED, "evidence ledger", "u");
js_regex!(
    BUILDS_SOMETHING,
    r"\.(cs|unity|prefab|asset|mat|shader|json|png|jpg|fbx|obj|anim|controller)$",
    "i"
);
js_regex!(DOCS_PREFIX, r"^docs\/", "i");

/// `{ refusal?, lines }` of the structural measurement.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Structure {
    pub refusal: Option<String>,
    pub lines: Vec<JsString>,
}

/// `{ run, missing? }` of the campaign's own run of the suite.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SuiteMeasurement {
    pub run: PlaymodeRunEvidence,
    pub missing: Option<JsString>,
}

/// The sprite textures of the project, and how many are placeholder-grade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlaceholderCount {
    pub sprites: f64,
    pub placeholders: f64,
}

/// The capture roots that exist.
fn capture_roots(project_root: &str) -> Vec<String> {
    [
        join(&[project_root, "Recordings"]),
        join(&[project_root, "Assets", "Art", "Prerendered"]),
    ]
    .into_iter()
    .filter(|r| std::path::Path::new(r).exists())
    .collect()
}

/// Every capture file under the roots, a device's screens left out: the one walk of
/// `freshCaptureEvidence` and `countCaptureFiles`, at most 20,000 entries and the rest of
/// the folder that passes it.
fn each_capture_file(project_root: &str, mut found: impl FnMut(String)) -> Result<(), Error> {
    let mut scanned = 0_usize;
    let mut stack = capture_roots(project_root);
    while scanned < 20_000 {
        let Some(at) = stack.pop() else {
            break;
        };
        let Ok(entries) = dir::read_dir_sorted(&at) else {
            continue;
        };
        for entry in entries {
            scanned += 1;
            let full = join(&[&at, &entry.name]);
            if entry.kind == dir::Kind::Directory {
                // A device's screen is not a frame of the sprint's work.
                if entry.name != DEVICE_CAPTURE_DIR {
                    stack.push(full);
                }
            } else if CAPTURE_FILE.test(&units(&entry.name))? {
                found(full);
            }
        }
    }
    Ok(())
}

/// `assessBuiltAsSpecified`'s art direction: the section, or the whole document.
fn art_direction(gdd_text: Option<&JsString>) -> Result<Option<JsString>, Error> {
    let look = match gdd_text.filter(|t| !t.is_empty()) {
        Some(text) => Some(extract_look_description(text.clone())?),
        None => None,
    };
    Ok(art_direction_text(look.as_ref(), gdd_text)?)
}

impl CampaignManager {
    /// Is there a frame of this sprint's work: recent, not tiny, and not one image repeated?
    pub(crate) fn fresh_capture_evidence(
        &self,
        milestone: &CampaignMilestone,
    ) -> Result<bool, Error> {
        let since = self.call_sprint_start_ms(milestone)?;
        let mut fresh: Vec<(String, u64)> = Vec::new();
        each_capture_file(&self.project_root, |full| {
            if let Ok(meta) = fs::metadata(&full)
                && !written_before(mtime_ms(&meta), since)
            {
                fresh.push((full, meta.len()));
            }
        })?;
        // A recent file is not yet evidence: tiny files are none, and several frames must
        // not all be the same bytes.
        fresh.retain(|(_, size)| *size > 1024);
        if fresh.is_empty() {
            return Ok(false);
        }
        if fresh.len() >= 2 {
            // Best-effort: a frame that cannot be read leaves recency and size to stand.
            let read: std::io::Result<Vec<Vec<u8>>> = fresh
                .iter()
                .take(12)
                .map(|(path, _)| fs::read(path))
                .collect();
            if let Ok(frames) = read
                && frames.windows(2).all(|pair| pair.first() == pair.last())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Total capture artifacts under the project's recording roots.
    pub(crate) fn count_capture_files(&self) -> Result<f64, Error> {
        let mut count = 0_u32;
        each_capture_file(&self.project_root, |_| count += 1)?;
        Ok(f64::from(count))
    }

    /// Put the CURRENT structural measurement in the final sprint's prompt, on every submit.
    pub(crate) fn attach_structure_measurement(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        let Some(prompt) = campaign.with(|c| {
            c.milestones
                .iter()
                .find(|m| m.spec.id == milestone_id)
                .map(|m| m.spec.prompt.clone())
        }) else {
            return Ok(());
        };
        let store = |text: Vec<u16>| {
            campaign.with(|c| {
                if let Some(m) = c
                    .campaign
                    .milestones
                    .iter_mut()
                    .find(|m| m.spec.id == milestone_id)
                {
                    m.spec.prompt = js(text);
                }
            });
        };
        let stripped = STRUCTURE_BLOCK.sub(prompt.units(), "")?;
        // A structural sentence an older gate block left behind is a second, stale
        // measurement next to this one.
        let stripped = LEGACY_STRUCTURE_SENTENCE.sub(&stripped, "")?;
        let structure = {
            let snapshot = campaign.with(|c| c.campaign.clone());
            self.measure_delivery_structure(&snapshot)?
        };
        // A bounce's "DELIVERY REFUSED" paragraph must say what is refused NOW.
        let mut failed = None;
        let stripped = STALE_REFUSAL_PARAGRAPH.sub_fn(&stripped, &mut |found, input| {
            let paragraph = found.group(input, 0).unwrap_or_default();
            match structure.refusal.as_deref().filter(|r| !r.is_empty()) {
                Some(refusal) => REFUSAL_LINE
                    .sub(paragraph, &format!("$1 {refusal}"))
                    .unwrap_or_else(|error| {
                        failed = Some(error);
                        paragraph.to_vec()
                    }),
                None => Vec::new(),
            }
        })?;
        if let Some(error) = failed {
            return Err(error.into());
        }
        let mut inventory: Vec<JsString> = Vec::new();
        let mut rest: Vec<JsString> = Vec::new();
        for line in &structure.lines {
            if INVENTORY_LINE.test(line.units())? {
                inventory.push(line.clone());
            } else {
                rest.push(line.clone());
            }
        }
        let parts: Vec<JsString> = structure
            .refusal
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| JsString::from(format!("REFUSED: {r}")))
            .chain(inventory)
            .chain(rest)
            .filter(|l| !l.is_empty())
            .collect();
        let body = join_with(&parts, "\n- ");
        if body.is_empty() {
            store(stripped);
            return Ok(());
        }
        // No silent cap: a trimmed measurement says it was trimmed.
        let mut shown = body.units().to_vec();
        if body.len() > STRUCTURE_MAX_CHARS {
            // Cut on a line boundary, not mid-word.
            let head = sl(body.units(), 0, STRUCTURE_MAX_CHARS);
            let needle = units("\n- ");
            let last_break = head.windows(needle.len()).rposition(|w| w == needle);
            let kept = match last_break.filter(|&at| at > 0) {
                Some(at) => sl(head, 0, at),
                None => head,
            };
            shown = kept.to_vec();
            shown.extend(units(
                "\n- (measurement trimmed here; re-run the structural check yourself for the rest)",
            ));
        }
        // WHERE THE DESIGN IS, never "the GDD" with no file behind it.
        let design = match campaign.with(|c| c.gdd_path.clone()) {
            Some(path) => format!(
                "It is not the design: read the sections of {path} your change implements and build what they specify. "
            ),
            None => "It is not the design. This campaign's GDD is not saved in the project, so no file holds it — do not look \
                     for one: a design document in the repo is another document. Build what this prompt states of the GDD. "
                .to_owned(),
        };
        let mut out = stripped;
        out.extend(units(&format!("\n\n{STRUCTURE_OPEN}\n- ")));
        out.extend(shown);
        out.extend(units(&format!(
            "\n\
             This is a file-level measurement of the tree as it stands, not a review of your plan. \
             If it says the scenes render nothing, binding the project's own prefabs into the entry scene \
             is the sprint's work — not a document about it.\n\
             DO NOT AUDIT. Counting or listing what exists is not the task, and an inventory will be \
             rejected. Do not re-audit the landed modules before acting: this measurement is that audit, \
             already done. {design}Spend the sprint on the change itself — open the \
             entry scene, place the named prefabs in it (unity_place_prefab), bind real sprites to their \
             renderers (unity_bind_sprite) instead of engine primitives, save the scene, and let a captured frame and the \
             unfiltered suite be your report. Art comes from the purchased library (unity_my_assets_cloud \
             'purchases' → 'download' → unity_import_asset_package) or the generators, which use the installed \
             local model by default — unity_generate_sprite draws up to 12 named sprites per call with `batch` \
             (one model load, ~50 s each), unity_generate_mesh for dimensional props, unity_generate_audio for \
             SFX presets and music loops. A result marked PLACEHOLDER or ✗ is not the element's visual.\n\
             DISCOVERY: the project is indexed — query vault_search (project vault, hybrid) first for any \
             symbol, module or prefab you need to find; use file_read only for exact contents of a file you \
             already know. Do not walk directories to learn the codebase.\n\
             {STRUCTURE_CLOSE}"
        )));
        store(out);
        Ok(())
    }

    /// The WHOLE PlayMode suite, run by the campaign for the final sprint. Never throws for a
    /// run that failed: it says what is missing.
    pub(crate) async fn measure_delivery_suite(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<SuiteMeasurement, Error> {
        let none = |missing: JsString| {
            Ok(SuiteMeasurement {
                run: PlaymodeRunEvidence::default(),
                missing: Some(missing),
            })
        };
        let Some(runner) = self.run_playmode_suite.clone() else {
            return none("the whole suite was not run by the campaign: no test verifier is configured (a sprint's own record is not delivery proof)".into());
        };
        // THE PREVIOUS RECORD GOES FIRST.
        let at = join(&[&self.project_root, PLAYMODE_RUN_RECORD_REL]);
        if let Err(message) = remove_forced(&at) {
            return none(
                format!("the previous suite record could not be removed ({message})").into(),
            );
        }
        if std::path::Path::new(&at).exists() {
            return none("the previous suite record could not be removed".into());
        }
        let since = date_now();
        let mut decision: Option<EvidenceDecision> = None;
        let mut ticket_run_id: Option<String> = None;
        let mut tool_detail: Option<JsString> = None;
        let root = self.project_root.clone();
        let ran = self
            .under_ticket(
                Some(campaign),
                Some(milestone_id),
                // A batch editor owns its process and must say how it ended.
                TicketBinding::new(
                    EvidenceKind::PlaymodeSuite,
                    AskedMedium::One(EvidenceMedium::Editor),
                ),
                |run_id| {
                    ticket_run_id = Some(run_id.clone());
                    let detail = &mut tool_detail;
                    let call = start(runner(root, run_id));
                    async move {
                        let out = call.await.map_err(Error::from)?;
                        let (receipt, said) = out.map_or((None, None), |o| (o.receipt, o.detail));
                        *detail = said;
                        Ok::<_, TicketFailure>(((), receipt))
                    }
                },
                |d| decision = Some(d.clone()),
            )
            .await;
        if let Err(error) = ran {
            let message = JsString::from(format!(
                "the whole suite could not be run by the campaign: {}",
                error.message()
            ));
            return none(message.slice(0, Some(400)));
        }
        let run = read_playmode_run(
            &self.project_root,
            since - 1000.0,
            ticket_run_id.as_deref(),
            date_now(),
        );
        let red = run.found && run.total.is_some() && run.green != Some(true);
        if red {
            let detail = run.detail.clone().unwrap_or_else(|| "no detail".into());
            let missing = cat(&[
                &units("the campaign's own run of the whole suite is not green: "),
                detail.units(),
            ]);
            return Ok(SuiteMeasurement {
                run,
                missing: Some(missing),
            });
        }
        if !run.found {
            let said = tool_detail
                .filter(|d| !d.is_empty())
                .map_or_else(Vec::new, |d| {
                    [&units(" (")[..], sl(d.units(), 0, 200), &units(")")].concat()
                });
            return none(cat(&[
                &units(
                    "no test run was observed: the campaign's run of the whole suite left no record",
                ),
                &said,
            ]));
        }
        if let Some(refused) = self.call_refused_proof(decision.as_ref(), "suite") {
            return none(refused);
        }
        if let Some(EvidenceDecision::Admitted { record, .. }) = &decision {
            return match suite_disagrees_with_receipt(record.payload.as_ref(), &run) {
                None => Ok(SuiteMeasurement { run, missing: None }),
                Some(substituted) => none(substituted),
            };
        }
        // NO RECEIPT, and none expected: only the id this ticket issued binds the record.
        if run.run_id == ticket_run_id.map(JsString::from) {
            Ok(SuiteMeasurement { run, missing: None })
        } else {
            none(
                "the suite record does not carry the run id the campaign issued for its own run"
                    .into(),
            )
        }
    }

    /// Does the project compile right now? Never throws and never guesses.
    pub(crate) async fn measure_compile(
        &self,
        campaign: Option<&CampaignCell>,
        milestone_id: Option<&str>,
    ) -> CompileVerdict {
        let unrun = |detail: JsString, refused: Option<JsString>| CompileVerdict {
            ok: false,
            receipt: None,
            ran: false,
            errors: None,
            detail: Some(detail),
            refused,
        };
        let Some(verify) = self.verify_compile.clone() else {
            return unrun("no compile verifier is configured".into(), None);
        };
        let mut decision: Option<EvidenceDecision> = None;
        let root = self.project_root.clone();
        let mut binding = TicketBinding::new(
            EvidenceKind::Compile,
            AskedMedium::AnyOf(vec![EvidenceMedium::Compiler, EvidenceMedium::Editor]),
        );
        binding.owns_process = Some(vec![EvidenceMedium::Compiler]);
        let ran = self
            .under_ticket(
                campaign,
                milestone_id,
                binding,
                |run_id| {
                    let call = start(verify(root, Some(run_id)));
                    async move {
                        let verdict = call.await.map_err(Error::from)?;
                        let receipt = verdict.receipt.clone();
                        Ok::<_, TicketFailure>((verdict, receipt))
                    }
                },
                |d| decision = Some(d.clone()),
            )
            .await;
        let verdict = match ran {
            Ok(verdict) => verdict,
            Err(error) => {
                let reason = error.message();
                // …and a proof that could not be recorded is refused the same way.
                let unrecorded = LEDGER_UNRECORDED.test(&units(&reason)).unwrap_or(false);
                return unrun(
                    format!("the compile check could not run ({reason})").into(),
                    unrecorded.then(|| reason.clone().into()),
                );
            }
        };
        // A TREE THAT COULD NOT BE BOUND IS NOT A BROKEN ONE.
        if let Some(EvidenceDecision::Refused {
            refusal: EvidenceRefusal::SourceDirty,
            ..
        }) = &decision
        {
            let said = verdict.detail.as_ref().map_or_else(Vec::new, |d| {
                [&units("; the verifier reported: ")[..], d.units()].concat()
            });
            return unrun(
                cat(&[
                    &units(
                        "NOT MEASURED — the project had uncommitted build inputs, so no compile result binds to a revision \
                         (the milestone commit did not land: check the git identity, commit hooks and the project write lock)",
                    ),
                    &said,
                ]),
                None,
            );
        }
        match self.call_refused_proof(decision.as_ref(), "compile") {
            None => verdict,
            Some(refused) => {
                let said = verdict.detail.as_ref().map_or_else(Vec::new, |d| {
                    [&units(" — the verifier reported: ")[..], d.units()].concat()
                });
                CompileVerdict {
                    ok: false,
                    detail: Some(cat(&[refused.units(), &said])),
                    refused: Some(refused),
                    ..verdict
                }
            }
        }
    }

    /// The project's sprite count and placeholder-grade count, or nothing when the scan could
    /// not run.
    pub(crate) fn measure_placeholder_art(&self, campaign_id: &str) -> Option<PlaceholderCount> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(probe) = self.probes.placeholder_art.borrow().clone() {
            let (sprites, placeholders) = probe();
            return Some(PlaceholderCount {
                sprites,
                placeholders,
            });
        }
        match assess_built_as_specified(&self.project_root, None, &AssessOptions::default()) {
            Ok(report) => report.measured.then_some(PlaceholderCount {
                sprites: report.art_inventory.sprites as f64,
                placeholders: report.art_inventory.placeholder_sprites as f64,
            }),
            Err(error) => {
                warn(
                    "Placeholder-art measurement could not run",
                    [("id", campaign_id.into()), ("error", error.message.into())],
                );
                None
            }
        }
    }

    /// The directive for an art remediation sprint that produced no art, or nothing when the
    /// gate does not apply.
    pub(crate) fn placeholder_art_gate(
        &self,
        campaign: &Campaign,
        milestone: &CampaignMilestone,
    ) -> Result<Option<String>, Error> {
        if !milestone.spec.id.starts_with("mcov") {
            return Ok(None);
        }
        // Only a sprint whose gap IS art is judged by the sprite count.
        let items = coverage_gap_items(milestone);
        if !items.is_empty() {
            let mut art = false;
            for item in &items {
                if is_art_gap(item)? {
                    art = true;
                    break;
                }
            }
            if !art {
                return Ok(None);
            }
        }
        let Some(start) = &milestone.evidence.placeholder_art_at_start else {
            return Ok(None);
        };
        if start.sprites < 10.0 || start.placeholders / start.sprites < 0.8 {
            return Ok(None);
        }
        // …and never against a document that ASKED for flat art.
        let gdd_text = self.gdd_text_of(Some(campaign)).unwrap_or_default();
        let look = extract_look_description(gdd_text.clone())?;
        let art_direction = art_direction_text(Some(&look), Some(&gdd_text))?.unwrap_or_default();
        if asks_for_flat_art(&art_direction.to_string_lossy())? {
            return Ok(None);
        }
        let Some(now) = self.measure_placeholder_art(&campaign.id) else {
            return Ok(None);
        };
        // Real art added under NEW names counts as much as a placeholder replaced.
        let real_before = start.sprites - start.placeholders;
        let real_now = now.sprites - now.placeholders;
        if now.placeholders < start.placeholders || real_now > real_before {
            return Ok(None);
        }
        let n = sb_js::number::number_to_string;
        Ok(Some(format!(
            "ART NOT PRODUCED: when this sprint began, {} of {} sprite textures were \
             placeholder-grade (flat shapes by their pixels: {PLACEHOLDER_GRADE_RULE}); now it is \
             {} of {}. Compiling, verifying and documenting did not change the art. \
             Produce real art NOW, before anything else: unity_generate_sprite with provider \"local\" (the installed \
             model draws a real sprite in under a minute). Call it with the SAME name and the SAME path as the placeholder \
             file: that overwrites the placeholder and keeps its .meta GUID, so every binding survives and no bind call is \
             needed — a new file beside the placeholder (e.g. <Name>_v2.png) leaves this count unchanged. Or \
             unity_my_assets_cloud action \"purchases\" → \"download\" → unity_import_asset_package for owned packs. \
             Then bind what you made. This sprint is judged by that count dropping, not by a report.",
            n(start.placeholders),
            n(start.sprites),
            n(now.placeholders),
            n(now.sprites),
        )))
    }

    /// The newest play-through's runtime scene dump, for the structural check: only the
    /// current sprint's, and only when it played to an outcome.
    pub(crate) fn latest_runtime_evidence(
        &self,
        campaign: &Campaign,
    ) -> Option<RuntimeSceneEvidence> {
        let verdict = current_milestone(campaign)?
            .evidence
            .playthrough_verdict
            .as_ref()?;
        if !(verdict.found && verdict.ok == Some(true)) {
            return None;
        }
        let dump = verdict.runtime.as_ref()?;
        let names = |list: &[JsString]| list.iter().map(JsString::to_string_lossy).collect();
        Some(RuntimeSceneEvidence {
            world_renderers: dump.world_renderers,
            sprite_renderers: dump.sprite_renderers,
            mesh_renderers: dump.mesh_renderers,
            sprites: names(&dump.sprites),
            meshes: names(&dump.meshes),
            primitive_meshes: dump.primitive_meshes,
            audio_sources: dump.audio_sources,
            audio_playing: dump.audio_playing,
        })
    }

    /// What the shipped scenes contain, and the document against them. A check that could not
    /// run says so.
    pub(crate) fn measure_delivery_structure(
        &self,
        campaign: &Campaign,
    ) -> Result<Structure, Error> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(probe) = self.probes.structure.borrow().clone() {
            let (refusal, lines) = probe(campaign);
            return Ok(Structure {
                refusal,
                lines: lines.iter().map(|l| l.as_str().into()).collect(),
            });
        }
        match self.structure_of(campaign) {
            Ok(structure) => Ok(structure),
            Err(error) => {
                let detail = JsString::from(error.message());
                warn(
                    "Structural delivery check could not run",
                    [
                        ("id", campaign.id.as_str().into()),
                        ("error", error.message().into()),
                    ],
                );
                Ok(Structure {
                    refusal: None,
                    lines: vec![cat(&[
                        &units("⚠️ the structural check of the shipped scenes could NOT run ("),
                        sl(detail.units(), 0, 160),
                        &units(") — nothing was measured about what the delivered game renders"),
                    ])],
                })
            }
        }
    }

    fn structure_of(&self, campaign: &Campaign) -> Result<Structure, Error> {
        // DELIVERY is judged against the whole GDD, so the whole text is read.
        let gdd_text = campaign.gdd_text.clone().or_else(|| {
            campaign
                .gdd_path
                .as_deref()
                .filter(|p| !p.is_empty())
                .and_then(|p| read_gdd_file(&self.project_root, p))
        });
        let art = art_direction(gdd_text.as_ref())?;
        let report = assess_built_as_specified(
            &self.project_root,
            None,
            &AssessOptions {
                runtime: self.latest_runtime_evidence(campaign),
                art_direction: art.map(|a| a.to_string_lossy()),
                walk_budget: None,
            },
        )?;
        let text = gdd_text.as_ref().map(JsString::to_string_lossy);
        let text = text.as_deref();
        // Sound, motion and effects, against what the shipped scenes carry.
        let media = describe_media(text, &report)?;
        let mut lines: Vec<JsString> = report
            .disclosures
            .iter()
            .map(|d| JsString::from(d.as_str()))
            .collect();
        lines.extend(describe_dimensionality(text, &report)?.lines);
        lines.extend(media.lines);
        // No silent caps.
        for note in report.incomplete.iter().take(5) {
            lines.push(format!("NOT measured: {note}").into());
        }
        if report.incomplete.len() > 5 {
            lines.push(
                format!(
                    "NOT measured: +{} further item(s), same scan",
                    report.incomplete.len() - 5
                )
                .into(),
            );
        }
        // WHO THE GAME SAYS IT IS.
        let identity = identity_answers_spec(
            &read_project_identity(&self.project_root, &|path| {
                sb_acceptance::campaign::how_to_run::read_file_utf8(path)
            })?,
            text,
            gdd_platform(gdd_text.clone())?.handheld,
        )?;
        if identity.measured {
            lines.extend(identity.lines.iter().map(|l| JsString::from(l.as_str())));
        }
        // AND RECORDED, not only printed.
        let milestone_id = current_milestone(campaign).map(|m| m.spec.id.clone());
        for assumption in &identity.assumptions {
            let recorded = self.storage.record_assumption(&AssumptionEntry {
                campaign_id: campaign.id.clone(),
                milestone_id: milestone_id.clone(),
                at_ms: date_now(),
                kind: assumption.kind.clone(),
                what: assumption.what.as_str().into(),
                value: assumption.value.as_str().into(),
                why: assumption.why.as_str().into(),
                source: "project-identity (ProjectSettings.asset vs the approved document)"
                    .to_owned(),
            });
            if let Err(error) = recorded {
                warn(
                    "Assumption could not be recorded",
                    [
                        ("id", campaign.id.as_str().into()),
                        ("what", assumption.what.as_str().into()),
                        ("error", Error::from(error).message().into()),
                    ],
                );
            }
        }
        let mut refusal = report.refusal.or(media.refusal).or(identity.refusal);
        // …OF THE DOCUMENT EVERY OTHER LINE HERE WAS JUDGED AGAINST.
        let scope = match text {
            Some(text) => Some(assess_spec_scope_of_text(
                &self.project_root,
                text,
                campaign.gdd_path.as_deref(),
                None,
                None,
            )?),
            None => None,
        };
        let Some(scope) = scope else {
            lines.push("GDD element schedule: this campaign carries no readable GDD text — nothing was compared against the code".into());
            return Ok(Structure { refusal, lines });
        };
        // A SCHEDULE THIS READER COULD NOT PARSE is not an absent schedule.
        if scope.schedule_unreadable {
            lines.push(
                "GDD element schedule: the document HOLDS a schedule table and none of its rows could be read — \
                 nothing was compared against the code"
                    .into(),
            );
        }
        // A TABLE READ ONLY AS FAR AS ITS FIRST BREAK certifies nothing about the rest.
        if scope.schedule_partial {
            lines.push(
                format!(
                    "GDD element schedule: the reader stopped part-way through the table — the {} element(s) below \
                     are what it read, not what the document schedules",
                    scope.scheduled
                )
                .into(),
            );
        }
        if scope.scheduled > 0 {
            let scheduled = scope.scheduled;
            if scope.missing.is_empty() {
                lines.push(
                    format!("GDD element schedule: all {scheduled} scheduled element(s) have a trace in code")
                        .into(),
                );
            } else {
                let missing = scope.missing.len();
                let named: Vec<String> = scope
                    .missing
                    .iter()
                    .take(8)
                    .map(|e| format!("{} {}", e.unlock, e.name))
                    .collect();
                let named = named.join(", ");
                let more = if missing > 8 {
                    format!(", +{} more", missing - 8)
                } else {
                    String::new()
                };
                lines.push(
                    format!("GDD element schedule: {missing} of {scheduled} scheduled element(s) have NO trace in code: {named}{more}")
                        .into(),
                );
                refusal.get_or_insert_with(|| {
                    format!(
                        "the GDD schedules {missing} element(s) the code never mentions ({named}{more}) — \
                         a delivery without them is not the game the GDD specifies"
                    )
                });
            }
        }
        Ok(Structure { refusal, lines })
    }

    /// True when everything this sprint committed is prose.
    pub(crate) fn changed_only_prose(&self, milestone: &CampaignMilestone) -> bool {
        let Some(since) = milestone
            .evidence
            .started_at_ms
            .filter(|s| *s != 0.0 && !s.is_nan())
        else {
            return false;
        };
        // Unmeasurable is never a refusal.
        let Some(iso) = sb_js::date::to_iso_string(since) else {
            return false;
        };
        let since = format!("--since={iso}");
        let Ok(out) = exec_file_sync(
            "git",
            &[
                "log",
                &since,
                "--name-only",
                "--pretty=format:",
                "--no-merges",
            ],
            Some(&self.project_root),
            20_000,
            false,
            &[],
        ) else {
            return false;
        };
        let files: Vec<&str> = out
            .split('\n')
            .map(sb_js::trim)
            .filter(|f| !f.is_empty())
            .collect();
        if files.is_empty() {
            return false; // nothing committed: the no-work gate owns that
        }
        !files.iter().any(|f| {
            let f = units(f);
            BUILDS_SOMETHING.test(&f).unwrap_or(false) && !DOCS_PREFIX.test(&f).unwrap_or(true)
        })
    }
}

/// `rmSync(path, { force: true })`, with the message Node gives what it throws.
fn remove_forced(path: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "{}, lstat '{path}'",
            sb_log::node_fs::reason(&error)
        )),
        Ok(meta) if meta.is_dir() => Err(format!(
            "Path is a directory: rm returned EISDIR (is a directory) {path}"
        )),
        Ok(_) => fs::remove_file(path)
            .map_err(|error| format!("{}, unlink '{path}'", sb_log::node_fs::reason(&error))),
    }
}
