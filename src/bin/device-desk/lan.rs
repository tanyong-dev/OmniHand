//! Local Windows UI only. Neither the protocol nor MCP exposes this operation.
use crate::lan_scope::Scope;
use anyhow::{Result, ensure};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW, SystemInformation::GetSystemDirectoryW,
        Threading::GetExitCodeProcess,
    },
    UI::{Shell::*, WindowsAndMessaging::*},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Task(HANDLE, String);
impl Drop for Task {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Task {
    pub fn result(&self) -> Option<&str> {
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.0, &mut code) } == 0 {
            return Some("无法读取系统设置结果");
        }
        match code {
            259 => None,
            0 => Some(&self.1),
            _ => Some("系统未完成设置，请检查管理员权限和组织网络策略。"),
        }
    }
}

struct Settings {
    summary: String,
    scope: Option<Scope>,
}

// DialogBoxParamW runs synchronously. The caller owns Settings until the
// dialog closes. Only the dialog thread reads or updates it.
unsafe extern "system" fn settings_dialog(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, l);
                let settings = &*(l as *const Settings);
                SetDlgItemTextW(hwnd, 100, wide(&settings.summary).as_ptr());
            }
            WM_CLOSE => {
                EndDialog(hwnd, 0);
            }
            WM_COMMAND if w >> 16 == BN_CLICKED as usize => {
                let id = (w & 0xffff) as i32;
                let scope = match id {
                    IDCANCEL => {
                        EndDialog(hwnd, 0);
                        return 1;
                    }
                    1030 => Scope::Remove,
                    IDOK => {
                        let mut buf = [0u16; 64];
                        let n =
                            GetDlgItemTextW(hwnd, 102, buf.as_mut_ptr(), buf.len() as i32) as usize;
                        let input = String::from_utf16_lossy(&buf[..n]);
                        let parsed = if n == buf.len() - 1 {
                            Err(anyhow::anyhow!("请输入一个私网 IPv4 地址或网段"))
                        } else {
                            Scope::parse(&input)
                        };
                        match parsed {
                            Ok(scope) => scope,
                            Err(e) => {
                                MessageBoxW(
                                    hwnd,
                                    wide(&e.to_string()).as_ptr(),
                                    wide("请检查跨网段地址").as_ptr(),
                                    MB_ICONWARNING,
                                );
                                return 1;
                            }
                        }
                    }
                    _ => return 0,
                };
                let settings = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Settings;
                if !settings.is_null() {
                    (*settings).scope = Some(scope);
                }
                EndDialog(hwnd, 1);
            }
            _ => return 0,
        }
    }
    1
}

pub fn configure(hwnd: HWND, port: u16, adapter: &str, discover: bool) -> Result<Option<Task>> {
    let discovery = if discover {
        "设备发现（UDP 5353）仅限本地子网。"
    } else {
        "设备发现已关闭。"
    };
    let mut settings = Settings {
        summary: format!("允许本地子网访问共享端口 TCP {port}。{discovery}"),
        scope: None,
    };
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(102),
            hwnd,
            Some(settings_dialog),
            (&raw mut settings) as LPARAM,
        )
    };
    ensure!(result != -1, "无法打开局域网设置");
    let Some(scope) = settings.scope else {
        return Ok(None);
    };
    let script = scope.script(adapter, port, discover)?;
    // Use the Windows installation directory, never PATH or a shell file.
    let mut dir = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    ensure!(n > 0 && n < dir.len(), "无法定位 Windows 系统目录");
    let system = String::from_utf16(&dir[..n])?;
    let exe = wide(&format!(r"{system}\WindowsPowerShell\v1.0\powershell.exe"));
    let params = wide(&format!(
        "-NoLogo -NoProfile -NonInteractive -Command \"{script}\""
    ));
    let verb = wide("runas");
    let working = wide(&system);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        hwnd,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: exe.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: working.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    ensure!(
        unsafe { ShellExecuteExW(&mut info) } != 0 && !info.hProcess.is_null(),
        "未获得系统允许，局域网设置未完成"
    );
    let success = match scope {
        Scope::Local => format!("TCP {port} 已允许本地子网访问。"),
        Scope::Include(..) => format!(
            "TCP {port} 已允许本地子网和 {} 访问。请在 Mac 上手动添加设备。",
            scope.extra()
        ),
        Scope::Remove => format!("已移除此网卡上本应用为端口 {port} 添加的局域网规则。"),
    };
    Ok(Some(Task(info.hProcess, success)))
}
