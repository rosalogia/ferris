//! Confirming ambiguous #census dates. A date like 5/11 is stored unconfirmed (and used
//! nowhere); if the member is still in the server they're DMed once with a button for each
//! reading, plus "Neither".

use crate::{
    data::{Birthday, Source},
    store::Store,
};
use chrono::{NaiveDate, Utc};
use ferris_core::{respond, Ctx, Result};
use serenity::{
    builder::{CreateActionRow, CreateButton, CreateInteractionResponse, CreateInteractionResponseMessage, CreateMessage},
    model::{
        application::{ButtonStyle, ComponentInteraction},
        id::{GuildId, UserId},
    },
};
use tracing::{info, warn};

const PREFIX: &str = "confirm";

fn label(month: u32, day: u32) -> String {
    NaiveDate::from_ymd_opt(2000, month, day).map_or_else(|| format!("{month}/{day}"), |d| d.format("%B %-d").to_string())
}

/// DM the member to pick between the two readings, if they're still in the server. Records
/// that they were asked, so it happens once.
pub async fn ask(ctx: &Ctx, store: &Store, birthday: &Birthday, server_name: &str) -> Result<()> {
    let Some(readings) = birthday.unconfirmed() else { return Ok(()) };
    if birthday.asked_at.is_some() {
        return Ok(());
    }
    if !ctx.is_member(birthday.guild_id, birthday.user_id).await? {
        info!("Not asking {} to confirm a birthday in guild {}: not a member", birthday.user_id, birthday.guild_id);
        return Ok(());
    }

    let guild = birthday.guild_id;
    let mut buttons: Vec<CreateButton> = readings
        .iter()
        .map(|&(m, d)| CreateButton::new(ctx.custom_id(&format!("{PREFIX}:{guild}:{m}:{d}"))).label(label(m, d)).style(ButtonStyle::Primary))
        .collect();
    buttons.push(CreateButton::new(ctx.custom_id(&format!("{PREFIX}:{guild}:none"))).label("Neither").style(ButtonStyle::Secondary));

    let message = CreateMessage::new()
        .content(format!(
            "Hi! In **{server_name}**'s census channel, your birthday could be read two ways. Which \
             is it? It's only used for birthday reminders and wishes in the server, and only the \
             month and day are kept."
        ))
        .components(vec![CreateActionRow::Buttons(buttons)]);

    let sent = async {
        let dm = UserId::new(birthday.user_id).create_dm_channel(ctx.http()).await?;
        dm.id.send_message(ctx.http(), message).await
    }.await;
    if let Err(e) = sent {
        // Usually DMs from server members turned off; they can still use /birthday set
        warn!("Couldn't ask {} to confirm their birthday in guild {}: {}", birthday.user_id, guild, e);
    }

    // Recorded even if the DM failed, so nobody is asked repeatedly
    let mut asked = birthday.clone();
    asked.asked_at = Some(Utc::now());
    store.put_census_birthday(&asked).await?;
    Ok(())
}

/// A press of one of the DM's buttons: `id` is `confirm:<guild>:<month>:<day>` or
/// `confirm:<guild>:none`. Returns None if `id` isn't one of these.
pub async fn handle(store: &Store, component: &ComponentInteraction, id: &str) -> Result<Option<CreateInteractionResponse>> {
    let parts: Vec<&str> = id.split(':').collect();
    let (guild_id, choice) = match parts.as_slice() {
        [PREFIX, guild, "none"] => (guild.parse::<u64>()?, None),
        [PREFIX, guild, month, day] => (guild.parse::<u64>()?, Some((month.parse::<u32>()?, day.parse::<u32>()?))),
        _ => return Ok(None),
    };
    let user_id = component.user.id.get();

    // Only an answer to a question that's still open counts
    let Some(existing) = store.get_birthday(guild_id, user_id).await? else {
        return Ok(Some(respond::ephemeral("This question has expired.")));
    };
    let Some(readings) = existing.unconfirmed() else {
        return Ok(Some(update("You've already answered this. Use `/birthday set` in the server to change it.")));
    };
    if let Some(choice) = choice {
        if !readings.contains(&choice) {
            return Ok(Some(respond::ephemeral("That isn't one of the options.")));
        }
    }

    // The member's own answer: saved as theirs, so #census never overrides it
    store.put_birthday(&Birthday {
        month: choice.map(|c| c.0),
        day: choice.map(|c| c.1),
        source: Source::Command,
        alternative: None,
        updated_at: Utc::now(),
        ..existing
    }).await?;

    let server = GuildId::new(guild_id);
    info!("Member {} answered their birthday question in guild {}", user_id, server);
    Ok(Some(update(&match choice {
        Some((m, d)) => format!("🎂 Thanks! Your birthday is saved as **{}**. You can change it any time with `/birthday set` in the server.", label(m, d)),
        None => "No problem, nothing is saved. You can set your birthday any time with `/birthday set` in the server.".to_string(),
    })))
}

/// Replace the question (and its buttons) with `content`
fn update(content: &str) -> CreateInteractionResponse {
    CreateInteractionResponse::UpdateMessage(CreateInteractionResponseMessage::new().content(content).components(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(5, 11), "May 11");
        assert_eq!(label(11, 5), "November 5");
        assert_eq!(label(2, 29), "February 29");
    }
}
