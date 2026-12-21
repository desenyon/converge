//! A durable intent precedes host changes. Each reverse operation accepts either
//! the recorded input or its expected replacement, so recovery can be retried.
use crate::{
    Error, Result, Store,
    packages::{Manager, confirm, digest},
    response,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub fn ready(store: &Store) -> Result<()> {
    let pending: Option<String> = store
        .0
        .query_row(
            "SELECT proposal FROM installs WHERE state IN ('pending','undoing')",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = pending {
        return Err(Error(
            7,
            format!("recover interrupted change with undo for {id}"),
        ));
    }
    Ok(())
}
pub fn history(root: &Path) -> Result<Value> {
    let store = Store::open(root, false)?;
    if store
        .0
        .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?
        == 1
    {
        return Ok(response(
            "history",
            None,
            0,
            json!({"transactions":[],"proposals":[]}),
            &["package"],
        ));
    }
    let mut q=store.0.prepare("SELECT seq, proposal, state, created, json_extract(journal,'$.manager') FROM installs ORDER BY seq DESC LIMIT 50")?;
    let rows=q.query_map([],|r|Ok(json!({"sequence":r.get::<_,i64>(0)?,"id":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"created":r.get::<_,String>(3)?,"manager":r.get::<_,String>(4)?})))?;
    let transactions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut q=store.0.prepare("SELECT id,created,json_extract(body,'$.manager'),json_extract(body,'$.request.action') FROM proposals ORDER BY rowid DESC LIMIT 50")?;
    let proposals=q.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"created":r.get::<_,String>(1)?,"manager":r.get::<_,String>(2)?,"action":r.get::<_,String>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(response(
        "history",
        None,
        0,
        json!({"transactions":transactions,"proposals":proposals}),
        &["review before undo"],
    ))
}
fn present(path: &Path) -> Result<bool> {
    if path.is_symlink() {
        return Err(Error(5, format!("refusing linked path {}", path.display())));
    }
    Ok(path.try_exists()?)
}
fn file_hash(path: &Path) -> Result<Option<String>> {
    if !present(path)? {
        return Ok(None);
    }
    if !path.is_file() {
        return Err(Error(5, "expected regular file".into()));
    }
    Ok(Some(digest(&fs::read(path)?)))
}
pub fn environment(root: &Path, m: Manager) -> Result<Option<String>> {
    let path = root.join(m.env());
    if !present(&path)? {
        return Ok(None);
    }
    if !path.is_dir() {
        return Err(Error(5, "expected environment directory".into()));
    }
    let mut h = blake3::Hasher::new();
    for item in walkdir::WalkDir::new(&path).sort_by_file_name() {
        let item = item.map_err(|e| Error(5, e.to_string()))?;
        let p = item.path();
        let rel = p
            .strip_prefix(&path)
            .unwrap()
            .as_os_str()
            .as_encoded_bytes();
        h.update(&(rel.len() as u64).to_le_bytes());
        h.update(rel);
        if item.file_type().is_symlink() {
            h.update(b"L");
            h.update(blake3::hash(fs::read_link(p)?.as_os_str().as_encoded_bytes()).as_bytes());
        } else if item.file_type().is_file() {
            h.update(b"F");
            let mut content = blake3::Hasher::new();
            std::io::copy(&mut fs::File::open(p)?, &mut content)?;
            h.update(content.finalize().as_bytes());
        } else if item.file_type().is_dir() {
            h.update(b"D");
        } else {
            return Err(Error(5, "special file in environment".into()));
        }
    }
    Ok(Some(h.finalize().to_hex().to_string()))
}

#[derive(Serialize, Deserialize)]
struct Journal {
    manager: Manager,
    backup: String,
    before: [Option<String>; 2],
    after: [String; 2],
    original: Option<String>,
    installed: Option<String>,
}
pub struct Install<'a> {
    root: &'a Path,
    store: &'a Store,
    seq: i64,
    backup: PathBuf,
    journal: Journal,
}

fn replace(path: &Path, bytes: &[u8], permissions_from: &Path) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(bytes)?;
    if present(permissions_from)? {
        file.as_file()
            .set_permissions(fs::metadata(permissions_from)?.permissions())?
    }
    file.as_file().sync_all()?;
    file.persist(path)
        .map_err(|e| Error(5, e.error.to_string()))?;
    Ok(())
}

impl<'a> Install<'a> {
    pub fn begin(
        store: &'a Store,
        root: &'a Path,
        m: Manager,
        id: &str,
        files: &[Vec<u8>; 2],
        original: Option<String>,
        before: [Option<String>; 2],
    ) -> Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix("change-")
            .tempdir_in(root.join(".converge"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))?;
        }
        let j = Journal {
            manager: m,
            backup: temp.path().file_name().unwrap().to_str().unwrap().into(),
            before,
            after: files.each_ref().map(|b| digest(b)),
            original,
            installed: None,
        };
        for (i, name) in m.files().iter().enumerate() {
            let path = root.join(name);
            if file_hash(&path)? != j.before[i] {
                return Err(Error(5, format!("{name} changed before backup")));
            }
            if j.before[i].is_some() && j.before[i].as_ref() != Some(&j.after[i]) {
                let dst = temp.path().join(name);
                fs::copy(path, &dst)?;
                fs::File::options().write(true).open(&dst)?.sync_all()?;
                if file_hash(&dst)? != j.before[i] {
                    return Err(Error(5, "backup mismatch".into()));
                }
            }
        }
        if environment(root, m)? != j.original {
            return Err(Error(5, "environment changed during validation".into()));
        }
        store.0.execute(
            "INSERT INTO installs(proposal,state,journal) VALUES (?1,'pending',?2)",
            params![id, serde_json::to_string(&j)?],
        )?;
        Ok(Self {
            store,
            root,
            seq: store.0.last_insert_rowid(),
            backup: temp.keep(),
            journal: j,
        })
    }
    fn record(&self, state: &str) -> Result<()> {
        if self.store.0.execute(
            "UPDATE installs SET state=?1,journal=?2 WHERE seq=?3",
            params![state, serde_json::to_string(&self.journal)?, self.seq],
        )? != 1
        {
            return Err(Error(7, "lost transaction".into()));
        }
        Ok(())
    }
    pub fn install(&self, files: &[Vec<u8>; 2]) -> Result<()> {
        let j = &self.journal;
        if j.original.is_some() {
            fs::rename(
                self.root.join(j.manager.env()),
                self.backup.join(j.manager.env()),
            )?
        }
        for (i, name) in j.manager.files().iter().enumerate() {
            let dst = self.root.join(name);
            if file_hash(&dst)? != j.before[i] {
                return Err(Error(5, "file changed before replacement".into()));
            }
            if j.before[i].as_ref() != Some(&j.after[i]) {
                replace(&dst, &files[i], &dst)?;
            }
        }
        Ok(())
    }
    pub fn commit(&mut self) -> Result<()> {
        self.journal.installed = environment(self.root, self.journal.manager)?;
        if self.journal.manager == Manager::Uv && self.journal.installed.is_none() {
            return Err(Error(5, "missing installed environment".into()));
        }
        self.record("applied")
    }
    pub fn rollback(&self) -> Result<()> {
        self.restore("pending", "rolledBack")
    }
    fn restore(&self, state: &str, end: &str) -> Result<()> {
        let j = &self.journal;
        if !present(&self.backup)? || !self.backup.is_dir() {
            return Err(Error(5, "missing backup directory".into()));
        }
        let strict = state == "applied";
        let mut changed = [false; 2];
        for (i, name) in j.manager.files().iter().enumerate() {
            let now = file_hash(&self.root.join(name))?;
            if !strict && now == j.before[i] {
                continue;
            }
            if now.as_ref() != Some(&j.after[i]) {
                return Err(Error(5, format!("{name} has subsequent edits")));
            }
            if now != j.before[i] {
                if j.before[i].is_some() && file_hash(&self.backup.join(name))? != j.before[i] {
                    return Err(Error(5, format!("missing or corrupt backup for {name}")));
                }
                changed[i] = true;
            }
        }
        let current = environment(self.root, j.manager)?;
        let prior = environment(&self.backup, j.manager)?;
        let restored = !strict && prior.is_none() && current == j.original;
        if !restored && (prior != j.original || (strict && current != j.installed)) {
            return Err(Error(5, "environment edited or missing backup".into()));
        }
        let displaced = self.backup.join("displaced");
        if !restored && current.is_some() && present(&displaced)? {
            return Err(Error(7, "unexpected environment during recovery".into()));
        }
        if strict {
            self.record("undoing")?
        }
        if !restored {
            let env = self.root.join(j.manager.env());
            if current.is_some() {
                fs::rename(&env, displaced)?
            }
            if prior.is_some() {
                fs::rename(self.backup.join(j.manager.env()), env)?
            }
        }
        for (i, name) in j.manager.files().iter().enumerate() {
            if !changed[i] {
                continue;
            }
            let dst = self.root.join(name);
            if j.before[i].is_none() {
                fs::remove_file(dst)?
            } else {
                let src = self.backup.join(name);
                replace(&dst, &fs::read(&src)?, &src)?;
            }
        }
        self.record(end)
    }
}
pub fn undo(root: &Path, id: &str, yes: bool) -> Result<Value> {
    confirm(yes)?;
    drop(Store::open(root, false)?);
    let store = Store::open(root, true)?;
    let _lease = store.lease(root)?;
    let (seq,proposal,state,raw):(i64,String,String,String)=store.0.query_row("SELECT seq,proposal,state,journal FROM installs WHERE state IN ('applied','pending','undoing') ORDER BY seq DESC LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or_else(||Error(2,"nothing to undo".into()))?;
    if proposal != id {
        return Err(Error(
            5,
            "undo requires the latest active transaction ID".into(),
        ));
    }
    let j: Journal = serde_json::from_str(&raw)?;
    crate::packages::check_backup(
        &store,
        root,
        id,
        j.manager,
        &j.before,
        &j.after,
        &j.original,
    )?;
    if !j.backup.starts_with("change-")
        || !j
            .backup
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Error(5, "invalid backup directory".into()));
    }
    let tx = Install {
        store: &store,
        root,
        seq,
        backup: root.join(".converge").join(&j.backup),
        journal: j,
    };
    tx.restore(&state, "undone")?;
    Ok(response(
        "undo",
        None,
        0,
        json!({"id":id,"state":"undone","manager":tx.journal.manager}),
        &["context"],
    ))
}
