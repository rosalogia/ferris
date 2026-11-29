//! Check-in persistence: the two tables declared in `tables()`.
//!
//! | Table    | Key                          | Item                                         |
//! |----------|------------------------------|----------------------------------------------|
//! | `guilds` | `guild_id` (N)               | ServerConfig, plus the current `daily_post`  |
//! | `users`  | `guild_id` (N), `user_id` (N)| UserData                                     |
//!
//! These are the standalone daily-checkin bot's tables, unchanged, so its data copies across
//! as-is. Guild items have three writers: admin commands (config fields), the tick's claim
//! (`last_cycle_at`), and its posting (`daily_post`). Each only updates its own attributes so
//! they can't overwrite each other.

use crate::data::{DailyPost, ServerConfig, UserData};
use aws_sdk_dynamodb::types::AttributeValue;
use chrono::{DateTime, Utc};
use ferris_core::{store::is_condition_failed, Attr, Condition, Ctx, Query, Result, Table, TableDef};

pub const GUILDS: &str = "guilds";
pub const USERS: &str = "users";

pub fn tables() -> Vec<TableDef> {
    vec![
        TableDef::new(GUILDS, Attr::number("guild_id")),
        TableDef::new(USERS, Attr::number("guild_id")).sort(Attr::number("user_id")),
    ]
}

#[derive(Clone)]
pub struct Store {
    guilds: Table,
    users: Table,
}

impl Store {
    pub fn new(ctx: &Ctx) -> Result<Self> {
        Ok(Self { guilds: ctx.table(GUILDS)?.clone(), users: ctx.table(USERS)?.clone() })
    }

    // ---- Guilds ----

    pub async fn get_config(&self, guild_id: u64) -> Result<Option<ServerConfig>> {
        self.guilds.get(guild_id).await
    }

    /// Create or update a guild's configuration. Leaves `last_cycle_at` and `daily_post` alone.
    pub async fn save_config(&self, config: &ServerConfig) -> Result<()> {
        self.guilds.client()
            .update_item()
            .table_name(self.guilds.name())
            .set_key(Some(self.guilds.key(config.guild_id)?))
            .update_expression(
                "SET checkin_channel_id = :channel, #tz = :timezone, daily_time = :time, \
                 created_at = if_not_exists(created_at, :created_at), updated_at = :updated_at",
            )
            .expression_attribute_values(":channel", serde_dynamo::to_attribute_value(config.checkin_channel_id)?)
            // `timezone` is a DynamoDB reserved word
            .expression_attribute_names("#tz", "timezone")
            .expression_attribute_values(":timezone", AttributeValue::S(config.timezone.clone()))
            .expression_attribute_values(":time", AttributeValue::S(config.daily_time.clone()))
            .expression_attribute_values(":created_at", serde_dynamo::to_attribute_value(config.created_at)?)
            .expression_attribute_values(":updated_at", serde_dynamo::to_attribute_value(config.updated_at)?)
            .send()
            .await?;
        Ok(())
    }

    /// Every configured guild. Scanned each minute by the tick; the table has one small item per
    /// server, so this is a single cheap read.
    pub async fn list_configs(&self) -> Result<Vec<ServerConfig>> {
        self.guilds.scan().await
    }

    /// Atomically claim the daily cycle scheduled for `scheduled_at`.
    /// Returns false if this cycle (or a later one) was already claimed.
    pub async fn claim_cycle(&self, guild_id: u64, scheduled_at: DateTime<Utc>) -> Result<bool> {
        let result = self.guilds.client()
            .update_item()
            .table_name(self.guilds.name())
            .set_key(Some(self.guilds.key(guild_id)?))
            .update_expression("SET last_cycle_at = :at")
            .condition_expression("attribute_exists(guild_id) AND (attribute_not_exists(last_cycle_at) OR attribute_type(last_cycle_at, :null) OR last_cycle_at < :at)")
            .expression_attribute_values(":at", serde_dynamo::to_attribute_value(scheduled_at)?)
            .expression_attribute_values(":null", AttributeValue::S("NULL".to_string()))
            .send()
            .await;

        match result {
            Ok(_) => Ok(true),
            Err(e) if is_condition_failed(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn get_post(&self, guild_id: u64) -> Result<Option<DailyPost>> {
        let output = self.guilds.client()
            .get_item()
            .table_name(self.guilds.name())
            .set_key(Some(self.guilds.key(guild_id)?))
            .projection_expression("daily_post")
            .send()
            .await?;

        match output.item.and_then(|mut item| item.remove("daily_post")) {
            Some(AttributeValue::Null(_)) | None => Ok(None),
            Some(post) => Ok(Some(serde_dynamo::from_attribute_value(post)?)),
        }
    }

    /// Record a guild's current daily post. The guild must already exist.
    pub async fn put_post(&self, guild_id: u64, post: &DailyPost) -> Result<()> {
        self.guilds.client()
            .update_item()
            .table_name(self.guilds.name())
            .set_key(Some(self.guilds.key(guild_id)?))
            .update_expression("SET daily_post = :post")
            .condition_expression("attribute_exists(guild_id)")
            .expression_attribute_values(":post", serde_dynamo::to_attribute_value(post)?)
            .send()
            .await?;
        Ok(())
    }

    // ---- Users ----

    pub async fn get_user(&self, guild_id: u64, user_id: u64) -> Result<Option<UserData>> {
        self.users.get((guild_id, user_id)).await
    }

    pub async fn put_user(&self, user: &UserData) -> Result<()> {
        self.users.put(user).await
    }

    /// Write a user only if nobody else has modified it since it was read (optimistic locking
    /// on `updated_at`). Returns false if the write lost a race.
    pub async fn put_user_if_unchanged(&self, user: &UserData, read_updated_at: DateTime<Utc>) -> Result<bool> {
        let condition = Condition::new("#updated = :read_updated_at")
            .name("#updated", "updated_at")
            .value(":read_updated_at", read_updated_at)?;
        self.users.put_if(user, condition).await
    }

    pub async fn list_users(&self, guild_id: u64) -> Result<Vec<UserData>> {
        self.users.query(Query::new(guild_id)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, sync::Arc};

    fn users_table() -> Table {
        let config = aws_sdk_dynamodb::Config::builder()
            .behavior_version(aws_sdk_dynamodb::config::BehaviorVersion::latest())
            .build();
        let def = tables().into_iter().find(|t| t.name == USERS).unwrap();
        Table::new(aws_sdk_dynamodb::Client::from_conf(config), "ferris-checkin.users".into(), Arc::new(def))
    }

    #[test]
    fn users_match_the_declared_keys() {
        let user: UserData = serde_json::from_str(r#"{"guild_id":779587086713225256,"user_id":586202950116966402,
            "goal":"g","current_streak":0,"longest_streak":0,"last_checkin_date":null,"grace_period_start":null,
            "is_active":true,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#).unwrap();
        let item = users_table().item(&user).unwrap();
        assert_eq!(item["guild_id"], AttributeValue::N("779587086713225256".to_string()));
        assert_eq!(item["user_id"], AttributeValue::N("586202950116966402".to_string()));

        let back: UserData = serde_dynamo::from_item(item).unwrap();
        assert_eq!(back.user_id, 586202950116966402);
    }

    #[test]
    fn unset_last_cycle_at_reads_back_as_none() {
        // claim_cycle relies on configs without a claim reading as None
        let mut item: HashMap<String, AttributeValue> = HashMap::new();
        item.insert("guild_id".to_string(), AttributeValue::N("42".to_string()));
        item.insert("checkin_channel_id".to_string(), AttributeValue::Null(true));
        item.insert("timezone".to_string(), AttributeValue::S("UTC".to_string()));
        item.insert("daily_time".to_string(), AttributeValue::S("09:00".to_string()));
        item.insert("created_at".to_string(), AttributeValue::S("2026-01-01T00:00:00Z".to_string()));
        item.insert("updated_at".to_string(), AttributeValue::S("2026-01-01T00:00:00Z".to_string()));

        let config: ServerConfig = serde_dynamo::from_item(item).unwrap();
        assert_eq!(config.guild_id, 42);
        assert!(config.last_cycle_at.is_none());
    }

    #[test]
    fn timestamps_compare_chronologically_as_strings() {
        // claim_cycle compares timestamps with `<` in DynamoDB, which is lexicographic
        let earlier: DateTime<Utc> = "2026-10-05T09:00:00Z".parse().unwrap();
        let later: DateTime<Utc> = "2026-10-06T09:00:00Z".parse().unwrap();
        let as_string = |t| match serde_dynamo::to_attribute_value(t).unwrap() {
            AttributeValue::S(s) => s,
            other => panic!("expected string, got {:?}", other),
        };
        assert!(as_string(earlier) < as_string(later));
    }
}
