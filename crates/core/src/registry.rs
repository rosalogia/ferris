use crate::{
    context::CUSTOM_ID_SEPARATOR, respond, worker::WorkerEvent, Ctx, Error, Job, Module, Result,
    Services, TableDef, UserError,
};
use chrono::Utc;
use futures::{future::join_all, FutureExt};
use serenity::{
    builder::{CreateCommand, CreateInteractionResponse},
    model::application::Interaction,
};
use std::{collections::{HashMap, HashSet}, future::Future, panic::AssertUnwindSafe, sync::Arc};
use tracing::{error, info, info_span, warn, Instrument};

pub const MAX_MODULE_NAME_LEN: usize = 24;

/// The set of installed modules, with commands and names checked for collisions
pub struct Registry {
    modules: Vec<Box<dyn Module>>,
    /// Each module's table declarations, by module index
    tables: Vec<Vec<Arc<TableDef>>>,
    by_name: HashMap<&'static str, usize>,
    by_command: HashMap<String, usize>,
}

impl Registry {
    pub fn new(modules: Vec<Box<dyn Module>>) -> Result<Self> {
        let mut by_name = HashMap::new();
        let mut by_command = HashMap::new();
        let mut tables = Vec::new();

        for (index, module) in modules.iter().enumerate() {
            let name = module.name();
            // Names appear in storage keys, IAM policies and the access permission set name
            // ("ferris-<name>", at most 32 characters)
            if name.is_empty() || name.len() > MAX_MODULE_NAME_LEN
                || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            {
                return Err(format!(
                    "Module name {name:?} must be 1-{MAX_MODULE_NAME_LEN} lowercase letters, digits, '-' or '_'"
                ).into());
            }
            if by_name.insert(name, index).is_some() {
                return Err(format!("Two modules are named {name:?}").into());
            }

            for command in module.commands() {
                let command_name = command_name(&command)?;
                if let Some(other) = by_command.insert(command_name.clone(), index) {
                    return Err(format!(
                        "Command /{command_name} is defined by both {:?} and {name:?}",
                        modules[other].name()
                    )
                    .into());
                }
            }

            let defs = module.tables();
            let mut table_names = HashSet::new();
            for def in &defs {
                def.validate().map_err(|e| format!("Module {name:?}: {e}"))?;
                if !table_names.insert(def.name.clone()) {
                    return Err(format!("Module {name:?} declares two tables named {:?}", def.name).into());
                }
            }
            tables.push(defs.into_iter().map(Arc::new).collect());
        }

        let registry = Self { modules, tables, by_name, by_command };
        // Also catches template logical ID collisions between modules
        registry.cloudformation()?;
        Ok(registry)
    }

    /// CloudFormation for every module's tables (see `schema::cloudformation`)
    pub fn cloudformation(&self) -> Result<String> {
        let tables: Vec<(&str, &TableDef)> = self.modules.iter().zip(&self.tables)
            .flat_map(|(module, defs)| defs.iter().map(move |def| (module.name(), def.as_ref())))
            .collect();
        crate::schema::cloudformation(&tables)
    }

    pub fn modules(&self) -> impl Iterator<Item = &dyn Module> {
        self.modules.iter().map(|m| m.as_ref())
    }

    /// Every module's commands, for registering with Discord
    pub fn commands(&self) -> Vec<CreateCommand> {
        self.modules.iter().flat_map(|m| m.commands()).collect()
    }

    fn by_command(&self, name: &str) -> Option<&dyn Module> {
        self.by_command.get(name).map(|&i| self.modules[i].as_ref())
    }

    fn by_name(&self, name: &str) -> Option<&dyn Module> {
        self.by_name.get(name).map(|&i| self.modules[i].as_ref())
    }

    fn tables_of(&self, module: &dyn Module) -> &[Arc<TableDef>] {
        &self.tables[self.by_name[module.name()]]
    }

    /// Find the module owning a custom ID, and the module's part of the ID
    fn by_custom_id<'a>(&self, custom_id: &'a str) -> Option<(&dyn Module, &'a str)> {
        let (module, id) = custom_id.split_once(CUSTOM_ID_SEPARATOR)?;
        Some((self.by_name(module)?, id))
    }
}

fn command_name(command: &CreateCommand) -> Result<String> {
    // CreateCommand doesn't expose its fields, but serializes to Discord's JSON
    serde_json::to_value(command)?["name"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Command has no name".into())
}

/// The registry plus live clients: what the Lambda entry points run
pub struct Bot {
    registry: Registry,
    services: Services,
}

impl Bot {
    pub fn new(registry: Registry, services: Services) -> Self {
        Self { registry, services }
    }

    fn ctx(&self, module: &dyn Module) -> Ctx {
        Ctx::new(module.name(), self.services.clone(), self.registry.tables_of(module))
    }

    /// Route an interaction to its module and build the response for Discord
    pub async fn handle_interaction(&self, interaction: &Interaction) -> CreateInteractionResponse {
        let routed = match interaction {
            Interaction::Ping(_) => return CreateInteractionResponse::Pong,
            Interaction::Command(command) => self.registry.by_command(&command.data.name).map(|module| {
                let ctx = self.ctx(module);
                (module.name(), async move { module.on_command(&ctx, command).await }.boxed())
            }),
            Interaction::Autocomplete(command) => self.registry.by_command(&command.data.name).map(|module| {
                let ctx = self.ctx(module);
                (module.name(), async move {
                    module.on_autocomplete(&ctx, command).await.map(CreateInteractionResponse::Autocomplete)
                }.boxed())
            }),
            Interaction::Component(component) => self.registry.by_custom_id(&component.data.custom_id).map(|(module, id)| {
                let ctx = self.ctx(module);
                (module.name(), async move { module.on_component(&ctx, component, id).await }.boxed())
            }),
            Interaction::Modal(modal) => self.registry.by_custom_id(&modal.data.custom_id).map(|(module, id)| {
                let ctx = self.ctx(module);
                (module.name(), async move { module.on_modal(&ctx, modal, id).await }.boxed())
            }),
            _ => None,
        };

        let Some((module, handler)) = routed else {
            warn!("No module handles interaction {:?} ({:?})", interaction.id(), interaction.kind());
            return respond::ephemeral("This isn't available any more.");
        };

        match guarded(module, handler).await {
            Ok(response) => response,
            Err(e) => match e.downcast_ref::<UserError>() {
                Some(UserError(message)) => respond::ephemeral(message),
                None => {
                    error!(module, "Error handling interaction: {}", describe(e.as_ref()));
                    respond::ephemeral("❌ Something went wrong. Please try again.")
                }
            },
        }
    }

    /// Handle a worker event: a scheduler tick or a queued job
    pub async fn handle_worker_event(&self, event: WorkerEvent) -> Result<()> {
        match event {
            WorkerEvent::Tick => {
                let now = Utc::now();
                // Modules tick concurrently, and one failing doesn't affect the others
                join_all(self.registry.modules().map(|module| async move {
                    let ctx = self.ctx(module);
                    if let Err(e) = guarded(module.name(), module.on_tick(&ctx, now)).await {
                        error!(module = module.name(), "Tick failed: {}", describe(e.as_ref()));
                    }
                }))
                .await;
                Ok(())
            }
            WorkerEvent::Job { module: name, payload, followup } => {
                let module = self.registry.by_name(&name).ok_or_else(|| format!("Job for unknown module {name:?}"))?;
                info!(module = name, "Running job");
                let ctx = self.ctx(module);
                let job = Job { payload, followup: followup.clone() };
                let result = guarded(module.name(), module.on_job(&ctx, job)).await;

                if let Err(e) = &result {
                    error!(module = name, "Job failed: {}", describe(e.as_ref()));
                    // Don't leave a deferred interaction "thinking" forever
                    if let Some(followup) = followup {
                        let message = match e.downcast_ref::<UserError>() {
                            Some(UserError(message)) => message.clone(),
                            None => "❌ Something went wrong. Please try again.".to_string(),
                        };
                        if let Err(e) = followup.edit(self.services.http(), message).await {
                            warn!(module = name, "Couldn't report job failure to the user: {}", e);
                        }
                    }
                }
                result
            }
        }
    }
}

/// An error and its chain of causes. Some errors only say what kind of failure happened (the AWS
/// SDK's is just "service error") and put the detail in their source.
pub fn describe(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = cause.source();
    }
    message
}

/// Run a module handler inside a `module` span, so its log lines can be filtered by module, and
/// turn a panic into an error so one buggy module can't take down the whole invocation
async fn guarded<T>(module: &str, handler: impl Future<Output = Result<T>>) -> Result<T> {
    let span = info_span!("module", module);
    AssertUnwindSafe(handler).catch_unwind().instrument(span).await.unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        Err(Error::from(format!("module {module:?} panicked: {message}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    struct Named(&'static str, &'static [&'static str]);

    #[async_trait]
    impl Module for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn commands(&self) -> Vec<CreateCommand> {
            self.1.iter().map(|name| CreateCommand::new(*name).description("d")).collect()
        }
    }

    fn registry(modules: Vec<Named>) -> Result<Registry> {
        Registry::new(modules.into_iter().map(|m| Box::new(m) as Box<dyn Module>).collect())
    }

    #[test]
    fn routes_commands_and_custom_ids() {
        let r = registry(vec![Named("a", &["one"]), Named("b", &["two", "three"])]).unwrap();
        assert_eq!(r.by_command("three").unwrap().name(), "b");
        assert!(r.by_command("four").is_none());

        let (module, id) = r.by_custom_id("b:button:with:colons").unwrap();
        assert_eq!((module.name(), id), ("b", "button:with:colons"));
        assert!(r.by_custom_id("c:x").is_none());
        assert!(r.by_custom_id("no-separator").is_none());
        assert_eq!(r.commands().len(), 3);
    }

    #[test]
    fn rejects_collisions_and_bad_names() {
        assert!(registry(vec![Named("a", &["x"]), Named("b", &["x"])]).is_err());
        assert!(registry(vec![Named("a", &[]), Named("a", &[])]).is_err());
        assert!(registry(vec![Named("Bad:Name", &[])]).is_err());
        assert!(registry(vec![Named("", &[])]).is_err());
        assert!(registry(vec![Named("a-very-long-module-name-xyz", &[])]).is_err());
    }

    #[test]
    fn describes_the_cause_chain() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("service error")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let error = Outer(std::io::Error::other("ValidationException: reserved keyword: timezone"));
        assert_eq!(describe(&error), "service error: ValidationException: reserved keyword: timezone");
    }

    #[tokio::test]
    async fn panics_become_errors() {
        let result: Result<()> = guarded("m", async { panic!("boom") }).await;
        assert!(result.unwrap_err().to_string().contains("boom"));
    }
}
