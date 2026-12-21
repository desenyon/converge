use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
const BIN: &str = env!("CARGO_BIN_EXE_converge");
fn call(p: &Path, cmd: &str, args: &[&str], code: i32) -> Value {
    let out = Command::new(BIN)
        .arg(cmd)
        .arg(p)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(code),
        "{cmd} {s} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["schemaVersion"], "2.0.0");
    assert_eq!(v["exitCode"], code);
    v["data"].clone()
}
fn project() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("pyproject.toml"),"[project]\nname='calculator'\nversion='1.0.0'\nrequires-python='>=3.11'\ndependencies=[]\n").unwrap();
    d
}
#[test]
fn inventory_does_not_execute_or_disclose() {
    let d = project();
    let p = d.path();
    fs::write(p.join(".env"), "KEY=hidden-value").unwrap();
    fs::write(
        p.join("compose.yaml"),
        "services:\n  db:\n    image: postgres:16\n",
    )
    .unwrap();
    fs::write(
        p.join("deploy.yml"),
        "apiVersion: apps/v1\nkind: Deployment\nmetadata: {name: api}\n",
    )
    .unwrap();
    fs::write(
        p.join("package.json"),
        r#"{"scripts":{"test":"echo hidden-value"},"dependencies":{"react":"19"}}"#,
    )
    .unwrap();
    let s = call(p, "context", &[], 0).to_string();
    assert!(
        s.contains("KEY")
            && !s.contains("hidden-value")
            && s.contains("postgres:16")
            && s.contains("Deployment")
    );
    assert!(
        call(p, "impact", &["react"], 0)
            .to_string()
            .contains("package.json")
    );
    assert!(!p.join(".converge").exists());
    fs::write(p.join("pyproject.toml"), "[bad").unwrap();
    call(p, "check", &[], 1);
}
#[test]
fn plan_is_deterministic_and_rejects_drift() {
    let d = project();
    let p = d.path();
    let preview = call(p, "plan", &[], 0);
    assert!(!p.join(".converge").exists());
    let id = preview["id"].as_str().unwrap();
    for _ in 0..2 {
        assert_eq!(call(p, "plan", &["--save"], 0)["id"], id)
    }
    call(p, "run", &[id], 2);
    fs::write(p.join("app.py"), "print(1)").unwrap();
    assert_eq!(call(p, "resume", &[id], 1)["state"], "stale");
    call(p, "run", &[id, "--yes"], 5);
}
#[test]
fn run_has_real_evidence_and_resumes() {
    let d = project();
    let p = d.path();
    fs::write(p.join("test_math.py"),"import unittest\nclass Math(unittest.TestCase):\n def test_add(self): self.assertEqual(1+1,2)\n").unwrap();
    let plan = call(p, "plan", &["--goal", "test", "--save"], 0);
    let id = plan["id"].as_str().unwrap();
    assert_eq!(call(p, "run", &[id, "--yes", "--one"], 0)["state"], "ready");
    assert_eq!(call(p, "run", &[id, "--yes"], 0)["state"], "passed");
    let handoff = call(p, "resume", &[id], 0);
    assert_eq!(handoff["state"], "passed");
    assert!(handoff.to_string().contains("unittest"));
    assert!(!p.join("uv.lock").exists() && !p.join(".venv").exists());
    fs::write(p.join("test_math.py"), "raise RuntimeError('broken')").unwrap();
    let fail = call(p, "plan", &["--goal", "test", "--save"], 0);
    let bad = fail["id"].as_str().unwrap();
    call(p, "run", &[bad, "--yes"], 5);
    assert_eq!(call(p, "resume", &[bad], 1)["state"], "failed");
}
#[test]
fn run_never_claims_empty_tests() {
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--goal", "test", "--save"], 0);
    call(p, "run", &[plan["id"].as_str().unwrap(), "--yes"], 5);
}
#[cfg(unix)]
#[test]
fn plan_state_refuses_link() {
    let d = project();
    let external = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(external.path(), d.path().join(".converge")).unwrap();
    call(d.path(), "plan", &["--save"], 5);
    assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
}
#[test]
fn mcp_scoped_read_only() {
    let d = project();
    let mut child = Command::new(BIN)
        .args(["mcp", "serve"])
        .arg(d.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (i, (method, params)) in [
        ("initialize", json!({"protocolVersion":"2025-11-25"})),
        ("tools/list", json!({})),
        ("tools/call", json!({"name":"get_context","arguments":{}})),
        (
            "tools/call",
            json!({"name":"get_context","arguments":{"path":".."}}),
        ),
        ("tools/call", json!({"name":"run","arguments":{}})),
    ]
    .iter()
    .enumerate()
    {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":i,"method":method,"params":params})
        )
        .unwrap();
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    let lines: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 5);
    assert_eq!(lines[2]["result"]["structuredContent"]["kind"], "context");
    assert!(lines[3]["error"].is_object() && lines[4]["error"].is_object());
    assert!(!d.path().join(".converge").exists());
}
#[test]
fn run_update_and_node_tests_are_disposable() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(
        p.join("package.json"),
        r#"{"name":"example","version":"1.0.0","scripts":{"test":"node test.js"}}"#,
    )
    .unwrap();
    fs::write(p.join("test.js"), "require('fs').writeFileSync('ran','1')").unwrap();
    for goal in ["test", "update"] {
        let plan = call(p, "plan", &["--goal", goal, "--save"], 0);
        let result = call(p, "run", &[plan["id"].as_str().unwrap(), "--yes"], 0);
        assert_eq!(result["state"], "passed");
        assert!(result.to_string().contains("npm"));
        assert!(!p.join("ran").exists() && !p.join("package-lock.json").exists());
    }
}
#[cfg(unix)]
#[test]
fn plan_lock_contention_is_explicit() {
    use fs2::FileExt;
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--save"], 0);
    let file = fs::File::create(p.join(".converge/work.lock")).unwrap();
    file.try_lock_exclusive().unwrap();
    call(p, "run", &[plan["id"].as_str().unwrap(), "--yes"], 5);
}
#[test]
fn run_recipe_orders_projects_and_checks_candidate_in_one_copy() {
    let d = project();
    let p = d.path();
    fs::create_dir(p.join("web")).unwrap();
    fs::write(
        p.join("web/package.json"),
        r#"{"name":"web","version":"1.0.0","scripts":{"test":"node check.js"}}"#,
    )
    .unwrap();
    fs::write(
        p.join("web/check.js"),
        "if (!require('fs').existsSync('package-lock.json')) process.exit(2)",
    )
    .unwrap();
    fs::write(
        p.join("recipe.json"),
        r#"[
 {"name":"web","project":"web/package.json","goal":"update","then":["test"],"after":["api"]},
 {"name":"api","project":"pyproject.toml","goal":"verify"}]"#,
    )
    .unwrap();
    let plan = call(p, "plan", &["--recipe", "recipe.json", "--save"], 0);
    assert_eq!(plan["steps"][1]["name"], "api");
    assert_eq!(plan["steps"][2]["requires"], json!([1]));
    let id = plan["id"].as_str().unwrap();
    let report = call(p, "run", &[id, "--yes"], 0);
    assert_eq!(report["state"], "passed");
    let commands = &report["events"][0]["receipt"]["commands"];
    assert!(commands.to_string().contains("update") && commands.to_string().contains("test"));
    assert!(!p.join("web/package-lock.json").exists());
    fs::write(
        p.join("recipe.json"),
        r#"[{"name":"loop","after":["loop"],"project":"pyproject.toml","goal":"test"}]"#,
    )
    .unwrap();
    call(p, "plan", &["--recipe", "recipe.json"], 2);
}
#[test]
fn plan_rejects_shell_and_unscoped_recipes() {
    let d = project();
    let p = d.path();
    fs::write(
        p.join("recipe.json"),
        r#"[{"name":"x","project":"pyproject.toml","goal":"test","command":"touch flag"}]"#,
    )
    .unwrap();
    call(p, "plan", &["--recipe", "recipe.json", "--save"], 2);
    call(p, "plan", &["--recipe", "../recipe.json"], 2);
    assert!(!p.join(".converge").exists());
}
#[test]
fn inventory_json_errors_follow_envelope() {
    let d = project();
    call(d.path(), "plan", &["--unknown"], 2);
}
#[test]
fn plan_stale_reports_exact_changed_paths() {
    let d = project();
    let p = d.path();
    fs::write(p.join("deleted.py"), "secret fixture").unwrap();
    let saved = call(p, "plan", &["--save"], 0);
    fs::rename(p.join("deleted.py"), p.join("added.py")).unwrap();
    fs::write(
        p.join("pyproject.toml"),
        "[project]\nname='changed'\nversion='0.3.0'",
    )
    .unwrap();
    let report = call(p, "resume", &[saved["id"].as_str().unwrap()], 1);
    assert_eq!(report["changes"]["added"], json!(["added.py"]));
    assert_eq!(report["changes"]["removed"], json!(["deleted.py"]));
    assert_eq!(report["changes"]["modified"], json!(["pyproject.toml"]));
    assert!(!report.to_string().contains("secret fixture"));
}
#[test]
fn run_retry_requires_authorization_and_preserves_error_class() {
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--goal", "test", "--save"], 0);
    let id = plan["id"].as_str().unwrap();
    call(p, "run", &[id, "--yes"], 5);
    let first = call(p, "resume", &[id], 1);
    assert_eq!(first["events"][0]["receipt"]["reason"], "emptySuite");
    call(p, "run", &[id, "--yes"], 5);
    assert_eq!(call(p, "resume", &[id], 1)["events"], first["events"]);
    call(p, "run", &[id, "--yes", "--retry"], 5);
    assert_eq!(
        call(p, "resume", &[id], 1)["events"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
}
#[test]
fn run_cargo_workspace_uses_one_root_lock() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir_all(p.join("app/src")).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[workspace]\nmembers=['app']\nresolver='3'\n",
    )
    .unwrap();
    fs::write(
        p.join("app/Cargo.toml"),
        "[package]\nname='example'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(
        p.join("app/src/lib.rs"),
        "#[test] fn smoke(){assert_eq!(1+1,2)}",
    )
    .unwrap();
    fs::write(
        p.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = 'example'\nversion = '0.1.0'\n",
    )
    .unwrap();
    fs::write(
        p.join("rust-toolchain.toml"),
        include_str!("../../../rust-toolchain.toml"),
    )
    .unwrap();
    let plan = call(p, "plan", &["--goal", "test", "--save"], 0);
    assert_eq!(plan["steps"].as_array().unwrap().len(), 2);
    let result = call(p, "run", &[plan["id"].as_str().unwrap(), "--yes"], 0);
    assert_eq!(result["state"], "passed");
    assert!(result.to_string().contains("--workspace"));
    assert!(!p.join("target").exists());
}
#[test]
fn plan_disallows_taking_an_excluded_crate_for_a_member() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir(p.join("app")).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[workspace]\nmembers=['lib']\nexclude=['app']\n",
    )
    .unwrap();
    fs::write(p.join("Cargo.lock"), "version = 4").unwrap();
    fs::write(
        p.join("app/Cargo.toml"),
        "[package]\nname='example'\nversion='0.1.0'\n",
    )
    .unwrap();
    assert!(
        !call(p, "plan", &[], 1)["blockers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unrelated_receipt_cannot_mark_a_test_as_passed() {
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--goal", "test", "--save"], 0);
    let id = plan["id"].as_str().unwrap();
    call(p, "run", &[id, "--yes", "--one"], 0);
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    db.execute("INSERT INTO events(plan,step,state,receipt) SELECT plan,1,state,receipt FROM events WHERE step=0 AND state='passed'",[]).unwrap();
    call(p, "resume", &[id], 10);
    call(p, "run", &[id, "--yes"], 10);
}

#[test]
fn cached_dependent_expires_when_its_prerequisite_is_rechecked() {
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--save"], 0);
    let id = plan["id"].as_str().unwrap();
    call(p, "run", &[id, "--yes"], 0);
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    db.execute("UPDATE events SET created='2000-01-01' WHERE step=0", [])
        .unwrap();
    let report = call(p, "run", &[id, "--one", "--yes"], 0);
    assert_eq!(report["state"], "ready");
    assert_eq!(report["nextStep"]["id"], 1);
    assert_eq!(call(p, "run", &[id, "--yes"], 0)["state"], "passed");
}

#[test]
fn saved_plan_listing_does_not_scan_the_live_tree() {
    let d = project();
    let p = d.path();
    let plan = call(p, "plan", &["--save"], 0);
    let out = Command::new(BIN)
        .arg("plans")
        .arg(p)
        .arg("--json")
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["sourceFingerprint"], "");
    assert_eq!(
        result["data"]["plans"][0]["fingerprint"],
        plan["fingerprint"]
    );
}

#[test]
fn verification_receipt_cannot_stand_in_for_tests_on_the_same_manifest() {
    let d = project();
    let root = d.path();
    let verify = call(root, "plan", &["--goal", "verify", "--save"], 0);
    let test = call(root, "plan", &["--goal", "test", "--save"], 0);
    let verify_id = verify["id"].as_str().unwrap();
    let test_id = test["id"].as_str().unwrap();
    call(root, "run", &[verify_id, "--yes"], 0);
    call(root, "run", &[test_id, "--yes", "--one"], 0);
    let db = rusqlite::Connection::open(root.join(".converge/work.db")).unwrap();
    db.execute(
        "INSERT INTO events(plan,step,state,receipt)
         SELECT ?1,step,state,receipt FROM events WHERE plan=?2 AND step=1 AND state='passed'",
        [test_id, verify_id],
    )
    .unwrap();
    call(root, "resume", &[test_id], 10);
    call(root, "run", &[test_id, "--yes"], 10);
}
