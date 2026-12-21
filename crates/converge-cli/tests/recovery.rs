//! Inject failures outside the program, using the real CLI, SQLite and uv.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn cmd(p: &Path, op: &str, args: &[&str], expected: i32) -> Value {
    let o = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg(op)
        .arg(p)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(expected),
        "{} {}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice::<Value>(&o.stdout).unwrap()["data"].clone()
}
fn plan(p: &Path) -> String {
    fs::create_dir(p.join(".venv")).unwrap();
    fs::write(p.join(".venv/mine"), "original").unwrap();
    let v = cmd(p, "package", &["init", "--manager", "uv", "--yes"], 0);
    v["id"].as_str().unwrap().into()
}
#[test]
fn missing_backup_and_environment_drift_never_partially_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let id = plan(p);
    fs::write(p.join(".venv/mine"), "edited").unwrap();
    cmd(p, "apply", &[&id, "--yes"], 5);
    fs::write(p.join(".venv/mine"), "original").unwrap();
    cmd(p, "apply", &[&id, "--yes", "--online"], 2);
    cmd(p, "apply", &[&id, "--yes"], 0);
    let backup = fs::read_dir(p.join(".converge"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("change-"))
        .unwrap()
        .path()
        .join(".venv");
    fs::rename(&backup, p.join("saved")).unwrap();
    cmd(p, "undo", &[&id, "--yes"], 5);
    assert!(p.join("uv.lock").exists() && p.join(".venv/pyvenv.cfg").exists());
    fs::rename(p.join("saved"), backup).unwrap();
    fs::write(p.join(".venv/notes"), "mine").unwrap();
    cmd(p, "undo", &[&id, "--yes"], 5);
    assert_eq!(fs::read_to_string(p.join(".venv/notes")).unwrap(), "mine");
    fs::remove_file(p.join(".venv/notes")).unwrap();
    cmd(p, "undo", &[&id, "--yes"], 0);
}
#[test]
fn old_state_upgrades_without_losing_plans() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    fs::create_dir(p.join(".converge")).unwrap();
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    db.execute_batch(include_str!("../migrations/001.sql"))
        .unwrap();
    db.execute(
        "INSERT INTO plans VALUES ('old','{}','hash','{}','yesterday')",
        [],
    )
    .unwrap();
    assert_eq!(cmd(p, "plans", &[], 0)["plans"][0]["id"], "old");
    cmd(p, "plan", &["--goal", "research", "--save"], 0);
    assert_eq!(cmd(p, "plans", &[], 0)["plans"][1]["id"], "old");
    assert_eq!(
        cmd(p, "history", &[], 0)["transactions"],
        serde_json::json!([])
    );
}
#[cfg(unix)]
fn fail_during_sync(interrupt: bool) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("project");
    fs::create_dir(&p).unwrap();
    let id = plan(&p);
    let tool = tmp.path().join("uv");
    let actual = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v uv"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let failure = if interrupt {
        "kill -9 \"$PPID\""
    } else {
        "exit 47"
    };
    fs::write(&tool,format!("#!/bin/sh\nif [ \"$PWD\" = \"{}\" ] && [ \"$2\" = sync ]; then\n mkdir .venv\n echo partial > .venv/partial\n {failure}\n exit 48\nfi\nexec \"{}\" \"$@\"\n",p.canonicalize().unwrap().display(),actual.trim())).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg("apply")
        .arg(&p)
        .args([&id, "--yes", "--json"])
        .env(
            "PATH",
            format!(
                "{}:{}",
                tmp.path().display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .output()
        .unwrap();
    let state = cmd(&p, "history", &[], 0)["transactions"][0]["state"].clone();
    if interrupt {
        assert_eq!(o.status.code(), None);
        assert_eq!(state, "pending");
        cmd(&p, "apply", &[&id, "--yes"], 7);
        cmd(&p, "undo", &[&id, "--yes"], 0);
    } else {
        assert_eq!(
            o.status.code(),
            Some(6),
            "{}",
            String::from_utf8_lossy(&o.stdout)
        );
        assert_eq!(state, "rolledBack");
    }
    assert!(!p.join("pyproject.toml").exists() && !p.join("uv.lock").exists());
    assert_eq!(
        fs::read_to_string(p.join(".venv/mine")).unwrap(),
        "original"
    );
}
#[cfg(unix)]
#[test]
fn killed_process_can_be_recovered_on_restart() {
    fail_during_sync(true)
}
#[cfg(unix)]
#[test]
fn failed_host_install_rolls_back() {
    fail_during_sync(false)
}

#[test]
fn altered_journal_and_proposal_are_refused_before_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let id = plan(p);
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    let body: String = db
        .query_row("SELECT body FROM proposals", [], |r| r.get(0))
        .unwrap();
    db.execute(
        "UPDATE proposals SET body=json_set(body,'$.request.test',json('true'))",
        [],
    )
    .unwrap();
    cmd(p, "apply", &[&id, "--yes"], 5);
    assert!(!p.join("pyproject.toml").exists());
    db.execute("UPDATE proposals SET body=?1", [body]).unwrap();
    cmd(p, "apply", &[&id, "--yes"], 0);
    db.execute(
        "UPDATE installs SET journal=json_set(journal,'$.backup','../outside')",
        [],
    )
    .unwrap();
    cmd(p, "undo", &[&id, "--yes"], 5);
    assert!(p.join(".venv/pyvenv.cfg").exists());
}

#[test]
fn restart_at_each_install_and_undo_boundary_restores_originals() {
    // Reconstruct the durable state at each boundary from a real installation.
    // This complements the SIGKILL test without test-only hooks in the CLI.
    for existing in [false, true] {
        let manifest = "[project]\nname = 'example'\nversion = '0.1.0'\nrequires-python = '>=3.11'\ndependencies = ['demo']\n";
        let lock = "version = 1\nrequires-python = '>=3.11'\n";
        for phase in 0..=9 {
            let tmp = tempfile::tempdir().unwrap();
            let p = tmp.path();
            let id = if existing {
                fs::write(p.join("pyproject.toml"), manifest).unwrap();
                fs::write(p.join("uv.lock"), lock).unwrap();
                fs::create_dir(p.join(".venv")).unwrap();
                fs::write(p.join(".venv/mine"), "original").unwrap();
                cmd(p, "package", &["remove", "demo", "--yes"], 0)["id"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            } else {
                plan(p)
            };
            let restore = |file: &str, content: &str| {
                if existing {
                    fs::write(p.join(file), content).unwrap()
                } else {
                    fs::remove_file(p.join(file)).unwrap()
                }
            };
            cmd(p, "apply", &[&id, "--yes"], 0);
            let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
            let name: String = db
                .query_row(
                    "SELECT json_extract(journal,'$.backup') FROM installs",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let backup = p.join(".converge").join(name);
            let env = p.join(".venv");
            if phase < 5 {
                db.execute(
                "UPDATE installs SET state='pending',journal=json_set(journal,'$.installed',NULL)",
                [],
            )
            .unwrap();
                if phase < 4 {
                    fs::remove_dir_all(&env).unwrap()
                }
                if phase < 3 {
                    restore("uv.lock", lock)
                }
                if phase < 2 {
                    restore("pyproject.toml", manifest)
                }
                if phase == 0 {
                    fs::rename(backup.join(".venv"), &env).unwrap()
                }
            } else {
                db.execute("UPDATE installs SET state='undoing'", [])
                    .unwrap();
                if phase >= 6 {
                    fs::rename(&env, backup.join("displaced")).unwrap()
                }
                if phase >= 7 {
                    fs::rename(backup.join(".venv"), &env).unwrap()
                }
                if phase >= 8 {
                    restore("pyproject.toml", manifest)
                }
                if phase >= 9 {
                    restore("uv.lock", lock)
                }
            }
            drop(db);
            cmd(p, "undo", &[&id, "--yes"], 0);
            assert_eq!(
                fs::read_to_string(env.join("mine")).unwrap(),
                "original",
                "phase {phase}"
            );
            if existing {
                assert_eq!(
                    fs::read_to_string(p.join("pyproject.toml")).unwrap(),
                    manifest
                );
                assert_eq!(fs::read_to_string(p.join("uv.lock")).unwrap(), lock);
            } else {
                assert!(
                    !p.join("uv.lock").exists() && !p.join("pyproject.toml").exists(),
                    "phase {phase}"
                );
            }
            assert_eq!(
                cmd(p, "history", &[], 0)["transactions"][0]["state"],
                "undone"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn wrong_python_interpreter_fails_environment_verification() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("project");
    fs::create_dir(&p).unwrap();
    let tool = tmp.path().join("uv");
    let actual = Command::new("sh")
        .args(["-c", "command -v uv"])
        .output()
        .unwrap();
    let actual = String::from_utf8(actual.stdout).unwrap();
    fs::write(
        &tool,
        format!(
            r#"#!/bin/sh
if [ "$2" = run ]; then
    shift 4
    exec python3 "$@"
fi
exec "{}" "$@"
"#,
            actual.trim()
        ),
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg("package")
        .arg(&p)
        .args(["init", "--manager", "uv", "--yes", "--json"])
        .env(
            "PATH",
            format!(
                "{}:{}",
                tmp.path().display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("AssertionError")
    );
    assert!(!p.join(".venv").exists() && !p.join("uv.lock").exists());
}

#[test]
fn legacy_approval_can_only_be_used_for_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let id = plan(p);
    cmd(p, "apply", &[&id, "--yes"], 0);
    let db = rusqlite::Connection::open(p.join(".converge/work.db")).unwrap();
    let body: String = db
        .query_row("SELECT body FROM proposals WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    // Preserve the original field order because the old ID hashes the exact JSON.
    let legacy = body.replacen(
        &format!(r#""producer":"{}","#, env!("CARGO_PKG_VERSION")),
        "",
        1,
    );
    let root = serde_json::to_string(&p.canonicalize().unwrap()).unwrap();
    let old_id = blake3::hash(format!(r#"["0.2.0",{root},{legacy}]"#).as_bytes())
        .to_hex()
        .to_string();
    db.execute(
        "INSERT INTO proposals(id,body) VALUES (?1,?2)",
        [&old_id, &legacy],
    )
    .unwrap();
    db.execute(
        "UPDATE installs SET proposal=?1 WHERE proposal=?2",
        [&old_id, &id],
    )
    .unwrap();
    drop(db);
    cmd(p, "apply", &[&old_id, "--yes"], 5);
    cmd(p, "undo", &[&old_id, "--yes"], 0);
    assert_eq!(
        fs::read_to_string(p.join(".venv/mine")).unwrap(),
        "original"
    );
}
