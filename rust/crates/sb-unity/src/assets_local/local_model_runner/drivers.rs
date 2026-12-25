//! The Python drivers written into the venv area on demand, and the TripoSR compat patch.

use sb_js::jsre::RegExp;
use sb_js::{jsre, path};

use super::{LocalModelRunner, RunnerError};
use crate::fsx;

/// The text-to-image driver.
pub const TXT2IMG_SCRIPT: &str = include_str!("txt2img.py");
/// Pulls a model's weights into the HF cache at install time and reports the commit served.
pub const FETCH_WEIGHTS_SCRIPT: &str = include_str!("fetch_weights.py");
/// The image-to-mesh driver.
pub const IMG2MESH_SCRIPT: &str = include_str!("img2mesh.py");

const COMPAT_MCB: &str = include_str!("compat_mcb.py");

impl LocalModelRunner {
    /// Wheel-only shims for TripoSR's two native deps: a skimage-backed `marching_cubes` at the
    /// same import site, and a guarded xatlas import.
    pub(super) fn apply_triposr_compat_patch(&self, repo_dir: &str) -> Result<(), RunnerError> {
        let shim = path::join(&[repo_dir, "tsr", "_compat_mcb.py"]);
        if !fsx::exists(&shim) {
            fsx::write(&shim, COMPAT_MCB.as_bytes())?;
        }

        let iso = path::join(&[repo_dir, "tsr", "models", "isosurface.py"]);
        if fsx::exists(&iso) {
            let source = fsx::read_text(&iso)?;
            let from = "from torchmcubes import marching_cubes";
            if source.contains(from) {
                let patched =
                    source.replacen(from, "from tsr._compat_mcb import marching_cubes", 1);
                fsx::write(&iso, patched.as_bytes())?;
            }
        }

        let bake = path::join(&[repo_dir, "tsr", "bake_texture.py"]);
        if fsx::exists(&bake) {
            let source = fsx::read_text(&bake)?;
            if source.starts_with("import xatlas") || source.contains("\nimport xatlas") {
                let units: Vec<u16> = source.encode_utf16().collect();
                let mut line =
                    RegExp::from_str("^import xatlas$", "m").map_err(|e| RunnerError(e.message))?;
                let guarded: Vec<u16> = "try:\n    import xatlas\nexcept ImportError:  # texture \
                                         baking unavailable without xatlas\n    xatlas = None"
                    .encode_utf16()
                    .collect();
                let patched = jsre::replace(&units, &mut line, &guarded);
                fsx::write(&bake, String::from_utf16_lossy(&patched).as_bytes())?;
            }
        }
        Ok(())
    }

    /// Rewrites on content drift, not just absence, so an upgrade reaches an installed
    /// machine's scripts.
    pub(super) fn write_scripts(&self) -> Result<(), RunnerError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.stand_ins.no_scripts {
            return Ok(());
        }
        let scripts = super::layout::scripts();
        fsx::mkdirs(&scripts)?;
        for (name, content) in [
            ("txt2img.py", TXT2IMG_SCRIPT),
            ("img2mesh.py", IMG2MESH_SCRIPT),
            ("fetch_weights.py", FETCH_WEIGHTS_SCRIPT),
        ] {
            let file = path::join(&[&scripts, name]);
            if fsx::exists(&file) && fsx::read_text(&file).is_ok_and(|own| own == content) {
                continue;
            }
            fsx::write(&file, content.as_bytes())?;
        }
        Ok(())
    }
}
