//! The check of one Claude Code transcript: whether the file holds one readable, unambiguous
//! chat. Each line is read into the few fields the check needs, never into a whole JSON value,
//! so a transcript of hundreds of megabytes is checked in a small, constant amount of memory.

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader};
use std::marker::PhantomData;
use std::path::Path;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::read::is_uuid;

/// One value of a line: a string, an object, or anything else (which is read and dropped).
#[derive(Debug, Default)]
enum Slot<'a> {
    #[default]
    Other,
    Text(Cow<'a, str>),
    Object,
}

impl Slot<'_> {
    fn text(&self) -> Option<&str> {
        match self {
            Slot::Text(text) => Some(text.as_ref()),
            _ => None,
        }
    }
}

struct SlotVisitor<'a>(PhantomData<&'a ()>);

impl<'de: 'a, 'a> Visitor<'de> for SlotVisitor<'a> {
    type Value = Slot<'a>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Slot<'a>, E> {
        Ok(Slot::Text(Cow::Borrowed(v)))
    }

    fn visit_str<E>(self, v: &str) -> Result<Slot<'a>, E> {
        Ok(Slot::Text(Cow::Owned(v.to_owned())))
    }

    fn visit_string<E>(self, v: String) -> Result<Slot<'a>, E> {
        Ok(Slot::Text(Cow::Owned(v)))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Slot<'a>, E> {
        Ok(Slot::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Slot<'a>, E> {
        Ok(Slot::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Slot<'a>, E> {
        Ok(Slot::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Slot<'a>, E> {
        Ok(Slot::Other)
    }

    fn visit_unit<E>(self) -> Result<Slot<'a>, E> {
        Ok(Slot::Other)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Slot<'a>, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Slot::Other)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Slot<'a>, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Slot::Object)
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Slot<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SlotVisitor(PhantomData))
    }
}

/// The keys of a line the check reads.
enum Field {
    Kind,
    Session,
    Uuid,
    Parent,
    Message,
    Other,
}

struct FieldVisitor;

impl Visitor<'_> for FieldVisitor {
    type Value = Field;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }

    fn visit_str<E>(self, key: &str) -> Result<Field, E> {
        Ok(match key {
            "type" => Field::Kind,
            "sessionId" => Field::Session,
            "uuid" => Field::Uuid,
            "parentUuid" => Field::Parent,
            "message" => Field::Message,
            _ => Field::Other,
        })
    }
}

impl<'de> Deserialize<'de> for Field {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_identifier(FieldVisitor)
    }
}

/// A transcript line: a JSON object, read into the fields the check needs. A line that is not
/// an object does not read at all. Of a key given twice, the last one counts.
#[derive(Debug, Default)]
struct Line<'a> {
    kind: Slot<'a>,
    session: Slot<'a>,
    uuid: Slot<'a>,
    parent: Slot<'a>,
    message: Slot<'a>,
}

struct LineVisitor<'a>(PhantomData<&'a ()>);

impl<'de: 'a, 'a> Visitor<'de> for LineVisitor<'a> {
    type Value = Line<'a>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Line<'a>, A::Error> {
        let mut line = Line::default();
        while let Some(field) = map.next_key::<Field>()? {
            match field {
                Field::Kind => line.kind = map.next_value()?,
                Field::Session => line.session = map.next_value()?,
                Field::Uuid => line.uuid = map.next_value()?,
                Field::Parent => line.parent = map.next_value()?,
                Field::Message => line.message = map.next_value()?,
                Field::Other => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(line)
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Line<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(LineVisitor(PhantomData))
    }
}

impl Line<'_> {
    /// A user or assistant message; every other line is not part of the check.
    fn is_message(&self) -> bool {
        let message = matches!(self.kind.text(), Some("user" | "assistant"));
        message && matches!(self.message, Slot::Object)
    }
}

/// What the lines of one transcript add up to.
struct Walk<'a> {
    stem: &'a str,
    found_own: bool,
    inherited: Vec<String>,
    linked: bool,
}

impl<'a> Walk<'a> {
    fn new(stem: &'a str) -> Self {
        Walk {
            stem,
            found_own: false,
            inherited: Vec::new(),
            linked: false,
        }
    }

    /// Reads one trimmed line; false when it makes the whole file ambiguous or unreadable.
    fn check(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        serde_json::from_str::<Line>(text).is_ok_and(|line| self.accept(&line))
    }

    fn accept(&mut self, line: &Line) -> bool {
        if !line.is_message() {
            return true;
        }
        let session = line.session.text();
        if session == Some(self.stem) {
            self.found_own = true;
            let parent = line.parent.text();
            self.linked |= parent.is_some_and(|p| self.inherited.iter().any(|u| u == p));
            return true;
        }
        match (session, line.uuid.text()) {
            (Some(s), Some(u)) if !self.found_own && is_uuid(s) && is_uuid(u) => {
                self.inherited.push(u.to_owned());
                true
            }
            _ => false,
        }
    }

    fn valid(&self) -> bool {
        self.found_own && (self.inherited.is_empty() || self.linked)
    }
}

/// Accepts the messages of the chat itself, and a connected inherited prefix from a fork. A
/// foreign message after the chat's own, or a copied file that never links up, is ambiguous.
#[must_use]
pub fn valid_transcript(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut walk = Walk::new(stem);
    let mut reader = BufReader::new(file);
    let mut buf = String::new();
    loop {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => break,
            Ok(_) if walk.check(buf.trim()) => {}
            _ => return false,
        }
    }
    walk.valid()
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::valid_transcript;

    const OWN: &str = "33333333-3333-3333-3333-333333333333";
    const OTHER: &str = "44444444-4444-4444-4444-444444444444";
    const U1: &str = "55555555-5555-5555-5555-555555555555";
    const U2: &str = "66666666-6666-6666-6666-666666666666";

    fn own(uuid: &str, parent: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[]}},"sessionId":"{OWN}","uuid":"{uuid}","parentUuid":{parent}}}"#
        )
    }

    fn foreign(uuid: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":"hi"}},"sessionId":"{OTHER}","uuid":"{uuid}","parentUuid":null}}"#
        )
    }

    /// Whether a transcript of these lines, named for the chat `OWN`, is valid.
    fn valid(lines: &[&str]) -> bool {
        let dir = tempdir().unwrap();
        let path = dir.path().join(format!("{OWN}.jsonl"));
        std::fs::write(&path, lines.join("\n")).unwrap();
        valid_transcript(&path)
    }

    #[test]
    fn a_chat_of_its_own_messages_is_valid() {
        assert!(valid(&[
            &own(U1, "null"),
            "",
            &own(U2, &format!("\"{U1}\""))
        ]));
    }

    #[test]
    fn a_fork_needs_its_inherited_prefix_linked() {
        let linked = own(U2, &format!("\"{U1}\""));
        assert!(valid(&[&foreign(U1), &linked]));
        assert!(!valid(&[&foreign(U1), &own(U2, "null")]));
    }

    #[test]
    fn a_foreign_message_after_the_chats_own_is_ambiguous() {
        assert!(!valid(&[&own(U1, "null"), &foreign(U2)]));
    }

    #[test]
    fn a_foreign_message_needs_uuids_for_the_session_and_the_message() {
        let no_uuid =
            format!(r#"{{"type":"user","message":{{}},"sessionId":"{OTHER}","parentUuid":null}}"#);
        let bad_session = r#"{"type":"user","message":{},"sessionId":"x","uuid":"y"}"#;
        assert!(!valid(&[&no_uuid, &own(U1, "null")]));
        assert!(!valid(&[bad_session, &own(U1, "null")]));
    }

    #[test]
    fn lines_that_are_not_messages_are_skipped_whatever_their_shape() {
        let lines = [
            r#"{"type":5,"sessionId":"x","message":{}}"#,
            r#"{"type":["user"],"sessionId":"x","message":{}}"#,
            r#"{"type":"system","sessionId":"x","message":{}}"#,
            r#"{"type":"user","sessionId":"x","message":"text"}"#,
            r#"{"type":"user","sessionId":"x","message":[1,2]}"#,
            r#"{"type":"user","sessionId":"x"}"#,
            r#"{"summary":{"deep":[{"a":null,"b":1.5,"c":true}]}}"#,
        ];
        let own_line = own(U1, "null");
        let mut all: Vec<&str> = lines.to_vec();
        all.push(&own_line);
        assert!(valid(&all));
    }

    #[test]
    fn a_line_that_is_not_a_json_object_rejects_the_file() {
        let good = own(U1, "null");
        for bad in [
            "not json",
            "[1,2]",
            "42",
            "null",
            "\"text\"",
            r#"{"a":1} x"#,
            "{",
        ] {
            assert!(!valid(&[&good, bad]), "{bad}");
        }
    }

    #[test]
    fn keys_with_escapes_and_repeats_read_like_a_whole_value() {
        let escaped = format!(r#"{{"type":"user","message":{{}},"sessionId":"x","uuid":"{U1}"}}"#);
        let last_wins = format!(
            r#"{{"type":"user","type":"system","message":{{}},"sessionId":"x","uuid":"{U1}"}}"#
        );
        assert!(!valid(&[&escaped, &own(U2, "null")]));
        assert!(valid(&[&last_wins, &own(U2, "null")]));
    }

    #[test]
    fn a_file_with_no_message_of_its_own_or_no_lines_is_invalid() {
        assert!(!valid(&[]));
        assert!(!valid(&[&foreign(U1)]));
    }
}
