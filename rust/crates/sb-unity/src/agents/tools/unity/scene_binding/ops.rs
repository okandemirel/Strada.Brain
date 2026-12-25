//! The two edits: a sprite bound to a `SpriteRenderer`, a prefab placed in a scene.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_js::JsString;

use super::super::unity_yaml::document::{
    UnityDoc, field, fresh_file_id, join_unity_docs, read_units, ref_file_id, split_unity_docs,
    write_atomic, yaml_string,
};
use super::super::unity_yaml::sprite_meta::{SINGLE_SPRITE_FILE_ID, sprite_ref};
use super::super::unity_yaml::{Said, replace, said, test, units as utf16};

/// A Unity 6000.3 `SpriteRenderer` as the Editor serializes a freshly added one.
#[must_use]
pub fn sprite_renderer_doc(
    file_id: &str,
    game_object_id: &str,
    sprite_guid: &str,
    sorting_order: f64,
    sprite_file_id: &str,
) -> JsString {
    let text = include_str!("sprite_renderer.txt")
        .replace("{fileID}", file_id)
        .replace("{gameObjectId}", game_object_id)
        .replace(
            "{sortingOrder}",
            &sb_js::number::number_to_string(sorting_order),
        )
        .replace("{spriteFileId}", sprite_file_id)
        .replace("{spriteGuid}", sprite_guid);
    text.as_str().into()
}

#[derive(Clone, Debug, PartialEq)]
pub struct BindSpriteResult {
    pub game_object: JsString,
    pub renderer_file_id: String,
    pub added: bool,
    pub importer_fixed: bool,
    /// The Sprite sub-asset `fileID` written into `m_Sprite`.
    pub sprite_file_id: String,
}

/// `opts` of [`bind_sprite`].
#[derive(Clone, Debug, Default)]
pub struct BindOptions {
    pub object_name: Option<JsString>,
    pub add_renderer: Option<bool>,
    pub sprite_file_id: Option<String>,
}

/// `text.includes(part)`.
fn includes(text: &JsString, part: &str) -> bool {
    let part: Vec<u16> = part.encode_utf16().collect();
    part.is_empty() || text.units().windows(part.len()).any(|w| w == part)
}

fn edited(doc: &mut UnityDoc, source: &str, replacement: &str) -> Result<(), AppError> {
    doc.text = JsString::from_units(replace(source, "m", doc.text.units(), replacement)?);
    Ok(())
}

fn renders(doc: &UnityDoc, game_object: &str) -> Result<bool, AppError> {
    Ok(doc.class_id == 212.0
        && ref_file_id(field(doc, "m_GameObject")?.as_ref())?.as_deref() == Some(game_object))
}

/// Points the named `GameObject`'s `SpriteRenderer` at the sprite, adding a renderer when it
/// has none. Verified by re-reading the file.
pub fn bind_sprite(
    target_path: &str,
    sprite_guid: &str,
    opts: &BindOptions,
) -> Result<BindSpriteResult, Said> {
    let sprite_file_id = opts
        .sprite_file_id
        .clone()
        .unwrap_or_else(|| SINGLE_SPRITE_FILE_ID.to_owned());
    let original = read_units(target_path)?;
    let split = split_unity_docs(&original)?;
    let (preamble, mut docs) = (split.preamble, split.docs);
    let game_objects: Vec<usize> = (0..docs.len())
        .filter(|&i| docs[i].class_id == 1.0 && !docs[i].stripped)
        .collect();
    let Some(&first) = game_objects.first() else {
        return Err(AppError::new(format!("{target_path} holds no GameObject")).into());
    };
    let go = if let Some(wanted) = opts.object_name.as_ref().filter(|n| !n.units().is_empty()) {
        let mut found = None;
        for &i in &game_objects {
            if field(&docs[i], "m_Name")?.as_ref() == Some(wanted) {
                found = Some(i);
                break;
            }
        }
        let Some(found) = found else {
            let mut names = Vec::new();
            for &i in &game_objects {
                names
                    .push(field(&docs[i], "m_Name")?.map_or_else(Vec::new, |n| n.units().to_vec()));
            }
            return Err(said(&[
                &utf16("no GameObject named \""),
                wanted.units(),
                &utf16(&format!("\" in {target_path} (have: ")),
                &names.join(utf16(", ").as_slice()),
                &utf16(")"),
            ]));
        };
        found
    } else {
        // Default: the object that already has a SpriteRenderer, else the root.
        let renderer_go = match docs.iter().find(|d| d.class_id == 212.0) {
            Some(renderer) => ref_file_id(field(renderer, "m_GameObject")?.as_ref())?,
            None => None,
        };
        game_objects
            .iter()
            .copied()
            .find(|&i| Some(&docs[i].file_id) == renderer_go.as_ref())
            .unwrap_or(first)
    };
    let go_id = docs[go].file_id.clone();
    let go_name = field(&docs[go], "m_Name")?.unwrap_or_else(|| go_id.as_str().into());
    let mut renderer = None;
    for (i, doc) in docs.iter().enumerate() {
        if renders(doc, &go_id)? {
            renderer = Some(i);
            break;
        }
    }
    let renderer_file_id;
    let mut added = false;
    if let Some(i) = renderer {
        renderer_file_id = docs[i].file_id.clone();
        if !test(r"^  m_Sprite: .*$", "m", docs[i].text.units())? {
            return Err(AppError::new(format!(
                "SpriteRenderer &{renderer_file_id} has no m_Sprite line"
            ))
            .into());
        }
        // A reference the Editor wrapped onto continuation lines is replaced whole.
        edited(
            &mut docs[i],
            r"^  m_Sprite: .*(?:\r?\n {4}[^\r\n]*)*$",
            &format!("  m_Sprite: {}", sprite_ref(sprite_guid, &sprite_file_id)),
        )?;
        edited(
            &mut docs[i],
            r"^  m_WasSpriteAssigned: \d$",
            "  m_WasSpriteAssigned: 1",
        )?;
    } else {
        let go_name_text = go_name.to_string_lossy();
        if opts.add_renderer == Some(false) {
            return Err(AppError::new(format!(
                "GameObject \"{go_name_text}\" has no SpriteRenderer and addRenderer is false"
            ))
            .into());
        }
        let taken: HashSet<String> = docs.iter().map(|d| d.file_id.clone()).collect();
        renderer_file_id = fresh_file_id(&taken);
        if !test(r"^  m_Component:\r?\n", "m", docs[go].text.units())? {
            return Err(AppError::new(format!(
                "GameObject \"{go_name_text}\" has no m_Component list"
            ))
            .into());
        }
        // Register the component on the GameObject, after its existing components.
        let eol = if includes(&docs[go].text, "\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        edited(
            &mut docs[go],
            r"^(  m_Component:\r?\n(?:  - component: \{fileID: -?\d+\}\r?\n)*)",
            &format!("$1  - component: {{fileID: {renderer_file_id}}}{eol}"),
        )?;
        docs.push(UnityDoc {
            class_id: 212.0,
            file_id: renderer_file_id.clone(),
            stripped: false,
            text: sprite_renderer_doc(&renderer_file_id, &go_id, sprite_guid, 0.0, &sprite_file_id),
        });
        added = true;
    }
    write_atomic(target_path, join_unity_docs(&preamble, &docs).units())?;
    // Verify by re-reading: the delivery measurement reads the same bytes.
    let check = split_unity_docs(&read_units(target_path)?)?;
    let bound = check
        .docs
        .iter()
        .find(|d| d.class_id == 212.0 && d.file_id == renderer_file_id);
    // The fileID is part of what is verified: a right guid with the wrong sub-asset id reads
    // as bound and draws nothing.
    let expected = format!("m_Sprite: {}", sprite_ref(sprite_guid, &sprite_file_id));
    if !bound.is_some_and(|d| includes(&d.text, &expected)) {
        write_atomic(target_path, &original)?;
        return Err(
            AppError::new("verification failed after write — the file was restored").into(),
        );
    }
    Ok(BindSpriteResult {
        game_object: go_name,
        renderer_file_id,
        added,
        importer_fixed: false,
        sprite_file_id,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrefabRoot {
    pub game_object_id: String,
    pub transform_id: String,
    pub transform_class_id: Option<f64>,
    pub name: JsString,
}

/// The prefab's root `GameObject` and its Transform (the one whose `m_Father` is 0).
pub fn prefab_root(prefab_text: &[u16]) -> Result<PrefabRoot, AppError> {
    let docs = split_unity_docs(prefab_text)?.docs;
    let mut root = None;
    for doc in &docs {
        if (doc.class_id == 4.0 || doc.class_id == 224.0)
            && !doc.stripped
            && test(r"^  m_Father: \{fileID: 0\}\r?$", "m", doc.text.units())?
        {
            root = Some(doc);
            break;
        }
    }
    let Some(root) = root else {
        return Err(AppError::new(
            "prefab has no root Transform (m_Father: {fileID: 0}) — a prefab VARIANT inherits its root and is not supported here",
        ));
    };
    let game_object_id = ref_file_id(field(root, "m_GameObject")?.as_ref())?;
    let go = docs
        .iter()
        .find(|d| d.class_id == 1.0 && Some(&d.file_id) == game_object_id.as_ref());
    let (Some(game_object_id), Some(go)) = (game_object_id, go) else {
        return Err(AppError::new(
            "prefab root Transform points at no GameObject",
        ));
    };
    Ok(PrefabRoot {
        game_object_id,
        transform_id: root.file_id.clone(),
        transform_class_id: Some(root.class_id),
        name: field(go, "m_Name")?.unwrap_or_else(|| "Prefab".into()),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacePrefabResult {
    pub prefab_instance_id: String,
    pub stripped_transform_id: String,
    pub name: JsString,
    pub root_registered: bool,
}

/// `opts` of [`place_prefab`].
#[derive(Clone, Debug, Default)]
pub struct PlaceOptions {
    pub name: Option<JsString>,
    pub position: Option<[f64; 3]>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Places a prefab as a root object of the scene, in Unity 6's shape (`PrefabInstance`, a
/// stripped Transform, `SceneRoots`).
pub fn place_prefab(
    scene_path: &str,
    prefab_guid: &str,
    root: &PrefabRoot,
    opts: &PlaceOptions,
) -> Result<PlacePrefabResult, AppError> {
    let original = read_units(scene_path)?;
    let split = split_unity_docs(&original)?;
    let (preamble, mut docs) = (split.preamble, split.docs);
    let mut taken: HashSet<String> = docs.iter().map(|d| d.file_id.clone()).collect();
    let pi_id = fresh_file_id(&taken);
    taken.insert(pi_id.clone());
    let st_id = fresh_file_id(&taken);
    let name = opts.name.clone().unwrap_or_else(|| root.name.clone());
    let p = opts.position.unwrap_or([0.0, 0.0, 0.0]);
    let modification = |target: &str, path: &str, value: &[u16]| {
        let mut out = units(&format!(
            "    - target: {{fileID: {target}, guid: {prefab_guid}, type: 3}}\n      propertyPath: {path}\n      value: "
        ));
        out.extend_from_slice(value);
        out.extend(units("\n      objectReference: {fileID: 0}\n"));
        out
    };
    let number = |n: f64| units(&sb_js::number::number_to_string(n));
    let mut instance = units(&format!(
        "--- !u!1001 &{pi_id}\nPrefabInstance:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Modification:\n    serializedVersion: 3\n    m_TransformParent: {{fileID: 0}}\n    m_Modifications:\n"
    ));
    let transform = &root.transform_id;
    for (path, value) in [
        ("m_LocalPosition.x", p[0]),
        ("m_LocalPosition.y", p[1]),
        ("m_LocalPosition.z", p[2]),
        ("m_LocalRotation.w", 1.0),
        ("m_LocalRotation.x", 0.0),
        ("m_LocalRotation.y", 0.0),
        ("m_LocalRotation.z", 0.0),
    ] {
        instance.extend(modification(transform, path, &number(value)));
    }
    instance.extend(modification(
        &root.game_object_id,
        "m_Name",
        yaml_string(&name)?.units(),
    ));
    instance.extend(units(&format!(
        "    m_RemovedComponents: []\n    m_RemovedGameObjects: []\n    m_AddedGameObjects: []\n    m_AddedComponents: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid}, type: 3}}\n"
    )));
    // The proxy carries the root's class: a RectTransform root (224) gets a stripped
    // RectTransform, not a Transform.
    let (t_class, t_name) = if root.transform_class_id == Some(224.0) {
        (224.0, "RectTransform")
    } else {
        (4.0, "Transform")
    };
    let stripped = format!(
        "--- !u!{} &{st_id} stripped\n{t_name}:\n  m_CorrespondingSourceObject: {{fileID: {transform}, guid: {prefab_guid}, type: 3}}\n  m_PrefabInstance: {{fileID: {pi_id}}}\n  m_PrefabAsset: {{fileID: 0}}\n",
        sb_js::number::number_to_string(t_class)
    );
    let added = [
        UnityDoc {
            class_id: 1001.0,
            file_id: pi_id.clone(),
            stripped: false,
            text: JsString::from_units(instance),
        },
        UnityDoc {
            class_id: t_class,
            file_id: st_id.clone(),
            stripped: true,
            text: stripped.as_str().into(),
        },
    ];
    let mut root_registered = false;
    if let Some(at) = docs.iter().position(|d| d.class_id == 1_660_057_539.0) {
        let eol = if includes(&docs[at].text, "\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        // An empty scene writes `m_Roots: []` inline; a filled one a block list.
        edited(&mut docs[at], r"^  m_Roots: \[\]\r?$", "  m_Roots:")?;
        edited(
            &mut docs[at],
            r"^(  m_Roots:\r?\n(?:  - \{fileID: -?\d+\}\r?\n)*)",
            &format!("$1  - {{fileID: {st_id}}}{eol}"),
        )?;
        if docs[at].text.units().last() != Some(&u16::from(b'\n')) {
            let mut text = docs[at].text.units().to_vec();
            text.extend(units(eol));
            docs[at].text = JsString::from_units(text);
        }
        root_registered = includes(&docs[at].text, &format!("{{fileID: {st_id}}}"));
        if !root_registered {
            return Err(AppError::new(
                "the scene's SceneRoots block was not in a shape this tool can extend — nothing written",
            ));
        }
        // Keep SceneRoots last, as the Editor writes it.
        let scene_roots = docs.remove(at);
        docs.extend(added);
        docs.push(scene_roots);
    } else {
        docs.extend(added);
    }
    write_atomic(scene_path, join_unity_docs(&preamble, &docs).units())?;
    let check = split_unity_docs(&read_units(scene_path)?)?;
    let instance = check
        .docs
        .iter()
        .find(|d| d.class_id == 1001.0 && d.file_id == pi_id);
    let source = format!("m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid}, type: 3}}");
    if !instance.is_some_and(|d| includes(&d.text, &source)) {
        write_atomic(scene_path, &original)?;
        return Err(AppError::new(
            "verification failed after write — the scene was restored",
        ));
    }
    Ok(PlacePrefabResult {
        prefab_instance_id: pi_id,
        stripped_transform_id: st_id,
        name,
        root_registered,
    })
}
