//! The smallest useful module, and a template for new ones: a slash command whose reply has a
//! button routed back to this module.

use ferris_core::{async_trait, respond, Ctx, Module, Result};
use serenity::{
    builder::{CreateActionRow, CreateButton, CreateCommand, CreateInteractionResponse, CreateInteractionResponseMessage},
    model::application::{ButtonStyle, CommandInteraction, ComponentInteraction},
};

pub struct Ping;

#[async_trait]
impl Module for Ping {
    fn name(&self) -> &'static str {
        "ping"
    }

    fn commands(&self) -> Vec<CreateCommand> {
        vec![CreateCommand::new("ping").description("Check that the bot is alive")]
    }

    async fn on_command(&self, ctx: &Ctx, _command: &CommandInteraction) -> Result<CreateInteractionResponse> {
        // ctx.custom_id routes clicks back to this module's on_component with id "again"
        let button = CreateButton::new(ctx.custom_id("again")).label("Again").style(ButtonStyle::Secondary);
        Ok(CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new()
                .content("Pong! 🏓")
                .components(vec![CreateActionRow::Buttons(vec![button])]),
        ))
    }

    async fn on_component(&self, _ctx: &Ctx, _component: &ComponentInteraction, id: &str) -> Result<CreateInteractionResponse> {
        match id {
            "again" => Ok(respond::ephemeral("Pong again! 🏓")),
            _ => Ok(respond::ephemeral("Unknown button.")),
        }
    }
}
