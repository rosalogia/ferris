//! Run birthday extraction on recent #census posts and print what it finds, without saving
//! anything. For checking accuracy before /birthday setup, or after changing the prompt.
//!
//!     DISCORD_TOKEN=... ANTHROPIC_API_KEY=... cargo run --bin census-preview -- <channel id> [count]
//!
//! Prints one line per post: author, the date found ("-" for none; "05-11|11-05?" when it could be
//! read either way, which the bot asks the member about), and the start of the post.

use ferris_birthdays::{census::display_name, extract::{self, Post}};
use ferris_core::Result;
use serenity::{builder::GetMessages, http::Http, model::id::ChannelId};
use std::collections::HashMap;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: census-preview <channel id> [count, at most 100]";
    let channel: u64 = args.first().ok_or(usage)?.parse()?;
    let count: u8 = args.get(1).map(|c| c.parse()).transpose()?.unwrap_or(100).min(100);
    let token = std::env::var("DISCORD_TOKEN").map_err(|_| "DISCORD_TOKEN is required")?;
    let api_key = std::env::var("ANTHROPIC_API_KEY").map_err(|_| "ANTHROPIC_API_KEY is required")?;

    let http = Http::new(&token);
    let mut messages = ChannelId::new(channel).messages(&http, GetMessages::new().limit(count)).await?;
    messages.sort_by_key(|m| m.id);
    let posts: Vec<_> = messages.iter().filter(|m| !m.author.bot && !m.content.trim().is_empty()).collect();
    if posts.is_empty() {
        return Err("No posts with text. Is the Message Content intent enabled?".into());
    }

    let mut found = HashMap::new();
    for batch in posts.chunks(extract::BATCH_SIZE) {
        let batch: Vec<Post> = batch.iter().map(|m| Post { message_id: m.id.get(), text: m.content.clone() }).collect();
        for f in extract::find_birthdays(&api_key, &batch).await? {
            found.insert(f.message_id, (f.month, f.day, f.ambiguous));
        }
    }

    for m in &posts {
        let date = match found.get(&m.id.get()) {
            None => "-".to_string(),
            Some((month, day, false)) => format!("{month:02}-{day:02}"),
            Some((month, day, true)) => format!("{month:02}-{day:02}|{day:02}-{month:02}?"),
        };
        let excerpt: String = m.content.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(90).collect();
        println!("{:<20} {:<13} {}", display_name(m).chars().take(20).collect::<String>(), date, excerpt);
    }
    let ambiguous = found.values().filter(|f| f.2).count();
    println!("\n{} posts read, {} birthdays found ({} to confirm with the member)", posts.len(), found.len(), ambiguous);
    Ok(())
}
