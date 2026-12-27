#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
#[path = "device-desk/win.rs"]
mod win;

#[cfg(windows)]
fn main() {
    win::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("OmniHand 设备端界面仅支持 Windows");
}
