use crate::{worker::WorkerEvent, Result};
use aws_sdk_lambda::{primitives::Blob, types::InvocationType};
use serenity::{http::Http, model::id::UserId};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex}};

/// SSM path under which each module's secrets live: `<prefix>/<module>/<name>`
pub const SECRETS_PREFIX: &str = "/ferris/modules";

/// Shared clients and configuration, created once per Lambda cold start and handed to every
/// module through its [`crate::Ctx`]
#[derive(Clone)]
pub struct Services {
    inner: Arc<Inner>,
}

struct Inner {
    http: Http,
    dynamo: aws_sdk_dynamodb::Client,
    table_prefix: String,
    lambda: aws_sdk_lambda::Client,
    worker_function: String,
    owners: HashSet<UserId>,
    ssm: aws_sdk_ssm::Client,
    /// Secrets already fetched by this Lambda instance
    secrets: Mutex<HashMap<String, String>>,
}

impl Services {
    /// Build from the deployed environment:
    ///
    /// - `FERRIS_TABLE_PREFIX`: prefix of module table names (`"ferris-"` gives
    ///   `ferris-<module>.<table>`)
    /// - `WORKER_FUNCTION_NAME`: the Lambda that runs ticks and jobs (defaults to the current
    ///   function, i.e. when running inside the worker itself)
    /// - `OWNER_IDS`: comma-separated Discord user IDs of the bot owners
    /// - `DISCORD_TOKEN_PARAMETER` or `DISCORD_TOKEN`: see [`load_discord_token`]
    pub async fn from_env() -> Result<Self> {
        let aws = aws_config::load_from_env().await;
        let table_prefix = std::env::var("FERRIS_TABLE_PREFIX").map_err(|_| "FERRIS_TABLE_PREFIX environment variable is required")?;
        let worker_function = std::env::var("WORKER_FUNCTION_NAME")
            .or_else(|_| std::env::var("AWS_LAMBDA_FUNCTION_NAME"))
            .map_err(|_| "WORKER_FUNCTION_NAME environment variable is required")?;
        let owners = parse_owner_ids(&std::env::var("OWNER_IDS").unwrap_or_default())?;
        let token = load_discord_token().await?;

        Ok(Self {
            inner: Arc::new(Inner {
                http: Http::new(&token),
                dynamo: aws_sdk_dynamodb::Client::new(&aws),
                table_prefix,
                lambda: aws_sdk_lambda::Client::new(&aws),
                worker_function,
                owners,
                ssm: aws_sdk_ssm::Client::new(&aws),
                secrets: Mutex::new(HashMap::new()),
            }),
        })
    }

    pub fn http(&self) -> &Http {
        &self.inner.http
    }

    pub fn dynamo(&self) -> &aws_sdk_dynamodb::Client {
        &self.inner.dynamo
    }

    pub fn table_prefix(&self) -> &str {
        &self.inner.table_prefix
    }

    pub fn is_owner(&self, user: UserId) -> bool {
        self.inner.owners.contains(&user)
    }

    /// A module's secret from SSM Parameter Store, cached for the life of the Lambda instance
    pub(crate) async fn secret(&self, module: &str, name: &str) -> Result<String> {
        let path = secret_path(module, name);
        if let Some(value) = self.inner.secrets.lock().unwrap().get(&path) {
            return Ok(value.clone());
        }

        let output = self.inner.ssm.get_parameter().name(&path).with_decryption(true).send().await;
        let value = match output {
            Ok(output) => output.parameter.and_then(|p| p.value).ok_or_else(|| format!("Secret {path} has no value"))?,
            Err(e) if e.as_service_error().is_some_and(|e| e.is_parameter_not_found()) => {
                return Err(format!(
                    "Secret {path} isn't set. Set it with: aws ssm put-parameter --type SecureString --name {path} --value ..."
                ).into());
            }
            Err(e) => return Err(e.into()),
        };
        self.inner.secrets.lock().unwrap().insert(path, value.clone());
        Ok(value)
    }

    /// Invoke the worker asynchronously with an event
    pub(crate) async fn send_to_worker(&self, event: &WorkerEvent) -> Result<()> {
        self.inner.lambda
            .invoke()
            .function_name(&self.inner.worker_function)
            .invocation_type(InvocationType::Event)
            .payload(Blob::new(serde_json::to_vec(event)?))
            .send()
            .await?;
        Ok(())
    }
}

pub fn secret_path(module: &str, name: &str) -> String {
    format!("{SECRETS_PREFIX}/{module}/{name}")
}

fn parse_owner_ids(value: &str) -> Result<HashSet<UserId>> {
    value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| id.parse::<u64>().map(UserId::new).map_err(|_| format!("Invalid user ID in OWNER_IDS: {id}").into()))
        .collect()
}

/// Load the Discord bot token from the SSM parameter named by `DISCORD_TOKEN_PARAMETER`,
/// falling back to the `DISCORD_TOKEN` environment variable for local use
pub async fn load_discord_token() -> Result<String> {
    if let Ok(parameter) = std::env::var("DISCORD_TOKEN_PARAMETER") {
        let config = aws_config::load_from_env().await;
        let output = aws_sdk_ssm::Client::new(&config)
            .get_parameter()
            .name(parameter)
            .with_decryption(true)
            .send()
            .await?;
        return output
            .parameter
            .and_then(|p| p.value)
            .ok_or_else(|| "Discord token parameter has no value".into());
    }

    std::env::var("DISCORD_TOKEN")
        .map_err(|_| "DISCORD_TOKEN_PARAMETER or DISCORD_TOKEN environment variable is required".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_owner_ids() {
        let owners = parse_owner_ids(" 1, 22 ,,").unwrap();
        assert_eq!(owners, HashSet::from([UserId::new(1), UserId::new(22)]));
        assert!(parse_owner_ids("").unwrap().is_empty());
        assert!(parse_owner_ids("abc").is_err());
    }
}
