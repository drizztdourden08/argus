//! Board to docs. `export_docs` turns a board into page docs and `replace` diffs them by hash:
//! new or changed docs are set, docs the board no longer has are deleted, in one transaction
//! and one bus event, and nothing at all when the store already has it all. That is also why a
//! board the server saved itself causes no echo when the watcher reads it.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use argus_board::Board;
use argus_board::sync::{PAGE_COLLECTIONS, export_docs_at};
use argus_core::clock::now_iso;
use argus_core::counters::{self, Counter};
use argus_core::ids::PORTFOLIO;
use argus_core::{ApiError, Coll, DocChange, DocOp};
use argus_store::rusqlite::params;
use argus_store::{Applied, StoreError, Tx};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::cache::{AUDIT_EVERY, KeyCache, diff};
use crate::delta::BoardDelta;
use crate::read::read_board_file;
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

/// The docs a debug build keeps for the audit of this export, when it is due.
fn audit_copy(prev: Option<&KeyCache>, docs: &[DocChange]) -> Option<Vec<DocChange>> {
    let due = prev.is_some_and(|p| (p.incremental + 1) % AUDIT_EVERY == 0);
    (cfg!(debug_assertions) && due).then(|| docs.to_vec())
}

impl State {
    /// Exports a board already read or just saved, and keeps it as the last good board.
    pub fn export_board(
        self: &Arc<Self>,
        key: &str,
        board: impl Into<Arc<Board>>,
    ) -> Result<Exported, ApiError> {
        let board: Arc<Board> = board.into();
        let project = key != PORTFOLIO;
        counters::bump(Counter::Exports);
        let lock = self.export_lock(key);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let prev = match self.take_cache(key) {
            Some(p) if self.same_as(&p, &board) => return self.skip(key, p),
            other => other,
        };
        let docs = self.build_docs(key, project, &board);
        let count = docs.len();
        let audit = audit_copy(prev.as_ref(), &docs);
        let incremental = prev.is_some();
        let d = diff(prev.as_ref().map(|p| &p.hashes), docs);
        counters::add(Counter::DocsDiffed, (d.send.len() + d.removed.len()) as u64);
        let (send, removed) = (d.send, d.removed);
        let applied = self.opts.db.tx(|tx| {
            let out = if incremental {
                let gone = removed.into_iter().map(|(c, id)| DocChange::delete(c, id));
                let out = tx.apply(key, &send.into_iter().chain(gone).collect::<Vec<_>>())?;
                self.audit(tx, key, project, audit)?;
                out
            } else {
                let mut all = send;
                keep_foreign(tx, key, project, &mut all)?;
                tx.replace(key, &colls(project), all)?
            };
            if project {
                replace_launch_defs(tx, key, board.get("runDefs"))?;
            }
            Ok(out)
        })?;
        counters::add(Counter::DocsWritten, applied.changes.len() as u64);
        self.keep_board(key, Arc::clone(&board));
        let (before, runs) = prev.map_or((None, 0), |p| (Some(p.board), p.incremental + 1));
        self.put_cache(
            key,
            KeyCache {
                hashes: d.hashes,
                board: Arc::clone(&board),
                incremental: runs,
            },
        );
        self.emit_delta(key, &applied, board, before);
        if project {
            self.after_project_write(key, incremental, &applied);
        }
        Ok(Exported {
            seq: applied.seq,
            changes: applied.changes.len(),
            docs: count,
        })
    }

    /// The page docs of a board, with the overlays of a project applied.
    fn build_docs(&self, key: &str, project: bool, board: &Board) -> Vec<DocChange> {
        let mut docs = export_docs_at(self.coord_home(), board, &|p| {
            proof_url(key, p["file"].as_str().unwrap_or_default())
        });
        if project {
            self.hooks.overlaid(key, &mut docs);
        }
        counters::add(Counter::DocsBuilt, docs.len() as u64);
        docs
    }

    /// Tells the listeners and the portfolio about a project export that changed a doc. The
    /// first export of a key since start always tells the listeners, so they get a baseline.
    fn after_project_write(self: &Arc<Self>, key: &str, incremental: bool, applied: &Applied) {
        if !incremental || !applied.changes.is_empty() {
            self.announce(key);
        }
        if !applied.changes.is_empty() {
            self.schedule_portfolio();
        }
    }

    /// Whether the board is the one the last export of the key came from. A doc overlay reads
    /// more than the board, so with one in place nothing is skipped.
    fn same_as(&self, p: &KeyCache, board: &Arc<Board>) -> bool {
        !self.hooks.has_overlay() && (Arc::ptr_eq(&p.board, board) || *p.board == **board)
    }

    /// An export of a board that did not change: nothing is built, written or announced.
    fn skip(&self, key: &str, p: KeyCache) -> Result<Exported, ApiError> {
        counters::bump(Counter::ExportsSkipped);
        let docs = p.hashes.len();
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
        board: Board,
    ) -> Result<Exported, ApiError> {
        let me = Arc::clone(self);
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || me.export_board(&key, board))
            .await
            .map_err(|_| ApiError::internal())?
    }

    /// Reads the board file and exports it. A board that cannot be read keeps its last good
    /// docs; the error is counted and the read retried a little later.
    pub async fn refresh(self: &Arc<Self>, key: &str) -> Result<Option<Exported>, ApiError> {
        if self.stopped() {
            return Ok(None);
        }
        match read_board_file(self.coord_home(), key).await {
            Ok(Some(board)) if !self.stopped() => self.export_blocking(key, board).await.map(Some),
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
        tokio::spawn(async move {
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
        tokio::spawn(async move { me.export_now(&key).await });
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
