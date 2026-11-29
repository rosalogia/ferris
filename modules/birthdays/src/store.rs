//! Persistence for the birthdays module.
//!
//! | Table       | Key                           | Item         |
//! |-------------|-------------------------------|--------------|
//! | `config`    | `guild_id` (N)                | GuildConfig  |
//! | `birthdays` | `guild_id` (N), `user_id` (N) | Birthday     |
//! | `reminders` | `guild_id` (N), `user_id` (N) | Reminders    |
//!
//! Config items have three writers, each updating only its own attributes: /birthday setup
//! (settings), the census scan (cursor and lease), and the daily claim (last date).

use crate::data::{Birthday, GuildConfig, Reminders, Source};
use aws_sdk_dynamodb::types::AttributeValue;
use chrono::{DateTime, NaiveDate, Utc};
use ferris_core::{store::is_condition_failed, Attr, Condition, Ctx, Query, Result, Table, TableDef};

pub const CONFIG: &str = "config";
pub const BIRTHDAYS: &str = "birthdays";
pub const REMINDERS: &str = "reminders";

pub fn tables() -> Vec<TableDef> {
    vec![
        TableDef::new(CONFIG, Attr::number("guild_id")),
        TableDef::new(BIRTHDAYS, Attr::number("guild_id")).sort(Attr::number("user_id")),
        TableDef::new(REMINDERS, Attr::number("guild_id")).sort(Attr::number("user_id")),
    ]
}

/// Settings changed by /birthday setup; `None` leaves a setting as it is
#[derive(Default)]
pub struct Setup {
    pub timezone: Option<String>,
    pub daily_time: Option<String>,
    pub census_channel_id: Option<u64>,
    pub announce_channel_id: Option<u64>,
}

#[derive(Clone)]
pub struct Store {
    config: Table,
    birthdays: Table,
    reminders: Table,
}

impl Store {
    pub fn new(ctx: &Ctx) -> Result<Self> {
        Ok(Self {
            config: ctx.table(CONFIG)?.clone(),
            birthdays: ctx.table(BIRTHDAYS)?.clone(),
            reminders: ctx.table(REMINDERS)?.clone(),
        })
    }

    // ---- Config ----

    pub async fn get_config(&self, guild_id: u64) -> Result<Option<GuildConfig>> {
        self.config.get(guild_id).await
    }

    pub async fn list_configs(&self) -> Result<Vec<GuildConfig>> {
        self.config.scan().await
    }

    /// Apply /birthday setup changes, creating the server's config if needed. A setting that
    /// isn't given keeps its current value, or gets its default on a new config.
    pub async fn save_setup(&self, guild_id: u64, setup: &Setup) -> Result<()> {
        // `timezone` is a DynamoDB reserved word, so it goes through a #name placeholder.
        // DynamoDB also rejects values the expression doesn't use, so each value is only added
        // with the clause that uses it.
        let (tz_clause, tz_value) = match &setup.timezone {
            Some(tz) => ("#tz = :tz", tz.clone()),
            None => ("#tz = if_not_exists(#tz, :tz)", "UTC".to_string()),
        };
        let (time_clause, time_value) = match &setup.daily_time {
            Some(time) => ("daily_time = :time", time.clone()),
            None => ("daily_time = if_not_exists(daily_time, :time)", "09:00".to_string()),
        };
        let mut sets = vec![tz_clause, time_clause];
        let mut request = self.config.client()
            .update_item()
            .table_name(self.config.name())
            .set_key(Some(self.config.key(guild_id)?))
            .expression_attribute_names("#tz", "timezone")
            .expression_attribute_values(":tz", AttributeValue::S(tz_value))
            .expression_attribute_values(":time", AttributeValue::S(time_value));
        if let Some(id) = setup.census_channel_id {
            sets.push("census_channel_id = :census");
            request = request.expression_attribute_values(":census", AttributeValue::N(id.to_string()));
        }
        if let Some(id) = setup.announce_channel_id {
            sets.push("announce_channel_id = :announce");
            request = request.expression_attribute_values(":announce", AttributeValue::N(id.to_string()));
        }

        request.update_expression(format!("SET {}", sets.join(", "))).send().await?;
        Ok(())
    }

    /// Take the census scan lease until `until`, if nobody holds it. The lease also spaces
    /// scans out: it's left to expire rather than released when there's nothing more to read.
    pub async fn claim_scan(&self, guild_id: u64, now: DateTime<Utc>, until: DateTime<Utc>) -> Result<bool> {
        let result = self.config.client()
            .update_item()
            .table_name(self.config.name())
            .set_key(Some(self.config.key(guild_id)?))
            .update_expression("SET scan_lease_until = :until")
            .condition_expression("attribute_exists(guild_id) AND (attribute_not_exists(scan_lease_until) OR scan_lease_until < :now)")
            .expression_attribute_values(":until", serde_dynamo::to_attribute_value(until)?)
            .expression_attribute_values(":now", serde_dynamo::to_attribute_value(now)?)
            .send()
            .await;
        match result {
            Ok(_) => Ok(true),
            Err(e) if is_condition_failed(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Record how far the census has been read, and when the next scan may start
    pub async fn finish_scan(&self, guild_id: u64, cursor: Option<u64>, next_scan_at: DateTime<Utc>) -> Result<()> {
        let mut request = self.config.client()
            .update_item()
            .table_name(self.config.name())
            .set_key(Some(self.config.key(guild_id)?))
            .expression_attribute_values(":until", serde_dynamo::to_attribute_value(next_scan_at)?);
        request = match cursor {
            Some(cursor) => request
                .update_expression("SET scan_lease_until = :until, census_cursor = :cursor")
                .expression_attribute_values(":cursor", AttributeValue::N(cursor.to_string())),
            None => request.update_expression("SET scan_lease_until = :until"),
        };
        request.send().await?;
        Ok(())
    }

    /// Claim `date`'s birthday posts and reminders. Returns false if they were already claimed,
    /// so they go out once even if ticks overlap.
    pub async fn claim_daily(&self, guild_id: u64, date: NaiveDate) -> Result<bool> {
        let result = self.config.client()
            .update_item()
            .table_name(self.config.name())
            .set_key(Some(self.config.key(guild_id)?))
            .update_expression("SET last_daily_date = :date")
            .condition_expression("attribute_exists(guild_id) AND (attribute_not_exists(last_daily_date) OR last_daily_date < :date)")
            .expression_attribute_values(":date", serde_dynamo::to_attribute_value(date)?)
            .send()
            .await;
        match result {
            Ok(_) => Ok(true),
            Err(e) if is_condition_failed(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    // ---- Birthdays ----

    pub async fn get_birthday(&self, guild_id: u64, user_id: u64) -> Result<Option<Birthday>> {
        self.birthdays.get((guild_id, user_id)).await
    }

    pub async fn list_birthdays(&self, guild_id: u64) -> Result<Vec<Birthday>> {
        self.birthdays.query(Query::new(guild_id)).await
    }

    /// Save a birthday set or removed by the member themself
    pub async fn put_birthday(&self, birthday: &Birthday) -> Result<()> {
        self.birthdays.put(birthday).await
    }

    /// Save a birthday read from #census, unless the member set or removed theirs with
    /// /birthday. Conditional, so it can't race a concurrent /birthday command.
    pub async fn put_census_birthday(&self, birthday: &Birthday) -> Result<bool> {
        let condition = Condition::new("attribute_not_exists(user_id) OR #source = :census")
            .name("#source", "source")
            .value(":census", Source::Census)?;
        self.birthdays.put_if(birthday, condition).await
    }

    // ---- Reminders ----

    pub async fn get_reminders(&self, guild_id: u64, user_id: u64) -> Result<Option<Reminders>> {
        self.reminders.get((guild_id, user_id)).await
    }

    pub async fn put_reminders(&self, reminders: &Reminders) -> Result<()> {
        self.reminders.put(reminders).await
    }

    pub async fn list_reminders(&self, guild_id: u64) -> Result<Vec<Reminders>> {
        self.reminders.query(Query::new(guild_id)).await
    }
}
