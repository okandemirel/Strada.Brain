//! Is this what a mesh file looks like?

use std::sync::LazyLock;

use sb_js::jsre::RegExp;

const NUMBER: &str = r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?";

fn fixed(source: &str) -> RegExp {
    match RegExp::from_str(source, "m") {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

static VERTEX: LazyLock<RegExp> =
    LazyLock::new(|| fixed(&format!(r"^v\s+{NUMBER}\s+{NUMBER}\s+{NUMBER}")));
/// A face names vertices: indices, optionally with texture and normal parts.
static FACE: LazyLock<RegExp> =
    LazyLock::new(|| fixed(r"^f\s+-?\d+(?:\/\d*(?:\/\d*)?)?(?:\s+-?\d+(?:\/\d*(?:\/\d*)?)?){2,}"));

/// `bytes.subarray(0, n).toString("ascii")`: the high bit of each byte is dropped.
fn ascii(bytes: &[u8], n: usize) -> Vec<u8> {
    bytes.iter().take(n).map(|b| b & 0x7f).collect()
}

/// The acceptance test of a local image-to-3D run.
///
/// # Errors
///
/// Why the bytes are not the mesh the path names.
pub fn mesh_bytes_are_usable(path: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("the file is empty".to_owned());
    }
    let lower = sb_js::to_lower_case(path);
    let no = |why: &str| Err(why.to_owned());
    if lower.ends_with(".glb") {
        return if bytes.len() > 12 && ascii(bytes, 4) == b"glTF" {
            Ok(())
        } else {
            no("the bytes are not a glTF binary")
        };
    }
    if lower.ends_with(".fbx") {
        return if ascii(bytes, 18).starts_with(b"Kaydara") {
            Ok(())
        } else {
            no("the bytes are not an FBX")
        };
    }
    // OBJ: vertices and faces.
    let head = bytes.get(..2_000_000).unwrap_or(bytes);
    let text: Vec<u16> = String::from_utf8_lossy(head).encode_utf16().collect();
    let vertices = VERTEX.clone().test(&text);
    let faces = FACE.clone().test(&text);
    if !vertices || !faces {
        return Err(format!(
            "the file holds {}",
            if vertices {
                "vertices but no faces"
            } else {
                "no vertex data"
            }
        ));
    }
    Ok(())
}
