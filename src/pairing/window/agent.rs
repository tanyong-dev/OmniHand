use super::*;
use crate::pairing::{WAIT, accept_once};
use std::{io::Write, net::TcpListener};

type Geometry = [i32; 5];
const TTL: Duration = Duration::from_secs(30);
pub(in crate::pairing) trait Target {
    #[cfg(windows)]
    fn video_source(&self) -> Option<device_window::video::Source> {
        None
    }
    fn desktop_event(&mut self, _: DesktopEvent) -> bool {
        false
    }
    fn desktop_key(&mut self, _: DesktopKey) -> bool {
        false
    }
    fn tick(&mut self) {}
    fn prepare_capture(&mut self) -> Result<()> {
        Ok(())
    }
    fn geometry(&self) -> Result<Geometry>;
    fn capture(&self, g: Geometry) -> Result<Vec<u8>>;
    fn approve(&self, x: i32, y: i32) -> bool;
    fn interactive(&self) -> bool;
    fn focus(&self) -> Option<usize>;
    fn apply(
        &self,
        g: Geometry,
        action: &Gesture,
        focus: Option<usize>,
        active: &dyn Fn() -> bool,
    ) -> Result<()>;
}

#[cfg(windows)]
impl Target for device_window::Window {
    fn video_source(&self) -> Option<device_window::video::Source> {
        Some(device_window::Window::video_source(self))
    }
    fn prepare_capture(&mut self) -> Result<()> {
        self.refresh_application()
    }
    fn geometry(&self) -> Result<Geometry> {
        self.geometry()
    }
    fn capture(&self, g: Geometry) -> Result<Vec<u8>> {
        self.capture(g)
    }
    fn approve(&self, x: i32, y: i32) -> bool {
        self.approve(x, y)
    }
    fn interactive(&self) -> bool {
        self.interactive_input()
    }
    fn focus(&self) -> Option<usize> {
        self.focused_control().ok()
    }
    fn apply(
        &self,
        g: Geometry,
        action: &Gesture,
        focus: Option<usize>,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        use Gesture::*;
        use device_window::Pointer;
        let pointer = match *action {
            Click { .. } => Pointer::Single,
            DoubleClick { .. } => Pointer::Double,
            RightClick { .. } => Pointer::Right,
            Scroll { ticks, .. } => Pointer::Wheel(ticks),
            Slider { .. } => anyhow::bail!("滑动坐标尚未映射"),
            Drag { to_x, to_y, .. } => Pointer::Drag(to_x as i32, to_y as i32),
            Text { ref text } => return self.type_text(g, focus, text, active),
            Key { key } => return self.press(g, focus, key.virtual_key(), active),
        };
        let (x, y) = action.point().unwrap();
        self.pointer(g, (x as i32, y as i32), pointer, active)
    }
}

#[cfg(windows)]
struct Desktop(Option<device_window::DesktopMouse>);
#[cfg(windows)]
impl Target for Desktop {
    fn tick(&mut self) {
        if let Some(mouse) = &mut self.0 {
            mouse.tick();
        }
    }
    fn desktop_key(&mut self, key: DesktopKey) -> bool {
        let Some(mouse) = &mut self.0 else {
            return false;
        };
        match key {
            DesktopKey::Text { text } => mouse.text(&text),
            DesktopKey::Stroke { vk, mods } => mouse.stroke(vk, mods),
        }
        .is_ok()
    }
    fn desktop_event(&mut self, event: DesktopEvent) -> bool {
        use device_window::DesktopAction as A;
        let Some(mouse) = &mut self.0 else {
            return false;
        };
        let action = match event.action {
            MouseAction::Move => A::Move,
            MouseAction::Click => A::Click,
            MouseAction::Right => A::Right,
            MouseAction::Wheel(n) => A::Wheel(n),
            MouseAction::Begin => A::Begin,
            MouseAction::Drag => A::Drag,
            MouseAction::End => A::End,
            MouseAction::Cancel => A::Cancel,
        };
        mouse.dispatch(event.x, event.y, action).is_ok()
    }
    fn video_source(&self) -> Option<device_window::video::Source> {
        Some(device_window::video::Source::Desktop)
    }
    fn geometry(&self) -> Result<Geometry> {
        device_window::desktop_geometry()
    }
    fn capture(&self, g: Geometry) -> Result<Vec<u8>> {
        device_window::desktop_capture(g)
    }
    fn interactive(&self) -> bool {
        false
    }
    fn approve(&self, _: i32, _: i32) -> bool {
        false
    }
    fn focus(&self) -> Option<usize> {
        None
    }
    fn apply(
        &self,
        _: Geometry,
        _: &Gesture,
        _: Option<usize>,
        _: &dyn Fn() -> bool,
    ) -> Result<()> {
        anyhow::bail!("桌面只读")
    }
}
pub(in crate::pairing) fn desktop(
    s: Session,
    stop: &std::sync::Arc<AtomicBool>,
    control: bool,
    ready: impl FnOnce() + Send + 'static,
) -> Result<()> {
    #[cfg(windows)]
    let pick = move || {
        device_window::desktop_geometry()?;
        Ok(Desktop(
            control.then(device_window::DesktopMouse::new).transpose()?,
        ))
    };
    #[cfg(all(test, unix))]
    let pick = move || Ok(tests::Panel::desktop(control));
    present(s, stop, false, pick, ready)
}

#[cfg(windows)]
pub fn share(addr: &str, click: bool) -> Result<()> {
    listen(addr, click, move || device_window::Window::pick(click))
}

fn listen<T: Target>(
    addr: &str,
    click: bool,
    pick: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "请从测试机终端运行");
    let addr = address(addr)?;
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    eprintln!(
        "等待 120 秒。控制端运行 device-lab window {addr}{}",
        if click { " --click" } else { "" }
    );
    let session = pair(accept_once(listener, WAIT)?, false, click)?;
    cancellable(session, |session, stop| {
        present(session, stop, click, pick, || {})
    })
}

pub(in crate::pairing) fn present<T: Target>(
    mut session: Session,
    stop: &std::sync::Arc<AtomicBool>,
    click: bool,
    pick: impl FnOnce() -> Result<T> + Send + 'static,
    ready: impl FnOnce() + Send + 'static,
) -> Result<()> {
    ensure!(session.recv()? == START, "不是窗口会话");
    // A Win32 modal dialog or PrintWindow may block. Keep the CLI able to
    // exit on cancellation and on the absolute deadline, even then.
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let (tx, rx) = channel();
    let cancelled = stop.clone();
    let mut deadline = Instant::now() + crate::pairing::VERIFY;
    let direct = session.direct();
    let mut started = false;
    session.until = deadline;
    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut target = pick()?;
            ensure!(!cancelled.load(Ordering::Acquire), "已停止");
            session.send(READY)?;
            ready();
            tx.send(None)?;
            eprintln!("窗口正在分享，请保持在前台。回车或 Ctrl+C 停止。");
            serve(session, &mut target, click, &cancelled)
        })();
        let _ = tx.send(Some(result));
    });
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        ensure!(
            (started && !direct) || Instant::now() < deadline,
            "窗口分享已到时限"
        );
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(None) => {
                started = true;
                deadline = Instant::now() + LIMIT;
            }
            Ok(Some(result)) => return result,
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("窗口线程已结束"),
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
}

fn sample(p: u32, from: u32, to: u32) -> u32 {
    ((2 * p + 1) * to) / (2 * from)
}
struct Shot {
    meta: Frame,
    g: Geometry,
    at: Instant,
    rgb: Vec<u8>,
    focus: Option<usize>,
}
impl Shot {
    fn wait(
        t: &mut impl Target,
        native: bool,
        wait_ms: u16,
        stop: &AtomicBool,
        until: Instant,
    ) -> Result<Self> {
        ensure!(wait_ms <= MAX_WAIT_MS, "等待时间过长");
        let deadline = until.min(Instant::now() + Duration::from_millis(u64::from(wait_ms)));
        loop {
            ensure!(
                !stop.load(Ordering::Acquire) && Instant::now() < until,
                "会话已停止"
            );
            let result = t.prepare_capture().and_then(|()| Self::take(t, native));
            if Instant::now() >= deadline
                || result
                    .as_ref()
                    .is_ok_and(|s| s.meta.visual_state(&s.rgb).ok() == Some("content"))
            {
                return result;
            }
            std::thread::sleep(
                Duration::from_millis(240).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
    fn take(t: &impl Target, native: bool) -> Result<Self> {
        let g = t.geometry()?;
        let at = Instant::now();
        let before = t.focus();
        let source = t.capture(g)?;
        let focus = before.filter(|f| t.focus() == Some(*f));
        let (w, h) = (g[2] as u32, g[3] as u32);
        ensure!(
            (1..=8192).contains(&w)
                && (1..=8192).contains(&h)
                && source.len() == (w * h * 3) as usize,
            "像素数据不完整"
        );
        let scale = if native { EDGE } else { w.max(h).max(EDGE) };
        let (width, height) = ((w * EDGE / scale).max(1), (h * EDGE / scale).max(1));
        let meta = Frame {
            frame: identifier()?,
            width,
            height,
        };
        let size = meta.size(native)?;
        if width == w && height == h {
            return Ok(Self {
                meta,
                g,
                at,
                rgb: source,
                focus,
            });
        }
        let mut rgb = Vec::with_capacity(size);
        for y in 0..height {
            let row = sample(y, height, h) * w;
            for x in 0..width {
                let i = ((row + sample(x, width, w)) * 3) as usize;
                rgb.extend_from_slice(&source[i..i + 3]);
            }
        }
        Ok(Self {
            meta,
            g,
            at,
            rgb,
            focus,
        })
    }
    fn position(&self, hit: &Click) -> Result<(i32, i32)> {
        let m = &self.meta;
        ensure!(
            self.at.elapsed() < TTL && hit.frame == m.frame && hit.x < m.width && hit.y < m.height,
            "截图失效或坐标越界"
        );
        Ok((
            sample(hit.x, m.width, self.g[2] as u32) as i32,
            sample(hit.y, m.height, self.g[3] as u32) as i32,
        ))
    }
    fn map(&self, input: &Input) -> Result<Gesture> {
        input.action.validate()?;
        let point = |x, y| -> Result<_> {
            let (x, y) = self.position(&Click {
                frame: input.frame.clone(),
                x,
                y,
            })?;
            Ok((x as u32, y as u32))
        };
        let Some((x, y)) = input.action.point() else {
            ensure!(self.focus.is_some(), "没有可输入的控件");
            point(0, 0)?;
            return Ok(input.action.clone());
        };
        let (x, y) = point(x, y)?;
        Ok(match input.action {
            Gesture::Click { .. } => Gesture::Click { x, y },
            Gesture::DoubleClick { .. } => Gesture::DoubleClick { x, y },
            Gesture::RightClick { .. } => Gesture::RightClick { x, y },
            Gesture::Scroll { ticks, .. } => Gesture::Scroll { x, y, ticks },
            Gesture::Slider { to_x, y: row, .. } => {
                let (to_x, _) = point(to_x, row)?;
                // At the end of a rail the drawn thumb can extend outside the range input.
                // Start just inside the thumb and preserve the destination pixel exactly.
                let inset = (x.abs_diff(to_x) / 3).min(2);
                let x = if x < to_x { x + inset } else { x - inset };
                Gesture::Drag {
                    x,
                    y,
                    to_x,
                    to_y: y,
                }
            }
            Gesture::Drag { to_x, to_y, .. } => {
                let (to_x, to_y) = point(to_x, to_y)?;
                Gesture::Drag { x, y, to_x, to_y }
            }
            _ => unreachable!(),
        })
    }
    fn matches(&self, t: &impl Target, input: &Input) -> bool {
        if self.at.elapsed() >= TTL || input.frame != self.meta.frame {
            return false;
        }
        match input.action.point() {
            Some((x, y)) => self
                .unchanged(
                    t,
                    match input.action {
                        Gesture::Slider { to_x, .. } => Some((to_x, y)),
                        Gesture::Drag { to_x, to_y, .. } => Some((to_x, to_y)),
                        _ => None,
                    },
                    &Click {
                        frame: input.frame.clone(),
                        x,
                        y,
                    },
                )
                .is_ok(),
            None => {
                self.focus.is_some() && t.focus() == self.focus && t.geometry().ok() == Some(self.g)
            }
        }
    }
    fn unchanged(&self, t: &impl Target, end: Option<(u32, u32)>, hit: &Click) -> Result<()> {
        self.position(hit)?;
        ensure!(t.geometry()? == self.g, "窗口位置已变");
        let pixels = t.capture(self.g)?;
        self.check_patch(&pixels, t.interactive(), hit)?;
        if let Some((x, y)) = end {
            let end = Click {
                frame: hit.frame.clone(),
                x,
                y,
            };
            self.position(&end)?;
            self.check_patch(&pixels, t.interactive(), &end)?;
        }
        Ok(())
    }
    fn check_patch(&self, pixels: &[u8], interactive: bool, hit: &Click) -> Result<()> {
        let m = &self.meta;
        let mut diff = Patch::default();
        for y in hit.y.saturating_sub(4)..(hit.y + 5).min(m.height) {
            for x in hit.x.saturating_sub(4)..(hit.x + 5).min(m.width) {
                let a = ((y * m.width + x) * 3) as usize;
                let b = ((sample(y, m.height, self.g[3] as u32) * self.g[2] as u32
                    + sample(x, m.width, self.g[2] as u32))
                    * 3) as usize;
                let current = pixels
                    .get(b..b + 3)
                    .ok_or_else(|| anyhow::anyhow!("截图不完整"))?;
                diff.record(&self.rgb[a..a + 3], current, x == hit.x && y == hit.y);
            }
        }
        ensure!(diff.acceptable(interactive), "点击位置画面已变");
        Ok(())
    }
}

// Keep the separate single-click CLI permission strict. In an interactive
// session allow small animation noise around a still identifiable target.
#[derive(Default)]
struct Patch {
    samples: u32,
    same: u32,
    maximum: u8,
    center: u8,
    total: u32,
    contrast: u8,
    first: [u8; 3],
}
impl Patch {
    fn record(&mut self, old: &[u8], new: &[u8], center: bool) {
        if self.samples == 0 {
            self.first.copy_from_slice(old)
        }
        let mut delta = 0;
        for i in 0..3 {
            delta = delta.max(old[i].abs_diff(new[i]));
            self.contrast = self.contrast.max(old[i].abs_diff(self.first[i]));
        }
        if center {
            self.center = delta
        }
        self.maximum = self.maximum.max(delta);
        self.same += u32::from(delta == 0);
        self.total += u32::from(delta);
        self.samples += 1;
    }
    fn acceptable(&self, interactive: bool) -> bool {
        self.maximum == 0
            || (interactive
                && self.center <= 5
                && self.maximum <= 14
                && self.total <= self.samples * 3
                && (self.contrast >= 24 || self.same * 2 >= self.samples))
    }
}

// This path never raises a window or replaces the last actionable frame.
fn preview(t: &impl Target, edge: u32, region: Option<[u32; 4]>) -> Result<(Preview, Vec<u8>)> {
    let g = t.geometry()?;
    let (w, h) = (g[2] as u32, g[3] as u32);
    let m = Preview::new(w, h, edge, region)?;
    let source = t.capture(g)?;
    ensure!(source.len() == (w * h * 3) as usize, "像素数据不完整");
    let mut rgb = Vec::with_capacity((m.width * m.height * 3) as usize);
    for y in 0..m.height {
        if let Some([left, top, width, _]) = region {
            let start = (((top + y) * w + left) * 3) as usize;
            rgb.extend_from_slice(&source[start..start + (width * 3) as usize]);
        } else {
            let row = sample(y, m.height, h) * w;
            for x in 0..m.width {
                let i = ((row + sample(x, m.width, w)) * 3) as usize;
                rgb.extend_from_slice(&source[i..i + 3]);
            }
        }
    }
    let mut buf = Vec::new();
    jpeg_encoder::Encoder::new(&mut buf, if region.is_some() { 92 } else { 74 }).encode(
        &rgb,
        m.width as u16,
        m.height as u16,
        jpeg_encoder::ColorType::Rgb,
    )?;
    ensure!(buf.len() <= MAX_JPEG, "预览超出限制");
    Ok((m, buf))
}
fn pack(rgb: &[u8]) -> Result<Vec<u8>> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(rgb)?;
    Ok(enc.finish()?)
}
fn reply(s: &mut Session, r: Response) -> Result<()> {
    s.send(&serde_json::to_vec(&r)?)
}
fn serve(mut s: Session, t: &mut impl Target, click: bool, stop: &AtomicBool) -> Result<()> {
    let mut until = Instant::now() + LIMIT;
    let mut latest: Option<Shot> = None;
    while Instant::now() < until && !stop.load(Ordering::Acquire) {
        if !s.direct() {
            until = Instant::now() + LIMIT;
        }
        s.until = until.min(Instant::now() + SETUP);
        let req = serde_json::from_slice(&s.recv()?)?;
        ensure!(!stop.load(Ordering::Acquire), "窗口分享已停止");
        s.until = until.min(Instant::now() + Duration::from_secs(25));
        t.tick();
        match req {
            Request::Keyboard(key) => {
                let sent = key.valid()
                    && !s.direct()
                    && !stop.load(Ordering::Acquire)
                    && t.desktop_key(key);
                reply(
                    &mut s,
                    if sent {
                        Response::Sent
                    } else {
                        Response::Refused
                    },
                )?;
            }
            Request::Pointer(event) => {
                let sent = event.valid()
                    && !s.direct()
                    && !stop.load(Ordering::Acquire)
                    && t.desktop_event(event);
                reply(
                    &mut s,
                    if sent {
                        Response::Sent
                    } else {
                        Response::Refused
                    },
                )?;
            }
            Request::Video => {
                #[cfg(windows)]
                let response =
                    if let (crate::pairing::Transport::Stream(lane), Some(source), Ok(_)) =
                        (&s.io, t.video_source(), t.geometry())
                    {
                        let id = identifier()?;
                        *lane.video_slot().lock().unwrap() = Some(crate::pairing::video::Offer {
                            id: id.clone(),
                            source,
                            stop: lane.stopped.clone(),
                            created: Instant::now(),
                        });
                        Response::Ticket(id)
                    } else {
                        Response::Unavailable
                    };
                #[cfg(not(windows))]
                let response = Response::Unavailable;
                reply(&mut s, response)?;
            }
            Request::Ping => {
                if latest.as_ref().is_some_and(|shot| {
                    shot.at.elapsed() >= TTL || t.geometry().ok() != Some(shot.g)
                }) {
                    latest = None;
                }
                reply(&mut s, Response::Pong)?;
            }
            Request::Preview { edge, region } => match preview(t, edge, region) {
                Ok((m, data)) => {
                    ensure!(!stop.load(Ordering::Acquire), "会话已断开");
                    reply(&mut s, Response::Jpeg(m, data.len()))?;
                    for chunk in data.chunks(MAX_REPORT) {
                        s.send(chunk)?;
                    }
                }
                Err(_) => reply(&mut s, Response::Unavailable)?,
            },
            req @ (Request::Capture | Request::Snapshot { .. }) => {
                let (native, wait) = match req {
                    Request::Snapshot { native, wait_ms } => (native, wait_ms),
                    _ => (false, 0),
                };
                s.until = until.min(
                    Instant::now()
                        + Duration::from_secs(20)
                        + Duration::from_millis(u64::from(wait)),
                );
                latest = None;
                // Rebind only after dropping every previous frame. Never retarget input or ping.
                match Shot::wait(t, native, wait, stop, until) {
                    Ok(shot) => {
                        eprintln!("分享窗口截图 {}×{}", shot.meta.width, shot.meta.height);
                        let packed = pack(&shot.rgb)?;
                        let data = if packed.len() < shot.rgb.len() {
                            &packed
                        } else {
                            &shot.rgb
                        };
                        reply(&mut s, Response::Frame(shot.meta.clone(), data.len()))?;
                        for bytes in data.chunks(MAX_REPORT) {
                            s.send(bytes)?;
                        }
                        if click {
                            latest = Some(shot);
                        }
                    }
                    Err(e) => {
                        eprintln!("截图失败 {e}");
                        reply(&mut s, Response::Unavailable)?;
                    }
                }
            }
            req @ (Request::Click(_) | Request::Input(_)) => {
                let Some(shot) = latest.take() else {
                    reply(&mut s, Response::Refused)?;
                    continue;
                };
                let (input, extended) = match req {
                    Request::Click(Click { frame, x, y }) => (
                        Input {
                            frame,
                            action: Gesture::Click { x, y },
                        },
                        false,
                    ),
                    Request::Input(i) => (i, true),
                    _ => unreachable!(),
                };
                let Ok(mapped) = shot.map(&input) else {
                    reply(&mut s, Response::Refused)?;
                    continue;
                };
                if !click
                    || (extended && !t.interactive())
                    || !shot.matches(t, &input)
                    || stop.load(Ordering::Acquire)
                    || (!extended
                        && !mapped
                            .point()
                            .is_some_and(|(x, y)| t.approve(x as i32, y as i32)))
                {
                    reply(&mut s, Response::Refused)?;
                    continue;
                }
                reply(&mut s, Response::Approved(input.frame.clone()))?;
                s.until = until.min(Instant::now() + Duration::from_secs(2));
                let ack = serde_json::from_slice::<Request>(&s.recv()?)?;
                let active = || {
                    !stop.load(Ordering::Acquire)
                        && Instant::now() < s.until
                        && shot.at.elapsed() < TTL
                };
                let result = if !matches!(ack,Request::Commit(id) if id==input.frame)
                    || !shot.matches(t, &input)
                    || !active()
                {
                    Response::Refused
                } else if let Err(e) = t.apply(shot.g, &mapped, shot.focus, &active) {
                    eprintln!("操作未确认 {e}");
                    Response::Uncertain
                } else {
                    eprintln!("已向窗口投递操作");
                    Response::Sent
                };
                reply(&mut s, result)?;
            }
            _ => anyhow::bail!("无效窗口请求"),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::pairing) mod tests {
    use super::*;
    use std::{cell::Cell, thread};
    #[derive(Default)]
    pub(in crate::pairing) struct Panel {
        color: Cell<u8>,
        moved: Cell<i32>,
        replacements: u8,
        wide: bool,
        control: bool,
    }
    #[cfg(unix)]
    impl Panel {
        pub(in crate::pairing) fn desktop(control: bool) -> Self {
            Self {
                control,
                ..Default::default()
            }
        }
    }
    impl Target for Panel {
        fn desktop_key(&mut self, key: DesktopKey) -> bool {
            if !self.control {
                return false;
            }
            let amount = match key {
                DesktopKey::Text { text } if text == "中文🧪" => 3,
                DesktopKey::Stroke { vk: 65, mods: 2 } => 5,
                DesktopKey::Stroke { vk: 13, mods: 0 } => 7,
                _ => return false,
            };
            self.color.set(self.color.get().wrapping_add(amount));
            true
        }
        fn desktop_event(&mut self, _: DesktopEvent) -> bool {
            if !self.control {
                return false;
            }
            self.color.set(self.color.get().wrapping_add(1));
            true
        }
        fn prepare_capture(&mut self) -> Result<()> {
            if self.replacements > 0 {
                self.replacements -= 1;
                self.color.set(self.color.get() + 1);
                ensure!(self.color.get() != 2, "restarting");
            }
            Ok(())
        }
        fn geometry(&self) -> Result<Geometry> {
            Ok([
                self.moved.get(),
                10,
                if self.wide { 1920 } else { 128 },
                72,
                96,
            ])
        }
        fn capture(&self, g: Geometry) -> Result<Vec<u8>> {
            Ok(vec![self.color.get(); g[2] as usize * 72 * 3])
        }
        fn approve(&self, x: i32, _: i32) -> bool {
            x > 0
        }
        fn interactive(&self) -> bool {
            true
        }
        fn focus(&self) -> Option<usize> {
            Some(1)
        }
        fn apply(
            &self,
            _: Geometry,
            _: &Gesture,
            _: Option<usize>,
            active: &dyn Fn() -> bool,
        ) -> Result<()> {
            ensure!(active(), "stopped");
            self.color.set(self.color.get().wrapping_add(1));
            Ok(())
        }
    }
    #[test]
    fn native_capture_preserves_pixels_and_maps_slider() {
        let panel = Panel {
            wide: true,
            ..Default::default()
        };
        let shot = Shot::take(&panel, true).unwrap();
        assert_eq!((shot.meta.width, shot.meta.height), (1920, 72));
        assert_eq!(shot.rgb.len(), 1920 * 72 * 3);
        assert_eq!(Shot::take(&panel, false).unwrap().meta.width, 1280);
        let slider = |x, to_x| Input {
            frame: shot.meta.frame.clone(),
            action: Gesture::Slider { x, y: 20, to_x },
        };
        assert!(matches!(
            shot.map(&slider(0, 960)),
            Ok(Gesture::Drag {
                x: 2,
                y: 20,
                to_x: 960,
                to_y: 20
            })
        ));
        assert!(matches!(
            shot.map(&slider(1919, 500)),
            Ok(Gesture::Drag {
                x: 1917,
                y: 20,
                to_x: 500,
                to_y: 20
            })
        ));
        assert!(shot.map(&slider(44, 44)).is_err());
        assert!(shot.map(&slider(44, 1920)).is_err());
        let mut shot = shot;
        let input = Input {
            frame: shot.meta.frame.clone(),
            action: Gesture::Slider {
                x: 2,
                y: 20,
                to_x: 960,
            },
        };
        assert!(shot.matches(&panel, &input));
        shot.rgb[(20 * 1920 + 960) * 3] = 200;
        assert!(!shot.matches(&panel, &input));
    }
    #[test]
    fn minor_animation_is_distinct_from_a_replaced_target() {
        let mut p = Patch::default();
        for i in 0..81 {
            let v = if i % 3 == 0 { 10 } else { 120 };
            p.record(&[v; 3], &[v + 2; 3], i == 40);
        }
        assert!(p.acceptable(true));
        assert!(!p.acceptable(false));
        p.record(&[100; 3], &[114; 3], true);
        assert!(!p.acceptable(true));
        p.record(&[100; 3], &[100; 3], true);
        p.record(&[0; 3], &[200; 3], false);
        assert!(!p.acceptable(true));
    }
    #[test]
    fn unrendered_panel_edges_do_not_count_as_content() {
        let mut shot = Shot::take(&Panel::default(), false).unwrap();
        for (i, pixel) in shot.rgb.chunks_exact_mut(3).enumerate() {
            if i % 128 < 71 && i / 128 < 49 {
                pixel.copy_from_slice(&[18, 36, 90]);
            } else {
                pixel.fill(190 + (i / 256) as u8);
            }
        }
        assert_eq!(shot.meta.visual_state(&shot.rgb).unwrap(), "partial");
    }
    #[test]
    fn distinguish_empty_center_from_rendered_content() {
        let mut shot = Shot::take(&Panel::default(), false).unwrap();
        assert_eq!(shot.meta.visual_state(&shot.rgb).unwrap(), "sparse");
        for (n, pixel) in shot.rgb.chunks_exact_mut(3).enumerate() {
            if n / 128 < 8 && n % 2 == 0 {
                pixel.fill(200);
            }
        }
        assert_eq!(shot.meta.visual_state(&shot.rgb).unwrap(), "partial");
        for (n, pixel) in shot.rgb.chunks_exact_mut(3).enumerate() {
            if n % 2 == 0 {
                pixel.fill(200);
            }
        }
        assert_eq!(shot.meta.visual_state(&shot.rgb).unwrap(), "content");
        assert!(shot.meta.visual_state(&shot.rgb[1..]).is_err());
        let huge = Frame {
            frame: identifier().unwrap(),
            width: 8192,
            height: 8192,
        };
        assert!(huge.size(true).is_err());
    }
    #[test]
    fn wait_during_restart_does_not_replay_input() {
        let (s, c) = connected(true);
        let agent = thread::spawn(move || {
            let mut p = Panel {
                replacements: 3,
                wide: true,
                ..Default::default()
            };
            let _ = serve(s, &mut p, true, &AtomicBool::new(false));
            p.color.get()
        });
        let mut c = test_client(c);
        let Outcome::Picture(old, _) = c.capture().unwrap() else {
            panic!()
        };
        let Outcome::Picture(new, data) = c.snapshot(true, 45).unwrap() else {
            panic!()
        };
        assert_eq!(new.width, 1920);
        assert_eq!(data[0], 3);
        assert!(matches!(
            c.click(
                Click {
                    frame: old.frame,
                    x: 2,
                    y: 4
                },
                || true
            )
            .unwrap(),
            Outcome::Refused
        ));
        assert!(c.snapshot(true, 10001).is_err());
        drop(c);
        assert_eq!(agent.join().unwrap(), 3);
    }
    #[test]
    fn compressed_frames_are_bounded() {
        let raw = vec![3; 96000];
        let mut z = pack(&raw).unwrap();
        assert!(z.len() < raw.len());
        assert_eq!(unpack(z.clone(), raw.len()).unwrap(), raw);
        assert!(unpack(z.clone(), 1000).is_err());
        assert!(unpack(z.clone(), raw.len() + 1).is_err());
        z.pop();
        assert!(unpack(z, raw.len()).is_err());
    }
    #[test]
    fn frame_bounds_and_scale() {
        for (from, to) in [(1280, 8192), (720, 1080), (1, 1), (333, 333)] {
            for x in 0..from {
                assert!(sample(x, from, to) < to);
            }
        }
        let mut f = Frame {
            frame: identifier().unwrap(),
            width: EDGE,
            height: EDGE,
        };
        assert!(f.size(false).is_ok());
        f.width = u32::MAX;
        assert!(f.size(false).is_err());
        f.width = 1;
        f.height = 0;
        assert!(f.size(false).is_err());
    }
    #[test]
    fn stale_moved_changed_and_outside_are_rejected() {
        let p = Panel::default();
        let mut shot = Shot::take(&p, false).unwrap();
        let mut hit = Click {
            frame: shot.meta.frame.clone(),
            x: 127,
            y: 71,
        };
        assert!(shot.unchanged(&p, None, &hit).is_ok());
        p.moved.set(5);
        assert!(shot.unchanged(&p, None, &hit).is_err());
        p.moved.set(0);
        p.color.set(1);
        assert!(shot.unchanged(&p, None, &hit).is_err());
        hit.x = 128;
        assert!(shot.position(&hit).is_err());
        hit.x = 0;
        shot.at -= TTL;
        assert!(shot.position(&hit).is_err());
    }
    fn connected(click: bool) -> (Session, Session) {
        let (s, c) = crate::pairing::tests::sockets();
        let agent =
            thread::spawn(move || Session::scoped(s, false, scope(click), |_, _| Ok(())).unwrap());
        let client = Session::scoped(c, true, scope(click), |_, _| Ok(())).unwrap();
        (agent.join().unwrap(), client)
    }
    #[test]
    fn click_and_view_cannot_pair() {
        let (s, c) = crate::pairing::tests::sockets();
        let agent =
            thread::spawn(move || Session::scoped(s, false, scope(false), |_, _| Ok(())).is_err());
        assert!(Session::scoped(c, true, scope(true), |_, _| Ok(())).is_err());
        assert!(agent.join().unwrap());
    }
    fn test_client(session: Session) -> Client<'static> {
        static STOP: AtomicBool = AtomicBool::new(false);
        Client {
            session,
            until: Instant::now() + SETUP,
            stop: &STOP,
            click: true,
        }
    }
    fn capture(c: &mut Client<'_>, value: u8) -> Click {
        let Outcome::Picture(meta, rgb) = c.capture().unwrap() else {
            panic!("missing frame")
        };
        assert_eq!(rgb, vec![value; 128 * 72 * 3]);
        Click {
            frame: meta.frame,
            x: 1,
            y: 1,
        }
    }
    #[test]
    fn input_mapping_and_focus_guard() {
        let p = Panel::default();
        let mut shot = Shot::take(&p, false).unwrap();
        let request = |action| Input {
            frame: shot.meta.frame.clone(),
            action,
        };
        let key = request(Gesture::Key { key: Key::F8 });
        let drag = request(Gesture::Drag {
            x: 1,
            y: 1,
            to_x: 127,
            to_y: 71,
        });
        assert!(shot.matches(&p, &key));
        shot.focus = Some(2);
        assert!(!shot.matches(&p, &key));
        shot.focus = None;
        assert!(shot.map(&key).is_err());
        shot.g[2] = 256;
        shot.g[3] = 144;
        assert!(matches!(
            shot.map(&drag),
            Ok(Gesture::Drag {
                x: 3,
                y: 3,
                to_x: 255,
                to_y: 143
            })
        ));
        assert!(
            shot.map(&request(Gesture::Drag {
                x: 0,
                y: 0,
                to_x: u32::MAX,
                to_y: 12
            }))
            .is_err()
        );
        assert!(
            shot.map(&request(Gesture::RightClick { x: 0, y: 72 }))
                .is_err()
        );
        shot.at -= TTL;
        assert!(shot.map(&drag).is_err());
    }
    #[test]
    fn text_and_wheel_limits() {
        for (text, valid) in [
            (String::new(), false),
            ("示例".repeat(128), true),
            ("🚀".repeat(129), false),
            ("test\n".to_string(), false),
        ] {
            assert_eq!(Gesture::Text { text }.validate().is_ok(), valid);
        }
        for ticks in [i16::MIN, -13, -12, -1, 0, 1, 12, 13, i16::MAX] {
            assert_eq!(
                Gesture::Scroll { x: 0, y: 0, ticks }.validate().is_ok(),
                (1..=12).contains(&ticks.unsigned_abs())
            );
        }
    }
    #[test]
    fn restart_invalidates_old_input_and_recovers_on_capture_only() {
        let (s, c) = connected(true);
        let agent = thread::spawn(move || {
            let mut p = Panel {
                replacements: 3,
                ..Default::default()
            };
            let _ = serve(s, &mut p, true, &AtomicBool::new(false));
            p.color.get()
        });
        let mut c = test_client(c);
        let old = capture(&mut c, 1);
        assert!(matches!(c.capture().unwrap(), Outcome::Unavailable));
        assert!(matches!(c.click(old, || true).unwrap(), Outcome::Refused));
        let new = capture(&mut c, 3);
        assert!(matches!(c.click(new, || true).unwrap(), Outcome::Sent));
        drop(c);
        assert_eq!(agent.join().unwrap(), 4);
    }
    #[test]
    fn input_cancel_and_read_only() {
        for enabled in [false, true] {
            let (s, c) = connected(enabled);
            let agent = thread::spawn(move || {
                serve(s, &mut Panel::default(), enabled, &AtomicBool::new(false))
            });
            let mut c = test_client(c);
            let input = Input {
                frame: capture(&mut c, 0).frame,
                action: Gesture::Text {
                    text: "hello".into(),
                },
            };
            assert!(matches!(
                c.input(input.clone(), || false).unwrap(),
                Outcome::Refused
            ));
            assert!(matches!(c.input(input, || true).unwrap(), Outcome::Refused));
            let input = Input {
                frame: capture(&mut c, 0).frame,
                action: Gesture::Key { key: Key::F8 },
            };
            assert_eq!(
                matches!(c.input(input, || true).unwrap(), Outcome::Sent),
                enabled
            );
            capture(&mut c, u8::from(enabled));
            drop(c);
            assert!(agent.join().unwrap().is_err());
        }
    }
    #[test]
    fn read_only_agent_even_if_client_sends_click() {
        let (s, c) = connected(false);
        let agent =
            thread::spawn(move || serve(s, &mut Panel::default(), false, &AtomicBool::new(false)));
        let mut c = test_client(c);
        let hit = capture(&mut c, 0);
        assert!(matches!(c.click(hit, || true).unwrap(), Outcome::Refused));
        drop(c);
        assert!(agent.join().unwrap().is_err());
    }
    #[test]
    fn approval_cancel_replay_and_disconnect() {
        let (s, c) = connected(true);
        let agent = thread::spawn(move || {
            let mut p = Panel::default();
            assert!(serve(s, &mut p, true, &AtomicBool::new(false)).is_err());
            p.color.get()
        });
        let mut c = test_client(c);
        let mut hit = capture(&mut c, 0);
        hit.x = 0;
        assert!(matches!(c.click(hit, || true).unwrap(), Outcome::Refused));
        let hit = capture(&mut c, 0);
        assert!(matches!(
            c.click(hit.clone(), || false).unwrap(),
            Outcome::Refused
        ));
        assert!(matches!(c.click(hit, || true).unwrap(), Outcome::Refused));
        let hit = capture(&mut c, 0);
        assert!(matches!(
            c.click(hit.clone(), || true).unwrap(),
            Outcome::Sent
        ));
        assert!(matches!(c.click(hit, || true).unwrap(), Outcome::Refused));
        let hit = capture(&mut c, 1);
        assert!(matches!(
            c.request(Request::Click(hit), 2).unwrap(),
            Response::Approved(_)
        ));
        drop(c);
        assert_eq!(agent.join().unwrap(), 1);
    }

    // Test-only endpoint. This in-memory rectangle has no access to desktop APIs.
    #[test]
    #[ignore = "started by tests/window_smoke.py with a pseudo-terminal"]
    fn memory_fixture() {
        let addr = std::env::var("LAB_TEST_ADDR").unwrap();
        assert!(addr.starts_with("127.0.0.1:"));
        listen(&addr, std::env::var_os("LAB_TEST_CLICK").is_some(), || {
            Ok(Panel::default())
        })
        .unwrap()
    }
}
