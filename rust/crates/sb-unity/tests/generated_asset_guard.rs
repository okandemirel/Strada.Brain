//! `generated-asset-guard.test.ts`, case for case: what already sits at a generation target.

#![allow(clippy::unwrap_used)]

mod sprite_common;

use sb_replay::TempDir;
use sb_unity::agents::tools::unity::generated_asset_guard::PreviousAsset;
use sprite_common::{Kind, art};

struct Target {
    dir: TempDir,
}

impl Target {
    fn new() -> Self {
        Target {
            dir: TempDir::new().unwrap(),
        }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(self.path(name), bytes).unwrap();
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path(name)).unwrap()
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    fn guard(&self, name: &str) -> PreviousAsset {
        PreviousAsset::new(&self.path(name)).unwrap()
    }

    /// The folder's entries, sorted.
    fn listed(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.path(name)).unwrap();
    }

    fn mkdir(&self, name: &str) {
        std::fs::create_dir_all(self.path(name)).unwrap();
    }

    fn rmdir(&self, name: &str) {
        std::fs::remove_dir_all(self.path(name)).unwrap();
    }
}

const HERO: &str = "Hero.png";
const META: &str = "Hero.png.meta";

#[test]
fn classifies_the_bytes_not_the_backups_filename() {
    let t = Target::new();
    t.put("Flat.png", art(64, Kind::Flat));
    assert!(!t.guard("Flat.png").existing_is_real_art());

    t.put(HERO, art(64, Kind::Noise));
    assert!(t.guard(HERO).existing_is_real_art());

    // An unreadable file is not real art either.
    t.put("Empty.png", []);
    assert!(!t.guard("Empty.png").existing_is_real_art());

    // And nothing at the target at all is not art.
    assert!(!t.guard("Absent.png").existing_is_real_art());
}

#[test]
fn two_generations_do_not_share_backups_and_a_failed_restore_keeps_them() {
    let t = Target::new();
    let original = art(64, Kind::Noise);
    t.put(HERO, &original);
    let mut first = t.guard(HERO);
    let mut second = t.guard(HERO);
    first.commit();
    t.put(HERO, [0; 3]); // the second call damaged its output
    second.restore().unwrap();
    assert_eq!(t.bytes(HERO), original);

    // A restore that could not put the file back keeps what it has.
    let mut third = t.guard(HERO);
    t.remove(HERO);
    t.mkdir(HERO); // a directory where the file was: the copy cannot land
    assert!(third.restore().is_err());
    assert!(t.listed().iter().any(|f| f.contains(".strada-prev")));
}

#[test]
fn does_not_roll_back_committed_art_and_a_failed_restore_can_be_repeated() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    // A draws and commits.
    let new_art = art(64, Kind::Flat);
    t.put(HERO, &new_art);
    a.commit();

    // B then fails and restores its snapshot, which is the old image.
    b.restore().unwrap();
    assert_eq!(t.bytes(HERO), new_art);

    // A restore that could not put the file back may be repeated once the filesystem allows it.
    let mut c = t.guard(HERO);
    t.put(HERO, [0; 4]);
    t.remove(HERO);
    t.mkdir(HERO);
    assert!(c.restore().is_err());
    t.rmdir(HERO);
    c.restore().unwrap();
    assert_eq!(t.bytes(HERO), new_art);
    // Once it has succeeded it is finished: calling it again is a no-op.
    assert!(c.restore().is_ok());
    assert_eq!(t.bytes(HERO), new_art);
}

#[test]
fn a_failed_overlapping_generation_puts_back_the_committed_art() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    t.put(META, "guid: original");
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    let committed = art(48, Kind::Noise);
    t.put(HERO, &committed);
    t.put(META, "guid: committed");
    a.commit();

    // B's draw is damaged and overwrites A's committed bytes.
    t.put(HERO, [0; 9]);
    b.restore().unwrap();

    assert_eq!(t.bytes(HERO), committed);
    assert_eq!(t.text(META), "guid: committed");
    // Nothing of the retained copies is left behind once every generation has settled.
    assert_eq!(t.listed(), [HERO, META]);
}

#[test]
fn puts_back_a_damaged_meta_beside_intact_committed_art() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    t.put(META, "guid: original");
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    let committed = art(48, Kind::Noise);
    t.put(HERO, &committed);
    t.put(META, "guid: committed");
    a.commit();

    // B damages only the importer.
    t.put(META, "guid: DAMAGED");
    b.restore().unwrap();

    assert_eq!(t.bytes(HERO), committed);
    assert_eq!(t.text(META), "guid: committed");
}

#[test]
fn does_not_put_back_a_stale_snapshot_when_the_committed_copy_is_gone() {
    let t = Target::new();
    let original = art(64, Kind::Noise);
    t.put(HERO, &original);
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    let committed = art(48, Kind::Noise);
    t.put(HERO, &committed);
    a.commit();
    // The retention copy is lost (a crash, a cleanup, a full disk).
    let mut lost = 0;
    for name in t.listed() {
        if name.contains(".strada-committed-") {
            t.remove(&name);
            lost += 1;
        }
    }
    assert!(lost > 0, "no retained copy to lose");

    t.put(HERO, [0; 9]); // B's damaged draw
    b.restore().unwrap();

    // Silently reverting to the pre-commit original would erase committed art.
    assert_ne!(t.bytes(HERO), original);
    assert_eq!(t.listed(), [HERO]);
}

#[test]
fn a_superseded_retained_copy_does_not_outlive_the_commit_that_replaced_it() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);
    let mut c = t.guard(HERO);

    t.put(HERO, art(48, Kind::Noise));
    a.commit();
    let second = art(32, Kind::Noise);
    t.put(HERO, &second);
    b.commit();
    c.restore().unwrap();

    // C's failure puts back the newest committed image, with nothing left beside it.
    assert_eq!(t.bytes(HERO), second);
    assert_eq!(t.listed(), [HERO]);
}

#[test]
fn restores_the_committed_pairs_absence_of_a_meta() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    // A committed image with no .meta beside it.
    let committed = art(48, Kind::Noise);
    t.put(HERO, &committed);
    a.commit();

    // B damages the image and writes a .meta the committed state never had.
    t.put(HERO, [0; 9]);
    t.put(META, "guid: DAMAGED");
    b.restore().unwrap();

    assert_eq!(t.bytes(HERO), committed);
    assert_eq!(t.listed(), [HERO]);
}

#[test]
fn an_unwanted_meta_beside_intact_committed_art_is_still_removed() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);

    let committed = art(48, Kind::Noise);
    t.put(HERO, &committed);
    a.commit();

    // B leaves the image alone and only adds metadata that was never there.
    t.put(META, "guid: DAMAGED");
    b.restore().unwrap();

    assert_eq!(t.bytes(HERO), committed);
    assert_eq!(t.listed(), [HERO]);
}

#[test]
fn a_retention_that_failed_leaves_nothing_behind_for_unity_to_import() {
    let t = Target::new();
    t.put(HERO, art(64, Kind::Noise));
    t.put(META, "guid: original");
    let mut a = t.guard(HERO);
    let mut b = t.guard(HERO);
    let mut c = t.guard(HERO);

    t.put(HERO, art(48, Kind::Noise));
    a.commit();
    // B commits with its .meta unreadable: the retention cannot be completed.
    t.put(HERO, art(32, Kind::Noise));
    t.remove(META);
    t.mkdir(META); // a directory where a file must be
    b.commit();
    t.rmdir(META);
    c.restore().unwrap();

    let retained: Vec<String> = t
        .listed()
        .into_iter()
        .filter(|f| f.contains(".strada-committed-"))
        .collect();
    assert_eq!(retained, Vec::<String>::new());
}

#[test]
fn restores_the_previous_pair_byte_for_byte() {
    let t = Target::new();
    let original = art(64, Kind::Noise);
    t.put(HERO, &original);
    t.put(META, "guid: abc");
    let mut previous = t.guard(HERO);
    t.put(HERO, [0; 10]);
    previous.restore().unwrap();
    assert_eq!(t.bytes(HERO), original);
    assert_eq!(t.text(META), "guid: abc");
}
