//! The shape of the modules a run wrote, and whether the project is assembled.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_codeintel::agents::autonomy::csharp_source::is_vendor_path;

use crate::agents::autonomy::project_walk::{
    READ_CONCURRENCY, ReplayOptions, for_each_file_text, io, snapshot_tree,
};
use crate::text::{exists, join};
use crate::unity::project_fs::{SCENE_WALK_BUDGET, SCENE_WALK_VISIT_CAP, SceneWiringIo};
use crate::unity::rules::bypass::assess_framework_bypass;
use crate::unity::rules::services::assess_unregistered_services;
use crate::unity::rules::view_layer::assess_view_layer;
use crate::unity::rules::wiring::assess_scene_wiring;

use super::super::project_fs::{
    ASSET_CENSUS_BUDGET, AssetGuidCensus, CONFORMANCE_WALK_VISIT_CAP, PreparedScene,
    add_guid_tokens, assembly_name_of, declares_test, default_list_asmdefs, default_list_dir,
    default_source_sizes, default_test_sources, is_test_source_path, known_guid_census_async,
    module_dir, unfollowed,
};
use super::super::{
    Bypasses, Error, MAX_SOURCE_LINES, SourceSize, StradaConformanceGuard, Unregistered, Views,
    Wiring,
};

/// `name.split("/").pop().replace(/\.asmdef$/i, "")`, and the assembly the file declares.
fn assembly_at(root: &str, asmdef: &str) -> (String, String) {
    let normalized = asmdef.replace('\\', "/");
    let file = normalized.rsplit('/').next().unwrap_or_default();
    let file = match file.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("asmdef") => stem,
        _ => file,
    };
    let name = assembly_name_of(&join(&[root, &normalized]), file);
    (normalized, name)
}

fn is_test_assembly(name: &str) -> bool {
    re!(r"\.(Editor\.)?Tests$", "i").test(name).unwrap_or(false)
}

impl StradaConformanceGuard {
    /// Whether this guard will ever raise a gate.
    pub fn is_enabled(&self) -> bool {
        self.options.enabled != Some(false)
    }

    /// Spend one ask of a gate's budget: `None` once it is spent, else whether this is the last.
    pub(crate) fn ask(&self, gate: &'static str, limit: u32) -> Option<bool> {
        let mut state = self.state.borrow_mut();
        let seen = state.tool_calls_seen;
        let asked = state.asks.entry(gate).or_default();
        if asked.raised >= limit {
            return None;
        }
        // The same gate with no tool call in between is the same asking.
        if asked.at_call != Some(seen) {
            asked.raised += 1;
            asked.at_call = Some(seen);
        }
        Some(asked.raised == limit)
    }

    /// The touched module roots and the project they are under, when there are both.
    pub(super) fn modules(&self) -> Option<(Vec<String>, &str)> {
        let roots = self.state.borrow().touched_module_roots.items().to_vec();
        if roots.is_empty() {
            return None;
        }
        Some((roots, self.project_path()?))
    }

    fn asmdefs(&self, dir: &str) -> Result<Vec<String>, Error> {
        match &self.options.list_asmdefs {
            Some(list) => Ok(list(dir)),
            None => default_list_asmdefs(dir),
        }
    }

    /// Assembly names claimed by more than one `.asmdef`, across every touched module.
    pub(crate) fn duplicate_assembly_names(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let mut order: Vec<String> = Vec::new();
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        for module_root in &roots {
            let root = module_dir(project, module_root);
            for path in self.asmdefs(&root)? {
                let (normalized, name) = assembly_at(&root, &path);
                let locations = by_name.entry(name.clone()).or_insert_with(|| {
                    order.push(name);
                    Vec::new()
                });
                locations.push(format!("{module_root}/{normalized}"));
            }
        }
        Ok(Rc::new(
            order
                .iter()
                .filter_map(|name| {
                    let locations = by_name.get(name).filter(|l| l.len() > 1)?;
                    Some(format!("{name} ({})", locations.join(" and ")))
                })
                .collect(),
        ))
    }

    /// Test assemblies whose directory holds no test.
    pub(crate) fn empty_test_assemblies(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let mut empty = Vec::new();
        for module_root in &roots {
            let root = module_dir(project, module_root);
            for path in self.asmdefs(&root)? {
                let (normalized, name) = assembly_at(&root, &path);
                if !is_test_assembly(&name) {
                    continue;
                }
                // At the module root it would be credited with all the production code.
                let Some((folder, _)) = normalized.rsplit_once('/') else {
                    continue;
                };
                let dir = join(&[&root, folder]);
                if !exists(&dir) {
                    continue;
                }
                let sources = match &self.options.read_test_sources {
                    Some(read) => read(&dir),
                    None => default_test_sources(&dir)?,
                };
                let mut tested = false;
                for source in &sources {
                    if declares_test(source)? {
                        tested = true;
                        break;
                    }
                }
                if !tested {
                    empty.push(format!("{name} (in {module_root})"));
                }
            }
        }
        Ok(Rc::new(empty))
    }

    /// Module sources past the line limit, worst first.
    pub(crate) fn oversized_sources(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let mut oversized: Vec<(String, usize)> = Vec::new();
        for module_root in &roots {
            let dir = module_dir(project, module_root);
            if !exists(&dir) {
                continue;
            }
            let sizes: Vec<SourceSize> = match &self.options.read_source_sizes {
                Some(read) => read(&dir),
                None => default_source_sizes(&dir)?,
            };
            for source in sizes {
                // A test file's length is the number of cases it covers.
                if is_test_source_path(&source.path) {
                    continue;
                }
                // Only what this run wrote.
                if source.lines > MAX_SOURCE_LINES && self.wrote(&join(&[&dir, &source.path])) {
                    let label = format!("{} ({} lines)", source.path, source.lines);
                    oversized.push((label, source.lines));
                }
            }
        }
        oversized.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        Ok(Rc::new(
            oversized
                .into_iter()
                .take(5)
                .map(|(label, _)| label)
                .collect(),
        ))
    }

    /// Code assemblies in a touched module that nothing tests.
    pub(crate) fn untested_assemblies(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let mut untested = Vec::new();
        for module_root in &roots {
            let paths = self.asmdefs(&module_dir(project, module_root))?;
            if paths.is_empty() {
                continue;
            }
            let root = module_dir(project, module_root);
            let names: Vec<String> = paths.iter().map(|p| assembly_at(&root, p).1).collect();
            let tests: HashSet<&str> = names
                .iter()
                .map(String::as_str)
                .filter(|n| is_test_assembly(n))
                .collect();
            for code in names.iter().filter(|n| !is_test_assembly(n)) {
                let tested = tests.contains(format!("{code}.Tests").as_str())
                    || tests.contains(format!("{code}.Editor.Tests").as_str());
                if !tested {
                    untested.push(format!("{code} (in {module_root})"));
                }
            }
        }
        Ok(Rc::new(untested))
    }

    /// Module roots missing a `*ModuleConfig.cs` or an `.asmdef`, read from disk.
    pub(crate) fn incomplete_modules(&self) -> Result<Rc<Vec<String>>, Error> {
        let Some((roots, project)) = self.modules() else {
            return Ok(Rc::default());
        };
        let config = re!(r"ModuleConfig\.cs$", "i");
        let asmdef = re!(r"\.asmdef$", "i");
        let mut incomplete = Vec::new();
        for module_root in &roots {
            let dir = module_dir(project, module_root);
            let entries = match &self.options.list_dir {
                Some(list) => list(&dir),
                None => default_list_dir(&dir)?,
            };
            // Nothing there is not proof of an incomplete module.
            if entries.is_empty() {
                continue;
            }
            let mut missing = Vec::new();
            if !entries.iter().any(|e| config.test(e).unwrap_or(false)) {
                missing.push("a *ModuleConfig.cs");
            }
            if !entries.iter().any(|e| asmdef.test(e).unwrap_or(false)) {
                missing.push("an .asmdef");
            }
            if !missing.is_empty() {
                incomplete.push(format!("{module_root} (missing {})", missing.join(" and ")));
            }
        }
        Ok(Rc::new(incomplete))
    }

    /// The project the code rules judge: enabled, code written, and `Assets` on disk.
    fn judged_project(&self) -> Option<&str> {
        if !self.is_enabled() || !self.state.borrow().wrote_project_code {
            return None;
        }
        let project = self.project_path()?;
        exists(&join(&[project, "Assets"])).then_some(project)
    }

    /// Whether this run left behind a runnable game. An unreadable project is no evidence.
    pub(crate) fn assess_wiring(&self) -> Result<Wiring, Error> {
        Ok(self.judged_project().and_then(|project| {
            let prepared = self.scene_io();
            let reader = prepared.as_ref().map(|p| p as &dyn SceneWiringIo);
            assess_scene_wiring(project, reader).ok().map(Rc::new)
        }))
    }

    /// The other gate standing open, named but not spelled out.
    pub(crate) fn also_open(&self) -> Result<&'static str, Error> {
        let bypasses = self.cached(|c| &c.bypass, || self.assess_bypass())?;
        Ok(if bypasses.is_empty() {
            ""
        } else {
            " Also still true, and not fixed by adding views: this project reimplements \
             subsystems Strada.Core provides."
        })
    }

    /// Services the project declares that nothing registers with the container.
    pub(crate) fn assess_unregistered(&self) -> Result<Unregistered, Error> {
        let found = self.judged_project().and_then(|project| {
            let prepared = self.scene_io();
            let reader = prepared.as_ref().map(|p| p as &dyn SceneWiringIo);
            let authored = |file: &str| self.wrote(file);
            assess_unregistered_services(project, reader, Some(&authored)).ok()
        });
        Ok(Rc::new(found.unwrap_or_default()))
    }

    pub(crate) fn assess_bypass(&self) -> Result<Bypasses, Error> {
        let found = self.judged_project().and_then(|project| {
            let prepared = self.scene_io();
            let reader = prepared.as_ref().map(|p| p as &dyn SceneWiringIo);
            let authored = |file: &str| self.wrote(file);
            assess_framework_bypass(project, reader, Some(&authored)).ok()
        });
        Ok(Rc::new(found.unwrap_or_default()))
    }

    pub(crate) fn assess_views(&self) -> Result<Views, Error> {
        Ok(self.judged_project().and_then(|project| {
            let prepared = self.scene_io();
            let reader = prepared.as_ref().map(|p| p as &dyn SceneWiringIo);
            assess_view_layer(project, reader)
                .ok()
                .flatten()
                .map(Rc::new)
        }))
    }

    /// Do the bulk of the next `get_prompt`'s disk work now, a call at a time, and leave the
    /// results in the census. A tool call in the meantime makes them stale.
    pub async fn prepare(self: Rc<Self>) -> Result<(), Error> {
        if !self.is_enabled() {
            return Ok(());
        }
        let Some(project) = self.project_path().map(str::to_owned) else {
            return Ok(());
        };
        let (module_rules, wrote) = {
            let state = self.state.borrow();
            (
                !state.touched_module_roots.items().is_empty(),
                state.wrote_project_code,
            )
        };
        if !module_rules && !wrote {
            return Ok(());
        }
        let assets_root = join(&[&project, "Assets"]);
        if io(std::fs::metadata(&assets_root)).await.is_err() {
            return Ok(());
        }
        let generation = self.state.borrow().generation;
        if self.current_census().scene_io.borrow().is_some() {
            return Ok(());
        }

        let snapshot = Rc::new(
            sb_rt::start(snapshot_tree(
                assets_root.clone(),
                CONFORMANCE_WALK_VISIT_CAP,
            ))
            .await,
        );
        let texts = Rc::new(RefCell::new(HashMap::new()));
        let source = |f: &str| f.ends_with(".cs") && !is_vendor_path(f);
        let sources = snapshot.replay(
            &assets_root,
            Some(&source),
            ReplayOptions {
                budget: SCENE_WALK_BUDGET,
                visit_cap: SCENE_WALK_VISIT_CAP,
                follow_links: true,
            },
        );
        let into = texts.clone();
        sb_rt::start(for_each_file_text(
            sources.files,
            move |file, text| {
                if let Some(text) = text {
                    into.borrow_mut().insert(file.to_owned(), text);
                }
            },
            READ_CONCURRENCY,
        ))
        .await;

        let mut references = None;
        let mut known = None;
        if module_rules {
            let asset = |f: &str| f.ends_with(".asset");
            let assets =
                snapshot.replay(&assets_root, Some(&asset), unfollowed(ASSET_CENSUS_BUDGET));
            let truncated = assets.truncated;
            let guids = Rc::new(RefCell::new((HashSet::new(), Ok(()))));
            let into = guids.clone();
            sb_rt::start(for_each_file_text(
                assets.files,
                move |_, text| {
                    let mut into = into.borrow_mut();
                    let (set, failed) = &mut *into;
                    if let Some(text) = text
                        && let Err(error) = add_guid_tokens(&text, set)
                    {
                        *failed = Err(error);
                    }
                },
                READ_CONCURRENCY,
            ))
            .await;
            let (guids, failed) = std::mem::replace(
                &mut *guids.borrow_mut(),
                (HashSet::new(), Ok::<(), Error>(())),
            );
            failed?;
            references = Some(AssetGuidCensus { guids, truncated });
            let bases = vec![
                assets_root.clone(),
                join(&[&project, "Packages"]),
                join(&[&project, "Library", "PackageCache"]),
            ];
            known = Some(sb_rt::start(known_guid_census_async(bases, snapshot.clone())).await);
        }

        // A tool ran while this was reading: what was read may already be stale.
        if generation != self.state.borrow().generation {
            return Ok(());
        }
        let fresh = self.current_census();
        let texts = texts.take();
        *fresh.scene_io.borrow_mut() = Some(Rc::new(PreparedScene { snapshot, texts }));
        if let Some(references) = references {
            *fresh.asset_ref_guids.borrow_mut() = Some(Rc::new(references));
        }
        if let Some(known) = known {
            *fresh.known_guids.borrow_mut() = Some(known);
        }
        Ok(())
    }
}
