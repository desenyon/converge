//! Copy-only tasks share a checkout lock. Package writers still require exclusive access.
use crate::{Error, Result, plan::Plan};
use fs2::FileExt;
use std::{collections::BTreeSet, fs::File, net::TcpListener, path::Path};

fn lock(root: &Path, name: &str, shared: bool) -> Result<File> {
    let p = root.join(".converge").join(name);
    if p.is_symlink() {
        return Err(Error(5, "linked claim file".into()));
    }
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p)?;
    if shared {
        FileExt::try_lock_shared(&file)
    } else {
        FileExt::try_lock_exclusive(&file)
    }
    .map_err(|_| Error(5, "checkout, project or port already claimed".into()))?;
    Ok(file)
}
pub fn enter(root: &Path) -> Result<File> {
    lock(root, "work.lock", true)
}
pub fn claim(root: &Path, plan: &Plan) -> Result<Vec<File>> {
    let mut names = BTreeSet::from([format!("plan-{}.lock", plan.id)]);
    for step in &plan.steps {
        if let Some(path) = &step.manifest {
            names.insert(format!("project-{}.lock", blake3::hash(path.as_bytes())));
        }
    }
    if let Some(port) = plan.policy.port {
        names.insert(format!("port-{port}.lock"));
    }
    let files = names
        .iter()
        .map(|n| lock(root, n, false))
        .collect::<Result<Vec<_>>>()?;
    if let Some(port) = plan.policy.port {
        TcpListener::bind(("127.0.0.1", port))
            .map_err(|_| Error(5, format!("port {port} in use")))?;
    }
    Ok(files)
}
