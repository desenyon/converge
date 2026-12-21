//! One-use local operator grants. No authority lives in the repository database.
use crate::{Error, Result, Store, plan, response, scan};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error(5, "invalid clock".into()))?
        .as_secs())
}
fn directory(root: &Path) -> Result<PathBuf> {
    let dir = std::env::home_dir()
        .ok_or_else(|| Error(3, "missing home".into()))?
        .canonicalize()?
        .join(".converge-grants");
    if dir.starts_with(root) || dir.is_symlink() {
        return Err(Error(5, "unsafe grant directory".into()));
    }
    Ok(dir)
}
pub fn issue(root: &Path, id: &str, yes: bool, ttl: u64) -> Result<Value> {
    crate::packages::confirm(yes)?;
    let store = Store::open(root, false)?;
    let s = scan::scan(root)?;
    let plan = plan::compile(&s, root, store.policy(id)?)?;
    if plan.id != id || !plan.blockers.is_empty() || plan.policy.online {
        return Err(Error(
            4,
            "only current, unblocked offline plans can be authorized".into(),
        ));
    }
    let dir = directory(root)?;
    if !dir.try_exists()? {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&dir)?;
    }
    let expires = now()? + ttl;
    let mut f = tempfile::Builder::new()
        .prefix("grant-")
        .rand_bytes(32)
        .tempfile_in(dir)?;
    serde_json::to_writer(&mut f, &json!({"id":id,"root":root,"expires":expires}))?;
    f.flush()?;
    let (_, path) = f.keep().map_err(|e| Error(3, e.error.to_string()))?;
    let grant = path.file_name().unwrap().to_str().unwrap();
    Ok(response(
        "authorize",
        Some(&s),
        0,
        json!({"id":id,"expires":expires,"grant":grant,"suggestedCommand":["converge","mcp","serve",root,"--grant",grant]}),
        &["start one trusted MCP client"],
    ))
}
pub fn consume(root: &Path, key: &str, id: &str) -> Result<()> {
    if key.len() != 38
        || !key.starts_with("grant-")
        || !key[6..].bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(Error(2, "invalid grant".into()));
    }
    let path = directory(root)?.join(key);
    let denied = || {
        Error(
            4,
            "grant missing, expired, mismatched or already used".into(),
        )
    };
    if path.is_symlink() {
        return Err(denied());
    }
    let grant: Value = serde_json::from_slice(&fs::read(&path).map_err(|_| denied())?)?;
    if grant["id"] != id || grant["root"] != json!(root) {
        return Err(denied());
    }
    // Exactly one competing process can remove the grant before execution.
    fs::remove_file(path).map_err(|_| denied())?;
    if grant["expires"].as_u64().unwrap_or_default() <= now()? {
        return Err(denied());
    }
    Ok(())
}
