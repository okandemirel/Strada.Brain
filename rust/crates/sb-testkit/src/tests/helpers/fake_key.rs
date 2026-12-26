//! `tests/helpers/fake-key.ts`: a provider-shaped fake key from two parts, so that no source
//! holds it whole (`docs/contracts/provider-key-literals.md`).

pub fn fake_key(prefix: &str, body: &str) -> String {
    format!("{prefix}{body}")
}
