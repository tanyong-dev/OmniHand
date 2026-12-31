//! Separate consent scopes for one-shot reports and live diagnostics.
use std::{
    io::{self, BufRead, IsTerminal, Read, Write},
    net::{SocketAddrV4, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use snow::{Builder, TransportState};

use crate::{DeviceInfo, MAX_REPORT};

const HANDSHAKE: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PURPOSE: &[u8] = b"device-lab/report/v1";
const REQUEST: &[u8] = b"device.info";
const MAX_FRAME: usize = MAX_REPORT + 16 + 5;
const WAIT: Duration = Duration::from_secs(120);
const SETUP: Duration = Duration::from_secs(10);
const VERIFY: Duration = Duration::from_secs(90);

fn address(value: &str) -> Result<SocketAddrV4> {
    let addr: SocketAddrV4 = value.parse().context("请使用 IPv4:端口")?;
    ensure!(
        addr.port() != 0 && (addr.ip().is_private() || addr.ip().is_loopback()),
        "仅允许私网或本机 IPv4 地址和非零端口"
    );
    Ok(addr)
}

pub fn share(value: &str) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "分享需要在本机终端确认");
    let addr = address(value)?;
    let listener = TcpListener::bind(addr).context("无法绑定本机地址")?;
    listener.set_nonblocking(true)?;
    eprintln!("等待一次连接（120 秒），按 Ctrl+C 取消。\n控制端运行 device-lab connect {addr}");
    serve(accept_once(listener, WAIT)?, confirm)?;
    eprintln!("报告已发送，本次分享结束。");
    Ok(())
}

fn accept_once(listener: TcpListener, wait: Duration) -> Result<TcpStream> {
    accept_until(&listener, wait, || false)
}

fn accept_until(
    listener: &TcpListener,
    wait: Duration,
    mut stopped: impl FnMut() -> bool,
) -> Result<TcpStream> {
    let until = Instant::now() + wait;
    let stream = loop {
        ensure!(!stopped(), "已取消");
        ensure!(Instant::now() < until, "等待连接超时");
        match listener.accept() {
            Ok((s, peer)) => {
                address(&peer.to_string()).context("拒绝来自非私网的连接")?;
                break s;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e.into()),
        }
    };
    // macOS can inherit nonblocking mode from the listening socket.
    // Session reads are blocking with an absolute deadline.
    stream.set_nonblocking(false)?;
    Ok(stream)
}

pub fn connect(value: &str) -> Result<DeviceInfo> {
    ensure!(io::stdin().is_terminal(), "连接需要在本机终端确认");
    let addr = address(value)?;
    let stream = TcpStream::connect_timeout(&addr.into(), SETUP)
        .context("连接失败，请检查地址及设备端是否正在等待")?;
    fetch(stream, confirm)
}

fn confirm(code: &str, deadline: Instant) -> Result<()> {
    prompt(code, deadline, "仅传输系统、架构和逻辑处理器数量。")
}

fn prompt(code: &str, deadline: Instant, scope: &str) -> Result<()> {
    eprintln!(
        "校验码  {code}\n{scope}请核对两端全部字符。\n一致时在两端输入 yes 并回车，其他输入取消（{} 秒）。",
        deadline.saturating_duration_since(Instant::now()).as_secs() + 1
    );
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let ok = io::stdin().lock().take(16).read_line(&mut line);
        let _ = tx.send(ok.is_ok() && line.ends_with('\n') && line.trim() == "yes");
    });
    ensure!(
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("确认超时")?,
        "已取消分享"
    );
    Ok(())
}

struct Wire {
    stream: TcpStream,
    until: Instant,
}

impl Wire {
    fn remaining(&self) -> Result<Duration> {
        let left = self.until.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "会话超时");
        Ok(left)
    }

    fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            self.stream.set_read_timeout(Some(self.remaining()?))?;
            let n = match self.stream.read(buf) {
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    bail!("对端已取消或断开")
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    bail!("会话超时")
                }
                Err(err) => return Err(err).context("读取失败"),
            };
            ensure!(n != 0, "对端已取消或断开");
            buf = &mut buf[n..];
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Vec<u8>> {
        let mut header = [0; 2];
        self.read_exact(&mut header)?;
        let len = u16::from_be_bytes(header) as usize;
        ensure!((1..=MAX_FRAME).contains(&len), "消息长度无效");
        let mut bytes = vec![0; len];
        self.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        ensure!((1..=MAX_FRAME).contains(&data.len()), "消息长度无效");
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write_all(&(data.len() as u16).to_be_bytes())?;
        self.stream.write_all(data)?;
        Ok(())
    }
}

mod hub;
#[cfg(unix)]
pub use hub::mac::{broker, join_by_id, via};

enum Transport {
    Direct(Wire, Box<TransportState>),
    #[cfg(any(windows, test))]
    Stream(hub::Lane),
    #[cfg(unix)]
    Local(std::os::unix::net::UnixStream),
}

struct Session {
    until: Instant,
    io: Transport,
}

impl Session {
    // Workspace lanes are kept alive by the authenticated link and its heartbeats.
    // Direct CLI pairings keep their original absolute time limits.
    fn direct(&self) -> bool {
        matches!(self.io, Transport::Direct(..))
    }

    fn start(
        stream: TcpStream,
        initiator: bool,
        approve: impl FnOnce(&str, Instant) -> Result<()>,
    ) -> Result<Self> {
        Self::scoped(stream, initiator, PURPOSE, approve)
    }

    fn scoped(
        stream: TcpStream,
        initiator: bool,
        purpose: &[u8],
        approve: impl FnOnce(&str, Instant) -> Result<()>,
    ) -> Result<Self> {
        #[cfg(unix)]
        if initiator && let Some(path) = trust::selected() {
            return Self::device(stream, true, purpose, path, approve);
        }
        let pair = Builder::new(HANDSHAKE.parse()?).generate_keypair()?;
        let (mut session, code) = Self::handshake(stream, initiator, purpose, &pair.private)?;
        let deadline = Instant::now() + VERIFY;
        approve(&code, deadline)?;
        ensure!(Instant::now() < deadline, "确认已过期");
        session.until = deadline + SETUP;
        Ok(session)
    }

    fn handshake(
        stream: TcpStream,
        initiator: bool,
        purpose: &[u8],
        private: &[u8],
    ) -> Result<(Self, String)> {
        Self::handshake_with_key(stream, initiator, purpose, private, None)
    }

    fn handshake_with_key(
        stream: TcpStream,
        initiator: bool,
        purpose: &[u8],
        private: &[u8],
        psk: Option<&[u8; 32]>,
    ) -> Result<(Self, String)> {
        stream.set_nodelay(true)?;
        let mut wire = Wire {
            stream,
            until: Instant::now() + SETUP,
        };
        let builder = if let Some(key) = psk {
            Builder::new("Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s".parse()?).psk(3, key)?
        } else {
            Builder::new(HANDSHAKE.parse()?)
        };
        let builder = builder.prologue(purpose)?;
        let builder = builder.local_private_key(private)?;
        let mut hs = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        let mut buf = [0; MAX_FRAME];
        while !hs.is_handshake_finished() {
            if hs.is_my_turn() {
                let n = hs.write_message(&[], &mut buf)?;
                wire.send(&buf[..n])?;
            } else {
                let n = hs.read_message(&wire.recv()?, &mut buf)?;
                ensure!(n == 0, "握手数据不符合预期");
            }
        }
        let code = hs.get_handshake_hash()[..16]
            .chunks_exact(2)
            .map(|b| format!("{:02X}{:02X}", b[0], b[1]))
            .collect::<Vec<_>>()
            .join("-");
        let noise = hs.into_transport_mode()?;
        Ok((
            Self {
                until: wire.until,
                io: Transport::Direct(wire, Box::new(noise)),
            },
            code,
        ))
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        ensure!(Instant::now() < self.until, "会话超时");
        match &mut self.io {
            Transport::Direct(wire, noise) => {
                wire.until = self.until;
                let mut buf = [0; MAX_FRAME];
                let n = noise.write_message(data, &mut buf)?;
                wire.send(&buf[..n])
            }
            #[cfg(any(windows, test))]
            Transport::Stream(lane) => lane.send(data),
            #[cfg(unix)]
            Transport::Local(s) => hub::mac::put(s, data, self.until),
        }
    }
    fn recv(&mut self) -> Result<Vec<u8>> {
        ensure!(Instant::now() < self.until, "会话超时");
        match &mut self.io {
            Transport::Direct(wire, noise) => {
                wire.until = self.until;
                let mut buf = vec![0; MAX_FRAME];
                let n = noise.read_message(&wire.recv()?, &mut buf)?;
                buf.truncate(n);
                Ok(buf)
            }
            #[cfg(any(windows, test))]
            Transport::Stream(lane) => lane.recv(self.until),
            #[cfg(unix)]
            Transport::Local(s) => hub::mac::get(s, self.until),
        }
    }
    fn closer(&self, stop: Arc<AtomicBool>) -> Result<impl Fn() + Send + 'static + use<>> {
        let close: Box<dyn Fn() + Send> = match &self.io {
            Transport::Direct(w, _) => {
                let s = w.stream.try_clone()?;
                Box::new(move || {
                    let _ = s.shutdown(Shutdown::Both);
                })
            }
            #[cfg(unix)]
            Transport::Local(s) => {
                let s = s.try_clone()?;
                Box::new(move || {
                    let _ = s.shutdown(Shutdown::Both);
                })
            }
            #[cfg(any(windows, test))]
            Transport::Stream(_) => bail!("设备端由宿主停止"),
        };
        Ok(move || {
            stop.store(true, Ordering::Release);
            close()
        })
    }
}

fn serve(stream: TcpStream, approve: impl FnOnce(&str, Instant) -> Result<()>) -> Result<()> {
    let mut session = Session::start(stream, false, approve)?;
    if session.recv()? != REQUEST {
        bail!("只允许读取设备信息");
    }
    session.send(&serde_json::to_vec(&DeviceInfo::local()?)?)
}

fn fetch(
    stream: TcpStream,
    approve: impl FnOnce(&str, Instant) -> Result<()>,
) -> Result<DeviceInfo> {
    let mut session = Session::start(stream, true, approve)?;
    session.send(REQUEST)?;
    DeviceInfo::read(session.recv()?.as_slice())
}

#[cfg(any(windows, test))]
pub mod desktop;
pub mod extensions;
pub mod focus;
pub mod lab;
pub mod project;
pub mod signal;
pub mod trust;
#[cfg(any(windows, unix))]
pub mod video;
pub mod window;
use std::{
    net::Shutdown,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
fn cancellable(
    session: Session,
    task: impl FnOnce(Session, &Arc<AtomicBool>) -> Result<()>,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler(session.closer(stop.clone())?)?;
    let cancel = session.closer(stop.clone())?;
    thread::spawn(move || {
        let _ = io::stdin().lock().take(16).read_line(&mut String::new());
        cancel();
    });
    eprintln!("等待双方确认。按回车或 Ctrl+C 可随时结束。");
    let result = task(session, &stop);
    if stop.load(Ordering::Acquire) {
        eprintln!("本机已断开。");
        return Ok(());
    }
    result
}

mod monitor;
pub use monitor::{monitor, watch};

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sockets() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (listener.accept().unwrap().0, client)
    }

    #[test]
    fn accepted_socket_waits_for_delayed_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server_stream = accept_once(listener, SETUP).unwrap();
        let server = thread::spawn(move || serve(server_stream, |_, _| Ok(())));
        thread::sleep(Duration::from_millis(80));
        assert_eq!(
            fetch(client, |_, _| Ok(())).unwrap(),
            DeviceInfo::local().unwrap()
        );
        server.join().unwrap().unwrap();
    }

    #[test]
    fn idle_listener_expires() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(accept_once(listener, Duration::from_millis(20)).is_err());
        assert!(TcpStream::connect(addr).is_err());
    }

    #[test]
    fn only_explicit_local_endpoints() {
        for bad in [
            "0.0.0.0:9000",
            "127.0.0.1:0",
            "[::]:8888",
            "192.0.2.1:443",
            "localhost:9999",
            "10.0.1.2",
        ] {
            assert!(address(bad).is_err(), "{bad}");
        }
        for good in [
            "127.0.0.1:6000",
            "192.168.1.13:9000",
            "172.16.1.1:80",
            "10.1.1.1:9001",
        ] {
            assert!(address(good).is_ok(), "{good}");
        }
    }

    fn roundtrip() -> String {
        let (s, c) = sockets();
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            serve(s, |code, _| {
                tx.send(code.to_owned())?;
                Ok(())
            })
        });
        let mut seen = String::new();
        let report = fetch(c, |code, _| {
            seen = rx.recv_timeout(SETUP)?;
            ensure!(seen == code, "codes differ");
            Ok(())
        })
        .unwrap();
        server.join().unwrap().unwrap();
        assert_eq!(report, DeviceInfo::local().unwrap());
        seen
    }

    #[test]
    fn both_sides_match_and_reconnecting_requires_fresh_confirmation() {
        assert_ne!(roundtrip(), roundtrip());
    }

    #[test]
    fn either_side_can_decline() {
        for reject_at_agent in [false, true] {
            let (s, c) = sockets();
            let server = thread::spawn(move || {
                serve(s, move |_, _| {
                    ensure!(!reject_at_agent, "declined");
                    Ok(())
                })
            });
            let result = fetch(c, |_, _| {
                ensure!(reject_at_agent, "declined");
                Ok(())
            });
            assert!(result.is_err());
            assert!(server.join().unwrap().is_err());
        }
    }

    #[test]
    fn unsupported_request_is_refused() {
        let (s, c) = sockets();
        let server = thread::spawn(move || serve(s, |_, _| Ok(())));
        let mut client = Session::start(c, true, |_, _| Ok(())).unwrap();
        client.send(b"unknown").unwrap();
        assert!(client.recv().is_err());
        assert!(server.join().unwrap().is_err());
    }

    #[test]
    fn input_deadline_is_enforced_even_with_partial_data() {
        let (stream, mut c) = sockets();
        c.write_all(&[0]).unwrap();
        let mut wire = Wire {
            stream,
            until: Instant::now() + Duration::from_millis(100),
        };
        assert!(wire.recv().is_err());
    }

    #[test]
    fn invalid_frame_lengths_are_rejected_before_body() {
        for len in [0u16, MAX_FRAME as u16 + 1] {
            let (stream, mut c) = sockets();
            c.write_all(&len.to_be_bytes()).unwrap();
            let mut wire = Wire {
                stream,
                until: Instant::now() + SETUP,
            };
            assert_eq!(wire.recv().unwrap_err().to_string(), "消息长度无效");
        }
    }
}
