use super::*;
use device_lab::pairing::signal::assist::{Desktop, Input, Policy, Share};
use device_window::{DesktopAction, DesktopMouse};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::{DataExchange::*, Memory::*};

type Cancel = Arc<Mutex<Option<Box<dyn Fn() + Send>>>>;
enum Status {
    Details(u32, String, bool),
    Request(mpsc::SyncSender<bool>),
    Active,
    Waiting,
    Frame(viewer::Frame, bool),
    End(String),
}
struct Work {
    host: bool,
    stop: Arc<AtomicBool>,
    cancel: Cancel,
    rx: mpsc::Receiver<Status>,
    input: mpsc::SyncSender<Input>,
}
impl Drop for Work {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(close) = self.cancel.lock().unwrap().take() {
            close();
        }
    }
}
#[derive(Default)]
pub(super) struct Assist {
    work: Option<Work>,
    pub policy_index: usize,
    active: bool,
    clipboard_revision: Option<u32>,
    recent: Vec<u32>,
    revealed: bool,
    local_visible: bool,
    paused: bool,
    pub(super) online: bool,
    retry: Option<Instant>,
}

// Win32 takes ownership of the movable block only on success.
fn put_clipboard(format: u32, words: &[u16]) -> bool {
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(words));
        if block.is_null() {
            return false;
        }
        let data = GlobalLock(block).cast::<u16>();
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(words.as_ptr(), data, words.len());
            GlobalUnlock(block);
            if !SetClipboardData(format, block).is_null() {
                return true;
            }
        }
        GlobalFree(block);
        false
    }
}

fn copy_value(hwnd: HWND, value: &str, password: bool) -> Option<u32> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let mut ok = EmptyClipboard() != 0;
        if ok && password {
            let exclude = RegisterClipboardFormatW(
                wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr(),
            );
            ok = exclude != 0 && put_clipboard(exclude, &[0, 0]);
        }
        let success = ok && put_clipboard(CF_UNICODETEXT, &wide(value));
        let revision = GetClipboardSequenceNumber();
        CloseClipboard();
        success.then_some(revision)
    }
}
impl Assist {
    pub fn busy(&self) -> bool {
        self.active || self.work.as_ref().is_some_and(|w| !w.host)
    }
    pub fn hosting(&self) -> bool {
        self.work.as_ref().is_some_and(|w| w.host)
    }
    pub fn viewing(&self) -> bool {
        self.active && !self.hosting()
    }
    pub fn controlled(&self) -> bool {
        self.hosting() && self.active
    }
}
fn capture(g: [i32; 5]) -> Result<Vec<u8>> {
    let rgb = device_window::desktop_capture(g)?;
    let (w, h) = (g[2] as usize, g[3] as usize);
    let edge = w.max(h);
    let (tw, th) = (
        (w * edge.min(1440) / edge).max(1),
        (h * edge.min(1440) / edge).max(1),
    );
    let mut scaled = Vec::with_capacity(tw * th * 3);
    for y in 0..th {
        let row = y * h / th * w;
        for x in 0..tw {
            let i = (row + x * w / tw) * 3;
            scaled.extend_from_slice(&rgb[i..i + 3]);
        }
    }
    let mut jpeg = vec![];
    jpeg_encoder::Encoder::new(&mut jpeg, 70).encode(
        &scaled,
        tw as u16,
        th as u16,
        jpeg_encoder::ColorType::Rgb,
    )?;
    Ok(jpeg)
}
fn dispatch(mouse: &mut DesktopMouse, event: Input) -> Result<()> {
    match event {
        Input::Click { x, y } => mouse.dispatch(x, y, DesktopAction::Click),
        Input::Right { x, y } => mouse.dispatch(x, y, DesktopAction::Right),
        Input::Move { x, y } => mouse.dispatch(x, y, DesktopAction::Move),
        Input::Wheel { x, y, delta } => {
            mouse.dispatch(x, y, DesktopAction::Wheel((delta / 120).clamp(-10, 10)))
        }
        Input::Text { text } => mouse.text(&text),
        Input::Key { vk, mods } => mouse.stroke(vk, mods),
        Input::Drag { x, y, to_x, to_y } => {
            mouse.dispatch(x, y, DesktopAction::Begin)?;
            mouse.dispatch(to_x, to_y, DesktopAction::Drag)?;
            mouse.dispatch(to_x, to_y, DesktopAction::End)
        }
    }
}
struct Worker {
    tx: mpsc::SyncSender<Status>,
    stop: Arc<AtomicBool>,
    cancel: Cancel,
    input: mpsc::Receiver<Input>,
}
impl Worker {
    fn send(&self, s: Status) -> Result<()> {
        self.tx.send(s).map_err(|_| anyhow::anyhow!("已断开"))
    }
    fn running(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
    }
    fn attach(&self, session: &Desktop) -> Result<()> {
        *self.cancel.lock().unwrap() = Some(Box::new(session.interrupt()?));
        self.send(Status::Active)
    }
    fn host(&self, policy: Policy, password: String, refresh: bool) -> Result<()> {
        let mut share = Share::start(policy, &password, refresh)?;
        let mut last = None;
        while self.running() {
            let (id, code, online) = share.details();
            let state = (id, code.to_string(), online);
            if last.as_ref() != Some(&state) {
                self.send(Status::Details(id, code.to_owned(), online))?;
                last = Some(state);
            }
            if let Some(request) = share.poll()? {
                let (tx, rx) = mpsc::sync_channel(1);
                self.send(Status::Request(tx))?;
                if !rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false) || !self.running() {
                    return Ok(());
                }
                let mut session = request.approve()?;
                self.attach(&session)?;
                let mut mouse = DesktopMouse::new()?;
                let g = device_window::desktop_geometry()?;
                while self.running() {
                    for input in session.input()? {
                        if !self.running() {
                            return Ok(());
                        }
                        let _ = dispatch(&mut mouse, input);
                    }
                    if !self.running() {
                        return Ok(());
                    }
                    session.frame(&capture(g)?)?;
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(125));
        }
        Ok(())
    }
    fn view(&self, id: u32, password: String) -> Result<()> {
        let mut session = Desktop::connect(id, &password, || {
            let _ = self.send(Status::Waiting);
        })?;
        drop(password);
        self.attach(&session)?;
        let mut saved = true;
        while self.running() {
            let events: Vec<_> = self.input.try_iter().take(16).collect();
            let jpg = session.request(&events)?;
            let frame = viewer::Frame::decode(&jpg)?;
            if saved {
                saved = session.remember().is_ok();
            }
            self.send(Status::Frame(frame, saved))?;
        }
        Ok(())
    }
}
impl Desk {
    fn target_id(&self) -> Option<u32> {
        let id = self.get(222).replace([' ', '-'], "");
        if id.len() != 9 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        id.parse().ok().filter(|n| *n >= 100_000_000)
    }
    fn saved_target(&self) -> bool {
        self.target_id()
            .is_some_and(|n| self.assist.recent.contains(&n))
    }
    pub(super) fn load_recent(&mut self, initial: bool) {
        self.assist.recent = Desktop::recent().unwrap_or_default();
        for i in 0..4 {
            let item = self.assist.recent.get(i);
            let label = item
                .map(|n| format!("{} {:03} {:03}", n / 1000000, n / 1000 % 1000, n % 1000))
                .unwrap_or_default();
            self.set(240 + i as i32, &label);
            unsafe {
                ShowWindow(
                    GetDlgItem(self.hwnd, 240 + i as i32),
                    if item.is_some() { SW_SHOWNA } else { SW_HIDE },
                );
            }
        }
        let count = self.assist.recent.len();
        self.set(
            244,
            if count == 0 {
                "＋  添加设备"
            } else {
                "全部设备"
            },
        );
        unsafe {
            let pos = self.area(9, if count == 0 { 136 } else { 249 }, 0, 0);
            SetWindowPos(
                GetDlgItem(self.hwnd, 244),
                null_mut(),
                pos.left,
                pos.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            ShowWindow(
                GetDlgItem(self.hwnd, 205),
                if count == 0 { SW_HIDE } else { SW_SHOWNA },
            );
            ShowWindow(
                GetDlgItem(self.hwnd, 244),
                if count > 4 || count == 0 {
                    SW_SHOWNA
                } else {
                    SW_HIDE
                },
            );
        }
        if initial && let Some(id) = self.assist.recent.first() {
            self.set(222, &id.to_string());
        }
    }
    pub(super) fn reveal_password(&mut self, show: bool) {
        if self.assist.revealed == show {
            return;
        }
        self.assist.revealed = show;
        unsafe {
            KillTimer(self.hwnd, 10);
            if show {
                SetTimer(self.hwnd, 10, 15000, None);
            }
            SendDlgItemMessageW(
                self.hwnd,
                224,
                EM_SETPASSWORDCHAR,
                if show { 0 } else { 0x25cf },
                0,
            );
            InvalidateRect(GetDlgItem(self.hwnd, 224), null(), 1);
        }
        self.set(232, if show { "隐藏" } else { "显示" });
    }
    pub(super) fn target_changed(&mut self) {
        self.reveal_password(false);
        self.set(224, "");
        self.set(
            225,
            if self.saved_target() {
                "留空重连，密码更改后可直接输入新密码。"
            } else {
                "连接成功后记住此设备的密码。"
            },
        );
        self.assist_controls()
    }
    fn recent_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (idx, n) in self.assist.recent.iter().enumerate() {
                let name = format!("{} {:03} {:03}", n / 1_000_000, n / 1000 % 1000, n % 1000);
                AppendMenuW(menu, MF_STRING, idx + 1, wide(&name).as_ptr());
            }
            let mut r = RECT::default();
            GetWindowRect(GetDlgItem(self.hwnd, 230), &mut r);
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTALIGN,
                r.right,
                r.bottom,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(menu);
            if picked > 0
                && let Some(number) = self.assist.recent.get(picked as usize - 1)
            {
                self.set(222, &number.to_string());
                self.target_changed();
            }
        }
    }
    pub(super) fn reset_copy(&mut self, timer: usize) {
        unsafe {
            KillTimer(self.hwnd, timer);
        }
        if timer == 9 {
            if let Some(revision) = self.assist.clipboard_revision.take() {
                unsafe {
                    if OpenClipboard(self.hwnd) != 0 {
                        if revision != 0
                            && GetClipboardOwner() == self.hwnd
                            && GetClipboardSequenceNumber() == revision
                        {
                            EmptyClipboard();
                        }
                        CloseClipboard();
                    }
                }
            }
        } else {
            self.set(if timer == 7 { 213 } else { 229 }, "复制");
        }
    }
    fn copy_assist(&mut self, id: i32) {
        let password = id == 229;
        let value = if password {
            if !self.assist.hosting() || self.assist.active || self.assist.policy_index == 3 {
                return;
            }
            let code = self.get(216);
            if code.len() != 16 {
                return;
            }
            code
        } else {
            let number = self.get(212).replace(' ', "");
            if number.len() != 9 || !number.bytes().all(|b| b.is_ascii_digit()) {
                return;
            }
            number
        };
        let copied = copy_value(self.hwnd, &value, password);
        if password && let Some(revision) = copied {
            self.assist.clipboard_revision = Some(revision);
            unsafe {
                SetTimer(self.hwnd, 9, 60_000, None);
            }
        }
        self.set(
            id,
            if copied.is_some() {
                "已复制"
            } else {
                "重试"
            },
        );
        unsafe {
            SetTimer(self.hwnd, if password { 8 } else { 7 }, 1600, None);
        }
    }
    pub(super) fn reveal_local(&mut self, show: bool) {
        if show && (self.assist.policy_index == 3 || self.assist.busy() || !self.assist.hosting()) {
            return;
        }
        self.assist.local_visible = show;
        unsafe {
            KillTimer(self.hwnd, 12);
            if show {
                SetTimer(self.hwnd, 12, 15000, None);
            }
            SendDlgItemMessageW(
                self.hwnd,
                216,
                EM_SETPASSWORDCHAR,
                if show { 0 } else { 0x25cf },
                0,
            );
            InvalidateRect(GetDlgItem(self.hwnd, 216), null(), 1);
        }
        self.set(234, if show { "隐藏" } else { "显示" });
    }
    fn show_number(&self, n: u32) {
        if n > 0 {
            self.set(
                212,
                &format!("{} {:03} {:03}", n / 1000000, n / 1000 % 1000, n % 1000),
            );
        }
    }
    pub(super) fn init_desktop(&mut self) {
        self.assist.paused = Share::paused().unwrap_or(true);
        if let Some(n) = Share::cached_number() {
            self.show_number(n);
        }
        self.resume_desktop(false, String::new());
    }
    pub(super) fn retry_desktop(&mut self) {
        if self.assist.retry.is_some_and(|t| Instant::now() >= t)
            && !self.assist.busy()
            && !self.assist.hosting()
        {
            self.resume_desktop(false, String::new());
        }
    }
    fn resume_desktop(&mut self, refresh: bool, password: String) {
        self.assist.retry = None;
        if self.closing || self.assist.busy() {
            return;
        }
        if self.assist.paused {
            self.assist_controls();
            self.set(218, "已暂停接入");
            return;
        }
        if let Err(e) = self.begin_assist(true, refresh, password) {
            self.set(218, &e.to_string());
        }
    }
    pub(super) fn assist_controls(&self) {
        let busy = self.assist.busy();
        let host = self.assist.hosting();
        let secure = self.assist.policy_index == 3;
        let editable = !busy && !self.assist.paused;
        self.enable(213, self.get(212) != "—" && !self.get(212).is_empty());
        self.enable(215, editable);
        self.enable(216, editable && (secure || host));
        self.enable(217, editable);
        self.set(217, if secure { "保存" } else { "刷新" });
        let copy = editable && host && !secure && !self.get(216).is_empty();
        self.enable(229, copy);
        self.enable(234, copy);
        self.enable(219, !busy || host);
        self.enable(226, !self.assist.controlled());
        self.enable(222, !busy);
        self.enable(224, !busy);
        let saved = self.saved_target();
        self.enable(230, !busy && !self.assist.recent.is_empty());
        self.enable(231, !busy && saved);
        self.enable(232, !busy);
        for id in [203, 205, 240, 241, 242, 243, 244] {
            self.enable(id, !busy || !host && id == 203);
        }
        self.enable(233, !busy);
        self.set(
            223,
            if saved {
                "已记住密码 · 留空重连"
            } else {
                "随机密码或安全密码"
            },
        );
        self.set(
            219,
            if self.assist.controlled() {
                "断开连接"
            } else if self.assist.paused {
                "恢复接入"
            } else {
                "暂停接入"
            },
        );
        self.set(
            226,
            if busy && !host {
                "断开连接"
            } else if saved {
                "重新连接"
            } else {
                "连接设备"
            },
        );
        unsafe {
            SendDlgItemMessageW(
                self.hwnd,
                216,
                EM_SETREADONLY,
                (!secure || !editable) as usize,
                0,
            );
        }
        self.connection_status();
    }
    pub(super) fn connection_status(&self) {
        let guest = self.assist.controlled();
        let connected = self.connected || guest;
        let title = if guest || self.connected && self.activity[1] > 0 {
            "被控制中"
        } else if self.assist.viewing() {
            "远程桌面已连接"
        } else if self.assist.online {
            "在线 · 凭密码接入"
        } else if self.connected {
            "调试已连接"
        } else if self.job.is_some() {
            "调试共享中"
        } else {
            "未连接"
        };
        if self.get(12) != title {
            self.set(12, title);
            unsafe {
                InvalidateRect(self.hwnd, &self.area(136, 37, 141, 41), 0);
            }
        }
        let detail = if guest {
            "被控制中   ·   对方正在查看桌面并可使用键鼠"
        } else if self.connected && self.activity[1] > 0 {
            "被控制中   ·   已配对的 Mac 正在使用画面"
        } else if self.connected {
            "已连接   ·   已配对的 Mac 正在调试"
        } else if self.job.is_some() {
            "调试共享已开启   ·   正在等待连接"
        } else {
            "调试共享已关闭"
        };
        if self.get(227) != detail {
            self.set(227, detail);
        }
        self.enable(228, connected || self.job.is_some());
        self.enable(
            32,
            (self.connected || self.job.is_some() || self.waiting_network) && !self.stopping,
        );
        let action = if self.connected {
            "断开连接"
        } else {
            "暂停调试共享"
        };
        if self.get(32) != action {
            self.set(32, action);
        }
        let label = if connected {
            "断开连接"
        } else {
            "暂停调试共享"
        };
        if self.get(228) != label {
            self.set(228, label);
        }
        let caption = if guest || self.connected && self.activity[1] > 0 {
            "OmniHand  ·  被控制中"
        } else {
            "OmniHand"
        };
        unsafe {
            let mut current = [0; 64];
            GetWindowTextW(self.hwnd, current.as_mut_ptr(), 64);
            if decode(&current).as_deref() != Some(caption) {
                SetWindowTextW(self.hwnd, wide(caption).as_ptr());
            }
        }
    }
    pub(super) fn end_assist(&mut self, msg: &str) {
        let host = self.assist.hosting();
        self.assist.work.take();
        self.assist.active = false;
        unsafe {
            KillTimer(self.hwnd, 6);
        }
        viewer::close();
        self.assist.online = false;
        self.reveal_local(false);
        self.set(216, "");
        self.assist_controls();
        if !msg.is_empty() {
            self.set(if host { 218 } else { 225 }, msg);
        }
    }
    fn begin_assist(&mut self, host: bool, refresh: bool, password: String) -> Result<()> {
        let policy = [
            Policy::Timed,
            Policy::Daily,
            Policy::Fixed,
            Policy::Security,
        ][self.assist.policy_index];
        let number = if host {
            0
        } else {
            let n = self.target_id().context("请输入 9 位设备 ID")?;
            ensure!(
                self.get(212).replace(' ', "") != n.to_string(),
                "请输入其他设备的 ID"
            );
            ensure!(
                !password.is_empty() || self.saved_target(),
                "首次连接请输入对方密码"
            );
            n
        };
        // Validate the outgoing request before taking the idle listener offline.
        if self.assist.hosting() {
            self.end_assist("");
        }
        self.assist.retry = None;
        self.reveal_local(false);
        if !host {
            self.reveal_password(false);
            self.set(224, "");
            self.set(218, "正在控制其他设备，本机暂不接入");
        }
        self.set(216, "");
        let (tx, rx) = mpsc::sync_channel(2);
        let (input, events) = mpsc::sync_channel(24);
        let work = Work {
            host,
            stop: Arc::default(),
            cancel: Arc::default(),
            rx,
            input,
        };
        let worker = Worker {
            tx,
            stop: work.stop.clone(),
            cancel: work.cancel.clone(),
            input: events,
        };
        ensure!(
            unsafe { SetTimer(self.hwnd, 6, 32, None) } != 0,
            "无法启动连接"
        );
        std::thread::Builder::new()
            .name("attended-desktop".into())
            .spawn(move || {
                let result = if host {
                    worker.host(policy, password, refresh)
                } else {
                    worker.view(number, password)
                };
                let _ = worker.send(Status::End(
                    result
                        .err()
                        .map_or_else(|| "已断开连接".into(), |e| format!("{e}")),
                ));
            })?;
        self.assist.work = Some(work);
        self.assist_controls();
        self.set(
            if host { 218 } else { 225 },
            if host {
                "正在连接协调服务…"
            } else {
                "正在连接…"
            },
        );
        Ok(())
    }
    pub(super) fn assist_command(&mut self, id: i32) {
        match id {
            201 | 202 => {
                self.reveal_password(false);
                self.show_settings(id == 202)
            }
            203 => self.select_page(203),
            205 | 244 if !self.assist.busy() => {
                self.set(222, "");
                self.target_changed();
                self.select_page(203);
                if id == 244 && !self.assist.recent.is_empty() {
                    self.recent_menu();
                }
            }
            240..=243 if !self.assist.busy() => {
                if let Some(number) = self.assist.recent.get((id - 240) as usize) {
                    self.set(222, &number.to_string());
                    self.target_changed();
                    self.select_page(203);
                }
            }
            233 => self.show_settings(false),
            207 => {
                self.theme.paused = !self.theme.paused;
                self.set(
                    207,
                    if self.theme.paused {
                        "继续监控"
                    } else {
                        "暂停监控"
                    },
                );
                self.set(
                    209,
                    if self.theme.paused {
                        "已暂停"
                    } else {
                        "最近 5 秒"
                    },
                );
            }
            230 if !self.assist.busy() => self.recent_menu(),
            231 if !self.assist.busy() && self.saved_target() => {
                if let Some(n) = self.target_id() {
                    if unsafe {
                        MessageBoxW(
                            self.hwnd,
                            wide(&format!("忘记设备 {n} 保存的密码？下次需要重新输入。")).as_ptr(),
                            wide("忘记密码").as_ptr(),
                            MB_YESNO | MB_DEFBUTTON2,
                        )
                    } != IDYES
                    {
                        return;
                    }
                    if Desktop::forget(n).is_err() {
                        self.set(225, "无法移除保存的密码");
                        return;
                    }
                    self.load_recent(false);
                    self.target_changed();
                }
            }
            234 => self.reveal_local(!self.assist.local_visible),
            232 if !self.assist.busy() => self.reveal_password(!self.assist.revealed),
            213 | 229 => self.copy_assist(id),
            215 if !self.assist.busy() => {
                self.assist.policy_index =
                    unsafe { SendDlgItemMessageW(self.hwnd, 215, CB_GETCURSEL, 0, 0) }.clamp(0, 3)
                        as usize;
                self.set(216, "");
                if let Err(e) = Share::save_preference(self.assist.policy_index) {
                    self.log(format!("无法保存密码选项：{e}"));
                }
                self.resume_desktop(false, String::new());
            }
            217 if !self.assist.busy() && !self.assist.paused => {
                let secure = self.assist.policy_index == 3;
                let password = if secure { self.get(216) } else { String::new() };
                if secure && password.is_empty() {
                    self.set(218, "请输入新的安全密码。");
                    return;
                }
                self.resume_desktop(!secure, password);
            }
            219 if self.assist.controlled() => {
                self.end_assist("已断开连接");
                self.resume_desktop(false, String::new());
            }
            219 if !self.assist.busy() => {
                let paused = !self.assist.paused;
                let status = Share::set_paused(paused);
                if status.is_ok() || paused {
                    self.assist.paused = paused;
                    if paused {
                        self.end_assist("");
                    }
                    self.resume_desktop(false, String::new());
                }
                if status.is_err() {
                    self.set(218, "无法保存接入状态，请检查本机目录权限。");
                }
            }
            226 if !self.assist.controlled() => {
                if self.assist.busy() {
                    self.finish_desktop("已断开连接");
                } else if let Err(err) = self.begin_assist(false, false, self.get(224)) {
                    self.set(225, &err.to_string());
                    if !self.assist.hosting() {
                        self.resume_desktop(false, String::new());
                    }
                }
            }
            228 => {
                if self.assist.controlled() {
                    self.end_assist("已断开连接");
                    self.resume_desktop(false, String::new());
                } else if self.job.is_some() {
                    self.stop();
                }
            }
            _ => {}
        }
    }
    fn finish_desktop(&mut self, msg: &str) {
        let host = self.assist.hosting();
        let active = self.assist.active;
        self.end_assist(msg);
        if host && active {
            self.log("远程桌面已断开。".into());
        }
        if !host || active {
            self.resume_desktop(false, String::new());
        } else if !self.assist.paused && !msg.contains("安全密码") {
            self.assist.retry = Some(Instant::now() + Duration::from_secs(5));
        }
    }
    pub(super) fn poll_assist(&mut self) {
        let Some(work) = self.assist.work.as_ref() else {
            return;
        };
        if !work.host && self.assist.active && !viewer::opened() {
            self.finish_desktop("已断开连接");
            return;
        }
        let msg = match work.rx.try_recv() {
            Ok(s) => s,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Status::End("连接已结束".into()),
        };
        match msg {
            Status::Details(n, code, online) => {
                self.show_number(n);
                self.assist.online = online;
                if self.assist.policy_index != 3 && self.get(216) != code {
                    self.reveal_local(false);
                    self.set(216, &code);
                }
                self.set(
                    218,
                    if !online {
                        "正在连接协调服务…"
                    } else if self.assist.policy_index == 3 {
                        "安全密码已设置 · 输入新密码后点保存，需 16–64 位，含大小写字母和数字。"
                    } else {
                        "凭 ID 和密码即可控制桌面，请只交给可信的人。"
                    },
                );
                self.assist_controls();
            }
            Status::Waiting => self.set(225, "正在建立远程桌面…"),
            Status::Request(reply) => {
                // Only the authenticated desktop worker can issue this event.
                if self.assist.paused || self.closing || !self.assist.hosting() {
                    return;
                }
                self.show_settings(false);
                self.reveal_local(false);
                self.set(216, "");
                self.assist.active = true;
                self.set(218, "被控制中");
                self.log("密码已验证，远程桌面已接入。".into());
                self.assist_controls();
                unsafe {
                    ShowWindow(self.hwnd, SW_RESTORE);
                }
                let _ = reply.send(true);
            }
            Status::Active => {
                if work.host {
                    self.assist.active = true;
                    self.set(218, "被控制中   ·   可随时断开");
                    self.assist_controls();
                } else {
                    self.set(225, "正在获取画面…");
                }
            }
            Status::Frame(frame, saved) => {
                if let Err(e) = viewer::display(frame, work.input.clone()) {
                    self.finish_desktop(&e.to_string());
                    return;
                }
                if !self.assist.active {
                    self.load_recent(false);
                    self.set(
                        225,
                        if saved {
                            "已连接   ·   远程桌面"
                        } else {
                            "已连接，未能保存密码"
                        },
                    );
                    self.assist.active = true;
                    self.assist_controls();
                }
            }
            Status::End(reason) => self.finish_desktop(if self.assist.active {
                "连接已断开"
            } else {
                &reason
            }),
        }
    }
}
