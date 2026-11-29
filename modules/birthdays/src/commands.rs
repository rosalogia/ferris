//! /birthday and its subcommands

use crate::{
    view::{self, View},
    census::API_KEY_SECRET,
    daily::local_now,
    data::{Birthday, Reminders, Source},
    dates,
    store::{Setup, Store},
    Job,
};
use chrono::{Datelike, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use ferris_core::{options::{self, Opts}, respond, user_error, Ctx, Result};
use serenity::{
    builder::{CreateActionRow, CreateCommand, CreateCommandOption, CreateEmbed, CreateInteractionResponse, CreateInteractionResponseMessage},
    model::{
        application::{CommandInteraction, CommandOptionType},
        channel::ChannelType,
        id::UserId,
    },
};

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];

/// How far ahead /birthday upcoming looks
const UPCOMING_DAYS: i64 = 30;

pub fn command() -> CreateCommand {
    let sub = |name: &str, description: &str| CreateCommandOption::new(CommandOptionType::SubCommand, name, description);

    let mut month = CreateCommandOption::new(CommandOptionType::Integer, "month", "Month").required(true);
    for (i, name) in MONTHS.iter().enumerate() {
        month = month.add_int_choice(*name, i as i32 + 1);
    }

    CreateCommand::new("birthday")
        .description("Birthdays: reminders, a calendar to import, and birthday wishes")
        .add_option(sub("set", "Set your birthday (this overrides what was read from #census)")
            .add_sub_option(month)
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Integer, "day", "Day of the month")
                .required(true).min_int_value(1).max_int_value(31))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::User, "user", "Admins: set someone else's birthday")))
        .add_option(sub("remove", "Forget your birthday, and don't read it from #census again"))
        .add_option(sub("show", "Show someone's birthday")
            .add_sub_option(CreateCommandOption::new(CommandOptionType::User, "user", "Whose birthday (defaults to yours)")))
        .add_option(sub("list", "Browse everyone's birthdays by month"))
        .add_option(sub("upcoming", "Birthdays in the next 30 days"))
        .add_option(sub("calendar", "Get a calendar file with everyone's birthdays, to import into your calendar app"))
        .add_option(sub("reminders", "Choose when to get a DM before someone's birthday")
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Boolean, "month", "A month before"))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Boolean, "week", "A week before"))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Boolean, "day", "The day before")))
        .add_option(sub("setup", "Configure birthdays for this server (Admin only)")
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Channel, "census-channel", "Channel to read birthdays from")
                .channel_types(vec![ChannelType::Text]))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Channel, "announce-channel", "Channel for happy-birthday posts")
                .channel_types(vec![ChannelType::Text]))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::String, "time", "Local time for posts and reminders, HH:MM (default 09:00)"))
            .add_sub_option(CreateCommandOption::new(CommandOptionType::String, "timezone", "Server timezone, e.g. America/New_York (default UTC)")))
}

fn format_date(month: u32, day: u32) -> String {
    format!("{} {}", MONTHS[(month - 1) as usize], day)
}

/// The member's name as shown in this server
fn own_name(command: &CommandInteraction) -> String {
    command.member.as_ref().and_then(|m| m.nick.clone())
        .or_else(|| command.user.global_name.clone())
        .unwrap_or_else(|| command.user.name.clone())
}

/// The name of a user picked in a command option, as shown in this server
fn resolved_name(command: &CommandInteraction, user: UserId) -> String {
    let resolved = &command.data.resolved;
    resolved.members.get(&user).and_then(|m| m.nick.clone())
        .or_else(|| resolved.users.get(&user).map(|u| u.global_name.clone().unwrap_or_else(|| u.name.clone())))
        .unwrap_or_else(|| user.to_string())
}

pub async fn handle(ctx: &Ctx, store: &Store, command: &CommandInteraction) -> Result<CreateInteractionResponse> {
    let guild_id = options::guild_id(command)?.get();
    let Some((name, opts)) = options::subcommand(command) else {
        return Ok(respond::ephemeral("Unknown subcommand."));
    };
    match name {
        "set" => set(store, command, guild_id, opts).await,
        "remove" => remove(store, command, guild_id).await,
        "show" => show(store, command, guild_id, opts).await,
        "list" => list(ctx, store, guild_id).await,
        "upcoming" => upcoming(ctx, store, guild_id).await,
        "calendar" => ctx.defer(command, Job::Calendar { guild_id }, true).await,
        "reminders" => reminders(store, command, guild_id, opts).await,
        "setup" => setup(ctx, store, command, guild_id, opts).await,
        _ => Ok(respond::ephemeral("Unknown subcommand.")),
    }
}

async fn set(store: &Store, command: &CommandInteraction, guild_id: u64, opts: Opts<'_>) -> Result<CreateInteractionResponse> {
    let month = options::required(options::integer(opts, "month"), "month")?;
    let day = options::required(options::integer(opts, "day"), "day")?;
    let (Ok(month), Ok(day)) = (u32::try_from(month), u32::try_from(day)) else {
        return Err(user_error("That isn't a valid date."));
    };
    if !dates::is_valid(month, day) {
        return Err(user_error(format!("{} doesn't have a day {day}.", MONTHS[(month.clamp(1, 12) - 1) as usize])));
    }

    // Admins can set someone else's, e.g. to fix a misread #census post
    let target = options::user(opts, "user")?.filter(|&u| u != command.user.id);
    if target.is_some() && !options::is_admin(command) {
        return Err(user_error("Only admins can set someone else's birthday."));
    }
    let (user_id, name) = match target {
        Some(user) => (user, resolved_name(command, user)),
        None => (command.user.id, own_name(command)),
    };

    store.put_birthday(&Birthday {
        guild_id,
        user_id: user_id.get(),
        month: Some(month),
        day: Some(day),
        name,
        source: Source::Command,
        opted_out: false,
        census_message_id: None,
        alternative: None,
        asked_at: None,
        updated_at: Utc::now(),
    }).await?;
    Ok(respond::ephemeral(match target {
        Some(user) => format!("🎂 <@{user}>'s birthday is set to **{}**.", format_date(month, day)),
        None => format!("🎂 Your birthday is set to **{}**.", format_date(month, day)),
    }))
}

async fn remove(store: &Store, command: &CommandInteraction, guild_id: u64) -> Result<CreateInteractionResponse> {
    store.put_birthday(&Birthday {
        guild_id,
        user_id: command.user.id.get(),
        month: None,
        day: None,
        name: own_name(command),
        source: Source::Command,
        opted_out: true,
        census_message_id: None,
        alternative: None,
        asked_at: None,
        updated_at: Utc::now(),
    }).await?;
    Ok(respond::ephemeral(
        "Your birthday has been removed. It won't be read from #census again, and you won't get \
         birthday wishes or appear in reminders or the calendar. Use `/birthday set` to add it back.",
    ))
}

async fn show(store: &Store, command: &CommandInteraction, guild_id: u64, opts: Opts<'_>) -> Result<CreateInteractionResponse> {
    let target = options::user(opts, "user")?.unwrap_or(command.user.id);
    let is_self = target == command.user.id;
    let date = store.get_birthday(guild_id, target.get()).await?.and_then(|b| b.date());

    Ok(respond::ephemeral(match (date, is_self) {
        (Some((m, d)), true) => format!("Your birthday is **{}**.", format_date(m, d)),
        (Some((m, d)), false) => format!("<@{target}>'s birthday is **{}**.", format_date(m, d)),
        (None, true) => "I don't know your birthday. Set it with `/birthday set`.".to_string(),
        (None, false) => format!("I don't know <@{target}>'s birthday."),
    }))
}

/// Birthdays within `days` of `today`, soonest first, as (date, name, user)
pub fn upcoming_list(birthdays: &[Birthday], today: NaiveDate, days: i64) -> Vec<(NaiveDate, String, u64)> {
    let mut list: Vec<_> = birthdays
        .iter()
        .filter_map(|b| {
            let (m, d) = b.date()?;
            let next = dates::next_on_or_after(m, d, today)?;
            ((next - today).num_days() <= days).then(|| (next, b.name.clone(), b.user_id))
        })
        .collect();
    list.sort();
    list
}

/// The server's local date
async fn today(store: &Store, guild_id: u64) -> Result<NaiveDate> {
    Ok(match store.get_config(guild_id).await? {
        Some(config) => local_now(&config, Utc::now())?.0,
        None => Utc::now().date_naive(),
    })
}

/// The /birthday list embed and buttons for `view`
pub async fn list_view(ctx: &Ctx, store: &Store, guild_id: u64, view: Option<View>) -> Result<(CreateEmbed, Vec<CreateActionRow>)> {
    let today = today(store, guild_id).await?;
    let members = view::members(ctx, guild_id).await?;
    let birthdays = store.list_birthdays(guild_id).await?;
    let view = view.unwrap_or(View::Month(today.month()));
    Ok(view::render(view, &birthdays, &members, today, &|id| ctx.custom_id(id)))
}

async fn list(ctx: &Ctx, store: &Store, guild_id: u64) -> Result<CreateInteractionResponse> {
    let (embed, components) = list_view(ctx, store, guild_id, None).await?;
    Ok(CreateInteractionResponse::Message(
        CreateInteractionResponseMessage::new().ephemeral(true).embed(embed).components(components),
    ))
}

/// /birthday upcoming checks membership one by one within Discord's 3-second deadline, so it
/// lists at most this many
const UPCOMING_MAX: usize = 15;

async fn upcoming(ctx: &Ctx, store: &Store, guild_id: u64) -> Result<CreateInteractionResponse> {
    let today = match store.get_config(guild_id).await? {
        Some(config) => local_now(&config, Utc::now())?.0,
        None => Utc::now().date_naive(),
    };
    let mut list = Vec::new();
    for entry in upcoming_list(&store.list_birthdays(guild_id).await?, today, UPCOMING_DAYS) {
        if list.len() == UPCOMING_MAX {
            break;
        }
        // People who left aren't listed
        if ctx.is_member(guild_id, entry.2).await? {
            list.push(entry);
        }
    }
    if list.is_empty() {
        return Ok(respond::ephemeral(format!("No birthdays in the next {UPCOMING_DAYS} days.")));
    }

    let lines: Vec<String> = list
        .iter()
        .map(|(date, _, user)| {
            let when = match (*date - today).num_days() {
                0 => "today 🎉".to_string(),
                1 => "tomorrow".to_string(),
                n => format!("in {n} days"),
            };
            format!("• <@{user}>: {} ({when})", date.format("%B %-d"))
        })
        .collect();
    Ok(respond::ephemeral(format!("🎂 **Birthdays in the next {UPCOMING_DAYS} days**\n{}", lines.join("\n"))))
}

async fn reminders(store: &Store, command: &CommandInteraction, guild_id: u64, opts: Opts<'_>) -> Result<CreateInteractionResponse> {
    let user_id = command.user.id.get();
    let current = store.get_reminders(guild_id, user_id).await?;
    let (month, week, day) = (options::boolean(opts, "month")?, options::boolean(opts, "week")?, options::boolean(opts, "day")?);

    let mut reminders = current.unwrap_or(Reminders { guild_id, user_id, month: false, week: false, day: false, updated_at: Utc::now() });
    let changed = month.is_some() || week.is_some() || day.is_some();
    if changed {
        reminders.month = month.unwrap_or(reminders.month);
        reminders.week = week.unwrap_or(reminders.week);
        reminders.day = day.unwrap_or(reminders.day);
        reminders.updated_at = Utc::now();
        store.put_reminders(&reminders).await?;
    }

    let chosen: Vec<&str> = [(reminders.month, "a month"), (reminders.week, "a week"), (reminders.day, "a day")]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect();
    let summary = if chosen.is_empty() {
        "You won't get birthday reminders.".to_string()
    } else {
        format!(
            "You'll get a DM {} before each birthday.\nMake sure DMs from server members are allowed, \
             or the reminders can't reach you.",
            chosen.join(", ")
        )
    };
    Ok(respond::ephemeral(if changed { format!("✅ {summary}") } else {
        format!("{summary}\nChange this with the `month`, `week` and `day` options.")
    }))
}

async fn setup(ctx: &Ctx, store: &Store, command: &CommandInteraction, guild_id: u64, opts: Opts<'_>) -> Result<CreateInteractionResponse> {
    if !options::is_admin(command) {
        return Ok(respond::ephemeral("This command requires administrator permissions."));
    }

    let timezone = options::string(opts, "timezone")?;
    if let Some(tz) = &timezone {
        tz.parse::<Tz>().map_err(|_| user_error("Invalid timezone. Use a name like `America/New_York`, `Europe/London` or `UTC`."))?;
    }
    let daily_time = options::string(opts, "time")?;
    if let Some(time) = &daily_time {
        NaiveTime::parse_from_str(time, "%H:%M").map_err(|_| user_error("Invalid time. Use HH:MM, like `09:00`."))?;
    }
    let census = options::channel(opts, "census-channel")?;
    let announce = options::channel(opts, "announce-channel")?;

    store.save_setup(guild_id, &Setup {
        timezone,
        daily_time,
        census_channel_id: census.map(|c| c.get()),
        announce_channel_id: announce.map(|c| c.get()),
    }).await?;
    let config = store.get_config(guild_id).await?.ok_or("Config missing after setup")?;

    let channel = |id: Option<u64>| id.map_or("not set".to_string(), |id| format!("<#{id}>"));
    let mut message = format!(
        "✅ **Birthday settings**\n• Census channel: {}\n• Happy-birthday posts: {}\n• Posts and reminders at **{}** ({})",
        channel(config.census_channel_id), channel(config.announce_channel_id), config.daily_time, config.timezone,
    );
    if config.census_channel_id.is_some() && ctx.secret(API_KEY_SECRET).await.is_err() {
        message.push_str("\n\n⚠️ The Anthropic API key isn't set, so #census can't be read yet. A maintainer needs to store it in SSM at `/ferris/modules/birthdays/anthropic-api-key`.");
    }
    Ok(respond::ephemeral(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn birthday(user_id: u64, month: u32, day: u32) -> Birthday {
        Birthday {
            guild_id: 1, user_id, month: Some(month), day: Some(day), name: format!("u{user_id}"),
            source: Source::Census, opted_out: false, census_message_id: None, alternative: None, asked_at: None,
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn upcoming_is_sorted_and_wraps_the_year() {
        let today: NaiveDate = "2026-12-20".parse().unwrap();
        let list = upcoming_list(&[birthday(1, 1, 5), birthday(2, 12, 20), birthday(3, 6, 1), birthday(4, 12, 31)], today, 30);
        let users: Vec<u64> = list.iter().map(|(_, _, u)| *u).collect();
        assert_eq!(users, vec![2, 4, 1], "today, Dec 31, then Jan 5; June is too far");
    }

    #[test]
    fn command_definition_is_valid() {
        let json = serde_json::to_value(command()).unwrap();
        assert_eq!(json["name"], "birthday");
        assert_eq!(json["options"].as_array().unwrap().len(), 8);
    }
}
