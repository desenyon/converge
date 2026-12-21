//! Sorted, process-free discovery. Content hashing also covers ordinary source files.
use crate::{Error, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};
use walkdir::WalkDir;
use yaml_rust2::{Yaml, YamlLoader};

#[derive(Default, Serialize)]
pub struct Project {
    pub manifest: String,
    #[serde(skip)]
    pub name: Option<String>,
    pub manager: String,
    pub runtime: Option<String>,
    pub packages: BTreeSet<String>,
    pub tasks: BTreeSet<String>,
    pub workspace: bool,
    pub members: BTreeSet<String>,
    pub lock: Option<String>,
}
#[derive(Default, Serialize)]
pub struct Snapshot {
    pub fingerprint: String,
    pub files: usize,
    pub bytes: u64,
    pub evidence: Vec<String>,
    pub projects: Vec<Project>,
    pub services: Vec<Value>,
    pub resources: Vec<Value>,
    pub variables: BTreeSet<String>,
    #[serde(skip)]
    pub variable_files: BTreeMap<String, BTreeSet<String>>,
    pub issues: Vec<String>,
    pub uncertainty: Vec<String>,
    pub images: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    pub paths: BTreeSet<String>,
    #[serde(skip)]
    pub inputs: BTreeMap<String, String>,
}
pub fn entries(root: &Path) -> impl Iterator<Item = walkdir::Result<walkdir::DirEntry>> {
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !excluded(e.file_name().to_str()))
}
fn interesting(name: &str) -> bool {
    matches!(
        name,
        "pyproject.toml"
            | "package.json"
            | "Cargo.toml"
            | "uv.lock"
            | "poetry.lock"
            | "package-lock.json"
            | "Cargo.lock"
            | "go.mod"
            | "go.sum"
            | "bun.lock"
            | "yarn.lock"
            | "Dockerfile"
            | "Makefile"
            | "justfile"
            | ".python-version"
            | ".nvmrc"
            | "rust-toolchain.toml"
            | ".tool-versions"
            | "requirements.txt"
            | "requirements.in"
            | "setup.cfg"
            | "setup.py"
            | "Pipfile"
            | "Gemfile"
            | "pom.xml"
            | "build.gradle"
            | "AGENTS.md"
            | "README.md"
    ) || name.starts_with(".env")
        || name.ends_with(".yml")
        || name.ends_with(".yaml")
}
// Hash ordinary files on a bounded number of workers. Evidence parsing and
// aggregation stay in lexical walk order so scheduling cannot change a plan ID.
struct Input {
    entry: walkdir::DirEntry,
    rel: String,
    digest: Option<(u64, blake3::Hash)>,
}
fn stream(path: &Path) -> Result<(u64, blake3::Hash)> {
    let mut h = blake3::Hasher::new();
    let size = std::io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok((size, h.finalize()))
}
fn hash_sources(inputs: &mut [Input]) -> Result<()> {
    for item in inputs {
        if item.entry.file_type().is_file()
            && !interesting(item.entry.file_name().to_str().unwrap())
        {
            item.digest = Some(stream(item.entry.path())?)
        }
    }
    Ok(())
}
fn collect_inputs(root: &Path) -> Result<Vec<Input>> {
    let mut inputs = Vec::new();
    for entry in entries(root) {
        let entry = entry.map_err(|e| Error(3, e.to_string()))?;
        if entry.file_type().is_dir() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .ok_or_else(|| Error(3, "non UTF-8 path".into()))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        inputs.push(Input {
            entry,
            rel,
            digest: None,
        });
    }
    if inputs.len() < 256 {
        hash_sources(&mut inputs)?
    } else {
        let workers = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(4);
        let chunk = inputs.len().div_ceil(workers);
        std::thread::scope(|scope| -> Result<()> {
            let jobs = inputs
                .chunks_mut(chunk)
                .map(|slice| scope.spawn(|| hash_sources(slice)))
                .collect::<Vec<_>>();
            for job in jobs {
                job.join()
                    .map_err(|_| Error(3, "hash worker failed".into()))??
            }
            Ok(())
        })?;
    }
    Ok(inputs)
}
pub fn scan(root: &Path) -> Result<Snapshot> {
    inventory(root, true)
}
pub fn inventory(root: &Path, retain_inputs: bool) -> Result<Snapshot> {
    if !root.is_dir() {
        return Err(Error(3, "expected a directory".into()));
    }
    let mut s = Snapshot::default();
    let mut hash = blake3::Hasher::new();
    let mut buf = Vec::new();
    for Input { entry, rel, digest } in collect_inputs(root)? {
        if !entry.file_type().is_file() {
            s.issues
                .push(format!("{rel}: links and special files cannot be staged"));
            continue;
        }
        let path = entry.path();
        let mut parse = false;
        let (size, value) = if let Some(info) = digest {
            info
        } else {
            let size = entry.metadata().map_err(|e| Error(3, e.to_string()))?.len();
            if size > 8 * 1024 * 1024 {
                s.issues.push(format!("{rel}: oversized evidence"));
                stream(path)?
            } else {
                buf.clear();
                fs::File::open(path)?.take(size + 1).read_to_end(&mut buf)?;
                if buf.len() as u64 != size {
                    return Err(Error(3, "source changed while reading".into()));
                }
                parse = true;
                (size, blake3::hash(&buf))
            }
        };
        s.files += 1;
        s.bytes += size;
        hash.update(&(rel.len() as u64).to_le_bytes());
        hash.update(rel.as_bytes());
        hash.update(&size.to_le_bytes());
        hash.update(value.as_bytes());
        if parse {
            let name = entry.file_name().to_str().unwrap();
            s.paths.insert(rel.clone());
            let unrelated_yaml = (name.ends_with(".yaml") || name.ends_with(".yml"))
                && !buf.windows(11).any(|w| w == b"apiVersion:")
                && !buf.windows(9).any(|w| w == b"services:")
                && !name.contains("compose")
                && !name.starts_with("environment.")
                && name != "pnpm-lock.yaml";
            if !unrelated_yaml {
                s.evidence.push(rel.clone());
                if std::str::from_utf8(&buf)
                    .ok()
                    .and_then(|text| ingest(&mut s, &rel, name, text))
                    .is_none()
                {
                    s.issues
                        .push(format!("{rel}: invalid or unsupported syntax"))
                }
            }
        }
        if retain_inputs {
            s.inputs.insert(rel, value.to_hex().to_string());
        }
    }
    for project in &mut s.projects {
        let prefix = directory(&project.manifest);
        for lock in match project.manager.as_str() {
            "uv" => &["uv.lock"][..],
            "cargo" => &["Cargo.lock"],
            "npm" => &[
                "package-lock.json",
                "pnpm-lock.yaml",
                "yarn.lock",
                "bun.lock",
            ],
            "go" => &["go.sum"],
            "poetry" => &["poetry.lock"],
            _ => &[],
        } {
            let path = format!("{prefix}{lock}");
            if s.paths.contains(&path) {
                if project.lock.is_some() {
                    s.issues
                        .push(format!("{}: competing lockfiles", project.manifest))
                }
                project.lock = Some(path);
                if let Some(other) = match *lock {
                    "pnpm-lock.yaml" => Some("pnpm"),
                    "yarn.lock" => Some("yarn"),
                    "bun.lock" => Some("bun"),
                    _ => None,
                } {
                    project.manager = other.into()
                }
            }
        }
    }
    s.fingerprint = hash.finalize().to_hex().to_string();
    if s.projects.is_empty() {
        s.uncertainty.push("No recognized package project".into())
    }
    if !s.services.is_empty() || !s.resources.is_empty() {
        s.uncertainty
            .push("Infrastructure declarations only. Live readiness has not been checked.".into())
    }
    Ok(s)
}
pub fn directory(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}
fn ingest(s: &mut Snapshot, path: &str, name: &str, text: &str) -> Option<()> {
    let mut p = Project {
        manifest: path.into(),
        ..Default::default()
    };
    match name {
        "pyproject.toml" | "Cargo.toml" => {
            let doc = text.parse::<toml::Table>().ok()?;
            if name == "Cargo.toml" {
                p.name = doc
                    .get("package")
                    .and_then(|v| v.get("name"))
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
                p.manager = "cargo".into();
                p.workspace = doc.contains_key("workspace");
                if let Some(ws) = doc.get("workspace") {
                    if let Some(members) = ws.get("members") {
                        for m in members.as_array()? {
                            let member = m.as_str()?.trim_end_matches('/');
                            if member.contains(['*', '?', '[']) {
                                s.uncertainty
                                    .push(format!("{path}: workspace glob left to Cargo"));
                                continue;
                            }
                            p.members
                                .insert(format!("{}{member}/Cargo.toml", directory(path)));
                        }
                    }
                    if let Some(exclude) = ws.get("exclude") {
                        for m in exclude.as_array()? {
                            p.members.remove(&format!(
                                "{}{}/Cargo.toml",
                                directory(path),
                                m.as_str()?.trim_end_matches('/')
                            ));
                        }
                    }
                }
                p.runtime = doc
                    .get("package")
                    .and_then(|v| v.get("rust-version"))
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
                for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    if let Some(m) = doc.get(key) {
                        p.packages.extend(m.as_table()?.keys().cloned())
                    }
                }
            } else {
                let tool = doc.get("tool");
                let poetry = tool.and_then(|t| t.get("poetry"));
                p.manager = if poetry.is_some() {
                    "poetry"
                } else if doc.contains_key("project") {
                    "uv"
                } else {
                    "python-config"
                }
                .into();
                p.workspace = tool
                    .and_then(|t| t.get("uv"))
                    .and_then(|v| v.get("workspace"))
                    .is_some();
                if let Some(m) = poetry.and_then(|t| t.get("dependencies")) {
                    p.packages.extend(m.as_table()?.keys().cloned());
                }
                if let Some(project) = doc.get("project") {
                    p.name = Some(project.get("name")?.as_str()?.to_owned());
                    p.runtime = project
                        .get("requires-python")
                        .and_then(toml::Value::as_str)
                        .map(str::to_owned);
                    if let Some(d) = project.get("dependencies") {
                        for dep in d.as_array()? {
                            p.packages.insert(
                                dep.as_str()?
                                    .parse::<pep508_rs::Requirement>()
                                    .ok()?
                                    .name
                                    .to_string(),
                            );
                        }
                    }
                    if let Some(scripts) = project.get("scripts") {
                        p.tasks.extend(scripts.as_table()?.keys().cloned())
                    }
                }
                for groups in [
                    doc.get("dependency-groups"),
                    doc.get("project")
                        .and_then(|t| t.get("optional-dependencies")),
                ]
                .into_iter()
                .flatten()
                {
                    for deps in groups.as_table()?.values() {
                        for d in deps.as_array()? {
                            if let Some(raw) = d.as_str() {
                                p.packages.insert(
                                    raw.parse::<pep508_rs::Requirement>().ok()?.name.to_string(),
                                );
                            }
                        }
                    }
                }
            }
        }
        "package.json" => {
            let doc: Value = serde_json::from_str(text).ok()?;
            doc.as_object()?;
            p.name = doc["name"].as_str().map(str::to_owned);
            p.manager = match doc["packageManager"]
                .as_str()
                .unwrap_or("npm")
                .split('@')
                .next()?
            {
                "npm" => "npm",
                "pnpm" => "pnpm",
                "yarn" => "yarn",
                "bun" => "bun",
                _ => "unknown",
            }
            .into();
            p.workspace = doc.get("workspaces").is_some();
            p.runtime = doc["engines"]["node"].as_str().map(str::to_owned);
            for key in [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ] {
                if let Some(m) = doc.get(key) {
                    p.packages.extend(m.as_object()?.keys().cloned());
                }
            }
            if let Some(m) = doc.get("scripts") {
                p.tasks.extend(m.as_object()?.keys().cloned())
            }
        }
        "go.mod" => {
            p.manager = "go".into();
            p.runtime = text
                .lines()
                .find_map(|l| l.strip_prefix("go "))
                .map(str::to_owned);
        }
        "requirements.txt" | "requirements.in" => {
            p.manager = "pip".into();
            for line in text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Ok(req) = line.parse::<pep508_rs::Requirement>() {
                    p.packages.insert(req.name.to_string());
                } else {
                    s.uncertainty
                        .push(format!("{path}: unresolved pip directive"));
                    break;
                }
            }
        }
        "uv.lock" | "Cargo.lock" | "poetry.lock" => {
            let doc = text.parse::<toml::Table>().ok()?;
            if !doc.contains_key("version") && !doc.contains_key("package") {
                return None;
            }
        }
        "package-lock.json" => {
            serde_json::from_str::<Value>(text)
                .ok()?
                .get("lockfileVersion")?
                .as_u64()?;
        }
        "Dockerfile" => {
            let mut images = vec![];
            for line in text.lines() {
                let mut parts = line.split_whitespace();
                if parts.next().is_some_and(|k| k.eq_ignore_ascii_case("from"))
                    && let Some(base) = parts.find(|w| !w.starts_with("--"))
                {
                    images.push(base.to_owned());
                }
            }
            s.images.insert(path.into(), images);
        }
        n if n.starts_with(".env") => {
            for l in text.lines() {
                if let Some((k, _)) = l.trim().trim_start_matches("export ").split_once('=')
                    && k.len() <= 128
                    && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    s.variables.insert(k.into());
                    s.variable_files
                        .entry(k.into())
                        .or_default()
                        .insert(path.into());
                }
            }
        }
        n if n.ends_with(".yaml") || n.ends_with(".yml") => {
            if n.starts_with("environment.") {
                p.manager = "conda".into();
            }
            if n != "pnpm-lock.yaml" {
                for doc in YamlLoader::load_from_str(text).ok()? {
                    if let Some(services) = doc["services"].as_hash() {
                        for (key, spec) in services {
                            let deps = &spec["depends_on"];
                            let names: Vec<_> = deps
                                .as_vec()
                                .into_iter()
                                .flatten()
                                .chain(deps.as_hash().into_iter().flat_map(|m| m.keys()))
                                .filter_map(Yaml::as_str)
                                .collect();
                            s.services.push(json!({"file":path,"name":key.as_str()?,"image":spec["image"].as_str(),"needs":names,"healthcheck":!spec["healthcheck"].is_badvalue()}));
                        }
                    }
                    if doc["apiVersion"].as_str().is_some()
                        && let Some(kind) = doc["kind"].as_str()
                    {
                        let meta = &doc["metadata"];
                        let images: Vec<_> = [&doc["spec"], &doc["spec"]["template"]["spec"]]
                            .into_iter()
                            .flat_map(|spec| spec["containers"].as_vec().into_iter().flatten())
                            .filter_map(|c| c["image"].as_str())
                            .collect();
                        s.resources.push(json!({"file":path,"kind":kind,"name":meta["name"].as_str(),"namespace":meta["namespace"].as_str(),"images":images}));
                    }
                }
            }
        }
        _ => {}
    }
    if !p.manager.is_empty() {
        s.projects.push(p)
    }
    Some(())
}
impl Snapshot {
    pub fn compact(&self) -> Value {
        let projects:Vec<_>=self.projects.iter().take(12).map(|p|json!({"manifest":p.manifest,"manager":p.manager,"lock":p.lock,"runtime":p.runtime,"packageCount":p.packages.len(),"tasks":p.tasks.iter().take(12).collect::<Vec<_>>(),"workspace":p.workspace})).collect();
        json!({"files":self.files,"bytes":self.bytes,"projectCount":self.projects.len(),"projects":projects,"services":self.services.iter().take(10).collect::<Vec<_>>(),"resources":self.resources.iter().take(10).collect::<Vec<_>>(),"variables":self.variables.iter().take(32).collect::<Vec<_>>(),"issues":self.issues.iter().take(10).collect::<Vec<_>>(),"images":self.images,"platform":std::env::consts::OS,"architecture":std::env::consts::ARCH})
    }
    pub fn impact(&self, query: &str) -> Value {
        let mut data = crate::graph::impact(self, query);
        let mut services = BTreeSet::new();
        loop {
            let count = services.len();
            for s in &self.services {
                let file = s["file"].as_str().unwrap_or_default();
                let name = s["name"].as_str().unwrap_or_default();
                if name == query
                    || s["image"] == query
                    || s["needs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|n| services.contains(&(file, n.as_str().unwrap_or_default())))
                {
                    services.insert((file, name));
                }
            }
            if services.len() == count {
                break;
            }
        }
        let resources: Vec<_> = self
            .resources
            .iter()
            .filter(|r| {
                r["name"] == query
                    || r["images"]
                        .as_array()
                        .is_some_and(|images| images.iter().any(|v| v == query))
            })
            .collect();
        data["services"] = json!(services);
        data["resources"] = json!(resources);
        data
    }
}

pub fn excluded(name: Option<&str>) -> bool {
    matches!(
        name,
        Some(
            ".git"
                | ".venv"
                | ".converge"
                | "__pycache__"
                | "node_modules"
                | "target"
                | ".pytest_cache"
                | ".mypy_cache"
                | ".ruff_cache"
                | ".next"
                | ".DS_Store"
                | ".tox"
        )
    )
}
