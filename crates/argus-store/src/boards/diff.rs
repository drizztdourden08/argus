//! The rows that differ between two boards: what to write and what to delete.

use std::collections::HashMap;

use serde_json::Value;

use super::rows::{DocRow, FieldRow, Rows, split};
use crate::StoreError;

/// Rows to upsert (changed or added, a move counts as a change) and keys to delete.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RowDiff {
    /// Field rows to write.
    pub fields_put: Vec<FieldRow>,
    /// Fields that are gone.
    pub fields_gone: Vec<String>,
    /// Doc rows to write.
    pub docs_put: Vec<DocRow>,
    /// Docs that are gone, as (coll, id).
    pub docs_gone: Vec<(String, String)>,
}

impl RowDiff {
    /// Whether nothing differs.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.fields_put.is_empty()
            && self.fields_gone.is_empty()
            && self.docs_put.is_empty()
            && self.docs_gone.is_empty()
    }

    /// How many rows the diff writes or deletes.
    #[must_use]
    pub fn touched(&self) -> usize {
        self.fields_put.len() + self.fields_gone.len() + self.docs_put.len() + self.docs_gone.len()
    }
}

/// What changed between the rows of `before` and the rows of `after`.
#[must_use]
pub fn diff_rows(before: &Rows, after: &Rows) -> RowDiff {
    let old_fields: HashMap<&str, &FieldRow> = before
        .fields
        .iter()
        .map(|f| (f.field.as_str(), f))
        .collect();
    let new_fields: HashMap<&str, &FieldRow> =
        after.fields.iter().map(|f| (f.field.as_str(), f)).collect();
    let old_docs: HashMap<(&str, &str), &DocRow> = before
        .docs
        .iter()
        .map(|d| ((d.coll.as_str(), d.id.as_str()), d))
        .collect();
    let new_docs: HashMap<(&str, &str), &DocRow> = after
        .docs
        .iter()
        .map(|d| ((d.coll.as_str(), d.id.as_str()), d))
        .collect();
    RowDiff {
        fields_put: after
            .fields
            .iter()
            .filter(|f| old_fields.get(f.field.as_str()) != Some(f))
            .cloned()
            .collect(),
        fields_gone: before
            .fields
            .iter()
            .filter(|f| !new_fields.contains_key(f.field.as_str()))
            .map(|f| f.field.clone())
            .collect(),
        docs_put: after
            .docs
            .iter()
            .filter(|d| old_docs.get(&(d.coll.as_str(), d.id.as_str())) != Some(d))
            .cloned()
            .collect(),
        docs_gone: before
            .docs
            .iter()
            .filter(|d| !new_docs.contains_key(&(d.coll.as_str(), d.id.as_str())))
            .map(|d| (d.coll.clone(), d.id.clone()))
            .collect(),
    }
}

/// What changed between two boards (`None` is no board at all).
///
/// # Errors
/// A board is not a JSON object.
pub fn diff_boards(before: Option<&Value>, after: &Value) -> Result<RowDiff, StoreError> {
    let old = before.map(split).transpose()?.unwrap_or_default();
    Ok(diff_rows(&old, &split(after)?))
}
