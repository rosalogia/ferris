//! Typed access to a module's tables, checked against their declarations ([`crate::schema`]).
//!
//! Items are any `Serialize`/`Deserialize` struct whose fields include the table's key
//! attributes. Keys are passed as the partition value, or a `(partition, sort)` tuple, using
//! integers, strings or Discord IDs:
//!
//! ```ignore
//! let users = ctx.table("users")?;
//! users.put(&user).await?;                                   // key read from the struct
//! let user: Option<User> = users.get((guild_id, user_id)).await?;
//! let everyone: Vec<User> = users.query(Query::new(guild_id)).await?;
//! let top: Vec<User> = users.query(Query::new(guild_id).index("by-streak").descending().limit(10)).await?;
//! ```
//!
//! For anything the helpers don't cover (update expressions, transactions), use
//! [`Table::client`] with [`Table::name`] and [`Table::key`].

use crate::{
    schema::{Attr, AttrType, TableDef},
    Result,
};
use aws_sdk_dynamodb::{error::ProvideErrorMetadata, types::AttributeValue, Client};
use serde::{de::DeserializeOwned, Serialize};
use serenity::model::id::{ChannelId, GuildId, MessageId, RoleId, UserId};
use std::{collections::HashMap, sync::Arc};

pub type Item = HashMap<String, AttributeValue>;

/// A value usable as (part of) a key
pub trait KeyValue {
    const TYPE: AttrType;
    fn into_attr(self) -> AttributeValue;
}

macro_rules! number_keys {
    ($($t:ty),*) => {$(
        impl KeyValue for $t {
            const TYPE: AttrType = AttrType::N;
            fn into_attr(self) -> AttributeValue {
                AttributeValue::N(self.to_string())
            }
        }
    )*};
}
number_keys!(u8, u16, u32, u64, i8, i16, i32, i64, usize, isize);

macro_rules! id_keys {
    ($($t:ty),*) => {$(
        impl KeyValue for $t {
            const TYPE: AttrType = AttrType::N;
            fn into_attr(self) -> AttributeValue {
                AttributeValue::N(self.get().to_string())
            }
        }
    )*};
}
id_keys!(GuildId, UserId, ChannelId, MessageId, RoleId);

impl KeyValue for String {
    const TYPE: AttrType = AttrType::S;
    fn into_attr(self) -> AttributeValue {
        AttributeValue::S(self)
    }
}

impl KeyValue for &str {
    const TYPE: AttrType = AttrType::S;
    fn into_attr(self) -> AttributeValue {
        AttributeValue::S(self.to_string())
    }
}

impl KeyValue for &String {
    const TYPE: AttrType = AttrType::S;
    fn into_attr(self) -> AttributeValue {
        AttributeValue::S(self.clone())
    }
}

impl KeyValue for Vec<u8> {
    const TYPE: AttrType = AttrType::B;
    fn into_attr(self) -> AttributeValue {
        AttributeValue::B(self.into())
    }
}

type TypedValue = (AttributeValue, AttrType);

fn typed<V: KeyValue>(value: V) -> TypedValue {
    (value.into_attr(), V::TYPE)
}

/// A primary key: a partition value, or a `(partition, sort)` tuple
pub trait IntoKey {
    #[doc(hidden)]
    fn into_parts(self) -> (TypedValue, Option<TypedValue>);
}

impl<P: KeyValue> IntoKey for P {
    fn into_parts(self) -> (TypedValue, Option<TypedValue>) {
        (typed(self), None)
    }
}

impl<P: KeyValue, S: KeyValue> IntoKey for (P, S) {
    fn into_parts(self) -> (TypedValue, Option<TypedValue>) {
        (typed(self.0), Some(typed(self.1)))
    }
}

/// A condition for [`Table::put_if`], with placeholders for names (`#n`) and values (`:v`).
/// Use `#name` placeholders for attribute names, since many common words (`name`, `user`,
/// `date`, `count`, `status`, …) are reserved in DynamoDB expressions.
///
/// ```ignore
/// Condition::new("#u = :read").name("#u", "updated_at").value(":read", read_updated_at)?
/// ```
#[derive(Debug, Clone, Default)]
pub struct Condition {
    expression: String,
    names: HashMap<String, String>,
    values: HashMap<String, AttributeValue>,
}

impl Condition {
    pub fn new(expression: impl Into<String>) -> Self {
        Self { expression: expression.into(), ..Default::default() }
    }

    pub fn name(mut self, placeholder: &str, attribute: &str) -> Self {
        self.names.insert(placeholder.to_string(), attribute.to_string());
        self
    }

    pub fn value(mut self, placeholder: &str, value: impl Serialize) -> Result<Self> {
        self.values.insert(placeholder.to_string(), serde_dynamo::to_attribute_value(value)?);
        Ok(self)
    }
}

#[derive(Debug, Clone)]
enum SortCondition {
    Eq(TypedValue),
    Lt(TypedValue),
    Le(TypedValue),
    Gt(TypedValue),
    Ge(TypedValue),
    Between(TypedValue, TypedValue),
    BeginsWith(String),
}

/// Items sharing a partition value, on the table or one of its indexes, in sort key order
#[derive(Debug, Clone)]
pub struct Query {
    index: Option<String>,
    partition: TypedValue,
    sort: Option<SortCondition>,
    descending: bool,
    limit: Option<usize>,
}

impl Query {
    pub fn new(partition: impl KeyValue) -> Self {
        Self { index: None, partition: typed(partition), sort: None, descending: false, limit: None }
    }

    /// Query a secondary index instead of the table
    pub fn index(mut self, name: impl Into<String>) -> Self {
        self.index = Some(name.into());
        self
    }

    pub fn sort_eq(mut self, value: impl KeyValue) -> Self {
        self.sort = Some(SortCondition::Eq(typed(value)));
        self
    }

    pub fn sort_lt(mut self, value: impl KeyValue) -> Self {
        self.sort = Some(SortCondition::Lt(typed(value)));
        self
    }

    pub fn sort_le(mut self, value: impl KeyValue) -> Self {
        self.sort = Some(SortCondition::Le(typed(value)));
        self
    }

    pub fn sort_gt(mut self, value: impl KeyValue) -> Self {
        self.sort = Some(SortCondition::Gt(typed(value)));
        self
    }

    pub fn sort_ge(mut self, value: impl KeyValue) -> Self {
        self.sort = Some(SortCondition::Ge(typed(value)));
        self
    }

    /// Sort key between `low` and `high`, inclusive
    pub fn sort_between<V: KeyValue>(mut self, low: V, high: V) -> Self {
        self.sort = Some(SortCondition::Between(typed(low), typed(high)));
        self
    }

    /// String sort key starting with `prefix`
    pub fn sort_begins_with(mut self, prefix: impl Into<String>) -> Self {
        self.sort = Some(SortCondition::BeginsWith(prefix.into()));
        self
    }

    /// Highest sort key first
    pub fn descending(mut self) -> Self {
        self.descending = true;
        self
    }

    /// Return at most `n` items
    pub fn limit(mut self, n: usize) -> Self {
        self.limit = Some(n);
        self
    }
}

/// One of a module's tables
#[derive(Clone)]
pub struct Table {
    client: Client,
    name: String,
    def: Arc<TableDef>,
}

impl Table {
    pub fn new(client: Client, name: String, def: Arc<TableDef>) -> Self {
        Self { client, name, def }
    }

    /// The raw DynamoDB client, for operations the helpers don't cover
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The deployed table name (`ferris-<module>.<table>`)
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The table's declaration
    pub fn def(&self) -> &TableDef {
        &self.def
    }

    /// The DynamoDB key for a primary key value, checked against the declaration
    pub fn key(&self, key: impl IntoKey) -> Result<Item> {
        let (partition, sort) = key.into_parts();
        let mut item = Item::new();
        item.insert(self.def.partition.name.clone(), self.check(&self.def.partition, partition)?);
        match (&self.def.sort, sort) {
            (Some(attr), Some(value)) => {
                item.insert(attr.name.clone(), self.check(attr, value)?);
            }
            (None, None) => {}
            (Some(attr), None) => {
                return Err(format!("Table {}: key needs a sort value for {:?}; pass a (partition, sort) tuple", self.def.name, attr.name).into());
            }
            (None, Some(_)) => {
                return Err(format!("Table {} has no sort key; pass only the partition value", self.def.name).into());
            }
        }
        Ok(item)
    }

    fn check(&self, attr: &Attr, (value, ty): TypedValue) -> Result<AttributeValue> {
        if ty != attr.ty {
            return Err(format!("Table {}: {:?} is declared {:?} but was given a {:?} value", self.def.name, attr.name, attr.ty, ty).into());
        }
        Ok(value)
    }

    /// Serialize a value into an item, checking its key attributes. Index key fields that are
    /// `None` are left out, so the item is simply absent from that index.
    pub fn item<T: Serialize>(&self, value: &T) -> Result<Item> {
        let mut item: Item = serde_dynamo::to_item(value)?;
        let table = &self.def.name;

        for attr in std::iter::once(&self.def.partition).chain(&self.def.sort) {
            match item.get(&attr.name) {
                Some(v) if type_of(v) == Some(attr.ty) => {}
                Some(v) => return Err(format!("Table {table}: key {:?} must be {:?}, found {v:?}", attr.name, attr.ty).into()),
                None => return Err(format!("Table {table}: item has no key attribute {:?}", attr.name).into()),
            }
        }
        for index in &self.def.indexes {
            for attr in std::iter::once(&index.partition).chain(&index.sort) {
                match item.get(&attr.name) {
                    Some(AttributeValue::Null(_)) => {
                        item.remove(&attr.name);
                    }
                    Some(v) if type_of(v) != Some(attr.ty) => {
                        return Err(format!("Table {table}: index {:?} key {:?} must be {:?}, found {v:?}", index.name, attr.name, attr.ty).into());
                    }
                    _ => {}
                }
            }
        }
        Ok(item)
    }

    pub async fn get<T: DeserializeOwned>(&self, key: impl IntoKey) -> Result<Option<T>> {
        let output = self.client
            .get_item()
            .table_name(&self.name)
            .set_key(Some(self.key(key)?))
            .send()
            .await?;
        output.item.map(|item| Ok(serde_dynamo::from_item(item)?)).transpose()
    }

    /// Create or replace an item
    pub async fn put<T: Serialize>(&self, value: &T) -> Result<()> {
        self.client
            .put_item()
            .table_name(&self.name)
            .set_item(Some(self.item(value)?))
            .send()
            .await?;
        Ok(())
    }

    /// Create an item only if none exists with its key. Returns false if one did.
    pub async fn put_new<T: Serialize>(&self, value: &T) -> Result<bool> {
        let condition = Condition::new("attribute_not_exists(#pk)").name("#pk", &self.def.partition.name);
        self.put_if(value, condition).await
    }

    /// Create or replace an item only if `condition` holds for the existing item (or its
    /// absence). Returns false if it didn't. E.g. optimistic locking:
    ///
    /// ```ignore
    /// let saved = users.put_if(&user, Condition::new("#u = :read")
    ///     .name("#u", "updated_at").value(":read", read_updated_at)?).await?;
    /// ```
    pub async fn put_if<T: Serialize>(&self, value: &T, condition: Condition) -> Result<bool> {
        let result = self.client
            .put_item()
            .table_name(&self.name)
            .set_item(Some(self.item(value)?))
            .condition_expression(condition.expression)
            .set_expression_attribute_names((!condition.names.is_empty()).then_some(condition.names))
            .set_expression_attribute_values((!condition.values.is_empty()).then_some(condition.values))
            .send()
            .await;
        match result {
            Ok(_) => Ok(true),
            Err(e) if is_condition_failed(&e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn delete(&self, key: impl IntoKey) -> Result<()> {
        self.client
            .delete_item()
            .table_name(&self.name)
            .set_key(Some(self.key(key)?))
            .send()
            .await?;
        Ok(())
    }

    /// Items matching a query, following pagination
    pub async fn query<T: DeserializeOwned>(&self, query: Query) -> Result<Vec<T>> {
        let (partition_attr, sort_attr) = match &query.index {
            Some(name) => {
                let index = self.def.find_index(name)
                    .ok_or_else(|| format!("Table {} has no index {name:?}", self.def.name))?;
                (&index.partition, index.sort.as_ref())
            }
            None => (&self.def.partition, self.def.sort.as_ref()),
        };

        let mut names = HashMap::from([("#p".to_string(), partition_attr.name.clone())]);
        let mut values = HashMap::from([(":p".to_string(), self.check(partition_attr, query.partition)?)]);
        let mut expression = "#p = :p".to_string();

        if let Some(condition) = query.sort {
            let attr = sort_attr.ok_or_else(|| format!("Table {}: sort condition on a key without a sort attribute", self.def.name))?;
            names.insert("#s".to_string(), attr.name.clone());
            let mut value = |placeholder: &str, v: TypedValue| -> Result<()> {
                values.insert(placeholder.to_string(), self.check(attr, v)?);
                Ok(())
            };
            let sort_expression = match condition {
                SortCondition::Eq(v) => { value(":s", v)?; "#s = :s" }
                SortCondition::Lt(v) => { value(":s", v)?; "#s < :s" }
                SortCondition::Le(v) => { value(":s", v)?; "#s <= :s" }
                SortCondition::Gt(v) => { value(":s", v)?; "#s > :s" }
                SortCondition::Ge(v) => { value(":s", v)?; "#s >= :s" }
                SortCondition::Between(low, high) => {
                    value(":s", low)?;
                    value(":s2", high)?;
                    "#s BETWEEN :s AND :s2"
                }
                SortCondition::BeginsWith(prefix) => {
                    value(":s", (AttributeValue::S(prefix), AttrType::S))?;
                    "begins_with(#s, :s)"
                }
            };
            expression = format!("{expression} AND {sort_expression}");
        }

        let mut results = Vec::new();
        let mut start_key: Option<Item> = None;
        loop {
            let remaining = query.limit.map(|limit| limit - results.len());
            let output = self.client
                .query()
                .table_name(&self.name)
                .set_index_name(query.index.clone())
                .key_condition_expression(&expression)
                .set_expression_attribute_names(Some(names.clone()))
                .set_expression_attribute_values(Some(values.clone()))
                .scan_index_forward(!query.descending)
                .set_limit(remaining.map(|n| n.min(i32::MAX as usize) as i32))
                .set_exclusive_start_key(start_key)
                .send()
                .await?;

            for item in output.items.unwrap_or_default() {
                results.push(serde_dynamo::from_item(item)?);
            }
            match output.last_evaluated_key {
                Some(key) if query.limit.is_none_or(|limit| results.len() < limit) => start_key = Some(key),
                _ => return Ok(results),
            }
        }
    }

    /// Every item in the table. Reads (and is billed for) the whole table, so prefer a query
    /// or an index for anything that runs often on a large table.
    pub async fn scan<T: DeserializeOwned>(&self) -> Result<Vec<T>> {
        let mut results = Vec::new();
        let mut start_key: Option<Item> = None;
        loop {
            let output = self.client
                .scan()
                .table_name(&self.name)
                .set_exclusive_start_key(start_key)
                .send()
                .await?;
            for item in output.items.unwrap_or_default() {
                results.push(serde_dynamo::from_item(item)?);
            }
            match output.last_evaluated_key {
                Some(key) => start_key = Some(key),
                None => return Ok(results),
            }
        }
    }
}

fn type_of(value: &AttributeValue) -> Option<AttrType> {
    match value {
        AttributeValue::S(_) => Some(AttrType::S),
        AttributeValue::N(_) => Some(AttrType::N),
        AttributeValue::B(_) => Some(AttrType::B),
        _ => None,
    }
}

/// Whether a DynamoDB request failed because its condition expression didn't hold
pub fn is_condition_failed(error: &impl ProvideErrorMetadata) -> bool {
    error.code() == Some("ConditionalCheckFailedException")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::IndexDef;
    use serde::Deserialize;

    fn table() -> Table {
        let config = aws_sdk_dynamodb::Config::builder()
            .behavior_version(aws_sdk_dynamodb::config::BehaviorVersion::latest())
            .build();
        let def = TableDef::new("scores", Attr::number("guild_id"))
            .sort(Attr::number("user_id"))
            .index(IndexDef::new("by-team", Attr::string("team")).sort(Attr::number("points")));
        Table::new(Client::from_conf(config), "ferris-demo.scores".into(), Arc::new(def))
    }

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Score {
        guild_id: u64,
        user_id: u64,
        points: u32,
        team: Option<String>,
    }

    #[test]
    fn keys_are_checked_against_the_schema() {
        let t = table();
        let key = t.key((GuildId::new(1), 2u64)).unwrap();
        assert_eq!(key["guild_id"], AttributeValue::N("1".into()));
        assert_eq!(key["user_id"], AttributeValue::N("2".into()));

        assert!(t.key(1u64).is_err(), "missing sort value");
        assert!(t.key(("1", 2u64)).is_err(), "string for a number key");
    }

    #[test]
    fn items_carry_their_own_keys() {
        let t = table();
        let item = t.item(&Score { guild_id: 1, user_id: 2, points: 3, team: Some("red".into()) }).unwrap();
        assert_eq!(item["team"], AttributeValue::S("red".into()));

        // A None index key is left out (sparse index) rather than written as NULL, which
        // DynamoDB would reject
        let item = t.item(&Score { guild_id: 1, user_id: 2, points: 3, team: None }).unwrap();
        assert!(!item.contains_key("team"));

        #[derive(Serialize)]
        struct Wrong {
            guild_id: String,
            user_id: u64,
        }
        assert!(t.item(&Wrong { guild_id: "1".into(), user_id: 2 }).is_err());

        #[derive(Serialize)]
        struct Missing {
            guild_id: u64,
        }
        assert!(t.item(&Missing { guild_id: 1 }).is_err());
    }
}
