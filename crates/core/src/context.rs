use crate::{schema, worker::WorkerEvent, Result, Services, Table, TableDef};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use serenity::{
    builder::{Builder, CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse},
    http::Http,
    model::{
        application::{CommandInteraction, ComponentInteraction, ModalInteraction},
        id::{ApplicationId, GuildId, UserId},
    },
};

/// Separates a module's name from its own ID in component and modal custom IDs
pub(crate) const CUSTOM_ID_SEPARATOR: char = ':';

/// What a module handler gets to work with: its own tables, Discord, and the job queue
pub struct Ctx {
    module: &'static str,
    services: Services,
    tables: HashMap<String, Table>,
}

impl Ctx {
    pub(crate) fn new(module: &'static str, services: Services, tables: &[Arc<TableDef>]) -> Self {
        let tables = tables
            .iter()
            .map(|def| {
                let name = schema::table_name(services.table_prefix(), module, &def.name);
                (def.name.clone(), Table::new(services.dynamo().clone(), name, def.clone()))
            })
            .collect();
        Self { module, services, tables }
    }

    /// The name of the module this context belongs to
    pub fn module(&self) -> &'static str {
        self.module
    }

    /// One of the tables this module declares in [`crate::Module::tables`]
    pub fn table(&self, name: &str) -> Result<&Table> {
        self.tables
            .get(name)
            .ok_or_else(|| format!("Module {:?} has no table {name:?}; declare it in tables()", self.module).into())
    }

    /// Discord REST client, authenticated as the bot
    pub fn http(&self) -> &Http {
        self.services.http()
    }

    /// Whether a user is one of the bot owners (the `OwnerIds` deploy parameter)
    pub fn is_owner(&self, user: UserId) -> bool {
        self.services.is_owner(user)
    }

    /// Whether a user is currently a member of a server. **Check this before contacting anyone**:
    /// DMing, mentioning, or listing them in a message. People who left shouldn't hear from the
    /// bot. A "not found" from Discord means not a member; any other failure is an error, so
    /// an outage isn't mistaken for everyone having left.
    pub async fn is_member(&self, guild: impl Into<GuildId>, user: impl Into<UserId>) -> Result<bool> {
        match self.http().get_member(guild.into(), user.into()).await {
            Ok(_) => Ok(true),
            Err(serenity::Error::Http(serenity::http::HttpError::UnsuccessfulRequest(response)))
                if response.status_code.as_u16() == 404 =>
            {
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// One of this module's secrets (API keys and the like), stored as an SSM SecureString at
    /// `/ferris/modules/<module>/<name>`. Contributors with access to this module can set it.
    /// Fetched on first use and cached for the life of the Lambda instance, so a changed value
    /// is picked up within a few minutes to hours, whenever the instance is replaced.
    pub async fn secret(&self, name: &str) -> Result<String> {
        self.services.secret(self.module, name).await
    }

    /// A custom ID for a button, select menu or modal that routes back to this module's
    /// `on_component`/`on_modal` with `id`. Discord allows 100 characters in total.
    pub fn custom_id(&self, id: &str) -> String {
        format!("{}{CUSTOM_ID_SEPARATOR}{id}", self.module)
    }

    /// Queue a background job for this module's `on_job`
    pub async fn enqueue(&self, payload: impl Serialize) -> Result<()> {
        self.send_job(serde_json::to_value(payload)?, None).await
    }

    /// Acknowledge an interaction now and finish it in this module's `on_job`, for work that
    /// takes longer than Discord's 3-second deadline. Return the result from your handler. The
    /// user sees "thinking…" until the job edits the response with [`Followup::edit`] (within
    /// 15 minutes). `ephemeral` makes the eventual response visible only to them.
    pub async fn defer(
        &self,
        interaction: impl Into<Followup>,
        payload: impl Serialize,
        ephemeral: bool,
    ) -> Result<CreateInteractionResponse> {
        self.send_job(serde_json::to_value(payload)?, Some(interaction.into())).await?;
        Ok(CreateInteractionResponse::Defer(CreateInteractionResponseMessage::new().ephemeral(ephemeral)))
    }

    async fn send_job(&self, payload: serde_json::Value, followup: Option<Followup>) -> Result<()> {
        self.services
            .send_to_worker(&WorkerEvent::Job { module: self.module.to_string(), payload, followup })
            .await
    }
}

/// A queued background job
#[derive(Debug, Clone)]
pub struct Job {
    pub payload: serde_json::Value,
    /// Set when the job was queued with [`Ctx::defer`]: the interaction waiting on it
    pub followup: Option<Followup>,
}

impl Job {
    /// Deserialize the payload into the type it was queued with
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_value(self.payload.clone())?)
    }
}

/// An interaction that was deferred and can still be responded to (for 15 minutes)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Followup {
    pub application_id: u64,
    pub token: String,
}

impl Followup {
    /// Replace the deferred "thinking…" response with a text message
    pub async fn edit(&self, http: &Http, content: impl Into<String>) -> Result<()> {
        self.edit_with(http, EditInteractionResponse::new().content(content)).await
    }

    /// Replace the deferred "thinking…" response (content, embeds, components, …). Files added
    /// with `EditInteractionResponse::new_attachment` are uploaded with it.
    pub async fn edit_with(&self, http: &Http, response: EditInteractionResponse) -> Result<()> {
        http.set_application_id(ApplicationId::new(self.application_id));
        response.execute(http, &self.token).await?;
        Ok(())
    }
}

impl From<&CommandInteraction> for Followup {
    fn from(i: &CommandInteraction) -> Self {
        Self { application_id: i.application_id.get(), token: i.token.clone() }
    }
}

impl From<&ComponentInteraction> for Followup {
    fn from(i: &ComponentInteraction) -> Self {
        Self { application_id: i.application_id.get(), token: i.token.clone() }
    }
}

impl From<&ModalInteraction> for Followup {
    fn from(i: &ModalInteraction) -> Self {
        Self { application_id: i.application_id.get(), token: i.token.clone() }
    }
}
