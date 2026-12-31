//! `src/security/path-guard-lease-redirect.test.ts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::redirect_real_checkout_path;

struct Trees {
    _dir: TempDir,
    owner: String,
    lease: String,
}

fn trees() -> Trees {
    let dir = TempDir::new().unwrap();
    let owner = dir.join("strada-owner-a");
    let lease = dir.join("strada-lease-a");
    mkdirs(&format!("{owner}/Assets/Scenes"));
    mkdirs(&format!("{lease}/Assets/Scenes"));
    write(&format!("{lease}/Assets/Scenes/Observatory.unity"), "");
    write(
        &format!("{lease}/.strada-lease-owner.json"),
        &owner_record(&owner),
    );
    Trees {
        _dir: dir,
        owner,
        lease,
    }
}

#[test]
fn rewrites_an_absolute_path_under_the_owner_checkout_into_the_lease() {
    let Trees { _dir, owner, lease } = trees();
    let named = format!("{owner}/Assets/Scenes/Observatory.unity");
    assert_eq!(
        redirect_real_checkout_path(&lease, &named).as_deref(),
        Some(native("Assets/Scenes/Observatory.unity").as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&lease, &owner).as_deref(),
        Some(".")
    );
    let result = validate(&lease, &named, PLAIN);
    assert!(result.valid);
    assert!(result.full_path.starts_with(&lease) || result.full_path.contains("strada-lease-"));
    assert!(!result.full_path.contains(&owner));
    assert_eq!(result.redirected_from, Some(named));
}

#[test]
fn still_refuses_an_absolute_path_that_is_in_neither_tree() {
    let t = trees();
    assert_eq!(redirect_real_checkout_path(&t.lease, "/etc/passwd"), None);
    assert!(!validate(&t.lease, "/etc/passwd", PLAIN).valid);
    assert_eq!(
        redirect_real_checkout_path(&t.owner, &format!("{}/Assets", t.lease)),
        None
    );
    // A sibling directory that merely shares the owner's prefix is not the owner.
    assert_eq!(
        redirect_real_checkout_path(&t.lease, &format!("{}-evil/Assets", t.owner)),
        None
    );
}

#[test]
fn refuses_the_leases_own_sidecars() {
    let t = trees();
    assert!(!validate(&t.lease, ".strada-lease-owner.json", PLAIN).valid);
    assert!(!validate(&t.lease, ".strada-lease-seed.json", PLAIN).valid);
    assert!(validate(&t.lease, "Assets/Scenes/Observatory.unity", PLAIN).valid);
}
