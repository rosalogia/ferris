use serenity::{
    builder::{CreateCommand, CreateCommandOption, CreateInteractionResponse},
    model::application::{CommandInteraction, CommandOptionType},
};
use crate::{daily::ManualCycle, data::ServerConfig, store::Store};
use chrono::Utc;
use chrono_tz::Tz;
use chrono::NaiveTime;
use ferris_core::{options, respond, Ctx, Result};
use tracing::{info, debug, error};

pub fn set_channel_command() -> CreateCommand {
    CreateCommand::new("set-checkin-channel")
        .description("Configure the daily check-in channel (Admin only)")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::Channel,
                "channel",
                "The channel for daily check-in messages"
            )
            .required(true)
        )
}

pub async fn set_channel(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    info!("Set checkin channel command executed by user {}", command.user.id);
    
    // Check admin permissions
    if !options::is_admin(command) {
        return Ok(respond::message("This command requires administrator permissions."));
    }
    
    // Get guild ID and channel ID
    let guild_id = options::guild_id(command)?.get();
    let channel_id = options::required(options::channel(command, "channel"), "channel")?;
    
    // Get existing server config or create new one
    let mut server_config = store.get_config(guild_id).await?
        .unwrap_or_else(|| ServerConfig::new(guild_id));

    // Update the channel ID and timestamp
    server_config.checkin_channel_id = Some(channel_id.get());
    server_config.updated_at = Utc::now();

    if let Err(e) = store.save_config(&server_config).await {
        error!("Failed to save data after setting checkin channel: {}", e);
        return Ok(respond::message("Failed to save configuration. Please try again."));
    }

    debug!("Successfully configured checkin channel {} for guild {}", channel_id, guild_id);
    
    Ok(respond::message(format!("Daily check-in channel has been set to <#{}>!", channel_id)))
}

pub fn set_checkin_time_command() -> CreateCommand {
    CreateCommand::new("set-checkin-time")
        .description("Configure the daily check-in time and timezone (Admin only)")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "time",
                "Time in HH:MM format (e.g., 09:00, 13:30)"
            )
            .required(true)
        )
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "timezone",
                "Timezone (e.g., America/New_York, Europe/London, UTC)"
            )
            .required(false)
        )
}

pub async fn set_checkin_time(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    info!("Set checkin time command executed by user {}", command.user.id);

    if !options::is_admin(command) {
        return Ok(respond::message("This command requires administrator permissions."));
    }

    let guild_id = options::guild_id(command)?.get();

    let time = options::required(options::string(command, "time"), "time")?;
    if NaiveTime::parse_from_str(&time, "%H:%M").is_err() {
        return Ok(respond::message("Invalid time format. Please use HH:MM format (e.g., '09:00', '13:30')."));
    }

    // The timezone is optional; without it the server keeps its current one
    let timezone = options::string(command, "timezone")?;
    if let Some(tz) = &timezone {
        if tz.parse::<Tz>().is_err() {
            return Ok(respond::message("Invalid timezone. Use format like 'America/New_York', 'Europe/London', or 'UTC'."));
        }
    }

    let mut server_config = store.get_config(guild_id).await?
        .unwrap_or_else(|| ServerConfig::new(guild_id));
    server_config.daily_time = time.clone();
    if let Some(tz) = &timezone {
        server_config.timezone = tz.clone();
    }
    server_config.updated_at = Utc::now();

    if let Err(e) = store.save_config(&server_config).await {
        error!("Failed to save data after setting checkin time: {}", e);
        return Ok(respond::message("Failed to save configuration. Please try again."));
    }

    debug!("Successfully configured checkin time {} {} for guild {}", time, server_config.timezone, guild_id);

    Ok(match timezone {
        Some(tz) => respond::message(format!("Daily check-in time has been set to {} {} timezone!", time, tz)),
        None => respond::message(format!("Daily check-in time has been set to {}!", time)),
    })
}

pub fn trigger_checkin_command() -> CreateCommand {
    CreateCommand::new("trigger-checkin")
        .description("Manually trigger the daily check-in post (Bot owner only)")
}

pub async fn trigger_checkin(
    ctx: &Ctx,
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    info!("Trigger checkin command executed by user {}", command.user.id);

    if !ctx.is_owner(command.user.id) {
        return Ok(respond::message("This command is restricted to the bot owner."));
    }

    let guild_id = options::guild_id(command)?.get();

    let channel_id = match store.get_config(guild_id).await? {
        Some(config) => match config.checkin_channel_id {
            Some(id) => id,
            None => return Ok(respond::message("No check-in channel configured. Use `/set-checkin-channel` first.")),
        },
        None => return Ok(respond::message("Server not configured. Use `/set-checkin-channel` first.")),
    };

    // Posting takes longer than Discord's 3-second response deadline, so finish it in a job,
    // which edits this deferred response when it's done
    ctx.defer(command, ManualCycle { guild_id, channel_id }, false).await
}
