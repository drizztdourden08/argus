//! A small pool of read-only connections. WAL lets them read while the writer writes.

use std::ops::Deref;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

/// Idle read connections; `get` waits when all are out.
pub struct Pool {
    idle: Mutex<Vec<Connection>>,
    back: Condvar,
}

/// A borrowed connection, returned to the pool when dropped.
pub struct Lease<'a> {
    pool: &'a Pool,
    conn: Option<Connection>,
}

impl Pool {
    /// A pool over `conns`.
    #[must_use]
    pub fn new(conns: Vec<Connection>) -> Pool {
        Pool {
            idle: Mutex::new(conns),
            back: Condvar::new(),
        }
    }

    fn idle(&self) -> MutexGuard<'_, Vec<Connection>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a connection, waiting until one is free.
    pub fn get(&self) -> Lease<'_> {
        let mut idle = self.idle();
        loop {
            if let Some(conn) = idle.pop() {
                return Lease {
                    pool: self,
                    conn: Some(conn),
                };
            }
            idle = self.back.wait(idle).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Deref for Lease<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("a lease holds its connection")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.pool.idle().push(conn);
            self.pool.back.notify_one();
        }
    }
}
