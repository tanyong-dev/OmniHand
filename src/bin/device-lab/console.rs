//! One local endpoint per Mac login. The GUI owns all jobs and is the only
//! process that resolves a device ID to a paired peer and its current channels.
use super::live;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::FileTypeExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Duration,
};

const NAME: &str = "console-v1.ipc";
const REQUEST: u64 = 65536;
const RESPONSE: u64 = 1_048_576;
const WAIT: Duration = Duration::from_secs(3);
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn read_line(input: &mut impl BufRead, limit: u64) -> Result<Value> {
    let mut bytes = Vec::new();
    input.take(limit).read_until(b'\n', &mut bytes)?;
    ensure!(bytes.last() == Some(&b'\n'), "控制台消息过大或中断");
    Ok(serde_json::from_slice(&bytes)?)
}
fn write_line(mut output: impl Write, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    output.write_all(&bytes)?;
    output.flush()?;
    Ok(())
}

// Paired with ConsoleBridge.swift using two private pipes. Serial dispatch keeps
// requests ordered. Never give an abandoned request's reply to the next caller.
pub fn serve() -> Result<()> {
    let dir = live::directory()?;
    let lock = fs::File::open(&dir)?;
    lock.try_lock().context("已有 OmniHand 控制台")?;
    let path = dir.join(NAME);
    if let Ok(meta) = path.symlink_metadata() {
        ensure!(meta.file_type().is_socket(), "控制台路径已被占用");
        fs::remove_file(&path)?;
    }
    let server = UnixListener::bind(&path)?;
    let _cleanup = Cleanup(path);
    server.set_nonblocking(true)?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(reply) = read_line(&mut input, RESPONSE) {
            if tx.send(reply).is_err() {
                break;
            }
        }
    });
    loop {
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Ok(_) => bail!("控制台回复顺序错误"),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        match server.accept() {
            Ok((mut socket, _)) => {
                // A cancelled local caller cannot terminate the shared bridge.
                let wait = Some(Duration::from_secs(1));
                if socket.set_nonblocking(false).is_err()
                    || socket.set_read_timeout(wait).is_err()
                    || socket.set_write_timeout(wait).is_err()
                {
                    continue;
                }
                let Ok(req) = read_line(&mut BufReader::new(&socket), REQUEST) else {
                    continue;
                };
                write_line(io::stdout().lock(), &req)?;
                let Ok(reply) = rx.recv() else { return Ok(()) };
                let _ = write_line(&mut socket, &reply);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub fn call(op: &str, id: &str, file: Option<&str>) -> Result<Value> {
    let path = live::directory()?.join(NAME);
    let mut socket = UnixStream::connect(path).context("请打开新版 Mac OmniHand 控制台")?;
    socket.set_read_timeout(Some(WAIT))?;
    socket.set_write_timeout(Some(WAIT))?;
    let request = json!({"op":op,"id":id,"file":file});
    ensure!(
        serde_json::to_vec(&request)?.len() < REQUEST as usize,
        "请求太长，请改传文件"
    );
    write_line(&mut socket, &request)?;
    let mut reply = read_line(&mut BufReader::new(socket), RESPONSE)
        .context("控制台未响应，请查询状态，勿重复投递")?;
    if let Some(e) = reply["error"].as_str().filter(|s| !s.is_empty()) {
        bail!("{e}")
    }
    if op == "status"
        && let Some(session) = reply["performance"]["sessionId"].as_str()
    {
        reply["metrics"] = match live::snapshot(session) {
            Ok(v) => v,
            Err(e) => json!({"error":e.to_string()}),
        };
    }
    Ok(reply)
}

pub fn window(id: &str, click: bool) -> Result<String> {
    let v = call("window", id, None)?;
    ensure!(!click || v["interactive"] == true, "当前窗口为只读");
    Ok(v["sessionId"].as_str().context("窗口尚未就绪")?.to_owned())
}
