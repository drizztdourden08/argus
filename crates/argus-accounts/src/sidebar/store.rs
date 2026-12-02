//! The real [`SidebarStore`]: the Desktop app's `Local Storage\leveldb` folder. A read works on
//! a copy of the folder so Claude may be running; a write goes to the live folder and is refused
//! while the app holds its `LOCK`.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use argus_core::clock::now_ms;
use rusty_leveldb::{DB, LdbIterator, Options};
use serde_json::Value;

use super::SidebarKeys;
use super::flags::put_flags;
use crate::ports::SidebarStore;
use crate::types::Scope;

/// The prefix of every key the claude.ai origin owns in the store.
pub const KEY_PREFIX: &[u8] = b"_https://claude.ai\x00\x01";
/// The three key names, in the order of [`SidebarKeys::encodings`].
pub const KEY_NAMES: [&str; 3] = [
    "LSS-persisted.dframe-code-sections",
    "LSS-persisted.dframe-group-scopes",
    "dframe-store",
];

/// Why a write is refused when the live keys are not the scanned ones.
pub const CHANGED: &str = "folders changed since the scan; run the sync again";

pub(super) const UTF16: u8 = 0;
pub(super) const LATIN1: u8 = 1;

/// Splits a stored value into its encoding byte and the JSON it holds.
///
/// # Errors
/// On an empty value, an unknown encoding byte, bad UTF-16 or bad JSON.
pub fn decode_value(raw: &[u8]) -> Result<(u8, Value), String> {
    let (&enc, body) = raw.split_first().ok_or("empty stored value")?;
    let text = match enc {
        UTF16 => {
            if body.len() % 2 != 0 {
                return Err("UTF-16 value has an odd length".into());
            }
            let units: Vec<u16> = body
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).map_err(|e| format!("bad UTF-16 value: {e}"))?
        }
        LATIN1 => body.iter().map(|&b| char::from(b)).collect(),
        other => return Err(format!("unknown value encoding byte {other}")),
    };
    let json = serde_json::from_str(&text).map_err(|e| format!("bad JSON in value: {e}"))?;
    Ok((enc, json))
}

/// Writes JSON as a stored value with the given encoding byte. Under Latin-1 a character
/// above U+00FF is written as a JSON `\u` escape, so any text fits.
///
/// # Errors
/// On an unknown encoding byte.
pub fn encode_value(enc: u8, json: &Value) -> Result<Vec<u8>, String> {
    let text = json.to_string();
    let mut out = vec![enc];
    match enc {
        UTF16 => {
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
        }
        LATIN1 => {
            for c in text.chars() {
                if let Ok(b) = u8::try_from(u32::from(c)) {
                    out.push(b);
                } else {
                    let mut buf = [0u16; 2];
                    for unit in c.encode_utf16(&mut buf) {
                        out.extend_from_slice(format!("\\u{unit:04x}").as_bytes());
                    }
                }
            }
        }
        other => return Err(format!("unknown value encoding byte {other}")),
    }
    Ok(out)
}

/// Sets the wrapper's `timestamp` to `now_ms` when it has one.
pub fn bump_timestamp(wrapper: &mut Value, now_ms: i64) {
    if let Some(slot) = wrapper.get_mut("timestamp") {
        *slot = Value::from(now_ms);
    }
}

pub(super) fn full_key(name: &str) -> Vec<u8> {
    let mut k = KEY_PREFIX.to_vec();
    k.extend_from_slice(name.as_bytes());
    k
}

/// The three keys from their stored values, in the order of [`KEY_NAMES`].
///
/// # Errors
/// When a value is missing or does not decode.
pub fn keys_from_raw(found: Vec<Option<Vec<u8>>>) -> Result<SidebarKeys, String> {
    let mut parts: Vec<(u8, Value)> = Vec::with_capacity(KEY_NAMES.len());
    for (name, raw) in KEY_NAMES.iter().zip(found) {
        let raw = raw.ok_or_else(|| format!("the store has no `{name}` key"))?;
        parts.push(decode_value(&raw).map_err(|e| format!("{name}: {e}"))?);
    }
    let (e2, dframe_store) = parts.remove(2);
    let (e1, group_scopes) = parts.remove(1);
    let (e0, code_sections) = parts.remove(0);
    Ok(SidebarKeys {
        code_sections,
        group_scopes,
        dframe_store,
        encodings: [e0, e1, e2],
    })
}

/// The three keys encoded for the store, their wrapper timestamps set to `now_ms`, each with
/// its key name.
///
/// # Errors
/// When a value does not encode.
pub fn stamped_raw(
    keys: &SidebarKeys,
    now_ms: i64,
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut stamped = keys.clone();
    bump_timestamp(&mut stamped.code_sections, now_ms);
    bump_timestamp(&mut stamped.group_scopes, now_ms);
    bump_timestamp(&mut stamped.dframe_store, now_ms);
    let values = [
        &stamped.code_sections,
        &stamped.group_scopes,
        &stamped.dframe_store,
    ];
    KEY_NAMES
        .iter()
        .zip(values)
        .zip(stamped.encodings)
        .map(|((name, value), enc)| Ok((*name, encode_value(enc, value)?)))
        .collect()
}

/// Writes the three keys into an open store.
///
/// # Errors
/// When a value does not encode or a write fails.
pub fn put_stamped(db: &mut DB, keys: &SidebarKeys, now_ms: i64) -> Result<(), String> {
    for (name, raw) in stamped_raw(keys, now_ms)? {
        db.put(&full_key(name), &raw)
            .map_err(|e| format!("cannot write `{name}`: {e}"))?;
    }
    Ok(())
}

fn open_db(dir: &Path) -> Result<DB, String> {
    let opt = Options {
        create_if_missing: false,
        ..Options::default()
    };
    DB::open(dir, opt).map_err(|e| format!("cannot open the sidebar store {}: {e}", dir.display()))
}

/// Reads the three keys by walking the store. A point lookup consults the tables' bloom
/// filters, whose policy Chromium sets differently, so after the app compacts its store a
/// lookup can miss a key that is there; a full walk never does.
fn load_keys(db: &mut DB) -> Result<SidebarKeys, String> {
    let wanted: Vec<Vec<u8>> = KEY_NAMES.iter().map(|n| full_key(n)).collect();
    let mut found: Vec<Option<Vec<u8>>> = vec![None; wanted.len()];
    let mut iter = db
        .new_iter()
        .map_err(|e| format!("cannot walk the sidebar store: {e}"))?;
    while let Some((key, value)) = iter.next() {
        if let Some(i) = wanted.iter().position(|w| *w == key) {
            found[i] = Some(value);
        }
    }
    keys_from_raw(found)
}

/// A temporary copy of the live folder, removed when dropped.
struct TempCopy(PathBuf);

impl TempCopy {
    fn of(live: &Path) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("argus-sidebar-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).map_err(|e| format!("cannot make a temp folder: {e}"))?;
        let copy = Self(dir);
        copy.fill(live)?;
        Ok(copy)
    }

    fn fill(&self, live: &Path) -> Result<(), String> {
        let entries = fs::read_dir(live)
            .map_err(|e| format!("cannot read the sidebar store {}: {e}", live.display()))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == "LOCK" || !entry.path().is_file() {
                continue;
            }
            fs::copy(entry.path(), self.0.join(&name))
                .map_err(|e| format!("cannot copy {}: {e}", name.to_string_lossy()))?;
        }
        Ok(())
    }
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn open_exclusive(lock: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(lock)
}

#[cfg(not(windows))]
fn open_exclusive(lock: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(lock)
}

/// Refuses when another process holds the folder's `LOCK`: an exclusive open of it then fails.
pub(crate) fn ensure_unlocked(dir: &Path) -> Result<(), String> {
    match open_exclusive(&dir.join("LOCK")) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Claude Desktop holds the sidebar store ({e}); close it and try again"
        )),
    }
}

/// The `LevelDB` folder of the sidebar under a Desktop app data folder.
pub(crate) fn store_dir(app_data: &Path) -> PathBuf {
    app_data.join("Local Storage").join("leveldb")
}

/// The sidebar store of one Desktop app data folder.
pub struct LevelDbSidebar {
    dir: PathBuf,
}

impl LevelDbSidebar {
    /// The store under `<app data>\Local Storage\leveldb`.
    #[must_use]
    pub fn new(app_data: &Path) -> Self {
        Self::at(store_dir(app_data))
    }

    /// The store in the `LevelDB` folder `dir` itself.
    #[must_use]
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The three keys, read from a copy of the folder.
    ///
    /// # Errors
    /// When the folder cannot be copied or opened, or a key is missing or unreadable.
    pub fn read_keys(&self) -> Result<SidebarKeys, String> {
        let copy = TempCopy::of(&self.dir)?;
        let mut db = open_db(&copy.0)?;
        let keys = load_keys(&mut db)?;
        db.close()
            .map_err(|e| format!("cannot close the copy: {e}"))?;
        Ok(keys)
    }

    /// Writes the three keys to the live folder. Their wrapper timestamps become now and each
    /// value keeps its encoding byte. `scanned` is what the plan was made from: the live keys
    /// are read again first and the write is refused when they differ from it.
    ///
    /// # Errors
    /// When Claude holds the store's lock, the live keys changed since the scan, or on any
    /// read or write failure.
    pub fn write_keys(
        &self,
        keys: &SidebarKeys,
        scanned: &SidebarKeys,
        target: Option<&Scope>,
    ) -> Result<(), String> {
        ensure_unlocked(&self.dir)?;
        let mut db = open_db(&self.dir)?;
        if load_keys(&mut db)? != *scanned {
            let _ = db.close();
            return Err(CHANGED.to_owned());
        }
        put_stamped(&mut db, keys, now_ms())?;
        if let Some(target) = target {
            put_flags(&mut db, target)?;
        }
        db.flush()
            .map_err(|e| format!("cannot flush the store: {e}"))?;
        db.close()
            .map_err(|e| format!("cannot close the store: {e}"))
    }
}

impl SidebarStore for LevelDbSidebar {
    fn read(&self) -> Result<Value, String> {
        self.read_keys().map(|k| k.to_value())
    }

    fn write(&self, keys: &Value, scanned: &Value, target: Option<&Scope>) -> Result<(), String> {
        self.write_keys(
            &SidebarKeys::from_value(keys)?,
            &SidebarKeys::from_value(scanned)?,
            target,
        )
    }
}

// test-tag: critical
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::flags::{PENDING_BASE, encode_text, flag_text};
    use super::*;

    #[test]
    fn utf16_round_trip() {
        let v = json!({"name": "Café ☕ 😀"});
        let raw = encode_value(UTF16, &v).unwrap();
        assert_eq!(raw[0], UTF16);
        assert_eq!(decode_value(&raw).unwrap(), (UTF16, v));
    }

    #[test]
    fn latin1_round_trip() {
        let v = json!({"name": "Café"});
        let raw = encode_value(LATIN1, &v).unwrap();
        assert_eq!(raw[0], LATIN1);
        assert!(raw.contains(&0xE9));
        assert_eq!(decode_value(&raw).unwrap(), (LATIN1, v));
    }

    #[test]
    fn latin1_escapes_wide_characters() {
        let v = json!({"name": "a ☕ 😀"});
        let raw = encode_value(LATIN1, &v).unwrap();
        assert!(raw[1..].iter().all(u8::is_ascii));
        assert_eq!(decode_value(&raw).unwrap(), (LATIN1, v));
    }

    #[test]
    fn bad_values_are_errors() {
        assert!(decode_value(&[]).is_err());
        assert!(decode_value(&[7, b'{', b'}']).is_err());
        assert!(decode_value(&[UTF16, 1]).is_err());
        assert!(decode_value(&[LATIN1, b'{']).is_err());
        assert!(encode_value(9, &json!({})).is_err());
    }

    #[test]
    fn timestamp_is_bumped_only_when_present() {
        let mut with = json!({"value": {}, "tabId": "", "timestamp": 1});
        bump_timestamp(&mut with, 99);
        assert_eq!(with["timestamp"], 99);
        let mut without = json!({"state": {}});
        bump_timestamp(&mut without, 99);
        assert!(without.get("timestamp").is_none());
    }

    #[test]
    fn keys_round_trip_through_the_port_shape() {
        let keys = SidebarKeys {
            code_sections: json!({"value": {}}),
            group_scopes: json!({"value": {}}),
            dframe_store: json!({"state": {}}),
            encodings: [1, 0, 1],
        };
        assert_eq!(SidebarKeys::from_value(&keys.to_value()).unwrap(), keys);
    }

    #[test]
    fn a_write_is_refused_when_the_live_keys_are_not_the_scanned_ones() {
        let dir = tempfile::tempdir().unwrap();
        let opt = Options {
            create_if_missing: true,
            ..Options::default()
        };
        let mut db = DB::open(dir.path(), opt).unwrap();
        let live = SidebarKeys {
            code_sections: json!({"value": {}, "tabId": "", "timestamp": 1}),
            group_scopes: json!({"value": {}, "tabId": "", "timestamp": 1}),
            dframe_store: json!({"state": {}}),
            encodings: [1, 1, 1],
        };
        put_live(&mut db, &live);
        db.close().unwrap();
        let store = LevelDbSidebar::at(dir.path().to_path_buf());
        let mut stale = live.clone();
        stale.dframe_store = json!({"state": {"older": true}});
        assert_eq!(
            store.write_keys(&live, &stale, None),
            Err(CHANGED.to_owned())
        );
        assert!(store.write_keys(&live, &live, None).is_ok());
    }

    fn put_live(db: &mut DB, live: &SidebarKeys) {
        let values = [&live.code_sections, &live.group_scopes, &live.dframe_store];
        for (name, value) in KEY_NAMES.iter().zip(values) {
            db.put(&full_key(name), &encode_value(1, value).unwrap())
                .unwrap();
        }
    }

    fn seeded(dir: &Path, dframe_store: Value) -> SidebarKeys {
        let opt = Options {
            create_if_missing: true,
            ..Options::default()
        };
        let mut db = DB::open(dir, opt).unwrap();
        let live = SidebarKeys {
            code_sections: json!({"value": {}, "tabId": "", "timestamp": 1}),
            group_scopes: json!({"value": {}, "tabId": "", "timestamp": 1}),
            dframe_store,
            encodings: [1, 1, 1],
        };
        put_live(&mut db, &live);
        db.put(&full_key(PENDING_BASE), &encode_text("old"))
            .unwrap();
        db.close().unwrap();
        live
    }

    #[test]
    fn a_write_with_a_target_sets_the_flags_and_drops_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let live = seeded(dir.path(), json!({"state": {}, "timestamp": 1}));
        let target = Scope {
            account: "acc-1".into(),
            org: "org-1".into(),
        };
        let store = LevelDbSidebar::at(dir.path().to_path_buf());
        store.write_keys(&live, &live, Some(&target)).unwrap();
        let mut db = open_db(dir.path()).unwrap();
        let owner = flag_text(&mut db, "ccd-sync-owner");
        assert_eq!(owner.as_deref(), Some("acc-1"));
        assert_eq!(flag_text(&mut db, "ccd-sync-org").as_deref(), Some("org-1"));
        let pending = flag_text(&mut db, "ccd-sync-pending:ccd/dframe-store");
        assert_eq!(pending.as_deref(), Some("1"));
        assert_eq!(flag_text(&mut db, PENDING_BASE), None);
        let stored = load_keys(&mut db).unwrap();
        assert_ne!(stored.dframe_store["timestamp"], json!(1));
    }

    #[test]
    fn a_write_without_a_target_leaves_the_flags_alone() {
        let dir = tempfile::tempdir().unwrap();
        let live = seeded(dir.path(), json!({"state": {}}));
        let store = LevelDbSidebar::at(dir.path().to_path_buf());
        store.write_keys(&live, &live, None).unwrap();
        let mut db = open_db(dir.path()).unwrap();
        assert_eq!(flag_text(&mut db, "ccd-sync-owner"), None);
        assert_eq!(flag_text(&mut db, PENDING_BASE).as_deref(), Some("old"));
    }

    #[test]
    fn a_missing_value_is_an_error() {
        assert!(SidebarKeys::from_value(&json!({"codeSections": {}})).is_err());
    }
}
