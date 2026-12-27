// Only read product metadata from known executable locations. Do not start a browser.
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::Path,
};
#[cfg(windows)]
fn version(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let n = GetFileVersionInfoSizeW(file.as_ptr(), std::ptr::null_mut());
        if !(1..=4_194_304).contains(&n) {
            return None;
        }
        let mut bytes = vec![0u8; n as usize];
        let mut p = std::ptr::null_mut();
        let mut len = 0;
        if GetFileVersionInfoW(file.as_ptr(), 0, n, bytes.as_mut_ptr().cast()) == 0
            || VerQueryValueW(bytes.as_ptr().cast(), [92u16, 0].as_ptr(), &mut p, &mut len) == 0
            || p.is_null()
            || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let v = p.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        if v.dwSignature != 0xfeef04bd {
            return None;
        }
        let (a, b) = (v.dwFileVersionMS, v.dwFileVersionLS);
        Some(format!(
            "{}.{}.{}.{}",
            a >> 16,
            a & 65535,
            b >> 16,
            b & 65535
        ))
    }
}
#[cfg(not(windows))]
fn version(_: &Path) -> Option<String> {
    None
}
fn probe() -> Value {
    let mut found = Vec::new();
    for (product, relative) in [
        ("Chrome", "Google/Chrome/Application/chrome.exe"),
        ("Edge", "Microsoft/Edge/Application/msedge.exe"),
    ] {
        for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            let Some(root) = std::env::var_os(key) else {
                continue;
            };
            let path = Path::new(&root).join(relative);
            if path.is_absolute() && path.is_file() {
                found.push(json!({"product":product,"version":version(&path)}));
                break;
            }
        }
    }
    json!({"browsers":found})
}
fn main() -> io::Result<()> {
    let req: Value = serde_json::from_reader(io::stdin().take(1024))?;
    if req != json!({"api":1,"tool":"browser_probe"}) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    serde_json::to_writer(io::stdout(), &json!({"api":1,"result":probe()}))?;
    Ok(())
}
