//! Short SQLite transactions. The OS lease spans an entire execution, never an agent session.
use crate::{
    Error, Result,
    plan::{Plan, Policy},
};
use fs2::FileExt;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::Path,
};
pub struct Store(pub(crate) Connection);
pub struct Lease {
    _lock: File,
}
impl Store {
    pub fn open(root: &Path, write: bool) -> Result<Self> {
        let directory = root.join(".converge");
        if directory.is_symlink()
            || [
                "work.db",
                "work.db-shm",
                "work.db-wal",
                "work.db-journal",
                "work.lock",
            ]
            .iter()
            .any(|file| directory.join(file).is_symlink())
        {
            return Err(Error(5, "linked state paths are refused".into()));
        }
        let db = directory.join("work.db");
        if !write && !db.is_file() {
            return Err(Error(2, "no saved plans in this checkout".into()));
        }
        if write {
            fs::create_dir_all(&directory)?;
            // Keep receipts and private rollback copies out of version control.
            match File::create_new(directory.join(".gitignore")) {
                Ok(mut f) => std::io::Write::write_all(&mut f, b"*\n")?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
        }
        let mut conn = if write {
            Connection::open(&db)?
        } else {
            Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)?
        };
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        if write {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "foreign_keys", true)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if tx.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? == 0 {
                tx.execute_batch(include_str!("../migrations/001.sql"))?
            }
            if tx.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? == 1 {
                tx.execute_batch(include_str!("../migrations/002.sql"))?
            }
            tx.commit()?;
        }
        if !matches!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?,
            1 | 2
        ) {
            return Err(Error(10, "unsupported local state version".into()));
        }
        Ok(Self(conn))
    }
    pub fn lease(&self, root: &Path) -> Result<Lease> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".converge/work.lock"))?;
        lock.try_lock_exclusive()
            .map_err(|_| Error(5, "another execution owns this checkout".into()))?;
        Ok(Lease { _lock: lock })
    }
    pub fn save(&self, p: &Plan, s: &crate::scan::Snapshot) -> Result<()> {
        let mut body = serde_json::to_value(p)?;
        body["inputs"] = json!(&s.inputs);
        self.0.execute(
            "INSERT OR IGNORE INTO plans(id,policy,fingerprint,body) VALUES (?1,?2,?3,?4)",
            params![
                p.id,
                serde_json::to_string(&p.policy)?,
                p.fingerprint,
                body.to_string()
            ],
        )?;
        Ok(())
    }
    pub fn changes(&self, id: &str, now: &crate::scan::Snapshot) -> Result<Value> {
        let body: String = self
            .0
            .query_row("SELECT body FROM plans WHERE id=?1", [id], |r| r.get(0))?;
        let v: Value = serde_json::from_str(&body)?;
        let Some(previous) = v["inputs"].as_object() else {
            return Ok(Value::Null);
        };
        let added: Vec<_> = now
            .inputs
            .keys()
            .filter(|k| !previous.contains_key(*k))
            .collect();
        let removed: Vec<_> = previous
            .keys()
            .filter(|k| !now.inputs.contains_key(*k))
            .collect();
        let modified: Vec<_> = now
            .inputs
            .iter()
            .filter_map(|(k, h)| previous.get(k).filter(|old| *old != h).map(|_| k))
            .collect();
        Ok(
            json!({"count":added.len()+removed.len()+modified.len(),"added":added.iter().take(50).collect::<Vec<_>>(),"modified":modified.iter().take(50).collect::<Vec<_>>(),"removed":removed.iter().take(50).collect::<Vec<_>>()}),
        )
    }
    pub fn fingerprint(&self, id: &str) -> Result<String> {
        Ok(self
            .0
            .query_row("SELECT fingerprint FROM plans WHERE id=?1", [id], |r| {
                r.get(0)
            })?)
    }
    pub fn policy(&self, id: &str) -> Result<Policy> {
        let raw: String = self
            .0
            .query_row("SELECT policy FROM plans WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or_else(|| Error(2, "unknown plan ID".into()))?;
        Ok(serde_json::from_str(&raw)?)
    }
    pub fn list(&self) -> Result<Value> {
        let mut q = self
            .0
            .prepare("SELECT id,created,json_object('policy',json(policy),'fingerprint',fingerprint) FROM plans ORDER BY rowid DESC LIMIT 30")?;
        let rows = q.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = vec![];
        for row in rows {
            let (id, at, body) = row?;
            let p: Value = serde_json::from_str(&body)?;
            out.push(json!({"id":id,"created":at,"goal":p["policy"]["goal"],"project":p["policy"]["project"],"fingerprint":p["fingerprint"]}));
        }
        Ok(json!({"plans":out}))
    }
    pub fn record(&self, id: &str, step: usize, state: &str, receipt: Value) -> Result<()> {
        self.0.execute(
            "INSERT INTO events(plan,step,state,receipt) VALUES (?1,?2,?3,?4)",
            params![id, step as i64, state, receipt.to_string()],
        )?;
        Ok(())
    }
    pub fn artifact(&self, reference: &str) -> Result<Value> {
        let seq = reference
            .strip_prefix("event:")
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| Error(2, "expected event:<number>".into()))?;
        let id: String = self
            .0
            .query_row("SELECT plan FROM events WHERE seq=?1", [seq], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error(2, "unknown event".into()))?;
        let mut event = self
            .receipts(&id, Some(seq))?
            .pop()
            .ok_or_else(|| Error(2, "missing event".into()))?;
        event["id"] = json!(id);
        Ok(event)
    }
    pub fn events(&self, id: &str) -> Result<Vec<Value>> {
        self.receipts(id, None)
    }
    fn receipts(&self, id: &str, seq: Option<i64>) -> Result<Vec<Value>> {
        // Only decode the displayed history and each milestone's latest event.
        // Old retries must never evict another step's only success or failure.
        let mut q=self.0.prepare("
          SELECT step,state,receipt,created,seq,
                 coalesce(unixepoch(created) NOT BETWEEN unixepoch()-86400 AND unixepoch(),1)
          FROM events WHERE seq IN (
            SELECT ?2 WHERE ?2 IS NOT NULL
            UNION SELECT max(seq) FROM events WHERE ?2 IS NULL AND plan=?1 GROUP BY step
            UNION SELECT seq FROM (SELECT seq FROM events WHERE ?2 IS NULL AND plan=?1 ORDER BY seq DESC LIMIT 30)
          ) AND plan=?1 ORDER BY seq DESC")?;
        let rows = q.query_map(params![id, seq], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
        let mut out = vec![];
        for row in rows {
            let (step, state, data, at, seq, expired) = row?;
            let receipt = serde_json::from_str::<Value>(&data)
                .map_err(|_| Error(10, "malformed event receipt".into()))?;
            if !receipt.is_object()
                || step < 0
                || !matches!(state.as_str(), "started" | "passed" | "failed")
                || (state == "passed"
                    && !receipt["checked"].is_string()
                    && !receipt["commands"]
                        .as_array()
                        .is_some_and(|a| !a.is_empty() && a.iter().all(|cmd| cmd["exitCode"] == 0)))
            {
                return Err(Error(10, "invalid event evidence".into()));
            }
            out.push(json!({"artifact":format!("event:{seq}"),"expired":expired,"step":step,"state":state,"receipt":receipt,"utc":at}));
        }
        Ok(out)
    }
}
