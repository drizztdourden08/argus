//! A board as rows: one field row per top-level key (its order and, for a scalar or an array,
//! its value) and one doc row per member of each top-level object (`agents/A-12`).

use serde_json::{Map, Value};

use crate::StoreError;

/// What a field row holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// A scalar, an array or null: the row holds the whole value.
    Value,
    /// An object: its members are doc rows and the row holds `{}`.
    Object,
}

impl FieldKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            FieldKind::Value => "value",
            FieldKind::Object => "object",
        }
    }

    pub(super) fn parse(text: &str) -> Result<Self, StoreError> {
        match text {
            "value" => Ok(FieldKind::Value),
            "object" => Ok(FieldKind::Object),
            other => Err(StoreError::bad(format!("unknown board field kind {other}"))),
        }
    }
}

/// One top-level key of a board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldRow {
    /// The key.
    pub field: String,
    /// Its position among the keys.
    pub ord: i64,
    /// Whether it is an object split into doc rows.
    pub kind: FieldKind,
    /// The value as compact JSON, or `{}` for an object.
    pub json: String,
}

/// One member of a top-level object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocRow {
    /// The top-level key.
    pub coll: String,
    /// The member key.
    pub id: String,
    /// Its position among the members.
    pub ord: i64,
    /// The member as compact JSON.
    pub json: String,
}

/// Every row of one board.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// The field rows, in key order.
    pub fields: Vec<FieldRow>,
    /// The doc rows, grouped by field, in member order.
    pub docs: Vec<DocRow>,
}

fn position(index: usize) -> i64 {
    i64::try_from(index).unwrap_or(i64::MAX)
}

fn doc_rows(coll: &str, members: &Map<String, Value>) -> Result<Vec<DocRow>, StoreError> {
    members
        .iter()
        .enumerate()
        .map(|(i, (id, value))| {
            Ok(DocRow {
                coll: coll.to_string(),
                id: id.clone(),
                ord: position(i),
                json: serde_json::to_string(value)?,
            })
        })
        .collect()
}

/// Splits a board into rows.
///
/// # Errors
/// The board is not a JSON object.
pub fn split(board: &Value) -> Result<Rows, StoreError> {
    let Some(map) = board.as_object() else {
        return Err(StoreError::bad("a board is a JSON object"));
    };
    let mut rows = Rows::default();
    for (i, (field, value)) in map.iter().enumerate() {
        let (kind, json) = match value {
            Value::Object(members) => {
                rows.docs.extend(doc_rows(field, members)?);
                (FieldKind::Object, "{}".to_string())
            }
            other => (FieldKind::Value, serde_json::to_string(other)?),
        };
        rows.fields.push(FieldRow {
            field: field.clone(),
            ord: position(i),
            kind,
            json,
        });
    }
    Ok(rows)
}

/// Rebuilds a board from its rows, whatever order they come in.
///
/// # Errors
/// A row holds invalid JSON, or a doc row names a field that is not an object.
pub fn join(mut rows: Rows) -> Result<Value, StoreError> {
    rows.fields.sort_by_key(|f| f.ord);
    rows.docs.sort_by_key(|d| d.ord);
    let mut map = Map::new();
    for f in &rows.fields {
        let value = match f.kind {
            FieldKind::Object => Value::Object(Map::new()),
            FieldKind::Value => serde_json::from_str(&f.json)?,
        };
        map.insert(f.field.clone(), value);
    }
    for d in &rows.docs {
        let Some(Value::Object(members)) = map.get_mut(&d.coll) else {
            return Err(StoreError::bad(format!("no object field {}", d.coll)));
        };
        members.insert(d.id.clone(), serde_json::from_str(&d.json)?);
    }
    Ok(Value::Object(map))
}
