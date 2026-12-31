//! `src/campaign/gdd-discovery.test.ts`, the cases that ask the manager.

use std::fs::File;
use std::time::{Duration, SystemTime};

use super::{Rig, run_test, write};

fn doc(rig: &Rig, name: &str, body: &str, age_minutes: u64) {
    let path = rig.path(&format!("docs/{name}"));
    write(&path, body);
    let when = SystemTime::now() - Duration::from_secs(age_minutes * 60);
    let file = File::options().write(true).open(&path).unwrap();
    file.set_modified(when).unwrap();
}

fn found(rig: &Rig) -> Option<String> {
    rig.manager().find_newest_gdd_path(None).unwrap()
}

fn design() -> String {
    let mut body = String::from("# GDD\n\n");
    while sb_js::len16(&body) < 40_000 {
        body.push_str("design prose\n");
    }
    body.truncate(40_000);
    body
}

fn project() -> Rig {
    let rig = Rig::new("project");
    std::fs::create_dir_all(rig.path("docs")).unwrap();
    rig
}

#[test]
fn takes_the_design_document_not_the_newest_report_about_it() {
    run_test(async {
        let rig = project();
        doc(&rig, "Brightwater_GDD.md", &design(), 600);
        doc(
            &rig,
            "Brightwater_GDD_Coverage_Table.md",
            "# Coverage\n\n- [ ] lighthouse lamp wired\n",
            1,
        );
        doc(
            &rig,
            "Brightwater_GDD_Review_2031-03-14.md",
            "# Review\n\nFindings.\n",
            2,
        );
        doc(
            &rig,
            "Brightwater_GDD_Backlog.md",
            "# Backlog\n\nItems.\n",
            3,
        );

        assert_eq!(found(&rig).as_deref(), Some("docs/Brightwater_GDD.md"));
    });
}

#[test]
fn a_report_in_a_subfolder_of_the_systems_output_never_outranks_the_design() {
    run_test(async {
        let rig = project();
        doc(&rig, "Brightwater_GDD.md", &design(), 600);
        doc(
            &rig,
            "worklog/Brightwater_GDD_Progress_Status_2031-02-19.md",
            "# Status\n\nWhat we built.\n",
            1,
        );

        assert_eq!(found(&rig).as_deref(), Some("docs/Brightwater_GDD.md"));
    });
}

#[test]
fn prefers_a_newer_design_document_over_an_older_one() {
    run_test(async {
        let rig = project();
        let body = |title: &str, filler: &str| {
            let mut body = format!("# {title}\n\n");
            while sb_js::len16(&body) < 20_000 {
                body.push_str(filler);
            }
            body.truncate(20_000);
            body
        };
        doc(&rig, "Old_GDD.md", &body("Old", "x\n"), 5_000);
        doc(&rig, "New_GDD.md", &body("New", "y\n"), 10);

        assert_eq!(found(&rig).as_deref(), Some("docs/New_GDD.md"));
    });
}

#[test]
fn falls_back_to_a_derivative_when_that_is_all_there_is() {
    run_test(async {
        let rig = project();
        doc(
            &rig,
            "Brightwater_GDD_Review.md",
            "# Review\n\nFindings.\n",
            4,
        );

        assert_eq!(
            found(&rig).as_deref(),
            Some("docs/Brightwater_GDD_Review.md")
        );
    });
}
