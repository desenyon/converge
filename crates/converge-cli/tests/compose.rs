use serde_json::Value;
use std::{fs, path::Path, process::Command};
fn run(file: &Path, code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_converge"))
        .arg("compose")
        .arg(file)
        .args([
            "--service",
            "api",
            "--port",
            "8050",
            "--yes",
            "--timeout",
            "30",
            "--json",
        ])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{v}");
    v["data"].clone()
}
const STACK: &str = include_str!("../../../examples/compose.yaml");
#[test]
fn unsafe_compose_input_never_reaches_docker() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("bad.yaml");
    for config in [
        "privileged: true",
        "network_mode: host",
        "build: .",
        "container_name: shared",
        "env_file: /outside",
        "cap_add: [SYS_ADMIN]",
    ] {
        fs::write(
            &p,
            STACK.replace("    image:", &format!("    {config}\n    image:")),
        )
        .unwrap();
        run(&p, 4);
    }
    for config in [
        STACK.replace("storage:/data", "/var/run/docker.sock:/data"),
        STACK.replace("storage: {}", "storage: {external: true}"),
        STACK.replace("storage: {}", "storage: {name: unrelated}"),
    ] {
        fs::write(&p, config).unwrap();
        run(&p, 4);
    }
}
#[test]
#[ignore = "requires a disposable Docker engine, Compose and local python:3.13-slim"]
fn concurrent_healthy_stacks_and_failed_health_cleanup() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("stack.yaml");
    fs::write(&p, STACK).unwrap();
    let docker = |args: &[&str]| {
        let out = Command::new("docker").args(args).output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let volumes = || {
        docker(&[
            "volume",
            "ls",
            "-q",
            "--filter",
            "label=com.docker.compose.project",
        ])
    };
    let before = volumes();
    let unrelated = docker(&["volume", "create"]);
    let (a, b) = std::thread::scope(|scope| {
        let job = scope.spawn(|| run(&p, 0));
        let b = run(&p, 0);
        (job.join().unwrap(), b)
    });
    assert_ne!(a["project"], b["project"]);
    assert_ne!(a["endpoint"], b["endpoint"]);
    fs::write(
        &p,
        STACK.replace("select * from demo", "select * from absent"),
    )
    .unwrap();
    run(&p, 5);
    assert_eq!(before, volumes());
    assert_eq!(docker(&["volume", "rm", &unrelated]), unrelated);
}
