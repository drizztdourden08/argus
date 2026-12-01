//! The cached project list behind `/api/projects`. Building it reads `boards.json`, lists the
//! board folders and looks at every board, so it is rebuilt only when something it depends on
//! changed: a board was exported or touched on disk, `boards.json` changed, or the roots moved.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use crate::service::ProjectRow;

/// What the cached rows were built from. The rows are good while this stays the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// Counts board exports and board events.
    pub generation: u64,
    /// When `boards.json` last changed, when it exists.
    pub table: Option<SystemTime>,
    /// The configured project roots.
    pub roots: BTreeMap<String, String>,
}

type Kept = (Stamp, Arc<Vec<ProjectRow>>);

/// The last built rows and the stamp they were built at.
#[derive(Default)]
pub(crate) struct ProjectsCache {
    slot: Mutex<Option<Kept>>,
}

impl ProjectsCache {
    /// The rows for `stamp`: the kept ones when the stamp is unchanged, else what `build` makes.
    pub fn rows(&self, stamp: Stamp, build: impl FnOnce() -> Vec<ProjectRow>) -> Vec<ProjectRow> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((kept, rows)) = slot.as_ref()
            && *kept == stamp
        {
            return rows.as_ref().clone();
        }
        let rows = Arc::new(build());
        *slot = Some((stamp, Arc::clone(&rows)));
        rows.as_ref().clone()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn stamp(generation: u64) -> Stamp {
        Stamp {
            generation,
            table: None,
            roots: BTreeMap::new(),
        }
    }

    fn row(key: &str) -> ProjectRow {
        ProjectRow {
            key: key.to_owned(),
            name: key.to_owned(),
            root: None,
            has_board: true,
            url: format!("/p/{key}/"),
        }
    }

    #[test]
    fn same_stamp_returns_the_same_rows_without_building_again() {
        let cache = ProjectsCache::default();
        let builds = Cell::new(0);
        let build = || {
            builds.set(builds.get() + 1);
            vec![row("alpha"), row("beta")]
        };
        let first = cache.rows(stamp(1), build);
        let second = cache.rows(stamp(1), build);
        assert_eq!(first, second);
        assert_eq!(first, vec![row("alpha"), row("beta")]);
        assert_eq!(builds.get(), 1);
    }

    #[test]
    fn a_changed_generation_rebuilds() {
        let cache = ProjectsCache::default();
        cache.rows(stamp(1), || vec![row("alpha")]);
        let rows = cache.rows(stamp(2), || vec![row("alpha"), row("beta")]);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn a_changed_table_time_or_root_rebuilds() {
        let cache = ProjectsCache::default();
        cache.rows(stamp(1), || vec![row("alpha")]);
        let mut touched = stamp(1);
        touched.table = Some(SystemTime::UNIX_EPOCH);
        assert_eq!(cache.rows(touched.clone(), Vec::new).len(), 0);
        touched.roots.insert("alpha".into(), "X:/alpha".into());
        assert_eq!(cache.rows(touched, || vec![row("alpha")]).len(), 1);
    }
}
