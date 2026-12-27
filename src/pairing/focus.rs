//! Requests are scoped to an approved workspace, independent of the ZIP catalog.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub(super) const FIND: &[u8] = b"device-lab/find-app/v1";
pub(super) const WINDOW: &[u8] = b"device-lab/app-window/v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub name: String,
    pub pid: Option<u32>,
    pub candidate: Option<String>,
}
impl Query {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty()
                && self.name.len() <= 384
                && !self.name.chars().any(char::is_control)
                && self.pid != Some(0),
            "请指定应用名、程序文件名或窗口标题"
        );
        ensure!(
            self.candidate.as_deref().is_none_or(super::window::valid),
            "候选标识无效"
        );
        Ok(())
    }
}

#[cfg(unix)]
pub fn windows(token: &str, addr: &str) -> Result<serde_json::Value> {
    let mut s = super::hub::mac::open_token(token, addr, FIND)?;
    s.send(b"list")?;
    let len = u32::from_be_bytes(s.recv()?.as_slice().try_into()?) as usize;
    ensure!((1..=128 * 1024).contains(&len), "窗口列表过长");
    let mut data = Vec::with_capacity(len);
    while data.len() < len {
        let block = s.recv()?;
        ensure!(
            block.len() == crate::MAX_REPORT.min(len - data.len()),
            "列表分块无效"
        );
        data.extend(block);
    }
    let list: serde_json::Value = serde_json::from_slice(&data)?;
    ensure!(
        list["windows"].as_array().is_some_and(|r| r.len() <= 64),
        "窗口列表无效"
    );
    Ok(list)
}
#[cfg(unix)]
pub fn resolve(token: &str, addr: &str, q: Query) -> Result<serde_json::Value> {
    q.validate()?;
    call(token, addr, FIND, &q)
}
#[cfg(unix)]
fn call(token: &str, addr: &str, scope: &[u8], q: &impl Serialize) -> Result<serde_json::Value> {
    let mut s = super::hub::mac::open_token(token, addr, scope)?;
    s.send(&serde_json::to_vec(&q)?)?;
    let reply: serde_json::Value = serde_json::from_slice(&s.recv()?)?;
    if let Some(msg) = reply["error"].as_str() {
        anyhow::bail!("{msg}")
    }
    Ok(reply)
}

pub(super) const MANAGE: &[u8] = b"device-lab/manage-app/v1";

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Command {
    Open { name: String },
    Close { app_id: String },
}
impl Command {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Open { name } => ensure!(
                !name.is_empty()
                    && name.len() <= 255
                    && name == name.trim()
                    && !name.starts_with(['.', '-'])
                    && !name.ends_with('.')
                    && !name
                        .chars()
                        .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)),
                "请使用应用名称，不接受命令、路径或网址"
            ),
            Self::Close { app_id } => ensure!(super::window::valid(app_id), "应用标识无效"),
        }
        Ok(())
    }
}

#[cfg(unix)]
pub fn manage(token: &str, addr: &str, request: Command) -> Result<serde_json::Value> {
    request.validate()?;
    call(token, addr, MANAGE, &request)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_accepts_names_only() {
        for name in [
            "",
            "  ",
            "../a.exe",
            r"D:\test.exe",
            "https://example",
            "--open",
            "a\nb",
            "*.exe",
        ] {
            assert!(Command::Open { name: name.into() }.validate().is_err());
        }
        for name in ["Visual Studio Code", "示例", "DemoApp.exe"] {
            Command::Open { name: name.into() }.validate().unwrap();
        }
        assert!(
            serde_json::from_str::<Command>(r#"{"action":"open","name":"demo","args":"--other"}"#)
                .is_err()
        );
    }
}
