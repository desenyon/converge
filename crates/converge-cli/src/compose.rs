//! Disposable local Compose projects. Accept a narrow data-only Compose subset,
//! then render it in a private directory away from checkout config and dotenv.
use crate::{Error, Result, external::invoke, response};
use serde_json::{Map, Value, json};
use std::{
    fs,
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;
use yaml_rust2::{Yaml, YamlLoader};

#[derive(clap::Args)]
pub struct Smoke {
    /// Explicit Compose file
    file: PathBuf,
    #[arg(long)]
    service: String,
    /// TCP port inside the selected service
    #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
    port: u16,
    #[arg(long,default_value="60",value_parser=clap::value_parser!(u64).range(1..=600))]
    timeout: u64,
    #[arg(long)]
    yes: bool,
}
fn invalid() -> Error {
    Error(4,"unsupported Compose config. Use local images, health checks and project-owned named volumes only".into())
}
fn convert(y: &Yaml) -> Result<Value> {
    Ok(match y {
        Yaml::String(s) if !s.contains('$') => json!(s),
        Yaml::Boolean(b) => json!(b),
        Yaml::Integer(n) => json!(n),
        Yaml::Null => Value::Null,
        Yaml::Array(a) => Value::Array(a.iter().map(convert).collect::<Result<_>>()?),
        Yaml::Hash(m) => Value::Object(
            m.iter()
                .map(|(k, v)| Ok((k.as_str().ok_or_else(invalid)?.to_owned(), convert(v)?)))
                .collect::<Result<_>>()?,
        ),
        _ => return Err(invalid()),
    })
}
fn allowed<'a>(v: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>> {
    v.as_object()
        .filter(|o| o.keys().all(|k| keys.contains(&k.as_str())))
        .ok_or_else(invalid)
}
fn name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_alphanumeric())
        && n.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn model(raw: &str, service: &str, port: u16) -> Result<Value> {
    let docs = YamlLoader::load_from_str(raw).map_err(|_| invalid())?;
    if docs.len() != 1 {
        return Err(invalid());
    }
    let mut doc = convert(&docs[0])?;
    allowed(&doc, &["name", "services", "volumes", "version"])?;
    doc.as_object_mut().unwrap().remove("name");
    if let Some(volumes) = doc.get("volumes") {
        for (n, v) in volumes.as_object().ok_or_else(invalid)? {
            if !name(n) || !(v.is_null() || v == &json!({})) {
                return Err(invalid());
            }
        }
    }
    let services = doc["services"].as_object().ok_or_else(invalid)?;
    if !services.contains_key(service) || services.len() > 32 {
        return Err(invalid());
    }
    for (n, s) in services {
        allowed(
            s,
            &[
                "image",
                "command",
                "entrypoint",
                "healthcheck",
                "depends_on",
                "environment",
                "volumes",
                "expose",
                "working_dir",
                "user",
                "read_only",
                "init",
                "stop_grace_period",
            ],
        )?;
        if !name(n)
            || s["image"].as_str().is_none_or(str::is_empty)
            || s["healthcheck"]["disable"] == true
            || s["healthcheck"]["test"].is_null()
            || s["healthcheck"]["test"][0] == "NONE"
        {
            return Err(invalid());
        }
        if let Some(env) = s.get("environment")
            && !env.as_object().is_some_and(|o| {
                o.values()
                    .all(|v| v.is_string() || v.is_boolean() || v.is_number())
            })
        {
            return Err(invalid());
        }
        if let Some(mounts) = s.get("volumes") {
            for mount in mounts.as_array().ok_or_else(invalid)? {
                let (volume, path) = mount
                    .as_str()
                    .and_then(|s| s.split_once(':'))
                    .ok_or_else(invalid)?;
                if !name(volume)
                    || doc["volumes"].get(volume).is_none()
                    || !path.starts_with('/')
                    || path.contains(':')
                {
                    return Err(invalid());
                }
            }
        }
    }
    doc["services"][service]["ports"] =
        json!([{"target":port,"host_ip":"127.0.0.1","protocol":"tcp"}]);
    Ok(doc)
}
struct Project<'a> {
    dir: &'a Path,
    name: String,
    standalone: bool,
}
impl Project<'_> {
    async fn command(&self, args: &[&str], timeout: u64) -> Result<Vec<u8>> {
        let mut c = Command::new(if self.standalone {
            "docker-compose"
        } else {
            "docker"
        });
        if !self.standalone {
            c.arg("compose");
        }
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("COMPOSE_") {
                c.env_remove(key);
            }
        }
        c.current_dir(self.dir)
            .args(["--project-name", &self.name, "--file", "compose.json"])
            .args(args);
        invoke(&mut c, timeout, &format!("compose {}", args[0])).await
    }
    async fn check(&self, s: &Smoke) -> Result<SocketAddr> {
        self.command(
            &[
                "up",
                "--wait",
                "--no-build",
                "--pull",
                "never",
                "--wait-timeout",
                &s.timeout.to_string(),
            ],
            s.timeout + 10,
        )
        .await?;
        let out = self
            .command(&["port", &s.service, &s.port.to_string()], 15)
            .await?;
        let address = std::str::from_utf8(&out)
            .ok()
            .and_then(|s| s.trim().parse::<SocketAddr>().ok())
            .filter(|a| a.ip().is_loopback())
            .ok_or_else(invalid)?;
        TcpStream::connect_timeout(&address, Duration::from_secs(4))
            .map_err(|_| Error(5, "service TCP smoke check failed".into()))?;
        Ok(address)
    }
}
pub async fn run(s: Smoke) -> Result<Value> {
    crate::packages::confirm(s.yes)?;
    let meta = s.file.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Err(invalid());
    }
    let doc = model(&fs::read_to_string(&s.file)?, &s.service, s.port)?;
    let tmp = tempfile::Builder::new()
        .prefix("cvg-")
        .rand_bytes(24)
        .tempdir()?;
    fs::write(tmp.path().join("compose.json"), serde_json::to_vec(&doc)?)?;
    let name = tmp
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut p = Project {
        dir: tmp.path(),
        name,
        standalone: false,
    };
    if p.command(&["version"], 10).await.is_err() {
        p.standalone = true
    }
    let config: Value =
        serde_json::from_slice(&p.command(&["config", "--format", "json"], 15).await?)?;
    if config["name"] != p.name
        || config["services"].as_object().is_none_or(|o| {
            o.values().any(|s| {
                s["volumes"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|m| m["type"] != "volume"))
            })
        })
    {
        return Err(invalid());
    }
    let result = p.check(&s).await;
    if p.command(&["down", "--volumes", "--timeout", "5"], 40)
        .await
        .is_err()
    {
        return Err(Error(
            7,
            format!(
                "inspect resources for Compose project {} before retrying cleanup",
                p.name
            ),
        ));
    }
    let address = result?;
    Ok(response(
        "compose",
        None,
        0,
        json!({"state":"passed","project":p.name,"service":s.service,"endpoint":address.to_string(),"cleaned":true,"checks":["compose config","service health","loopback TCP"]}),
        &["review evidence"],
    ))
}
