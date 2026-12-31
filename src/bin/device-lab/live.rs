//! Local read-only snapshots. No commands flow from this socket to the agent.
use anyhow::{Context, Result, ensure};
use device_lab::{DeviceInfo, metrics::Sample, pairing};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FRESH: Duration = Duration::from_secs(3);
const LIMIT: u64 = 16 * 1024;
const IO_WAIT: Duration = Duration::from_millis(250);

pub(super) fn directory() -> Result<PathBuf> {
    let dir = std::env::home_dir()
        .context("无法确定当前用户目录")?
        .join(".device-lab");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o077 == 0,
        "~/.device-lab 必须是当前用户独占的目录（0700）"
    );
    Ok(dir)
}

fn socket_path(dir: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "会话编号无效"
    );
    Ok(dir.join(format!("{id}.sock")))
}

struct Endpoint {
    listener: UnixListener,
    path: PathBuf,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Endpoint {
    fn open(dir: &Path, id: &str) -> Result<Self> {
        let path = socket_path(dir, id)?;
        let endpoint = Self {
            listener: UnixListener::bind(&path)?,
            path,
        };
        endpoint.listener.set_nonblocking(true)?;
        Ok(endpoint)
    }

    fn publish(&self, rx: mpsc::Receiver<(Instant, Vec<u8>)>) -> Result<()> {
        let mut latest = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(data) => latest = Some(data),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => (),
            }
            for _ in 0..4 {
                match self.listener.accept() {
                    Ok((mut socket, _)) => {
                        if let Some((when, bytes)) = &latest
                            && when.elapsed() < FRESH
                            && socket.set_nonblocking(false).is_ok()
                            && socket.set_write_timeout(Some(IO_WAIT)).is_ok()
                        {
                            let _ = socket.write_all(bytes);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Window(VecDeque<(Instant, Sample)>);

impl Window {
    fn record(&mut self, now: Instant, sample: Sample) -> Value {
        while self
            .0
            .front()
            .is_some_and(|(start, _)| now.duration_since(*start) >= Duration::from_secs(30))
            || self.0.len() >= 30
        {
            self.0.pop_front();
        }
        self.0.push_back((now, sample));
        let mut samples = self.0.iter().map(|(_, s)| s);
        json!({
            "samples":self.0.len(),
            "spanMs":now.duration_since(self.0[0].0).as_millis(),
            "peakCpuPercent":samples.clone().filter_map(|s|s.cpu_percent).reduce(f32::max),
            "peakUsedBytes":samples.clone().map(|s|s.used_bytes).max(),
            "changeUsedBytes":samples.next_back().unwrap().used_bytes as i128 - self.0[0].1.used_bytes as i128
        })
    }
}

// Local console preview, without a listener or session registration.
pub fn local() -> Result<()> {
    let info = DeviceInfo::local()?;
    let mut sampler = device_lab::metrics::Sampler::new()?;
    let mut output = io::stdout().lock();
    loop {
        thread::sleep(Duration::from_secs(1));
        let sample = sampler.read();
        writeln!(output, "{}", json!({"device":info, "current":sample}))?;
        output.flush()?;
    }
}

pub fn start(addr: &str, as_json: bool) -> Result<()> {
    let mut random = [0u8; 12];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("无法生成会话编号"))?;
    let id = random
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let dir = directory()?;
    let (tx, rx) = mpsc::sync_channel(1);
    let mut server = None;
    let mut receiver = Some(rx);
    let mut window = Window::default();
    let mut index = 0;
    let result = pairing::watch(addr, |info: &DeviceInfo, sample: Sample| {
        if server.is_none() {
            let endpoint = Endpoint::open(&dir, &id)?;
            let rx = receiver.take().context("会话接收端已启动")?;
            server = Some(thread::spawn(move || endpoint.publish(rx)));
            eprintln!("已连接 {info} · 会话 {id} · 按回车断开");
        }
        index += 1;
        let now = Instant::now();
        if !as_json {
            println!("#{index}  {sample}");
        }
        let payload = json!({
            "sessionId":id, "endpoint":addr, "device":info, "sequence":index,
            "receivedAtMs":SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
            "current":sample, "last30s":window.record(now,sample)
        });
        if as_json {
            writeln!(io::stdout().lock(), "{payload}")?;
        }
        tx.send((now, serde_json::to_vec(&payload)?))
            .context("本地会话已关闭")?;
        Ok(())
    });
    drop(tx);
    if let Some(handle) = server {
        handle
            .join()
            .map_err(|_| anyhow::anyhow!("本地会话异常"))??;
    }
    result
}

fn read(dir: &Path, id: &str) -> Result<Value> {
    let path = socket_path(dir, id)?;
    ensure!(
        path.symlink_metadata()?.file_type().is_socket(),
        "会话文件类型错误"
    );
    let socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(IO_WAIT))?;
    let mut buf = Vec::new();
    socket.take(LIMIT + 1).read_to_end(&mut buf)?;
    ensure!(!buf.is_empty() && buf.len() as u64 <= LIMIT, "没有新鲜采样");
    let value: Value = serde_json::from_slice(&buf)?;
    ensure!(value["sessionId"] == id, "会话编号不匹配");
    Ok(value)
}

pub fn snapshot(id: &str) -> Result<Value> {
    let dir = directory()?;
    socket_path(&dir, id)?;
    read(&dir, id).map_err(|_| anyhow::anyhow!("会话已结束或超过 3 秒没有新数据，请重新列出会话"))
}

pub fn list() -> Result<Value> {
    let dir = directory()?;
    let mut sessions = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let name = entry?.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".sock")) else {
            continue;
        };
        if let Ok(v) = read(&dir, id) {
            sessions.push(json!({"sessionId":id,"endpoint":v["endpoint"],"device":v["device"]}));
        }
    }
    Ok(json!({"sessions":sessions}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_ids_never_form_a_socket_path() {
        let dir = Path::new("/tmp");
        for id in [
            "",
            ".",
            "../socket",
            "/etc/passwd",
            "1234567890abcdef1234567/",
            "1234567890abcdef123456789",
        ] {
            assert!(socket_path(dir, id).is_err());
        }
    }

    #[test]
    fn statistics_expire_and_memory_change_can_be_negative() {
        let mut window = Window::default();
        let now = Instant::now();
        let sample = |cpu, mem| Sample {
            dedicated_used_bytes: None,
            cpu_percent: cpu,
            used_bytes: mem,
            total_bytes: 1024,
            gpus: vec![],
        };
        window.record(now, sample(Some(88.0), 555));
        let v = window.record(now + Duration::from_secs(29), sample(Some(20.0), 33));
        assert_eq!(v["samples"], 2);
        assert_eq!(v["peakCpuPercent"], 88.0);
        assert_eq!(v["changeUsedBytes"], -522);
        let v = window.record(now + Duration::from_secs(30), sample(None, 44));
        assert_eq!(v["samples"], 2);
        assert_eq!(v["peakCpuPercent"], 20.0);
        assert_eq!(v["peakUsedBytes"], 44);
        assert_eq!(v["changeUsedBytes"], 11);
        let v = window.record(now + Duration::from_secs(60), sample(None, 88));
        assert_eq!(v["samples"], 1);
        assert!(v["peakCpuPercent"].is_null());
    }
}
