//! Workspace application tracking. Selection and process handles stay on the host.
use super::*;
use std::{
    fs::File,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    System::Threading::*,
};

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

#[derive(PartialEq)]
struct Image {
    path: PathBuf,
    volume: u32,
    index: u64,
    modified: u64,
}
struct Owner {
    handle: OwnedHandle,
    image: Image,
}
impl Owner {
    fn read(pid: u32, expected: Option<&Image>) -> Result<Self> {
        // Keep a query-only process handle so a recycled PID can't impersonate a live owner.
        unsafe {
            let h = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            ensure!(!h.is_null(), "无法核对进程");
            let handle = OwnedHandle::from_raw_handle(h);
            let mut buf = [0u16; 4096];
            let mut len = buf.len() as u32;
            ensure!(
                QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0,
                "无法核对应用路径"
            );
            let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
            ensure!(
                buf.get(1) == Some(&(b':' as u16)) && expected.is_none_or(|e| e.path == path),
                "非同一本地应用"
            );
            let file = File::open(&path)?;
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            ensure!(
                GetFileInformationByHandle(file.as_raw_handle(), &mut info) != 0,
                "无法核对应用文件"
            );
            let image = Image {
                path,
                volume: info.dwVolumeSerialNumber,
                index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
                modified: ticks(info.ftLastWriteTime),
            };
            ensure!(
                image.index != 0 && expected.is_none_or(|e| *e == image),
                "应用文件已变化"
            );
            Ok(Self { handle, image })
        }
    }
    fn alive(&self) -> Result<bool> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(true),
            WAIT_OBJECT_0 => Ok(false),
            _ => anyhow::bail!("进程状态未知"),
        }
    }
    fn times(&self) -> Result<(u64, u64)> {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        ensure!(
            unsafe {
                GetProcessTimes(
                    self.handle.as_raw_handle(),
                    &mut start,
                    &mut end,
                    &mut kernel,
                    &mut user,
                )
            } != 0,
            "进程时间未知"
        );
        Ok((ticks(start), ticks(end)))
    }
}

// Do not read unrelated titles or pixels while looking for an application.
fn candidates(class: &str) -> Result<Vec<(HWND, u32)>> {
    struct Search<'a> {
        class: &'a str,
        found: Vec<(HWND, u32)>,
    }
    unsafe extern "system" fn visit(h: HWND, ctx: isize) -> i32 {
        // EnumWindows invokes the callback synchronously on the caller's thread.
        unsafe {
            let search = &mut *(ctx as *mut Search<'_>);
            if IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                let mut buf = [0u16; 512];
                let n = GetClassNameW(h, buf.as_mut_ptr(), 512);
                let mut pid = 0;
                if n > 0
                    && buf[..n as usize]
                        .iter()
                        .copied()
                        .eq(search.class.encode_utf16())
                    && GetWindowThreadProcessId(h, &mut pid) != 0
                    && pid != 0
                    && pid != std::process::id()
                {
                    search.found.push((h, pid));
                }
            }
        }
        1
    }
    let mut search = Search {
        class,
        found: vec![],
    };
    ensure!(
        unsafe { EnumWindows(Some(visit), (&mut search as *mut Search<'_>) as isize) } != 0,
        "无法核对窗口"
    );
    Ok(search.found)
}

#[derive(Clone)]
struct Binding {
    handle: usize,
    pid: u32,
    tid: u32,
    title: String,
    class: String,
    owner: Arc<Owner>,
}
impl Binding {
    fn new(id: &Identity, owner: Arc<Owner>) -> Self {
        Self {
            handle: id.hwnd as usize,
            pid: id.pid,
            tid: id.tid,
            title: id.title.clone(),
            class: id.class.clone(),
            owner,
        }
    }
    fn identity(&self) -> Identity {
        Identity {
            hwnd: self.handle as HWND,
            pid: self.pid,
            tid: self.tid,
            title: self.title.clone(),
            class: self.class.clone(),
        }
    }
    fn resolve(&self) -> Result<Self> {
        let alive = self.owner.alive()?;
        let old = self.handle as HWND;
        if alive && unsafe { IsWindowVisible(old) != 0 } {
            // A minimized, hung or blocked original window is not a window switch.
            let id = identify(old)?;
            ensure!(
                id.pid == self.pid && id.tid == self.tid && id.class == self.class,
                "应用窗口已变化"
            );
            return Ok(Self::new(&id, self.owner.clone()));
        }
        let exit = if alive {
            None
        } else {
            Some(self.owner.times()?.1)
        };
        let mut result = None;
        for (hwnd, pid) in candidates(&self.class)? {
            let owner = if let Some(exit) = exit {
                let Ok(p) = Owner::read(pid, Some(&self.owner.image)) else {
                    continue;
                };
                let start = p.times()?.0;
                // A pre-existing instance is never a replacement.
                const SECOND: u64 = 10_000_000;
                if exit == 0 || start <= exit || start > exit.saturating_add(90 * SECOND) {
                    continue;
                }
                Arc::new(p)
            } else {
                if pid != self.pid {
                    continue;
                }
                self.owner.clone()
            };
            ensure!(result.is_none(), "同一应用存在多个窗口，等待明确的主窗口");
            let id = identify(hwnd)?;
            ensure!(id.pid == pid && id.class == self.class, "窗口已变化");
            ensure!(owner.alive()?, "应用正在重启");
            result = Some(Self::new(&id, owner));
        }
        result.ok_or_else(|| anyhow::anyhow!("等待测试应用的新窗口"))
    }
}

#[derive(Clone, Default)]
pub(super) struct Tracker(Arc<OnceLock<Mutex<Binding>>>);
impl Tracker {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, Binding>> {
        self.0
            .get()
            .and_then(|m| m.lock().ok())
            .ok_or_else(|| anyhow::anyhow!("应用跟随已失效"))
    }
    pub(super) fn label(&self) -> Option<String> {
        let s = self.state().ok()?;
        Some(format!("{}   ·   PID {}", s.title, s.pid))
    }
    pub(super) fn validate(&self, id: &Identity) -> Result<()> {
        let s = self.state()?;
        ensure!(
            s.handle == id.hwnd as usize && s.pid == id.pid && s.owner.alive()?,
            "应用已切换，请重新截图"
        );
        Ok(())
    }
}
impl Selection {
    // Do not carry the ability to follow a future restart across a disconnect.
    pub fn end_follow(&mut self) {
        if let Ok(s) = self.tracker.state() {
            self.pid = s.pid;
            self.tid = s.tid;
            self.handle = s.handle;
            self.title = s.title.clone();
        }
        self.tracker = Tracker::default();
    }
    pub fn follow(&self, click: bool) -> Result<Window> {
        if self.tracker.0.get().is_none() {
            let window = self.open(click)?;
            // Apps without a verifiable executable keep strict single-window behavior.
            let Ok(owner) = Owner::read(self.pid, None) else {
                return Ok(window);
            };
            ensure!(
                self.open(click)?.0 == window.0 && owner.alive()?,
                "应用已切换"
            );
            self.tracker
                .0
                .get_or_init(|| Mutex::new(Binding::new(&window.0, Arc::new(owner))));
        }
        Ok(Window(
            self.tracker.state()?.identity(),
            click,
            Some(self.tracker.clone()),
        ))
    }
}
impl Window {
    pub fn refresh_application(&mut self) -> Result<()> {
        let Some(t) = &self.2 else { return Ok(()) };
        ensure!(interactive(), "桌面不可用");
        let previous = t.state()?.clone();
        let next = previous.resolve()?;
        let id = next.identity();
        ensure!(
            identify(id.hwnd)? == id && next.owner.alive()?,
            "窗口已变更"
        );
        // Only explicit application selection may activate a window.
        // Captures, reconnection and input never take foreground from the host.
        ensure!(foreground(Some(id.hwnd))? == id, "应用未在前台");
        *t.state()? = next;
        self.0 = id;
        Ok(())
    }
}

impl Selection {
    pub fn info(&self) -> Result<(&str, String, u32, bool)> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.pid) };
        ensure!(!h.is_null(), "进程已退出");
        let handle = unsafe { OwnedHandle::from_raw_handle(h) };
        let mut buf = [0u16; 4096];
        let mut len = buf.len() as u32;
        ensure!(
            unsafe {
                QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len)
            } != 0,
            "无法读取程序名"
        );
        let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]));
        let exe = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("应用名无效"))?;
        Ok((&self.title, exe.to_owned(), self.pid, unsafe {
            GetForegroundWindow() == self.handle as HWND
        }))
    }
    pub fn resume_foreground(&self) -> Result<Window> {
        // Retain the verified owner handle. Never resolve another PID on reconnect.
        let id = self.tracker.state()?.identity();
        self.tracker.validate(&id)?;
        let w = Window(id, true, Some(self.tracker.clone()));
        w.geometry()?;
        Ok(w)
    }
    pub fn attach(&self) -> Result<Window> {
        ensure!(interactive(), "桌面不可用");
        let h = self.handle as HWND;
        let id = inspect_window(h, true)?;
        ensure!(
            id.pid == self.pid
                && id.tid == self.tid
                && id.class == self.class
                && id.title == self.title,
            "应用已变化"
        );
        if unsafe { IsIconic(h) } != 0 {
            unsafe {
                ShowWindowAsync(h, SW_RESTORE);
            }
            for _ in 0..30 {
                if unsafe { IsIconic(h) } == 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
        }
        let mut w = self.follow(true)?;
        unsafe {
            if GetForegroundWindow() != h {
                SetForegroundWindow(h);
            }
        }
        w.refresh_application()?;
        Ok(w)
    }
}

#[cfg(test)]
mod tests;

impl Selection {
    pub(super) fn image_matches(&self, path: &std::path::Path) -> bool {
        Owner::read(self.pid, None).is_ok_and(|o| {
            o.image
                .path
                .as_os_str()
                .eq_ignore_ascii_case(path.as_os_str())
        })
    }

    /// Only the exact window the caller attached to. Never forward close to a replacement.
    pub fn request_close(&self, active: impl Fn() -> bool) -> Result<&'static str> {
        let current = self.tracker.state()?.clone();
        let h = self.handle as HWND;
        let id = foreground(Some(h))?;
        ensure!(
            current.handle == self.handle
                && current.pid == self.pid
                && current.tid == self.tid
                && current.owner.alive()?
                && id == current.identity()
                && id.title == self.title
                && id.class == self.class
                && unsafe { GetWindow(h, GW_OWNER).is_null() },
            "目标已变化，请重新接入"
        );
        ensure!(active(), "已断开");
        ensure!(
            unsafe { PostMessageW(h, WM_CLOSE, 0, 0) } != 0,
            "窗口拒绝关闭请求"
        );
        for _ in 0..30 {
            if !current.owner.alive()? {
                return Ok("exited");
            }
            if !active() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(if unsafe { IsWindowVisible(h) } == 0 {
            "windowClosed"
        } else {
            "pending"
        })
    }
}
