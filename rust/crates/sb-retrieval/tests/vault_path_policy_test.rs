//! `src/vault/path-policy.test.ts` and `path-policy-realpath.test.ts`. The latter's cases are not
//! here: they mock `realpath` to answer what the file system does not, and the port has no such
//! seam (see `fixtures/sb-retrieval/W4-RET3/ported/rest.txt`).

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use sb_contracts::vault::vault_interface::VaultFileLang;
use sb_replay::TempDir;
use sb_retrieval::vault::error::VaultError;
use sb_retrieval::vault::path_policy::{
    IndexableFileInfo, MAX_INDEXABLE_FILE_BYTES, get_indexable_file_info, is_ignored_vault_path,
    is_likely_binary_file, is_potentially_indexable_vault_path, is_vault_root_allowed,
    prepare_safe_vault_write_path, resolve_existing_vault_root, resolve_safe_vault_read_path,
    validate_safe_vault_write_rel_path,
};

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

fn temp() -> TempDir {
    TempDir::new().unwrap()
}

/// `path.join`, as the policy names what is under a root.
fn native(root: &str, rel: &str) -> String {
    sb_js::path::join(&[root, rel])
}

fn mkdir(path: &str) {
    fs::create_dir_all(path).unwrap();
}

fn write(path: &str, content: impl AsRef<[u8]>) {
    fs::write(path, content).unwrap();
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// The error of a call that must fail.
fn refusal<T: std::fmt::Debug>(result: Result<T, VaultError>) -> String {
    result.unwrap_err().to_string()
}

fn refused(rel_path: &str, reason: &'static str) -> IndexableFileInfo {
    IndexableFileInfo::Refused {
        rel_path: rel_path.to_owned(),
        reason,
    }
}

// -- resolveSafeVaultReadPath -------------------------------------------------------------------

#[test]
fn resolves_a_regular_file_inside_the_vault_root() {
    sb_rt::run(async {
        let root = temp();
        mkdir(&root.join("notes"));
        write(&root.join("notes/a.md"), "# hello");
        let abs = resolve_safe_vault_read_path(&root.path(), "notes/a.md").await;
        assert_eq!(abs.unwrap(), native(&root.path(), "notes/a.md"));
    })
    .unwrap();
}

#[test]
fn read_rejects_relative_paths_that_escape_the_vault_root() {
    sb_rt::run(async {
        let root = temp();
        for rel in ["../escape.md", "notes/../../escape.md"] {
            let error = refusal(resolve_safe_vault_read_path(&root.path(), rel).await);
            assert!(error.contains("escapes vault root"), "{error}");
        }
    })
    .unwrap();
}

#[test]
fn read_rejects_absolute_input_paths() {
    sb_rt::run(async {
        let root = temp();
        let error = refusal(resolve_safe_vault_read_path(&root.path(), "/etc/passwd").await);
        assert!(error.contains("escapes vault root"), "{error}");
    })
    .unwrap();
}

#[test]
fn read_rejects_a_symlink_leaf() {
    sb_rt::run(async {
        let (root, outside) = (temp(), temp());
        write(&outside.join("outside.md"), "# outside");
        symlink(outside.join("outside.md"), root.join("link.md")).unwrap();
        let error = refusal(resolve_safe_vault_read_path(&root.path(), "link.md").await);
        assert!(error.contains("uses a symlink"), "{error}");
    })
    .unwrap();
}

#[test]
fn read_rejects_a_symlink_ancestor_directory() {
    sb_rt::run(async {
        let (root, outside) = (temp(), temp());
        write(&outside.join("a.md"), "# outside");
        symlink(outside.path(), root.join("linkdir")).unwrap();
        let error = refusal(resolve_safe_vault_read_path(&root.path(), "linkdir/a.md").await);
        assert!(error.contains("uses a symlink"), "{error}");
    })
    .unwrap();
}

#[test]
fn read_rejects_secret_like_basenames_and_ignored_directories() {
    sb_rt::run(async {
        let root = temp();
        for rel in [".env.md", "secrets.md", "node_modules/x.md"] {
            let error = refusal(resolve_safe_vault_read_path(&root.path(), rel).await);
            assert!(error.contains("not allowed"), "{rel}: {error}");
        }
    })
    .unwrap();
}

#[test]
fn read_rejects_the_credential_files_path_guard_refuses() {
    sb_rt::run(async {
        let root = temp();
        let credentials = [
            ".npmrc",
            ".netrc",
            "id_rsa",
            "server.pem",
            "google-services.json",
            "Assets/Plugins/Android/keystore.properties",
        ];
        for rel in credentials {
            let file = root.join(rel);
            fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
            write(&file, "TOKEN-THAT-MUST-NOT-LEAVE");
        }
        for rel in credentials {
            let error = refusal(resolve_safe_vault_read_path(&root.path(), rel).await);
            assert!(error.contains("not allowed"), "{rel}: {error}");
        }
        // The same list keeps them out of the index, which search would serve.
        assert!(!is_potentially_indexable_vault_path(
            "Assets/google-services.json"
        ));
    })
    .unwrap();
}

#[test]
fn read_rejects_an_ignored_directory_reached_through_another_letter_case() {
    sb_rt::run(async {
        let root = temp();
        mkdir(&root.join(".git"));
        write(&root.join(".git/HEAD"), "ref: refs/heads/main");
        write(
            &root.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://user:TOKEN@example.com/r.git",
        );
        // On a case-insensitive filesystem `.GIT/HEAD` opens the real `.git/HEAD`; on a
        // case-sensitive one it names nothing.
        let case_insensitive = exists(&root.join(".GIT"));
        for rel in [".GIT/HEAD", ".Git/config"] {
            let read = resolve_safe_vault_read_path(&root.path(), rel).await;
            if case_insensitive {
                let error = refusal(read);
                assert!(error.contains("not allowed"), "{rel}: {error}");
            } else {
                assert!(read.is_err(), "{rel}");
            }
        }
    })
    .unwrap();
}

#[test]
fn read_rejects_files_larger_than_the_limit() {
    sb_rt::run(async {
        let root = temp();
        write(
            &root.join("big.md"),
            vec![0x61; MAX_INDEXABLE_FILE_BYTES as usize + 1],
        );
        let error = refusal(resolve_safe_vault_read_path(&root.path(), "big.md").await);
        assert!(error.contains("too large"), "{error}");
    })
    .unwrap();
}

// -- validateSafeVaultWriteRelPath --------------------------------------------------------------

#[test]
fn write_normalizes_backslash_separators() {
    let out = validate_safe_vault_write_rel_path("notes\\a.md", 10.0);
    assert_eq!(out.unwrap(), "notes/a.md");
}

#[test]
fn write_throws_for_absolute_paths() {
    let error = refusal(validate_safe_vault_write_rel_path("/abs/a.md", 10.0));
    assert!(error.contains("escapes vault root"), "{error}");
}

#[test]
fn write_throws_for_non_indexable_extensions() {
    let error = refusal(validate_safe_vault_write_rel_path("a.exe", 10.0));
    assert!(error.contains("not allowed"), "{error}");
}

#[test]
fn write_throws_for_secret_like_json_names() {
    let error = refusal(validate_safe_vault_write_rel_path("secrets.json", 10.0));
    assert!(error.contains("not allowed"), "{error}");
}

#[test]
fn write_accepts_notes_whose_names_merely_start_with_secret_or_credential() {
    for p in [
        "knowledge/2026-10-11/credentials-screen-for-the-login-flow-ab12cd.md",
        "knowledge/2026-10-11/secret-room-puzzle-in-level-3-ab12cd.md",
        "analysis/SecretRoom.md",
    ] {
        assert_eq!(validate_safe_vault_write_rel_path(p, 10.0).unwrap(), p);
    }
}

// -- secret-like basenames ----------------------------------------------------------------------

#[test]
fn keeps_source_files_and_notes_that_merely_start_with_secret_or_credential() {
    for p in [
        "Assets/Scripts/SecretDoorTrigger.cs",
        "Assets/Scripts/CredentialsPanel.cs",
        "Assets/Scripts/SecretaryNPC.cs",
        "src/auth/credentialStore.ts",
        "analysis/SecretRoom.md",
    ] {
        assert!(is_potentially_indexable_vault_path(p), "{p}");
    }
}

#[test]
fn still_refuses_secret_and_credential_files() {
    for p in [
        ".env.md",
        ".env.local.md",
        "secrets.md",
        "secret.md",
        "notes/Secrets.local.md",
        "credentials.md",
        "Credentials.cs",
        "secrets.json",
        "credentials.json",
        "secrets_prod.json",
        "credentials-dev.json",
        "appsettings.Production.json",
    ] {
        assert!(!is_potentially_indexable_vault_path(p), "{p}");
    }
}

#[test]
fn write_throws_when_content_exceeds_the_limit() {
    let error = refusal(validate_safe_vault_write_rel_path(
        "notes/a.md",
        MAX_INDEXABLE_FILE_BYTES + 1.0,
    ));
    assert!(error.contains("not allowed"), "{error}");
}

// -- prepareSafeVaultWritePath ------------------------------------------------------------------

#[test]
fn prepare_creates_missing_directories_inside_the_vault() {
    sb_rt::run(async {
        let root = temp();
        let abs = prepare_safe_vault_write_path(&root.path(), "notes/deep/x.md", 10.0).await;
        assert_eq!(abs.unwrap(), native(&root.path(), "notes/deep/x.md"));
        assert!(exists(&root.join("notes/deep")));
    })
    .unwrap();
}

#[test]
fn prepare_rejects_a_symlinked_ancestor_without_creating_anything_outside() {
    sb_rt::run(async {
        let (root, outside) = (temp(), temp());
        symlink(outside.path(), root.join("link")).unwrap();
        let error =
            refusal(prepare_safe_vault_write_path(&root.path(), "link/new/deep/x.md", 10.0).await);
        assert!(
            error.contains("symlink") || error.contains("escapes"),
            "{error}"
        );
        assert!(!exists(&outside.join("new")));
    })
    .unwrap();
}

// -- getIndexableFileInfo -----------------------------------------------------------------------

#[test]
fn info_is_ok_for_a_small_markdown_file() {
    sb_rt::run(async {
        let root = temp();
        mkdir(&root.join("notes"));
        write(&root.join("notes/a.md"), "# hello");
        let info = get_indexable_file_info(&root.path(), "notes/a.md").await;
        let IndexableFileInfo::Ok {
            abs_path,
            rel_path,
            lang,
            size,
            ..
        } = info.unwrap()
        else {
            panic!("refused");
        };
        assert_eq!(abs_path, native(&root.path(), "notes/a.md"));
        assert_eq!(rel_path, "notes/a.md");
        assert_eq!(lang, VaultFileLang::Markdown);
        assert!(size > 0.0);
    })
    .unwrap();
}

#[test]
fn info_flags_a_symlink_leaf() {
    sb_rt::run(async {
        let (root, outside) = (temp(), temp());
        write(&outside.join("outside.md"), "# outside");
        symlink(outside.join("outside.md"), root.join("link.md")).unwrap();
        let info = get_indexable_file_info(&root.path(), "link.md").await;
        assert_eq!(info.unwrap(), refused("link.md", "symlink"));
    })
    .unwrap();
}

#[test]
fn info_flags_a_symlinked_ancestor_directory() {
    sb_rt::run(async {
        let (root, outside) = (temp(), temp());
        write(&outside.join("a.md"), "# outside");
        symlink(outside.path(), root.join("linkdir")).unwrap();
        let info = get_indexable_file_info(&root.path(), "linkdir/a.md").await;
        assert_eq!(info.unwrap(), refused("linkdir/a.md", "symlink-ancestor"));
    })
    .unwrap();
}

#[test]
fn info_flags_an_ignored_directory_reached_through_another_letter_case() {
    sb_rt::run(async {
        let root = temp();
        mkdir(&root.join(".git"));
        write(&root.join(".git/notes.json"), "{\"token\":\"TOKEN\"}");
        let info = get_indexable_file_info(&root.path(), ".GIT/notes.json").await;
        // Case-insensitive filesystems open .git/notes.json; case-sensitive ones open nothing.
        let reason = if exists(&root.join(".GIT")) {
            "not indexable"
        } else {
            "missing"
        };
        assert_eq!(info.unwrap(), refused(".GIT/notes.json", reason));
    })
    .unwrap();
}

#[test]
fn info_flags_a_nonexistent_file_as_missing() {
    sb_rt::run(async {
        let root = temp();
        let info = get_indexable_file_info(&root.path(), "nope.md").await;
        assert_eq!(info.unwrap(), refused("nope.md", "missing"));
    })
    .unwrap();
}

#[test]
fn info_flags_absolute_input() {
    sb_rt::run(async {
        let root = temp();
        let info = get_indexable_file_info(&root.path(), "/etc/passwd").await;
        assert_eq!(info.unwrap(), refused("/etc/passwd", "absolute path"));
    })
    .unwrap();
}

#[test]
fn info_flags_binary_content() {
    sb_rt::run(async {
        let root = temp();
        write(&root.join("bin.md"), [0, 0, 0, 0x61, 0x62, 0x63]);
        let info = get_indexable_file_info(&root.path(), "bin.md").await;
        assert_eq!(info.unwrap(), refused("bin.md", "binary-content"));
    })
    .unwrap();
}

// -- isLikelyBinaryFile -------------------------------------------------------------------------

fn likely_binary(name: &'static str, content: Vec<u8>) -> bool {
    sb_rt::run(async move {
        let root = temp();
        let file = root.join(name);
        write(&file, content);
        is_likely_binary_file(&file).await.unwrap()
    })
    .unwrap()
}

#[test]
fn binary_is_true_for_content_with_a_nul_byte() {
    assert!(likely_binary("nul.md", b"abc\x00def".to_vec()));
}

#[test]
fn binary_is_false_for_plain_ascii_text() {
    let text = "# plain ascii markdown\nhello world\n";
    assert!(!likely_binary("ascii.md", text.into()));
}

#[test]
fn binary_is_false_for_utf8_turkish_text() {
    assert!(!likely_binary(
        "turkish.md",
        "ğüşıöçĞÜŞİÖÇ ".repeat(500).into_bytes()
    ));
}

#[test]
fn binary_is_true_for_invalid_utf8_byte_soup() {
    assert!(likely_binary("soup.md", [0xff, 0xfe, 0xfd].repeat(20)));
}

// -- resolveExistingVaultRoot -------------------------------------------------------------------

#[test]
fn root_returns_the_realpath_for_an_existing_directory() {
    sb_rt::run(async {
        // Not canonicalized: on macOS the temporary folder sits behind a link.
        let root = std::env::temp_dir().join(format!("sb-vault-root-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let real = sb_log::node_fs::canonicalize(&root).unwrap();
        let found = resolve_existing_vault_root(&root.to_string_lossy()).await;
        fs::remove_dir(&root).unwrap();
        assert_eq!(found, Ok(real.to_string_lossy().into_owned()));
    })
    .unwrap();
}

#[test]
fn root_rejects_relative_paths() {
    sb_rt::run(async {
        assert_eq!(
            resolve_existing_vault_root("some/relative/path").await,
            Err("rootPath must be absolute")
        );
    })
    .unwrap();
}

#[test]
fn root_rejects_nonexistent_paths() {
    sb_rt::run(async {
        let root = temp();
        assert_eq!(
            resolve_existing_vault_root(&root.join("nope")).await,
            Err("path does not exist")
        );
    })
    .unwrap();
}

#[test]
fn root_rejects_a_file() {
    sb_rt::run(async {
        let root = temp();
        write(&root.join("a.md"), "# hi");
        assert_eq!(
            resolve_existing_vault_root(&root.join("a.md")).await,
            Err("path is not a directory")
        );
    })
    .unwrap();
}

#[test]
fn root_rejects_a_symlinked_root() {
    sb_rt::run(async {
        let (root, target) = (temp(), temp());
        symlink(target.path(), root.join("link")).unwrap();
        assert_eq!(
            resolve_existing_vault_root(&root.join("link")).await,
            Err("rootPath must not be a symlink")
        );
    })
    .unwrap();
}

// -- isVaultRootAllowed -------------------------------------------------------------------------

#[test]
fn allows_a_root_equal_to_an_allowed_root() {
    sb_rt::run(async {
        let allowed = temp();
        assert!(is_vault_root_allowed(&allowed.path(), &[allowed.path()]).await);
    })
    .unwrap();
}

#[test]
fn allows_a_root_nested_inside_an_allowed_root() {
    sb_rt::run(async {
        let allowed = temp();
        mkdir(&allowed.join("inner"));
        assert!(is_vault_root_allowed(&allowed.join("inner"), &[allowed.path()]).await);
    })
    .unwrap();
}

#[test]
fn rejects_a_root_outside_every_allowed_root() {
    sb_rt::run(async {
        let (allowed, outside) = (temp(), temp());
        assert!(!is_vault_root_allowed(&outside.path(), &[allowed.path()]).await);
    })
    .unwrap();
}

#[test]
fn rejects_when_allowed_entries_do_not_resolve() {
    sb_rt::run(async {
        let root = temp();
        assert!(!is_vault_root_allowed(&root.path(), &[root.join("does-not-exist")]).await);
    })
    .unwrap();
}

#[test]
fn rejects_when_the_allowed_list_is_empty() {
    sb_rt::run(async {
        let root = temp();
        assert!(!is_vault_root_allowed(&root.path(), &[]).await);
    })
    .unwrap();
}

// -- traversal guard ----------------------------------------------------------------------------

fn assert_escapes(rel: &str) {
    let error = refusal(validate_safe_vault_write_rel_path(rel, 10.0));
    assert!(error.contains("escapes vault root"), "{error}");
}

#[test]
fn guard_rejects_parent_traversal() {
    assert_escapes("../../etc/passwd.md");
}

#[test]
fn guard_rejects_an_embedded_dotdot_segment() {
    assert_escapes("Notes/../../secret.md");
}

#[test]
fn guard_rejects_backslash_style_traversal() {
    assert_escapes("..\\..\\x.md");
}

#[test]
fn guard_rejects_absolute_paths() {
    assert_escapes("/etc/passwd.md");
}

#[test]
fn guard_accepts_a_normal_note_path() {
    let out = validate_safe_vault_write_rel_path("Notes/My Note.md", 10.0);
    assert_eq!(out.unwrap(), "Notes/My Note.md");
}

// -- isIgnoredVaultPath -------------------------------------------------------------------------

#[test]
fn ignores_directories_only_as_full_segments() {
    for p in [
        "Assets/bin/Foo.cs",
        "Assets/obj/Foo.cs",
        "Library/x.cs",
        "node_modules/x/y.js",
        ".git/config",
    ] {
        assert!(is_ignored_vault_path(p), "{p}");
    }
}

#[test]
fn does_not_ignore_directories_that_only_contain_bin_or_obj() {
    for p in [
        "Assets/binary/Foo.cs",
        "Assets/cabinet/Foo.cs",
        "Assets/object/Foo.cs",
        "Assets/objective/Foo.cs",
        "src/Robin/Foo.cs",
        "foobin/Foo.cs",
        "binfoo/Foo.cs",
    ] {
        assert!(!is_ignored_vault_path(p), "{p}");
    }
}

#[test]
fn matches_segments_across_backslash_separators() {
    assert!(is_ignored_vault_path("Assets\\bin\\Foo.cs"));
    assert!(!is_ignored_vault_path("Assets\\binary\\Foo.cs"));
}

// path-policy-realpath.test.ts: `realpath` is where a file swapped for a link after the `lstat`
// checks shows up, so it is the one answer that can put a vetted path outside the root.

fn refusal_of(root: &str, rel: &str) -> (String, String) {
    let (root, rel) = (root.to_owned(), rel.to_owned());
    let info = sb_rt::run(async move {
        sb_retrieval::vault::path_policy::get_indexable_file_info(&root, &rel).await
    })
    .unwrap()
    .unwrap();
    match info {
        sb_retrieval::vault::path_policy::IndexableFileInfo::Refused { rel_path, reason } => {
            (rel_path, reason.to_owned())
        }
        other => panic!("accepted: {other:?}"),
    }
}

#[test]
fn a_real_path_outside_the_root_is_rejected_as_escaping() {
    use sb_retrieval::vault::path_policy::set_realpath_answer;
    let (root_dir, outside_dir) = (
        sb_replay::TempDir::new().unwrap(),
        sb_replay::TempDir::new().unwrap(),
    );
    let (root, outside) = (root_dir.path(), outside_dir.path());
    std::fs::write(format!("{root}/a.md"), "# a").unwrap();
    std::fs::write(format!("{outside}/a.md"), "# not the vault").unwrap();
    let real_outside = sb_log::node_fs::canonicalize(&outside).unwrap();
    let swapped = native(&real_outside.to_string_lossy(), "a.md");
    set_realpath_answer(&native(&root, "a.md"), Some(&swapped));
    let got = refusal_of(&root, "a.md");
    set_realpath_answer(&native(&root, "a.md"), None);
    assert_eq!(got, ("a.md".to_owned(), "escapes vault root".to_owned()));
}

/// `dir` with its last name in another case, or `None` where the disk tells cases apart.
fn respelled_in_another_case(dir: &str) -> Option<String> {
    let (parent, name) = dir.rsplit_once('/')?;
    let upper = name.to_uppercase();
    let other = if name == upper {
        sb_js::to_lower_case(name)
    } else {
        upper
    };
    let respelled = format!("{parent}/{other}");
    (other != name && std::path::Path::new(&respelled).exists()).then_some(respelled)
}

#[test]
fn a_real_path_inside_the_root_is_judged_again_under_the_name_the_disk_gives_it() {
    use sb_retrieval::vault::path_policy::set_realpath_answer;
    let created_dir = sb_replay::TempDir::new().unwrap();
    let created = created_dir.path();
    // The second spelling exists only on a disk that does not tell cases apart.
    let spellings = [Some(created.clone()), respelled_in_another_case(&created)];
    for root in spellings.into_iter().flatten() {
        std::fs::write(format!("{created}/notes.md"), "# n").unwrap();
        // A case-insensitive filesystem answers .GIT/... with .git/...
        let real = sb_log::node_fs::canonicalize(&root).unwrap();
        // As `realpath` answers, with the separators of the system.
        let hidden = native(&real.to_string_lossy(), ".git/notes.md");
        set_realpath_answer(&native(&root, "notes.md"), Some(&hidden));
        let got = refusal_of(&root, "notes.md");
        set_realpath_answer(&native(&root, "notes.md"), None);
        assert_eq!(got, ("notes.md".to_owned(), "not indexable".to_owned()));
    }
}
