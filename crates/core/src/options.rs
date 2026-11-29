//! Reading slash command options and interaction context. Failures are [`crate::UserError`]s,
//! so `?` shows them to the user.

use crate::{user_error, Result};
use serenity::model::{
    application::{CommandDataOptionValue, CommandInteraction},
    id::{ChannelId, GuildId, RoleId, UserId},
};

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

fn value<'a>(command: &'a CommandInteraction, name: &str) -> Option<&'a CommandDataOptionValue> {
    command.data.options.iter().find(|opt| opt.name == name).map(|opt| &opt.value)
}

/// Whether an option was given at all
pub fn has(command: &CommandInteraction, name: &str) -> bool {
    value(command, name).is_some()
}

/// A string option, trimmed. `None` if absent; an error if present but blank.
pub fn string(command: &CommandInteraction, name: &str) -> Result<Option<String>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
        Some(CommandDataOptionValue::String(_)) => Err(user_error(format!("`{name}` can't be empty."))),
        Some(_) => Err(format!("Option {name} is not a string").into()),
    }
}

pub fn integer(command: &CommandInteraction, name: &str) -> Result<Option<i64>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Integer(n)) => Ok(Some(*n)),
        Some(_) => Err(format!("Option {name} is not an integer").into()),
    }
}

pub fn boolean(command: &CommandInteraction, name: &str) -> Result<Option<bool>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Boolean(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("Option {name} is not a boolean").into()),
    }
}

pub fn user(command: &CommandInteraction, name: &str) -> Result<Option<UserId>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::User(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a user").into()),
    }
}

pub fn channel(command: &CommandInteraction, name: &str) -> Result<Option<ChannelId>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Channel(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a channel").into()),
    }
}

pub fn role(command: &CommandInteraction, name: &str) -> Result<Option<RoleId>> {
    match value(command, name) {
        None => Ok(None),
        Some(CommandDataOptionValue::Role(id)) => Ok(Some(*id)),
        Some(_) => Err(format!("Option {name} is not a role").into()),
    }
}

/// Unwrap an option that the command definition marks `.required(true)`
pub fn required<T>(option: Result<Option<T>>, name: &str) -> Result<T> {
    option?.ok_or_else(|| format!("Required option {name} is missing").into())
}
