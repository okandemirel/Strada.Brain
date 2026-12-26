//! `scripts/bench/make-corpus.mjs`: the benchmark corpus, the same bytes on every machine.

use std::fs;

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{DepthGuard, path};
use sb_log::runtime_paths::Env;
use sha2::{Digest, Sha256};

use crate::scripts::support::{
    exists, fs_error, make_dirs, read_text, remove_all, thrown, tmp_dir, uncaught,
};

/// Sizes chosen so S runs in a per-PR job and L still fits in memory.
const SIZES: [(&str, usize); 3] = [("S", 500), ("M", 2000), ("L", 8000)];

const SEED: u32 = 0x0574_7A11;

const NOUNS: [&str; 15] = [
    "Player",
    "Inventory",
    "Enemy",
    "Quest",
    "Weapon",
    "Damping",
    "Spawner",
    "Camera",
    "Audio",
    "Save",
    "Network",
    "Pool",
    "Grid",
    "Path",
    "Buff",
];
const VERBS: [&str; 10] = [
    "Update",
    "Apply",
    "Resolve",
    "Compute",
    "Reset",
    "Spawn",
    "Despawn",
    "Serialize",
    "Validate",
    "Tick",
];

/// xorshift32.
pub struct Rng(u32);

impl Rng {
    #[must_use]
    pub fn new(seed: u32) -> Self {
        Self(if seed == 0 { 1 } else { seed })
    }

    /// The next number in `[0, 1)`.
    pub fn draw(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / 4_294_967_296.0
    }

    fn pick(&mut self, from: &[&'static str]) -> &'static str {
        let at = (self.draw() * from.len() as f64).floor() as usize;
        from.get(at).copied().unwrap_or_default()
    }

    fn lower(&mut self, from: &[&'static str]) -> String {
        self.pick(from).to_ascii_lowercase()
    }
}

/// `n.toFixed(3)`, which only a digit count out of range refuses.
fn fixed3(n: f64) -> String {
    to_fixed(n, 3).unwrap_or_default()
}

struct Made {
    name: String,
    content: String,
}

/// One MonoBehaviour-shaped file with a realistic method/field mix.
fn make_cs_file(rng: &mut Rng, index: usize) -> Made {
    let first = rng.pick(&NOUNS);
    let second = rng.pick(&NOUNS);
    let cls = format!("{first}{second}{index}");
    let methods = 3 + (rng.draw() * 8.0).floor() as usize;
    let verb = rng.pick(&VERBS);
    let noun = rng.lower(&NOUNS);
    let field = rng.lower(&NOUNS);
    let value = fixed3(rng.draw() * 2.0);
    let mut lines = vec![
        "using UnityEngine;".to_owned(),
        "using System.Collections.Generic;".to_owned(),
        String::new(),
        "namespace Strada.Generated {".to_owned(),
        format!("    /// <summary>{verb} the {noun} state.</summary>"),
        format!("    public class {cls} : MonoBehaviour {{"),
        format!("        [SerializeField] private float {field}Damping = {value}f;"),
        "        private readonly List<int> _pending = new List<int>();".to_owned(),
        String::new(),
    ];
    for _ in 0..methods {
        let verb = rng.pick(&VERBS);
        let noun = rng.pick(&NOUNS);
        lines.push(format!(
            "        public void {verb}{noun}(int id, float delta) {{"
        ));
        let verb = rng.lower(&VERBS);
        let noun = rng.lower(&NOUNS);
        lines.push(format!("            // {verb} {noun} for id {{id}}"));
        let limit = fixed3(rng.draw());
        lines.push(format!(
            "            if (delta > {limit}f) {{ _pending.Add(id); }}"
        ));
        let target = rng.lower(&NOUNS);
        let source = rng.lower(&NOUNS);
        lines.push(format!(
            "            {target}Damping = Mathf.Lerp({source}Damping, delta, 0.5f);"
        ));
        lines.push("        }".to_owned());
        lines.push(String::new());
    }
    lines.extend(["    }".to_owned(), "}".to_owned(), String::new()]);
    Made {
        name: format!("{cls}.cs"),
        content: lines.join("\n"),
    }
}

/// A handful of markdown docs, so retrieval has a non-code language to filter against.
fn make_md_file(rng: &mut Rng, index: usize) -> Made {
    let title = rng.pick(&NOUNS);
    let system = rng.lower(&NOUNS);
    let updates = rng.lower(&NOUNS);
    let first = rng.lower(&VERBS);
    let second = rng.lower(&VERBS);
    Made {
        name: format!("doc-{index}.md"),
        content: [
            format!("# {title} notes {index}"),
            String::new(),
            format!("The {system} system applies damping when the {updates} updates."),
            format!("See also: {first} and {second}."),
            String::new(),
        ]
        .join("\n"),
    }
}

/// Writes `file_count` files under `out_dir`, which is emptied first, and returns the hash of
/// their names and contents.
///
/// # Errors
///
/// The message of the failed file system call.
pub fn generate(out_dir: &str, file_count: usize, seed: u32) -> Result<String, String> {
    remove_all(out_dir);
    let scripts = path::join(&[out_dir, "Assets", "Scripts"]);
    let docs = path::join(&[out_dir, "Docs"]);
    make_dirs(&scripts)?;
    make_dirs(&docs)?;

    let mut rng = Rng::new(seed);
    let mut hash = Sha256::new();
    let md_count = 5.max((file_count as f64 * 0.05).floor() as usize);
    let mut write = |dir: &str, made: &Made| {
        let file = path::join(&[dir, &made.name]);
        fs::write(&file, &made.content).map_err(|e| fs_error(&e, "open", &file))?;
        hash.update(made.name.as_bytes());
        hash.update(made.content.as_bytes());
        Ok::<(), String>(())
    };
    for i in 0..file_count.saturating_sub(md_count) {
        write(&scripts, &make_cs_file(&mut rng, i))?;
    }
    for i in 0..md_count {
        write(&docs, &make_md_file(&mut rng, i))?;
    }
    Ok(hex(&hash.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `manifestPath` read as JSON; `{}` when there is none.
fn read_manifest(file: &str) -> Result<Value, String> {
    if !exists(file) {
        return Ok(Value::Object(Object::new()));
    }
    sb_js::json::parse(&read_text(file)?).map_err(|e| thrown(&e))
}

/// The command line. `root` is the checkout, `cwd` what relative paths are taken against.
pub fn main(
    argv: &[String],
    env: &Env,
    root: &str,
    cwd: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    match run(argv, env, root, cwd, out, err) {
        Ok(code) => code,
        Err(message) => {
            err(&uncaught(&message));
            1
        }
    }
}

fn run(
    argv: &[String],
    env: &Env,
    root: &str,
    cwd: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    // `None` is the `undefined` past the end of the arguments.
    let arg = |flag: &str, fallback: String| match argv.iter().position(|a| a == flag) {
        None => Some(fallback),
        Some(i) => argv.get(i + 1).cloned(),
    };
    let given = arg("--size", "S".to_owned()).unwrap_or_else(|| "undefined".to_owned());
    let size = sb_js::to_upper_case(&given);
    let Some(&(_, file_count)) = SIZES.iter().find(|(name, _)| *name == size) else {
        let names: Vec<&str> = SIZES.iter().map(|(name, _)| *name).collect();
        err(&format!(
            "unknown --size {size} (expected one of {})",
            names.join(", ")
        ));
        return Ok(2);
    };
    let check = argv.iter().any(|a| a == "--check");
    let default_out = path::join(&[root, "benchmarks", "corpus", "unity-synth-v1"]);
    let out_dir = arg(
        "--out",
        format!("{default_out}-{}", size.to_ascii_lowercase()),
    );
    let manifest_path = path::join(&[root, "benchmarks", "corpus", "manifest.json"]);

    if check {
        let tmp = path::join(&[&tmp_dir(env), &format!("strada-corpus-check-{size}")]);
        let got = generate(&tmp, file_count, SEED)?;
        remove_all(&tmp);
        let manifest = read_manifest(&manifest_path)?;
        let want = match &manifest {
            Value::Null => {
                return Err(format!(
                    "TypeError: Cannot read properties of null (reading '{size}')"
                ));
            }
            Value::Object(o) => o
                .get(size.as_str())
                .and_then(|entry| entry.as_object())
                .and_then(|entry| entry.get("sha256"))
                .cloned(),
            _ => None,
        }
        .unwrap_or(Value::Undefined);
        let missing = match &want {
            Value::Undefined | Value::Null | Value::Bool(false) => true,
            Value::Number(n) => *n == 0.0 || n.is_nan(),
            Value::String(s) => s.is_empty(),
            _ => false,
        };
        if missing {
            err(&format!(
                "[bench] no recorded hash for size {size}; run without --check first"
            ));
            return Ok(1);
        }
        if !matches!(&want, Value::String(s) if *s == got.as_str()) {
            let shown =
                sb_js::template_string(&want, &mut DepthGuard::new(512)).map_err(|e| thrown(&e))?;
            err(&format!(
                "[bench] corpus is NOT reproducible for size {size}\n  expected {shown}\n  got      {got}"
            ));
            return Ok(1);
        }
        out(&format!(
            "[bench] corpus {size} reproducible ({}…)",
            got.get(..12).unwrap_or_default()
        ));
        return Ok(0);
    }

    let Some(out_dir) = out_dir else {
        return Err("TypeError [ERR_INVALID_ARG_TYPE]: The \"path\" argument must be of type string or an instance of Buffer or URL. Received undefined".to_owned());
    };
    let sha256 = generate(&out_dir, file_count, SEED)?;
    make_dirs(&path::dirname(&manifest_path))?;
    let mut manifest = read_manifest(&manifest_path)?;
    let relative = path::relative(root, &out_dir, || cwd.to_owned());
    let mut entry = Object::new();
    entry.insert("files", Value::Number(file_count as f64));
    entry.insert("sha256", Value::String(sha256.as_str().into()));
    entry.insert("outDir", Value::String(relative.as_str().into()));
    match &mut manifest {
        Value::Object(o) => {
            o.insert(size.as_str(), Value::Object(entry));
        }
        // A named property of an array is not part of its JSON.
        Value::Array(_) => {}
        Value::Null => {
            return Err(format!(
                "TypeError: Cannot set properties of null (setting '{size}')"
            ));
        }
        other => {
            let (kind, shown) = match other {
                Value::Bool(b) => ("boolean", b.to_string()),
                Value::Number(n) => ("number", number_to_string(*n)),
                Value::String(s) => ("string", s.to_string_lossy()),
                _ => ("undefined", "undefined".to_owned()),
            };
            return Err(format!(
                "TypeError: Cannot create property '{size}' on {kind} '{shown}'"
            ));
        }
    }
    let text = sb_js::json::stringify_pretty(&manifest, "  ").map_err(|e| thrown(&e))? + "\n";
    fs::write(&manifest_path, text).map_err(|e| fs_error(&e, "open", &manifest_path))?;
    out(&format!(
        "[bench] generated {file_count} files → {relative} (sha256 {}…)",
        sha256.get(..12).unwrap_or_default()
    ));
    Ok(0)
}
