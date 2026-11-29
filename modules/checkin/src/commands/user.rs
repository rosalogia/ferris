use serenity::{
    builder::{CreateCommand, CreateCommandOption, CreateEmbed, CreateInteractionResponse},
    model::application::{CommandInteraction, CommandOptionType},
};
use crate::{data::UserData, store::Store, streaks::thread_repliers};
use chrono::{DateTime, Duration, Utc};
use ferris_core::{options, respond, user_error, Ctx, Result};
use serenity::model::id::UserId;
use tracing::{info, error, warn};

pub fn register_goal_command() -> CreateCommand {
    CreateCommand::new("register-goal")
        .description("Register a personal goal for daily check-ins")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "goal",
                "Your personal goal or objective"
            )
            .required(true)
            .max_length(500)
        )
}

pub fn edit_goal_command() -> CreateCommand {
    CreateCommand::new("edit-goal")
        .description("Edit your existing goal")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "goal",
                "Your updated goal or objective"
            )
            .required(true)
            .max_length(500)
        )
}

pub fn deregister_command() -> CreateCommand {
    CreateCommand::new("deregister")
        .description("Remove yourself from daily check-ins")
}

pub fn stats_command() -> CreateCommand {
    CreateCommand::new("stats")
        .description("View goal, streaks, and check-in status for yourself or another user")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::User,
                "user",
                "The user to view stats for (defaults to yourself)"
            )
            .required(false)
        )
}

pub fn thread_checkins_command() -> CreateCommand {
    CreateCommand::new("thread-checkins")
        .description("Choose whether your replies in the daily thread count as check-ins")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::Boolean,
                "enabled",
                "Whether thread replies count toward your streak (the button always counts)"
            )
            .required(true)
        )
}

pub async fn register_goal(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    // Extract context and arguments using helper functions with ? operator
    let user_id = command.user.id.get();
    let guild_id = options::guild_id(command)?.get();
    let goal = options::required(options::string(command, "goal"), "goal")?;

    info!("Register goal command executed by user {}", user_id);

    // Validate goal length
    if goal.chars().count() > 500 {
        return Ok(respond::message("Goal must be 500 characters or less."));
    }

    let now = Utc::now();
    let is_update;

    // Update or create user data
    let user_data = match store.get_user(guild_id, user_id).await? {
        Some(mut existing_user) => {
            if existing_user.is_active {
                // Update existing active user - preserve all streak data
                existing_user.goal = goal.clone();
                existing_user.updated_at = now;
                is_update = true;
            } else {
                // Reactivate inactive user - reset streak, optionally update goal
                existing_user.goal = goal.clone();
                existing_user.current_streak = 0;
                existing_user.last_checkin_date = None;
                existing_user.grace_period_start = None;
                existing_user.is_active = true;
                existing_user.updated_at = now;
                is_update = false; // Treat as new registration for messaging
            }
            existing_user
        }
        None => {
            // Create new user
            is_update = false;
            UserData {
                guild_id,
                user_id,
                goal: goal.clone(),
                current_streak: 0,
                longest_streak: 0,
                last_checkin_date: None,
                grace_period_start: None,
                is_active: true,
                thread_checkins: true,
                created_at: now,
                updated_at: now,
            }
        }
    };

    if let Err(e) = store.put_user(&user_data).await {
        error!("Failed to save user data: {}", e);
        return Ok(respond::message("Failed to save your goal. Please try again."));
    }

    // Send success response
    let message = if is_update {
        format!("Your goal has been updated to: \"{}\"", goal)
    } else {
        format!("Your goal has been set to: **{}**\n\nYou'll be pinged for daily check-ins to track your progress!", goal)
    };

    info!("Successfully {} goal for user {} in guild {}",
          if is_update { "updated" } else { "registered" },
          user_id,
          guild_id);

    Ok(respond::message(&message))
}

pub async fn edit_goal(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    // /edit-goal is an alias for /register-goal - same functionality, clearer intent
    register_goal(store, command).await
}

pub async fn deregister(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    // Extract context using helper functions
    let user_id = command.user.id.get();
    let guild_id = options::guild_id(command)?.get();

    info!("Deregister command executed by user {}", user_id);

    // Deactivate user (preserve data for potential re-registration)
    let mut existing_user = match store.get_user(guild_id, user_id).await? {
        Some(user) if user.is_active => user,
        _ => return Err(user_error("You're not currently registered for daily check-ins")),
    };

    let current_streak = existing_user.current_streak;
    existing_user.is_active = false;
    existing_user.updated_at = Utc::now();

    if let Err(e) = store.put_user(&existing_user).await {
        error!("Failed to save user data: {}", e);
        return Ok(respond::message("Failed to remove your registration. Please try again."));
    }

    info!("Successfully deactivated user {} in guild {}", user_id, guild_id);

    let message = format!("You have been removed from daily check-ins. Your streak was {} days. Use `/register-goal` to re-register later if you'd like.", current_streak);
    Ok(respond::message(&message))
}

/// How far `/stats` reads back through a busy thread, keeping the command well inside Discord's
/// 3-second deadline
const STATS_THREAD_PAGES: usize = 5;

/// The "Today's Check-in" text. Thread replies aren't credited until the next daily post, so a
/// reply in the thread is shown as pending rather than missing.
fn checkin_status(checked_in: bool, replied_in_thread: bool, deadline: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if checked_in {
        "✅ Complete".to_string()
    } else if replied_in_thread {
        format!("✅ Replied in the thread\nCounts toward the streak when the next daily post goes out (<t:{}:R>)", deadline.timestamp())
    } else if deadline > now {
        format!("⏳ Not yet complete\n**Streak expires:** <t:{}:R>", deadline.timestamp())
    } else {
        "❌ Missed (deadline passed)".to_string()
    }
}

pub async fn stats(
    ctx: &Ctx,
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    use serenity::model::application::CommandDataOptionValue;

    let guild_id = options::guild_id(command)?.get();

    // Check if a user parameter was provided, otherwise use the command user
    let (target_user_id, is_self) = command.data.options.iter()
        .find(|opt| opt.name == "user")
        .and_then(|opt| match &opt.value {
            CommandDataOptionValue::User(user_id) => Some((user_id.get(), *user_id == command.user.id)),
            _ => None,
        })
        .unwrap_or_else(|| (command.user.id.get(), true));

    info!("Stats command executed by user {} for user {}", command.user.id.get(), target_user_id);

    // Get user data
    let user = match store.get_user(guild_id, target_user_id).await? {
        Some(user) if user.is_active => user,
        _ => {
            let msg = if is_self {
                "You're not currently registered for daily check-ins. Use `/register-goal` to get started!"
            } else {
                "That user is not currently registered for daily check-ins."
            };
            return Ok(respond::message(msg));
        }
    };

    // Build the stats embed
    let title = if is_self {
        "📊 Your Stats"
    } else {
        "📊 User Stats"
    };

    let mut embed = CreateEmbed::new()
        .title(title)
        .color(0x00d4ff); // Light blue color

    // Add user mention if not self
    if !is_self {
        embed = embed.description(format!("<@{}>", target_user_id));
    }

    // Goal field
    embed = embed.field("🎯 Goal", &user.goal, false);

    // Streak fields
    embed = embed
        .field("🔥 Current Streak", format!("{} days", user.current_streak), true)
        .field("🏆 Longest Streak", format!("{} days", user.longest_streak), true);

    // Check-in status field
    let checkin_status = if let Some(daily_post) = store.get_post(guild_id).await? {
        let checked_in = user.last_checkin_date
            .is_some_and(|last_checkin| last_checkin >= daily_post.cycle_date);

        // Thread replies are only credited at the next daily post, so look for one now
        let replied_in_thread = !checked_in && user.thread_checkins && match thread_repliers(ctx.http(), &daily_post, STATS_THREAD_PAGES).await {
            Ok(repliers) => repliers.contains(&UserId::new(target_user_id)),
            Err(e) => {
                warn!("Couldn't read the daily thread for /stats in guild {}: {}", guild_id, e);
                false
            }
        };

        checkin_status(checked_in, replied_in_thread, daily_post.posted_at + Duration::hours(24), Utc::now())
    } else {
        "No daily post yet for today".to_string()
    };

    embed = embed.field("📅 Today's Check-in", checkin_status, false);

    info!("Successfully displayed stats for user {} in guild {}", target_user_id, guild_id);
    Ok(respond::embed(embed))
}

pub async fn thread_checkins(
    store: &Store,
    command: &CommandInteraction,
) -> Result<CreateInteractionResponse> {
    let user_id = command.user.id.get();
    let guild_id = options::guild_id(command)?.get();
    let enabled = options::required(options::boolean(command, "enabled"), "enabled")?;

    info!("Thread checkins command executed by user {} (enabled: {})", user_id, enabled);

    let mut user = match store.get_user(guild_id, user_id).await? {
        Some(user) if user.is_active => user,
        _ => return Err(user_error("You're not currently registered for daily check-ins. Use `/register-goal` to get started!")),
    };

    user.thread_checkins = enabled;
    user.updated_at = Utc::now();

    if let Err(e) = store.put_user(&user).await {
        error!("Failed to save user data: {}", e);
        return Ok(respond::ephemeral("Failed to save your setting. Please try again."));
    }

    let message = if enabled {
        "Your replies in the daily thread will now count as check-ins. The 🔥 **Check in** button still works too."
    } else {
        "Your replies in the daily thread will no longer count as check-ins. Use the 🔥 **Check in** button to keep your streak."
    };
    Ok(respond::ephemeral(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn checkin_status_text() {
        let deadline = utc("2026-11-30T02:00:00Z");
        let before = utc("2026-11-29T22:00:00Z");
        let after = utc("2026-11-30T02:05:00Z");

        assert_eq!(checkin_status(true, false, deadline, before), "✅ Complete");
        // A thread reply shows as counted-later, not as missing, even past the deadline: it was
        // made within the window and is credited when the next post goes out
        assert!(checkin_status(false, true, deadline, before).starts_with("✅ Replied in the thread"));
        assert!(checkin_status(false, true, deadline, after).starts_with("✅ Replied in the thread"));
        assert!(checkin_status(false, false, deadline, before).starts_with("⏳ Not yet complete"));
        assert_eq!(checkin_status(false, false, deadline, after), "❌ Missed (deadline passed)");
    }
}
