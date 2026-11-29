use crate::{respond, Ctx, Job, Result, TableDef};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serenity::{
    builder::{CreateAutocompleteResponse, CreateCommand, CreateInteractionResponse},
    model::application::{CommandInteraction, ComponentInteraction, ModalInteraction},
};

/// A unit of bot functionality. Implement the handlers you need; every one has a default.
///
/// Handlers that answer an interaction must return within Discord's 3-second deadline. For
/// anything slower, reply with [`Ctx::defer`] and finish the work in [`Module::on_job`].
#[async_trait]
pub trait Module: Send + Sync {
    /// Short, unique, lowercase identifier (e.g. `"checkin"`). It names the module's
    /// tables and prefixes its component IDs, so changing it orphans existing data.
    fn name(&self) -> &'static str;

    /// Slash commands (and user/message context-menu commands) this module owns. Names must be
    /// unique across all modules; this is checked when the bot starts and in CI.
    fn commands(&self) -> Vec<CreateCommand> {
        Vec::new()
    }

    /// DynamoDB tables this module owns, deployed as `ferris-<module>.<name>` and opened with
    /// [`Ctx::table`]. After changing these, run `cargo run --bin gen-template` to update
    /// `template.yaml` (CI checks it's up to date). See [`crate::schema`].
    fn tables(&self) -> Vec<TableDef> {
        Vec::new()
    }

    /// One of this module's commands was used
    async fn on_command(&self, _ctx: &Ctx, _command: &CommandInteraction) -> Result<CreateInteractionResponse> {
        Ok(respond::ephemeral("This command isn't implemented."))
    }

    /// A user is typing an option marked `.set_autocomplete(true)` on one of this module's
    /// commands
    async fn on_autocomplete(&self, _ctx: &Ctx, _command: &CommandInteraction) -> Result<CreateAutocompleteResponse> {
        Ok(CreateAutocompleteResponse::new())
    }

    /// A button or select menu created with [`Ctx::custom_id`] was used. `id` is the part you
    /// passed to `custom_id`, without the module prefix.
    async fn on_component(&self, _ctx: &Ctx, _component: &ComponentInteraction, _id: &str) -> Result<CreateInteractionResponse> {
        Ok(respond::ephemeral("This action isn't available any more."))
    }

    /// A modal created with [`Ctx::custom_id`] was submitted. `id` is as for `on_component`.
    async fn on_modal(&self, _ctx: &Ctx, _modal: &ModalInteraction, _id: &str) -> Result<CreateInteractionResponse> {
        Ok(respond::ephemeral("This form isn't available any more."))
    }

    /// Called once a minute by the scheduler, for periodic work. Ticks can be delayed or, rarely,
    /// delivered twice, so make the work idempotent: record what has been done in storage with
    /// a conditional write (see the checkin module's `claim_cycle`) rather than relying on exact
    /// timing. Return quickly when there's nothing to do; every module's tick shares one
    /// two-minute invocation.
    async fn on_tick(&self, _ctx: &Ctx, _now: DateTime<Utc>) -> Result<()> {
        Ok(())
    }

    /// A job queued with [`Ctx::defer`] or [`Ctx::enqueue`]. Jobs run in a separate invocation
    /// with up to two minutes. If a deferred job fails, the user is told it went wrong.
    async fn on_job(&self, _ctx: &Ctx, _job: Job) -> Result<()> {
        Ok(())
    }
}
