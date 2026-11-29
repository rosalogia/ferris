//! Each day at the server's configured time: happy-birthday posts, then reminder DMs

use crate::{
    data::{Birthday, GuildConfig},
    dates::{self, Lead},
    store::Store,
};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use ferris_core::{Ctx, Result};
use serenity::{
    builder::{CreateAllowedMentions, CreateMessage},
    model::id::{ChannelId, GuildId, UserId},
};
use tracing::{info, warn};

/// The server's local date and time
pub fn local_now(config: &GuildConfig, now: DateTime<Utc>) -> Result<(NaiveDate, NaiveTime)> {
    let tz: Tz = config.timezone.parse().map_err(|_| format!("Invalid timezone {:?}", config.timezone))?;
    let local = now.with_timezone(&tz);
    Ok((local.date_naive(), local.time()))
}

/// The local date whose birthday posts and reminders should go out now, if any: once the
/// configured time has passed, for a date not yet done. After downtime, the day's run happens
/// late rather than not at all.
pub fn due(config: &GuildConfig, now: DateTime<Utc>) -> Result<Option<NaiveDate>> {
    let (today, time) = local_now(config, now)?;
    let send_at = NaiveTime::parse_from_str(&config.daily_time, "%H:%M")?;
    let not_done = config.last_daily_date.is_none_or(|last| last < today);
    Ok((time >= send_at && not_done).then_some(today))
}

fn mention_list(ids: &[UserId]) -> String {
    let mentions: Vec<String> = ids.iter().map(|id| format!("<@{id}>")).collect();
    match mentions.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Reminder lines for one subscriber on `today`
pub fn reminder_lines(birthdays: &[Birthday], subscriber: u64, leads: &[Lead], today: NaiveDate) -> Vec<String> {
    let mut lines = Vec::new();
    for b in birthdays.iter().filter(|b| b.user_id != subscriber) {
        let Some((month, day)) = b.date() else { continue };
        for &lead in leads {
            if let Some(date) = dates::reminder_due(month, day, lead, today) {
                lines.push(format!("• **{}**'s birthday is {} ({})", b.name, lead.describe(), date.format("%B %-d")));
            }
        }
    }
    lines
}

pub async fn run(ctx: &Ctx, store: &Store, guild_id: u64, date: NaiveDate) -> Result<()> {
    let Some(config) = store.get_config(guild_id).await? else { return Ok(()) };
    let guild = GuildId::new(guild_id);
    let birthdays = store.list_birthdays(guild_id).await?;

    // Happy-birthday post, for members still in the server
    if let Some(channel) = config.announce_channel_id {
        let mut celebrating = Vec::new();
        for b in &birthdays {
            if b.date().is_some_and(|(m, d)| dates::is_on(m, d, date)) {
                let user = UserId::new(b.user_id);
                match guild.member(ctx.http(), user).await {
                    Ok(_) => celebrating.push(user),
                    Err(_) => info!("Skipping birthday of {} in guild {}: not a member", user, guild_id),
                }
            }
        }
        if !celebrating.is_empty() {
            let message = CreateMessage::new()
                .content(format!("🎂 Happy birthday, {}! 🎉", mention_list(&celebrating)))
                .allowed_mentions(CreateAllowedMentions::new().users(celebrating.clone()));
            ChannelId::new(channel).send_message(ctx.http(), message).await?;
            info!("Wished {} members happy birthday in guild {}", celebrating.len(), guild_id);
        }
    }

    // Reminder DMs, one per subscriber with anything due
    let server_name = guild.to_partial_guild(ctx.http()).await.map(|g| g.name).unwrap_or_else(|_| "the server".into());
    let mut sent = 0;
    for sub in store.list_reminders(guild_id).await?.into_iter().filter(|r| r.any()) {
        let leads: Vec<Lead> = Lead::ALL
            .into_iter()
            .filter(|lead| match lead { Lead::Month => sub.month, Lead::Week => sub.week, Lead::Day => sub.day })
            .collect();
        let lines = reminder_lines(&birthdays, sub.user_id, &leads, date);
        if lines.is_empty() {
            continue;
        }

        let mut content = format!("🎂 Upcoming birthdays in **{server_name}**:\n{}", lines.join("\n"));
        if content.chars().count() > 1900 {
            content = content.chars().take(1900).collect::<String>() + "\n…";
        }
        let result = async {
            let dm = UserId::new(sub.user_id).create_dm_channel(ctx.http()).await?;
            dm.id.send_message(ctx.http(), CreateMessage::new().content(content)).await
        }.await;
        match result {
            Ok(_) => sent += 1,
            // Usually DMs from server members turned off; nothing to retry
            Err(e) => warn!("Couldn't DM birthday reminders to {} in guild {}: {}", sub.user_id, guild_id, e),
        }
    }
    info!("Sent {} reminder DMs for {} in guild {}", sent, date, guild_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Source;

    fn config(tz: &str, time: &str, last: Option<&str>) -> GuildConfig {
        GuildConfig {
            guild_id: 1,
            timezone: tz.into(),
            daily_time: time.into(),
            census_channel_id: None,
            announce_channel_id: None,
            census_cursor: None,
            scan_lease_until: None,
            last_daily_date: last.map(|d| d.parse().unwrap()),
        }
    }

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn due_after_the_local_time_once_a_day() {
        // 09:00 New York (EST) is 14:00 UTC
        let c = config("America/New_York", "09:00", None);
        assert_eq!(due(&c, utc("2026-12-01T13:59:00Z")).unwrap(), None);
        assert_eq!(due(&c, utc("2026-12-01T14:00:00Z")).unwrap(), Some("2026-12-01".parse().unwrap()));
        // Late is fine (catching up after downtime)
        assert_eq!(due(&c, utc("2026-12-01T23:00:00Z")).unwrap(), Some("2026-12-01".parse().unwrap()));
        // Already done today
        let c = config("America/New_York", "09:00", Some("2026-12-01"));
        assert_eq!(due(&c, utc("2026-12-01T20:00:00Z")).unwrap(), None);
        // 03:00 UTC on Dec 2 is still Dec 1 in New York
        assert_eq!(due(&c, utc("2026-12-02T03:00:00Z")).unwrap(), None);
    }

    fn birthday(user_id: u64, name: &str, month: u32, day: u32) -> Birthday {
        Birthday {
            guild_id: 1, user_id, month: Some(month), day: Some(day), name: name.into(),
            source: Source::Census, opted_out: false, census_message_id: None, updated_at: Utc::now(),
        }
    }

    #[test]
    fn reminder_lines_for_a_subscriber() {
        let mut opted_out = birthday(4, "gone", 12, 8);
        opted_out.opted_out = true;
        let birthdays = vec![
            birthday(1, "self", 12, 8),
            birthday(2, "ana", 12, 8),
            birthday(3, "bo", 12, 2),
            opted_out,
        ];
        let today = "2026-12-01".parse().unwrap();

        let lines = reminder_lines(&birthdays, 1, &[Lead::Week, Lead::Day], today);
        assert_eq!(lines, vec![
            "• **ana**'s birthday is in a week (December 8)".to_string(),
            "• **bo**'s birthday is tomorrow (December 2)".to_string(),
        ]);
        // Only the leads they asked for
        assert_eq!(reminder_lines(&birthdays, 1, &[Lead::Month], today), Vec::<String>::new());
    }

    #[test]
    fn mentions_read_naturally() {
        let ids = |n: &[u64]| n.iter().map(|&i| UserId::new(i)).collect::<Vec<_>>();
        assert_eq!(mention_list(&ids(&[1])), "<@1>");
        assert_eq!(mention_list(&ids(&[1, 2])), "<@1> and <@2>");
        assert_eq!(mention_list(&ids(&[1, 2, 3])), "<@1>, <@2> and <@3>");
    }
}
