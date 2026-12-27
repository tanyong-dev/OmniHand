//! Explicit opt-in for local incident snapshots on an independently approved window.
use super::view;
use anyhow::{Context, Result, ensure};
use device_lab::pairing::lab;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::Write,
    net::SocketAddrV4,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn trigger(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    [
        "device lost",
        "devicelost",
        "webgpu 连接中断",
        "webgpu连接中断",
        "getsupportedextensions",
        "三维场景加载失败",
        "gpu process exited",
        "context lost",
        "context_lost",
        "panic",
        "fatal",
    ]
    .iter()
    .any(|s| line.contains(s))
        || line
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word == "error")
}
fn output(file: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .create_new(true)
        .mode(0o600)
        .write(true)
        .open(file)?)
}
fn screenshot(id: &str, path: &Path) -> Result<()> {
    let (_, data) = view::capture(id)?;
    output(path)?.write_all(&data)?;
    Ok(())
}
struct Events {
    previous: VecDeque<String>,
    after: Option<(File, usize)>,
    last: Option<Instant>,
    count: u8,
    folder: PathBuf,
    window: String,
    workers: Vec<thread::JoinHandle<()>>,
}
impl Events {
    fn line(&mut self, line: &str) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let entry = format!("{now} {line}");
        if let Some((file, left)) = &mut self.after {
            writeln!(file, "{entry}")?;
            *left -= 1;
            if *left == 0 {
                self.after = None;
            }
        }
        if self.count < 3
            && self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
            && trigger(line)
        {
            self.count += 1;
            self.last = Some(Instant::now());
            let base = self.folder.join(format!("event-{}-{now}", self.count));
            let mut file = output(&base.with_extension("log"))?;
            for prev in &self.previous {
                writeln!(file, "{prev}")?;
            }
            writeln!(file, "{entry}")?;
            self.after = Some((file, 10));
            let id = self.window.clone();
            let path = base.with_extension("png");
            eprintln!("已记录异常 {base:?}");
            self.workers
                .push(thread::spawn(move || match screenshot(&id, &path) {
                    Ok(()) => eprintln!("已保存截图 {path:?}"),
                    Err(e) => eprintln!("窗口截图失败，保留日志 {e}"),
                }));
        }
        if self.previous.len() == 15 {
            self.previous.pop_front();
        }
        self.previous.push_back(entry);
        Ok(())
    }
}

pub fn follow(addr: &str, id: &str, folder: &str) -> Result<()> {
    let ip = *addr.parse::<SocketAddrV4>()?.ip();
    let list = view::list()?;
    let v = list["sessions"]
        .as_array()
        .and_then(|a| a.iter().find(|v| v["sessionId"] == id))
        .context("请先配对只读窗口")?;
    let window_addr = v["endpoint"]
        .as_str()
        .context("窗口地址无效")?
        .parse::<SocketAddrV4>()?;
    ensure!(
        window_addr.ip() == &ip && v["canRequestClick"] == false,
        "请选择同一 IP 的只读窗口，核对其属于本次测试"
    );
    let folder = PathBuf::from(folder);
    ensure!(!folder.exists(), "请指定不存在的新目录");
    eprintln!("请确认已配对窗口 {id} 属于这台测试机。事件将保存在 {folder:?}");
    let mut events = Events {
        previous: VecDeque::new(),
        after: None,
        last: None,
        count: 0,
        folder,
        window: id.to_owned(),
        workers: Vec::new(),
    };
    let mut created = false;
    let mut error = None;
    let result = lab::follow(addr, true, |line| {
        println!("[日志] {line}");
        if error.is_some() {
            return;
        }
        if !created {
            if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&events.folder) {
                eprintln!("事件目录创建失败 {e}");
                error = Some(e.into());
                return;
            }
            created = true;
        }
        if let Err(e) = events.line(line) {
            eprintln!("日志片段保存失败 {e}");
            error = Some(e);
        }
    });
    for worker in events.workers {
        let _ = worker.join();
    }
    if let Some(e) = error {
        return Err(e);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_graphics_errors() {
        for s in [
            "WebGPU 连接中断",
            "Cannot read properties of null (reading 'getSupportedExtensions')",
            "[ERROR] failed",
            "GPU device lost",
        ] {
            assert!(trigger(s));
        }
        for s in ["errors: 0", "INFO first frame"] {
            assert!(!trigger(s));
        }
    }
}
