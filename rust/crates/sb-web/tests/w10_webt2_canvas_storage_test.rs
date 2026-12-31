//! `dashboard/canvas-storage.test.ts` ([`dashboard`]) and `tests/unit/canvas-storage.test.ts`
//! ([`unit`]).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_webt2_support;

mod dashboard {
    use sb_js::json::Value;
    use sb_sqlite::Db;
    use sb_web::dashboard::canvas_storage::{
        CANVAS_VERSION_ABSENT, CanvasConflict, CanvasSaveOutcome, CanvasStorage,
    };

    use super::common::TempDir;
    use super::w10_webt2_support::*;

    fn named(store: &Store, kind: &str, name: &str) -> usize {
        store
            .rows("SELECT type, name FROM sqlite_master")
            .iter()
            .filter(|row| text(row.get("type").unwrap()) == kind)
            .filter(|row| text(row.get("name").unwrap()) == name)
            .count()
    }

    // ─── constructor / initialization ────────────────────────────────────────

    #[test]
    fn creates_the_canvas_states_table() {
        assert_eq!(named(&Store::memory(), "table", "canvas_states"), 1);
    }

    #[test]
    fn creates_the_session_index() {
        assert_eq!(named(&Store::memory(), "index", "idx_canvas_session"), 1);
    }

    #[test]
    fn creates_the_project_index() {
        assert_eq!(named(&Store::memory(), "index", "idx_canvas_project"), 1);
    }

    #[test]
    fn constructing_twice_does_not_fail() {
        let store = Store::memory();
        assert!(CanvasStorage::new(store.db.clone(), store.handle.clone()).is_ok());
    }

    // ─── getBySession() ──────────────────────────────────────────────────────

    #[test]
    fn returns_nothing_without_a_matching_session() {
        assert_eq!(Store::memory().row("nonexistent"), None);
    }

    #[test]
    fn returns_the_saved_state_of_a_session() {
        let store = Store::memory();
        let mut state = state("c1", "s1");
        state.user_id = Some("u1".to_owned());
        state.project_fingerprint = Some("fp1".into());
        state.shapes = r#"[{"type":"rect"}]"#.to_owned();
        state.viewport = Some(r#"{"x":0,"y":0,"zoom":1}"#.into());
        state.created_at = Value::Number(1000.0);
        state.updated_at = 2000.0;
        store.save(state);

        let result = store.row("s1").unwrap();
        assert_eq!(text(&result.id), "c1");
        assert_eq!(text(&result.session_id), "s1");
        assert_eq!(text(&result.user_id.unwrap()), "u1");
        assert_eq!(text(&result.project_fingerprint.unwrap()), "fp1");
        assert_eq!(text(&result.shapes), r#"[{"type":"rect"}]"#);
        assert_eq!(text(&result.viewport.unwrap()), r#"{"x":0,"y":0,"zoom":1}"#);
        assert_eq!(number(&result.created_at), 1000.0);
        assert_eq!(number(&result.updated_at), 2000.0);
    }

    #[test]
    fn leaves_out_the_optional_members_that_are_null() {
        let store = Store::memory();
        store.save(state("c2", "s2"));
        let result = store.row("s2").unwrap();
        assert_eq!(result.user_id, None);
        assert_eq!(result.project_fingerprint, None);
        assert_eq!(result.viewport, None);
    }

    #[test]
    fn retrieves_the_right_state_among_several_sessions() {
        let store = Store::memory();
        for (id, session, shapes) in [
            ("c-a", "s-a", "a"),
            ("c-b", "s-b", "b"),
            ("c-c", "s-c", "c"),
        ] {
            let mut state = state(id, session);
            state.shapes = format!("[\"{shapes}\"]");
            store.save(state);
        }
        assert_eq!(text(&store.row("s-b").unwrap().shapes), r#"["b"]"#);
    }

    // ─── save() ──────────────────────────────────────────────────────────────

    #[test]
    fn inserts_a_new_entry() {
        let store = Store::memory();
        store.save(state("new-1", "ses-1"));
        assert_eq!(store.row_count(), 1.0);
    }

    #[test]
    fn updates_an_entry_on_an_id_conflict() {
        let store = Store::memory();
        let mut first = state("u1", "s1");
        first.shapes = r#"["original"]"#.to_owned();
        first.updated_at = 1000.0;
        store.save(first.clone());

        let mut second = first.clone();
        second.shapes = r#"["updated"]"#.to_owned();
        second.user_id = Some("new-user".to_owned());
        second.project_fingerprint = Some("new-fp".into());
        second.viewport = Some(r#"{"x":10,"y":20,"zoom":2}"#.into());
        second.updated_at = 2000.0;
        store.save(second);

        assert_eq!(store.row_count(), 1.0);
        let result = store.row("s1").unwrap();
        assert_eq!(text(&result.shapes), r#"["updated"]"#);
        assert_eq!(text(&result.user_id.unwrap()), "new-user");
        assert_eq!(text(&result.project_fingerprint.unwrap()), "new-fp");
        assert_eq!(
            text(&result.viewport.unwrap()),
            r#"{"x":10,"y":20,"zoom":2}"#
        );
        assert_eq!(number(&result.updated_at), 2000.0);
        // createdAt is not part of the upsert.
        assert_eq!(result.created_at, first.created_at);
    }

    #[test]
    fn handles_a_large_shapes_payload() {
        let store = Store::memory();
        let shapes: Vec<serde_json::Value> = (0..1000)
            .map(|i| {
                serde_json::json!({
                    "type": "rect", "x": i * 10, "y": i * 10, "width": 100, "height": 100,
                    "id": format!("shape-{i}"),
                })
            })
            .collect();
        let large = serde_json::Value::Array(shapes).to_string();
        let mut state = state("big", "big-session");
        state.shapes = large.clone();
        store.save(state);

        let result = store.row("big-session").unwrap();
        assert_eq!(text(&result.shapes), large);
        assert_eq!(parsed(&result.shapes).as_array().unwrap().len(), 1000);
    }

    #[test]
    fn saves_several_entries_with_different_ids() {
        let store = Store::memory();
        for i in 0..5 {
            store.save(state(&format!("multi-{i}"), &format!("ms-{i}")));
        }
        assert_eq!(store.row_count(), 5.0);
    }

    // ─── delete() ────────────────────────────────────────────────────────────

    #[test]
    fn delete_says_true_for_a_matching_session() {
        let store = Store::memory();
        store.save(state("d1", "ds1"));
        assert!(store.storage.delete("ds1").unwrap());
    }

    #[test]
    fn delete_removes_the_entry() {
        let store = Store::memory();
        store.save(state("d2", "ds2"));
        store.storage.delete("ds2").unwrap();
        assert_eq!(store.row("ds2"), None);
    }

    #[test]
    fn delete_says_false_without_a_matching_session() {
        assert!(
            !Store::memory()
                .storage
                .delete("nonexistent-session")
                .unwrap()
        );
    }

    #[test]
    fn delete_leaves_the_other_sessions() {
        let store = Store::memory();
        store.save(state("keep", "keep-s"));
        store.save(state("remove", "remove-s"));
        store.storage.delete("remove-s").unwrap();
        assert!(store.row("keep-s").is_some());
        assert_eq!(store.row("remove-s"), None);
    }

    #[test]
    fn a_session_can_be_deleted_and_inserted_again() {
        let store = Store::memory();
        let mut first = state("re1", "re-s");
        store.save(first.clone());
        store.storage.delete("re-s").unwrap();
        assert_eq!(store.row("re-s"), None);

        first.id = "re2".into();
        store.save(first);
        assert_eq!(text(&store.row("re-s").unwrap().id), "re2");
    }

    // ─── listByProject() ─────────────────────────────────────────────────────

    fn put(store: &Store, id: &str, session: &str, fingerprint: &str, updated: Option<f64>) {
        let mut state = state(id, session);
        state.project_fingerprint = Some(fingerprint.into());
        if let Some(updated) = updated {
            state.updated_at = updated;
        }
        store.save(state);
    }

    fn ids(store: &Store, fingerprint: &str) -> Vec<String> {
        let rows = store.storage.list_by_project(fingerprint).unwrap();
        rows.iter().map(|row| text(&row.id)).collect()
    }

    #[test]
    fn lists_nothing_for_an_unknown_fingerprint() {
        assert!(ids(&Store::memory(), "no-match").is_empty());
    }

    #[test]
    fn lists_every_entry_of_a_project() {
        let store = Store::memory();
        put(&store, "p1", "s1", "proj-a", None);
        put(&store, "p2", "s2", "proj-a", None);
        put(&store, "p3", "s3", "proj-b", None);
        let mut listed = ids(&store, "proj-a");
        listed.sort();
        assert_eq!(listed, ["p1", "p2"]);
    }

    #[test]
    fn lists_nothing_of_other_projects() {
        let store = Store::memory();
        put(&store, "x1", "sx1", "proj-x", None);
        put(&store, "y1", "sy1", "proj-y", None);
        assert_eq!(ids(&store, "proj-x"), ["x1"]);
    }

    #[test]
    fn lists_the_most_recent_first() {
        let store = Store::memory();
        put(&store, "t1", "ts1", "fp", Some(1000.0));
        put(&store, "t2", "ts2", "fp", Some(3000.0));
        put(&store, "t3", "ts3", "fp", Some(2000.0));
        assert_eq!(ids(&store, "fp"), ["t2", "t3", "t1"]);
    }

    #[test]
    fn lists_at_most_a_hundred_entries() {
        let store = Store::memory();
        for i in 0..110 {
            put(
                &store,
                &format!("lim-{i}"),
                &format!("ls-{i}"),
                "limit-fp",
                Some(f64::from(i)),
            );
        }
        let rows = store.storage.list_by_project("limit-fp").unwrap();
        assert_eq!(rows.len(), 100);
        assert_eq!(number(&rows[0].updated_at), 109.0);
    }

    #[test]
    fn lists_the_optional_members() {
        let store = Store::memory();
        let mut with = state("opt1", "os1");
        with.project_fingerprint = Some("fp-opt".into());
        with.user_id = Some("user-1".to_owned());
        with.viewport = Some(r#"{"x":5,"y":10,"zoom":1.5}"#.into());
        store.save(with);
        put(&store, "opt2", "os2", "fp-opt", None);

        let rows = store.storage.list_by_project("fp-opt").unwrap();
        let find = |id: &str| rows.iter().find(|row| text(&row.id) == id).unwrap();
        assert_eq!(text(find("opt1").user_id.as_ref().unwrap()), "user-1");
        assert_eq!(
            text(find("opt1").viewport.as_ref().unwrap()),
            r#"{"x":5,"y":10,"zoom":1.5}"#
        );
        assert_eq!(find("opt2").user_id, None);
        assert_eq!(find("opt2").viewport, None);
    }

    // ─── edge cases ──────────────────────────────────────────────────────────

    #[test]
    fn handles_an_empty_session_id() {
        let store = Store::memory();
        store.save(state("empty-sid", ""));
        assert_eq!(text(&store.row("").unwrap().id), "empty-sid");
    }

    #[test]
    fn handles_special_characters_in_a_session_id() {
        let store = Store::memory();
        let special = "session/with:special@chars!and spaces&more=yes";
        store.save(state("special-1", special));
        assert_eq!(text(&store.row(special).unwrap().session_id), special);
    }

    #[test]
    fn handles_unicode_in_shapes() {
        let store = Store::memory();
        let shapes =
            r#"[{"label":"Merhaba Dnya","type":"text"},{"label":"Emoji test","type":"text"}]"#;
        let mut state = state("unicode", "unicode-s");
        state.shapes = shapes.to_owned();
        store.save(state);
        assert_eq!(text(&store.row("unicode-s").unwrap().shapes), shapes);
    }

    #[test]
    fn handles_an_empty_shapes_array() {
        let store = Store::memory();
        store.save(state("empty-shapes", "es"));
        assert_eq!(text(&store.row("es").unwrap().shapes), "[]");
    }

    #[test]
    fn handles_a_very_long_fingerprint() {
        let store = Store::memory();
        let long = "a".repeat(1000);
        put(&store, "long-fp", "long-fp-s", &long, None);
        let rows = store.storage.list_by_project(&long).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(text(rows[0].project_fingerprint.as_ref().unwrap()), long);
    }

    #[test]
    fn handles_zero_timestamps() {
        let store = Store::memory();
        let mut state = state("zero-ts", "zero-ts-s");
        state.created_at = Value::Number(0.0);
        state.updated_at = 0.0;
        store.save(state);
        let result = store.row("zero-ts-s").unwrap();
        assert_eq!(number(&result.created_at), 0.0);
        assert_eq!(number(&result.updated_at), 0.0);
    }

    #[test]
    fn handles_rapid_saves_to_the_same_id() {
        let store = Store::memory();
        for i in 0..50 {
            let mut state = state("rapid", "rapid-s");
            state.shapes = format!("[{i}]");
            state.updated_at = f64::from(i);
            store.save(state);
        }
        let result = store.row("rapid-s").unwrap();
        assert_eq!(text(&result.shapes), "[49]");
        assert_eq!(number(&result.updated_at), 49.0);
    }

    // ─── database error handling ─────────────────────────────────────────────

    #[test]
    fn fails_on_a_closed_database() {
        let store = Store::memory();
        store.db.close(&store.handle).unwrap();
        assert!(CanvasStorage::new(store.db.clone(), store.handle.clone()).is_err());
    }

    #[test]
    fn saves_to_a_database_that_is_not_read_only() {
        let store = Store::memory();
        store.save(state("ro-test", "ro-s"));
        assert!(store.row("ro-s").is_some());
    }

    // ─── connections ─────────────────────────────────────────────────────────

    #[test]
    fn stores_and_returns_the_connections() {
        let store = Store::memory();
        let mut state = state("c-conn", "s-conn");
        state.shapes =
            r#"[{"id":"a","type":"note-block"},{"id":"b","type":"note-block"}]"#.to_owned();
        state.connections = r#"[{"id":"e1","from":"a","to":"b","label":"calls"}]"#.to_owned();
        store.save(state);
        assert_eq!(
            parsed(&store.row("s-conn").unwrap().connections),
            serde_json::json!([{"id":"e1","from":"a","to":"b","label":"calls"}])
        );
    }

    #[test]
    fn keeps_connections_across_a_versioned_overwrite() {
        let store = Store::memory();
        let mut first = state("c-v", "s-v");
        first.connections = r#"[{"id":"e1","from":"a","to":"b"}]"#.to_owned();
        store.save(first.clone());
        let version = number(&store.row("s-v").unwrap().version);

        first.connections = r#"[{"id":"e2","from":"b","to":"c"}]"#.to_owned();
        first.version = Some(version);
        first.updated_at = sb_rt::date_now();
        store.save(first);
        assert_eq!(
            parsed(&store.row("s-v").unwrap().connections),
            serde_json::json!([{"id":"e2","from":"b","to":"c"}])
        );

        store.save(state("c-none", "s-none"));
        assert_eq!(text(&store.row("s-none").unwrap().connections), "[]");
    }

    #[test]
    fn adds_the_column_to_an_older_database() {
        let db = Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        db.with(&handle, |c| {
            sb_sqlite::exec(
                c,
                "CREATE TABLE canvas_states (
                    id TEXT PRIMARY KEY, session_id TEXT NOT NULL, user_id TEXT,
                    project_fingerprint TEXT, shapes TEXT NOT NULL DEFAULT '[]', viewport TEXT,
                    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
                )",
            )?;
            sb_sqlite::exec(
                c,
                "INSERT INTO canvas_states (id, session_id, shapes, created_at, updated_at)
                 VALUES ('old', 's-old', '[]', 1, 1)",
            )
        })
        .unwrap();
        let storage = CanvasStorage::new(db, handle).unwrap();
        let row = storage.get_by_session("s-old").unwrap().unwrap();
        assert_eq!(text(&row.connections), "[]");
    }

    // ─── save() outcome ──────────────────────────────────────────────────────

    const fn ok(version: f64) -> CanvasSaveOutcome {
        CanvasSaveOutcome::Ok(version)
    }

    const EXISTS: CanvasSaveOutcome = CanvasSaveOutcome::Refused(CanvasConflict::AlreadyExists);

    #[test]
    fn reports_the_version_of_the_write_itself() {
        let store = Store::memory();
        let mut s = state("s-own", "s-own");
        assert_eq!(store.storage.save(s.clone()).unwrap(), ok(1.0));
        s.version = Some(1.0);
        assert_eq!(store.storage.save(s.clone()).unwrap(), ok(2.0));
        s.version = Some(2.0);
        assert_eq!(store.storage.save(s).unwrap(), ok(3.0));
    }

    #[test]
    fn gives_two_connections_the_version_of_their_own_write() {
        let dir = TempDir::new("canvas-version-");
        let file = dir.join("canvas.db");
        let db = Db::spawn().unwrap();
        let a = Store::at(&db, &file);
        let b = Store::at(&db, &file);
        let s = state("s-race", "s-race");
        let at = |version: f64, shapes: &str| {
            let mut s = s.clone();
            s.version = Some(version);
            s.shapes = shapes.to_owned();
            s
        };
        assert_eq!(
            a.storage.save(at(CANVAS_VERSION_ABSENT, "[]")).unwrap(),
            ok(1.0)
        );
        let first = a
            .storage
            .save(at(1.0, r#"[{"id":"a","type":"note-block"}]"#))
            .unwrap();
        let second = b
            .storage
            .save(at(2.0, r#"[{"id":"b","type":"note-block"}]"#))
            .unwrap();
        assert_eq!(first, ok(2.0));
        assert_eq!(second, ok(3.0));
        assert_eq!(
            b.storage.save(at(CANVAS_VERSION_ABSENT, "[]")).unwrap(),
            EXISTS
        );
        a.storage.close().unwrap();
        b.storage.close().unwrap();
    }

    #[test]
    fn refuses_a_stale_version() {
        let store = Store::memory();
        let mut s = state("s-stale", "s-stale");
        s.shapes = r#"[{"id":"kept","type":"note-block"}]"#.to_owned();
        store.save(s.clone());
        s.version = Some(1.0);
        assert_eq!(store.storage.save(s.clone()).unwrap(), ok(2.0));
        s.shapes = r#"[{"id":"clobber","type":"note-block"}]"#.to_owned();
        assert_eq!(
            store.storage.save(s).unwrap(),
            CanvasSaveOutcome::Refused(CanvasConflict::VersionConflict)
        );
        assert_eq!(
            text(&store.row("s-stale").unwrap().shapes),
            r#"[{"id":"kept","type":"note-block"}]"#
        );
    }

    #[test]
    fn creates_an_absent_canvas_and_refuses_the_second_creator() {
        let store = Store::memory();
        let creator = |shapes: &str| {
            let mut s = state("s-two", "s-two");
            s.version = Some(CANVAS_VERSION_ABSENT);
            s.shapes = shapes.to_owned();
            s
        };
        let first = r#"[{"id":"first","type":"note-block"}]"#;
        assert_eq!(store.storage.save(creator(first)).unwrap(), ok(1.0));
        let second = r#"[{"id":"second","type":"note-block"}]"#;
        assert_eq!(store.storage.save(creator(second)).unwrap(), EXISTS);
        assert_eq!(text(&store.row("s-two").unwrap().shapes), first);
    }

    #[test]
    fn refuses_to_create_beside_a_row_of_another_id() {
        let store = Store::memory();
        let mut s = state("row-a", "s-dup");
        s.shapes = r#"[{"id":"kept","type":"note-block"}]"#.to_owned();
        store.save(s);
        let mut other = state("row-b", "s-dup");
        other.version = Some(CANVAS_VERSION_ABSENT);
        assert_eq!(store.storage.save(other).unwrap(), EXISTS);
        assert_eq!(
            text(&store.row("s-dup").unwrap().shapes),
            r#"[{"id":"kept","type":"note-block"}]"#
        );
    }

    #[test]
    fn inserts_for_a_client_holding_a_version_of_a_gone_row() {
        let store = Store::memory();
        let mut s = state("s-gone", "s-gone");
        store.save(s.clone());
        store.storage.delete("s-gone").unwrap();
        s.version = Some(4.0);
        assert_eq!(store.storage.save(s).unwrap(), ok(1.0));
    }

    #[test]
    fn upserts_without_a_version() {
        let store = Store::memory();
        let mut s = state("s-uncond", "s-uncond");
        assert_eq!(store.storage.save(s.clone()).unwrap(), ok(1.0));
        s.shapes = r#"[{"id":"x","type":"note-block"}]"#.to_owned();
        assert_eq!(store.storage.save(s).unwrap(), ok(2.0));
        assert_eq!(
            text(&store.row("s-uncond").unwrap().shapes),
            r#"[{"id":"x","type":"note-block"}]"#
        );
    }
}

mod unit {
    use sb_web::dashboard::canvas_storage::CanvasStorage;

    use super::w10_webt2_support::*;

    fn in_project(id: &str, session: &str, fingerprint: &str, updated: f64) -> Cs {
        let mut s = state(id, session);
        s.project_fingerprint = Some(fingerprint.into());
        s.updated_at = updated;
        s
    }

    type Cs = sb_web::dashboard::canvas_storage::CanvasSave;

    /// `makeState`'s defaults.
    fn default_state() -> Cs {
        state("canvas-1", "sess-1")
    }

    #[test]
    fn returns_nothing_for_an_unknown_session() {
        assert_eq!(Store::memory().row("no-such-session"), None);
    }

    #[test]
    fn retrieves_a_saved_state() {
        let store = Store::memory();
        let mut s = state("c1", "s1");
        s.shapes = r#"[{"type":"rect"}]"#.to_owned();
        store.save(s);
        let result = store.row("s1").unwrap();
        assert_eq!(text(&result.id), "c1");
        assert_eq!(text(&result.session_id), "s1");
        assert_eq!(text(&result.shapes), r#"[{"type":"rect"}]"#);
    }

    #[test]
    fn returns_user_and_fingerprint_when_set() {
        let store = Store::memory();
        let mut s = default_state();
        s.user_id = Some("u1".to_owned());
        s.project_fingerprint = Some("fp1".into());
        store.save(s);
        let result = store.row("sess-1").unwrap();
        assert_eq!(text(&result.user_id.unwrap()), "u1");
        assert_eq!(text(&result.project_fingerprint.unwrap()), "fp1");
    }

    #[test]
    fn leaves_out_optional_members_that_are_null() {
        let store = Store::memory();
        store.save(default_state());
        let result = store.row("sess-1").unwrap();
        assert_eq!(result.user_id, None);
        assert_eq!(result.project_fingerprint, None);
        assert_eq!(result.viewport, None);
    }

    #[test]
    fn inserts_a_new_state() {
        let store = Store::memory();
        store.save(state("new-1", "new-sess"));
        assert_eq!(text(&store.row("new-sess").unwrap().id), "new-1");
    }

    #[test]
    fn an_upsert_replaces_shapes_and_updated_at() {
        let store = Store::memory();
        let mut s = default_state();
        s.id = "c1".into();
        s.created_at = sb_js::json::Value::Number(1000.0);
        s.updated_at = 1000.0;
        store.save(s.clone());
        s.shapes = r#"[{"type":"circle"}]"#.to_owned();
        s.updated_at = 2000.0;
        store.save(s);
        let result = store.row("sess-1").unwrap();
        assert_eq!(text(&result.shapes), r#"[{"type":"circle"}]"#);
        assert_eq!(number(&result.updated_at), 2000.0);
    }

    #[test]
    fn an_upsert_replaces_the_viewport() {
        let store = Store::memory();
        let mut s = default_state();
        s.id = "c1".into();
        s.viewport = Some(r#"{"x":0}"#.into());
        store.save(s.clone());
        s.viewport = Some(r#"{"x":100,"y":50,"zoom":2}"#.into());
        store.save(s);
        assert_eq!(
            text(&store.row("sess-1").unwrap().viewport.unwrap()),
            r#"{"x":100,"y":50,"zoom":2}"#
        );
    }

    #[test]
    fn stores_the_timestamps() {
        let store = Store::memory();
        let mut s = default_state();
        s.created_at = sb_js::json::Value::Number(1111.0);
        s.updated_at = 2222.0;
        store.save(s);
        let result = store.row("sess-1").unwrap();
        assert_eq!(number(&result.created_at), 1111.0);
        assert_eq!(number(&result.updated_at), 2222.0);
    }

    #[test]
    fn deletes_a_canvas_and_says_true() {
        let store = Store::memory();
        store.save(default_state());
        assert!(store.storage.delete("sess-1").unwrap());
        assert_eq!(store.row("sess-1"), None);
    }

    #[test]
    fn says_false_deleting_an_unknown_session() {
        assert!(!Store::memory().storage.delete("no-such").unwrap());
    }

    #[test]
    fn a_project_without_canvases_lists_nothing() {
        assert!(
            Store::memory()
                .storage
                .list_by_project("fp-none")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn lists_a_project_newest_first() {
        let store = Store::memory();
        store.save(in_project("c1", "s1", "fp1", 100.0));
        store.save(in_project("c2", "s2", "fp1", 300.0));
        store.save(in_project("c3", "s3", "fp1", 200.0));
        store.save(in_project("c4", "s4", "fp2", 400.0));
        let rows = store.storage.list_by_project("fp1").unwrap();
        let ids: Vec<String> = rows.iter().map(|row| text(&row.id)).collect();
        assert_eq!(ids, ["c2", "c3", "c1"]);
    }

    #[test]
    fn a_project_listing_stops_at_a_hundred() {
        let store = Store::memory();
        for i in 0..110 {
            store.save(in_project(
                &format!("c-{i}"),
                &format!("s-{i}"),
                "fp-big",
                f64::from(i),
            ));
        }
        assert_eq!(store.storage.list_by_project("fp-big").unwrap().len(), 100);
    }

    #[test]
    fn creates_the_table_on_a_fresh_database() {
        assert_eq!(Store::memory().row("test"), None);
    }

    #[test]
    fn can_be_constructed_twice_on_one_database() {
        let store = Store::memory();
        let second = CanvasStorage::new(store.db.clone(), store.handle.clone()).unwrap();
        second.save(state("dup-test", "dup-sess")).unwrap();
        assert!(second.get_by_session("dup-sess").unwrap().is_some());
    }
}
