//! Only paired endpoints participate. The UDP socket used for the Binding
//! request is reused for QUIC. The workspace still runs its own Noise handshake.
use super::*;
use quinn::{Connection, Endpoint};
use std::net::SocketAddrV4;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Candidates {
    local: SocketAddrV4,
    public: Option<SocketAddrV4>,
}

impl Candidates {
    fn addresses(self) -> impl Iterator<Item = SocketAddrV4> {
        [Some(self.local), self.public]
            .into_iter()
            .flatten()
            .filter(|addr| {
                let ip = addr.ip();
                addr.port() >= 1024
                    && !ip.is_unspecified()
                    && !ip.is_multicast()
                    && !ip.is_broadcast()
                    && !ip.is_link_local()
                    && (!ip.is_loopback() || cfg!(test))
            })
    }
}

fn mapped(udp: &UdpSocket, dest: SocketAddrV4) -> Result<SocketAddrV4> {
    let mut req = random::<20>()?;
    req[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
    let mut reply = [0u8; 33];
    udp.set_read_timeout(Some(Duration::from_millis(300)))?;
    for _ in 0..2 {
        udp.send_to(&req, dest)?;
        if let Ok((32, from)) = udp.recv_from(&mut reply)
            && from == SocketAddr::V4(dest)
            && reply[..4] == [1, 1, 0, 12]
            && reply[4..20] == req[4..]
            && reply[20..26] == [0, 32, 0, 8, 0, 1]
        {
            let port = u16::from_be_bytes(reply[26..28].try_into()?) ^ 0x2112;
            let ip = Ipv4Addr::from(u32::from_be_bytes(reply[28..32].try_into()?) ^ 0x2112a442);
            return Ok(SocketAddrV4::new(ip, port));
        }
    }
    bail!("未收到 STUN 应答")
}

pub(super) fn gather(ip: Ipv4Addr, mut dest: SocketAddrV4) -> Result<(UdpSocket, Candidates)> {
    let udp = UdpSocket::bind((ip, 0))?;
    let local = SocketAddrV4::new(ip, udp.local_addr()?.port());
    dest.set_port(3478);
    let public = mapped(&udp, dest).ok();
    udp.set_read_timeout(None)?;
    Ok((udp, Candidates { local, public }))
}

fn endpoint(sock: UdpSocket, server: Option<quinn::ServerConfig>) -> Result<Endpoint> {
    sock.set_nonblocking(true)?;
    Ok(Endpoint::new(
        Default::default(),
        server,
        sock,
        Arc::new(quinn::TokioRuntime),
    )?)
}

// Adapt a single ordered QUIC stream to the existing synchronous framed wire.
// Both ends are owned before any workspace data is written. Verify the exact
// connecting socket so a different local process cannot claim the bridge.
fn pair() -> Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let client = TcpStream::connect(listener.local_addr()?)?;
    let (server, addr) = listener.accept()?;
    ensure!(client.local_addr()? == addr, "本机通道冲突");
    server.set_nodelay(true)?;
    client.set_nodelay(true)?;
    Ok((client, server))
}

async fn pump(
    stream: TcpStream,
    conn: Connection,
    mut tx: quinn::SendStream,
    mut rx: quinn::RecvStream,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    stream.set_nonblocking(true)?;
    let mut tcp = tokio::net::TcpStream::from_std(stream)?;
    let (mut r, mut w) = tcp.split();
    let mut a = [0; 32768];
    let mut b = [0; 32768];
    let result = tokio::select! {
        result = async {
            loop {
                let n = r.read(&mut a).await?;
                if n == 0 {
                    tx.finish()?;
                    let _ = timeout(Duration::from_secs(1), tx.stopped()).await;
                    return Ok::<(), anyhow::Error>(());
                }
                tx.write_all(&a[..n]).await?;
            }
        } => result,
        result = async {
            while let Some(n) = rx.read(&mut b).await? {
                w.write_all(&b[..n]).await?;
            }
            Ok::<(), anyhow::Error>(())
        } => result,
        _ = withdrawn(&stop) => Ok(()),
    };
    conn.close(0u32.into(), b"");
    result
}

async fn withdrawn(stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

pub(super) fn dial(
    sock: UdpSocket,
    peer: Candidates,
    cert: Vec<u8>,
    id: [u8; 16],
) -> Result<TcpStream> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("direct-client".into())
        .spawn(move || {
            let run = || -> Result<()> {
                runtime()?.block_on(async move {
                    let mut roots = rustls::RootCertStore::empty();
                    roots.add(cert.into())?;
                    let mut endpoint = endpoint(sock, None)?;
                    endpoint.set_default_client_config(
                        quinn::ClientConfig::with_root_certificates(Arc::new(roots))?,
                    );
                    let mut attempts = tokio::task::JoinSet::new();
                    for addr in peer.addresses() {
                        let pending = endpoint.connect(addr.into(), "peer.omnihand.invalid")?;
                        attempts.spawn(pending);
                    }
                    let conn = timeout(Duration::from_secs(6), async {
                        while let Some(result) = attempts.join_next().await {
                            if let Ok(Ok(conn)) = result {
                                return Ok::<_, anyhow::Error>(conn);
                            }
                        }
                        bail!("没有可用直连地址")
                    })
                    .await??;
                    attempts.abort_all();
                    let (mut tx, rx) = conn.open_bi().await?;
                    tx.write_all(&id).await?;
                    let (stream, local) = pair()?;
                    sender
                        .send(stream)
                        .map_err(|_| anyhow::anyhow!("连接已取消"))?;
                    let result = pump(local, conn, tx, rx, Arc::new(AtomicBool::new(false))).await;
                    let _ = timeout(Duration::from_millis(500), endpoint.wait_idle()).await;
                    result
                })
            };
            let _ = run();
        })?;
    receiver
        .recv_timeout(DEADLINE)
        .context("无法建立设备直连，请检查 UDP 3478、两端网络或跨网段路由")
}

pub(super) fn listen(
    sock: UdpSocket,
    peer: Candidates,
    id: [u8; 16],
    stop: Arc<AtomicBool>,
    incoming: mpsc::SyncSender<TcpStream>,
) -> Result<Vec<u8>> {
    let cert = rcgen::generate_simple_self_signed(vec!["peer.omnihand.invalid".into()])?;
    let der = cert.cert.der().clone();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    let server = quinn::ServerConfig::with_single_cert(vec![der.clone()], key.into())?;
    thread::Builder::new()
        .name("direct-host".into())
        .spawn(move || {
            let run = || -> Result<()> {
                let poke = sock.try_clone()?;
                runtime()?.block_on(async move {
                    let ep = endpoint(sock, Some(server))?;
                    let cancelled = stop.clone();
                    let knock = tokio::spawn(async move {
                        for _ in 0..12 {
                            if cancelled.load(Ordering::Acquire) { break; }
                            for dest in peer.addresses() {
                                let _ = poke.send_to(&[0], dest);
                            }
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    });
                    let (conn, tx, rx) = timeout(Duration::from_secs(9), async {
                        let mut pending = tokio::task::JoinSet::new();
                        loop {
                            tokio::select! {
                                _ = withdrawn(&stop) => bail!("已暂停"),
                                next = ep.accept() => {
                                    let attempt = next.context("已关闭")?;
                                    if pending.len() >= 4 || !peer.addresses().any(|a| SocketAddr::V4(a) == attempt.remote_address()) {
                                        attempt.ignore();
                                        continue;
                                    }
                                    // Each route can finish independently. Only the winner receives the token.
                                    pending.spawn(async move {
                                        let conn = attempt.await?;
                                        let (tx, mut rx) = conn.accept_bi().await?;
                                        let mut token = [0; 16];
                                        rx.read_exact(&mut token).await?;
                                        ensure!(token == id, "无效的直连请求");
                                        Ok::<_, anyhow::Error>((conn, tx, rx))
                                    });
                                }
                                result = pending.join_next(), if !pending.is_empty() => {
                                    if let Some(Ok(Ok(chosen))) = result {
                                        return Ok::<_, anyhow::Error>(chosen);
                                    }
                                }
                            }
                        }
                    })
                    .await??;
                    knock.abort();
                    ensure!(!stop.load(Ordering::Acquire), "已暂停");
                    let (stream, local) = pair()?;
                    incoming
                        .try_send(stream)
                        .map_err(|_| anyhow::anyhow!("设备正忙"))?;
                    let result = pump(local, conn, tx, rx, stop).await;
                    let _ = timeout(Duration::from_millis(500), ep.wait_idle()).await;
                    result
                })
            };
            let _ = run();
        })?;
    Ok(der.to_vec())
}

#[cfg(all(test, unix))]
#[test]
fn direct_stream_is_bidirectional_and_stops_on_withdrawal() -> Result<()> {
    let make = || -> Result<_> {
        let udp = UdpSocket::bind("127.0.0.1:0")?;
        let SocketAddr::V4(local) = udp.local_addr()? else {
            unreachable!()
        };
        Ok((
            udp,
            Candidates {
                local,
                public: None,
            },
        ))
    };
    let (a, mac) = make()?;
    let (b, host) = make()?;
    let (send, recv) = mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let id = random()?;
    let cert = listen(b, mac, id, stop.clone(), send)?;
    let mut client = dial(a, host, cert, id)?;
    let mut peer = recv.recv_timeout(DEADLINE)?;
    peer.set_read_timeout(Some(DEADLINE))?;
    client.set_read_timeout(Some(DEADLINE))?;
    client.write_all(b"ping")?;
    let mut buf = [0; 4];
    peer.read_exact(&mut buf)?;
    assert_eq!(&buf, b"ping");
    peer.write_all(b"pong")?;
    client.read_exact(&mut buf)?;
    assert_eq!(&buf, b"pong");
    stop.store(true, Ordering::Release);
    assert_eq!(peer.read(&mut buf)?, 0);
    assert_eq!(client.read(&mut buf)?, 0);
    Ok(())
}

#[test]
fn binding_decodes_exact_ipv4_response() -> Result<()> {
    let server = UdpSocket::bind("127.0.0.1:0")?;
    let SocketAddr::V4(dest) = server.local_addr()? else {
        unreachable!()
    };
    server.set_read_timeout(Some(Duration::from_secs(2)))?;
    let worker = thread::spawn(move || -> Result<()> {
        let mut reply = [0u8; 32];
        let (n, peer) = server.recv_from(&mut reply)?;
        assert_eq!(n, 20);
        reply[..4].copy_from_slice(&[1, 1, 0, 12]);
        reply[20..].copy_from_slice(&[0, 32, 0, 8, 0, 1, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        server.send_to(&reply, peer)?;
        Ok(())
    });
    let udp = UdpSocket::bind("127.0.0.1:0")?;
    assert_eq!(
        mapped(&udp, dest)?,
        "192.0.2.1:32853".parse::<SocketAddrV4>()?
    );
    worker.join().unwrap()?;
    Ok(())
}

#[test]
#[ignore = "contacts the configured STUN service from an ephemeral IPv4 socket"]
fn live_stun() -> Result<()> {
    let dest = server()?;
    let route = UdpSocket::bind("0.0.0.0:0")?;
    route.connect(dest)?;
    let SocketAddr::V4(local) = route.local_addr()? else {
        unreachable!()
    };
    let (udp, candidates) = gather(*local.ip(), dest)?;
    assert_eq!(udp.local_addr()?, SocketAddr::V4(candidates.local));
    let public = candidates.public.context("missing STUN mapping")?;
    ensure!(!public.ip().is_private() && !public.ip().is_loopback() && public.port() != 0);
    Ok(())
}
