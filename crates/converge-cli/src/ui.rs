//! Small, line-oriented terminal view. The JSON envelope stays the machine API.
use serde_json::Value;
use std::io::IsTerminal;

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn list(v: &Value) -> String {
    rows(v).iter().map(text).collect::<Vec<_>>().join(", ")
}
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect()
}
fn quote(v: &Value) -> String {
    let s = text(v);
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}
struct View {
    color: bool,
}
impl View {
    fn heading(&self, label: &str) {
        if self.color {
            println!("\n  \x1b[1;38;2;169;199;255m{}\x1b[0m", clean(label))
        } else {
            println!("\n  {}", clean(label))
        }
    }
    fn row(&self, key: &str, value: impl AsRef<str>) {
        let value = clean(value.as_ref());
        if value.is_empty() {
            return;
        }
        let key = clean(key);
        if self.color {
            println!("  \x1b[38;2;169;199;255m{key:<13}\x1b[38;2;230;233;239m {value}\x1b[0m")
        } else {
            println!("  {key:<13} {value}")
        }
    }
    fn step(&self, step: &Value) {
        self.row(
            &format!(
                "{:02}  {}",
                step["id"].as_u64().unwrap_or(0),
                text(&step["manager"])
            ),
            format!("{}  {}", text(&step["task"]), text(&step["manifest"])),
        )
    }
    fn inventory(&self, d: &Value) {
        let n = d["projectCount"]
            .as_u64()
            .unwrap_or(rows(&d["projects"]).len() as u64);
        self.row(
            "Checkout",
            format!(
                "{} files  ·  {:.1} KiB  ·  {n} projects",
                d["files"],
                d["bytes"].as_u64().unwrap_or(0) as f64 / 1024.
            ),
        );
        for p in rows(&d["projects"]) {
            let count = p["packageCount"]
                .as_u64()
                .unwrap_or(rows(&p["packages"]).len() as u64);
            self.row(
                text(&p["manager"]),
                format!(
                    "{}  ·  {count} dependencies  ·  {}",
                    text(&p["manifest"]),
                    p["lock"].as_str().unwrap_or("no lock")
                ),
            );
            self.row("  Runtime", text(&p["runtime"]));
            self.row("  Tasks", list(&p["tasks"]));
            self.row("  Packages", list(&p["packages"]));
        }
        for (name, images) in d["images"].as_object().into_iter().flatten() {
            self.row("Docker", format!("{name}  {}", list(images)))
        }
        self.row("Variables", list(&d["variables"]));
    }
    fn infra(&self, d: &Value) {
        for service in rows(&d["services"]) {
            if service.is_array() {
                self.row("Compose", list(service));
                continue;
            }
            let needs = list(&service["needs"]);
            let deps = if needs.is_empty() {
                String::new()
            } else {
                format!("  ← {needs}")
            };
            self.row(
                "Compose",
                format!(
                    "{}  {}{deps}",
                    text(&service["name"]),
                    text(&service["image"])
                ),
            )
        }
        for r in rows(&d["resources"]) {
            self.row(
                "Kubernetes",
                format!(
                    "{}/{}  {}",
                    text(&r["kind"]),
                    text(&r["name"]),
                    list(&r["images"])
                ),
            )
        }
    }
}
pub fn show(v: &Value) {
    let ui = View {
        color: std::io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none()
            && std::env::var("TERM").as_deref() != Ok("dumb"),
    };
    let d = &v["data"];
    let kind = text(&v["kind"]);
    let state = d["state"].as_str().unwrap_or(if v["exitCode"] == 0 {
        "ok"
    } else {
        "needs attention"
    });
    ui.heading(&format!("Converge  /  {kind}  ·  {state}"));
    ui.row("ID", text(&d["id"]));
    for message in text(&d["message"]).lines() {
        ui.row("!", message)
    }
    if matches!(kind, "context" | "inspect") {
        ui.inventory(d)
    }
    if kind == "impact" {
        ui.row("Subject", text(&d["subject"]));
        ui.row("Manifests", list(&d["manifests"]));
        for (user, via) in d["via"].as_object().into_iter().flatten() {
            ui.row("Dependent", format!("{user}  ← {}", text(via)))
        }
        ui.row("Coverage", text(&d["coverage"]));
    }
    ui.infra(d);
    ui.row("Scope", text(&d["scope"]));
    if kind == "cluster" {
        if state == "observed" {
            ui.row("Ready", format!("{} / {}", d["ready"], d["desired"]));
            for c in rows(&d["images"]) {
                ui.row(text(&c["container"]), text(&c["image"]))
            }
        } else {
            ui.row(
                text(&d["container"]),
                format!("{} → {}", text(&d["before"]), text(&d["after"])),
            );
            if state == "previewed" {
                ui.row("Expires", format!("{} UTC (Unix seconds)", d["expires"]))
            }
        }
    }
    if kind == "compose" {
        ui.row("Project", text(&d["project"]));
        ui.row("Checked", list(&d["checks"]));
        ui.row("Released", text(&d["endpoint"]))
    }
    for step in rows(&d["steps"]) {
        ui.step(step)
    }
    if d["nextStep"].is_object() {
        ui.step(&d["nextStep"])
    }
    if kind == "artifact" {
        ui.row("Artifact", text(&d["artifact"]));
        ui.row("Recorded", text(&d["utc"]));
        ui.row(
            "Evidence",
            if d["expired"] == true {
                "expired"
            } else {
                "within 24 hours"
            },
        );
        ui.row("Checked", text(&d["receipt"]["checked"]));
        ui.row("Manifest", text(&d["receipt"]["manifest"]));
        ui.row("Reason", text(&d["receipt"]["reason"]));
        for c in rows(&d["receipt"]["commands"]) {
            ui.row(
                text(&c["tool"]),
                format!("{} ms  {}", c["millis"], list(&c["args"])),
            )
        }
    }
    for e in rows(&d["events"]).iter().take(8) {
        ui.row(
            text(&e["state"]),
            format!(
                "step {}  {}  {}  {}",
                e["step"],
                text(&e["artifact"]),
                text(&e["utc"]),
                text(&e["receipt"]["manifest"])
            ),
        )
    }
    for key in ["plans", "transactions", "proposals"] {
        if !rows(&d[key]).is_empty() {
            ui.heading(key)
        }
        for p in rows(&d[key]) {
            ui.row(
                text(&p["manager"]),
                format!(
                    "{}{}{}  {}  {}",
                    text(&p["goal"]),
                    text(&p["state"]),
                    text(&p["action"]),
                    text(&p["created"]),
                    text(&p["id"])
                ),
            )
        }
    }
    if matches!(kind, "package" | "review") {
        ui.row(
            "Proposal",
            format!(
                "{}  ·  {}",
                text(&d["version"]),
                text(&d["request"]["action"])
            ),
        );
        for f in rows(&d["files"]) {
            let action = if f["before"].is_null() {
                "create"
            } else if f["before"] == f["after"] {
                "unchanged"
            } else {
                "replace"
            };
            ui.row(action, text(&f["path"]));
        }
        ui.row(
            if d["replaceEnvironment"] == true {
                "Rebuild"
            } else {
                "Install"
            },
            text(&d["environment"]),
        );
    }
    for c in rows(&d["changes"]) {
        ui.row(
            "Dependency",
            format!(
                "{}  {} → {}",
                text(&c["package"]),
                if c["before"].is_null() {
                    "–".into()
                } else {
                    list(&c["before"])
                },
                if c["after"].is_null() {
                    "–".into()
                } else {
                    list(&c["after"])
                }
            ),
        )
    }
    for key in ["added", "modified", "removed"] {
        ui.row(key, list(&d["changes"][key]))
    }
    for key in ["issues", "blockers"] {
        for issue in rows(&d[key]) {
            ui.row("!", text(issue))
        }
    }
    for note in rows(&v["uncertainty"]) {
        ui.row("Note", text(note))
    }
    if !rows(&d["undoCommand"]).is_empty() {
        ui.row(
            "To undo",
            rows(&d["undoCommand"])
                .iter()
                .map(quote)
                .collect::<Vec<_>>()
                .join(" "),
        );
    } else if !rows(&d["suggestedCommand"]).is_empty() {
        ui.row(
            "After review",
            rows(&d["suggestedCommand"])
                .iter()
                .map(quote)
                .collect::<Vec<_>>()
                .join(" "),
        );
    } else {
        ui.row("Next", list(&v["next"]))
    }
    println!()
}
