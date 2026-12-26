//! `agents/providers/provider-sources.json`: the shipped registry of official sources. The
//! original reads the copy beside its module; here it is part of the binary.

pub const PROVIDER_SOURCES_JSON: &str = include_str!("provider-sources.json");
