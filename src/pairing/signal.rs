//! Opt-in rendezvous for a paired device or a one-time password invitation.
//! Only encrypted candidates go through the service. The workspace stays direct.
use super::*;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};

pub mod assist;
mod host;
#[cfg(any(windows, test))]
pub(super) use host::Host;
mod direct;

const DOMAIN: &str = "signal.tanyarc.com";
const URL: &str = "wss://signal.tanyarc.com/v1/signal";
const DEADLINE: Duration = Duration::from_secs(8);
type Socket = WebSocket<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| anyhow::anyhow!("无法生成随机数"))?;
    Ok(out)
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

struct Pair {
    room: [u8; 32],
    request: XChaCha20Poly1305,
    response: XChaCha20Poly1305,
}
impl Pair {
    fn load(path: &Path) -> Result<Self> {
        Self::derive(&trust::load(path)?.context("请先完成设备配对")?)
    }
    fn derive(record: &[u8; 64]) -> Result<Self> {
        use snow::{
            params::DHChoice,
            resolvers::{CryptoResolver, DefaultResolver},
        };
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .context("配对身份不可用")?;
        dh.set(&record[..32]);
        let mut shared = [0; 32];
        dh.dh(&record[32..], &mut shared)?;
        ensure!(shared != [0; 32], "配对身份无效");
        Self::keys(&shared)
    }
    fn keys(shared: &[u8; 32]) -> Result<Self> {
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(b"OmniHand/signal/v1"), shared);
        let key = |purpose: &[u8]| {
            let mut bytes = [0; 32];
            kdf.expand(purpose, &mut bytes)
                .expect("32-byte HKDF output");
            bytes
        };
        Ok(Self {
            room: key(b"room"),
            request: XChaCha20Poly1305::new(&key(b"request").into()),
            response: XChaCha20Poly1305::new(&key(b"response").into()),
        })
    }
    fn header(&self, kind: u8) -> Vec<u8> {
        [&[kind][..], &self.room].concat()
    }
}
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn invitation(number: u32, password: &str) -> Result<(Pair, [u8; 32])> {
    ensure!(
        (100_000_000..1_000_000_000).contains(&number),
        "请输入 9 位设备 ID"
    );
    ensure!(
        password.len() == 16 && password.bytes().all(|b| ALPHABET.contains(&b)),
        "请输入 16 位随机密码"
    );
    let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(&number.to_be_bytes()), password.as_bytes());
    let mut shared = [0; 32];
    let mut psk = [0; 32];
    hk.expand(b"OmniHand/enroll/room/v1", &mut shared)
        .expect("32 bytes");
    hk.expand(b"OmniHand/enroll/noise/v1", &mut psk)
        .expect("32 bytes");
    Ok((Pair::keys(&shared)?, psk))
}

fn seal(key: &XChaCha20Poly1305, value: &impl Serialize) -> Result<Vec<u8>> {
    let nonce = XNonce::from(random::<24>()?);
    let data = key
        .encrypt(&nonce, serde_json::to_vec(value)?.as_slice())
        .map_err(|_| anyhow::anyhow!("信令加密失败"))?;
    Ok([nonce.as_slice(), &data].concat())
}
fn open<T: serde::de::DeserializeOwned>(key: &XChaCha20Poly1305, data: &[u8]) -> Result<T> {
    ensure!((40..=2048).contains(&data.len()), "信令长度无效");
    let nonce = XNonce::try_from(&data[..24])?;
    let bytes = key
        .decrypt(&nonce, &data[24..])
        .map_err(|_| anyhow::anyhow!("信令来源不匹配"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn server() -> Result<SocketAddrV4> {
    (DOMAIN, 443)
        .to_socket_addrs()?
        .find_map(|a| {
            if let SocketAddr::V4(v) = a {
                Some(v)
            } else {
                None
            }
        })
        .context("无法解析协调服务地址")
}

fn connect_ws(server: SocketAddrV4, local: Option<Ipv4Addr>) -> Result<(Socket, TcpStream)> {
    for attempt in 0..3 {
        match connect_once(server, local) {
            Err(error) if attempt < 2 && error.downcast_ref::<io::Error>().is_some() => {
                continue;
            }
            result => return result,
        }
    }
    unreachable!()
}
fn connect_once(server: SocketAddrV4, local: Option<Ipv4Addr>) -> Result<(Socket, TcpStream)> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    if let Some(ip) = local {
        socket.bind(&SocketAddr::from((ip, 0)).into())?;
    }
    socket
        .connect_timeout(&SocketAddr::V4(server).into(), Duration::from_secs(3))
        .context("信令服务器连接失败")?;
    let mut tcp: TcpStream = socket.into();
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(Duration::from_secs(2)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(2)))?;
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(
        deprecated,
        reason = "Use the same ring provider as QUIC on Windows GNU and macOS"
    )]
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let mut tls = rustls::ClientConnection::new(Arc::new(config), DOMAIN.try_into()?)?;
    tls.complete_io(&mut tcp).context("协调服务 TLS 连接失败")?;
    let stream = rustls::StreamOwned::new(tls, tcp.try_clone()?);
    let cfg = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_message_size(Some(2048))
        .max_frame_size(Some(2048));
    let (mut ws, _) = tungstenite::client::client_with_config(URL, stream, Some(cfg)).map_err(
        |err| match err {
            tungstenite::HandshakeError::Interrupted(_) => {
                io::Error::new(io::ErrorKind::TimedOut, "协调服务 WebSocket 超时").into()
            }
            tungstenite::HandshakeError::Failure(e) => {
                anyhow::anyhow!("协调服务 WebSocket 握手失败 {e}")
            }
        },
    )?;
    // Set timeouts on the actual TLS transport. On Windows a duplicated
    // socket can retain the handshake timeout, shorter than our 5s heartbeat.
    let transport = &mut ws.get_mut().sock;
    transport.set_read_timeout(Some(Duration::from_secs(15)))?;
    transport.set_write_timeout(Some(Duration::from_secs(6)))?;
    Ok((ws, tcp))
}

#[cfg(unix)]
pub fn presence(id: &str) -> Result<(bool, Option<u32>)> {
    lookup(&Pair::load(&trust::console_path(id)?)?)
}

#[cfg(unix)]
fn lookup(pair: &Pair) -> Result<(bool, Option<u32>)> {
    let (mut ws, _) = connect_ws(server()?, None)?;
    ws.send(Message::binary(pair.header(b'Q')))?;
    let reply = ws.read()?.into_data();
    match reply.as_ref() {
        [0] => Ok((false, None)),
        [1] => Ok((true, None)),
        [1, rest @ ..] => {
            let n: u32 = open(&pair.response, rest)?;
            ensure!((100_000_000..1_000_000_000).contains(&n), "设备 ID 无效");
            Ok((true, Some(n)))
        }
        _ => bail!("无效的在线状态"),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: [u8; 16],
    time: u64,
    udp: Option<direct::Candidates>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    id: [u8; 16],
    tcp: SocketAddrV4,
    udp: Option<direct::Candidates>,
    certificate: Vec<u8>,
}

#[cfg(unix)]
pub(super) fn dial(
    record: &Path,
    previous: SocketAddrV4,
) -> Result<(TcpStream, Option<SocketAddrV4>)> {
    let (socket, addr, tcp) = invite(&Pair::load(record)?, Some(previous), None)?;
    Ok((socket, tcp.then_some(addr)))
}

#[cfg(unix)]
pub(super) fn join(record: &Path, number: u32, password: &str) -> Result<(Session, SocketAddrV4)> {
    ensure!(!record.try_exists()?, "已配对，请直接连接");
    let (pair, psk) = invitation(number, password)?;
    let (socket, addr, _) = invite(&pair, None, Some(number))?;
    let session =
        Session::device_with_key(socket, true, hub::PURPOSE, record, Some(&psk), |_, _| {
            eprintln!("已验证调试配对密码");
            Ok(())
        })?;
    Ok((session, addr))
}

#[derive(Debug)]
struct InvitationUnavailable;
impl std::fmt::Display for InvitationUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("请检查设备 ID、密码和对方的共享模式")
    }
}
impl std::error::Error for InvitationUnavailable {}

fn invite(
    pair: &Pair,
    previous: Option<SocketAddrV4>,
    number: Option<u32>,
) -> Result<(TcpStream, SocketAddrV4, bool)> {
    let dest = server()?;
    let (mut ws, tcp) = connect_ws(dest, None)?;
    let SocketAddr::V4(local) = tcp.local_addr()? else {
        bail!("无 IPv4 出口")
    };
    let udp = direct::gather(*local.ip(), dest).ok();
    let request = Request {
        id: random()?,
        time: now()?,
        udp: udp.as_ref().map(|u| u.1),
    };
    let mut msg = if let Some(n) = number {
        let mut data = pair.header(b'I');
        data.extend(n.to_be_bytes());
        data
    } else {
        pair.header(b'C')
    };
    msg.extend(seal(&pair.request, &request)?);
    ensure!(msg.len() <= 512, "协调请求过大");
    ws.send(Message::binary(msg))?;
    let reply = ws.read()?.into_data();
    if reply.as_ref() == [0] {
        if number.is_some() {
            return Err(InvitationUnavailable.into());
        }
        bail!("设备未上线或正忙，请确认 Windows 已开启跨网连接");
    }
    let response: Response = open(&pair.response, &reply)?;
    ensure!(
        response.id == request.id && response.tcp.ip().is_private() && response.tcp.port() != 0,
        "无效的直连地址"
    );
    drop(ws);
    drop(tcp);
    if previous.is_some_and(|addr| addr != response.tcp)
        && let Ok(s) = TcpStream::connect_timeout(&response.tcp.into(), Duration::from_millis(1400))
    {
        return Ok((s, response.tcp, true));
    }
    let (socket, _) = udp.context("无法建立 UDP 直连")?;
    let peer = response.udp.context("对方未提供 UDP 直连地址")?;
    let stream = direct::dial(socket, peer, response.certificate, request.id)?;
    Ok((stream, response.tcp, false))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn records() -> ([u8; 64], [u8; 64]) {
        let key = || {
            Builder::new(HANDSHAKE.parse().unwrap())
                .generate_keypair()
                .unwrap()
        };
        let a = key();
        let b = key();
        (
            [a.private, b.public].concat().try_into().unwrap(),
            [b.private, a.public].concat().try_into().unwrap(),
        )
    }

    #[test]
    fn messages_require_the_pair_and_correct_direction() -> Result<()> {
        let (a, b) = records();
        let mac = Pair::derive(&a)?;
        let host = Pair::derive(&b)?;
        assert_eq!(mac.room, host.room);
        let req = Request {
            id: random()?,
            time: now()?,
            udp: None,
        };
        let mut data = seal(&mac.request, &req)?;
        let got: Request = open(&host.request, &data)?;
        assert_eq!(req.id, got.id);
        assert!(open::<Request>(&host.response, &data).is_err());
        let wrong = Pair::derive(&records().0)?;
        assert_ne!(wrong.room, mac.room);
        assert!(open::<Request>(&wrong.request, &data).is_err());
        data[24] ^= 1;
        assert!(open::<Request>(&host.request, &data).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "explicit live test uses temporary identities and the configured public rendezvous"]
    fn live_rendezvous() -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let (a, b) = records();
        let dir = std::env::temp_dir().join(window::identifier()?);
        std::fs::create_dir(&dir)?;
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let mac = dir.join("mac");
        let host = dir.join("host");
        for (path, data) in [(&mac, a), (&host, b)] {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?
                .write_all(&data)?;
        }
        let dest = server()?;
        let (mut probe, tcp) = connect_ws(dest, None).context("offline query")?;
        let SocketAddr::V4(addr) = tcp.local_addr()? else {
            bail!("IPv4 required")
        };
        let pair = Pair::load(&mac)?;
        probe.send(Message::binary(pair.header(b'P')))?;
        ensure!(
            probe.read()?.into_data().as_ref() == [0],
            "unexpected presence"
        );
        let job = desktop::Job::start(
            "127.0.0.1:47329",
            desktop::Operation::Workspace(desktop::Mode::Full),
            host.clone(),
        )?;
        job.set_signal(true, &host, &addr.to_string())?;
        let start = Instant::now();
        while !job.signal_online() && start.elapsed() < Duration::from_secs(25) {
            thread::sleep(Duration::from_millis(100));
        }
        ensure!(job.signal_online(), "host failed to register");
        thread::sleep(Duration::from_secs(6));
        let (mut probe, _) = connect_ws(dest, None).context("online query")?;
        probe.send(Message::binary(pair.header(b'P')))?;
        ensure!(
            probe.read()?.into_data().as_ref() == [1],
            "missing presence"
        );
        let (socket, candidate) = dial(&mac, addr).context("direct invitation")?;
        ensure!(candidate.is_none(), "expected direct UDP");
        let mut s = Session::device(socket, true, hub::PURPOSE, &mac, |_, _| {
            bail!("must never prompt")
        })?;
        s.send(b"connect")?;
        assert_eq!(s.recv()?, b"full");
        job.set_signal(false, &host, &addr.to_string())?;
        assert!(!job.signal_online());
        assert!(s.recv().is_err());
        Ok(())
    }

    #[test]
    fn invite_keys_bind_password_and_number() -> Result<()> {
        let (a, k) = invitation(123456789, "ABCDEFGHJKLMNPQR")?;
        let (b, x) = invitation(123456789, "ABCDEFGHJKLMNPQS")?;
        let (c, y) = invitation(123456780, "ABCDEFGHJKLMNPQR")?;
        assert_ne!(a.room, b.room);
        assert_ne!(a.room, c.room);
        assert_ne!(k, x);
        assert_ne!(k, y);
        assert!(invitation(12, "ABCDEFGHJKLMNPQR").is_err());
        assert!(invitation(123456789, "").is_err());
        Ok(())
    }
    #[test]
    #[ignore = "uses a temporary host and the public number registry"]
    fn live_number_enrollment() -> Result<()> {
        let dir = std::env::temp_dir().join(window::identifier()?);
        std::fs::create_dir(&dir)?;
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let mac = dir.join("mac");
        let host = dir.join("host");
        let route = UdpSocket::bind("0.0.0.0:0")?;
        route.connect(server()?)?;
        let addr = route.local_addr()?.to_string();
        let start = || -> Result<_> {
            let job = desktop::Job::start(
                "127.0.0.1:47325",
                desktop::Operation::Workspace(desktop::Mode::Ask),
                host.clone(),
            )?;
            job.set_signal(true, &host, &addr)?;
            Ok(job)
        };
        let online = |job: &desktop::Job| -> Result<(u32, Option<String>)> {
            let until = Instant::now() + Duration::from_secs(25);
            while !job.signal_online() && Instant::now() < until {
                thread::sleep(Duration::from_millis(100));
            }
            ensure!(job.signal_online(), "registration failed");
            job.signal_details().context("missing ID")
        };
        let job = start()?;
        let (number, old) = online(&job)?;
        let old = old.context("no password")?;
        job.refresh_password()?;
        let (same, password) = online(&job)?;
        assert_eq!(same, number);
        let password = password.context("missing refreshed password")?;
        assert_ne!(password, old);
        assert!(join(&mac, number, &old).is_err());
        assert!(!mac.exists() && !host.exists());
        let attempt = |password: String, approve: bool| -> Result<_> {
            let path = mac.clone();
            let handle = thread::spawn(move || join(&path, number, &password));
            let until = Instant::now() + Duration::from_secs(25);
            loop {
                if handle.is_finished() {
                    bail!("early exit: {:?}", handle.join().unwrap().err());
                }
                ensure!(Instant::now() < until, "missing approval");
                if let Ok(desktop::Event::Verify(q)) =
                    job.events.recv_timeout(Duration::from_millis(200))
                {
                    assert!(q.pairing && q.verified_invitation);
                    if approve {
                        q.allow_and_remember()
                    } else {
                        q.answer(false)
                    }
                    break;
                }
            }
            Ok(handle.join().unwrap())
        };
        ensure!(attempt(password, false)?.is_err());
        assert!(!mac.exists() && !host.exists());
        assert!(job.signal_details().unwrap().1.is_none());
        job.refresh_password()?;
        let (_, password) = online(&job)?;
        let (mut session, _) = attempt(password.unwrap(), true)??;
        session.send(b"connect")?;
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            ensure!(
                Instant::now() < until,
                "no trust request after verified password"
            );
            match job.events.recv_timeout(Duration::from_millis(200)) {
                Ok(desktop::Event::SaveTrust(ack)) => {
                    job.trust_current()?;
                    ack.send(())?;
                    break;
                }
                Ok(desktop::Event::Verify(_)) => bail!("unexpected second confirmation"),
                _ => {}
            }
        }
        assert_eq!(session.recv()?, b"full");
        assert!(mac.exists() && host.exists());
        ensure!(job.refresh_password().is_err());
        job.set_signal(false, &host, &addr)?;
        assert!(session.recv().is_err());
        job.set_signal(true, &host, &addr)?;
        let (again, pwd) = online(&job)?;
        assert_eq!(number, again);
        assert!(pwd.is_none());
        assert_eq!(Pair::load(&mac)?.room, Pair::load(&host)?.room);
        assert_eq!(lookup(&Pair::load(&mac)?)?, (true, Some(number)));
        Ok(())
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "requires the Swift console-test executable and a live signal service"]
    fn live_swift_login() -> Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        use std::process::{Command, Stdio};
        let dir = Path::new("/tmp").join(window::identifier()?);
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let host = dir.join("host");
        let route = UdpSocket::bind("0.0.0.0:0")?;
        route.connect(server()?)?;
        let addr = SocketAddrV4::new(
            match route.local_addr()? {
                SocketAddr::V4(a) => *a.ip(),
                _ => unreachable!(),
            },
            47321,
        );
        let job = desktop::Job::start(
            "127.0.0.1:47326",
            desktop::Operation::Workspace(desktop::Mode::Ask),
            host.clone(),
        )?;
        job.set_signal(true, &host, &addr.to_string())?;
        let until = Instant::now() + Duration::from_secs(25);
        while !job.signal_online() && Instant::now() < until {
            thread::sleep(Duration::from_millis(100));
        }
        ensure!(job.signal_online());
        let (number, password) = job.signal_details().unwrap();
        let mut ui = Command::new("target/release/console-test")
            .env("HOME", &dir)
            .arg("device-id")
            .arg(&dir)
            .stdin(Stdio::piped())
            .spawn()?;
        writeln!(ui.stdin.take().unwrap(), "{number}\n{}", password.unwrap())?;
        let until = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(status) = ui.try_wait()? {
                ensure!(status.success() && host.is_file(), "Swift client failed");
                break;
            }
            if Instant::now() >= until {
                let _ = ui.kill();
                let _ = ui.wait();
                bail!("Swift login timed out");
            }
            if let Ok(desktop::Event::Verify(q)) =
                job.events.recv_timeout(Duration::from_millis(100))
            {
                ensure!(q.pairing && q.verified_invitation);
                q.answer(true);
            }
        }
        Ok(())
    }
}
