//! Single-container image rollouts on an explicitly scoped Deployment.
//! Server-side JSON Patch tests reject changes between preview and mutation.
use crate::{Error, Result, external::invoke, response};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::process::Command;

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Operation {
    Status,
    Preview,
    Apply,
}
#[derive(clap::Args)]
pub struct Cluster {
    #[arg(value_enum)]
    operation: Operation,
    #[arg(long)]
    context: String,
    #[arg(long)]
    namespace: String,
    #[arg(long)]
    deployment: String,
    #[arg(long)]
    container: Option<String>,
    #[arg(long)]
    image: Option<String>,
    #[arg(long)]
    approve: Option<String>,
    #[arg(long)]
    expires: Option<u64>,
    #[arg(long)]
    yes: bool,
    #[arg(long,default_value="90",value_parser=clap::value_parser!(u64).range(1..=600))]
    timeout: u64,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error(5, "invalid clock".into()))?
        .as_secs())
}
fn stale() -> Error {
    Error(5, "deployment or approval changed, preview again".into())
}
fn spec_hash(v: &Value) -> String {
    blake3::hash(v.to_string().as_bytes()).to_hex().to_string()
}
fn field<'a>(v: &'a Value, path: &str) -> Result<&'a str> {
    v.pointer(path).and_then(Value::as_str).ok_or_else(stale)
}
fn unchanged(a: &Value, b: &Value) -> bool {
    a["metadata"]["uid"] == b["metadata"]["uid"]
        && a["metadata"]["generation"] == b["metadata"]["generation"]
        && a["spec"] == b["spec"]
}
impl Cluster {
    async fn tool(&self, args: &[&str], seconds: u64) -> Result<Vec<u8>> {
        let mut cmd = Command::new("kubectl");
        cmd.args(["--context", &self.context, "--namespace", &self.namespace])
            .args(args);
        invoke(&mut cmd, seconds, &format!("kubectl {}", args[0])).await
    }
    async fn get(&self) -> Result<Value> {
        let v: Value = serde_json::from_slice(
            &self
                .tool(&["get", "deployment", &self.deployment, "-o", "json"], 20)
                .await?,
        )?;
        if v["kind"] != "Deployment"
            || v["metadata"]["namespace"] != self.namespace
            || v["metadata"]["name"] != self.deployment
        {
            return Err(stale());
        }
        Ok(v)
    }
    async fn patch(
        &self,
        current: &Value,
        index: usize,
        image: &str,
        preview: bool,
    ) -> Result<Value> {
        let path = format!("/spec/template/spec/containers/{index}/image");
        let ops=json!([
          {"op":"test","path":"/metadata/uid","value":field(current,"/metadata/uid")?},
          {"op":"test","path":"/metadata/resourceVersion","value":field(current,"/metadata/resourceVersion")?},
          {"op":"test","path":path,"value":field(current,&path)?},
          {"op":"replace","path":path,"value":image}
        ]).to_string();
        let mut args = vec![
            "patch",
            "deployment",
            self.deployment.as_str(),
            "--type=json",
            "-p",
            &ops,
            "-o",
            "json",
        ];
        if preview {
            args.push("--dry-run=server")
        }
        let result: Value = serde_json::from_slice(&self.tool(&args, 25).await?)?;
        let mut expected = current["spec"].clone();
        expected["template"]["spec"]["containers"][index]["image"] = json!(image);
        if result["spec"] != expected || result["metadata"]["uid"] != current["metadata"]["uid"] {
            return Err(Error(
                if preview { 4 } else { 7 },
                "unexpected server mutation. Inspect the deployment".into(),
            ));
        }
        Ok(result)
    }
    async fn rollout(&self, expected: &Value, timeout: u64) -> Result<()> {
        self.tool(
            &[
                "rollout",
                "status",
                "deployment",
                &self.deployment,
                &format!("--timeout={timeout}s"),
            ],
            timeout + 5,
        )
        .await?;
        if !unchanged(expected, &self.get().await?) {
            return Err(stale());
        }
        Ok(())
    }
    async fn recover(&self, installed: &Value, index: usize, previous: &str) -> Result<()> {
        let live = self.get().await?;
        if !unchanged(installed, &live) {
            return Err(stale());
        }
        let restored = self.patch(&live, index, previous, false).await?;
        self.rollout(&restored, 90).await
    }
    pub async fn run(self) -> Result<Value> {
        for name in [&self.context, &self.namespace, &self.deployment] {
            if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
                return Err(Error(2, "invalid scope".into()));
            }
        }
        if self.operation == Operation::Apply {
            crate::packages::confirm(self.yes)?;
            if self.approve.is_none() || self.expires.is_none() {
                return Err(Error(
                    2,
                    "apply requires --approve and --expires from preview".into(),
                ));
            }
        } else if self.approve.is_some() || self.expires.is_some() || self.yes {
            return Err(Error(2, "approval flags are only for apply".into()));
        }
        let scope = format!("{}/{}/{}", self.context, self.namespace, self.deployment);
        let current = self.get().await?;
        let containers = current
            .pointer("/spec/template/spec/containers")
            .and_then(Value::as_array)
            .ok_or_else(stale)?;
        if self.operation == Operation::Status {
            let images: Vec<_> = containers
                .iter()
                .map(|v| json!({"container":v["name"],"image":v["image"]}))
                .collect();
            return Ok(response(
                "cluster",
                None,
                0,
                json!({"scope":scope,"state":"observed","images":images,"ready":current["status"]["readyReplicas"].as_u64().unwrap_or(0),"desired":current["spec"]["replicas"]}),
                &["review rollout status"],
            ));
        }
        let container = self
            .container
            .as_ref()
            .ok_or_else(|| Error(2, "provide --container".into()))?;
        let image = self
            .image
            .as_ref()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 512
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/._:@-".contains(&b))
            })
            .ok_or_else(|| Error(2, "provide a valid --image".into()))?;
        let index = containers
            .iter()
            .position(|v| v["name"] == *container)
            .ok_or_else(|| Error(2, "unknown container".into()))?;
        let before = field(&containers[index], "/image")?;
        if before == image {
            return Err(Error(4, "requested image already configured".into()));
        }
        let endpoint = String::from_utf8(
            self.tool(
                &[
                    "config",
                    "view",
                    "--minify",
                    "-o",
                    "jsonpath={.clusters[0].cluster.server}",
                ],
                10,
            )
            .await?,
        )
        .map_err(|_| stale())?;
        let local = (self.context.starts_with("k3d-") || self.context.starts_with("kind-"))
            && ["https://127.0.0.1:", "https://localhost:"]
                .iter()
                .any(|prefix| {
                    endpoint
                        .strip_prefix(prefix)
                        .is_some_and(|s| s.parse::<u16>().is_ok())
                })
            && !self.namespace.starts_with("kube-")
            && self.namespace != "default";
        if self.operation == Operation::Apply && !local {
            return Err(Error(
                4,
                "apply limited to non-system namespaces on loopback k3d and kind clusters".into(),
            ));
        }
        let candidate = self.patch(&current, index, image, true).await?;
        let expires = self.expires.unwrap_or(now()? + 300);
        let id = spec_hash(&json!([
            self.context,
            self.namespace,
            self.deployment,
            endpoint,
            container,
            before,
            image,
            current["metadata"]["uid"],
            current["metadata"]["resourceVersion"],
            candidate["spec"],
            expires,
            self.timeout
        ]));
        let mut data = json!({"scope":scope,"id":id,"container":container,"before":before,"after":image,"expires":expires,"localApply":local,"state":"previewed"});
        if self.operation == Operation::Preview {
            if local {
                data["suggestedCommand"] = json!([
                    "converge",
                    "cluster",
                    "apply",
                    "--context",
                    self.context,
                    "--namespace",
                    self.namespace,
                    "--deployment",
                    self.deployment,
                    "--container",
                    container,
                    "--image",
                    image,
                    "--timeout",
                    self.timeout.to_string(),
                    "--approve",
                    id,
                    "--expires",
                    expires.to_string(),
                    "--yes"
                ])
            }
            return Ok(response(
                "cluster",
                None,
                0,
                data,
                &["review the server dry-run"],
            ));
        }
        let time = now()?;
        if self.approve.as_deref() != Some(&id) || expires <= time || expires > time + 300 {
            return Err(stale());
        }
        let installed = self
            .patch(&current, index, image, false)
            .await
            .map_err(|e| Error(7, format!("verify deployment before retrying: {}", e.1)))?;
        if self.rollout(&installed, self.timeout).await.is_err() {
            self.recover(&installed, index, before).await.map_err(|_| {
                Error(
                    7,
                    format!("inspect {scope}: rollout failed and recovery is unconfirmed"),
                )
            })?;
            return Err(Error(
                6,
                "rollout failed. Previous image restored and verified".into(),
            ));
        }
        data["state"] = json!("rolledOut");
        Ok(response(
            "cluster",
            None,
            0,
            data,
            &["check application health"],
        ))
    }
}
