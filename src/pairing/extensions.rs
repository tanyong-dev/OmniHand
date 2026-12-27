use super::*;
use crate::capabilities::Request;
#[cfg(unix)]
use serde_json::Value;
pub(super) const SCOPE: &[u8] = b"device-lab/extensions/v1";

#[cfg(unix)]
pub fn request(token: &str, address: &str, op: Request) -> Result<Value> {
    let mut s = hub::mac::open_token(token, address, SCOPE)?;
    s.send(&serde_json::to_vec(&op)?)?;
    let reply: Value = serde_json::from_slice(&s.recv()?)?;
    if let Some(error) = reply["error"].as_str() {
        bail!("{}", error)
    }
    Ok(reply)
}
#[cfg(any(windows, test))]
pub(super) fn host(
    lane: hub::Lane,
    dir: &std::path::Path,
    ssh: bool,
    tx: &mpsc::Sender<desktop::Event>,
) -> Result<()> {
    let mut s = lane.accept()?;
    let op: Request = serde_json::from_slice(&s.recv()?)?;
    let action = match op {
        Request::Capabilities | Request::List => None,
        Request::Install { .. } => Some("安装"),
        Request::Enable { .. } => Some("启用"),
        Request::Disable { .. } => Some("停用"),
        Request::Remove { .. } => Some("卸载"),
        Request::Call { .. } => Some("调用"),
    };
    let result = crate::extension_runtime::dispatch(dir, op, ssh, || {
        if let Transport::Stream(lane) = &s.io {
            lane.check()
        } else {
            bail!("需要设备连接")
        }
    });
    if let Some(action) = action {
        let outcome = if result.is_ok() { "完成" } else { "失败" };
        let _ = tx.send(desktop::Event::Extension(format!("扩展{action}{outcome}")));
    }
    let reply = result.unwrap_or_else(|e| serde_json::json!({"error":e.to_string()}));
    let bytes = serde_json::to_vec(&reply)?;
    ensure!(bytes.len() <= MAX_REPORT, "扩展响应过大");
    s.send(&bytes)
}
