// Host-owned local catalog. No URL, command line, executable path or trust pin on the wire.
mod package;
mod process;
use crate::capabilities::{API, CORE, Policy, REGISTRY, Request};
use anyhow::{Context, Result, ensure};
use package::Package;
use serde_json::{Value, json};
use std::{fs, path::Path};
fn describe(root: &Path, p: &Policy) -> Value {
    let dir = root.join("installed").join(p.id);
    let staged = root.join("catalog").join(p.id).exists();
    let mut row = json!({"id":p.id,"capability":p.capability,"available":false,"installed":dir.exists(),"enabled":false,"tools":[]});
    if dir.exists() {
        if let Ok(package) = Package::load(root, "installed", p) {
            row["version"] = json!(package.version);
            row["available"] = json!(true);
            if package::enabled(&dir.join("enabled")) {
                row["enabled"] = json!(true);
                row["tools"] = json!([p.tool]);
                row["state"] = json!("ready");
            } else {
                row["state"] = json!("disabled");
            }
        } else {
            row["state"] = json!("blocked");
        }
    } else if staged {
        if let Ok(package) = Package::load(root, "catalog", p) {
            row["available"] = json!(true);
            row["state"] = json!("available");
            row["version"] = json!(package.version);
        } else {
            row["state"] = json!("blocked");
        }
    } else {
        row["state"] = json!("missing");
    }
    row
}
pub(crate) fn dispatch(
    root: &Path,
    request: Request,
    ssh: bool,
    check: impl Fn() -> Result<()>,
) -> Result<Value> {
    check()?;
    let id = match &request {
        Request::Capabilities | Request::List => {
            let rows: Vec<_> = REGISTRY.iter().map(|p| describe(root, p)).collect();
            let mut report = json!({"apiVersion":API,"extensions":rows});
            if matches!(request, Request::Capabilities) {
                report["core"] = json!(CORE);
                report["sshConfigured"] = json!(ssh);
                report["platform"] = json!(std::env::consts::OS);
                report["version"] = json!(env!("CARGO_PKG_VERSION"));
            }
            return Ok(report);
        }
        Request::Install { id }
        | Request::Enable { id }
        | Request::Disable { id }
        | Request::Remove { id }
        | Request::Call { id, .. } => id,
    };
    let p = REGISTRY.iter().find(|p| p.id == id).context("未知扩展")?;
    let base = root.join("installed");
    let dir = base.join(p.id);
    let flag = dir.join("enabled");
    match request {
        Request::Install { .. } => {
            ensure!(!dir.try_exists()?, "扩展已安装");
            let pkg = Package::load(root, "catalog", p).context("缺少可信本地扩展包或校验失败")?;
            pkg.install(&base, p, &check)?;
        }
        Request::Enable { .. } => {
            Package::load(root, "installed", p).context("扩展未安装或校验失败")?;
            check()?;
            if !package::enabled(&flag) {
                package::write(&flag, b"1")?;
            }
        }
        Request::Disable { .. } => {
            package::verified_dir(&base, &dir)?;
            crate::pairing::trust::forget(&flag)?;
        }
        Request::Remove { .. } => package::remove(&base, p)?,
        Request::Call { tool, .. } => {
            ensure!(tool == p.tool, "此工具未获授权");
            Package::load(root, "installed", p).context("扩展未安装或校验失败")?;
            ensure!(package::enabled(&flag), "扩展未启用");
            return process::call(&dir, p, check);
        }
        _ => unreachable!(),
    }
    Ok(describe(root, p))
}
#[cfg(test)]
mod tests;
