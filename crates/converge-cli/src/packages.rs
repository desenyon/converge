//! A proposal identifies both the reviewed inputs and the validated output bytes.
//! Only digests and typed instructions survive a rehearsal.
use crate::{
    Error, Result, Store,
    plan::Goal,
    response,
    runner::{self, Session},
    scan::{Snapshot, scan},
    transaction,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, clap::ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Manager {
    Uv,
    Npm,
}
impl Manager {
    pub fn tool(self) -> &'static str {
        match self {
            Self::Uv => "uv",
            Self::Npm => "npm",
        }
    }
    pub fn files(self) -> [&'static str; 2] {
        match self {
            Self::Uv => ["pyproject.toml", "uv.lock"],
            Self::Npm => ["package.json", "package-lock.json"],
        }
    }
    pub fn env(self) -> &'static str {
        match self {
            Self::Uv => ".venv",
            Self::Npm => "node_modules",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, clap::ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Init,
    Sync,
    Add,
    Remove,
    Update,
}

#[derive(clap::Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[arg(value_enum)]
    action: Action,
    /// Registry names, optionally pinned on add (e.g. httpx==0.28.1 or zod@4)
    packages: Vec<String>,
    #[arg(long, value_enum)]
    manager: Option<Manager>,
    /// Run the project's tests in the disposable copy
    #[arg(long)]
    test: bool,
    #[arg(long)]
    online: bool,
    #[arg(long,default_value="120",value_parser=clap::value_parser!(u64).range(1..=3600))]
    timeout: u64,
}

fn registry_arg(arg: &str, m: Manager, add: bool) -> bool {
    let name = |v: &str| {
        v.starts_with(|c: char| c.is_ascii_alphanumeric())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if arg.len() > 256 {
        return false;
    }
    match m {
        Manager::Uv => {
            if add {
                !arg.contains(['@', '/', ';', ':', '\\'])
                    && arg.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && arg.parse::<pep508_rs::Requirement>().is_ok()
            } else {
                name(arg)
            }
        }
        Manager::Npm => {
            let bare = if let Some(s) = arg.strip_prefix('@') {
                let Some((scope, pkg)) = s.split_once('/') else {
                    return false;
                };
                if !name(scope) {
                    return false;
                }
                pkg
            } else {
                arg
            };
            if let Some((pkg, ver)) = bare.split_once('@') {
                add && name(pkg) && name(ver)
            } else {
                name(bare)
            }
        }
    }
}

fn check_ancestors(root: &Path, m: Manager) -> Result<()> {
    for dir in root.ancestors().skip(1) {
        let file = dir.join(m.files()[0]);
        if file.is_symlink() {
            return Err(Error(
                4,
                "cannot establish workspace boundary through link".into(),
            ));
        }
        if !file.try_exists()? {
            continue;
        }
        let text = fs::read_to_string(&file)?;
        let member = match m {
            Manager::Uv => text
                .parse::<toml::Table>()
                .map_err(|_| Error(4, "invalid ancestor pyproject".into()))?
                .get("tool")
                .and_then(|v| v.get("uv"))
                .and_then(|v| v.get("workspace"))
                .is_some(),
            Manager::Npm => serde_json::from_str::<Value>(&text)?
                .get("workspaces")
                .is_some(),
        };
        if member {
            return Err(Error(
                4,
                format!("ancestor workspace at {}", file.display()),
            ));
        }
    }
    Ok(())
}
impl Request {
    fn resolve(&self, root: &Path, s: &Snapshot) -> Result<Manager> {
        let m = match self.manager {
            Some(m) => m,
            None => match (
                s.paths.contains("pyproject.toml"),
                s.paths.contains("package.json"),
            ) {
                (true, false) => Manager::Uv,
                (false, true) => Manager::Npm,
                _ => return Err(Error(2, "choose --manager uv or npm".into())),
            },
        };
        if !(1..=3600).contains(&self.timeout)
            || self.packages.len() > 100
            || matches!(self.action, Action::Add | Action::Remove) == self.packages.is_empty()
            || self
                .packages
                .iter()
                .any(|p| !registry_arg(p, m, self.action == Action::Add))
        {
            return Err(Error(2,"add/remove require registry packages only. Other actions take no package arguments".into()));
        }
        if !s.issues.is_empty() {
            return Err(Error(4, s.issues.join(", ")));
        }
        check_ancestors(root, m)?;
        let [manifest, lock] = m.files();
        let conflicts: &[&str] = match m {
            Manager::Uv => &["poetry.lock", "Pipfile", "pdm.lock", "uv.toml"],
            Manager::Npm => &[
                ".npmrc",
                "npm-shrinkwrap.json",
                "yarn.lock",
                "bun.lock",
                "bun.lockb",
                "pnpm-lock.yaml",
                "pnpm-workspace.yaml",
            ],
        };
        for f in conflicts {
            if root.join(f).try_exists()? {
                return Err(Error(4, format!("unsupported configuration {f}")));
            }
        }
        if self.action == Action::Init {
            if root.join(manifest).try_exists()? || root.join(lock).try_exists()? {
                return Err(Error(4, "init requires an absent manifest and lock".into()));
            }
        } else if !s
            .projects
            .iter()
            .any(|p| p.manifest == manifest && !p.workspace && p.manager == m.tool())
        {
            return Err(Error(
                4,
                format!("expected standalone {} project", m.tool()),
            ));
        }
        Ok(m)
    }
    fn session<'a>(&self, dir: &'a Path, m: Manager) -> Session<'a> {
        Session {
            port: None,
            tool: m.tool(),
            dir,
            online: self.online,
            timeout: self.timeout,
            commands: vec![],
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Approval {
    // Older installs omitted this field. Their original byte representation
    // must remain reproducible for undo after a binary upgrade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    producer: Option<String>,
    request: Request,
    manager: Manager,
    source: String,
    previous: Option<String>,
    version: String,
    before: [Option<String>; 2],
    changes: Vec<Value>,
    digests: [String; 2],
}
impl Approval {
    fn id(&self, root: &Path) -> Result<String> {
        let producer = self.producer.as_deref().unwrap_or("0.2.0");
        let body = serde_json::to_vec(&(producer, root, self))?;
        Ok(blake3::hash(&body).to_hex().to_string())
    }
}

fn read_files(dir: &Path, m: Manager) -> Result<[Vec<u8>; 2]> {
    let read = |name: &str| {
        let path = dir.join(name);
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file() || metadata.len() > 8 * 1024 * 1024 {
            return Err(Error(5, format!("invalid candidate {name}")));
        }
        Ok(fs::read(path)?)
    };
    let [a, b] = m.files();
    Ok([read(a)?, read(b)?])
}
pub fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

struct Candidate {
    approval: Approval,
    files: [Vec<u8>; 2],
    checks: Vec<Value>,
}
async fn validate(
    root: &Path,
    s: &Snapshot,
    request: Request,
    m: Manager,
    previous: Option<String>,
) -> Result<Candidate> {
    let tmp = runner::stage(root, &s.fingerprint)?;
    let dir = tmp.path();
    let [manifest, lock] = m.files();
    let lock = dir.join(lock);
    let before = runner::versions(&lock)?;
    let mut session = request.session(dir, m);
    let version = session.command(&["--version"]).await?;
    if request.action == Action::Init {
        let initial = match m {
            Manager::Uv => {
                "[project]\nname = \"app\"\nversion = \"0.1.0\"\nrequires-python = \">=3.11\"\ndependencies = []\n"
            }
            Manager::Npm => {
                "{\n  \"name\": \"app\",\n  \"version\": \"0.1.0\",\n  \"private\": true\n}\n"
            }
        };
        fs::write(dir.join(manifest), initial)?;
    }
    let mut args = match (request.action, m) {
        (Action::Sync, _) if lock.try_exists()? => vec![],
        (Action::Add, Manager::Uv) => vec!["add", "--no-sync"],
        (Action::Remove, Manager::Uv) => vec!["remove", "--no-sync"],
        (Action::Update, Manager::Uv) => vec!["lock", "--upgrade"],
        (_, Manager::Uv) => vec!["lock"],
        (Action::Remove, Manager::Npm) => {
            vec!["uninstall", "--package-lock-only", "--ignore-scripts"]
        }
        (Action::Update, Manager::Npm) => vec!["update", "--package-lock-only", "--ignore-scripts"],
        (_, Manager::Npm) => vec!["install", "--package-lock-only", "--ignore-scripts"],
    };
    if !args.is_empty() {
        args.extend(request.packages.iter().map(String::as_str));
        session.command(&args).await?;
    }
    let files = read_files(dir, m)?;
    let changes = runner::delta(&before, &lock)?;
    let pytest = request.test
        && m == Manager::Uv
        && scan(dir)?
            .projects
            .iter()
            .any(|p| p.manifest == manifest && p.packages.contains("pytest"));
    session
        .pipeline(
            &lock,
            &[if request.test {
                Goal::Test
            } else {
                Goal::Verify
            }],
            pytest,
            false,
        )
        .await?;
    if files != read_files(dir, m)? {
        return Err(Error(5, "manifest or lock changed during checks".into()));
    }
    let approval = Approval {
        producer: Some(env!("CARGO_PKG_VERSION").into()),
        request,
        manager: m,
        source: s.fingerprint.clone(),
        previous,
        version: version.chars().take(100).collect(),
        before: m.files().map(|f| s.inputs.get(f).cloned()),
        changes,
        digests: files.each_ref().map(|b| digest(b)),
    };
    Ok(Candidate {
        approval,
        files,
        checks: session.commands,
    })
}

pub fn confirm(yes: bool) -> Result<()> {
    if yes {
        Ok(())
    } else {
        Err(Error(2, "explicit approval with --yes required".into()))
    }
}
pub async fn propose(root: &Path, request: Request, yes: bool) -> Result<Value> {
    confirm(yes)?;
    let s = scan(root)?;
    let m = request.resolve(root, &s)?;
    let store = Store::open(root, true)?;
    let _lease = store.lease(root)?;
    transaction::ready(&store)?;
    let previous = transaction::environment(root, m)?;
    let c = validate(root, &s, request, m, previous).await?;
    let a = &c.approval;
    let id = a.id(root)?;
    let mut data = summary(root, &id, a, true);
    data["commands"] = json!(c.checks);
    store.0.execute(
        "INSERT OR IGNORE INTO proposals(id,body) VALUES (?1,?2)",
        params![id, serde_json::to_string(a)?],
    )?;
    Ok(response(
        "package",
        Some(&s),
        0,
        data,
        &["review changes before apply"],
    ))
}

fn load(store: &Store, root: &Path, id: &str) -> Result<Approval> {
    let a = load_for_recovery(store, root, id)?;
    if a.producer.as_deref() != Some(env!("CARGO_PKG_VERSION")) {
        return Err(Error(
            5,
            "CLI version changed, prepare a fresh proposal".into(),
        ));
    }
    Ok(a)
}

fn load_for_recovery(store: &Store, root: &Path, id: &str) -> Result<Approval> {
    let body: String = store
        .0
        .query_row("SELECT body FROM proposals WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| Error(2, "unknown proposal ID".into()))?;
    let a: Approval = serde_json::from_str(&body)?;
    if a.id(root)? != id {
        return Err(Error(
            5,
            "proposal contents or checkout identity changed".into(),
        ));
    }
    Ok(a)
}

pub fn check_backup(
    store: &Store,
    root: &Path,
    id: &str,
    m: Manager,
    before: &[Option<String>; 2],
    after: &[String; 2],
    original: &Option<String>,
) -> Result<()> {
    let a = load_for_recovery(store, root, id)?;
    if m != a.manager || before != &a.before || after != &a.digests || original != &a.previous {
        return Err(Error(5, "journal mismatch, refusing to restore".into()));
    }
    Ok(())
}

fn summary(root: &Path, id: &str, a: &Approval, current: bool) -> Value {
    let files: Vec<_> = a
        .manager
        .files()
        .iter()
        .enumerate()
        .map(|(i, name)| {
            json!({
                "path":name,"before":a.before[i],"after":a.digests[i]
            })
        })
        .collect();
    json!({
        "id":id,"state":if current {"validated"} else {"stale"},
        "suggestedCommand":current.then(||crate::suggestion("apply",root,id,a.request.online,false)),
        "manager":a.manager,"request":a.request,"version":a.version,
        "files":files,"changes":a.changes,"environment":a.manager.env(),
        "replaceEnvironment":a.previous.is_some(),"validatedSource":a.source
    })
}

pub fn review(root: &Path, id: &str) -> Result<Value> {
    let store = Store::open(root, false)?;
    let a = load(&store, root, id)?;
    let s = scan(root)?;
    let mut blockers = vec![];
    if s.fingerprint != a.source {
        blockers.push("source changed".to_owned())
    }
    if transaction::environment(root, a.manager)? != a.previous {
        blockers.push("environment changed".to_owned())
    }
    if let Err(e) = a.request.resolve(root, &s) {
        blockers.push(e.1)
    }
    if let Err(e) = transaction::ready(&store) {
        blockers.push(e.1)
    }
    let current = blockers.is_empty();
    let mut data = summary(root, id, &a, current);
    data["blockers"] = json!(blockers);
    Ok(response(
        "review",
        Some(&s),
        u8::from(!current),
        data,
        if current {
            &["review before apply"]
        } else {
            &["prepare a new proposal"]
        },
    ))
}

pub async fn apply(root: &Path, id: &str, yes: bool, online: bool) -> Result<Value> {
    confirm(yes)?;
    let store = Store::open(root, false)?;
    load(&store, root, id)?;
    drop(store);
    let store = Store::open(root, true)?;
    let _lease = store.lease(root)?;
    transaction::ready(&store)?;
    let a = load(&store, root, id)?;
    if a.request.online != online {
        return Err(Error(2, "proposal or network policy mismatch".into()));
    }
    let s = scan(root)?;
    if a.source != s.fingerprint {
        return Err(Error(5, "source changed, prepare another proposal".into()));
    }
    let m = a.request.resolve(root, &s)?;
    let previous = transaction::environment(root, m)?;
    if previous != a.previous {
        return Err(Error(5, "environment changed since proposal".into()));
    }
    let c = validate(root, &s, a.request, m, previous).await?;
    let live = scan(root)?;
    c.approval.request.resolve(root, &live)?;
    if c.approval.id(root)? != id || live.fingerprint != s.fingerprint {
        return Err(Error(
            5,
            "candidate or checkout changed, prepare another proposal".into(),
        ));
    }
    let mut session = c.approval.request.session(root, m);
    let mut tx = transaction::Install::begin(
        &store,
        root,
        m,
        id,
        &c.files,
        c.approval.previous,
        c.approval.before,
    )?;
    let result = async {
        tx.install(&c.files)?;
        session
            .pipeline(&root.join(m.files()[1]), &[Goal::Verify], false, false)
            .await?;
        match m {
            Manager::Uv => session.command(&["sync", "--check", "--frozen"]).await?,
            Manager::Npm => session.command(&["ls", "--depth=0", "--json"]).await?,
        };
        if read_files(root, m)? != c.files {
            return Err(Error(5, "installed files differ from proposal".into()));
        }
        tx.commit()
    }
    .await;
    if let Err(cause) = result {
        return match tx.rollback() {
            Ok(()) => Err(Error(6, format!("installation rolled back: {}", cause.1))),
            Err(e) => Err(Error(
                7,
                format!("recovery required for {id}: {} ({})", e.1, cause.1),
            )),
        };
    }
    Ok(response(
        "apply",
        Some(&s),
        0,
        json!({"id":id,"state":"applied","undoCommand":crate::suggestion("undo",root,id,false,false),"manager":m,"environment":m.env(),"commands":session.commands,"changes":c.approval.changes}),
        &["history", "undo"],
    ))
}
