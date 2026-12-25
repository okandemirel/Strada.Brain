//! | module | holds |
//! |---|---|
//! | [`admission`] | which matches recovery may offer |
//! | [`episodes`] | the errors waiting for a resolution |
//! | [`evidence`] | what a run used |
//! | [`settlement`] | what a resolution does to the rules |
//! | [`minting`] | what a resolution adds to the store |
//! | [`render`] | the learned solutions as prompt text |
//! | [`classify`] | code and category of an error |
//! | [`hooks`] | the hooks themselves |

pub mod admission;
pub mod classify;
pub mod episodes;
pub mod evidence;
pub mod hooks;
pub mod minting;
pub mod render;
pub mod settlement;
