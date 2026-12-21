use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn impact_traces_source_changes_through_cycles_without_crossing_ecosystems() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    for (name, dep) in [
        ("app", "ui"),
        ("ui", "core"),
        ("core", "ui"),
        ("unrelated", "other"),
    ] {
        fs::create_dir(p.join(name)).unwrap();
        fs::write(
            p.join(name).join("package.json"),
            json!({"name":name,"dependencies":{dep:"*"}}).to_string(),
        )
        .unwrap();
    }
    fs::write(p.join("core/index.ts"), "export const x=1").unwrap();
    fs::write(
        p.join("pyproject.toml"),
        "[project]\nname='service'\ndependencies=['core']\n",
    )
    .unwrap();
    let run = |q: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_converge"))
            .arg("impact")
            .arg(p)
            .args([q, "--json"])
            .output()
            .unwrap();
        assert!(result.status.success());
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["data"].clone()
    };
    let v = run("core/index.ts");
    assert_eq!(v["manifests"], json!(["core/package.json"]));
    assert_eq!(
        v["affected"],
        json!(["app/package.json", "core/package.json", "ui/package.json"])
    );
    assert_eq!(v["via"]["app/package.json"], "ui/package.json");
    assert_eq!(run("missing.ts")["affected"], json!([]));
    assert!(!p.join(".converge").exists());
}

#[test]
fn parallel_walk_preserves_deterministic_framing_and_catches_small_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = blake3::Hasher::new();
    for i in 0..300 {
        let name = format!("file-{i:03}");
        let bytes = i.to_string();
        fs::write(dir.path().join(&name), &bytes).unwrap();
        h.update(&(name.len() as u64).to_le_bytes())
            .update(name.as_bytes())
            .update(&(bytes.len() as u64).to_le_bytes())
            .update(blake3::hash(bytes.as_bytes()).as_bytes());
    }
    let scan = || {
        let out = Command::new(env!("CARGO_BIN_EXE_converge"))
            .arg("context")
            .arg(dir.path())
            .arg("--json")
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["sourceFingerprint"].clone()
    };
    let first = scan();
    assert_eq!(first, h.finalize().to_hex().to_string());
    assert_eq!(first, scan());
    fs::write(dir.path().join("file-299"), "298").unwrap();
    assert_ne!(first, scan());
}

#[test]
fn shared_inputs_and_workspace_edges_are_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["app", "service"] {
        let folder = root.join(name);
        fs::create_dir_all(folder.join("core/src")).unwrap();
        fs::write(folder.join("Cargo.toml"), "[workspace]\nmembers=['core']\n").unwrap();
        fs::write(
            folder.join("core/Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'"),
        )
        .unwrap();
        fs::write(folder.join("core/src/lib.rs"), "").unwrap();
        fs::write(folder.join("rust-toolchain.toml"), "").unwrap();
    }
    fs::write(root.join("app/.env"), "LOCAL_ONLY=secret").unwrap();
    let report = |q: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_converge"))
            .arg("impact")
            .arg(root)
            .args([q, "--json"])
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"].clone()
    };
    for q in [
        "app/core/src/lib.rs",
        "LOCAL_ONLY",
        "app/rust-toolchain.toml",
    ] {
        let v = report(q);
        assert_eq!(
            v["affected"],
            json!(["app/Cargo.toml", "app/core/Cargo.toml"])
        );
        assert!(!v.to_string().contains("secret"));
    }
}

#[test]
fn affected_checks_agree_with_full_run_for_independent_projects() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for n in ["one", "two"] {
        fs::create_dir(p.join(n)).unwrap();
        fs::write(
            p.join(n).join("pyproject.toml"),
            format!("[project]\nname='{n}'\nversion='0.1.0'\nrequires-python='>=3.11'\n"),
        )
        .unwrap();
        fs::write(p.join(n).join("test_demo.py"),"import unittest\nclass Suite(unittest.TestCase):\n def test_one(self): self.assertTrue(True)").unwrap();
    }
    let call = |op: &str, args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_converge"))
            .arg(op)
            .arg(p)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert!(o.status.success(), "{v}");
        v["data"].clone()
    };
    let affected = call("impact", &["one/test_demo.py"]);
    assert_eq!(affected["affected"], json!(["one/pyproject.toml"]));
    let subset = call(
        "plan",
        &[
            "--goal",
            "test",
            "--project",
            affected["affected"][0].as_str().unwrap(),
            "--save",
        ],
    );
    let full = call("plan", &["--goal", "test", "--save"]);
    for plan in [&subset, &full] {
        let report = call("run", &[plan["id"].as_str().unwrap(), "--yes"]);
        assert_eq!(report["state"], "passed");
        assert!(report["events"].as_array().unwrap().iter().any(|e|e["state"]=="passed"&&e["receipt"]["manifest"]=="one/pyproject.toml"));
    }
}
