use serde_json::Value;
use std::process::Command;
const BIN: &str = env!("CARGO_BIN_EXE_converge");
fn run(args: &[&str], code: i32) -> Value {
    let out = Command::new(BIN)
        .arg("cluster")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(code), "{v}");
    v["data"].clone()
}
#[test]
fn scope_and_authorization_are_mandatory() {
    run(&["status", "--context", "test", "--deployment", "demo"], 2);
    run(
        &[
            "apply",
            "--context",
            "test",
            "--namespace",
            "dev",
            "--deployment",
            "demo",
            "--yes",
        ],
        2,
    );
    run(
        &[
            "apply",
            "--context",
            "test",
            "--namespace",
            "dev",
            "--deployment",
            "demo",
            "--approve",
            "fake",
            "--expires",
            "0",
        ],
        2,
    );
}
#[test]
#[ignore = "requires an explicitly chosen disposable k3d cluster and the demo deployment"]
fn scoped_rehearsal() {
    let context = std::env::var("CONVERGE_TEST_K3D").unwrap();
    assert!(context.starts_with("k3d-cvg-"));
    let scope = [
        "--context",
        &context,
        "--namespace",
        "cvg-rehearsal",
        "--deployment",
        "demo",
    ];
    let status = || run(&[&["status"][..], &scope].concat(), 0);
    let change = |op: &str, image: &str, extra: &[&str], code| {
        run(
            &[
                &[op][..],
                &scope,
                &["--container", "python", "--image", image, "--timeout", "8"],
                extra,
            ]
            .concat(),
            code,
        )
    };
    let preview = |image: &str| change("preview", image, &[], 0);
    let apply = |v: &Value, code| {
        change(
            "apply",
            v["after"].as_str().unwrap(),
            &[
                "--approve",
                v["id"].as_str().unwrap(),
                "--expires",
                &v["expires"].to_string(),
                "--yes",
            ],
            code,
        )
    };
    let image = "docker.io/library/python:3.13-slim";
    let old = "python:3.13-slim";
    assert_eq!(status()["images"][0]["image"], old);
    let v = preview(image);
    assert!(v["localApply"].as_bool().unwrap());
    let mut expired = v.clone();
    expired["expires"] = 0.into();
    apply(&expired, 5);
    assert!(
        Command::new("kubectl")
            .args([
                "--context",
                &context,
                "-n",
                "cvg-rehearsal",
                "annotate",
                "deployment",
                "demo",
                &format!("converge-test={}", v["expires"]),
                "--overwrite"
            ])
            .status()
            .unwrap()
            .success()
    );
    apply(&v, 5);
    assert_eq!(apply(&preview(image), 0)["state"], "rolledOut");
    assert_eq!(status()["images"][0]["image"], image);
    apply(&preview("127.0.0.1:1/no-image:invalid"), 6);
    assert_eq!(status()["images"][0]["image"], image);
    apply(&preview(old), 0);
    assert_eq!(status()["images"][0]["image"], old);
}
