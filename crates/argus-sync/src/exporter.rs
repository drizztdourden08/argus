//! Board to docs. `export_docs` turns a board into page docs and `replace` diffs them by hash:
//! new or changed docs are set, docs the board no longer has are deleted, in one transaction
//! and one bus event, and nothing at all when the store already has it all. That is also why a
//! board the server saved itself causes no echo when the watcher reads it.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use argus_board::Board;
use argus_board::agent_archive::{AgentArchive, split};
use argus_board::sync::{BUILT_COLLECTIONS, PAGE_COLLECTIONS, export_colls_at, export_docs_at};
use argus_core::clock::{now_iso, now_ms};
use argus_core::counters::{self, Counter};
use argus_core::ids::PORTFOLIO;
use argus_core::{ApiError, Coll, DocChange, DocOp};
use argus_store::rusqlite::params;
use argus_store::{Applied, StoreError, Tx};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::cache::{AUDIT_EVERY, DocKey, KeyCache, MAX_SKIP_AGE, Sums, diff, total};
use crate::delta::BoardDelta;
use crate::plan::plan;
use crate::read::{Stamp, Stamped};
use crate::state::State;

const RETRY_LATER: Duration = Duration::from_secs(2);
const FOREIGN_META: [&str; 2] = ["procs", "worktrees"];
const PROJECT_FOREIGN_META: [&str; 1] = ["worktrees"];

/// What an export wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Exported {
    pub seq: i64,
    pub changes: usize,
    pub docs: usize,
}

/// Where the page finds a kept proof image.
pub(crate) fn proof_url(key: &str, file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("/files/{key}/proofs/{name}")
}

fn colls(project: bool) -> Vec<Coll> {
    let mut out = PAGE_COLLECTIONS.to_vec();
    out.extend([Coll::Meta, Coll::Launches]);
    if !project {
        out.extend([Coll::Cards, Coll::Deps, Coll::Boards]);
    }
    out
}

fn sha1_hex(text: &str) -> String {
    argus_core::config::hex(&Sha1::digest(text.as_bytes()))
}

fn stored_defs(tx: &Tx, scope: &str) -> Result<HashMap<String, String>, StoreError> {
    let mut st = tx
        .conn()
        .prepare_cached("SELECT name, hash FROM launch_defs WHERE scope = ?")?;
    let rows = st.query_map([scope], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn replace_launch_defs(tx: &Tx, scope: &str, defs: Option<&Value>) -> Result<(), StoreError> {
    let mut have = stored_defs(tx, scope)?;
    let at = now_iso();
    for (name, def) in defs.and_then(Value::as_object).into_iter().flatten() {
        let mut full = def.clone();
        if let Some(o) = full.as_object_mut() {
            o.insert("name".into(), json!(name));
        }
        let text = argus_core::json_text::to_string(&full)?;
        let hash = sha1_hex(&text);
        if have.remove(name).as_deref() != Some(hash.as_str()) {
            tx.conn().execute(
                "INSERT INTO launch_defs(scope, name, def, hash, updated_at) VALUES(?, ?, ?, ?, ?) ON CONFLICT(scope, name) DO UPDATE SET def = excluded.def, hash = excluded.hash, updated_at = excluded.updated_at",
                params![scope, name, text, hash, at],
            )?;
        }
    }
    for name in have.keys() {
        tx.conn().execute(
            "DELETE FROM launch_defs WHERE scope = ? AND name = ?",
            params![scope, name],
        )?;
    }
    Ok(())
}

fn keep_foreign(
    tx: &Tx,
    key: &str,
    project: bool,
    docs: &mut Vec<DocChange>,
) -> Result<(), StoreError> {
    let ids: &[&str] = if project {
        &PROJECT_FOREIGN_META
    } else {
        &FOREIGN_META
    };
    for id in ids {
        if let Some(kept) = tx.get(key, Coll::Meta, id)? {
            docs.push(DocChange::set(Coll::Meta, *id, kept.data));
        }
    }
    Ok(())
}

/// Whether a debug build audits this export: it builds the whole board and compares it with a
/// full replace.
fn audit_due(prev: Option<&KeyCache>) -> bool {
    cfg!(debug_assertions) && prev.is_some_and(|p| (p.incremental + 1) % AUDIT_EVERY == 0)
}

/// What an export sends the transaction.
struct Batch {
    incremental: bool,
    send: Vec<DocChange>,
    removed: Vec<DocKey>,
    audit: Option<Vec<DocChange>>,
}

/// What the last export of a key says about a board about to be exported.
enum Last {
    /// The board did not change and was built recently: nothing to build, write or announce.
    Skip(KeyCache),
    /// Export it: the last export when there was one, the board to export (the copy that export
    /// kept when the two are equal), the stamp of its file text and its sums.
    Export(Option<KeyCache>, Arc<Board>, Option<Stamp>, Sums),
}

/// Whether the board an export builds from is the whole one, or the held copy of the export
/// before with its archive beside it.
struct Held {
    whole: bool,
    archive: Arc<AgentArchive>,
}

impl Held {
    /// The board is the held copy when it is the one the last export kept.
    fn of(prev: Option<&KeyCache>, board: &Arc<Board>) -> Self {
        match prev.filter(|p| Arc::ptr_eq(&p.board, board)) {
            Some(p) => Held {
                whole: false,
                archive: Arc::clone(&p.archive),
            },
            None => Held {
                whole: true,
                archive: Arc::default(),
            },
        }
    }

    /// What to keep after the export: a whole board is split, a held copy stays as it is.
    fn after(self, board: Arc<Board>) -> (Arc<Board>, Arc<AgentArchive>) {
        if !self.whole {
            return (board, self.archive);
        }
        let owned = Arc::try_unwrap(board).unwrap_or_else(|shared| (*shared).clone());
        let (held, archive) = split(owned, now_ms());
        (Arc::new(held), Arc::new(archive))
    }
}

impl State {
    /// Exports a board already read or just saved, and keeps it as the last good board.
    pub fn export_board(
        self: &Arc<Self>,
        key: &str,
        board: impl Into<Arc<Board>>,
    ) -> Result<Exported, ApiError> {
        self.export_stamped(key, board.into(), None)
    }

    /// [`Self::export_board`] with the stamp of the file text the board was parsed from, when it
    /// was read from its file.
    fn export_stamped(
        self: &Arc<Self>,
        key: &str,
        board: Arc<Board>,
        stamp: Option<Stamp>,
    ) -> Result<Exported, ApiError> {
        argus_core::heap::scope("board-export", || self.export_unscoped(key, board, stamp))
    }

    fn export_unscoped(
        self: &Arc<Self>,
        key: &str,
        board: Arc<Board>,
        stamp: Option<Stamp>,
    ) -> Result<Exported, ApiError> {
        let project = key != PORTFOLIO;
        counters::bump(Counter::Exports);
        let lock = self.export_lock(key);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let generation = self.hooks.overlay_generation();
        let (prev, board, stamp, sums) = match self.last_export(key, board, stamp, generation) {
            Last::Skip(p) => return self.skip(key, p),
            Last::Export(prev, board, stamp, sums) => (prev, board, stamp, sums),
        };
        let colls = plan(
            prev.as_ref(),
            &sums,
            generation,
            &self.hooks.overlay_colls(),
        );
        let held = Held::of(prev.as_ref(), &board);
        let docs = self.build_docs(key, project, &board, colls.as_deref());
        let audit = audit_due(prev.as_ref()).then(|| self.audit_docs(key, project, &board, &held));
        let incremental = prev.is_some();
        let d = diff(
            prev.as_ref().map(|p| &p.hashes),
            docs,
            colls.as_deref(),
            &held.archive,
        );
        counters::add(Counter::DocsDiffed, (d.send.len() + d.removed.len()) as u64);
        let count = total(&d.hashes);
        let batch = Batch {
            incremental,
            send: d.send,
            removed: d.removed,
            audit,
        };
        let applied = self.write(key, project, &board, batch)?;
        counters::add(Counter::DocsWritten, applied.changes.len() as u64);
        let (board, archive) = held.after(board);
        self.keep_board(key, Arc::clone(&board), Arc::clone(&archive));
        let (before, runs) = prev.map_or((None, 0), |p| (Some(p.board), p.incremental + 1));
        self.put_cache(
            key,
            KeyCache {
                hashes: d.hashes,
                board: Arc::clone(&board),
                archive,
                sums,
                incremental: runs,
                generation,
                built: Instant::now(),
                stamp,
            },
        );
        self.emit_delta(key, &applied, board, before);
        if project {
            self.after_project_write(&applied);
        }
        Ok(Exported {
            seq: applied.seq,
            changes: applied.changes.len(),
            docs: count,
        })
    }

    /// Stores what the export decided to send, in one transaction.
    fn write(
        &self,
        key: &str,
        project: bool,
        board: &Board,
        batch: Batch,
    ) -> Result<Applied, StoreError> {
        self.opts.db.tx(|tx| {
            let out = if batch.incremental {
                let gone = batch
                    .removed
                    .into_iter()
                    .map(|(c, id)| DocChange::delete(c, id));
                let all: Vec<DocChange> = batch.send.into_iter().chain(gone).collect();
                let out = tx.apply(key, &all)?;
                self.audit(tx, key, project, batch.audit)?;
                out
            } else {
                let mut all = batch.send;
                keep_foreign(tx, key, project, &mut all)?;
                tx.replace(key, &colls(project), all)?
            };
            if project {
                replace_launch_defs(tx, key, board.get("runDefs"))?;
            }
            Ok(out)
        })
    }

    /// The page docs of a board, with the overlays of a project applied. With `only` set, just
    /// the docs of those collections: the others are what the last export built.
    fn build_docs(
        &self,
        key: &str,
        project: bool,
        board: &Board,
        only: Option<&[Coll]>,
    ) -> Vec<DocChange> {
        let url_of = |p: &Value| proof_url(key, p["file"].as_str().unwrap_or_default());
        let mut docs = match only {
            Some(colls) => export_colls_at(self.coord_home(), board, colls, &url_of),
            None => export_docs_at(self.coord_home(), board, &url_of),
        };
        if project {
            self.hooks.overlaid(key, &mut docs);
        }
        let built = only.map_or(BUILT_COLLECTIONS.len(), <[Coll]>::len);
        counters::add(Counter::CollsRebuilt, built as u64);
        counters::add(
            Counter::CollsReused,
            (BUILT_COLLECTIONS.len() - built) as u64,
        );
        counters::add(Counter::DocsBuilt, docs.len() as u64);
        docs
    }

    /// Every doc of the board for the debug audit. A held copy gets its archived agents back
    /// first, so the audit compares against what the whole board builds.
    fn audit_docs(&self, key: &str, project: bool, board: &Board, held: &Held) -> Vec<DocChange> {
        if held.whole {
            return self.build_docs(key, project, board, None);
        }
        let mut whole = board.clone();
        held.archive.restore_into(&mut whole);
        self.build_docs(key, project, &whole, None)
    }

    /// Tells the portfolio about a project export that changed a doc.
    fn after_project_write(self: &Arc<Self>, applied: &Applied) {
        if !applied.changes.is_empty() {
            self.schedule_portfolio();
        }
    }

    /// Takes the last export of a key and holds the board against it. A board equal to the one
    /// that export came from (the same copy, the same file text or the same whole-board hash) is skipped when that export was built recently and at the overlay
    /// generation of now (a doc overlay reads more than the board; its owner says when that
    /// changed). Otherwise an equal board is exported as the copy the last export kept, so an
    /// unchanged board is held once however often its file is read, and every listener that
    /// holds it shares that copy.
    fn last_export(
        &self,
        key: &str,
        board: Arc<Board>,
        stamp: Option<Stamp>,
        generation: u64,
    ) -> Last {
        let Some(mut p) = self.take_cache(key) else {
            let sums = Sums::of(&board);
            return Last::Export(None, board, stamp, sums);
        };
        let known = Arc::ptr_eq(&p.board, &board) || (stamp.is_some() && stamp == p.stamp);
        let sums = if known {
            p.sums.clone()
        } else {
            Sums::of(&board)
        };
        if sums != p.sums {
            return Last::Export(Some(p), board, stamp, sums);
        }
        let stamp = stamp.or(p.stamp);
        if p.generation == generation && p.built.elapsed() < MAX_SKIP_AGE {
            p.stamp = stamp;
            return Last::Skip(p);
        }
        let same = Arc::clone(&p.board);
        Last::Export(Some(p), same, stamp, sums)
    }

    /// An export of a board that did not change: nothing is built, written or announced.
    fn skip(&self, key: &str, p: KeyCache) -> Result<Exported, ApiError> {
        counters::bump(Counter::ExportsSkipped);
        let docs = total(&p.hashes);
        self.put_cache(key, p);
        Ok(Exported {
            seq: self.opts.db.docs().seq()?,
            changes: 0,
            docs,
        })
    }

    fn emit_delta(
        &self,
        key: &str,
        applied: &Applied,
        board: Arc<Board>,
        before: Option<Arc<Board>>,
    ) {
        let docs_of = |op: DocOp| -> Vec<(Coll, String)> {
            let hit = applied.changes.iter().filter(|a| a.change.op == op);
            hit.map(|a| (a.change.coll, a.change.id.clone())).collect()
        };
        let (changed, removed) = (docs_of(DocOp::Set), docs_of(DocOp::Delete));
        if !changed.is_empty() || !removed.is_empty() {
            let seq = applied.seq;
            let delta = BoardDelta {
                key: key.to_owned(),
                seq,
                changed,
                removed,
                board,
                before,
            };
            self.send_delta(delta);
        }
    }

    /// Debug builds only: every [`AUDIT_EVERY`] incremental exports the full replace runs too
    /// and warns when it still had something to write.
    #[cfg(debug_assertions)]
    fn audit(
        &self,
        tx: &Tx,
        key: &str,
        project: bool,
        all: Option<Vec<DocChange>>,
    ) -> Result<(), StoreError> {
        let Some(mut all) = all else {
            return Ok(());
        };
        keep_foreign(tx, key, project, &mut all)?;
        let missed = tx.replace(key, &colls(project), all)?.changes.len();
        if missed > 0 {
            self.warn(
                "incremental export missed docs; the full replace wrote them",
                key,
                &format!("{missed} docs"),
            );
        }
        Ok(())
    }

    #[cfg(not(debug_assertions))]
    #[allow(clippy::unused_self)]
    fn audit(
        &self,
        _tx: &Tx,
        _key: &str,
        _project: bool,
        _all: Option<Vec<DocChange>>,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    /// [`Self::export_board`] on a blocking thread: the doc build and the SQLite replace must
    /// not hold an async worker. The project list is rebuilt on its next read.
    async fn export_blocking(
        self: &Arc<Self>,
        key: &str,
        (stamp, board): Stamped,
    ) -> Result<Exported, ApiError> {
        let me = Arc::clone(self);
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || me.export_stamped(&key, board, stamp))
            .await
            .map_err(|_| ApiError::internal())?
    }

    /// The board the last export of a key was parsed from, with the stamp of that text.
    fn known_text(&self, key: &str) -> Option<(Stamp, Arc<Board>)> {
        let caches = self.caches.lock().unwrap_or_else(PoisonError::into_inner);
        let p = caches.get(key)?;
        Some((p.stamp?, Arc::clone(&p.board)))
    }

    /// Reads the board (the truth's copy while the truth runs, else the file) and exports it. A
    /// file that still holds the text the last export was parsed from is not parsed again. A
    /// board that cannot be read keeps its last good docs; the error is counted and the read
    /// retried a little later.
    pub async fn refresh(self: &Arc<Self>, key: &str) -> Result<Option<Exported>, ApiError> {
        if self.stopped() {
            return Ok(None);
        }
        let known = self.known_text(key);
        let read = self.read_current_known(key, known.as_ref()).await;
        drop(known);
        match read {
            Ok(Some(read)) if !self.stopped() => self.export_blocking(key, read).await.map(Some),
            Ok(_) => Ok(None),
            Err(e) => {
                self.errors.fetch_add(1, Ordering::SeqCst);
                self.warn("board unreadable; keeping the last good copy", key, &e);
                self.retry_later(key);
                Ok(None)
            }
        }
    }

    fn retry_later(self: &Arc<Self>, key: &str) {
        let me = Arc::clone(self);
        let key = key.to_owned();
        self.spawn(async move {
            tokio::time::sleep(RETRY_LATER).await;
            if !me.stopped() {
                me.export_key(&key);
            }
        });
    }

    /// Exports a key on its queue in the background.
    pub fn export_key(self: &Arc<Self>, key: &str) {
        let me = Arc::clone(self);
        let key = key.to_owned();
        self.spawn(async move {
            me.export_now(&key).await;
        });
    }

    /// Exports a key on its queue; failures are logged.
    pub async fn export_now(self: &Arc<Self>, key: &str) -> Option<Exported> {
        if self.stopped() {
            return None;
        }
        let out = if key == PORTFOLIO {
            self.refresh_portfolio_queued().await
        } else {
            let me = Arc::clone(self);
            self.opts
                .queue
                .run(key, async move { me.refresh(key).await })
                .await
        };
        out.unwrap_or_else(|e| {
            self.warn("board export failed", key, &e);
            None
        })
    }
}
