//! Register every installed module's slash commands with Discord, globally. CI runs this after
//! each deploy; to run it by hand:
//!
//!     DISCORD_TOKEN=... cargo run --bin register-commands
//!
//! With `--guild <id>`, registers them to one server instead, where changes show up instantly:
//! handy for trying out a module on a test server.

use ferris_core::load_discord_token;
use serenity::{http::Http, model::{application::Command, id::GuildId}};

#[tokio::main]
async fn main() -> Result<(), ferris_core::Error> {
    dotenv::dotenv().ok();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let guild = match args.as_slice() {
        [] => None,
        [flag, id] if flag == "--guild" => Some(GuildId::new(id.parse()?)),
        _ => return Err("usage: register-commands [--guild <id>]".into()),
    };

    let commands = ferris_bot::registry()?.commands();
    let http = Http::new(&load_discord_token().await?);
    let application = http.get_current_application_info().await?;
    http.set_application_id(application.id);

    let registered = match guild {
        Some(guild) => guild.set_commands(&http, commands).await?,
        None => Command::set_global_commands(&http, commands).await?,
    };
    for command in registered {
        println!("Registered /{}", command.name);
    }

    Ok(())
}
