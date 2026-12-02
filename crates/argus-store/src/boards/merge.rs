//! The 3-way merge of a board: the exported base, the file as found and the truth. Per doc
//! (and per scalar field): changed on one side takes that side, changed on both takes the file.

use serde_json::{Map, Value};

/// The merged board and whether both sides changed the same thing differently.
#[derive(Debug, PartialEq)]
pub struct Merged {
    /// The result.
    pub board: Value,
    /// Both sides changed the same doc or field to different values (the file won).
    pub conflict: bool,
}

/// One value merged: `None` is absent (deleted, or never added). The flag marks a conflict.
fn pick(
    base: Option<&Value>,
    file: Option<&Value>,
    truth: Option<&Value>,
) -> (Option<Value>, bool) {
    if file == truth || truth == base {
        return (file.cloned(), false);
    }
    if file == base {
        return (truth.cloned(), false);
    }
    (file.cloned(), true)
}

/// Member keys in file order, then the ones only the truth has, in truth order.
fn keys<'a>(file: &'a Map<String, Value>, truth: &'a Map<String, Value>) -> Vec<&'a String> {
    let extra = truth.keys().filter(|k| !file.contains_key(*k));
    file.keys().chain(extra).collect()
}

fn merge_members(
    base: Option<&Map<String, Value>>,
    file: &Map<String, Value>,
    truth: &Map<String, Value>,
) -> (Map<String, Value>, bool) {
    let mut out = Map::new();
    let mut conflict = false;
    for key in keys(file, truth) {
        let (value, clash) = pick(
            base.and_then(|b| b.get(key)),
            file.get(key),
            truth.get(key),
        );
        conflict |= clash;
        if let Some(v) = value {
            out.insert(key.clone(), v);
        }
    }
    (out, conflict)
}

fn merge_field(
    base: Option<&Value>,
    file: Option<&Value>,
    truth: Option<&Value>,
) -> (Option<Value>, bool) {
    let base_is_fit = base.is_none_or(Value::is_object);
    match (file, truth) {
        (Some(Value::Object(f)), Some(Value::Object(t))) if base_is_fit => {
            let (members, conflict) = merge_members(base.and_then(Value::as_object), f, t);
            (Some(Value::Object(members)), conflict)
        }
        _ => pick(base, file, truth),
    }
}

/// Merges three boards; a board that is not an object counts as empty.
#[must_use]
pub fn merge(base: &Value, file: &Value, truth: &Value) -> Merged {
    let empty = Map::new();
    let base = base.as_object().unwrap_or(&empty);
    let file = file.as_object().unwrap_or(&empty);
    let truth = truth.as_object().unwrap_or(&empty);
    let mut board = Map::new();
    let mut conflict = false;
    for key in keys(file, truth) {
        let (value, clash) = merge_field(base.get(key), file.get(key), truth.get(key));
        conflict |= clash;
        if let Some(v) = value {
            board.insert(key.clone(), v);
        }
    }
    Merged {
        board: Value::Object(board),
        conflict,
    }
}
