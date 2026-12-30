//! Durable dirty set for a private replica. No credentials or financial payloads in the queue.
use crate::db::Db;
use anyhow::Result;
use rusqlite::Connection;

pub(crate) fn install(conn: &Connection) -> Result<()> {
    // No foreign key: deleting an entry must leave a pending deletion.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS repository_state(
            id INTEGER PRIMARY KEY CHECK(id=1), state BLOB NOT NULL,
            issuer INTEGER NOT NULL DEFAULT 0 CHECK(issuer IN (0,1))
        );
        CREATE TABLE IF NOT EXISTS repository_outbox(
        entry_id INTEGER PRIMARY KEY, revision BLOB NOT NULL DEFAULT (randomblob(16))
    );",
    )?;
    for (table, key) in [("entries", "id"), ("journal_postings", "entry_id")] {
        for (event, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
            conn.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS queue_{table}_{event} AFTER {event} ON {table}
                 WHEN EXISTS(SELECT 1 FROM meta WHERE key='repository_tracking' AND value='1')
                 BEGIN
                     INSERT INTO repository_outbox(entry_id) VALUES({row}.{key})
                     ON CONFLICT(entry_id) DO UPDATE SET revision=excluded.revision;
                 END;"
            ))?;
        }
    }
    Ok(())
}

/// Read the entry and its postings in the same transaction as this marker.
#[derive(Debug, PartialEq, Eq)]
pub struct PendingEntry {
    pub entry_id: i64,
    pub deleted: bool,
    revision: [u8; 16],
}

impl Db {
    /// Begin once on a private replica. Resuming must preserve outstanding revisions.
    pub fn start_entry_tracking(&self) -> Result<()> {
        self.atomically(|| {
            let started = self.conn.execute(
                "INSERT INTO meta(key,value) VALUES('repository_tracking','1')
                 ON CONFLICT(key) DO UPDATE SET value='1' WHERE value <> '1'",
                [],
            )?;
            if started != 0 {
                self.conn.execute("INSERT INTO repository_outbox(entry_id) SELECT id FROM entries", [])?;
            }
            Ok(())
        })
    }

    /// A bounded batch. A missing entry is a deletion, including one created and removed offline.
    pub fn pending_entries(&self, limit: u32) -> Result<Vec<PendingEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT q.entry_id, e.id IS NULL, q.revision FROM repository_outbox q
             LEFT JOIN entries e ON e.id=q.entry_id ORDER BY q.entry_id LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            Ok(PendingEntry { entry_id: r.get(0)?, deleted: r.get(1)?, revision: r.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Call in the transaction saving the sync state. A newer edit must survive a late reply.
    pub fn acknowledge_entry(&self, pending: &PendingEntry) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM repository_outbox WHERE entry_id=?1 AND revision=?2",
            rusqlite::params![pending.entry_id, pending.revision],
        )? == 1)
    }
}
