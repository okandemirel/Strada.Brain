//! The standing declarations of `channels/web/instance-access.ts`.

use crate::str_union::str_union;

str_union!(InstanceRole {
    Owner = "owner",
    Guest = "guest",
    Unidentified = "unidentified",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceFacts {
    pub shared: bool,
    pub owner_profile_id: Option<String>,
}
