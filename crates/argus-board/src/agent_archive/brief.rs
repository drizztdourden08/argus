//! The few fields of an archived agent that its readers filter on, kept typed so a pass over the
//! archive reads them without parsing any text: the ids and transcript a pass compares, the
//! status and stamps a filter decides from, and the flags that rank or hide a record.

use argus_core::js;
use serde_json::Value;

/// The text fields a brief keeps, in slot order.
const TEXT_KEYS: [&str; 8] = [
    "status",
    "thread",
    "transcriptFile",
    "claudeId",
    "hookId",
    "source",
    "finishedAt",
    "updatedAt",
];

/// The fields a brief keeps only as set or not, in bit order.
const FLAG_KEYS: [&str; 5] = [
    "leadBound",
    "archivedAt",
    "deletedAt",
    "duplicateOf",
    "lost",
];

/// The filter fields of one archived agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    id: Box<str>,
    texts: [Option<Box<str>>; TEXT_KEYS.len()],
    flags: u8,
}

fn slot_of(keys: &[&str], key: &str) -> Option<usize> {
    keys.iter().position(|k| *k == key)
}

impl Brief {
    /// The brief of a record kept under `id`. A text field keeps only a string value.
    #[must_use]
    pub fn of(id: &str, rec: &Value) -> Self {
        let texts = TEXT_KEYS.map(|key| rec.get(key).and_then(Value::as_str).map(Box::from));
        let flags = FLAG_KEYS
            .iter()
            .enumerate()
            .filter(|(_, key)| rec.get(**key).is_some_and(js::truthy))
            .fold(0u8, |bits, (at, _)| bits | (1 << at));
        Brief {
            id: id.into(),
            texts,
            flags,
        }
    }

    /// The id the board keeps the agent under.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// A string field of the record: `id`, or one of the text fields a brief keeps. `None` for
    /// any other field.
    #[must_use]
    pub fn text(&self, key: &str) -> Option<&str> {
        if key == "id" {
            return Some(&self.id);
        }
        self.texts[slot_of(&TEXT_KEYS, key)?].as_deref()
    }

    /// Whether a field the brief keeps is truthy the way the JavaScript reads it; false for any
    /// other field.
    #[must_use]
    pub fn is_set(&self, key: &str) -> bool {
        match slot_of(&FLAG_KEYS, key) {
            Some(bit) => self.flags & (1 << bit) != 0,
            None => self.text(key).is_some_and(|t| !t.is_empty()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample() -> Brief {
        let rec = json!({
            "id": "A-1", "status": "done", "transcriptFile": "a.jsonl", "claudeId": "abc",
            "hookId": "", "leadBound": true, "lost": false, "archivedAt": "2020-01-01", "task": "t"
        });
        Brief::of("A-1", &rec)
    }

    #[test]
    fn a_brief_answers_its_text_fields() {
        let brief = sample();
        assert_eq!(brief.id(), "A-1");
        assert_eq!(brief.text("id"), Some("A-1"));
        assert_eq!(brief.text("status"), Some("done"));
        assert_eq!(brief.text("hookId"), Some(""));
        assert_eq!(brief.text("thread"), None);
        assert_eq!(brief.text("task"), None);
    }

    #[test]
    fn a_brief_answers_its_flags() {
        let brief = sample();
        assert!(brief.is_set("leadBound"));
        assert!(brief.is_set("archivedAt"));
        assert!(!brief.is_set("lost"));
        assert!(!brief.is_set("deletedAt"));
        assert!(brief.is_set("claudeId"));
        assert!(!brief.is_set("hookId"));
    }

    #[test]
    fn a_text_field_that_is_not_a_string_is_left_out() {
        let brief = Brief::of("A-2", &json!({ "finishedAt": null, "status": 3 }));
        assert_eq!(brief.text("finishedAt"), None);
        assert_eq!(brief.text("status"), None);
        assert!(!brief.is_set("finishedAt"));
    }
}
