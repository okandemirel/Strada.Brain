//! The two directory names of the attachment spool (`channels/web/web-attachment-store.ts`),
//! which the store writes and the backup reads.

/// The spool's root, beside the database whose rows name its files.
pub const RETAINED_ATTACHMENT_DIR: &str = "web-attachment-blobs";
/// The staging directory inside a spool: a file in it has no row yet.
pub const PENDING_ATTACHMENT_DIR: &str = "incoming";
