use serde_json::Value;
use std::{fs, path::Path, process::Command};
fn call(root: &Path, op: &str, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg(op)
        .arg(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{op} {value}");
    value["data"].clone()
}
fn prepare(p: &Path, manager: &str) -> String {
    let plan = call(p, "package", &["init", "--manager", manager, "--yes"], 0);
    assert_eq!(plan["state"], "validated");
    plan["id"].as_str().unwrap().into()
}
#[test]
fn uv_initialization_exact_approval_restore_and_audit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join(".venv")).unwrap();
    fs::write(p.join(".venv/before"), "mine").unwrap();
    call(p, "package", &["init", "--manager", "uv"], 2);
    assert!(!p.join(".converge").exists());
    let id = prepare(p, "uv");
    assert!(!p.join("pyproject.toml").exists());
    let review = call(p, "review", &[&id], 0);
    assert_eq!(review["state"], "validated");
    assert_eq!(review["suggestedCommand"][3], id);
    assert_eq!(review["files"][1]["path"], "uv.lock");
    assert_eq!(review["changes"][0]["package"], "app");
    call(p, "apply", &[&id], 2);
    call(p, "apply", &["wrong", "--yes"], 2);
    call(p, "apply", &[&id, "--yes"], 0);
    assert!(p.join(".venv/pyvenv.cfg").is_file() && p.join("uv.lock").is_file());
    let saved = fs::read(p.join("pyproject.toml")).unwrap();
    fs::write(p.join("pyproject.toml"), "# my edit").unwrap();
    call(p, "undo", &[&id, "--yes"], 5);
    assert_eq!(
        fs::read_to_string(p.join("pyproject.toml")).unwrap(),
        "# my edit"
    );
    fs::write(p.join("pyproject.toml"), saved).unwrap();
    call(p, "undo", &[&id, "--yes"], 0);
    assert_eq!(fs::read_to_string(p.join(".venv/before")).unwrap(), "mine");
    assert!(!p.join("uv.lock").exists() && !p.join("pyproject.toml").exists());
    let audit = call(p, "history", &[], 0);
    assert_eq!(audit["transactions"][0]["state"], "undone");
}
#[test]
fn npm_refuses_stale_then_can_apply_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let id = prepare(p, "npm");
    fs::write(p.join("app.js"), "console.log(1)").unwrap();
    let review = call(p, "review", &[&id], 1);
    assert_eq!(review["state"], "stale");
    assert!(review["suggestedCommand"].is_null());
    call(p, "apply", &[&id, "--yes"], 5);
    assert!(!p.join("package.json").exists());
    let id = prepare(p, "npm");
    call(p, "apply", &[&id, "--yes"], 0);
    assert!(p.join("package-lock.json").is_file());
    call(p, "undo", &[&id, "--yes"], 0);
    assert!(!p.join("package.json").exists());
}
#[test]
fn rejects_workspace_ambiguity_and_unsafe_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("app");
    fs::create_dir(&p).unwrap();
    fs::write(
        dir.path().join("pyproject.toml"),
        "[tool.uv.workspace]\nmembers=['app']",
    )
    .unwrap();
    call(&p, "package", &["init", "--manager", "uv", "--yes"], 4);
    call(
        &p,
        "package",
        &["add", "file:../evil", "--manager", "npm", "--yes"],
        2,
    );
    assert!(!p.join(".converge").exists());
}
#[test]
fn no_apply_on_failed_test() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::write(
        p.join("pyproject.toml"),
        "[project]\nname='demo'\nversion='0.1.0'\nrequires-python='>=3.11'\n",
    )
    .unwrap();
    call(p, "package", &["sync", "--test", "--yes"], 5);
    assert!(!p.join("uv.lock").exists() && !p.join(".venv").exists());
}
#[test]
fn terminal_context_is_compact_and_plain_in_a_pipe() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"scripts":{"build":"secret"}} "#,
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg("context")
        .arg(dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8(o.stdout).unwrap();
    assert!(text.contains("Converge") && text.contains("package.json") && text.contains("build"));
    assert!(!text.contains("secret") && !text.contains('{') && !text.contains('\x1b'));
}

#[test]
fn mcp_can_review_a_proposal_but_cannot_approve_it() {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir().unwrap();
    let id = prepare(dir.path(), "uv");
    let mut child = Command::new(env!("CARGO_BIN_EXE_converge"))
        .args(["mcp", "serve"])
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (i, (name, args)) in [
        ("get_package_history", serde_json::json!({})),
        ("review_package_change", serde_json::json!({"id":id})),
        (
            "review_package_change",
            serde_json::json!({"id":id,"path":".."}),
        ),
        ("apply", serde_json::json!({"id":id,"yes":true})),
    ]
    .iter()
    .enumerate()
    {
        writeln!(input,"{}",serde_json::json!({"jsonrpc":"2.0","method":"tools/call","id":i,"params":{"name":name,"arguments":args}})).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    let replies = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        replies[0]["result"]["structuredContent"]["data"]["proposals"][0]["id"],
        id
    );
    assert_eq!(
        replies[1]["result"]["structuredContent"]["data"]["state"],
        "validated"
    );
    assert!(replies[2]["error"].is_object() && replies[3]["error"].is_object());
    assert!(!dir.path().join("pyproject.toml").exists());
}

#[test]
fn npm_test_cannot_rewrite_reviewed_lock_and_drift_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let file = p.join("package.json");
    fs::write(
        &file,
        r#"{"name":"example","version":"1.0.0","scripts":{"test":"node test.js"}}"#,
    )
    .unwrap();
    fs::write(
        p.join("test.js"),
        "require('fs').writeFileSync('package-lock.json','{}')",
    )
    .unwrap();
    let err = call(p, "package", &["sync", "--yes", "--test"], 5);
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("changed during checks")
    );
    assert!(!p.join("package-lock.json").exists());
    fs::write(
        &file,
        r#"{"name":"example","version":"1.0.0","dependencies":{"local":"file:./missing"}}"#,
    )
    .unwrap();
    fs::write(p.join("package-lock.json"),r#"{"name":"example","version":"1.0.0","lockfileVersion":3,"packages":{"":{"name":"example","version":"1.0.0"}}}"#).unwrap();
    call(p, "package", &["sync", "--yes"], 5);
    assert!(!p.join("node_modules").exists());
}
