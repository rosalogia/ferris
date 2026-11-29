//! /birthday list: an embed of one month's birthdays, with buttons to move between months and a
//! page of members whose birthday isn't known. Only current members are shown; the member list
//! needs the Server Members intent.

use crate::{data::Birthday, dates};
use chrono::NaiveDate;
use ferris_core::{user_error, Ctx, Result};
use serenity::{
    builder::{CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter},
    model::{application::ButtonStyle, guild::Member, id::{GuildId, UserId}},
};
use std::collections::HashMap;

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];

/// Mentions per page of the "missing" list, well inside an embed's 4096 characters
const MISSING_PER_PAGE: usize = 60;

/// Which page of /birthday list is shown
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Birthdays in a month (1-12)
    Month(u32),
    /// Members without a known birthday, by page (from 0)
    Missing(usize),
}

impl View {
    /// The part of a button's custom ID after `list:`
    fn id(self) -> String {
        match self {
            View::Month(month) => format!("list:month:{month}"),
            View::Missing(page) => format!("list:missing:{page}"),
        }
    }

    /// Parse a component ID (without the module prefix); None if it isn't a list button
    pub fn parse(id: &str) -> Option<View> {
        match id.split(':').collect::<Vec<_>>().as_slice() {
            ["list", "month", m] => m.parse().ok().filter(|m| (1..=12).contains(m)).map(View::Month),
            ["list", "missing", p] => p.parse().ok().map(View::Missing),
            _ => None,
        }
    }
}

/// Current non-bot members, by user ID
pub async fn members(ctx: &Ctx, guild_id: u64) -> Result<HashMap<u64, Member>> {
    let guild = GuildId::new(guild_id);
    let mut members = HashMap::new();
    let mut after: Option<UserId> = None;
    loop {
        let page = guild.members(ctx.http(), Some(1000), after).await.map_err(|e| {
            tracing::warn!("Couldn't list members of guild {}: {}", guild_id, e);
            user_error("I can't see the member list. A maintainer needs to turn on the Server Members intent for the bot.")
        })?;
        let full = page.len() == 1000;
        after = page.last().map(|m| m.user.id);
        members.extend(page.into_iter().filter(|m| !m.user.bot).map(|m| (m.user.id.get(), m)));
        if !full {
            return Ok(members);
        }
    }
}

fn display_name(member: &Member) -> String {
    member.nick.clone()
        .or_else(|| member.user.global_name.clone())
        .unwrap_or_else(|| member.user.name.clone())
}

/// Lines for one month's birthdays, in day order, members only
pub fn month_lines(birthdays: &[Birthday], members: &HashMap<u64, Member>, month: u32, today: NaiveDate) -> Vec<String> {
    let mut entries: Vec<(u32, u64)> = birthdays
        .iter()
        .filter(|b| members.contains_key(&b.user_id))
        .filter_map(|b| b.date().filter(|(m, _)| *m == month).map(|(_, d)| (d, b.user_id)))
        .collect();
    entries.sort();

    entries
        .into_iter()
        .map(|(day, user)| {
            let is_today = dates::is_on(month, day, today);
            format!("`{day:>2}` <@{user}>{}", if is_today { " 🎉 today" } else { "" })
        })
        .collect()
}

/// Members without a usable birthday, sorted by name. Members who removed theirs with
/// /birthday remove chose not to share, so they aren't listed.
pub fn missing(birthdays: &[Birthday], members: &HashMap<u64, Member>) -> Vec<(String, u64)> {
    let by_user: HashMap<u64, &Birthday> = birthdays.iter().map(|b| (b.user_id, b)).collect();
    let mut list: Vec<(String, u64)> = members
        .iter()
        .filter(|(id, _)| match by_user.get(id) {
            None => true,
            Some(b) => b.date().is_none() && !b.opted_out,
        })
        .map(|(id, m)| (display_name(m).to_lowercase(), *id))
        .collect();
    list.sort();
    list
}

/// The embed and buttons for `view`. `custom_id` turns a view ID into a full custom ID
/// (`ctx.custom_id`), so presses route back to this module.
pub fn render(
    view: View,
    birthdays: &[Birthday],
    members: &HashMap<u64, Member>,
    today: NaiveDate,
    custom_id: &dyn Fn(&str) -> String,
) -> (CreateEmbed, Vec<CreateActionRow>) {
    let button = |view: View, label: &str, disabled: bool| {
        CreateButton::new(custom_id(&view.id())).label(label).style(ButtonStyle::Primary).disabled(disabled)
    };
    let missing = missing(birthdays, members);
    let missing_pages = missing.len().div_ceil(MISSING_PER_PAGE).max(1);

    match view {
        View::Month(month) => {
            let lines = month_lines(birthdays, members, month, today);
            let embed = CreateEmbed::new()
                .title(format!("🎂 Birthdays in {}", MONTHS[(month - 1) as usize]))
                .description(if lines.is_empty() { "No birthdays this month.".to_string() } else { lines.join("\n") })
                .color(0xff7aa2)
                .footer(CreateEmbedFooter::new(format!(
                    "{} members haven't shared a birthday · /birthday set to add yours",
                    missing.len()
                )));

            let prev = if month == 1 { 12 } else { month - 1 };
            let next = if month == 12 { 1 } else { month + 1 };
            let buttons = vec![
                button(View::Month(prev), &format!("◀ {}", MONTHS[(prev - 1) as usize]), false),
                button(View::Month(next), &format!("{} ▶", MONTHS[(next - 1) as usize]), false),
                button(View::Missing(0), "Missing birthdays", false).style(ButtonStyle::Secondary),
            ];
            (embed, vec![CreateActionRow::Buttons(buttons)])
        }
        View::Missing(page) => {
            let page = page.min(missing_pages - 1);
            let lines: Vec<String> = missing
                .iter()
                .skip(page * MISSING_PER_PAGE)
                .take(MISSING_PER_PAGE)
                .map(|(_, user)| format!("<@{user}>"))
                .collect();
            let embed = CreateEmbed::new()
                .title("🎂 Birthdays we don't know yet")
                .description(if lines.is_empty() {
                    "Everyone's birthday is known! 🎉".to_string()
                } else {
                    format!("{}\n\nUse `/birthday set` to add yours.", lines.join(" "))
                })
                .color(0x9aa0a6)
                .footer(CreateEmbedFooter::new(format!("{} members · page {} of {}", missing.len(), page + 1, missing_pages)));

            let current = today.format("%-m").to_string().parse().unwrap_or(1);
            let mut buttons = vec![button(View::Month(current), "◀ Back to birthdays", false)];
            if missing_pages > 1 {
                buttons.push(button(View::Missing(page.saturating_sub(1)), "Previous page", page == 0));
                buttons.push(button(View::Missing(page + 1), "Next page", page + 1 >= missing_pages));
            }
            (embed, vec![CreateActionRow::Buttons(buttons)])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Source;
    use chrono::Utc;

    fn member(id: u64, name: &str) -> (u64, Member) {
        let member: Member = serde_json::from_value(serde_json::json!({
            "guild_id": "1", "roles": [], "joined_at": "2026-01-01T00:00:00Z", "deaf": false, "mute": false,
            "flags": 0,
            "user": {"id": id.to_string(), "username": name, "discriminator": "0", "avatar": null},
        })).unwrap();
        (id, member)
    }

    fn birthday(user_id: u64, month: u32, day: u32) -> Birthday {
        Birthday {
            guild_id: 1, user_id, month: Some(month), day: Some(day), name: String::new(),
            source: Source::Census, opted_out: false, census_message_id: None, alternative: None,
            asked_at: None, updated_at: Utc::now(),
        }
    }

    #[test]
    fn view_ids_round_trip() {
        for view in [View::Month(1), View::Month(12), View::Missing(0), View::Missing(3)] {
            assert_eq!(View::parse(&view.id()), Some(view));
        }
        assert_eq!(View::parse("list:month:13"), None);
        assert_eq!(View::parse("confirm:1:5:11"), None);
    }

    #[test]
    fn month_lists_members_in_day_order() {
        let members: HashMap<u64, Member> = [member(1, "a"), member(2, "b"), member(3, "c")].into_iter().collect();
        let birthdays = vec![birthday(1, 12, 20), birthday(2, 12, 3), birthday(3, 11, 1), birthday(9, 12, 1)];
        let today: NaiveDate = "2026-12-20".parse().unwrap();
        let (_, rows) = render(View::Month(12), &birthdays, &members, today, &|id| format!("birthdays:{id}"));
        let json = serde_json::to_value(&rows).unwrap();
        assert_eq!(json[0]["components"][0]["custom_id"], "birthdays:list:month:11");
        assert_eq!(json[0]["components"][2]["custom_id"], "birthdays:list:missing:0");
        // User 9 left the server; user 3 is in November
        assert_eq!(month_lines(&birthdays, &members, 12, today), vec![
            "` 3` <@2>".to_string(),
            "`20` <@1> 🎉 today".to_string(),
        ]);
    }

    #[test]
    fn missing_excludes_known_and_opted_out() {
        let members: HashMap<u64, Member> =
            [member(1, "zed"), member(2, "amy"), member(3, "opted"), member(4, "unsure"), member(5, "bob")].into_iter().collect();
        let mut opted_out = birthday(3, 1, 1);
        opted_out.opted_out = true;
        let mut unconfirmed = birthday(4, 5, 11);
        unconfirmed.alternative = Some((11, 5));
        let birthdays = vec![birthday(5, 1, 1), opted_out, unconfirmed];

        let ids: Vec<u64> = missing(&birthdays, &members).into_iter().map(|(_, id)| id).collect();
        // Sorted by name: amy, unsure, zed
        assert_eq!(ids, vec![2, 4, 1]);
    }
}
