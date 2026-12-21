//! Conservative reverse reachability over declared names, not resolved versions.
//! Keep an explanation edge for each indirect hit. Never use absence to skip CI.
use crate::scan::{Project, Snapshot, directory};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn ecosystem(project: &Project) -> &str {
    match project.manager.as_str() {
        "npm" | "pnpm" | "yarn" | "bun" => "node",
        "uv" | "poetry" => "python",
        other => other,
    }
}
fn key(eco: &str, name: &str) -> String {
    if eco == "python"
        && let Ok(name) = name.parse::<pep508_rs::PackageName>()
    {
        return name.to_string();
    }
    name.to_owned()
}
pub fn impact(s: &Snapshot, query: &str) -> Value {
    let mut roots = BTreeSet::new();
    let mut users: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut projects = BTreeMap::new();
    let is_file = s.inputs.contains_key(query);
    let runtime_file = match query.rsplit('/').next().unwrap_or_default() {
        ".nvmrc" => Some("node"),
        ".python-version" => Some("python"),
        "rust-toolchain.toml" => Some("cargo"),
        _ => None,
    };
    let mut depth = None;
    let mut owners = vec![];
    for p in &s.projects {
        let manifest = p.manifest.as_str();
        projects.insert(manifest, p);
        let eco = ecosystem(p);
        let prefix = directory(manifest);
        if is_file && query.starts_with(prefix) {
            if depth.is_none_or(|n| n < prefix.len()) {
                owners.clear();
                depth = Some(prefix.len());
            }
            if depth == Some(prefix.len()) {
                owners.push(manifest)
            }
        }
        let env = s
            .variable_files
            .get(query)
            .is_some_and(|files| files.iter().any(|f| prefix.starts_with(directory(f))));
        let shared = is_file
            && prefix.starts_with(directory(query))
            && (runtime_file == Some(eco)
                || query
                    .rsplit('/')
                    .next()
                    .is_some_and(|n| n.starts_with(".env") || n == ".tool-versions"));
        if env
            || shared
            || p.tasks.contains(query)
            || p.runtime.as_deref() == Some(query)
            || query == manifest
            || p.lock.as_deref() == Some(query)
        {
            roots.insert(manifest);
        }
        let subject = key(eco, query);
        for dependency in &p.packages {
            let name = key(eco, dependency);
            if name == subject {
                roots.insert(manifest);
            }
            users.entry((eco, name)).or_default().push(manifest);
        }
        for member in &p.members {
            users
                .entry(("workspace", member.clone()))
                .or_default()
                .push(manifest);
        }
    }
    if roots.is_empty() && runtime_file.is_none() {
        roots.extend(owners)
    }
    let mut reached = roots.clone();
    let mut via = BTreeMap::new();
    let mut work: VecDeque<_> = roots.iter().copied().collect();
    while let Some(manifest) = work.pop_front() {
        let p = projects[manifest];
        let eco = ecosystem(p);
        let mut keys = vec![("workspace", p.manifest.clone())];
        if let Some(name) = &p.name {
            keys.push((eco, key(eco, name)))
        }
        for edge in keys {
            for &user in users.get(&edge).into_iter().flatten() {
                if reached.insert(user) {
                    via.insert(user, manifest);
                    work.push_back(user);
                }
            }
        }
    }
    json!({"subject":query,"manifests":roots,"affected":reached,"via":via,
        "coverage":"Directories, runtimes, task and environment names, package names, explicit Cargo members and Compose dependents. Confirm ambiguous names and shared inputs before narrowing checks."})
}
