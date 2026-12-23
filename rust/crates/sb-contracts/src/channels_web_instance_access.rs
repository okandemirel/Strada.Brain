//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct InstanceFacts {
    pub shared: bool,
    pub owner_profile_id: Option<String>,
}

#[derive(Clone)]
pub enum InstanceRole {
    Owner,
    Guest,
    Unidentified,
}
