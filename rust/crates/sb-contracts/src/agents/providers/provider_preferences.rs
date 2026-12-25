//! `ProviderSelectionMode` of `agents/providers/provider-preferences.ts`.

use crate::str_union::str_union;

str_union!(ProviderSelectionMode {
    StradaPreferenceBias = "strada-preference-bias",
    StradaHardPin = "strada-hard-pin",
});
