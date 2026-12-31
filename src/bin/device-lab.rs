#![forbid(unsafe_code)]

#[cfg(unix)]
#[path = "device-lab/assist.rs"]
mod assist;
#[cfg(unix)]
#[path = "device-lab/console.rs"]
mod console;
#[cfg(unix)]
#[path = "device-lab/events.rs"]
mod events;
#[cfg(unix)]
#[path = "device-lab/live.rs"]
mod live;
#[cfg(unix)]
#[path = "device-lab/mcp.rs"]
mod mcp;
#[cfg(unix)]
#[path = "device-lab/ssh.rs"]
mod ssh;
#[cfg(unix)]
#[path = "device-lab/view.rs"]
mod view;

use anyhow::{Result, bail};
use device_lab::{DeviceInfo, pairing};
use std::{env, io};

const USAGE: &str = "用法\n  device-lab inspect             从标准输入读取 JSON 报告\n  device-lab connect IPv4:端口   核对校验码并读取一次设备报告\n  device-lab local               本机性能 JSON 流\n  device-lab session IPv4:端口 [--json]   持续监控（最长 30 分钟）\n  device-lab sessions            列出活动会话\n  device-lab metrics 会话编号     获取实时指标\n  device-lab mcp-lab             AI 跨设备调试（配合 Mac 控制台）\n  device-lab mcp                 启动本地 stdio MCP 服务\n  device-lab window IPv4:端口 [--click]  连接选定窗口\n  device-lab windows              列出窗口会话\n  device-lab capture 会话编号 新文件.png [--native]\n  device-lab click 会话编号 截图编号 x y\n  device-lab mcp-window           启动窗口 MCP\n  device-lab send IPv4:端口 文件.zip\n  device-lab logs IPv4:端口 [--on-error 只读窗口编号 新目录]";

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    #[cfg(unix)]
    let args = match args.as_slice() {
        [cmd] if cmd == "attended-desktop" => return assist::run(),
        [cmd] if cmd == "desktop-id" => {
            println!(
                "{}",
                pairing::signal::assist::Share::cached_number().unwrap_or_default()
            );
            return Ok(());
        }
        [cmd] if cmd == "desktop-recent" => {
            println!(
                "{}",
                serde_json::to_string(&pairing::signal::assist::Desktop::recent()?)?
            );
            return Ok(());
        }
        [cmd, id] if cmd == "desktop-forget" => {
            return pairing::signal::assist::Desktop::forget(id.parse()?);
        }
        [cmd, id] if matches!(cmd.as_str(), "signal-status" | "signal-info") => {
            let (online, number) = pairing::signal::presence(id)?;
            if cmd == "signal-status" {
                println!("{online}");
            } else {
                println!("{}", serde_json::json!({"online":online,"number":number}));
            }
            return Ok(());
        }
        [cmd, id] if cmd == "discovery-hint" => {
            println!("{}", pairing::trust::discovery_hint(id)?);
            return Ok(());
        }
        [cmd, id] if cmd == "forget-device" => {
            return pairing::trust::forget(&pairing::trust::console_path(id)?);
        }
        [cmd, id, rest @ ..] if cmd == "--via" => {
            pairing::via(id)?;
            rest.to_vec()
        }
        [cmd, id, rest @ ..] if cmd == "--desktop" => {
            pairing::trust::select(id)?;
            rest.to_vec()
        }
        _ => args,
    };
    match args.as_slice() {
        #[cfg(unix)]
        [cmd, ip, profile, rest @ ..] if cmd == "ssh-worker" && rest.len() <= 1 => {
            return ssh::start(ip, profile, rest.first().map(String::as_str));
        }
        #[cfg(unix)]
        [cmd, number, token, session] if cmd == "join-by-id" => {
            pairing::join_by_id(number, token, session)?
        }
        #[cfg(unix)]
        [cmd, addr, id, rest @ ..]
            if rest.len() <= 1
                && matches!(
                    cmd.strip_prefix("signal-").unwrap_or(cmd),
                    "hub" | "resume" | "hub-ssh" | "resume-ssh"
                ) =>
        {
            pairing::broker(
                addr,
                id,
                cmd.strip_prefix("signal-")
                    .unwrap_or(cmd)
                    .starts_with("resume"),
                cmd.starts_with("signal-"),
                cmd.ends_with("-ssh"),
                rest.first().map(String::as_str),
            )?
        }
        [cmd] if cmd == "inspect" => println!("{}", DeviceInfo::read(io::stdin().lock())?),
        [cmd, addr] if cmd == "connect" => {
            println!("{}", pairing::connect(addr)?)
        }
        #[cfg(unix)]
        [cmd, addr] if cmd == "session" => live::start(addr, false)?,
        #[cfg(unix)]
        [cmd, addr, flag] if cmd == "session" && flag == "--json" => live::start(addr, true)?,
        #[cfg(unix)]
        [cmd] if cmd == "local" => live::local()?,
        #[cfg(unix)]
        [cmd] if cmd == "sessions" => println!("{}", live::list()?),
        #[cfg(unix)]
        [cmd, id] if cmd == "metrics" => println!("{}", live::snapshot(id)?),
        #[cfg(unix)]
        [cmd] if cmd == "console-bridge" => console::serve()?,
        #[cfg(unix)]
        [cmd] if cmd == "mcp" || cmd == "mcp-lab" || cmd == "mcp-window" => mcp::run(cmd)?,
        #[cfg(unix)]
        [cmd, addr] if cmd == "window" => view::start(addr, false, None)?,
        #[cfg(unix)]
        [cmd, addr, flag] if cmd == "window" && flag == "--click" => view::start(addr, true, None)?,
        #[cfg(unix)]
        [cmd, addr, id] if cmd == "run-window" => view::start(
            addr,
            !matches!(id.as_str(), "desktop" | "desktop-control"),
            Some(id),
        )?,
        #[cfg(unix)]
        [cmd, id] if cmd == "desktop-pointer" => view::pointer_feed(id)?,
        #[cfg(unix)]
        [cmd, token, addr] if cmd == "extension-request" => {
            use std::io::Read;
            let request = serde_json::from_reader(io::stdin().lock().take(4096))?;
            println!("{}", pairing::extensions::request(token, addr, request)?)
        }
        #[cfg(unix)]
        [cmd, token, addr] if cmd == "available-windows" => {
            println!("{}", pairing::focus::windows(token, addr)?)
        }
        #[cfg(unix)]
        [cmd, token, addr] if cmd == "select-window" => {
            use std::io::Read;
            let q = serde_json::from_reader(io::stdin().lock().take(4096))?;
            println!("{}", pairing::focus::resolve(token, addr, q)?);
        }
        #[cfg(unix)]
        [cmd] if cmd == "windows" => println!("{}", view::list()?),
        #[cfg(unix)]
        [cmd, token, addr, id, edge, fps] if cmd == "video-feed" => {
            view::video(token, addr, id, edge.parse()?, fps.parse()?)?
        }
        #[cfg(unix)]
        [cmd, id, edge] if cmd == "preview-feed" => view::feed(id, edge.parse()?)?,
        #[cfg(unix)]
        [cmd, id] if cmd == "input" => println!("{}", view::input_stdin(id)?),
        #[cfg(unix)]
        [cmd, id, path] if cmd == "capture" => view::save(id, path, false)?,
        #[cfg(unix)]
        [cmd, id, path, flag] if cmd == "capture" && flag == "--native" => {
            view::save(id, path, true)?
        }
        #[cfg(unix)]
        [cmd, id, frame, x, y] if cmd == "click" => println!(
            "{}",
            view::click(id, frame.clone(), x.parse()?, y.parse()?, || true)?
        ),
        [cmd, addr, file] if cmd == "send" => pairing::lab::send(addr, file)?,
        [cmd, addr] if cmd == "logs" => {
            pairing::lab::follow(addr, false, |s| println!("[日志] {s}"))?
        }
        #[cfg(unix)]
        [cmd, addr, flag, id, folder] if cmd == "logs" && flag == "--on-error" => {
            events::follow(addr, id, folder)?
        }
        [cmd] if cmd == "--help" || cmd == "-h" => println!("{USAGE}"),
        _ => bail!(USAGE),
    }
    Ok(())
}
