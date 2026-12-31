//! Win32 adapter. Desktop pointer control requires its own host grant.
#![cfg(windows)]
use anyhow::{Result, ensure};
mod follow;
mod launch;
pub mod video;
use follow::Tracker;
pub use launch::Program;
use std::{
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::*,
    Storage::Xps::{PW_CLIENTONLY, PrintWindow},
    System::{RemoteDesktop::*, StationsAndDesktops::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn ask(text: &str) -> bool {
    // Both UTF-16 buffers remain live until the modal dialog returns.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide("OmniHand · 窗口调试").as_ptr(),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        ) == IDYES
    }
}

pub fn interactive() -> bool {
    // Refuse secure desktops and sessions without access to the active desktop.
    unsafe {
        let mut info = null_mut();
        let mut bytes = 0;
        if WTSQuerySessionInformationW(
            null_mut(),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut info,
            &mut bytes,
        ) == 0
            || info.is_null()
        {
            return false;
        }
        let unlocked = if (bytes as usize) >= size_of::<WTSINFOEXW>() {
            let s = info.cast::<WTSINFOEXW>().read_unaligned();
            s.Level == 1
                && s.Data.WTSInfoExLevel1.SessionState == WTSActive
                && s.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32
        } else {
            false
        };
        WTSFreeMemory(info.cast());
        if !unlocked {
            return false;
        }
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return false;
        }
        let mut name = [0u16; 128];
        let mut used = 0;
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            &mut used,
        );
        CloseDesktop(desk);
        ok != 0
            && String::from_utf16_lossy(
                &name[..name.iter().position(|&u| u == 0).unwrap_or(name.len())],
            )
            .eq_ignore_ascii_case("Default")
    }
}

#[derive(PartialEq, Eq)]
struct Identity {
    hwnd: HWND,
    pid: u32,
    tid: u32,
    title: String,
    class: String,
}

fn foreground(expected: Option<HWND>) -> Result<Identity> {
    ensure!(interactive(), "桌面不可用");
    // Handles are borrowed. Query only the foreground top-level window.
    unsafe {
        let hwnd = GetForegroundWindow();
        ensure!(expected.is_none_or(|handle| handle == hwnd), "窗口已切换");
        identify(hwnd)
    }
}

fn identify(hwnd: HWND) -> Result<Identity> {
    inspect_window(hwnd, false)
}
fn inspect_window(hwnd: HWND, include_minimized: bool) -> Result<Identity> {
    unsafe {
        ensure!(
            !hwnd.is_null()
                && hwnd != GetDesktopWindow()
                && hwnd != GetShellWindow()
                && GetAncestor(hwnd, GA_ROOT) == hwnd
                && IsWindowVisible(hwnd) != 0
                && IsWindowEnabled(hwnd) != 0
                && (include_minimized || IsIconic(hwnd) == 0)
                && IsHungAppWindow(hwnd) == 0,
            "请选择正在响应且未最小化的应用窗口"
        );
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        ensure!(
            tid != 0 && pid != 0 && pid != std::process::id(),
            "无法识别目标进程"
        );
        let mut buf = [0u16; 512];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        ensure!(n > 0, "无法读取窗口类型");
        let class = String::from_utf16_lossy(&buf[..n as usize]);
        ensure!(
            !matches!(
                class.as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Progman"
                    | "WorkerW"
                    | "ConsoleWindowClass"
                    | "CASCADIA_HOSTING_WINDOW_CLASS"
                    | "#32770"
            ),
            "请选择应用主窗口"
        );
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        ensure!(n > 0 && n < 511, "请选择有标题的应用窗口");
        let title = String::from_utf16_lossy(&buf[..n as usize]);
        ensure!(
            !title
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
            "窗口标题异常"
        );
        let mut affinity = 0;
        ensure!(
            GetWindowDisplayAffinity(hwnd, &mut affinity) == 0 || affinity == 0,
            "窗口不允许截图"
        );
        Ok(Identity {
            hwnd,
            pid,
            tid,
            title,
            class,
        })
    }
}

// Resolved locally. The peer never supplies a raw window handle.
#[derive(Clone)]
pub struct Selection {
    tracker: Tracker,
    handle: usize,
    pid: u32,
    tid: u32,
    title: String,
    class: String,
}

impl Selection {
    pub fn label(&self) -> String {
        self.tracker
            .label()
            .unwrap_or_else(|| format!("{}   ·   PID {}", self.title, self.pid))
    }
    pub fn list() -> Vec<Self> {
        Self::enumerate(false).unwrap_or_default()
    }
    pub fn applications() -> Result<Vec<Self>> {
        Self::enumerate(true)
    }
    fn enumerate(include_minimized: bool) -> Result<Vec<Self>> {
        struct Inventory {
            applications: bool,
            choices: Vec<Selection>,
        }
        unsafe extern "system" fn collect(hwnd: HWND, context: isize) -> i32 {
            // EnumWindows calls synchronously on this thread, while the Vec is borrowed.
            let inventory = unsafe { &mut *(context as *mut Inventory) };
            let choices = &mut inventory.choices;
            if let Ok(id) = inspect_window(hwnd, inventory.applications) {
                choices.push(Selection {
                    tracker: Tracker::default(),
                    handle: hwnd as usize,
                    pid: id.pid,
                    tid: id.tid,
                    title: id.title,
                    class: id.class,
                });
            }
            (choices.len() < 1024) as i32
        }
        ensure!(interactive(), "桌面不可用");
        let mut inventory = Inventory {
            applications: include_minimized,
            choices: Vec::new(),
        };
        ensure!(
            unsafe { EnumWindows(Some(collect), (&mut inventory as *mut Inventory) as isize) } != 0,
            "无法完整读取应用列表"
        );
        Ok(inventory.choices)
    }
    pub fn open(&self, click: bool) -> Result<Window> {
        ensure!(interactive(), "桌面不可用");
        let id = identify(self.handle as HWND)?;
        ensure!(
            id.pid == self.pid
                && id.tid == self.tid
                && id.title == self.title
                && id.class == self.class,
            "所选窗口已变化，请重新选择"
        );
        Ok(Window(id, click, None))
    }
}

pub struct Window(Identity, bool, Option<Tracker>);

impl Window {
    pub fn for_test_process(pid: u32) -> Result<Self> {
        // Only inspect titles or capture pixels after matching the test PID.
        let hwnd = unsafe { GetForegroundWindow() };
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
        }
        ensure!(owner == pid, "测试程序未在前台");
        let id = foreground(Some(hwnd))?;
        ensure!(id.pid == pid, "测试程序已变更");
        Ok(Self(id, true, None))
    }
    pub fn pick(clicks: bool) -> Result<Self> {
        // The desktop front end establishes per-monitor awareness at startup.
        unsafe {
            ensure!(
                AreDpiAwarenessContextsEqual(
                    GetThreadDpiAwarenessContext(),
                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
                ) != 0
                    || SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
                        != 0,
                "无法启用逐屏 DPI 感知"
            );
        }
        eprintln!("请在 5 秒内切到要分享的测试应用。请勿选择含敏感信息的窗口。");
        thread::sleep(Duration::from_secs(5));
        let id = foreground(None)?;
        let access = if clicks {
            "允许请求单击，每次都由你确认"
        } else {
            "仅查看，不能点击"
        };
        ensure!(
            ask(&format!(
                "分享这个窗口的客户区？\n\n{}\n进程 {}\n\n{}。Mac 同一用户的程序或 AI 助手可按需查看并保存画面。分享最长 10 分钟。请勿展示敏感内容。",
                id.title, id.pid, access
            )),
            "已拒绝分享"
        );
        Ok(Self(id, false, None))
    }

    pub fn geometry(&self) -> Result<[i32; 5]> {
        if let Some(t) = &self.2 {
            t.validate(&self.0)?;
        }
        ensure!(foreground(Some(self.0.hwnd))? == self.0, "窗口或焦点已变更");
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // The output buffers are initialized and the window is rechecked at each operation.
        unsafe {
            ensure!(
                GetClientRect(self.0.hwnd, &mut rect) != 0
                    && ClientToScreen(self.0.hwnd, &mut origin) != 0,
                "无法读取窗口位置"
            );
            let dpi = GetDpiForWindow(self.0.hwnd);
            ensure!(
                dpi > 0
                    && (1..=8192).contains(&rect.right)
                    && (1..=8192).contains(&rect.bottom)
                    && i64::from(rect.right) * i64::from(rect.bottom) <= 16_777_216,
                "窗口尺寸不支持"
            );
            Ok([origin.x, origin.y, rect.right, rect.bottom, dpi as i32])
        }
    }

    pub fn capture(&self, expected: [i32; 5]) -> Result<Vec<u8>> {
        ensure!(self.geometry()? == expected, "窗口已变更");
        let [_, _, w, h, _] = expected;
        // Print only this HWND. Never fall back to copying the desktop surface.
        let rgb = bitmap(Some(self.0.hwnd), [0, 0, w, h, 0])?;
        ensure!(self.geometry()? == expected, "截图期间窗口已变更");
        Ok(rgb)
    }

    pub fn approve(&self, x: i32, y: i32) -> bool {
        // The selected desktop target already carries the host's click setting.
        // CLI sessions retain the one-shot dialog. Both paths recheck geometry.
        if self.1 {
            return self.geometry().is_ok();
        }
        let start = Instant::now();
        let approved = ask(&format!(
            "允许在以下窗口单击一次？\n\n{}\n进程 {}\n客户区像素 ({x}, {y})\n\n仅在了解该操作后确认。按否取消，20 秒后失效。",
            self.0.title, self.0.pid
        ));
        thread::sleep(Duration::from_millis(150));
        approved && start.elapsed() < Duration::from_secs(20)
    }

    pub fn click(&self, expected: [i32; 5], x: i32, y: i32) -> Result<()> {
        self.pointer(expected, (x, y), Pointer::Single, &|| true)
    }
    pub fn interactive_input(&self) -> bool {
        self.1
    }
}
mod desktop_mouse;
pub use desktop_mouse::{DesktopAction, DesktopMouse};
mod input;
pub use input::Pointer;

struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
}
impl Drop for Surface {
    fn drop(&mut self) {
        // Restore the borrowed selection before releasing both owned objects.
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
            DeleteDC(self.dc);
        }
    }
}

pub fn desktop_geometry() -> Result<[i32; 5]> {
    ensure!(interactive(), "请先解锁 Windows 桌面");
    // Virtual desktop coordinates can have a negative origin.
    let [x, y, w, h] = unsafe {
        [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ]
        .map(|k| GetSystemMetrics(k))
    };
    ensure!(
        (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 16_777_216,
        "桌面尺寸过大，请选应用窗口"
    );
    Ok([x, y, w, h, 0])
}
pub fn desktop_capture(g: [i32; 5]) -> Result<Vec<u8>> {
    ensure!(desktop_geometry()? == g, "桌面布局已变更");
    let data = bitmap(None, g)?;
    ensure!(desktop_geometry()? == g, "桌面已切换");
    Ok(data)
}
fn bitmap(hwnd: Option<HWND>, [x, y, w, h, _]: [i32; 5]) -> Result<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // Dimensions were bounded in geometry(). A 32-bit DIB has exactly w*4
    // bytes per row. The image is cleared before the foreign window paints.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        ensure!(!dc.is_null(), "无法创建截图上下文");
        let mut surface = Surface {
            dc,
            bmp: null_mut(),
            old: null_mut(),
        };
        let mut bits = null_mut();
        surface.bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ensure!(
            !surface.bmp.is_null() && !bits.is_null(),
            "无法创建截图缓冲区"
        );
        surface.old = SelectObject(dc, surface.bmp);
        ensure!(!surface.old.is_null(), "无法选择位图");
        let size = (w as usize) * (h as usize) * 4;
        std::ptr::write_bytes(bits.cast::<u8>(), 0, size);
        let ok = if let Some(window) = hwnd {
            PrintWindow(window, dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT)
        } else {
            let source = GetDC(null_mut());
            ensure!(!source.is_null(), "无法读取桌面");
            let ok = BitBlt(dc, 0, 0, w, h, source, x, y, SRCCOPY | CAPTUREBLT);
            ReleaseDC(null_mut(), source);
            ok
        };
        ensure!(ok != 0 && GdiFlush() != 0, "画面不支持捕获");
        let data = std::slice::from_raw_parts(bits.cast::<u8>(), size);
        let mut rgb = Vec::with_capacity(size / 4 * 3);
        for pixel in data.chunks_exact(4) {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        ensure!(
            rgb.iter().any(|&b| b != 0),
            "捕获到全黑画面，未读取其他窗口"
        );
        Ok(rgb)
    }
}

// DPAPI user scope. No machine-wide keys or shared secrets in the binary.
pub fn protect_record(input: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::null;
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // DPAPI allocates the output with LocalAlloc. Copy and release before returning.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        ensure!(
            ok != 0 && !out.pbData.is_null(),
            "无法在当前 Windows 账户读取或保存配对"
        );
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    // A separate process owns this single, disposable test form. Never capture
    // or send a message to any other foreground process, even on timeout.
    #[test]
    fn isolated_form() -> Result<()> {
        unsafe {
            ensure!(
                SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0,
                "DPI init"
            );
        }
        ensure!(interactive(), "Desktop locked or unavailable");
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object Windows.Forms.Form
$form.Text = 'OmniHand - Isolated fixture'
$form.ClientSize = New-Object Drawing.Size(360,180)
$form.StartPosition='CenterScreen'
$form.TopMost=$true
$button=New-Object Windows.Forms.Button
$button.Dock='Fill'
$button.Text='OmniHand - Test button'
$button.BackColor='LightBlue'
$button.Add_Click({$button.Text='PASS';$button.BackColor='LimeGreen'})
$form.Controls.Add($button)
$timer=New-Object Windows.Forms.Timer
$timer.Interval=8000
$timer.Add_Tick({$form.Close()})
$timer.Start()
$form.Add_Shown({$form.Activate();[Console]::WriteLine("Fixture visible, focused="+$form.ContainsFocus)})
[void]$form.ShowDialog()
if($button.Text -ne 'PASS'){exit 1}
"#;
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .spawn()?;
        let result = (|| -> Result<()> {
            let until = Instant::now() + Duration::from_secs(7);
            loop {
                ensure!(Instant::now() < until, "Fixture never became foreground");
                thread::sleep(Duration::from_millis(100));
                let mut pid = 0;
                unsafe {
                    GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
                }
                if let Some(status) = child.try_wait()? {
                    anyhow::bail!("fixture exited {status}")
                }
                if pid != child.id() {
                    continue;
                }
                let Ok(id) = foreground(None) else { continue };
                if id.pid != 0 && id.pid == child.id() && id.title == "OmniHand - Isolated fixture"
                {
                    let w = Window(id, false, None);
                    thread::sleep(Duration::from_millis(250));
                    let g = w.geometry()?;
                    let before = w.capture(g)?;
                    println!("fixture client {}x{}, dpi {}", g[2], g[3], g[4]);
                    ensure!(w.click(g, -1, 1).is_err(), "invalid position accepted");
                    let mut moved = g;
                    moved[0] += 1;
                    ensure!(w.click(moved, 10, 10).is_err(), "moved geometry accepted");
                    w.click(g, g[2] / 2, g[3] / 2)?;
                    thread::sleep(Duration::from_millis(250));
                    let after = w.capture(g)?;
                    let green = |rgb: &[u8]| {
                        rgb.chunks_exact(3)
                            .filter(|p| p[1] > 150 && p[0] < 100 && p[2] < 100)
                            .count()
                    };
                    println!("green pixels {} -> {}", green(&before), green(&after));
                    ensure!(
                        green(&before) == 0 && green(&after) > after.len() / 8,
                        "no color change"
                    );
                    break;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(status.success(), "button event not received");
        Ok(())
    }
}

mod vram;
pub use vram::Vram;
