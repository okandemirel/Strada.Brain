//! `setup-wizard.host-header.test.ts`: the Host names the wizard answers for (COR-11).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use sb_app::core::setup_wizard::{SetupWizard, SetupWizardOptions};
use w10_set1_world::{World, free_port, send, serve};

fn start(world: &World, port: u16, allowed: &[&str]) -> SetupWizard {
    SetupWizard::new(
        SetupWizardOptions {
            port: Some(port),
            allowed_hosts: Some(allowed.iter().map(|h| (*h).to_owned()).collect()),
        },
        world.deps(),
    )
}

#[test]
fn refuses_the_csrf_token_and_the_save_route_for_a_foreign_host() {
    let world = World::new();
    let port = free_port();
    let wizard = start(&world, port, &[]);
    serve(&wizard, port, move |_| async move {
        let evil = format!("evil.example:{port}");
        let csrf = send(port, "GET", "/api/setup/csrf", &evil, None, None).await;
        assert_eq!(csrf.status, 403);
        assert!(!csrf.body.contains("token"));

        let save = send(port, "POST", "/api/setup", &evil, None, Some("{}")).await;
        assert_eq!(save.status, 403);
        let status = send(port, "GET", "/api/setup/status", &evil, None, None).await;
        assert_eq!(status.status, 403);
    });
}

#[test]
fn still_serves_the_local_browser() {
    let world = World::new();
    let port = free_port();
    let wizard = start(&world, port, &[]);
    serve(&wizard, port, move |_| async move {
        for host in [format!("127.0.0.1:{port}"), format!("localhost:{port}")] {
            let csrf = send(port, "GET", "/api/setup/csrf", &host, None, None).await;
            assert_eq!(csrf.status, 200);
            assert!(csrf.json().as_object().unwrap().get("token").is_some());
        }
    });
}

#[test]
fn serves_an_operator_configured_host() {
    let world = World::new();
    let port = free_port();
    let wizard = start(&world, port, &["setup.example"]);
    serve(&wizard, port, move |_| async move {
        let csrf = send(port, "GET", "/api/setup/csrf", "setup.example", None, None).await;
        assert_eq!(csrf.status, 200);
    });
}
