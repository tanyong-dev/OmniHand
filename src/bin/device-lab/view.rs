//! A separate, per-session local socket. The diagnostics socket remains read-only.
use super::live::directory;
use anyhow::{Context, Result, ensure};
use device_lab::pairing::window::{self, Click, Frame, Input, Outcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Action {
    Video,
    Pointer(window::DesktopEvent),
    Keyboard(window::DesktopKey),
    Status,
    Capture,
    Preview { edge: u32, region: Option<[u32; 4]> },
    Snapshot { native: bool, wait_ms: u16 },
    Click(Click),
    Input(Input),
}
struct Socket(PathBuf);
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn path(id: &str) -> Result<PathBuf> {
    ensure!(window::valid(id), "会话编号无效");
    Ok(directory()?.join(format!("{id}.window")))
}

fn send(s: &mut UnixStream, value: impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(&value)?;
    ensure!(bytes.len() < 4096, "请求过长");
    s.write_all(&(bytes.len() as u16).to_be_bytes())?;
    s.write_all(&bytes)?;
    Ok(())
}
fn receive<T: serde::de::DeserializeOwned>(s: &mut UnixStream) -> Result<T> {
    let mut size = [0; 2];
    s.read_exact(&mut size)?;
    let n = u16::from_be_bytes(size) as usize;
    ensure!((1..4096).contains(&n), "本地请求长度无效");
    let mut data = vec![0; n];
    s.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}
fn png(meta: &Frame, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, meta.width, meta.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    writer.finish()?;
    Ok(data)
}

fn answer(socket: &mut UnixStream, result: Outcome) -> Result<()> {
    let value = match result {
        Outcome::Picture(meta, pixels) => {
            let data = png(&meta, &pixels)?;
            let mut metadata = serde_json::to_value(&meta)?;
            metadata["visualState"] = meta.visual_state(&pixels)?.into();
            send(socket, metadata)?;
            socket.write_all(&data)?;
            return Ok(());
        }
        Outcome::Sent => json!({"sent":true,"message":"已投递，请核对画面"}),
        Outcome::Refused => json!({"error":"操作未执行，请检查窗口焦点、画面和截图有效期"}),
        Outcome::Unavailable => json!({"error":"无法捕获，请确认窗口未锁屏、在前台且支持截图"}),
        Outcome::Uncertain => json!({"error":"操作结果未知，请检查界面，勿自动重试"}),
    };
    send(socket, value)
}
fn pending(s: &mut UnixStream) -> bool {
    send(s, json!({"confirm":true})).is_ok() && matches!(receive::<bool>(s), Ok(true))
}

pub fn start(addr: &str, click: bool, run: Option<&str>) -> Result<()> {
    let id = window::identifier()?;
    let file = path(&id)?;
    window::connect(addr, click, run, |client| {
        let listener = UnixListener::bind(&file)?;
        let _guard = Socket(file);
        listener.set_nonblocking(true)?;
        let status = json!({"sessionId":id,"endpoint":addr,"canRequestClick":click});
        eprintln!("窗口会话 {id} · 按回车结束");
        let mut tick = Instant::now();
        while client.active() {
            if tick.elapsed() >= Duration::from_millis(500) {
                client.ping()?;
                tick = Instant::now();
            }
            let mut socket = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(if run == Some("desktop-control") {
                        3
                    } else {
                        25
                    }));
                    continue;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e).context("窗口本地接入失败"),
            };
            // A paused preview may exit while its request is still in the
            // accept queue. On macOS even setting SO_RCVTIMEO can then fail.
            // Discard just this caller, never the authenticated window session.
            if socket.set_nonblocking(false).is_err()
                || socket
                    .set_read_timeout(Some(Duration::from_millis(750)))
                    .is_err()
                || socket
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .is_err()
            {
                continue;
            }
            let Ok(action) = receive(&mut socket) else {
                continue;
            };
            let result = match action {
                Action::Keyboard(event) => {
                    let sent = run == Some("desktop-control") && client.keyboard(event)?;
                    let _ = send(&mut socket, json!({"sent":sent}));
                    continue;
                }
                Action::Pointer(event) => {
                    let sent = run == Some("desktop-control") && client.pointer(event)?;
                    let _ = send(&mut socket, json!({"sent":sent}));
                    continue;
                }
                Action::Video => {
                    let reply = match client.video_ticket() {
                        Ok(ticket) => json!({"ticket":ticket}),
                        Err(e) => json!({"error":e.to_string()}),
                    };
                    let _ = send(&mut socket, reply);
                    continue;
                }
                Action::Status => {
                    let _ = send(&mut socket, &status);
                    continue;
                }
                Action::Capture => client.capture()?,
                Action::Preview { edge, region } => {
                    match client.preview(edge, region)? {
                        Some((m, data)) => {
                            if send(&mut socket, m).is_ok() {
                                let _ = socket.write_all(&data);
                            }
                        }
                        None => {
                            let _ = send(
                                &mut socket,
                                json!({"error":"预览不可用，请检查前台窗口、锁屏状态或取图范围"}),
                            );
                        }
                    }
                    continue;
                }
                Action::Snapshot { native, wait_ms } => {
                    if wait_ms > window::MAX_WAIT_MS {
                        let _ = send(&mut socket, json!({"error":"等待时间过长"}));
                        continue;
                    }
                    client.snapshot(native, wait_ms)?
                }
                Action::Click(hit) => client.click(hit, || pending(&mut socket))?,
                Action::Input(i) => client.input(i, || pending(&mut socket))?,
            };
            if let Err(e) = answer(&mut socket, result) {
                eprintln!("本地调用已结束 {e}");
            }
        }
        Ok(())
    })
}
fn call(id: &str, action: Action, active: impl FnOnce() -> bool) -> Result<(Value, UnixStream)> {
    let file = path(id)?;
    ensure!(
        file.symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket()),
        "窗口会话已结束"
    );
    let mut s = UnixStream::connect(file).context("无法连接窗口会话")?;
    s.set_write_timeout(Some(Duration::from_secs(1)))?;
    let delay = if matches!(action, Action::Pointer(_) | Action::Keyboard(_)) {
        Duration::from_secs(3)
    } else if matches!(action, Action::Status) {
        Duration::from_millis(400)
    } else {
        Duration::from_secs(32)
    };
    s.set_read_timeout(Some(delay))?;
    send(&mut s, &action)?;
    let mut response: Value = receive(&mut s).context("窗口连接中断，勿自动重试")?;
    if matches!(action, Action::Click(_) | Action::Input(_)) && response["confirm"] == true {
        send(&mut s, active())?;
        response = receive(&mut s).context("操作结果未知，请检查画面，勿自动重试")?;
    }
    if let Some(e) = response["error"].as_str() {
        anyhow::bail!("{e}")
    }
    Ok((response, s))
}
pub fn list() -> Result<Value> {
    let mut sessions = vec![];
    for f in fs::read_dir(directory()?)? {
        let name = f?.file_name();
        if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".window"))
            && let Ok((v, _)) = call(id, Action::Status, || false)
            && v["sessionId"] == id
        {
            sessions.push(v);
        }
    }
    Ok(json!({"sessions":sessions}))
}
pub fn preview(id: &str, edge: u32, region: Option<[u32; 4]>) -> Result<(Value, Vec<u8>)> {
    ensure!(matches!(edge, 640 | 960 | 1280), "预览尺寸无效");
    let (meta, s) = call(id, Action::Preview { edge, region }, || false)?;
    let mut data = Vec::new();
    s.take(window::MAX_JPEG as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= window::MAX_JPEG
            && data.starts_with(&[255, 216])
            && data.ends_with(&[255, 217]),
        "预览帧不完整"
    );
    Ok((meta, data))
}

pub fn video(token: &str, addr: &str, id: &str, edge: u32, fps: u32) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut out = std::io::stdout().lock();
    device_lab::pairing::video::consume(
        token,
        addr,
        edge,
        fps,
        || {
            let (m, _) = call(id, Action::Video, || false)?;
            Ok(m["ticket"].as_str().context("窗口已变化")?.to_owned())
        },
        |info, data| {
            writeln!(
                out,
                "{} {}",
                serde_json::to_string(info)?,
                STANDARD.encode(data)
            )?;
            out.flush()?;
            Ok(())
        },
    )
}
// One acknowledged event at a time. The UI coalesces motion while waiting.
pub fn pointer_feed(id: &str) -> Result<()> {
    use std::io::BufRead;
    use window::{DesktopEvent, MouseAction};
    // Losing focus closes the worker pipe. Release an unfinished drag even
    // if the final acknowledgement could not be written to the console.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Event {
        Mouse(DesktopEvent),
        Key(window::DesktopKey),
    }
    struct DragGuard<'a> {
        id: &'a str,
        held: bool,
    }
    impl Drop for DragGuard<'_> {
        fn drop(&mut self) {
            if self.held {
                let cancel = DesktopEvent {
                    x: 0,
                    y: 0,
                    action: MouseAction::Cancel,
                };
                let _ = call(self.id, Action::Pointer(cancel), || false);
            }
        }
    }
    let mut drag = DragGuard { id, held: false };
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(2048).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        ensure!(line.last() == Some(&b'\n'), "输入事件过长");
        let event = match serde_json::from_slice::<Event>(&line)? {
            Event::Mouse(e) => e,
            Event::Key(key) => {
                let (reply, _) = call(id, Action::Keyboard(key), || false)?;
                out.write_all(if reply["sent"] == true { b"1" } else { b"0" })?;
                out.flush()?;
                continue;
            }
        };
        drag.held |= matches!(event.action, MouseAction::Begin);
        let (reply, _) = call(id, Action::Pointer(event), || false)?;
        drag.held =
            reply["sent"] == true && matches!(event.action, MouseAction::Begin | MouseAction::Drag);
        out.write_all(if reply["sent"] == true { b"1" } else { b"0" })?;
        out.flush()?;
    }
}
pub fn feed(id: &str, edge: u32) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut out = std::io::stdout().lock();
    loop {
        let at = Instant::now();
        let (_, jpeg) = preview(id, edge, None)?;
        writeln!(out, "{}", STANDARD.encode(jpeg))?;
        out.flush()?;
        thread::sleep(Duration::from_millis(66).saturating_sub(at.elapsed()));
    }
}
pub fn capture(id: &str) -> Result<(Value, Vec<u8>)> {
    snapshot(id, false, 0)
}
pub fn snapshot(id: &str, native: bool, wait_ms: u16) -> Result<(Value, Vec<u8>)> {
    ensure!(wait_ms <= window::MAX_WAIT_MS, "等待时间过长");
    let action = if native || wait_ms != 0 {
        Action::Snapshot { native, wait_ms }
    } else {
        Action::Capture
    };
    let (mut v, s) = call(id, action, || false)?;
    let state = v.as_object_mut().and_then(|obj| obj.remove("visualState"));
    let meta: Frame = serde_json::from_value(v.clone())?;
    let edge = if native { 8192 } else { 1280 };
    ensure!(
        window::valid(&meta.frame)
            && (1..=edge).contains(&meta.width)
            && (1..=edge).contains(&meta.height)
            && meta.width * meta.height <= 16_777_216,
        "截图尺寸无效"
    );
    if let Some(state) = state {
        v["visualState"] = state;
    }
    v["native"] = native.into();
    let limit = if native { 52_000_000 } else { 6_000_000 };
    let mut data = vec![];
    s.take(limit + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= limit
            && data.len() >= 33
            && data[16..20] == meta.width.to_be_bytes()
            && data[20..24] == meta.height.to_be_bytes()
            && data.starts_with(b"\x89PNG\r\n\x1a\n")
            && data.ends_with(b"IEND\xaeB\x60\x82"),
        "截图不完整"
    );
    Ok((v, data))
}
pub fn save(id: &str, file: &str, native: bool) -> Result<()> {
    let (meta, data) = snapshot(id, native, if native { 1500 } else { 0 })?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .context("无法创建 PNG，请使用新文件名")?;
    f.write_all(&data)?;
    println!("{meta}");
    Ok(())
}
pub fn click(
    id: &str,
    frame: String,
    x: u32,
    y: u32,
    active: impl FnOnce() -> bool,
) -> Result<Value> {
    let (v, _) = call(id, Action::Click(Click { frame, x, y }), active)?;
    ensure!(v["sent"] == true, "操作结果未知");
    Ok(v)
}

pub fn input(id: &str, input: Input, active: impl FnOnce() -> bool) -> Result<Value> {
    input.action.validate()?;
    let (v, _) = call(id, Action::Input(input), active)?;
    ensure!(v["sent"] == true, "操作结果未知，勿自动重试");
    Ok(v)
}
pub fn input_stdin(id: &str) -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin().lock().take(4096).read_to_end(&mut bytes)?;
    ensure!(bytes.len() < 4096, "操作参数过长");
    let input: Input = serde_json::from_slice(&bytes).context("窗口操作参数错误")?;
    self::input(id, input, || true)
}
