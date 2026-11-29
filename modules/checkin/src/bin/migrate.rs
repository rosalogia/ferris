//! Copy the standalone daily-checkin bot's tables into this module's tables. The schemas are
//! identical, so items are copied as-is (config, streaks, the current daily post and its claimed
//! cycle), and ferris carries on exactly where the old bot stopped. Re-running it overwrites
//! what it copied before.
//!
//! The old tables can be in another AWS account: `--source-profile` names the AWS CLI profile
//! to read them with, and the default credentials write to ferris.
//!
//!     AWS_PROFILE=<ferris> cargo run --bin migrate-from-daily-checkin -- \
//!         --source-profile <old account> \
//!         --from-guilds <old GuildsTableName> --from-users <old UsersTableName> [--dry-run]

use aws_sdk_dynamodb::Client;
use ferris_checkin::{store::{GUILDS, USERS}, NAME};
use ferris_core::{schema::table_name, store::Item, Result};

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse()?;
    let target = Client::new(&aws_config::load_from_env().await);
    let source = match &args.source_profile {
        Some(profile) => Client::new(&aws_config::from_env().profile_name(profile).load().await),
        None => target.clone(),
    };
    // Matches FERRIS_TABLE_PREFIX in template.yaml for the default stack name
    let prefix = std::env::var("FERRIS_TABLE_PREFIX").unwrap_or_else(|_| "ferris-".to_string());

    for (from, to) in [(&args.from_guilds, GUILDS), (&args.from_users, USERS)] {
        let to = table_name(&prefix, NAME, to);
        let items = scan(&source, from).await?;
        println!("Read {} items from {from}", items.len());
        if args.dry_run {
            println!("Would write {} items to {to}", items.len());
            continue;
        }
        for item in &items {
            target.put_item().table_name(&to).set_item(Some(item.clone())).send().await?;
        }
        println!("Wrote {} items to {to}", items.len());
    }
    Ok(())
}

struct Args {
    source_profile: Option<String>,
    from_guilds: String,
    from_users: String,
    dry_run: bool,
}

impl Args {
    fn parse() -> Result<Self> {
        let usage = "usage: migrate-from-daily-checkin [--source-profile <profile>] --from-guilds <table> --from-users <table> [--dry-run]";
        let (mut source_profile, mut from_guilds, mut from_users, mut dry_run) = (None, None, None, false);
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--source-profile" => source_profile = args.next(),
                "--from-guilds" => from_guilds = args.next(),
                "--from-users" => from_users = args.next(),
                "--dry-run" => dry_run = true,
                _ => return Err(usage.into()),
            }
        }
        Ok(Self {
            source_profile,
            from_guilds: from_guilds.ok_or(usage)?,
            from_users: from_users.ok_or(usage)?,
            dry_run,
        })
    }
}

async fn scan(client: &Client, table: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut start_key = None;
    loop {
        let output = client
            .scan()
            .table_name(table)
            .consistent_read(true)
            .set_exclusive_start_key(start_key)
            .send()
            .await?;
        items.extend(output.items.unwrap_or_default());
        match output.last_evaluated_key {
            Some(key) => start_key = Some(key),
            None => return Ok(items),
        }
    }
}
