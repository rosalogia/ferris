//! Shorthands for common interaction responses

use serenity::builder::{CreateEmbed, CreateInteractionResponse, CreateInteractionResponseMessage};

/// A message visible to everyone in the channel
pub fn message(content: impl Into<String>) -> CreateInteractionResponse {
    CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().content(content))
}

/// A message only the user who triggered the interaction can see
pub fn ephemeral(content: impl Into<String>) -> CreateInteractionResponse {
    CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().content(content).ephemeral(true))
}

/// An embed visible to everyone in the channel
pub fn embed(embed: CreateEmbed) -> CreateInteractionResponse {
    CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().add_embed(embed))
}
