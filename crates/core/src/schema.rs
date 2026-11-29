//! Table declarations. A module lists its DynamoDB tables in [`crate::Module::tables`], and
//! `cargo run --bin gen-template` turns them into CloudFormation in `template.yaml`. The
//! same declarations tell the store which attributes are keys, so key mistakes show up as clear
//! errors instead of DynamoDB validation failures.
//!
//! ```ignore
//! TableDef::new("scores", Attr::number("guild_id"))
//!     .sort(Attr::number("user_id"))
//!     .index(IndexDef::new("by-points", Attr::number("guild_id")).sort(Attr::number("points")))
//!     .ttl("expires_at")
//! ```
//!
//! A table's primary key can't change once it's deployed (the deploy fails rather than lose
//! data). Indexes can be added and removed later, but only one per table per deploy.

use crate::Result;
use std::collections::HashMap;

/// DynamoDB scalar types usable in keys
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttrType {
    /// String
    S,
    /// Number (any integer type, or Discord IDs)
    N,
    /// Binary (`Vec<u8>`)
    B,
}

impl AttrType {
    fn code(self) -> &'static str {
        match self {
            AttrType::S => "S",
            AttrType::N => "N",
            AttrType::B => "B",
        }
    }
}

/// A key attribute: its name in your struct (after serde renames) and its type
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub ty: AttrType,
}

impl Attr {
    pub fn string(name: impl Into<String>) -> Self {
        Self { name: name.into(), ty: AttrType::S }
    }

    pub fn number(name: impl Into<String>) -> Self {
        Self { name: name.into(), ty: AttrType::N }
    }

    pub fn binary(name: impl Into<String>) -> Self {
        Self { name: name.into(), ty: AttrType::B }
    }
}

/// Which attributes a secondary index copies from the table
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Projection {
    /// Every attribute (the default): queries on the index return whole items
    All,
    /// Only the table and index keys
    KeysOnly,
    /// The keys plus these attributes
    Include(Vec<String>),
}

/// A global secondary index: another way to look items up, with its own key. Items missing
/// the index's key attributes (e.g. `None` fields) are simply left out of the index, which
/// makes for cheap "sparse" indexes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDef {
    pub name: String,
    pub partition: Attr,
    pub sort: Option<Attr>,
    pub projection: Projection,
}

impl IndexDef {
    pub fn new(name: impl Into<String>, partition: Attr) -> Self {
        Self { name: name.into(), partition, sort: None, projection: Projection::All }
    }

    pub fn sort(mut self, sort: Attr) -> Self {
        self.sort = Some(sort);
        self
    }

    pub fn projection(mut self, projection: Projection) -> Self {
        self.projection = projection;
        self
    }
}

/// A DynamoDB table owned by a module
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDef {
    /// Name within the module (e.g. `"users"`); deployed as `ferris-<module>.<name>`
    pub name: String,
    pub partition: Attr,
    pub sort: Option<Attr>,
    pub indexes: Vec<IndexDef>,
    /// Attribute holding a Unix timestamp (seconds, a number) after which DynamoDB deletes the
    /// item, usually within a day or two
    pub ttl: Option<String>,
}

impl TableDef {
    pub fn new(name: impl Into<String>, partition: Attr) -> Self {
        Self { name: name.into(), partition, sort: None, indexes: Vec::new(), ttl: None }
    }

    pub fn sort(mut self, sort: Attr) -> Self {
        self.sort = Some(sort);
        self
    }

    pub fn index(mut self, index: IndexDef) -> Self {
        self.indexes.push(index);
        self
    }

    pub fn ttl(mut self, attribute: impl Into<String>) -> Self {
        self.ttl = Some(attribute.into());
        self
    }

    pub fn find_index(&self, name: &str) -> Option<&IndexDef> {
        self.indexes.iter().find(|i| i.name == name)
    }

    /// Every key attribute of the table and its indexes
    pub(crate) fn key_attrs(&self) -> impl Iterator<Item = &Attr> {
        std::iter::once(&self.partition)
            .chain(&self.sort)
            .chain(self.indexes.iter().flat_map(|i| std::iter::once(&i.partition).chain(&i.sort)))
    }

    /// Check the declaration against DynamoDB's and ferris's rules
    pub fn validate(&self) -> Result<()> {
        let table = &self.name;
        if !valid_identifier(table, 1, 32, false) {
            return Err(format!("Table name {table:?} must be 1-32 lowercase letters, digits, '-' or '_'").into());
        }

        // An attribute can only have one type across the table's keys and indexes
        let mut types: HashMap<&str, AttrType> = HashMap::new();
        for attr in self.key_attrs() {
            if !valid_identifier(&attr.name, 1, 64, true) {
                return Err(format!("Table {table:?}: attribute {:?} must be 1-64 letters, digits or '_'", attr.name).into());
            }
            if let Some(previous) = types.insert(&attr.name, attr.ty) {
                if previous != attr.ty {
                    return Err(format!("Table {table:?}: attribute {:?} is used as both {previous:?} and {:?}", attr.name, attr.ty).into());
                }
            }
        }
        if self.sort.as_ref().is_some_and(|s| s.name == self.partition.name) {
            return Err(format!("Table {table:?}: partition and sort keys must be different attributes").into());
        }

        if self.indexes.len() > 20 {
            return Err(format!("Table {table:?} has more than 20 indexes").into());
        }
        let mut index_names = std::collections::HashSet::new();
        for index in &self.indexes {
            if !valid_identifier(&index.name, 3, 64, false) {
                return Err(format!("Table {table:?}: index name {:?} must be 3-64 lowercase letters, digits, '-' or '_'", index.name).into());
            }
            if !index_names.insert(&index.name) {
                return Err(format!("Table {table:?} has two indexes named {:?}", index.name).into());
            }
            if let Projection::Include(attrs) = &index.projection {
                if attrs.is_empty() || attrs.iter().any(|a| !valid_identifier(a, 1, 64, true)) {
                    return Err(format!("Table {table:?}: index {:?} must include valid attribute names", index.name).into());
                }
            }
        }

        if let Some(ttl) = &self.ttl {
            if !valid_identifier(ttl, 1, 64, true) {
                return Err(format!("Table {table:?}: TTL attribute {ttl:?} must be letters, digits or '_'").into());
            }
            if types.contains_key(ttl.as_str()) {
                return Err(format!("Table {table:?}: TTL attribute {ttl:?} can't also be a key").into());
            }
        }

        Ok(())
    }
}

fn valid_identifier(s: &str, min: usize, max: usize, attribute: bool) -> bool {
    (min..=max).contains(&s.len())
        && s.chars().all(|c| {
            if attribute {
                c.is_ascii_alphanumeric() || c == '_'
            } else {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
            }
        })
}

/// The deployed name of a module's table, given the stack's prefix (`"ferris-"`). Module and
/// table names can't contain '.', so `<module>.` uniquely identifies a module's tables (IAM
/// policies match `ferris-<module>.*`).
pub fn table_name(prefix: &str, module: &str, table: &str) -> String {
    format!("{prefix}{module}.{table}")
}

/// CloudFormation logical ID of a table: "checkin" + "users" → "CheckinUsersTable"
pub fn logical_id(module: &str, table: &str) -> String {
    let mut id = String::new();
    for part in module.split(['-', '_']).chain(table.split(['-', '_'])) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            id.extend(first.to_uppercase());
            id.push_str(chars.as_str());
        }
    }
    id.push_str("Table");
    id
}

/// CloudFormation resources (YAML, indented for the template's `Resources:` section) for the
/// given `(module, table)` declarations
pub fn cloudformation(tables: &[(&str, &TableDef)]) -> Result<String> {
    let mut out = String::new();
    let mut seen = HashMap::new();

    for (module, table) in tables {
        let id = logical_id(module, &table.name);
        if let Some(other) = seen.insert(id.clone(), format!("{module}.{}", table.name)) {
            return Err(format!("Tables {other} and {module}.{} would both be named {id} in the template", table.name).into());
        }

        let mut definitions: Vec<&Attr> = Vec::new();
        for attr in table.key_attrs() {
            if !definitions.iter().any(|a| a.name == attr.name) {
                definitions.push(attr);
            }
        }

        let line = |out: &mut String, indent: usize, text: &str| {
            out.push_str(&" ".repeat(indent));
            out.push_str(text);
            out.push('\n');
        };
        let key_schema = |out: &mut String, indent: usize, partition: &Attr, sort: &Option<Attr>| {
            line(out, indent, "KeySchema:");
            line(out, indent + 2, &format!("- AttributeName: {}", partition.name));
            line(out, indent + 4, "KeyType: HASH");
            if let Some(sort) = sort {
                line(out, indent + 2, &format!("- AttributeName: {}", sort.name));
                line(out, indent + 4, "KeyType: RANGE");
            }
        };

        line(&mut out, 2, &format!("{id}:"));
        line(&mut out, 4, "Type: AWS::DynamoDB::Table");
        line(&mut out, 4, "DeletionPolicy: Retain");
        line(&mut out, 4, "UpdateReplacePolicy: Retain");
        line(&mut out, 4, "Properties:");
        line(&mut out, 6, &format!("TableName: !Sub ${{AWS::StackName}}-{module}.{}", table.name));
        line(&mut out, 6, "BillingMode: PAY_PER_REQUEST");
        line(&mut out, 6, "DeletionProtectionEnabled: true");
        line(&mut out, 6, "PointInTimeRecoverySpecification:");
        line(&mut out, 8, "PointInTimeRecoveryEnabled: true");
        line(&mut out, 6, "AttributeDefinitions:");
        for attr in definitions {
            line(&mut out, 8, &format!("- AttributeName: {}", attr.name));
            line(&mut out, 10, &format!("AttributeType: {}", attr.ty.code()));
        }
        key_schema(&mut out, 6, &table.partition, &table.sort);

        if !table.indexes.is_empty() {
            line(&mut out, 6, "GlobalSecondaryIndexes:");
            for index in &table.indexes {
                line(&mut out, 8, &format!("- IndexName: {}", index.name));
                key_schema(&mut out, 10, &index.partition, &index.sort);
                line(&mut out, 10, "Projection:");
                match &index.projection {
                    Projection::All => line(&mut out, 12, "ProjectionType: ALL"),
                    Projection::KeysOnly => line(&mut out, 12, "ProjectionType: KEYS_ONLY"),
                    Projection::Include(attrs) => {
                        line(&mut out, 12, "ProjectionType: INCLUDE");
                        line(&mut out, 12, &format!("NonKeyAttributes: [{}]", attrs.join(", ")));
                    }
                }
            }
        }

        if let Some(ttl) = &table.ttl {
            line(&mut out, 6, "TimeToLiveSpecification:");
            line(&mut out, 8, &format!("AttributeName: {ttl}"));
            line(&mut out, 8, "Enabled: true");
        }

        line(&mut out, 6, "Tags:");
        line(&mut out, 8, "- Key: ferris:module");
        line(&mut out, 10, &format!("Value: {module}"));
        out.push('\n');
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scores() -> TableDef {
        TableDef::new("scores", Attr::number("guild_id"))
            .sort(Attr::number("user_id"))
            .index(IndexDef::new("by-points", Attr::number("guild_id")).sort(Attr::number("points")))
            .ttl("expires_at")
    }

    #[test]
    fn valid_tables_pass() {
        scores().validate().unwrap();
        TableDef::new("kv", Attr::string("key")).validate().unwrap();
    }

    #[test]
    fn invalid_tables_fail() {
        let conflicting_types = scores().index(IndexDef::new("by-user", Attr::string("user_id")));
        assert!(conflicting_types.validate().is_err());
        assert!(TableDef::new("Bad.Name", Attr::string("k")).validate().is_err());
        assert!(TableDef::new("t", Attr::string("k")).sort(Attr::number("k")).validate().is_err());
        assert!(TableDef::new("t", Attr::string("k")).ttl("k").validate().is_err());
        assert!(TableDef::new("t", Attr::string("bad-attr")).validate().is_err());
        let duplicate = TableDef::new("t", Attr::string("k"))
            .index(IndexDef::new("idx", Attr::string("a")))
            .index(IndexDef::new("idx", Attr::string("b")));
        assert!(duplicate.validate().is_err());
    }

    #[test]
    fn logical_ids_are_camel_case() {
        assert_eq!(logical_id("checkin", "users"), "CheckinUsersTable");
        assert_eq!(logical_id("dice-roller", "roll_log"), "DiceRollerRollLogTable");
    }

    #[test]
    fn renders_cloudformation() {
        let yaml = cloudformation(&[("dice", &scores())]).unwrap();
        assert!(yaml.starts_with("  DiceScoresTable:\n"));
        assert!(yaml.contains("TableName: !Sub ${AWS::StackName}-dice.scores"));
        // guild_id is defined once even though both the table and the index use it
        assert_eq!(yaml.matches("- AttributeName: guild_id\n          AttributeType: N").count(), 1);
        assert!(yaml.contains("- IndexName: by-points"));
        assert!(yaml.contains("AttributeName: expires_at"));
    }

    #[test]
    fn rejects_logical_id_collisions() {
        let t = TableDef::new("c", Attr::string("k"));
        let u = TableDef::new("b-c", Attr::string("k"));
        assert!(cloudformation(&[("a-b", &t), ("a", &u)]).is_err());
    }
}
