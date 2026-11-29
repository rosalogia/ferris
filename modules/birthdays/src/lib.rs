//! Birthdays: read from members' #census posts (with Claude Haiku) or set with /birthday, then
//! exported as a calendar, reminded by DM a month/week/day ahead, and celebrated on the day.
//! See USAGE.org for what members see and what's stored.

pub mod census;
pub mod commands;
pub mod confirm;
pub mod daily;
pub mod data;
pub mod dates;
pub mod extract;
pub mod ics;
pub mod store;
pub mod view;

use chrono::{DateTime, NaiveDate, Utc};
use ferris_core::{async_trait, respond, Ctx, Module, Result, TableDef};
use serde::{Deserialize, Serialize};
use serenity::{
    builder::{CreateAttachment, CreateCommand, CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse},
    model::{application::{CommandInteraction, ComponentInteraction}, id::GuildId},
};
use store::Store;
use tracing::{error, info};

pub const NAME: &str = "birthdays";

/// Background work, queued by the tick or a command
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Job {
    ScanCensus { guild_id: u64 },
    Daily { guild_id: u64, date: NaiveDate },
    Calendar { guild_id: u64 },
}

pub struct Birthdays;

#[async_trait]
impl Module for Birthdays {
    fn name(&self) -> &'static str {
        NAME
    }

    fn tables(&self) -> Vec<TableDef> {
        store::tables()
    }

    fn commands(&self) -> Vec<CreateCommand> {
        vec![commands::command()]
    }

    async fn on_command(&self, ctx: &Ctx, command: &CommandInteraction) -> Result<CreateInteractionResponse> {
        match command.data.name.as_str() {
            "birthday" => commands::handle(ctx, &Store::new(ctx)?, command).await,
            _ => Ok(respond::ephemeral("Unknown command.")),
        }
    }

    async fn on_component(&self, ctx: &Ctx, component: &ComponentInteraction, id: &str) -> Result<CreateInteractionResponse> {
        let store = Store::new(ctx)?;
        // /birthday list navigation: redraw the same message
        if let Some(view) = view::View::parse(id) {
            let guild_id = component.guild_id.ok_or("List button outside a server")?.get();
            let (embed, components) = commands::list_view(ctx, &store, guild_id, Some(view)).await?;
            return Ok(CreateInteractionResponse::UpdateMessage(
                CreateInteractionResponseMessage::new().embed(embed).components(components),
            ));
        }
        Ok(confirm::handle(&store, component, id).await?
            .unwrap_or_else(|| respond::ephemeral("This button isn't available any more.")))
    }

    async fn on_tick(&self, ctx: &Ctx, now: DateTime<Utc>) -> Result<()> {
        let store = Store::new(ctx)?;
        for config in store.list_configs().await? {
            let guild_id = config.guild_id;

            match daily::due(&config, now) {
                Ok(Some(date)) => {
                    if store.claim_daily(guild_id, date).await? {
                        info!("Queuing birthday posts and reminders for {} in guild {}", date, guild_id);
                        ctx.enqueue(Job::Daily { guild_id, date }).await?;
                    }
                }
                Ok(None) => {}
                Err(e) => error!("Invalid birthday schedule for guild {}: {}", guild_id, e),
            }

            let scan_free = config.scan_lease_until.is_none_or(|until| until < now);
            if config.census_channel_id.is_some() && scan_free
                // Long enough for a scan job to finish; it then sets when the next may start
                && store.claim_scan(guild_id, now, now + chrono::Duration::minutes(10)).await?
            {
                ctx.enqueue(Job::ScanCensus { guild_id }).await?;
            }
        }
        Ok(())
    }

    async fn on_job(&self, ctx: &Ctx, job: ferris_core::Job) -> Result<()> {
        let store = Store::new(ctx)?;
        match job.parse::<Job>()? {
            Job::ScanCensus { guild_id } => census::scan(ctx, &store, guild_id).await,
            Job::Daily { guild_id, date } => daily::run(ctx, &store, guild_id, date).await,
            Job::Calendar { guild_id } => {
                let followup = job.followup.ok_or("Calendar job without an interaction")?;
                // Only members still in the server
                let mut birthdays = Vec::new();
                for b in store.list_birthdays(guild_id).await?.into_iter().filter(|b| b.date().is_some()) {
                    if ctx.is_member(guild_id, b.user_id).await? {
                        birthdays.push(b);
                    }
                }
                let entries: Vec<ics::Entry> = birthdays
                    .iter()
                    .filter_map(|b| {
                        let (month, day) = b.date()?;
                        Some(ics::Entry { guild_id, user_id: b.user_id, name: &b.name, month, day })
                    })
                    .collect();
                if entries.is_empty() {
                    return followup.edit(ctx.http(), "No birthdays are known yet.").await;
                }

                let server = GuildId::new(guild_id).to_partial_guild(ctx.http()).await
                    .map(|g| g.name).unwrap_or_else(|_| "Server".into());
                let file = ics::calendar(&format!("{server} birthdays"), &entries, Utc::now());
                let response = EditInteractionResponse::new()
                    .content(format!(
                        "🎂 {} birthdays. Open the file to add them to your calendar app (Google \
                         Calendar: Settings → Import & export). New birthdays won't appear \
                         automatically; run this again to get them.",
                        entries.len()
                    ))
                    .new_attachment(CreateAttachment::bytes(file.into_bytes(), "birthdays.ics"));
                followup.edit_with(ctx.http(), response).await
            }
        }
    }
}
