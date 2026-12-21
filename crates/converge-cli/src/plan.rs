//! Plans are derived from the live tree. Persisted JSON never becomes an executable.
use crate::{
    Error, Result,
    scan::{Snapshot, directory},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Goal {
    Research,
    #[default]
    Verify,
    Test,
    Build,
    Update,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub goal: Goal,
    pub then: Vec<Goal>,
    pub recipe: Option<String>,
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub online: bool,
    pub timeout: u64,
}
#[derive(Serialize)]
pub struct Step {
    pub id: usize,
    pub requires: Vec<usize>,
    pub task: String,
    pub name: String,
    pub pipeline: Vec<Goal>,
    pub pytest: bool,
    pub workspace: bool,
    pub manifest: Option<String>,
    pub manager: String,
    pub acceptance: String,
}
#[derive(Serialize)]
pub struct Plan {
    pub id: String,
    pub fingerprint: String,
    pub policy: Policy,
    pub steps: Vec<Step>,
    pub blockers: Vec<String>,
    pub scope: String,
}
pub fn compile(s: &Snapshot, root: &Path, mut policy: Policy) -> Result<Plan> {
    if policy.port.is_some_and(|p| p < 1024) {
        return Err(Error(2, "invalid port".into()));
    }
    if policy.timeout == 0 {
        policy.timeout = 120
    }
    if policy.timeout > 3600 {
        return Err(Error(2, "timeout may not exceed 3600 seconds".into()));
    }
    let mut steps = vec![Step {
        id: 0,
        requires: vec![],
        task: "inventory".into(),
        name: "inventory".into(),
        pipeline: vec![],
        pytest: false,
        workspace: false,
        manifest: None,
        manager: "converge".into(),
        acceptance: "all selected inputs are parseable and safe to copy".into(),
    }];
    let mut blockers = s.issues.clone();
    let tasks = schedule(s, root, &policy)?;
    if tasks.is_empty() && policy.goal != Goal::Research {
        blockers.push("no matching package project".into())
    }
    let mut ids = std::collections::BTreeMap::new();
    for job in tasks {
        let Some(p) = s.projects.iter().find(|p| p.manifest == job.project) else {
            return Err(Error(2, format!("unknown manifest {}", job.project)));
        };
        let m = p.manager.as_str();
        if job.goal != Goal::Research && !matches!(m, "uv" | "npm" | "cargo") {
            blockers.push(format!("{}: {m} has discovery support only", p.manifest));
        }
        if job.goal != Goal::Research
            && m != "cargo"
            && (p.workspace
                || s.projects.iter().any(|q| {
                    q.workspace
                        && q.manager == p.manager
                        && p.manifest.starts_with(directory(&q.manifest))
                }))
        {
            blockers.push(format!("{}: workspace execution unsupported", p.manifest));
        }
        if m == "cargo" && p.lock.is_none() && !matches!(job.goal, Goal::Update | Goal::Research) {
            blockers.push(format!("{}: missing Cargo.lock", p.manifest));
        }
        let mut pipeline = vec![job.goal];
        for g in job.then {
            if !matches!(g, Goal::Test | Goal::Build | Goal::Verify) || pipeline.contains(&g) {
                return Err(Error(
                    2,
                    "follow-up goals must be distinct verification tasks".into(),
                ));
            }
            pipeline.push(g)
        }
        if m == "npm" {
            for g in &pipeline {
                if matches!(g, Goal::Build | Goal::Test)
                    && !p.tasks.contains(&format!("{g:?}").to_lowercase())
                {
                    blockers.push(format!("{}: missing {g:?} script", p.manifest));
                }
            }
        }
        let requires = if job.after.is_empty() {
            vec![0]
        } else {
            job.after.iter().map(|k| ids[k]).collect()
        };
        let task = pipeline
            .iter()
            .map(|g| format!("{g:?}").to_lowercase())
            .collect::<Vec<_>>()
            .join(" → ");
        ids.insert(job.name.clone(), steps.len());
        steps.push(Step {
            id: steps.len(),
            requires,
            task,
            name: job.name,
            pipeline,
            pytest: p.packages.contains("pytest"),
            workspace: p.workspace,
            manifest: Some(p.manifest.clone()),
            manager: m.into(),
            acceptance: if job.goal == Goal::Research {
                "Record manifest evidence without running project code"
            } else {
                "Every listed command must pass in the same copy with a regular lockfile"
            }
            .into(),
        });
    }
    let mut p = Plan {
        id: String::new(),
        fingerprint: s.fingerprint.clone(),
        policy,
        steps,
        blockers,
        scope: "disposable copy, no host package edits".into(),
    };
    p.id = blake3::hash(&serde_json::to_vec(&(env!("CARGO_PKG_VERSION"), root, &p))?)
        .to_hex()
        .to_string();
    Ok(p)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    name: String,
    project: String,
    goal: Goal,
    #[serde(default)]
    then: Vec<Goal>,
    #[serde(default)]
    after: Vec<String>,
}
fn schedule(s: &Snapshot, root: &Path, policy: &Policy) -> Result<Vec<Job>> {
    use std::{collections::BTreeSet, path::Component};
    let Some(name) = &policy.recipe else {
        if policy.goal == Goal::Research {
            if !policy.then.is_empty() {
                return Err(Error(2, "research does not execute project tasks".into()));
            }
            if let Some(project) = &policy.project
                && !s.projects.iter().any(|p| p.manifest == *project)
            {
                return Err(Error(2, "unknown project".into()));
            }
            return Ok(vec![]);
        }
        let members: std::collections::BTreeSet<_> =
            s.projects.iter().flat_map(|p| p.members.iter()).collect();
        return Ok(s
            .projects
            .iter()
            .filter(|p| {
                policy
                    .project
                    .as_ref()
                    .map_or_else(|| !members.contains(&p.manifest), |n| *n == p.manifest)
            })
            .map(|p| Job {
                name: p.manifest.clone(),
                project: p.manifest.clone(),
                goal: policy.goal,
                after: vec![],
                then: policy.then.clone(),
            })
            .collect());
    };
    let mut path = root.to_owned();
    for component in Path::new(name).components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(Error(2, "recipe must be repository-relative".into()));
        }
        path.push(component);
        if path.is_symlink() || crate::scan::excluded(component.as_os_str().to_str()) {
            return Err(Error(2, "unsafe recipe path".into()));
        }
    }
    if !path.is_file() || path.metadata()?.len() > 65536 {
        return Err(Error(2, "expected a recipe file up to 64 KiB".into()));
    }
    let mut pending: Vec<Job> = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| Error(2, "invalid recipe".into()))?;
    if pending.is_empty() || pending.len() > 100 {
        return Err(Error(2, "expected 1 to 100 milestones".into()));
    }
    let mut names = BTreeSet::new();
    for job in &pending {
        if job.name.is_empty()
            || job.name == "inventory"
            || job.name.len() > 80
            || !job
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            || !names.insert(job.name.clone())
            || (job.goal == Goal::Research && !job.then.is_empty())
        {
            return Err(Error(2, "invalid or duplicate milestone".into()));
        }
    }
    let mut ordered = vec![];
    let mut done = BTreeSet::new();
    while !pending.is_empty() {
        let index = pending
            .iter()
            .position(|j| j.after.iter().all(|dep| done.contains(dep)))
            .ok_or_else(|| Error(2, "milestone cycle or unknown prerequisite".into()))?;
        let job = pending.remove(index);
        done.insert(job.name.clone());
        ordered.push(job);
    }
    Ok(ordered)
}

impl Plan {
    /// Events are newest first. A step is reusable only when its latest pass
    /// follows all current prerequisite passes and matches its declared task.
    pub fn progress(&self, events: &[serde_json::Value]) -> Result<Vec<&'static str>> {
        let mut latest = vec![None; self.steps.len()];
        let invalid = || Error(10, "receipt does not match the saved milestone".into());
        for (rank, event) in events.iter().enumerate() {
            let step = event["step"].as_u64().ok_or_else(invalid)? as usize;
            latest
                .get_mut(step)
                .ok_or_else(invalid)?
                .get_or_insert(rank);
        }
        let mut states = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let Some(rank) = latest[step.id] else {
                states.push("ready");
                continue;
            };
            let event = &events[rank];
            let state = match event["state"].as_str() {
                Some("started") => "unconfirmed",
                Some("failed") => "failed",
                Some("passed") => {
                    let r = &event["receipt"];
                    if r["planId"] != self.id || r["stepId"] != step.id {
                        return Err(invalid());
                    }
                    if step.manifest.is_none() || step.pipeline == [Goal::Research] {
                        let check = if step.manifest.is_none() {
                            "source inventory"
                        } else {
                            "manifest inventory"
                        };
                        if r["checked"] != check
                            || r["fingerprint"] != self.fingerprint
                            || r["manifest"].as_str() != step.manifest.as_deref()
                        {
                            return Err(invalid());
                        }
                    } else {
                        let commands = r["commands"].as_array().ok_or_else(invalid)?;
                        if r["manifest"].as_str() != step.manifest.as_deref()
                            || r["lockDigest"]
                                .as_str()
                                .is_none_or(|s| blake3::Hash::from_hex(s).is_err())
                            || commands.len() < 2
                            || commands.iter().any(|c| {
                                c["tool"] != step.manager
                                    || c["exitCode"] != 0
                                    || !c["args"].is_array()
                            })
                        {
                            return Err(invalid());
                        }
                    }
                    if event["expired"] == true
                        || step.requires.iter().any(|&i| {
                            states[i] != "passed" || latest[i].is_none_or(|parent| parent < rank)
                        })
                    {
                        "ready"
                    } else {
                        "passed"
                    }
                }
                _ => return Err(invalid()),
            };
            states.push(state);
        }
        Ok(states)
    }
}
