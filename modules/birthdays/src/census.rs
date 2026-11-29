//! Reading #census. A tick claims the scan lease and queues a job; the job reads up to 100 new
//! messages, asks Claude for the birthdays in them, and records how far it got. While more
//! messages remain the lease is released straight away, so the next tick continues the backlog;
//! otherwise it's left to expire, spacing scans `SCAN_INTERVAL` apart.

use crate::{
    confirm,
    data::{Birthday, Source},
    extract::{self, Post},
    store::Store,
};
use chrono::{Duration, Utc};
use ferris_core::{Ctx, Result};
use serenity::{
    builder::GetMessages,
    model::{
        channel::Message,
        id::{ChannelId, GuildId, MessageId},
    },
};
use std::collections::HashMap;
use tracing::{info, warn};

/// How often #census is checked for new posts
pub const SCAN_INTERVAL: Duration = Duration::minutes(5);
const PAGE_SIZE: u8 = 100;

/// SSM secret (under /ferris/modules/birthdays/) holding the Anthropic API key
pub const API_KEY_SECRET: &str = "anthropic-api-key";

pub fn display_name(message: &Message) -> String {
    message.author.global_name.clone().unwrap_or_else(|| message.author.name.clone())
}

pub async fn scan(ctx: &Ctx, store: &Store, guild_id: u64) -> Result<()> {
    let Some(config) = store.get_config(guild_id).await? else { return Ok(()) };
    let Some(channel_id) = config.census_channel_id else { return Ok(()) };

    // Oldest unread messages first. Discord's `after` takes a snowflake; 1 means "from the start".
    let after = MessageId::new(config.census_cursor.unwrap_or(1).max(1));
    let mut page = ChannelId::new(channel_id)
        .messages(ctx.http(), GetMessages::new().after(after).limit(PAGE_SIZE))
        .await?;
    page.sort_by_key(|m| m.id);
    let more_remain = page.len() == PAGE_SIZE as usize;

    let posts: Vec<&Message> = page.iter().filter(|m| !m.author.bot && !m.content.trim().is_empty()).collect();
    if posts.is_empty() && page.iter().any(|m| !m.author.bot && m.attachments.is_empty()) {
        // Text posts with no text: Discord hides message content from bots without the
        // Message Content intent
        warn!("#census messages in guild {} have no content; is the Message Content intent enabled?", guild_id);
    }

    let found = if posts.is_empty() {
        Vec::new()
    } else {
        let api_key = ctx.secret(API_KEY_SECRET).await?;
        let mut found = Vec::new();
        for batch in posts.chunks(extract::BATCH_SIZE) {
            let batch: Vec<Post> = batch.iter().map(|m| Post { message_id: m.id.get(), text: m.content.clone() }).collect();
            found.extend(extract::find_birthdays(&api_key, &batch).await?);
        }
        found
    };

    // Messages are in order, so a member's latest post wins
    let by_id: HashMap<u64, &Message> = posts.iter().map(|m| (m.id.get(), *m)).collect();
    let mut recorded = 0;
    let mut to_confirm: HashMap<u64, Birthday> = HashMap::new();
    for f in &found {
        let Some(message) = by_id.get(&f.message_id) else { continue };
        let birthday = Birthday {
            guild_id,
            user_id: message.author.id.get(),
            month: Some(f.month),
            day: Some(f.day),
            name: display_name(message),
            source: Source::Census,
            opted_out: false,
            census_message_id: Some(f.message_id),
            // Ambiguous: keep the other reading and ask, rather than guess
            alternative: f.ambiguous.then_some((f.day, f.month)),
            asked_at: None,
            updated_at: Utc::now(),
        };
        if store.put_census_birthday(&birthday).await? {
            recorded += 1;
            // A later, clear post replaces an earlier ambiguous one
            if birthday.alternative.is_some() {
                to_confirm.insert(birthday.user_id, birthday);
            } else {
                to_confirm.remove(&birthday.user_id);
            }
        }
    }

    if !to_confirm.is_empty() {
        let server_name = GuildId::new(guild_id).to_partial_guild(ctx.http()).await
            .map(|g| g.name).unwrap_or_else(|_| "the server".into());
        for birthday in to_confirm.values() {
            confirm::ask(ctx, store, birthday, &server_name).await?;
        }
    }
    info!(
        "Read {} #census messages in guild {}: {} birthdays found, {} recorded, {} to confirm",
        page.len(), guild_id, found.len(), recorded, to_confirm.len()
    );

    let cursor = page.last().map(|m| m.id.get());
    let next_scan_at = if more_remain { Utc::now() } else { Utc::now() + SCAN_INTERVAL };
    store.finish_scan(guild_id, cursor, next_scan_at).await
}
