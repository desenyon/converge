//! Stdio JSON-RPC. The server binds its root once and requires an operator grant for execution.
use crate::{plan::Policy, problem, read};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
};
const TOOLS: [(&str, &str, &str); 10] = [
    (
        "get_artifact",
        "artifact",
        "Retrieve an event reference from a verification report",
    ),
    (
        "review_package_change",
        "review",
        "Inspect package changes and approval drift without executing code",
    ),
    (
        "get_package_history",
        "history",
        "Read package proposals, installs and interrupted changes",
    ),
    (
        "get_context",
        "context",
        "Orient yourself in this checkout without running code",
    ),
    (
        "discover_repository",
        "inspect",
        "Read package, task and infrastructure evidence",
    ),
    ("list_diagnostics", "check", "Read static evidence issues"),
    (
        "get_change_impact",
        "impact",
        "Find a package, image or service's direct consumers",
    ),
    (
        "create_repair_plan",
        "plan",
        "Preview an isolated task plan without saving it",
    ),
    ("list_plans", "plans", "List saved local plans"),
    (
        "get_verification_report",
        "resume",
        "Read progress, drift and the next step for a saved plan",
    ),
];
fn schema(op: &str) -> Value {
    let mut properties = json!({});
    let mut required = vec![];
    match op {
        "impact" | "resume" | "review" | "artifact" => {
            let k = if op == "impact" { "subject" } else { "id" };
            required.push(k);
            properties[k] = json!({"type":"string","minLength":1})
        }
        "plan" => {
            properties = json!({"goal":{"enum":["verify","test","update","build","research"]},"project":{"type":"string"},"then":{"type":"array","items":{"enum":["verify","test","build"]}},"online":{"type":"boolean"},"timeout":{"type":"integer","minimum":1,"maximum":3600}})
        }
        _ => {}
    }
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}
async fn invoke(root: &Path, p: &Value, grant: Option<&str>) -> Option<Value> {
    if p["name"] == "run_approved_plan" {
        let key = grant?;
        let args = p["arguments"].as_object()?;
        if args.len() != 1 {
            return None;
        }
        let id = args.get("id")?.as_str()?;
        let v = match crate::grant::consume(root, key, id) {
            Ok(()) => crate::run(root, id, true, false, false, false)
                .await
                .unwrap_or_else(problem),
            Err(e) => problem(e),
        };
        return Some(result(v));
    }
    let (_, op, _) = TOOLS.iter().find(|(name, _, _)| p["name"] == *name)?;
    let args = p.get("arguments").cloned().unwrap_or(json!({}));
    let shape = schema(op);
    if args
        .as_object()?
        .keys()
        .any(|k| shape["properties"].get(k).is_none())
    {
        return None;
    }
    let subject = match *op {
        "impact" => args["subject"].as_str().filter(|s| !s.is_empty())?,
        "resume" | "review" | "artifact" => args["id"].as_str().filter(|s| !s.is_empty())?,
        _ => "",
    };
    let policy = if *op == "plan" {
        if args
            .get("timeout")
            .is_some_and(|v| v.as_u64().is_none_or(|t| !(1..=3600).contains(&t)))
        {
            return None;
        }
        serde_json::from_value(args.clone()).ok()?
    } else {
        Policy::default()
    };
    let v = read(root, op, subject, policy, false).unwrap_or_else(problem);
    Some(result(v))
}
fn result(v: Value) -> Value {
    json!({"isError":v["exitCode"].as_u64().unwrap_or(10)>1,"structuredContent":v,"content":[{"type":"text","text":v.to_string()}]})
}
pub async fn serve(root: &Path, grant: Option<String>) -> io::Result<()> {
    const MAX_FRAME: u64 = 1024 * 1024;
    let mut compatible = false;
    let mut reader = io::stdin().lock();
    let mut line = Vec::new();
    let mut stdout = io::stdout().lock();
    loop {
        line.clear();
        let n = (&mut reader)
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n as u64 > MAX_FRAME {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            writeln!(
                stdout,
                "{}",
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request exceeds 1 MiB"}})
            )?;
            stdout.flush()?;
            continue;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
            writeln!(
                stdout,
                "{}",
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
            )?;
            continue;
        };
        if msg.get("id").is_none() {
            continue;
        }
        let method = msg["method"].as_str().unwrap_or("");
        let result = match method {
            "initialize"
                if msg["jsonrpc"] == "2.0" && (msg["id"].is_string() || msg["id"].is_i64()) =>
            {
                let version = msg["params"]["protocolVersion"].as_str().filter(|v| {
                    matches!(
                        *v,
                        "2025-03-26" | "2025-06-18" | "2024-11-05" | "2025-11-25"
                    )
                });
                compatible = version.is_some();
                let version = version.unwrap_or("2025-11-25");
                Some(
                    json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"converge","version":env!("CARGO_PKG_VERSION")}}),
                )
            }
            "ping" => Some(json!({})),
            "tools/list" => {
                let mut tools=TOOLS.iter().map(|(name,op,desc)|json!({"name":name,"description":desc,"inputSchema":schema(op),"annotations":{"readOnlyHint":true}})).collect::<Vec<_>>();
                if grant.is_some() && compatible {
                    tools.push(json!({"name":"run_approved_plan","description":"Consume a one-use offline plan grant","inputSchema":schema("resume"),"annotations":{"readOnlyHint":false}}))
                }
                Some(json!({"tools":tools}))
            }
            "tools/call"
                if msg["jsonrpc"] == "2.0" && (msg["id"].is_string() || msg["id"].is_i64()) =>
            {
                invoke(
                    root,
                    &msg["params"],
                    grant.as_deref().filter(|_| compatible),
                )
                .await
            }
            _ => None,
        };
        let mut reply = json!({"jsonrpc":"2.0","id":msg["id"]});
        if let Some(value) = result {
            reply["result"] = value
        } else {
            reply["error"] = json!({"code":if method=="tools/call"{-32602}else{-32601},"message":"Unknown method, tool or invalid arguments"})
        }
        writeln!(stdout, "{reply}")?;
        stdout.flush()?
    }
    Ok(())
}
