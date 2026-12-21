//! Converge. Evidence, plans and resumable checks for one explicit repository.
mod cluster;
mod compose;
mod external;
mod grant;
mod graph;
mod mcp;
mod packages;
mod plan;
mod runner;
mod scan;
mod sessions;
mod store;
mod transaction;
mod ui;
use clap::{Parser, Subcommand};
use plan::{Goal, Policy};
use scan::Snapshot;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};
use store::Store;

#[derive(Debug)]
struct Error(u8, String);
type Result<T> = std::result::Result<T, Error>;
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(3, e.to_string())
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self(10, e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self(2, e.to_string())
    }
}

#[derive(Parser)]
#[command(
    name = "converge",
    version,
    about = "Inspect a checkout, plan work and resume verified milestones"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}
#[derive(Subcommand)]
enum Cmd {
    /// Inspect a deployment, preview an image patch or approve a local rollout
    Cluster(cluster::Cluster),
    /// Rehearse a local Compose stack, check health and TCP, then tear it down
    Compose(compose::Smoke),
    /// Compact, read-only project orientation
    Context {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Detailed declarations, packages, services and resources
    Inspect {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Report malformed evidence and unsafe file types
    Check {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Trace source paths, dependencies, images and dependent services
    Impact { path: PathBuf, subject: String },
    /// Compile milestones. No writes unless --save is used
    Plan {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, value_enum, default_value = "verify")]
        goal: Goal,
        #[arg(long)]
        project: Option<String>,
        /// Claim this local port for the run and pass PORT to commands
        #[arg(long,value_parser=clap::value_parser!(u16).range(1024..))]
        port: Option<u16>,
        /// Validate a candidate lock or follow verification with another task in the same copy
        #[arg(long, value_enum)]
        then: Vec<Goal>,
        /// Read a repository-relative JSON milestone graph
        #[arg(long, conflicts_with_all=["project","then","goal"])]
        recipe: Option<String>,
        #[arg(long)]
        online: bool,
        #[arg(long,default_value="120",value_parser=clap::value_parser!(u64).range(1..=3600))]
        timeout: u64,
        #[arg(long)]
        save: bool,
    },
    /// List local plan identifiers
    Plans {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Retrieve a saved event receipt without rescanning project files
    Artifact { path: PathBuf, id: String },
    /// Show step receipts, blockers and the next action
    Resume { path: PathBuf, id: String },
    /// Run approved steps in a copy. Only use on trusted projects
    Run {
        path: PathBuf,
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        one: bool,
        #[arg(long)]
        retry: bool,
        #[arg(long)]
        online: bool,
    },
    /// Validate package changes in a copy and save a content-bound proposal
    Package {
        path: PathBuf,
        #[command(flatten)]
        request: packages::Request,
        #[arg(long)]
        yes: bool,
    },
    /// Reopen a saved package diff and check for drift without running tools
    Review { path: PathBuf, id: String },
    /// Revalidate a trusted proposal and install it in this checkout
    Apply {
        path: PathBuf,
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        online: bool,
    },
    /// Restore the latest installation or recover an interrupted change
    Undo {
        path: PathBuf,
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// List package proposals, installs and recovery status
    History {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Issue one short-lived MCP execution grant for a trusted offline plan
    Authorize {
        path: PathBuf,
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long,default_value="300",value_parser=clap::value_parser!(u64).range(1..=900))]
        ttl: u64,
    },
    /// Serve agent tools on stdin/stdout. Read-only unless given a grant
    Mcp {
        #[command(subcommand)]
        action: Server,
    },
}
#[derive(Subcommand)]
enum Server {
    Serve {
        #[arg(long)]
        grant: Option<String>,
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}
fn response(kind: &str, s: Option<&Snapshot>, code: u8, data: Value, next: &[&str]) -> Value {
    json!({"schemaVersion":"2.0.0","kind":kind,"sourceFingerprint":s.map_or("",|s|&s.fingerprint),"exitCode":code,"data":data,
 "evidence":s.map(|s|s.evidence.iter().take(20).collect::<Vec<_>>()).unwrap_or_default(),"uncertainty":s.map(|s|s.uncertainty.iter().take(20).collect::<Vec<_>>()).unwrap_or_default(),"next":next})
}
fn suggestion(op: &str, root: &Path, id: &str, online: bool, retry: bool) -> Value {
    let mut cmd = json!(["converge", op, root, id, "--yes"]);
    if online {
        cmd.as_array_mut().unwrap().push(json!("--online"))
    }
    if retry {
        cmd.as_array_mut().unwrap().push(json!("--retry"))
    }
    cmd
}
fn problem(e: Error) -> Value {
    response(
        "error",
        None,
        e.0,
        json!({"message":e.1}),
        &["review inputs and refresh context"],
    )
}
fn read(root: &Path, op: &str, arg: &str, policy: Policy, save: bool) -> Result<Value> {
    if op == "artifact" {
        let data = Store::open(root, false)?.artifact(arg)?;
        return Ok(response("artifact", None, 0, data, &["resume"]));
    }
    if op == "review" {
        return packages::review(root, arg);
    }
    if op == "history" {
        return transaction::history(root);
    }
    if op == "plans" {
        return Ok(response(
            "plans",
            None,
            0,
            Store::open(root, false)?.list()?,
            &["resume"],
        ));
    }
    let s = scan::inventory(root, save || matches!(op, "resume" | "impact"))?;
    let reply = |code, data, next: &[&str]| response(op, Some(&s), code, data, next);
    Ok(match op {
        "context" => reply(0, s.compact(), &["inspect", "plan"]),
        "inspect" => reply(0, json!(s), &["impact", "plan"]),
        "check" => reply(
            u8::from(!s.issues.is_empty()),
            json!({"issues":s.issues,"scope":"static evidence only"}),
            &["inspect"],
        ),
        "impact" => reply(0, s.impact(arg), &["inspect"]),
        "plan" => {
            let p = plan::compile(&s, root, policy)?;
            if save {
                Store::open(root, true)?.save(&p, &s)?;
            }
            let blocked = !p.blockers.is_empty();
            let mut data = json!(p);
            if save && !blocked {
                data["suggestedCommand"] = suggestion("run", root, &p.id, p.policy.online, false);
            }
            reply(
                u8::from(blocked),
                data,
                if blocked {
                    &["resolve blockers and replan"]
                } else if save {
                    &["review plan before run"]
                } else {
                    &["save the plan with --save"]
                },
            )
        }
        "resume" => handoff(&Store::open(root, false)?, root, &s, arg)?,
        _ => return Err(Error(2, "unknown operation".into())),
    })
}
fn handoff(store: &Store, root: &Path, s: &Snapshot, id: &str) -> Result<Value> {
    let policy = store.policy(id)?;
    if store.fingerprint(id)? != s.fingerprint {
        return Ok(response(
            "resume",
            Some(s),
            1,
            json!({"id":id,"state":"stale","changes":store.changes(id,s)?,"policy":policy,"events":store.events(id)?.iter().take(10).collect::<Vec<_>>()}),
            &["review changes and replan"],
        ));
    }
    let plan = plan::compile(s, root, policy)?;
    let events = store.events(id)?;
    let mut state = "passed";
    let mut next = None;
    if id != plan.id {
        state = "stale"
    } else if !plan.blockers.is_empty() {
        state = "blocked"
    } else {
        for (step, status) in plan.steps.iter().zip(plan.progress(&events)?) {
            if status == "passed" {
                continue;
            }
            state = status;
            next = Some(step);
            break;
        }
    }
    let advice = match state {
        "stale" | "blocked" => "make a new plan",
        "unconfirmed" | "failed" => "review last attempt before run --retry",
        "ready" => "run the next milestone after approval",
        _ => "review evidence",
    };
    Ok(response(
        "resume",
        Some(s),
        u8::from(matches!(
            state,
            "failed" | "blocked" | "stale" | "unconfirmed"
        )),
        json!({"id":id,"state":state,"suggestedCommand":next.map(|_|suggestion("run",root,id,plan.policy.online,state!="ready")),"nextStep":next,"events":events.iter().take(30).collect::<Vec<_>>(),"policy":plan.policy,"blockers":plan.blockers}),
        &[advice],
    ))
}
async fn run(
    root: &Path,
    id: &str,
    yes: bool,
    one: bool,
    retry: bool,
    online: bool,
) -> Result<Value> {
    if !yes {
        return Err(Error(2, "run requires --yes for this plan".into()));
    }
    let store = Store::open(root, false)?;
    let policy = store.policy(id)?;
    if policy.online != online {
        return Err(Error(2, "run must repeat the plan network policy".into()));
    }
    drop(store);
    let store = Store::open(root, true)?;
    let _lease = sessions::enter(root)?;
    transaction::ready(&store)?;
    let s = scan::scan(root)?;
    if store.fingerprint(id)? != s.fingerprint {
        return Err(Error(5, "source changed, replan before running".into()));
    }
    let plan = plan::compile(&s, root, policy)?;
    if id != plan.id {
        return Err(Error(
            5,
            "stale plan, generate a new plan for the current checkout".into(),
        ));
    }
    if !plan.blockers.is_empty() {
        return Err(Error(4, plan.blockers.join("; ")));
    }
    let _claims = sessions::claim(root, &plan)?;
    let events = store.events(id)?;
    for (step, status) in plan.steps.iter().zip(plan.progress(&events)?) {
        if status == "passed" {
            continue;
        }
        if status != "ready" && !retry {
            return Err(Error(
                5,
                "previous step failed or was interrupted. Inspect resume before --retry".into(),
            ));
        }
        store.record(id, step.id, "started", json!({"task":step.task}))?;
        let result = runner::execute(root, &plan, step).await;
        match result {
            Ok(mut data) => {
                if !step.pipeline.is_empty() && step.pipeline != [Goal::Research] && {
                    let live = scan::inventory(root, false)?;
                    live.fingerprint != s.fingerprint || !live.issues.is_empty()
                } {
                    return Err(Error(5, "source changed while executing".into()));
                }
                data["planId"] = json!(id);
                data["stepId"] = json!(step.id);
                store.record(id, step.id, "passed", data)?;
            }
            Err(e) => {
                store.record(
                    id,
                    step.id,
                    "failed",
                    json!({"exitCode":e.0,"task":step.task,"manifest":step.manifest,"reason":match e.1.as_str(){
 "no tests discovered"=>"emptySuite",_ if e.0==8=>"toolUnavailable",_ if e.1.ends_with("exceeded command timeout")=>"timeout",_=>"checkFailed"}}),
                )?;
                return Ok(response(
                    "run",
                    Some(&s),
                    e.0,
                    json!({"id":id,"step":step.id,"message":e.1}),
                    &["resume", "review failure before --retry"],
                ));
            }
        }
        if one {
            break;
        }
    }
    handoff(&store, root, &s, id)
}
async fn dispatch(cmd: Cmd) -> Result<Value> {
    match cmd {
        Cmd::Cluster(c) => c.run().await,
        Cmd::Compose(s) => compose::run(s).await,
        Cmd::Authorize { path, id, yes, ttl } => grant::issue(&path.canonicalize()?, &id, yes, ttl),
        Cmd::Package { path, request, yes } => {
            packages::propose(&path.canonicalize()?, request, yes).await
        }
        Cmd::Apply {
            path,
            id,
            yes,
            online,
        } => packages::apply(&path.canonicalize()?, &id, yes, online).await,
        Cmd::Undo { path, id, yes } => transaction::undo(&path.canonicalize()?, &id, yes),
        Cmd::Review { path, id } => packages::review(&path.canonicalize()?, &id),
        Cmd::History { path } => transaction::history(&path.canonicalize()?),
        Cmd::Run {
            path,
            id,
            yes,
            one,
            retry,
            online,
        } => run(&path.canonicalize()?, &id, yes, one, retry, online).await,
        Cmd::Plan {
            path,
            goal,
            project,
            port,
            then,
            recipe,
            online,
            timeout,
            save,
        } => read(
            &path.canonicalize()?,
            "plan",
            "",
            Policy {
                goal,
                then,
                recipe,
                project,
                port,
                online,
                timeout,
            },
            save,
        ),
        other => {
            let (path, op, arg) = match other {
                Cmd::Context { path } => (path, "context", String::new()),
                Cmd::Inspect { path } => (path, "inspect", String::new()),
                Cmd::Impact { path, subject } => (path, "impact", subject),
                Cmd::Check { path } => (path, "check", String::new()),
                Cmd::Artifact { path, id } => (path, "artifact", id),
                Cmd::Resume { path, id } => (path, "resume", id),
                Cmd::Plans { path } => (path, "plans", String::new()),
                _ => unreachable!(),
            };
            read(&path.canonicalize()?, op, &arg, Policy::default(), false)
        }
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if e.exit_code() == 2 && std::env::args_os().any(|a| a == "--json") => {
            println!("{}", problem(Error(2, e.to_string())));
            return ExitCode::from(2);
        }
        Err(e) => e.exit(),
    };
    let cmd = cli.cmd.unwrap_or_else(|| Cmd::Context {
        path: PathBuf::from("."),
    });
    if let Cmd::Mcp {
        action: Server::Serve { path, grant },
    } = cmd
    {
        let result = match path.canonicalize() {
            Ok(root) => mcp::serve(&root, grant).await,
            Err(e) => Err(e),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(3)
            }
        };
    }
    let v = dispatch(cmd).await.unwrap_or_else(problem);
    if cli.json {
        println!("{v}")
    } else {
        ui::show(&v);
    }
    ExitCode::from(v["exitCode"].as_u64().unwrap_or(10) as u8)
}
