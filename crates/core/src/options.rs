//! Reading slash command options and interaction context. Failures are [`crate::UserError`]s,
//! so `?` shows them to the user.
//!
//! The option getters take either the command itself or a subcommand's options:
//!
//! ```ignore
//! let goal = options::string(command, "goal")?;            // /register-goal goal:...
//! if let Some(("set", opts)) = options::subcommand(command) {
//!     let month = options::integer(opts, "month")?;         // /birthday set month:...
//! }
//! ```

use crate::{user_error, Result};
use serenity::model::{
    application::{CommandDataOption, CommandDataOptionValue, CommandInteraction},
    id::{ChannelId, GuildId, RoleId, UserId},
};

/// A set of options: a command's top-level options, or a subcommand's
#[derive(Clone, Copy)]
pub struct Opts<'a>(&'a [CommandDataOption]);

impl<'a> From<&'a CommandInteraction> for Opts<'a> {
    fn from(command: &'a CommandInteraction) -> Self {
        Opts(&command.data.options)
    }
}

/// The subcommand used (e.g. `"set"` for `/birthday set`) and its options. Subcommand groups
/// (`/a b c`) return the group name; call `subcommand_of` on its options for the inner one.
pub fn subcommand(command: &CommandInteraction) -> Option<(&str, Opts<'_>)> {
    subcommand_of(command.into())
}

/// The subcommand within a set of options (for subcommand groups)
pub fn subcommand_of(opts: Opts<'_>) -> Option<(&str, Opts<'_>)> {
    opts.0.iter().find_map(|opt| match &opt.value {
        CommandDataOptionValue::SubCommand(inner) | CommandDataOptionValue::SubCommandGroup(inner) => {
            Some((opt.name.as_str(), Opts(inner)))
        }
        _ => None,
    })
}

/// The server the command was used in, or a user error in DMs
pub fn guild_id(command: &CommandInteraction) -> Result<GuildId> {
    command.guild_id.ok_or_else(|| user_error("This command can only be used in a server."))
}

/// Whether the user has the Administrator permission in this server (owners always do)
pub fn is_admin(command: &CommandInteraction) -> bool {
    command
        .member
        .as_ref()
        .and_then(|member| member.permissions)
        .is_some_and(|permissions| permissions.administrator())
}

fn value<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Option<&'a CommandDataOptionValue> {
    opts.into().0.iter().find(|opt| opt.name == name).map(|opt| &opt.value)
}

/// Whether an option was given at all
pub fn has<'a>(opts: impl Into<Opts<'a>>, name: &str) -> bool {
    value(opts, name).is_some()
}

/// A string option, trimmed. `None` if absent; an error if present but blank.
pub fn string<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<String>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
        Some(CommandDataOptionValue::String(_)) => Err(user_error(format!("`{name}` can't be empty."))),
        Some(_) => Err(format!("Option {name} is not a string").into()),
    }
}

pub fn integer<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<i64>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Integer(n)) => Ok(Some(*n)),
        Some(_) => Err(format!("Option {name} is not an integer").into()),
    }
}

pub fn boolean<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<bool>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Boolean(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("Option {name} is not a boolean").into()),
    }
}

pub fn user<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<UserId>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::User(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a user").into()),
    }
}

pub fn channel<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<ChannelId>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Channel(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a channel").into()),
    }
}

pub fn role<'a>(opts: impl Into<Opts<'a>>, name: &str) -> Result<Option<RoleId>> {
    match value(opts, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Role(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a role").into()),
    }
}

/// Unwrap an option that the command definition marks `.required(true)`
pub fn required<T>(option: Result<Option<T>>, name: &str) -> Result<T> {
    option?.ok_or_else(|| format!("Required option {name} is missing").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_subcommand_options() {
        // /birthday set month:3 day:14
        let command: CommandInteraction = serde_json::from_value(serde_json::json!({
            "id": "1", "application_id": "2", "type": 2, "token": "t", "version": 1,
            "channel_id": "3", "locale": "en-US", "app_permissions": "0",
            "authorizing_integration_owners": {}, "entitlements": [],
            "user": {"id": "4", "username": "u", "discriminator": "0", "avatar": null},
            "data": {"id": "5", "name": "birthday", "type": 1, "options": [
                {"name": "set", "type": 1, "options": [
                    {"name": "month", "type": 4, "value": 3},
                    {"name": "day", "type": 4, "value": 14}
                ]}
            ]}
        })).unwrap();

        let (name, opts) = subcommand(&command).unwrap();
        assert_eq!(name, "set");
        assert_eq!(integer(opts, "month").unwrap(), Some(3));
        assert_eq!(integer(opts, "day").unwrap(), Some(14));
        assert!(!has(&command, "month"), "top-level options don't include the subcommand's");
    }
}
