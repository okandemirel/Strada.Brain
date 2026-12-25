//! `src/security/base64-path-redaction.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sb_security::security::prompt_injection::sanitize_prompt_injection;

fn sanitize(text: &str) -> String {
    sanitize_prompt_injection(text).unwrap().to_string_lossy()
}

#[test]
fn leaves_a_long_project_path_alone() {
    let path = "Assets/Modules/GreenhouseModule/Scripts/Climate/HumidityScheduleService.cs";

    assert!(sb_js::len16(path) > 60);
    assert!(sanitize(path).contains("HumidityScheduleService.cs"));
}

#[test]
fn leaves_a_deep_path_with_no_extension_alone() {
    let path = "Assets/Modules/OrchardModule/Scripts/Irrigation/Internal/Runtime/Handlers";

    assert!(sanitize(path).contains("Handlers"));
}

#[test]
fn still_redacts_a_real_base64_blob() {
    let blob = "dGhlIHF1aWNrIGJyb3duIGZveCBqdW1wcyBvdmVyIHRoZSBsYXp5IGRvZyBhbmQga2VlcHMgcnVubmluZyBvbndhcmR0aGUgcXVpY2sgYnJvd24gZm94IGp1bXBzIG92ZXIgdGhlIGxhenkgZG9nIGFuZCBrZWVwcyBydW5uaW5nIG9ud2FyZA==";

    let out = sanitize(blob);

    assert!(
        !out.contains("dGhlIHF1aWNrIGJyb3duIGZveCBqdW"),
        "a genuine base64 payload survived redaction"
    );
}

#[test]
fn still_redacts_a_blob_whose_slashes_do_not_divide_it_into_path_segments() {
    let blob =
        "aGVsbG93b3JsZGhlbGxvd29ybGRoZWxsb3dvcmxkaGVsbG93b3JsZGhlbGxvd29ybGRoZWxsb3dvcmxk/QQ==";

    let out = sanitize(blob);

    assert!(!out.contains("aGVsbG93b3JsZGhlbGxvd29ybGQ"));
}

#[test]
fn does_not_mistake_a_blob_with_a_single_slash_for_a_path() {
    let blob = "QWxwaGFCcmF2b0NoYXJsaWVEZWx0YUVj/Rm94dHJvdEdvbGZIb3RlbEluZGlhSnVs";

    assert!(sb_js::len16(blob) > 60);
    assert_eq!(blob.split('/').count(), 2);
    assert!(
        !sanitize(blob).contains("QWxwaGFCcmF2b0NoYXJsaWVEZ"),
        "a two-piece blob was taken for a path"
    );
}

#[test]
fn keeps_a_lease_root_under_private_var_intact() {
    let line = "Error: /private/var/folders/q3/k8m2wz7rj4c1tn9hb5xp0yd6fs30gn/T/strada-workspaces/task-31907442-c4e1a9d2/Assets/Modules/QuarryModule/Prefabs/Pulley.prefab holds no GameObject";
    let out = sanitize(line);
    assert_eq!(out, line);
    assert!(!out.contains("[base64:"));
}

#[test]
fn still_redacts_a_base64_blob_that_happens_to_start_with_a_slash() {
    let blob = "/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsL";
    let out = sanitize(&format!("data:image/jpeg;base64,{blob}"));
    assert!(!out.contains("4AAQSkZJRgABAQEASABIAAD"));
    assert!(out.contains("[base64:"));
}
