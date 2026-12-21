use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
const BIN: &str = env!("CARGO_BIN_EXE_converge");
fn call(p: &Path, op: &str, args: &[&str], code: i32) -> Value {
    let out = Command::new(BIN)
        .arg(op)
        .arg(p)
        .args(args)
        .arg("--json")
        .env("HOME", p.parent().unwrap())
        .env("USERPROFILE", p.parent().unwrap())
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{v}");
    v["data"].clone()
}
#[test]
fn scoped_mcp_grant_survives_forgery_but_never_replays() {
    let tmp = tempfile::tempdir().unwrap();
    let p = &tmp.path().join("src");
    fs::create_dir(p).unwrap();
    let plan = call(p, "plan", &["--goal", "research", "--save"], 0);
    let id = plan["id"].as_str().unwrap();
    let grant = call(p, "authorize", &[id, "--yes"], 0);
    let run = |id: &str| {
        let mut child = Command::new(BIN)
            .args(["mcp", "serve"])
            .arg(p)
            .args(["--grant", grant["grant"].as_str().unwrap()])
            .env("HOME", tmp.path())
            .env("USERPROFILE", tmp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.as_mut().unwrap(),"{}",json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})).unwrap();
        writeln!(child.stdin.take().unwrap(),"{}",json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_approved_plan","arguments":{"id":id}}})).unwrap();
        serde_json::from_str::<Value>(
            String::from_utf8(child.wait_with_output().unwrap().stdout)
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap()["result"]["structuredContent"]
            .clone()
    };
    assert_eq!(run("fake")["exitCode"], 4);
    assert_eq!(run(id)["data"]["state"], "passed");
    assert_eq!(run(id)["exitCode"], 4);
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    db.execute("UPDATE events SET created='2000-01-01'", [])
        .unwrap();
    let state = call(p, "resume", &[id], 0);
    assert_eq!(state["state"], "ready");
    assert_eq!(state["events"][0]["expired"], true);
    let receipt = call(
        p,
        "artifact",
        &[state["events"][0]["artifact"].as_str().unwrap()],
        0,
    );
    assert_eq!(receipt["id"], id);
    assert_eq!(receipt["expired"], true);
    assert_eq!(call(p, "run", &[id, "--yes"], 0)["state"], "passed");
}
#[test]
fn concurrent_plans_claim_projects_and_ports() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    for n in ["a", "b"] {
        fs::create_dir(p.join(n)).unwrap();
        fs::write(
            p.join(n).join("package.json"),
            r#"{"name":"demo","scripts":{"test":"node test.js"}}"#,
        )
        .unwrap();
        fs::write(
            p.join(n).join("test.js"),
            if n == "a" {
                format!("if(process.env.PORT!='{port}')process.exit(1);setTimeout(()=>{{}},1500)")
            } else {
                String::new()
            },
        )
        .unwrap();
    }
    let plan = |manifest: &str, port: Option<&str>| {
        let mut args = vec!["--goal", "test", "--save", "--project", manifest];
        if let Some(port) = port {
            args.extend(["--port", port])
        }
        call(p, "plan", &args, 0)["id"].as_str().unwrap().to_owned()
    };
    let a = plan("a/package.json", Some(&port));
    let b = plan("b/package.json", None);
    let conflict = plan("b/package.json", Some(&port));
    let mut child = Command::new(BIN)
        .arg("run")
        .arg(p)
        .args([&a, "--yes", "--json"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if p.join(format!(".converge/port-{port}.lock")).is_file() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    call(p, "run", &[&a, "--yes"], 5);
    call(p, "run", &[&conflict, "--yes"], 5);
    call(p, "run", &[&b, "--yes"], 0);
    assert!(child.wait().unwrap().success());
    call(p, "run", &[&conflict, "--yes"], 0);
    assert!(!p.join("a/node_modules").exists());
}

#[test]
fn malformed_evidence_cannot_skip_a_step() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let v = call(p, "plan", &["--goal", "research", "--save"], 0);
    let id = v["id"].as_str().unwrap();
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    db.execute(
        "INSERT INTO events(plan,step,state,receipt) VALUES (?1,0,'passed','{}')",
        [id],
    )
    .unwrap();
    call(p, "run", &[id, "--yes"], 10);
}
#[test]
fn crash_releases_session_claims_and_requires_retry() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(
        p.join("package.json"),
        r#"{"name":"demo","scripts":{"test":"node test.js"}}"#,
    )
    .unwrap();
    fs::write(p.join("test.js"), "setTimeout(()=>{},300)").unwrap();
    let v = call(p, "plan", &["--goal", "test", "--save"], 0);
    let id = v["id"].as_str().unwrap();
    let mut child = Command::new(BIN)
        .arg("run")
        .arg(p)
        .args([id, "--yes"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    for _ in 0..200 {
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM events WHERE step=1 AND state='started'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if count == 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(call(p, "resume", &[id], 1)["state"], "unconfirmed");
    call(p, "run", &[id, "--yes"], 5);
    assert_eq!(
        call(p, "run", &[id, "--yes", "--retry"], 0)["state"],
        "passed"
    );
}

#[test]
fn incompatible_client_and_invalid_arguments_do_not_consume_grant() {
    let tmp = tempfile::tempdir().unwrap();
    let p = &tmp.path().join("repo");
    fs::create_dir(p).unwrap();
    let plan = call(p, "plan", &["--goal", "research", "--save"], 0);
    let id = plan["id"].as_str().unwrap();
    let grant = call(p, "authorize", &[id, "--yes"], 0);
    let mut child = Command::new(BIN)
        .args(["mcp", "serve"])
        .arg(p)
        .args(["--grant", grant["grant"].as_str().unwrap()])
        .env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", "x".repeat(1024 * 1024 + 2048)).unwrap();
    for (i, (method, params)) in [
        (
            "tools/call",
            json!({"name":"run_approved_plan","arguments":{"id":id}}),
        ),
        ("initialize", json!({"protocolVersion":"unknown"})),
        (
            "tools/call",
            json!({"name":"run_approved_plan","arguments":{"id":id}}),
        ),
        ("initialize", json!({"protocolVersion":"2025-11-25"})),
        (
            "tools/call",
            json!({"name":"run_approved_plan","arguments":{"id":id,"online":true}}),
        ),
        (
            "tools/call",
            json!({"name":"run_approved_plan","arguments":{"id":id}}),
        ),
    ]
    .iter()
    .enumerate()
    {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":i,"method":method,"params":params})
        )
        .unwrap()
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(replies.len(), 7);
    assert_eq!(replies[0]["error"]["code"], -32600);
    for i in [1, 3, 5] {
        assert_eq!(replies[i]["error"]["code"], -32602);
    }
    assert_eq!(
        replies[6]["result"]["structuredContent"]["data"]["state"],
        "passed"
    );
}
