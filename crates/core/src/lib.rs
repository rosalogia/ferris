//! The ferris module framework.
//!
//! A module is a type implementing [`Module`]. It declares slash commands and handles the
//! interactions routed to it, and it can declare DynamoDB tables, run on a once-a-minute tick,
//! and process background jobs. Every handler gets a [`Ctx`] holding the module's tables, a
//! Discord HTTP client, and the job queue.
//!
//! See `docs/writing-a-module.org` for a walkthrough.

mod context;
mod module;
mod registry;
mod services;

pub mod options;
pub mod respond;
pub mod schema;
pub mod store;
pub mod worker;

pub use async_trait::async_trait;
pub use context::{Ctx, Followup, Job};
pub use module::Module;
pub use registry::{Bot, Registry};
pub use services::{load_discord_token, Services};
pub use schema::{Attr, IndexDef, Projection, TableDef};
pub use store::{Condition, Query, Table};

/// Error type used throughout ferris. Anything that implements `std::error::Error` converts
/// into it with `?`.
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error whose message is safe and meant to be shown to the user (e.g. "That option must be
/// a positive number"). The router shows it as a private reply; any other error is logged and
/// the user sees a generic failure message.
#[derive(Debug)]
pub struct UserError(pub String);

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UserError {}

/// Build a [`UserError`], for use as `return Err(user_error("..."))` or with `ok_or_else`
pub fn user_error(message: impl Into<String>) -> Error {
    Box::new(UserError(message.into()))
}
