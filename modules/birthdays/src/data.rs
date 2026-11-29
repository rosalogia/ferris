use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

/// Per-server settings and progress (table `config`, key `guild_id`)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuildConfig {
    pub guild_id: u64,
    /// The server's timezone: reminders and birthday posts go out on its calendar days
    #[serde(default = "default_timezone")]
    pub timezone: String,
    /// Local time (HH:MM) at which birthday posts and reminders go out
    #[serde(default = "default_time")]
    pub daily_time: String,
    /// Channel whose posts are read for birthdays
    #[serde(default)]
    pub census_channel_id: Option<u64>,
    /// Channel for happy-birthday posts (none: no posts)
    #[serde(default)]
    pub announce_channel_id: Option<u64>,
    /// ID of the newest census message already read
    #[serde(default)]
    pub census_cursor: Option<u64>,
    /// A census scan is running or recently ran until this time (see `Store::claim_scan`)
    #[serde(default)]
    pub scan_lease_until: Option<DateTime<Utc>>,
    /// The last local date whose birthday posts and reminders were claimed
    #[serde(default)]
    pub last_daily_date: Option<NaiveDate>,
}

fn default_timezone() -> String {
    "UTC".to_string()
}

fn default_time() -> String {
    "09:00".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Read from a #census post
    Census,
    /// Set or removed by the member with /birthday; never overwritten from #census
    Command,
}

/// A member's birthday (table `birthdays`, key `guild_id` + `user_id`). Only month and day are
/// kept. A member who ran /birthday remove has `opted_out` set and no date.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Birthday {
    pub guild_id: u64,
    pub user_id: u64,
    pub month: Option<u32>,
    pub day: Option<u32>,
    /// Display name when the birthday was recorded, for the calendar and reminders
    pub name: String,
    pub source: Source,
    #[serde(default)]
    pub opted_out: bool,
    #[serde(default)]
    pub census_message_id: Option<u64>,
    /// Set when a #census date could be read either way (like 5/11): the other reading, as
    /// (month, day). The birthday isn't used until the member confirms one.
    #[serde(default)]
    pub alternative: Option<(u32, u32)>,
    /// When the member was asked to confirm an ambiguous date
    #[serde(default)]
    pub asked_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

impl Birthday {
    /// Month and day, unless the member opted out or the date is still unconfirmed
    pub fn date(&self) -> Option<(u32, u32)> {
        match (self.opted_out, self.alternative, self.month, self.day) {
            (false, None, Some(month), Some(day)) => Some((month, day)),
            _ => None,
        }
    }

    /// The two readings of an unconfirmed date, as stored then alternative
    pub fn unconfirmed(&self) -> Option<[(u32, u32); 2]> {
        match (self.opted_out, self.alternative, self.month, self.day) {
            (false, Some(alt), Some(month), Some(day)) => Some([(month, day), alt]),
            _ => None,
        }
    }
}

/// Which reminders a member gets by DM (table `reminders`, key `guild_id` + `user_id`)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reminders {
    pub guild_id: u64,
    pub user_id: u64,
    pub month: bool,
    pub week: bool,
    pub day: bool,
    pub updated_at: DateTime<Utc>,
}

impl Reminders {
    pub fn any(&self) -> bool {
        self.month || self.week || self.day
    }
}
