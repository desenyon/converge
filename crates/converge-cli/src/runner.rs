//! Explicitly authorized verification. A copied tree is not an OS security boundary.
use crate::{
    Error, Result,
    plan::{Goal, Plan, Step},
    scan::{directory, entries, inventory},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

async fn drain(mut r: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let n = r.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&buffer[..n]);
        if tail.len() > 16384 {
            tail.drain(..tail.len() - 16384);
        }
    }
    Ok(tail)
}
fn diagnostic(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| {
            let l = line.to_ascii_lowercase();
            if [
                "token",
                "secret",
                "password",
                "api_key",
                "authorization",
                "bearer ",
                "private key",
                "://",
            ]
            .iter()
            .any(|key| l.contains(key))
            {
                "[redacted]".into()
            } else {
                line.chars().filter(|c| !c.is_control()).collect::<String>()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub(crate) struct Session<'a> {
    pub dir: &'a Path,
    pub online: bool,
    pub port: Option<u16>,
    pub timeout: u64,
    pub commands: Vec<Value>,
    pub tool: &'a str,
}
impl Session<'_> {
    pub async fn pipeline(
        &mut self,
        lock: &Path,
        pipeline: &[Goal],
        pytest: bool,
        workspace: bool,
    ) -> Result<()> {
        let mut installed = false;
        for &goal in pipeline {
            match self.tool {
                "uv" => {
                    if goal == Goal::Update {
                        self.command(&["lock", "--upgrade"]).await?;
                    } else if !installed && !lock.exists() {
                        self.command(&["lock"]).await?;
                    }
                    self.command(&["lock", "--check"]).await?;
                    if goal != Goal::Update {
                        if !installed {
                            self.command(&["sync", "--frozen"]).await?;
                            self.command(&["run","--no-sync","python","-I","-c","import sys,pathlib; assert pathlib.Path(sys.prefix).resolve() == (pathlib.Path.cwd()/'.venv').resolve()"]).await?;
                            installed = true;
                        }
                        if goal == Goal::Test {
                            if pytest {
                                self.command(&["run", "--no-sync", "python", "-m", "pytest", "-q"])
                                    .await?;
                            } else {
                                let start = if self.dir.join("tests").is_dir() {
                                    "tests"
                                } else {
                                    "."
                                };
                                let script = "import sys, unittest; suite=unittest.defaultTestLoader.discover(sys.argv[1]); sys.exit(42 if not suite.countTestCases() else int(not unittest.TextTestRunner().run(suite).wasSuccessful()))";
                                self.command(&["run", "--no-sync", "python", "-c", script, start])
                                    .await?;
                            }
                        } else if goal == Goal::Build {
                            self.command(&["build"]).await?;
                        }
                    }
                }
                "npm" => {
                    if goal == Goal::Update {
                        self.command(&["update", "--package-lock-only", "--ignore-scripts"])
                            .await?;
                    } else {
                        if !installed && !lock.exists() {
                            self.command(&["install", "--package-lock-only", "--ignore-scripts"])
                                .await?;
                        }
                        if !installed {
                            self.command(&["ci", "--ignore-scripts"]).await?;
                            installed = true;
                        }
                        if matches!(goal, Goal::Test | Goal::Build) {
                            self.command(&[
                                "run",
                                if goal == Goal::Test { "test" } else { "build" },
                            ])
                            .await?;
                        }
                    }
                }
                "cargo" => {
                    let args: &[&str] = match goal {
                        Goal::Update => &["update"],
                        Goal::Test => &["test", "--locked"],
                        Goal::Build => &["build", "--locked"],
                        _ => &["check", "--locked"],
                    };
                    let mut args = args.to_vec();
                    if workspace && goal != Goal::Update {
                        args.push("--workspace");
                    }
                    self.command(&args).await?;
                }
                _ => return Err(Error(8, "unsupported adapter".into())),
            }
        }
        Ok(())
    }
    pub async fn command(&mut self, args: &[&str]) -> Result<String> {
        let start = Instant::now();
        let program = if cfg!(windows) && self.tool == "npm" {
            "npm.cmd"
        } else {
            self.tool
        };
        let mut c = Command::new(program);
        c.current_dir(self.dir)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SYSTEMROOT",
            "COMSPEC",
            "TMPDIR",
            "TEMP",
            "TMP",
            "PATHEXT",
            "LANG",
            "RUSTUP_HOME",
            "CARGO_HOME",
            "UV_CACHE_DIR",
        ] {
            if let Some(v) = std::env::var_os(key) {
                c.env(key, v);
            }
        }
        if let Some(port) = self.port {
            c.env("PORT", port.to_string());
        }
        let mut argv = vec![];
        match self.tool {
            "uv" => {
                c.env("UV_PROJECT_ENVIRONMENT", self.dir.join(".venv"))
                    .env("UV_PYTHON_DOWNLOADS", "never")
                    .env("UV_NO_PROGRESS", "1");
            }
            "npm" => {
                c.env("npm_config_ignore_scripts", "true")
                    .env("npm_config_audit", "false")
                    .env("npm_config_fund", "false")
                    .env("npm_config_update_notifier", "false");
            }
            "cargo" => {
                c.env("CARGO_TARGET_DIR", self.dir.join("target"));
                // rustc needs the Visual Studio locator and SDK paths. Without
                // them a Git installation's Unix link.exe can shadow MSVC.
                #[cfg(windows)]
                for key in [
                    "ProgramFiles(x86)",
                    "ProgramFiles",
                    "ProgramData",
                    "LOCALAPPDATA",
                    "WINDIR",
                    "SystemDrive",
                    "VSINSTALLDIR",
                    "VCINSTALLDIR",
                    "VCToolsVersion",
                    "VSCMD_ARG_TGT_ARCH",
                    "WindowsSdkDir",
                    "WindowsSDKVersion",
                    "INCLUDE",
                    "LIB",
                    "LIBPATH",
                ] {
                    if let Some(value) = std::env::var_os(key) {
                        c.env(key, value);
                    }
                }
            }
            _ => return Err(Error(8, "unsupported project adapter".into())),
        }
        if !self.online {
            argv.push("--offline")
        }
        argv.extend_from_slice(args);
        let mut child = c
            .args(&argv)
            .spawn()
            .map_err(|e| Error(8, format!("{}: {e}", self.tool)))?;
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let task = async { tokio::try_join!(child.wait(), drain(out), drain(err)) };
        let (status, out, err) =
            match tokio::time::timeout(Duration::from_secs(self.timeout), task).await {
                Ok(r) => r?,
                Err(_) => {
                    let _ = child.kill().await;
                    return Err(Error(5, format!("{} exceeded command timeout", self.tool)));
                }
            };
        if (status.code() == Some(42)
            && args
                .iter()
                .any(|a| a.contains("unittest.defaultTestLoader")))
            || (status.code() == Some(5) && args.contains(&"pytest"))
        {
            return Err(Error(5, "no tests discovered".into()));
        }
        if !status.success() {
            return Err(Error(
                5,
                format!(
                    "{} {} failed ({status})\n{}\n{}",
                    self.tool,
                    argv.join(" "),
                    diagnostic(&out),
                    diagnostic(&err)
                ),
            ));
        }
        let mut receipt =
            json!({"tool":self.tool,"args":argv,"millis":start.elapsed().as_millis(),"exitCode":0});
        if args == ["--version"] {
            receipt["version"] = json!(diagnostic(&out).chars().take(100).collect::<String>());
        }
        self.commands.push(receipt);
        Ok(diagnostic(&out))
    }
}

pub fn versions(lock: &Path) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut v = BTreeMap::<String, BTreeSet<String>>::new();
    if !lock.try_exists()? {
        return Ok(v);
    }
    let bytes = fs::read_to_string(lock)?;
    if lock.extension().is_some_and(|ext| ext == "json") {
        let doc: Value = serde_json::from_str(&bytes)?;
        if let Some(items) = doc["packages"].as_object() {
            for (name, p) in items {
                if !name.is_empty()
                    && let Some(version) = p["version"].as_str()
                {
                    v.entry(name.clone()).or_default().insert(version.into());
                }
            }
        }
    } else {
        let doc = bytes
            .parse::<toml::Table>()
            .map_err(|_| Error(5, "invalid package lock".into()))?;
        if let Some(items) = doc.get("package").and_then(toml::Value::as_array) {
            for p in items {
                if let (Some(name), Some(ver)) = (
                    p.get("name").and_then(toml::Value::as_str),
                    p.get("version").and_then(toml::Value::as_str),
                ) {
                    v.entry(name.into()).or_default().insert(ver.into());
                }
            }
        }
    }
    Ok(v)
}
pub fn stage(root: &Path, fingerprint: &str) -> Result<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    if tmp.path().starts_with(root) {
        return Err(Error(
            5,
            "choose a temporary directory outside the target".into(),
        ));
    }
    let mut total = 0;
    for e in entries(root) {
        let e = e.map_err(|e| Error(5, e.to_string()))?;
        if e.depth() == 0 {
            continue;
        }
        let path = e.path();
        let dst = tmp.path().join(path.strip_prefix(root).unwrap());
        if e.file_type().is_dir() {
            fs::create_dir(dst)?;
        } else if e.file_type().is_file() {
            total += fs::metadata(path)?.len();
            if total > 2_147_483_648u64 {
                return Err(Error(5, "2 GiB copy limit exceeded".into()));
            }
            fs::copy(path, dst)?;
        } else {
            return Err(Error(5, "refusing special file".into()));
        }
    }
    if inventory(tmp.path(), false)?.fingerprint != fingerprint {
        return Err(Error(5, "input changed while staging".into()));
    }
    Ok(tmp)
}

pub async fn execute(root: &Path, plan: &Plan, step: &Step) -> Result<Value> {
    let Some(manifest) = &step.manifest else {
        return Ok(json!({"checked":"source inventory","fingerprint":plan.fingerprint}));
    };
    if step.pipeline == [Goal::Research] {
        return Ok(
            json!({"checked":"manifest inventory","manifest":manifest,"manager":step.manager,"fingerprint":plan.fingerprint}),
        );
    }
    let tmp = stage(root, &plan.fingerprint)?;
    let dir = tmp.path().join(directory(manifest));
    let update = step.pipeline.contains(&Goal::Update);
    let mut session = Session {
        dir: &dir,
        tool: &step.manager,
        commands: vec![],
        online: plan.policy.online,
        port: plan.policy.port,
        timeout: plan.policy.timeout,
    };
    session.command(&["--version"]).await?;
    let lock = dir.join(match step.manager.as_str() {
        "uv" => "uv.lock",
        "npm" => "package-lock.json",
        _ => "Cargo.lock",
    });
    let generated = !lock.exists();
    let before = if update {
        versions(&lock)?
    } else {
        BTreeMap::new()
    };
    session
        .pipeline(&lock, &step.pipeline, step.pytest, step.workspace)
        .await?;
    if !lock.is_file() || lock.is_symlink() {
        return Err(Error(5, "expected a regular lockfile".into()));
    }
    let mut receipt = json!({"manifest":manifest,"commands":session.commands,"generatedLock":generated,"lockDigest":blake3::hash(&fs::read(&lock)?).to_hex().to_string(),"scope":"temporary copy"});
    if update {
        let changes = delta(&before, &lock)?;
        receipt["changes"] = json!(changes);
    }
    Ok(receipt)
}

pub fn delta(before: &BTreeMap<String, BTreeSet<String>>, lock: &Path) -> Result<Vec<Value>> {
    let after = versions(lock)?;
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let changes: Vec<_> = keys
        .into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .map(|k| json!({"package":k,"before":before.get(k),"after":after.get(k)}))
        .collect();
    Ok(changes)
}
