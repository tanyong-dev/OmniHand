//! UI-thread-only Win32 front end. Session workers own neither HWNDs nor UI state.
use anyhow::{Context, Result, ensure};
use device_lab::pairing::desktop::*;
use device_lab::pairing::trust;
use std::{
    cell::RefCell,
    collections::VecDeque,
    net::Ipv4Addr,
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, IpDadStatePreferred},
    System::{Com::*, LibraryLoader::GetModuleHandleW},
    UI::{
        Controls::{Dialogs::*, *},
        Input::{
            Ime::{IACE_CHILDREN, ImmAssociateContextEx},
            KeyboardAndMouse::EnableWindow,
        },
        Shell::*,
        WindowsAndMessaging::*,
    },
};

#[path = "assist_ui.rs"]
mod assist_ui;
#[path = "theme.rs"]
mod theme;
#[path = "updates_ui.rs"]
mod updates_ui;
#[path = "viewer.rs"]
mod viewer;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn decode(b: &[u16]) -> Option<String> {
    String::from_utf16(&b[..b.iter().position(|&n| n == 0)?]).ok()
}

fn interfaces() -> Vec<(Ipv4Addr, String)> {
    let mut addresses = vec![];
    let mut physical = Vec::new();
    // The IP Helper allocation contains NumEntries rows followed by no pointers.
    // Request only local IPv4 addresses. No traffic is generated.
    unsafe {
        let mut table = null_mut();
        if GetUnicastIpAddressTable(AF_INET, &mut table) == 0 && !table.is_null() {
            let start = std::ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>();
            for row in std::slice::from_raw_parts(start, (*table).NumEntries as usize) {
                if row.DadState != IpDadStatePreferred || row.Address.si_family != AF_INET {
                    continue;
                }
                let ip = Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
                if ip.is_private() && !addresses.iter().any(|(a, _)| *a == ip) {
                    let mut guid = windows_sys::core::GUID::from_u128(0);
                    let id = if ConvertInterfaceLuidToGuid(&row.InterfaceLuid, &mut guid) == 0 {
                        format!(
                            "{:08x}{:04x}{:04x}{:016x}",
                            guid.data1,
                            guid.data2,
                            guid.data3,
                            u64::from_be_bytes(guid.data4)
                        )
                    } else {
                        String::new()
                    };
                    let mut adapter = MIB_IF_ROW2 {
                        InterfaceLuid: row.InterfaceLuid,
                        ..Default::default()
                    };
                    // Prefer an operational hardware interface over virtual adapters for first setup.
                    if GetIfEntry2(&mut adapter) == 0
                        && adapter.OperStatus
                            == windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp
                        && adapter.InterfaceAndOperStatusFlags._bitfield & 1 != 0
                    {
                        physical.push(ip);
                    }
                    addresses.push((ip, id));
                }
            }
            FreeMibTable(table.cast());
        }
    }
    addresses.sort_by_key(|(ip, _)| !physical.contains(ip));
    addresses.push((Ipv4Addr::LOCALHOST, String::new()));
    addresses
}
fn addresses() -> Vec<Ipv4Addr> {
    interfaces().into_iter().map(|(ip, _)| ip).collect()
}
fn choose(hwnd: HWND, folder: bool) -> Option<String> {
    // Native pickers copy into owned buffers. The returned folder PIDL is freed
    // by this caller and is never passed to network code.
    unsafe {
        if folder {
            let title = wide("选择已有的本地测试目录");
            let mut buf = [0u16; 260];
            let info = BROWSEINFOW {
                hwndOwner: hwnd,
                lpszTitle: title.as_ptr(),
                ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
                ..Default::default()
            };
            let id = SHBrowseForFolderW(&info);
            if id.is_null() {
                return None;
            }
            let ok = SHGetPathFromIDListW(id, buf.as_mut_ptr());
            CoTaskMemFree(id.cast());
            if ok != 0 { decode(&buf) } else { None }
        } else {
            let mut buf = vec![0u16; 32768];
            let filter = wide("日志文件 (*.log)\0*.log\0");
            let mut dialog = OPENFILENAMEW {
                lStructSize: size_of::<OPENFILENAMEW>() as u32,
                hwndOwner: hwnd,
                lpstrFilter: filter.as_ptr(),
                lpstrFile: buf.as_mut_ptr(),
                nMaxFile: buf.len() as u32,
                Flags: OFN_FILEMUSTEXIST
                    | OFN_PATHMUSTEXIST
                    | OFN_NOCHANGEDIR
                    | OFN_DONTADDTORECENT
                    | OFN_HIDEREADONLY,
                ..Default::default()
            };
            if GetOpenFileNameW(&mut dialog) != 0 {
                decode(&buf)
            } else {
                None
            }
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    binding: Vec<u8>,
    endpoint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    adapter: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hide_discovery: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cross_network: bool,
    resume: bool,
    mode: Mode,
    paths: [String; 2],
    #[serde(default)]
    projects: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    projects_disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continuation: Option<Continuation>,
    #[serde(default)]
    desktop_notice: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    desktop_control: bool,
}
impl Preferences {
    fn binding(path: &Path) -> Result<Vec<u8>> {
        use sha2::{Digest, Sha256};
        ensure!(
            path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 4096,
            "配对记录无效"
        );
        Ok(Sha256::digest(std::fs::read(path)?).to_vec())
    }
    fn load(record: &Path) -> Result<Self> {
        let path = record.with_extension("access");
        ensure!(
            path.symlink_metadata()?.is_file() && path.metadata()?.len() < 262144,
            "配置无效"
        );
        let bytes = device_window::protect_record(&std::fs::read(path)?, false)?;
        let saved: Self = serde_json::from_slice(&bytes)?;
        ensure!(saved.binding == Self::binding(record)?, "配对已变更");
        Ok(saved)
    }
    fn save(&mut self, record: &Path) -> Result<()> {
        if !record.try_exists()? {
            return Ok(());
        }
        let current = Self::binding(record)?;
        ensure!(
            self.binding.is_empty() || self.binding == current,
            "配对记录已变更"
        );
        self.binding = current;
        let data = device_window::protect_record(&serde_json::to_vec(self)?, true)?;
        let tmp = record.with_extension("access-new");
        let dest = record.with_extension("access");
        // Invalidate stale grants before writing a replacement. A crash
        // leaves either the new policy or a paused, ask-first host.
        trust::forget(&dest)?;
        trust::forget(&tmp)?;
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(tmp, dest)?;
        Ok(())
    }
}
struct Desk {
    hwnd: HWND,
    updates: updates_ui::Updates,
    theme: theme::Theme,
    assist: assist_ui::Assist,
    job: Option<Job>,
    advert: Option<crate::discovery::Advertisement>,
    lan_task: Option<crate::lan::Task>,
    waiting_network: bool,
    pending_restore: Option<Continuation>,
    next_network_check: Instant,
    queue: VecDeque<Question>,
    displayed: Option<Instant>,
    notice: String,
    running: String,
    closing: bool,
    revoking: bool,
    stopping: bool,
    connected: bool,
    ssh: bool,
    record: PathBuf,
    _lock: std::fs::File,
    application: Option<device_window::Selection>,
    prefs: Preferences,
    activity: [usize; 6],
    history: VecDeque<String>,
}
impl Desk {
    fn new(hwnd: HWND) -> Result<Self> {
        let record = trust::host_path()?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(record.with_extension("lock"))?;
        lock.try_lock().context("已有设备端在运行")?;
        let prefs = Preferences::load(&record).unwrap_or_default();
        let mut desk = Self {
            hwnd,
            updates: Default::default(),
            theme: Default::default(),
            assist: Default::default(),
            job: None,
            advert: None,
            lan_task: None,
            waiting_network: false,
            pending_restore: None,
            next_network_check: Instant::now(),
            queue: VecDeque::new(),
            displayed: None,
            running: String::new(),
            notice: "选择授权模式后开启共享。".into(),
            closing: false,
            revoking: false,
            stopping: false,
            connected: false,
            ssh: false,
            record,
            _lock: lock,
            application: None,
            prefs,
            activity: [0; 6],
            history: VecDeque::new(),
        };
        desk.refresh();
        unsafe {
            CheckDlgButton(
                hwnd,
                47,
                if desk.prefs.hide_discovery {
                    BST_UNCHECKED
                } else {
                    BST_CHECKED
                },
            );
        }
        desk.set(125, "等待 Mac 指定应用");
        for (i, m) in [Mode::Ask, Mode::Full].into_iter().enumerate() {
            unsafe {
                SendDlgItemMessageW(hwnd, 40, CB_ADDSTRING, 0, wide(m.name()).as_ptr() as isize);
                if m == desk.prefs.mode {
                    SendDlgItemMessageW(hwnd, 40, CB_SETCURSEL, i, 0);
                }
            }
        }
        desk.setup_folders();
        desk.auto_check();
        unsafe {
            SetTimer(hwnd, 5, 86_400_000, None);
        }
        let old_address = desk.prefs.endpoint.clone();
        if let Some((ip, port)) = old_address.split_once(':') {
            desk.set(110, port);
            if let Ok(ip) = ip.parse() {
                let _ = desk.select_ip(ip);
            }
        }
        if desk.prefs.resume {
            unsafe {
                CheckDlgButton(hwnd, 41, BST_CHECKED);
            }
        }
        if desk.prefs.cross_network {
            unsafe {
                CheckDlgButton(hwnd, 49, BST_CHECKED);
            }
        }
        if desk.prefs.desktop_control {
            unsafe {
                CheckDlgButton(hwnd, 46, BST_CHECKED);
            }
        }
        desk.describe();
        if desk.prefs.resume && !desk.prefs.desktop_notice && desk.prefs.mode == Mode::Full {
            desk.prefs.resume = false;
            unsafe {
                CheckDlgButton(hwnd, 41, BST_UNCHECKED);
            }
            desk.notice = "新版含桌面查看。请确认共享范围后开启共享。".into();
            desk.remember();
        }
        let restore = desk.prefs.continuation.take();
        // Consume the saved state before accepting any connection.
        if restore.is_some()
            && let Err(e) = desk.prefs.save(&desk.record)
        {
            desk.notice = format!("无法更新调试状态，已暂停。{e}");
            desk.controls();
            return Ok(desk);
        }
        if std::env::args_os().len() > 1 {
            desk.notice = "新版请在窗口内开启共享。未使用旧启动参数。".into();
        } else if desk.prefs.resume
            && desk.prefs.adapter.is_empty()
            && desk.endpoint() == old_address
        {
            if let Err(e) = desk.start_with(restore) {
                desk.notice = e.to_string();
            }
        } else if desk.prefs.resume && !desk.prefs.adapter.is_empty() {
            if let Some(ip) = desk.next_address() {
                if let Err(e) = desk.select_ip(ip).and_then(|_| desk.start_with(restore)) {
                    desk.notice = e.to_string();
                }
            } else {
                desk.pending_restore = restore;
                desk.waiting_network = unsafe { SetTimer(hwnd, 2, 3000, None) } != 0;
                desk.notice = "等待原网卡连接局域网，可随时暂停。".into();
            }
        } else if desk.prefs.resume {
            desk.notice = "网络地址已变更，请选择网卡并开启共享。".into();
        }
        desk.controls();
        Ok(desk)
    }
    fn setup_folders(&mut self) {
        let Some(local) = self.record.parent().and_then(Path::parent) else {
            return;
        };
        if let Err(err) = crate::defaults::configure(
            local,
            crate::defaults::downloads().as_deref(),
            &mut self.prefs.paths,
            &mut self.prefs.projects,
            self.prefs.projects_disabled,
        ) {
            self.log(format!("默认目录不可用，请手动选择：{err}"));
        }
        self.set(152, &self.prefs.paths[0]);
        self.set(153, &self.prefs.paths[1]);
        self.set(154, &self.prefs.projects);
        self.event("应用就绪");
    }
    fn event(&self, kind: &'static str) {
        if let Some(local) = self.record.parent().and_then(Path::parent) {
            crate::defaults::event(local, &self.prefs.paths[1], kind);
        }
    }
    fn next_address(&self) -> Option<Ipv4Addr> {
        let old = self.prefs.endpoint.parse().ok()?;
        device_lab::pairing::trust::adapter_address(&self.prefs.adapter, old, &interfaces())
    }
    fn select_ip(&self, ip: Ipv4Addr) -> Result<()> {
        self.refresh();
        let index = unsafe {
            SendDlgItemMessageW(
                self.hwnd,
                10,
                CB_FINDSTRINGEXACT,
                usize::MAX,
                wide(&ip.to_string()).as_ptr() as isize,
            )
        };
        ensure!(index >= 0, "网卡地址已变化");
        unsafe {
            SendDlgItemMessageW(self.hwnd, 10, CB_SETCURSEL, index as usize, 0);
        }
        ensure!(self.get(10) == ip.to_string(), "无法选择网卡");
        Ok(())
    }
    fn sync_signal(&mut self) {
        if let Some(job) = &self.job
            && !self.stopping
            && !self.revoking
            && let Err(e) =
                job.set_signal(self.prefs.cross_network, &self.record, &self.prefs.endpoint)
        {
            self.notice = format!("跨网协调不可用：{e}");
        }
    }
    fn publish(&mut self) {
        self.sync_signal();
        self.advert = None;
        if self.job.is_none()
            || self.stopping
            || self.prefs.hide_discovery
            || self.prefs.endpoint.starts_with("127.")
        {
            return;
        }
        match crate::discovery::Advertisement::publish(&self.prefs.endpoint, &self.record) {
            Ok(a) => self.advert = Some(a),
            Err(e) => self.notice = format!("局域网发现不可用，请使用 IP 连接。{e}"),
        }
    }
    fn network_changed(&mut self) {
        if self.stopping
            || self.closing
            || self.revoking
            || !self.prefs.resume
            || self.prefs.adapter.is_empty()
            || !self.record.is_file()
            || self.connected
            || !self.queue.is_empty()
        {
            return;
        }
        let Some(ip) = self.next_address() else {
            self.advert = None;
            if let Some(job) = &self.job {
                let _ = job.set_signal(false, &self.record, &self.prefs.endpoint);
            }
            return;
        };
        if self.waiting_network {
            let restore = self.pending_restore.take();
            if let Err(e) = self.select_ip(ip).and_then(|_| self.start_with(restore)) {
                self.notice = e.to_string();
            }
            self.controls();
            return;
        }
        let Some(job) = self.job.as_ref() else { return };
        let value = format!("{}:{}", ip, self.get(110));
        if value == self.prefs.endpoint {
            self.sync_signal();
            if self.advert.is_none() && !self.prefs.hide_discovery {
                self.publish();
            }
            return;
        }
        if let Err(e) = self.select_ip(ip).and_then(|_| job.rebind(&value)) {
            self.notice = e.to_string();
            return;
        }
        self.prefs.endpoint = value.clone();
        self.log(format!("网络地址已更新   ·   {value}"));
        self.remember();
        self.publish();
    }
    fn refresh(&self) {
        unsafe {
            SendDlgItemMessageW(self.hwnd, 10, CB_RESETCONTENT, 0, 0);
            for ip in addresses() {
                SendDlgItemMessageW(
                    self.hwnd,
                    10,
                    CB_ADDSTRING,
                    0,
                    wide(&ip.to_string()).as_ptr() as isize,
                );
            }
            SendDlgItemMessageW(self.hwnd, 10, CB_SETCURSEL, 0, 0);
        }
    }
    fn set(&self, id: i32, s: &str) {
        unsafe {
            SetDlgItemTextW(self.hwnd, id, wide(s).as_ptr());
        }
    }
    fn get(&self, id: i32) -> String {
        let mut b = [0; 1024];
        unsafe {
            GetDlgItemTextW(self.hwnd, id, b.as_mut_ptr(), b.len() as i32);
        }
        decode(&b).unwrap_or_default()
    }
    fn enable(&self, id: i32, on: bool) {
        unsafe {
            EnableWindow(GetDlgItem(self.hwnd, id), on.into());
        }
    }
    fn checked(&self, id: i32) -> bool {
        unsafe { IsDlgButtonChecked(self.hwnd, id) == BST_CHECKED }
    }
    fn describe(&self) {
        self.set(
            43,
            match self.prefs.mode {
                Mode::Ask => "每次连接审批一次，暂停共享即结束。",
                Mode::Full => "受信任的 Mac 可操作应用，使用扩展和 SSH。",
            },
        )
    }
    fn remember(&mut self) {
        if let Err(e) = self.prefs.save(&self.record) {
            self.notice = format!("配置保存失败，请勿依赖自动恢复。{e}");
        }
    }
    fn log(&mut self, s: String) {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.history.push_back(format!(
            "{:02}:{:02}:{:02}  {s}",
            t / 3600 % 24,
            t / 60 % 60,
            t % 60
        ));
        if self.history.len() > 18 {
            self.history.pop_front();
        }
        self.notice = s;
    }
    fn endpoint(&self) -> String {
        format!("{}:{}", self.get(10), self.get(110))
    }
    fn controls(&self) {
        let off = self.job.is_none() && !self.revoking && !self.closing && !self.waiting_network;
        for id in [10, 11, 40, 42, 110, 140, 124, 127] {
            self.enable(id, off);
        }
        let paired = self.record.is_file();
        self.enable(
            41,
            off || (paired
                && self.job.is_some()
                && !self.stopping
                && !self.closing
                && !self.revoking
                && self.queue.is_empty()),
        );
        self.enable(
            46,
            paired && !self.revoking && !self.stopping && self.queue.is_empty(),
        );
        self.enable(33, paired && !self.revoking && !self.stopping);
        self.enable(
            48,
            self.lan_task.is_none()
                && !self.stopping
                && !self.closing
                && !self.revoking
                && self.queue.is_empty(),
        );
        self.enable(
            49,
            !self.stopping && !self.revoking && self.queue.is_empty(),
        );
        let details = self
            .job
            .as_ref()
            .filter(|_| !self.stopping && !self.revoking)
            .and_then(Job::signal_details);
        let number = details.as_ref().map_or(0, |v| v.0);
        let number = if number == 0 {
            String::new()
        } else {
            format!(
                "{} {:03} {:03}",
                number / 1_000_000,
                number / 1000 % 1000,
                number % 1000
            )
        };
        if self.get(51) != number {
            self.set(51, &number);
        }
        self.enable(52, !number.is_empty());
        self.enable(55, !paired && details.is_some() && self.queue.is_empty());
        let password = match &details {
            None => String::new(),
            Some(_) if paired => "已配对".to_owned(),
            Some((_, None)) => "请刷新".to_owned(),
            Some((_, Some(text))) => text
                .as_bytes()
                .chunks(4)
                .map(|g| std::str::from_utf8(g).unwrap())
                .collect::<Vec<_>>()
                .join(" "),
        };
        if self.get(54) != password {
            self.set(54, &password);
        }
        if paired {
            self.set(
                22,
                if self.prefs.cross_network && self.job.is_some() && !self.stopping {
                    if self.job.as_ref().is_some_and(Job::signal_online) {
                        "已配对   ·   跨网在线"
                    } else {
                        "已配对   ·   正在连接协调服务"
                    }
                } else {
                    "已配对   ·   仅限受信任的 Mac"
                },
            );
        } else if details.is_some() {
            self.set(
                22,
                if self.job.as_ref().is_some_and(Job::signal_online) {
                    "10 分钟有效 · 配对后完全授权"
                } else if details.is_some_and(|d| d.1.is_none()) {
                    "随机密码已失效"
                } else {
                    "正在连接协调服务"
                },
            );
        } else if let Some(advert) = &self.advert {
            self.set(22, &format!("附近设备   ·   {}", advert.label()));
        } else {
            self.set(22, "未配对   ·   首次连接请核对校验码");
        }
        self.connection_status();
        for (id, row) in [(122, 2), (123, 3)] {
            self.enable(
                id,
                !self.stopping && self.activity[row] == 0 && self.queue.is_empty(),
            );
        }
        let allow = self
            .displayed
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(650));
        self.enable(31, !self.queue.is_empty());
        self.enable(30, allow);
        self.enable(
            45,
            !self.stopping
                && !self.closing
                && self.prefs.mode == Mode::Ask
                && ((paired && self.connected) || (allow && !self.queue.is_empty())),
        );
        if self.connected && self.prefs.mode == Mode::Ask {
            self.set(43, "始终允许后免审批，并在打开时恢复共享。");
        } else {
            self.describe();
        }
        let pairing = self.queue.front().is_some_and(|q| q.pairing);
        self.set(
            45,
            if pairing {
                "配对并始终允许"
            } else {
                "始终允许此 Mac"
            },
        );
        if pairing && self.prefs.mode == Mode::Ask {
            self.set(43, "始终允许后免审批，启动与换网自动恢复共享。");
        }
        self.set(
            30,
            if pairing {
                if self.prefs.mode == Mode::Full {
                    "配对并允许"
                } else {
                    "配对，之后审批"
                }
            } else {
                "允许本次调试"
            },
        );
        let active = ["性能监控", "窗口共享", "接收 ZIP", "实时日志"]
            .into_iter()
            .enumerate()
            .filter_map(|(i, n)| (self.activity[i] > 0).then_some(n))
            .collect::<Vec<_>>()
            .join("  ·  ");

        self.set(
            130,
            if !self.running.is_empty() {
                &self.running
            } else if !active.is_empty() {
                &active
            } else if self.connected {
                "已连接，等待调试请求"
            } else if off {
                "未连接"
            } else {
                "等待连接"
            },
        );
    }
    fn start(&mut self) -> Result<()> {
        self.start_with(None)
    }
    fn start_with(&mut self, restore: Option<Continuation>) -> Result<()> {
        ensure!(self.job.is_none() && !self.stopping, "已在共享");
        let addr = self.endpoint();
        let job = match restore {
            Some(state) if self.prefs.mode == Mode::Ask => {
                Job::restore(&addr, self.prefs.mode, self.record.clone(), state)?
            }
            _ => Job::start(
                &addr,
                Operation::Workspace(self.prefs.mode),
                self.record.clone(),
            )?,
        };
        // Only an active listener has worker events or approval deadlines.
        // Failure drops the new Job and cancels its listener.
        ensure!(
            unsafe { SetTimer(self.hwnd, 1, 125, None) } != 0,
            "无法启动设备状态更新"
        );
        unsafe {
            KillTimer(self.hwnd, 2);
        }
        self.waiting_network = false;
        self.job = Some(job);
        self.event("共享已开启");
        self.prefs.desktop_notice = true;
        self.prefs.endpoint = addr.clone();
        self.prefs.resume = self.checked(41);
        self.prefs.adapter = interfaces()
            .into_iter()
            .find(|(ip, _)| ip.to_string() == self.get(10))
            .map(|(_, id)| id)
            .unwrap_or_default();
        self.log(format!("{}   ·   {addr}", self.prefs.mode.name()));
        self.publish();
        self.remember();
        Ok(())
    }
    fn stop(&mut self) {
        self.advert = None;
        self.pending_restore = None;
        self.waiting_network = false;
        unsafe {
            KillTimer(self.hwnd, 2);
        }
        if let Some(job) = &self.job {
            if self.closing && self.prefs.resume && !self.revoking && !self.stopping {
                self.prefs.continuation = job.checkpoint();
            }
            job.cancel();
            self.stopping = true;
            if self.prefs.continuation.is_some() {
                self.remember();
            }
        }
        self.clear_connection();
        if !self.closing {
            self.prefs.resume = false;
            unsafe {
                CheckDlgButton(self.hwnd, 41, BST_UNCHECKED);
            }
            self.remember();
        }
        self.controls();
    }
    fn clear_connection(&mut self) {
        self.application = None;
        self.set(125, "等待 Mac 指定应用");
        self.running.clear();
        if self.connected {
            self.event("设备已断开");
        }
        self.connected = false;
        self.ssh = false;
        self.activity = [0; 6];
        self.queue.clear();
        self.displayed = None;
    }
    fn operation(&self, a: Action) -> Result<Operation> {
        Ok(match a {
            Action::Performance => Operation::Performance,
            Action::FindApp => Operation::FindApp,
            Action::ManageApp => Operation::ManageApp,
            Action::AppWindow => Operation::AppWindow,
            Action::Desktop => Operation::Desktop,
            Action::DesktopControl => {
                ensure!(self.prefs.desktop_control, "未开启桌面控制");
                Operation::DesktopControl
            }
            Action::Project | Action::RunWindow => {
                ensure!(
                    !self.prefs.projects.is_empty(),
                    "请暂停共享，选择专用测试包目录"
                );
                if a == Action::Project {
                    Operation::Project {
                        folder: self.prefs.projects.clone(),
                    }
                } else {
                    Operation::RunWindow
                }
            }
            Action::View | Action::Click => {
                let target = self
                    .application
                    .as_ref()
                    .context("等待 Mac 指定应用")?
                    .clone();
                target
                    .follow(a == Action::Click)
                    .context("等待 Mac 重新查找应用")?;
                Operation::Window {
                    click: a == Action::Click,
                    target,
                }
            }
            Action::Zip => {
                ensure!(
                    Path::new(&self.prefs.paths[0]).is_dir(),
                    "请在上方选择接收目录"
                );
                Operation::Receive {
                    folder: self.prefs.paths[0].clone(),
                }
            }
            Action::Logs | Action::Incident => {
                let p = Path::new(&self.prefs.paths[1]);
                ensure!(p.is_file(), "请在上方选择日志文件");
                Operation::Logs {
                    folder: p
                        .parent()
                        .and_then(Path::to_str)
                        .context("日志目录无效")?
                        .into(),
                    name: p
                        .file_name()
                        .and_then(|x| x.to_str())
                        .context("日志文件名无效")?
                        .into(),
                    events: a == Action::Incident,
                }
            }
        })
    }
    fn request(&mut self, r: Request) {
        if !r.live() {
            return;
        }
        let a = r.action;
        if !self.connected || self.stopping {
            r.reject("设备未连接");
            return;
        }
        // Reject before accepting the channel so the Mac receives a reason
        // instead of EOF. Capture and input still check the desktop on use.
        if matches!(
            a,
            Action::Desktop | Action::DesktopControl | Action::FindApp
        ) && !device_window::interactive()
        {
            r.reject("Windows 桌面不可用，请解锁或退出安全桌面后重试");
            return;
        }
        match self.operation(a) {
            Ok(op) => {
                if r.grant(op) {
                    self.activity[a.row()] += 1;
                }
            }
            Err(e) => {
                self.notice = e.to_string();
                r.reject(if a == Action::DesktopControl {
                    "请在 Windows 勾选「允许桌面控制」"
                } else if matches!(a, Action::Project | Action::RunWindow) {
                    "请在 Windows 暂停共享并选择专用测试包目录"
                } else {
                    match a.row() {
                        1 => "等待 Mac 指定应用",
                        2 => "请在 Windows 选择接收目录",
                        3 => "请在 Windows 选择日志文件",
                        _ => "设备暂不可用",
                    }
                });
            }
        }
    }
    fn remember_mac(&mut self) {
        if self.stopping || !self.record.is_file() || self.prefs.mode != Mode::Ask {
            return;
        }
        let old_resume = self.prefs.resume;
        self.prefs.mode = Mode::Full;
        self.prefs.resume = true;
        self.prefs.continuation = None;
        let result = self.job.as_ref().context("连接已结束").and_then(|job| {
            self.prefs.save(&self.record)?;
            job.trust_current()
        });
        if let Err(e) = result {
            self.prefs.mode = Mode::Ask;
            self.prefs.resume = old_resume;
            self.notice = format!("未保存信任：{e}");
            self.remember();
            return;
        }
        unsafe {
            SendDlgItemMessageW(self.hwnd, 40, CB_SETCURSEL, 1, 0);
            CheckDlgButton(self.hwnd, 41, BST_CHECKED);
        }
        self.log("已信任此 Mac，后续连接免审批。暂停共享可随时中断。".into());
    }
    fn answer(&mut self, id: i32) {
        if id != 31
            && !self
                .displayed
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(650))
        {
            return;
        }
        if id == 45
            && !self
                .queue
                .front()
                .is_some_and(|q| self.prefs.mode == Mode::Ask && Instant::now() < q.deadline)
        {
            return;
        }
        if let Some(q) = self.queue.pop_front() {
            self.displayed = None;
            if id == 45 {
                q.allow_and_remember();
            } else {
                q.answer(id != 31);
            }
            self.log(
                if id != 31 {
                    "调试已授权"
                } else {
                    "已拒绝连接"
                }
                .into(),
            );
        }
    }
    fn command(&mut self, id: i32) {
        if self.closing || self.revoking {
            return;
        }
        match id {
            201..=244 => self.assist_command(id),
            57 => self.click_update(),
            11 if self.job.is_none() => self.refresh(),
            52 if !self.get(51).is_empty() => unsafe {
                SendDlgItemMessageW(self.hwnd, 51, EM_SETSEL, 0, -1);
                SendDlgItemMessageW(self.hwnd, 51, WM_COPY, 0, 0);
            },
            55 if !self.record.exists() && self.queue.is_empty() => {
                if let Some(job) = &self.job
                    && let Err(e) = job.refresh_password()
                {
                    self.notice = e.to_string();
                }
            }
            49 if !self.stopping && self.queue.is_empty() => {
                if self.checked(49)
                    && unsafe {
                        MessageBoxW(self.hwnd,wide("共享期间向 signal.tanyarc.com 登记设备 ID。一次性配对密码在 10 分钟内有效，验证后自动信任该 Mac 并授予完全调试权限。请只交给可信的人。服务器可见公网 IP 和在线状态，画面与文件仅在设备间直传。").as_ptr(),wide("开启跨网直连？").as_ptr(),MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2)
                    } != IDYES
                {
                    unsafe {
                        CheckDlgButton(self.hwnd, 49, BST_UNCHECKED);
                    }
                    return;
                }
                self.prefs.cross_network = self.checked(49);
                self.sync_signal();
                self.remember();
            }
            47 => {
                self.prefs.hide_discovery = !self.checked(47);
                self.publish();
                self.remember();
            }
            40 if self.job.is_none() => {
                let index = unsafe { SendDlgItemMessageW(self.hwnd, 40, CB_GETCURSEL, 0, 0) };
                self.prefs.mode = match index {
                    1 => Mode::Full,
                    _ => Mode::Ask,
                };

                self.describe();
                self.notice = "点「开启调试共享」生效。".into();
            }
            46 if !self.stopping && self.record.is_file() && self.queue.is_empty() => {
                self.prefs.desktop_control = self.checked(46);
                if !self.prefs.desktop_control && self.activity[1] > 0 {
                    self.stop();
                    self.log("已关闭桌面控制，暂停共享。".into());
                } else {
                    self.log(
                        if self.prefs.desktop_control {
                            "已允许配对的 Mac 操作整个桌面"
                        } else {
                            "已关闭桌面控制"
                        }
                        .into(),
                    );
                    self.remember();
                }
            }
            41 if self.job.is_some() && !self.stopping && self.queue.is_empty() => {
                self.prefs.resume = self.checked(41);
                if !self.prefs.resume {
                    self.prefs.continuation = None;
                }
                self.log(
                    if self.prefs.resume {
                        "打开应用和换网时将恢复共享"
                    } else {
                        "已关闭自动恢复，本次共享继续"
                    }
                    .into(),
                );
                self.remember();
            }
            42 if self.job.is_none() => {
                self.prefs.desktop_control = false;
                unsafe {
                    CheckDlgButton(self.hwnd, 46, BST_UNCHECKED);
                }
                self.prefs.mode = Mode::Ask;
                unsafe {
                    SendDlgItemMessageW(self.hwnd, 40, CB_SETCURSEL, 0, 0);
                }
                self.prefs.resume = false;
                unsafe {
                    CheckDlgButton(self.hwnd, 41, BST_UNCHECKED);
                }
                self.describe();
                self.log("已恢复审批授权，保留设备配对。".into());
                self.remember();
            }
            124 | 127 if self.job.is_none() => {
                let path = if id == 127 {
                    String::new()
                } else if let Some(p) = choose(self.hwnd, true) {
                    p
                } else {
                    return;
                };
                self.prefs.projects_disabled = path.is_empty();
                self.prefs.projects = path;
                self.set(154, &self.prefs.projects);
                self.notice = "仅将可信的便携版 ZIP 或构建摘要放在测试包目录。".into();
                self.remember();
            }
            122 | 123 if self.activity[(id - 120) as usize] == 0 && self.queue.is_empty() => {
                if let Some(path) = choose(self.hwnd, id == 122) {
                    self.set(id + 30, &path);
                    self.prefs.paths[(id - 122) as usize] = path;
                    self.displayed = None;
                    self.remember();
                }
            }
            140 => {
                if let Err(e) = self.start() {
                    self.notice = format!("{e:#}");
                }
            }
            45 if self.connected => self.remember_mac(),
            30 | 31 | 45 => self.answer(id),
            32 => {
                self.stop();
                self.log("已暂停。重新开启后可连接。".into());
            }
            33 => {
                self.revoking = true;
                self.stop();
            }
            48 if self.lan_task.is_none() && self.queue.is_empty() => {
                let addr = self.endpoint().parse::<std::net::SocketAddrV4>();
                match addr.ok().and_then(|a| {
                    interfaces()
                        .into_iter()
                        .find(|(ip, _)| *ip == *a.ip())
                        .map(|(_, id)| (a, id))
                }) {
                    Some((addr, id)) if !id.is_empty() && addr.port() != 0 => {
                        match crate::lan::configure(self.hwnd, addr.port(), &id, self.checked(47)) {
                            Ok(Some(task)) => {
                                self.lan_task = Some(task);
                                self.notice = "正在更新局域网设置…".into();
                                unsafe {
                                    SetTimer(self.hwnd, 3, 400, None);
                                }
                            }
                            Ok(None) => return,
                            Err(e) => self.notice = e.to_string(),
                        }
                    }
                    _ => self.notice = "请先选择本机局域网地址和有效端口。".into(),
                }
            }
            44 => {
                let history = self
                    .history
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\r\n");
                let body = if history.is_empty() {
                    "暂无记录"
                } else {
                    &history
                };
                unsafe {
                    MessageBoxW(
                        self.hwnd,
                        wide(body).as_ptr(),
                        wide("最近操作  ·  UTC").as_ptr(),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
            }
            2 if self.theme.connect => self.assist_command(233),
            2 if self.theme.settings => self.show_settings(false),
            2 => self.close(),
            _ => return,
        }
        self.controls();
        self.render();
    }
    fn handle(&mut self, event: Event) {
        if self.stopping && !matches!(event, Event::End(_) | Event::Saved(_)) {
            return;
        }
        match event {
            Event::Waiting(_) => {
                let interrupted = self.job.as_ref().is_some_and(Job::interrupted);
                let running = interrupted.then(|| self.running.clone());
                if self.connected {
                    self.log(
                        if interrupted || self.job.as_ref().and_then(Job::checkpoint).is_some() {
                            "调试断线，10 分钟内可恢复。暂停共享即结束。"
                        } else {
                            "本次连接已结束"
                        }
                        .into(),
                    );
                }
                self.clear_connection();
                if let Some(running) = running {
                    self.running = running;
                    self.notice =
                        "连接中断，已启动的测试最多保留 10 分钟。暂停共享可立即结束。".into();
                }
            }
            Event::Status(s) => {
                if matches!(s.as_str(), "设备身份已验证" | "设备身份已验证 · SSH") {
                    self.notice.clear();
                    self.ssh = s.ends_with("SSH");
                    self.connected = true;
                    self.event("设备已连接");
                    self.publish();
                    self.log(format!(
                        "已验证 Mac   ·   {}{}",
                        self.prefs.mode.name(),
                        if self.ssh {
                            "   ·   SSH 命令及文件"
                        } else {
                            ""
                        }
                    ));
                    self.remember();
                } else {
                    self.notice = s;
                }
            }
            Event::Verify(q) if q.pairing && q.verified_invitation => {
                if self.prefs.cross_network && !self.stopping && !self.revoking && !self.closing {
                    q.allow_and_remember();
                } else {
                    q.answer(false);
                }
            }
            Event::Verify(q) => {
                self.show_settings(true);
                self.queue.push_back(q);
            }
            Event::SaveTrust(ack) => {
                self.remember_mac();
                let _ = ack.send(());
            }
            Event::Access(r) => self.request(r),
            Event::AppClosed => {
                self.application = None;
                self.set(125, "等待 Mac 指定应用");
                self.log("已关闭目标窗口".into());
            }
            Event::AppSelected(target) => {
                if self.connected {
                    self.application = Some(target);
                    self.update_target_label();
                    self.log("已接入 Mac 指定的应用".into());
                }
            }
            Event::Extension(text) => self.log(text),
            Event::RunState(text) => {
                self.running = text.clone();
                self.log(text);
            }
            Event::Activity(a, on, reason) => {
                self.event(if on {
                    "调试任务开始"
                } else {
                    "调试任务结束"
                });
                let count = &mut self.activity[a.row()];
                if on {
                    if matches!(a, Action::Desktop | Action::DesktopControl) {
                        self.application = None;
                        self.set(
                            125,
                            if a == Action::DesktopControl {
                                "正在共享整个桌面 · 可操作"
                            } else {
                                "正在共享整个桌面 · 只读"
                            },
                        );
                    }
                    self.log(format!("开始   ·   {}", a.name()));
                } else {
                    *count = count.saturating_sub(1);
                    if matches!(a, Action::Desktop | Action::DesktopControl)
                        && self.application.is_none()
                    {
                        self.set(125, "等待 Mac 指定应用");
                    }
                    let reason = reason.unwrap_or_default();
                    if a == Action::Project && reason.is_empty() {
                        self.controls();
                        return;
                    } else if reason.starts_with("请在 Windows") {
                        self.log(reason);
                    } else {
                        self.log(format!("已结束   ·   {}   {}", a.name(), reason));
                    }
                }
            }
            Event::Saved(p) => self.log(format!("ZIP 校验通过   ·   {}", p.display())),
            Event::End(result) => {
                self.clear_connection();
                unsafe {
                    KillTimer(self.hwnd, 1);
                }
                self.advert = None;
                self.job = None;
                if !self.stopping
                    && let Err(e) = result
                {
                    self.notice = format!("{e:#}");
                }
                self.stopping = false;
            }
        }
        self.controls();
    }
    fn update_target_label(&mut self) {
        if let Some(target) = &self.application {
            let label = target.label();
            if self.get(125) != label {
                self.set(125, &label);
            }
        }
    }
    fn tick(&mut self) {
        if self.connected && self.activity[1] > 0 {
            self.update_target_label();
        }
        if self.stopping {
            self.set(130, "正在关闭连接");
        }
        while let Some(job) = &self.job {
            let event = match job.events.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Event::End(Err(anyhow::anyhow!("任务中断"))),
            };
            self.handle(event);
        }
        if self.job.is_some() && Instant::now() >= self.next_network_check {
            self.next_network_check = Instant::now() + Duration::from_secs(3);
            self.network_changed();
            if self.prefs.cross_network {
                self.controls();
            }
        }
        if self.revoking && self.job.is_none() {
            self.revoking = false;
            let result = trust::forget(&self.record)
                .and_then(|_| trust::forget(&self.record.with_extension("access")));
            self.prefs = Preferences {
                hide_discovery: !self.checked(47),
                ..Preferences::default()
            };
            unsafe {
                CheckDlgButton(self.hwnd, 46, BST_UNCHECKED);
                CheckDlgButton(self.hwnd, 49, BST_UNCHECKED);
            }

            self.setup_folders();
            unsafe {
                SendDlgItemMessageW(self.hwnd, 40, CB_SETCURSEL, 0, 0);
            }
            self.describe();
            self.notice = match result {
                Ok(()) => "已解除配对并清除授权".into(),
                Err(e) => format!("解除配对失败 {e}"),
            };
            self.controls();
        }
        if self.closing && self.job.is_none() {
            unsafe {
                EndDialog(self.hwnd, 0);
            }
            return;
        }
        self.render();
    }
    fn render(&mut self) {
        while self
            .queue
            .front()
            .is_some_and(|q| Instant::now() >= q.deadline)
        {
            self.queue.pop_front();
            self.displayed = None;
            self.notice = "请求已失效".into();
            self.controls();
        }
        if let Some(q) = self.queue.front() {
            let left = q.deadline.saturating_duration_since(Instant::now());
            if self.displayed.is_none() {
                if !self.theme.settings {
                    self.show_settings(true);
                }
                let body = &self.queue.front().unwrap().text;
                self.set(20, &body.replace('\n', "\r\n"));
                self.displayed = Some(Instant::now());
                self.controls();
                unsafe {
                    FlashWindow(self.hwnd, 1);
                }
            }
            let remaining = format!("{} 秒", left.as_secs() + 1);
            if self.get(21) != remaining {
                self.set(21, &remaining);
            }
            if self
                .displayed
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(650))
                && unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(GetDlgItem(
                        self.hwnd, 30,
                    ))
                } == 0
            {
                self.controls();
            }
        } else {
            if self.get(20) != self.notice {
                self.set(20, &self.notice);
            }
            if !self.get(21).is_empty() {
                self.set(21, "");
            }
        }
    }
    fn close(&mut self) {
        self.end_assist("");
        self.closing = true;
        self.stop();
    }
}
thread_local! {static UI:RefCell<Option<Desk>>=const {RefCell::new(None)};}

// All callbacks run on the dialog thread. Native file choosers run a nested
// message loop, so ignore reentrant timer notifications while a command runs.
unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if matches!(msg, WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN) {
        return theme::color(w as _, unsafe { GetDlgCtrlID(l as HWND) });
    }
    UI.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            // Setting an owner-drawn button's label or enabled state can send
            // WM_DRAWITEM synchronously while Desk is handling the transition.
            // Repaint after that borrow ends so the old action cannot linger.
            if msg == WM_DRAWITEM && l != 0 {
                let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
                if item.CtlType == ODT_BUTTON && !item.hwndItem.is_null() {
                    unsafe {
                        windows_sys::Win32::Graphics::Gdi::InvalidateRect(item.hwndItem, null(), 0);
                    }
                    return 1;
                }
            }
            return 0;
        };
        if msg == WM_INITDIALOG {
            unsafe {
                // The device ID, passwords and port use ASCII. The separate
                // viewer window retains its own keyboard input context.
                ImmAssociateContextEx(hwnd, null_mut(), IACE_CHILDREN);
                ImmAssociateContextEx(hwnd, null_mut(), 0);
                let icon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            }
            match Desk::new(hwnd) {
                Ok(mut desk) => {
                    desk.prepare_ui();
                    desk.render();
                    *slot = Some(desk);
                }
                Err(e) => unsafe {
                    MessageBoxW(
                        hwnd,
                        wide(&format!("{e:#}")).as_ptr(),
                        wide("OmniHand").as_ptr(),
                        MB_ICONERROR,
                    );
                    EndDialog(hwnd, 0);
                },
            }
            return 1;
        }
        let Some(ui) = slot.as_mut() else {
            return 0;
        };
        match msg {
            WM_PAINT => ui.paint(),
            WM_DRAWITEM if l != 0 => ui.button(unsafe { &*(l as *const DRAWITEMSTRUCT) }),
            WM_TIMER if w == 11 => {
                ui.monitor();
                ui.retry_desktop();
            }
            WM_TIMER if w == 12 => ui.reveal_local(false),
            WM_TIMER if w == 10 => ui.reveal_password(false),
            WM_ACTIVATE if w & 65535 == 0 => {
                ui.reveal_password(false);
                ui.reveal_local(false);
            }
            WM_COMMAND if w & 65535 == 222 && w >> 16 == EN_CHANGE as usize => ui.target_changed(),
            WM_TIMER if matches!(w, 7..=9) => ui.reset_copy(w),
            WM_TIMER if w == 6 => ui.poll_assist(),
            WM_TIMER if w == 5 => ui.auto_check(),
            WM_TIMER if w == 4 => ui.poll_update(),
            WM_TIMER if w == 3 => {
                if let Some(result) = ui.lan_task.as_ref().and_then(crate::lan::Task::result) {
                    unsafe {
                        KillTimer(hwnd, 3);
                    }
                    let message = result.to_owned();
                    ui.lan_task = None;
                    ui.log(message);
                    ui.controls();
                    ui.render();
                }
            }
            WM_TIMER if w == 1 && ui.job.is_some() => ui.tick(),
            WM_TIMER if w == 2 && ui.waiting_network => {
                ui.network_changed();
                ui.render();
            }
            WM_CLOSE => ui.close(),
            WM_COMMAND
                if w >> 16 == BN_CLICKED as usize
                    || (w >> 16 == CBN_SELCHANGE as usize && matches!(w & 65535, 40 | 215)) =>
            {
                let id = (w & 65535) as i32;
                if id == 2 || (l != 0 && unsafe { GetDlgItem(hwnd, id) } == l as HWND) {
                    ui.command(id);
                }
            }
            _ => return 0,
        }
        // Paused devices have no timer to finish a local revoke or close.
        if msg != WM_TIMER && ui.job.is_none() && (ui.revoking || ui.closing) {
            ui.tick();
        }
        1
    })
}
pub fn run() {
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        InitCommonControls();
        let result = DialogBoxParamW(
            GetModuleHandleW(null()),
            std::ptr::without_provenance(101),
            null_mut(),
            Some(dialog),
            0,
        );
        let swap = UI.with(|slot| {
            slot.borrow_mut()
                .take()
                .and_then(|mut desk| desk.updates.installed.take())
        });
        if let Some(swap) = swap {
            updates_ui::restart(swap);
        }
        if result == -1 {
            MessageBoxW(
                null_mut(),
                wide("无法打开设备端窗口").as_ptr(),
                wide("OmniHand").as_ptr(),
                MB_ICONERROR,
            );
        }
        if hr >= 0 {
            CoUninitialize();
        }
    }
}
