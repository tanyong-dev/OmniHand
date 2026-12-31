#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(any(windows, test))]
#[path = "device-desk/defaults.rs"]
mod defaults;
#[cfg(windows)]
#[path = "device-desk/discovery.rs"]
mod discovery;
#[cfg(windows)]
#[path = "device-desk/lan.rs"]
mod lan;
#[cfg(any(windows, test))]
#[path = "device-desk/lan_scope.rs"]
mod lan_scope;
#[cfg(any(windows, test))]
#[path = "device-desk/update.rs"]
mod update;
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
