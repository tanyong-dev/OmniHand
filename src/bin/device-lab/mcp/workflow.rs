use super::{CallToolResult, Command, ContentBlock, Value, console, json, project_call};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashSet};

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LockWindow {
    pub device_id: String,
    pub locked: bool,
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Replay {
    device_id: String,
    back_ms: u32,
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    device_ids: Vec<String>,
    /// Exact registered test ZIP or digest entry on all hosts.
    app: String,
    /// SHA-256 of the identical ZIP to run on every host.
    sha256: String,
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    pub device_ids: Vec<String>,
}

pub(super) async fn replay(d: Replay) -> CallToolResult {
    let result = tokio::task::spawn_blocking(move || -> Result<_> {
        ensure!(d.back_ms <= 30000, "超出回放范围");
        let mut v = console::call("replay", &d.device_id, Some(&d.back_ms.to_string()))?;
        let image = v
            .as_object_mut()
            .and_then(|o| o.remove("jpeg"))
            .context("没有回放画面")?;
        Ok(vec![
            ContentBlock::text(v.to_string()),
            ContentBlock::image(image.as_str().context("缺少图片")?.to_owned(), "image/jpeg"),
        ])
    })
    .await;
    match result {
        Ok(Ok(v)) => CallToolResult::success(v),
        Ok(Err(e)) => CallToolResult::structured_error(json!({"error":e.to_string()})),
        Err(_) => CallToolResult::structured_error(json!({"error":"读取回放失败"})),
    }
}

pub(super) fn windows(id: &str) -> Result<Value> {
    let link = console::call("project", id, None)?;
    device_lab::pairing::focus::windows(
        link["token"].as_str().context("连接无效")?,
        link["address"].as_str().context("地址无效")?,
    )
}
fn managed(id: &str) -> Value {
    project_call(id, Command::Status).unwrap_or_else(|e| json!({"error":e.to_string()}))
}
pub(super) fn processes(id: &str) -> Result<Value> {
    let view = windows(id).unwrap_or_else(|e| json!({"error":e.to_string()}));
    let mut items = BTreeMap::<u64, Value>::new();
    for w in view["windows"].as_array().into_iter().flatten() {
        let pid = w["pid"].as_u64().context("无效进程")?;
        let group = items
            .entry(pid)
            .or_insert_with(|| json!({"pid":pid,"exe":w["exe"],"windows":[]}));
        group["windows"].as_array_mut().unwrap().push(w.clone());
    }
    let mut run = managed(id);
    if let Some(obj) = run.as_object_mut() {
        obj.remove("output");
    }
    Ok(
        json!({"processes":items.into_values().collect::<Vec<_>>(),"totalWindows":view["count"],"windowError":view["error"],"managed":run}),
    )
}
pub(super) fn logs(id: &str) -> Result<Value> {
    let v = console::call("status", id, None)?;
    Ok(json!({"deviceId":id,"file":v["logs"],"managed":managed(id)}))
}
pub(super) fn status(id: &str) -> Result<Value> {
    let v = console::call("status", id, None)?;
    Ok(
        json!({"connected":v["connected"],"metrics":v["metrics"],"appReportedFps":v["appReportedFps"],"replay":v["replay"],"run":managed(id)}),
    )
}
impl Batch {
    pub(super) fn launch(self) -> Result<Value> {
        ensure!(
            !self.app.trim().is_empty()
                && self.app.len() <= 150
                && self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "请提供登记的测试包名和 SHA-256"
        );
        parallel(&self.device_ids, |id| {
            project_call(
                id,
                Command::RunPinned {
                    app: self.app.clone(),
                    sha256: self.sha256.clone(),
                },
            )
        })
    }
}
pub(super) fn parallel(
    ids: &[String],
    task: impl Fn(&str) -> Result<Value> + Sync,
) -> Result<Value> {
    ensure!(
        (2..=8).contains(&ids.len())
            && ids.iter().all(|id| !id.trim().is_empty())
            && ids.iter().collect::<HashSet<_>>().len() == ids.len(),
        "请选择 2 至 8 台不同的设备"
    );
    std::thread::scope(|scope| {
        let jobs: Vec<_> = ids
            .iter()
            .map(|id| (id, scope.spawn(|| task(id))))
            .collect();
        let results: Vec<_> = jobs
            .into_iter()
            .map(|(id, h)| match h.join() {
                Ok(Ok(v)) => json!({"deviceId":id,"result":v}),
                Ok(Err(e)) => json!({"deviceId":id,"error":e.to_string()}),
                Err(_) => json!({"deviceId":id,"error":"状态未知，请查看运行记录，勿重复启动"}),
            })
            .collect();
        Ok(json!({"devices":results}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_is_concurrent_ordered_and_never_replayed() {
        let ids = ["one".into(), "two".into()];
        let barrier = std::sync::Barrier::new(2);
        let v = parallel(&ids, |id| {
            barrier.wait();
            ensure!(id == "two", "断线");
            Ok(json!("ok"))
        })
        .unwrap();
        assert_eq!(v["devices"][0]["error"], "断线");
        assert_eq!(v["devices"][1]["result"], "ok");
        assert!(parallel(&["one".into(), "one".into()], |_| panic!()).is_err());
        assert!(parallel(&vec!["x".into(); 9], |_| panic!()).is_err());
    }
}
