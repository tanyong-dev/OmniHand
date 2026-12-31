//! Window sessions, desktop viewing and a separate host-enabled desktop pointer scope.
use super::{SETUP, Session, address, cancellable, prompt};
use crate::MAX_REPORT;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, IsTerminal},
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

mod input;
pub use input::{Gesture, Input, Key};
#[cfg(any(windows, test))]
pub(super) mod agent;
#[cfg(windows)]
pub use agent::share;

const LIMIT: Duration = Duration::from_secs(600);
const EDGE: u32 = 1280;
pub const MAX_WAIT_MS: u16 = 10_000;
const MAX_PIXELS: u32 = 16_777_216;
pub(super) const DESKTOP: &[u8] = b"device-lab/desktop-view/v1";
pub(super) const DESKTOP_CONTROL: &[u8] = b"device-lab/desktop-input/v2";
const START: &[u8] = b"window.start";
const READY: &[u8] = b"window.ready";

pub fn identifier() -> Result<String> {
    let mut bytes = [0; 12];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("无法生成随机编号"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub fn valid(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn scope(click: bool) -> &'static [u8] {
    if click {
        b"device-lab/window/click/v1"
    } else {
        b"device-lab/window/view/v1"
    }
}

fn pair(stream: TcpStream, client: bool, click: bool) -> Result<Session> {
    eprintln!("对端 {}", stream.peer_addr()?);
    let access = if click {
        "可请求单击，每次由 Windows 用户确认。"
    } else {
        "仅截图。"
    };
    Session::scoped(stream, client, scope(click), |code, deadline| {
        prompt(
            code,
            deadline,
            &format!(
                "分享选定窗口，最长 10 分钟。Mac 同一账户程序及 MCP 可查看和保存画面。{access}"
            ),
        )
    })
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Click {
    pub frame: String,
    pub x: u32,
    pub y: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Request {
    Video,
    Pointer(DesktopEvent),
    Keyboard(DesktopKey),
    Ping,
    Capture,
    Preview { edge: u32, region: Option<[u32; 4]> },
    Snapshot { native: bool, wait_ms: u16 },
    Click(Click),
    Input(Input),
    Commit(String),
    Cancel,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Response {
    Ticket(String),
    Pong,
    Frame(Frame, usize),
    Jpeg(Preview, usize),
    Approved(String),
    Sent,
    Refused,
    Unavailable,
    Uncertain,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub frame: String,
    pub width: u32,
    pub height: u32,
}
impl Frame {
    fn size(&self, native: bool) -> Result<usize> {
        let edge = if native { 8192 } else { EDGE };
        ensure!(
            valid(&self.frame)
                && (1..=edge).contains(&self.width)
                && (1..=edge).contains(&self.height)
                && self.width * self.height <= MAX_PIXELS,
            "图片参数无效"
        );
        Ok((self.width * self.height * 3) as usize)
    }
    /// A hint about visible detail, never proof that a page or its data has loaded.
    pub fn visual_state(&self, rgb: &[u8]) -> Result<&'static str> {
        ensure!(self.size(true)? == rgb.len(), "截图尺寸不匹配");
        let w = self.width as usize;
        let h = self.height as usize;
        let mut textured = 0;
        let mut central = 0usize;
        let mut rows = [0usize; 32];
        let mut columns = [0usize; 48];
        // Ignore flat fills, gentle gradients and hard edges between otherwise empty panels.
        for (row, row_count) in rows.iter_mut().enumerate() {
            let y = (row * 2 + 1) * h / 64;
            for (col, col_count) in columns.iter_mut().enumerate() {
                let x = (col * 2 + 1) * w / 96;
                let base = 3 * (w * y + x);
                let next =
                    3 * (w * (y + (h / 128).max(1)).min(h - 1) + (x + (w / 192).max(1)).min(w - 1));
                if (0..3).any(|i| rgb[base + i].abs_diff(rgb[next + i]) > 14) {
                    textured += 1;
                    if (6..26).contains(&row) && (6..42).contains(&col) {
                        central += 1;
                        *row_count += 1;
                        *col_count += 1;
                    }
                }
            }
        }
        Ok(if textured < 18 {
            "sparse"
        } else if central < 14
            || central.saturating_sub(
                rows.into_iter().max().unwrap() + columns.into_iter().max().unwrap(),
            ) < 6
        {
            "partial"
        } else {
            "content"
        })
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Preview {
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
    region: Option<[u32; 4]>,
}
pub const MAX_JPEG: usize = 6 * 1024 * 1024;
impl Preview {
    fn new(w: u32, h: u32, edge: u32, region: Option<[u32; 4]>) -> Result<Self> {
        ensure!(
            (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= MAX_PIXELS,
            "来源尺寸无效"
        );
        ensure!(matches!(edge, 640 | 960 | 1280), "画质无效");
        let (width, height) = if let Some([x, y, a, b]) = region {
            ensure!(
                (1..=2048).contains(&a)
                    && (1..=2048).contains(&b)
                    && x < w
                    && y < h
                    && a <= w - x
                    && b <= h - y,
                "局部区域越界或超过 2048 像素"
            );
            (a, b)
        } else {
            let span = w.max(h).max(edge);
            ((w * edge / span).max(1), (h * edge / span).max(1))
        };
        Ok(Self {
            width,
            height,
            source_width: w,
            source_height: h,
            region,
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Move,
    Click,
    Right,
    Begin,
    Drag,
    End,
    Cancel,
    Wheel(i16),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopEvent {
    pub x: u16,
    pub y: u16,
    pub action: MouseAction,
}

impl DesktopEvent {
    fn valid(self) -> bool {
        match self.action {
            MouseAction::Wheel(ticks) => matches!(ticks,-12..=-1|1..=12),
            _ => true,
        }
    }
}

/// A committed text fragment or a complete keystroke. Never transmit a
/// standalone modifier that could remain depressed across disconnections.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum DesktopKey {
    Text { text: String },
    Stroke { vk: u16, mods: u8 },
}
impl DesktopKey {
    fn valid(&self) -> bool {
        match self {
            Self::Text { text } => {
                !text.is_empty()
                    && text.encode_utf16().count() <= 256
                    && !text.chars().any(char::is_control)
            }
            Self::Stroke { vk, mods } => {
                *mods <= 7
                    && matches!(*vk,
                8 | 9 | 13 | 27 | 32..=40 | 45..=46 | 48..=57 | 65..=90 |
                112..=123 | 186..=192 | 219..=222)
            }
        }
    }
}

#[test]
fn desktop_keyboard_validation() {
    let text = |s: &str| DesktopKey::Text { text: s.into() }.valid();
    assert!(text("中文🧪"));
    assert!(!text("") && !text("a\nb") && !text(&"🧪".repeat(129)));
    assert!(DesktopKey::Stroke { vk: 65, mods: 3 }.valid());
    assert!(!DesktopKey::Stroke { vk: 17, mods: 0 }.valid());
    assert!(!DesktopKey::Stroke { vk: 65, mods: 8 }.valid());
    assert!(serde_json::from_str::<DesktopKey>(r#"{"text":"a","vk":65,"mods":0}"#).is_err());
}

pub enum Outcome {
    Picture(Frame, Vec<u8>),
    Sent,
    Refused,
    Unavailable,
    Uncertain,
}
pub struct Client<'a> {
    session: Session,
    until: Instant,
    stop: &'a AtomicBool,
    click: bool,
}
impl Client<'_> {
    fn request(&mut self, r: Request, seconds: u64) -> Result<Response> {
        self.session.until = self
            .until
            .min(Instant::now() + Duration::from_secs(seconds));
        self.session.send(&serde_json::to_vec(&r)?)?;
        Ok(serde_json::from_slice(&self.session.recv()?)?)
    }
    pub fn ping(&mut self) -> Result<()> {
        if !self.session.direct() {
            self.until = Instant::now() + LIMIT;
        }
        ensure!(
            matches!(self.request(Request::Ping, 5)?, Response::Pong),
            "心跳失败"
        );
        Ok(())
    }
    pub fn active(&self) -> bool {
        Instant::now() < self.until && !self.stop.load(Ordering::Acquire)
    }
    pub fn pointer(&mut self, event: DesktopEvent) -> Result<bool> {
        ensure!(event.valid() && self.active(), "无效的桌面事件");
        Ok(matches!(
            self.request(Request::Pointer(event), 2)?,
            Response::Sent
        ))
    }
    pub fn keyboard(&mut self, event: DesktopKey) -> Result<bool> {
        if !event.valid() || !self.active() {
            return Ok(false);
        }
        Ok(matches!(
            self.request(Request::Keyboard(event), 2)?,
            Response::Sent
        ))
    }
    pub fn video_ticket(&mut self) -> Result<String> {
        match self.request(Request::Video, 5)? {
            Response::Ticket(id) if valid(&id) => Ok(id),
            _ => anyhow::bail!("窗口暂不支持视频"),
        }
    }
    pub fn preview(
        &mut self,
        edge: u32,
        region: Option<[u32; 4]>,
    ) -> Result<Option<(Preview, Vec<u8>)>> {
        let (m, n) = match self.request(Request::Preview { edge, region }, 10)? {
            Response::Jpeg(m, n) => (m, n),
            Response::Unavailable => return Ok(None),
            _ => anyhow::bail!("预览响应异常"),
        };
        let expected = Preview::new(m.source_width, m.source_height, edge, region)?;
        ensure!(
            m.width == expected.width
                && m.height == expected.height
                && m.region == region
                && (4..=MAX_JPEG).contains(&n),
            "预览尺寸无效"
        );
        let mut data = Vec::with_capacity(n);
        while data.len() < n {
            let block = self.session.recv()?;
            ensure!(
                block.len() == MAX_REPORT.min(n - data.len()),
                "预览分块无效"
            );
            data.extend(block);
        }
        ensure!(
            data.starts_with(&[255, 216]) && data.ends_with(&[255, 217]),
            "预览帧损坏"
        );
        Ok(Some((m, data)))
    }
    pub fn capture(&mut self) -> Result<Outcome> {
        self.snapshot(false, 0)
    }
    pub fn snapshot(&mut self, native: bool, wait_ms: u16) -> Result<Outcome> {
        ensure!(wait_ms <= MAX_WAIT_MS, "等待时间过长");
        let request = if native || wait_ms > 0 {
            Request::Snapshot { native, wait_ms }
        } else {
            Request::Capture
        };
        let (meta, size) = match self.request(request, 20 + u64::from(wait_ms).div_ceil(1000))? {
            Response::Frame(f, n) => (f, n),
            Response::Unavailable => return Ok(Outcome::Unavailable),
            _ => anyhow::bail!("截图响应无效"),
        };
        // The sender uses zlib only if it is smaller than the fixed RGB buffer.
        let raw = meta.size(native)?;
        ensure!((1..=raw).contains(&size), "截图长度无效");
        let mut rgb = Vec::with_capacity(size);
        while rgb.len() < size {
            let bytes = self.session.recv()?;
            ensure!(
                bytes.len() == MAX_REPORT.min(size - rgb.len()),
                "截图分片无效"
            );
            rgb.extend_from_slice(&bytes);
        }
        Ok(Outcome::Picture(meta, unpack(rgb, raw)?))
    }
    pub fn click(&mut self, hit: Click, still_waiting: impl FnOnce() -> bool) -> Result<Outcome> {
        self.dispatch(Request::Click(hit.clone()), hit.frame, still_waiting)
    }
    pub fn input(&mut self, input: Input, still_waiting: impl FnOnce() -> bool) -> Result<Outcome> {
        if input.action.validate().is_err() {
            return Ok(Outcome::Refused);
        }
        let frame = input.frame.clone();
        self.dispatch(Request::Input(input), frame, still_waiting)
    }
    fn dispatch(
        &mut self,
        request: Request,
        frame: String,
        still_waiting: impl FnOnce() -> bool,
    ) -> Result<Outcome> {
        if !self.click || !valid(&frame) {
            return Ok(Outcome::Refused);
        }
        match self.request(request, 26)? {
            Response::Refused => return Ok(Outcome::Refused),
            Response::Approved(id) if id == frame => (),
            _ => anyhow::bail!("窗口操作确认无效"),
        }
        let commit = if self.active() && still_waiting() {
            Request::Commit(frame)
        } else {
            Request::Cancel
        };
        Ok(match self.request(commit, 5)? {
            Response::Sent => Outcome::Sent,
            Response::Refused => Outcome::Refused,
            Response::Uncertain => Outcome::Uncertain,
            _ => anyhow::bail!("操作结果未知，请勿自动重试"),
        })
    }
}
pub fn connect(
    addr: &str,
    click: bool,
    run_id: Option<&str>,
    run: impl FnOnce(&mut Client<'_>) -> Result<()>,
) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "需要本机终端确认");
    let control = run_id == Some("desktop-control");
    let desktop = control || run_id == Some("desktop");
    ensure!(!desktop || !click, "桌面不接受截图指令");
    let run_id = run_id.filter(|_| !desktop);
    let app = run_id.and_then(|id| id.strip_prefix("app:"));
    let run_id = app.or(run_id);
    #[cfg(unix)]
    let local = super::hub::mac::open(
        addr,
        if control {
            DESKTOP_CONTROL
        } else if desktop {
            DESKTOP
        } else if app.is_some() {
            super::focus::WINDOW
        } else if run_id.is_some() {
            super::project::WINDOW
        } else {
            scope(click)
        },
    )?;
    #[cfg(not(unix))]
    let local: Option<Session> = None;
    ensure!(
        run_id.is_none() || (click && local.is_some() && run_id.is_some_and(valid)),
        "测试窗口需要已连接的设备和有效任务"
    );
    ensure!(!desktop || local.is_some(), "请先连接设备");
    let session = match local {
        Some(s) => s,
        None => pair(
            TcpStream::connect_timeout(&address(addr)?.into(), SETUP)?,
            true,
            click,
        )?,
    };
    cancellable(session, |mut session, stop| {
        if let Some(id) = run_id {
            session.send(id.as_bytes())?;
        }
        session.send(START)?;
        eprintln!("等待 Windows 应用窗口。");
        session.until += super::VERIFY;
        ensure!(session.recv()? == READY, "未确认分享窗口");
        run(&mut Client {
            session,
            until: Instant::now() + LIMIT,
            stop,
            click,
        })
    })
}

fn unpack(bytes: Vec<u8>, raw: usize) -> Result<Vec<u8>> {
    if bytes.len() == raw {
        return Ok(bytes);
    }
    // One extra byte lets the inflater consume the trailer and exposes overflow.
    let mut rgb = vec![0; raw + 1];
    let mut d = flate2::Decompress::new(true);
    let status = d.decompress(&bytes, &mut rgb, flate2::FlushDecompress::Finish)?;
    ensure!(
        status == flate2::Status::StreamEnd
            && d.total_in() == bytes.len() as u64
            && d.total_out() == raw as u64,
        "截图解压长度或校验错误"
    );
    rgb.truncate(raw);
    Ok(rgb)
}

#[cfg(all(windows, test))]
pub(super) fn verify_fixture(session: Session) -> Result<()> {
    let stop = AtomicBool::new(false);
    let mut client = Client {
        session,
        until: Instant::now() + Duration::from_secs(8),
        stop: &stop,
        click: true,
    };
    std::thread::sleep(Duration::from_millis(400));
    let Outcome::Picture(meta, old) = client.capture()? else {
        anyhow::bail!("no frame")
    };
    let hit = Click {
        x: meta.width / 2,
        y: meta.height / 2,
        frame: meta.frame,
    };
    ensure!(
        matches!(client.click(hit, || true)?, Outcome::Sent),
        "test click failed"
    );
    std::thread::sleep(Duration::from_millis(350));
    let Outcome::Picture(_, new) = client.capture()? else {
        anyhow::bail!("no result frame")
    };
    let green = |v: &[u8]| {
        v.chunks_exact(3)
            .filter(|p| p[1] > 150 && p[0] < 100 && p[2] < 100)
            .count()
    };
    ensure!(
        green(&old) == 0 && green(&new) > new.len() / 8,
        "expected a green fixture"
    );
    println!(
        "PASS test click and resulting pixels ({}x{})",
        meta.width, meta.height
    );
    for (label, action) in [
        ("double", Gesture::DoubleClick { x: 70, y: 80 }),
        ("right", Gesture::RightClick { x: 70, y: 80 }),
        (
            "wheel",
            Gesture::Scroll {
                x: 70,
                y: 80,
                ticks: -3,
            },
        ),
        (
            "drag",
            Gesture::Drag {
                x: 70,
                y: 80,
                to_x: 140,
                to_y: 100,
            },
        ),
        (
            "text",
            Gesture::Text {
                text: "示例🚀".into(),
            },
        ),
        ("key", Gesture::Key { key: Key::F8 }),
    ] {
        let Outcome::Picture(frame, _) = client.capture()? else {
            anyhow::bail!("no frame for {label}")
        };
        let input = Input {
            frame: frame.frame,
            action,
        };
        ensure!(
            matches!(client.input(input, || true)?, Outcome::Sent),
            "failed {label}"
        );
        println!("sent {label}");
        std::thread::sleep(Duration::from_millis(120));
    }
    let Outcome::Picture(_, rgb) = client.capture()? else {
        anyhow::bail!("no final frame")
    };
    ensure!(
        rgb.chunks_exact(3)
            .filter(|p| p[0] > 200 && p[1] < 50 && p[2] < 50)
            .count()
            > rgb.len() / 8,
        "missing final red pixels"
    );
    println!("PASS final red frame after F8");
    Ok(())
}
