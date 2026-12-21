//! Bounded structured tool output. Never publish raw infrastructure diagnostics.
use crate::{Error, Result};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

pub async fn invoke(c: &mut Command, timeout: u64, operation: &str) -> Result<Vec<u8>> {
    const MAX: u64 = 4 * 1024 * 1024;
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Error(8, format!("{operation}: {e}")))?;
    let mut stdout = child.stdout.take().unwrap().take(MAX + 1);
    let mut buf = Vec::new();
    let task = async {
        stdout.read_to_end(&mut buf).await?;
        if buf.len() as u64 > MAX {
            return Err(Error(5, format!("{operation} output exceeded 4 MiB")));
        }
        let status = child.wait().await?;
        if !status.success() {
            return Err(Error(5, format!("{operation} failed ({status})")));
        }
        Ok(buf)
    };
    tokio::time::timeout(Duration::from_secs(timeout), task)
        .await
        .map_err(|_| Error(5, format!("{operation} timed out")))?
}
