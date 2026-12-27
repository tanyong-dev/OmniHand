#![forbid(unsafe_code)]

use anyhow::{Result, bail};
use device_lab::{DeviceInfo, pairing};
use std::env;

const USAGE: &str = "用法\n  device-agent info             输出本机 JSON 报告\n  device-agent share IPv4:端口   在指定本机地址等待一次配对并分享报告\n  device-agent session IPv4:端口  共享系统性能，最长 30 分钟\n  device-agent window IPv4:端口 [--click]  Windows 窗口分享\n  device-agent receive IPv4:端口 测试目录\n  device-agent launch 测试目录 程序.exe\n  device-agent logs IPv4:端口 测试目录 文件.log [--on-error]";

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "info" => println!("{}", serde_json::to_string(&DeviceInfo::local()?)?),
        [cmd, addr] if cmd == "share" => pairing::share(addr)?,
        [cmd, addr] if cmd == "session" => pairing::monitor(addr)?,
        #[cfg(windows)]
        [cmd, addr] if cmd == "window" => pairing::window::share(addr, false)?,
        #[cfg(windows)]
        [cmd, addr, flag] if cmd == "window" && flag == "--click" => {
            pairing::window::share(addr, true)?
        }
        [cmd, addr, folder] if cmd == "receive" => pairing::lab::receive(addr, folder)?,
        [cmd, folder, exe] if cmd == "launch" => pairing::lab::launch(folder, exe)?,
        [cmd, addr, folder, log] if cmd == "logs" => {
            pairing::lab::share_logs(addr, folder, log, false)?
        }
        [cmd, addr, folder, log, flag] if cmd == "logs" && flag == "--on-error" => {
            pairing::lab::share_logs(addr, folder, log, true)?
        }
        [cmd] if cmd == "--help" || cmd == "-h" => println!("{USAGE}"),
        _ => bail!(USAGE),
    }
    Ok(())
}
