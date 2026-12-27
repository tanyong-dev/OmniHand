use super::{SETUP, Session, WAIT, accept_once, address, prompt};
use crate::{
    DeviceInfo,
    metrics::{Sample, Sampler},
};
use anyhow::{Result, ensure};
use std::{
    io::{self, IsTerminal},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

pub(super) const SCOPE: &[u8] = b"device-lab/monitor/v1";
pub(super) const EXTENDED: &[u8] = b"device-lab/monitor/v2";
const START: &[u8] = b"monitor.start";
const NEXT: &[u8] = b"monitor.next";
const LIMIT: Duration = Duration::from_secs(30 * 60);
const PERIOD: Duration = Duration::from_secs(1);

pub fn monitor(value: &str) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "会话需要在本机终端确认");
    let addr = address(value)?;
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    eprintln!("等待 120 秒。请在控制端运行 device-lab session {addr}");
    let stream = accept_once(listener, WAIT)?;
    run(stream, false, |session| transmit(session, || {}))
}

pub fn watch(value: &str, on_sample: impl FnMut(&DeviceInfo, Sample) -> Result<()>) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "会话需要在本机终端确认");
    #[cfg(unix)]
    if let Some(session) = super::hub::mac::open(value, EXTENDED).or_else(|err| {
        if err.to_string().contains("未知操作") {
            super::hub::mac::open(value, SCOPE)
        } else {
            Err(err)
        }
    })? {
        return super::cancellable(session, |s, _| receive(s, on_sample));
    }
    let stream = TcpStream::connect_timeout(&address(value)?.into(), SETUP)?;
    run(stream, true, |session| receive(session, on_sample))
}

fn run(stream: TcpStream, initiator: bool, task: impl FnOnce(Session) -> Result<()>) -> Result<()> {
    eprintln!("对端 {}", stream.peer_addr()?);
    let session = Session::scoped(stream, initiator, SCOPE, |code, deadline| {
        prompt(
            code,
            deadline,
            "持续共享设备信息、CPU、内存与显卡指标。控制端同一用户的本地程序及 MCP 可读，最长 30 分钟。",
        )
    })?;
    super::cancellable(session, |session, _| task(session))
}

pub(super) fn transmit(session: Session, ready: impl FnOnce()) -> Result<()> {
    transmit_version(session, ready, false)
}
pub(super) fn transmit_version(
    mut session: Session,
    ready: impl FnOnce(),
    extended: bool,
) -> Result<()> {
    ensure!(session.recv()? == START, "未授权的会话类型");
    let mut until = Instant::now() + LIMIT;
    session.until = until.min(Instant::now() + SETUP);
    session.send(&serde_json::to_vec(&DeviceInfo::local()?)?)?;
    let mut sampler = Sampler::new()?;
    ready();
    eprintln!("正在分享整机性能。按回车或 Ctrl+C 停止。");
    while Instant::now() < until {
        if !session.direct() {
            until = Instant::now() + LIMIT;
        }
        session.until = until.min(Instant::now() + SETUP);
        ensure!(session.recv()? == NEXT, "不支持的监控请求");
        thread::sleep(PERIOD.min(until.saturating_duration_since(Instant::now())));
        if Instant::now() >= until {
            break;
        }
        let mut sample = sampler.read();
        if !extended {
            sample.dedicated_used_bytes = None;
        }
        session.send(&serde_json::to_vec(&sample)?)?;
    }
    eprintln!("已到分享时限，连接结束。");
    Ok(())
}

fn receive(
    mut session: Session,
    mut on_sample: impl FnMut(&DeviceInfo, Sample) -> Result<()>,
) -> Result<()> {
    session.send(START)?;
    let info = DeviceInfo::read(session.recv()?.as_slice())?;
    let mut until = Instant::now() + LIMIT;
    while Instant::now() < until {
        if !session.direct() {
            until = Instant::now() + LIMIT;
        }
        session.until = until.min(Instant::now() + SETUP);
        session.send(NEXT)?;
        let sample = Sample::parse(&session.recv()?)?;
        on_sample(&info, sample)?;
    }
    Ok(())
}
