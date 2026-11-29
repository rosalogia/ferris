//! Daily check-ins: members register a goal, the bot posts a daily message at each server's
//! configured time, and members check in with a button or by replying in the thread to keep
//! their streak going.

pub mod commands;
pub mod daily;
pub mod data;
pub mod store;
pub mod streaks;

use chrono::{DateTime, Utc};
use commands::{admin, user};
use daily::ManualCycle;
use ferris_core::{async_trait, respond, Ctx, Job, Module, Result, TableDef};
use serenity::{
    builder::{CreateCommand, CreateInteractionResponse},
    model::{application::{CommandInteraction, ComponentInteraction}, id::ChannelId},
};
use store::Store;
use streaks::StreakManager;
use tracing::{error, info, warn};

/// The module's name (its tables are `ferris-checkin.*`)
pub const NAME: &str = "checkin";

/// Component ID of the check-in button on each daily post
pub const BUTTON_ID: &str = "button";

pub struct Checkin;

fn store(ctx: &Ctx) -> Result<Store> {
    Store::new(ctx)
}

#[async_trait]
impl Module for Checkin {
    fn name(&self) -> &'static str {
        NAME
    }

    fn tables(&self) -> Vec<TableDef> {
        store::tables()
    }

    fn commands(&self) -> Vec<CreateCommand> {
        vec![
            user::register_goal_command(),
            user::edit_goal_command(),
            user::deregister_command(),
            user::stats_command(),
            user::thread_checkins_command(),
            admin::set_channel_command(),
            admin::set_checkin_time_command(),
            admin::trigger_checkin_command(),
        ]
    }

    async fn on_command(&self, ctx: &Ctx, command: &CommandInteraction) -> Result<CreateInteractionResponse> {
        let store = store(ctx)?;
        match command.data.name.as_str() {
            "register-goal" => user::register_goal(&store, command).await,
            "edit-goal" => user::edit_goal(&store, command).await,
            "deregister" => user::deregister(&store, command).await,
            "stats" => user::stats(ctx, &store, command).await,
            "thread-checkins" => user::thread_checkins(&store, command).await,
            "set-checkin-channel" => admin::set_channel(&store, command).await,
            "set-checkin-time" => admin::set_checkin_time(&store, command).await,
            "trigger-checkin" => admin::trigger_checkin(ctx, &store, command).await,
            other => {
                warn!("Unknown command: {}", other);
                Ok(respond::ephemeral("Unknown command."))
            }
        }
    }

    async fn on_component(&self, ctx: &Ctx, component: &ComponentInteraction, id: &str) -> Result<CreateInteractionResponse> {
        match id {
            BUTTON_ID => {
                let reply = StreakManager::new(store(ctx)?).process_button(component).await?;
                // Reply privately so check-ins don't clutter the channel
                Ok(respond::ephemeral(reply))
            }
            _ => Ok(respond::ephemeral("Unknown action.")),
        }
    }

    async fn on_tick(&self, ctx: &Ctx, now: DateTime<Utc>) -> Result<()> {
        daily::run_due_cycles(ctx, &store(ctx)?, now).await
    }

    async fn on_job(&self, ctx: &Ctx, job: Job) -> Result<()> {
        let ManualCycle { guild_id, channel_id } = job.parse()?;
        info!("Running manual daily cycle for guild {}", guild_id);

        let store = store(ctx)?;
        let result = match store.get_config(guild_id).await? {
            Some(config) => {
                let cycle_date = daily::local_date(&config, Utc::now())?;
                daily::run_cycle(ctx, &store, guild_id, ChannelId::new(channel_id), cycle_date).await
            }
            None => Err(format!("No configuration for guild {}", guild_id).into()),
        };

        let content = match &result {
            Ok(()) => "✅ Daily check-in post created successfully!",
            Err(e) => {
                error!("Failed to post manual daily message: {}", e);
                "❌ Failed to create daily check-in post. Check bot logs for details."
            }
        };
        if let Some(followup) = &job.followup {
            followup.edit(ctx.http(), content).await?;
        }

        // Already reported to the user, so don't have the worker report it again
        Ok(())
    }
}
