//! Where the older half of an upgrade comes from: real older code, or nowhere.

use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_log::runtime_paths::Env;

use super::machinery::{self, RunOptions, told};
use crate::scripts::support;

/// `^(\d+)\.(\d+)\.(\d+)` of a version.
fn triple(version: &str) -> Option<[f64; 3]> {
    let units: Vec<u16> = version.encode_utf16().collect();
    let mut re = RegExp::from_str(r"^(\d+)\.(\d+)\.(\d+)", "u").ok()?;
    let found = re.exec(&units)?;
    let part = |i| {
        found
            .group(&units, i)
            .map(|g| sb_js::number::to_number(&String::from_utf16_lossy(g)))
    };
    Some([part(1)?, part(2)?, part(3)?])
}

/// `4.2.922` to `4.2.921`; the older version an upgrade starts from.
pub fn previous_version(version: &str) -> Result<String, String> {
    let refuse = || format!("Cannot derive an older version from \"{version}\"");
    let [major, minor, patch] = triple(version).ok_or_else(refuse)?;
    let text = sb_js::number::number_to_string;
    if patch > 0.0 {
        return Ok(format!(
            "{}.{}.{}",
            text(major),
            text(minor),
            text(patch - 1.0)
        ));
    }
    if minor > 0.0 {
        return Ok(format!("{}.{}.0", text(major), text(minor - 1.0)));
    }
    if major <= 0.0 {
        return Err(refuse());
    }
    Ok(format!("{}.0.0", text(major - 1.0)))
}

/// Numeric comparison of two versions; what is none counts as `0.0.0`.
pub fn compare_versions(a: &str, b: &str) -> i32 {
    let left = triple(a).unwrap_or([0.0; 3]);
    let right = triple(b).unwrap_or([0.0; 3]);
    for (l, r) in left.iter().zip(&right) {
        if l != r {
            return if l < r { -1 } else { 1 };
        }
    }
    0
}

/// What `npm pack <spec>` answered.
pub struct PackedRelease {
    pub ok: bool,
    pub tarball: Option<String>,
    pub detail: JsString,
}

/// The options `resolvePreviousRelease` takes.
pub struct PreviousOptions<'a> {
    /// `package.json`'s `version`, whatever it holds.
    pub current_version: Value,
    pub explicit_path: Option<String>,
    pub env: &'a Env,
    pub fixture_dir: String,
    pub download_dir: Option<String>,
    pub pack_spec: &'a dyn Fn(&str, &str) -> Result<PackedRelease, String>,
}

#[derive(Debug)]
pub enum PreviousRelease {
    Available {
        source: String,
        version: Value,
        provenance: JsString,
        looked: Vec<JsString>,
    },
    Unavailable {
        reason: JsString,
        looked: Vec<JsString>,
    },
}

struct Candidate {
    source: String,
    provenance: String,
}

/// The version a release file set declares, read out of the artifact: a directory or an
/// npm-shaped tarball.
pub(super) fn file_set_version(env: &Env, cwd: &str, source: &str) -> Result<Value, String> {
    let kind = std::fs::metadata(source).map_err(|e| support::fs_error(&e, "stat", source))?;
    if kind.is_dir() {
        let pkg = sb_js::path::join(&[source, "package.json"]);
        machinery::assert(support::exists(&pkg), || {
            format!("{source} contains no package.json")
        })?;
        return machinery::property(&machinery::read_json(&pkg)?, "version");
    }
    let printed = machinery::tar(env, cwd, &["-xzOf", source, "package/package.json"])?;
    let parsed = sb_js::json::parse(&String::from_utf8_lossy(&printed)).map_err(|e| e.message)?;
    machinery::property(&parsed, "version")
}

/// `npm pack <spec>` into a directory; fetches a real previous release.
pub(super) fn npm_pack_spec(
    env: &Env,
    repo_root: &str,
    spec: &str,
    dest: &str,
) -> Result<PackedRelease, String> {
    machinery::make_dirs(dest)?;
    let before = machinery::names_in(dest)?;
    let packed = machinery::run(
        "npm",
        &["pack", spec, "--ignore-scripts", "--pack-destination", dest],
        &RunOptions {
            cwd: repo_root,
            env,
            timeout_ms: 180_000.0,
        },
    )?;
    let refused = |detail: JsString| {
        Ok(PackedRelease {
            ok: false,
            tarball: None,
            detail,
        })
    };
    if packed.code != Some(0) {
        let what = format!("npm pack {spec} failed (exit {})", packed.code_text());
        return refused(told(what, &packed.tail(240)));
    }
    let added: Vec<String> = machinery::names_in(dest)?
        .into_iter()
        .filter(|n| n.ends_with(".tgz") && !before.contains(n))
        .collect();
    let [only] = added.as_slice() else {
        let detail = format!("npm pack {spec} produced {} tarball(s)", added.len());
        return refused(detail.into());
    };
    Ok(PackedRelease {
        ok: true,
        tarball: Some(sb_js::path::join(&[dest, only])),
        detail: format!("npm pack {spec}").into(),
    })
}

/// A release of this package that is genuinely older than the one under test: the one named,
/// a fixture tarball, or the published one. When nothing older is reachable the reason names
/// every place that was looked at.
pub fn resolve_previous_release(
    options: &PreviousOptions,
    cwd: &str,
) -> Result<PreviousRelease, String> {
    let env = options.env;
    let current = machinery::shown(&options.current_version);
    let mut looked: Vec<JsString> = Vec::new();
    let mut candidates = Vec::new();

    let explicit = options
        .explicit_path
        .as_ref()
        .or_else(|| env.get("STRADA_PREVIOUS_RELEASE"))
        .filter(|e| !e.is_empty());
    match explicit {
        Some(explicit) => candidates.push(Candidate {
            source: explicit.clone(),
            provenance: format!("explicit --previous-release/STRADA_PREVIOUS_RELEASE {explicit}"),
        }),
        None => looked.push(
            "no --previous-release path and no STRADA_PREVIOUS_RELEASE in the environment".into(),
        ),
    }

    let fixtures = &options.fixture_dir;
    if support::exists(fixtures) {
        let tarballs: Vec<String> = machinery::names_in(fixtures)?
            .into_iter()
            .filter(|n| n.ends_with(".tgz"))
            .collect();
        if tarballs.is_empty() {
            looked.push(format!("no *.tgz previous-release fixture in {fixtures}").into());
        }
        for name in tarballs {
            let source = sb_js::path::join(&[fixtures, &name]);
            candidates.push(Candidate {
                provenance: format!("fixture tarball {source}"),
                source,
            });
        }
    } else {
        looked.push(format!("the fixture directory {fixtures} does not exist").into());
    }

    let evaluate = |source: &str| -> Result<Value, String> {
        let version = file_set_version(env, cwd, source)
            .map_err(|e| format!("{source}: could not read its package.json ({e})"))?;
        if !machinery::truthy(&version) {
            return Err(format!("{source}: its package.json declares no version"));
        }
        let text = machinery::shown(&version);
        if compare_versions(&text, &current) >= 0 {
            return Err(format!(
                "{source}: version {text} is not older than the release under test ({current})"
            ));
        }
        Ok(version)
    };

    let mut usable = Vec::new();
    for candidate in candidates {
        match evaluate(&candidate.source) {
            Ok(version) => usable.push((candidate, version)),
            Err(detail) => looked.push(detail.into()),
        }
    }
    usable.sort_by(|(_, a), (_, b)| {
        compare_versions(&machinery::shown(b), &machinery::shown(a)).cmp(&0)
    });
    if let Some((pick, version)) = usable.into_iter().next() {
        return Ok(PreviousRelease::Available {
            source: pick.source,
            version,
            provenance: pick.provenance.into(),
            looked,
        });
    }

    if env
        .get("STRADA_ACCEPTANCE_NO_REGISTRY")
        .is_some_and(|v| !v.is_empty())
    {
        looked.push(
            "STRADA_ACCEPTANCE_NO_REGISTRY is set, so the npm registry/cache was not consulted"
                .into(),
        );
    } else {
        let dest = match &options.download_dir {
            Some(dir) => dir.clone(),
            None => support::make_temp(env, "strada-previous-release-")?,
        };
        let specs = [
            format!("strada-brain@{}", previous_version(&current)?),
            "strada-brain@latest".to_owned(),
        ];
        for spec in specs {
            let fetched = (options.pack_spec)(&spec, &dest)?;
            if !fetched.ok {
                looked.push(fetched.detail);
                continue;
            }
            let source = fetched.tarball.unwrap_or_default();
            match evaluate(&source) {
                Ok(version) => {
                    return Ok(PreviousRelease::Available {
                        source,
                        version,
                        provenance: fetched.detail,
                        looked,
                    });
                }
                Err(detail) => looked.push(detail.into()),
            }
        }
    }

    let mut places = JsString::new();
    for (index, place) in looked.iter().enumerate() {
        places.push_str(if index == 0 { "" } else { "; " });
        places.push(place);
    }
    let what = format!(
        "no previous release older than {current} could be reached, so an upgrade from older code cannot be measured on this host (supply one with --previous-release <tarball|dir> or commit a fixture tarball)"
    );
    Ok(PreviousRelease::Unavailable {
        reason: told(what, &places),
        looked,
    })
}
