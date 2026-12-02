//! What other services hang on the sync service besides the board listeners: a look at each
//! applied owner post, and a say in the docs of a project export before they are stored (the
//! live view of sub-agents joins the `agents` docs this way). A hook never fails the post or
//! the export it hears about.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use argus_board::Board;
use argus_core::{Coll, DocChange};
use serde_json::Value;

/// One owner post the importer applied and exported.
#[derive(Debug, Clone)]
pub struct AppliedPost {
    /// The project key, or `_portfolio`.
    pub scope: String,
    /// The entry as the board stored it.
    pub entry: Option<Value>,
    /// The post status.
    pub status: String,
    /// The project board after the post (none for a portfolio post).
    pub board: Option<Arc<Board>>,
    /// The project board as the last export left it, before the post.
    pub before: Option<Arc<Board>>,
}

type OnApplied = Arc<dyn Fn(&AppliedPost) + Send + Sync>;
type Overlay = Arc<dyn Fn(&str, &mut [DocChange]) + Send + Sync>;

/// What an overlay owner calls when the data its overlay reads changed: the next export builds
/// the collections the overlays touch again, and does not skip an unchanged board.
#[derive(Clone, Default)]
pub struct OverlaySignal(Arc<AtomicU64>);

impl OverlaySignal {
    /// The overlay's input changed.
    pub fn changed(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// The hooks of one sync service. Each is added once, at boot, and lives as long as the service.
#[derive(Default)]
pub struct Hooks {
    applied: RwLock<Vec<OnApplied>>,
    overlay: RwLock<Vec<Overlay>>,
    touched: RwLock<Vec<Coll>>,
    signal: OverlaySignal,
}

fn snapshot<T: Clone>(list: &RwLock<Vec<T>>) -> Vec<T> {
    list.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn push<T>(list: &RwLock<Vec<T>>, item: T) {
    list.write()
        .unwrap_or_else(PoisonError::into_inner)
        .push(item);
}

impl Hooks {
    /// Hears every applied owner post, after its export.
    pub fn on_applied(&self, f: impl Fn(&AppliedPost) + Send + Sync + 'static) {
        push(&self.applied, Arc::new(f));
    }

    /// Changes the docs of `colls` in a project export before they are stored. The owner of the
    /// overlay calls [`OverlaySignal::changed`] whenever what the overlay reads changes.
    pub fn on_overlay(
        &self,
        colls: &[Coll],
        f: impl Fn(&str, &mut [DocChange]) + Send + Sync + 'static,
    ) {
        push(&self.overlay, Arc::new(f));
        let mut touched = self
            .touched
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for coll in colls {
            if !touched.contains(coll) {
                touched.push(*coll);
            }
        }
    }

    /// The signal an overlay owner uses to say its input changed.
    #[must_use]
    pub fn overlay_signal(&self) -> OverlaySignal {
        self.signal.clone()
    }

    pub(crate) fn applied(&self, post: &AppliedPost) {
        for f in snapshot(&self.applied) {
            f(post);
        }
    }

    /// How many times an overlay owner said its input changed. An export made at one
    /// generation is stale at another.
    pub(crate) fn overlay_generation(&self) -> u64 {
        self.signal.0.load(Ordering::SeqCst)
    }

    /// The collections some overlay may change.
    pub(crate) fn overlay_colls(&self) -> Vec<Coll> {
        snapshot(&self.touched)
    }

    pub(crate) fn overlaid(&self, key: &str, docs: &mut [DocChange]) {
        for f in snapshot(&self.overlay) {
            f(key, docs);
        }
    }
}
