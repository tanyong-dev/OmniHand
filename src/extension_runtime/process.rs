// One JSON request per process. No listener, shell, persistent session or inherited debug context.
use super::*;
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn call(dir: &Path, p: &Policy, check: impl Fn() -> Result<()>) -> Result<Value> {
    let mut command = Command::new(dir.join(p.entry));
    command
        .current_dir(dir)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        for key in [
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "LOCALAPPDATA",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
    }
    check()?;
    let mut guard = Guard(command.spawn().context("扩展启动失败")?);
    let child = &mut guard.0;
    let bytes = serde_json::to_vec(&json!({"api":API,"tool":p.tool}))?;
    child
        .stdin
        .take()
        .context("扩展输入异常")?
        .write_all(&bytes)?;
    let pipe = child.stdout.take().context("扩展输出异常")?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    thread::Builder::new()
        .name("extension-output".into())
        .spawn(move || {
            let mut data = Vec::new();
            let _ = tx.send(pipe.take(3073).read_to_end(&mut data).map(|_| data));
        })?;
    let start = Instant::now();
    let data = loop {
        check()?;
        ensure!(start.elapsed() < Duration::from_secs(4), "扩展运行超时");
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "扩展异常退出");
            break rx
                .recv_timeout(Duration::from_millis(500))
                .context("扩展未关闭输出")??;
        }
        thread::sleep(Duration::from_millis(15));
    };
    ensure!(data.len() <= 3072, "扩展返回过大");
    let v: Value = serde_json::from_slice(&data).context("扩展输出格式异常")?;
    ensure!(v["api"] == API && v["result"].is_object(), "扩展协议不匹配");
    check()?;
    Ok(json!({"id":p.id,"tool":p.tool,"result":v["result"]}))
}
