//! Narrow test-run protocol. The controller selects an entry by catalog name.
//! The host resolves packages locally, never accepts a program path or arguments.
use serde::{Deserialize, Serialize};

pub(super) const SCOPE: &[u8] = b"device-lab/test-project/v1";
pub(super) const WINDOW: &[u8] = b"device-lab/test-window/v1";

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Command {
    Apps,
    Run { app: String },
    RunPinned { app: String, sha256: String },
    Status,
    Stop { run: String },
}

#[cfg(unix)]
pub fn request(token: &str, addr: &str, cmd: Command) -> anyhow::Result<serde_json::Value> {
    use anyhow::{Context, ensure};
    let mut s = super::hub::mac::open_token(token, addr, SCOPE)?;
    let data = serde_json::to_vec(&cmd)?;
    ensure!(data.len() <= 1024, "应用标识太长");
    s.send(&data)?;
    let v: serde_json::Value = serde_json::from_slice(
        &s.recv()
            .context("项目请求中断，请查询运行状态，勿重复启动")?,
    )?;
    if let Some(e) = v["error"].as_str() {
        anyhow::bail!("{e}")
    }
    Ok(v)
}
