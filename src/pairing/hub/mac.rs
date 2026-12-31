//! The Swift console owns a broker per device. Existing CLI workers attach
//! through a per-run Unix socket in the current user's private directory.
use super::*;
use std::{
    collections::HashMap,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::OnceLock,
};

static VIA: OnceLock<PathBuf> = OnceLock::new();
fn path(id: &str) -> Result<PathBuf> {
    Ok(trust::console_path(id)?.with_extension("sock"))
}
pub fn via(id: &str) -> Result<()> {
    VIA.set(path(id)?).map_err(|_| anyhow::anyhow!("重复连接"))
}
pub(in crate::pairing) fn put(s: &mut UnixStream, data: &[u8], until: Instant) -> Result<()> {
    ensure!(data.len() <= MAX_REPORT, "本机消息过大");
    s.set_write_timeout(Some(until.saturating_duration_since(Instant::now())))?;
    s.write_all(&(data.len() as u16).to_be_bytes())?;
    s.write_all(data)?;
    Ok(())
}
pub(in crate::pairing) fn get(s: &mut UnixStream, until: Instant) -> Result<Vec<u8>> {
    let remaining = until.saturating_duration_since(Instant::now());
    ensure!(!remaining.is_zero(), "本机消息超时");
    if let Err(e) = s.set_read_timeout(Some(remaining)) {
        // On Darwin a short-lived channel may close after writing a complete
        // reply. SO_RCVTIMEO then fails with EINVAL even with unread frames.
        // Drain only already-buffered data, never wait or resend the request.
        if e.kind() != io::ErrorKind::InvalidInput || s.peer_addr().is_ok() {
            return Err(e.into());
        }
        s.set_nonblocking(true)?;
    }
    let mut n = [0; 2];
    s.read_exact(&mut n).context("设备连接已结束")?;
    let len = u16::from_be_bytes(n) as usize;
    ensure!(len <= MAX_REPORT, "本机消息过大");
    let mut data = vec![0; len];
    s.read_exact(&mut data)?;
    Ok(data)
}
pub(in crate::pairing) fn open(addr: &str, scope: &[u8]) -> Result<Option<Session>> {
    let Some(p) = VIA.get() else { return Ok(None) };
    open_path(p, addr, scope).map(Some)
}
pub(in crate::pairing) fn open_token(token: &str, addr: &str, scope: &[u8]) -> Result<Session> {
    open_path(&path(token)?, addr, scope)
}
fn open_path(p: &std::path::Path, addr: &str, scope: &[u8]) -> Result<Session> {
    let mut s = UnixStream::connect(p).context("请先连接设备")?;
    put(&mut s, addr.as_bytes(), Instant::now() + SETUP)?;
    put(&mut s, scope, Instant::now() + SETUP)?;
    eprintln!("设备身份已验证");
    eprintln!("正在连接功能");
    let result = get(&mut s, Instant::now() + VERIFY + SETUP)?;
    ensure!(
        result == b"ok",
        "{}",
        String::from_utf8_lossy(&result)
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>()
    );
    Ok(Session {
        until: Instant::now() + SETUP,
        io: Transport::Local(s),
    })
}
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
struct Local(UnixStream);
impl Drop for Local {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}
type Clients = Arc<Mutex<HashMap<u32, Local>>>;
fn receive(link: &Link, mut r: Wire, clients: &Clients) -> Result<()> {
    loop {
        let (id, kind, data) = link.receive(&mut r)?;
        if kind == PULSE {
            continue;
        }
        let mut table = clients
            .lock()
            .map_err(|_| anyhow::anyhow!("本机连接中断"))?;
        if kind == CLOSE {
            table.remove(&id);
            continue;
        }
        let Some(local) = table.get(&id) else {
            continue;
        };
        let mut stream = local.0.try_clone()?;
        drop(table);
        let bytes = match kind {
            READY => b"ok".as_slice(),
            DENIED | DATA => &data,
            _ => bail!("无效通道消息"),
        };
        if put(&mut stream, bytes, Instant::now() + SETUP).is_err() || kind == DENIED {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}
fn forward(
    mut local: UnixStream,
    addr: &str,
    id: u32,
    link: Arc<Link>,
    clients: Clients,
) -> Result<()> {
    local.set_nonblocking(false)?;
    let until = Instant::now() + SETUP;
    ensure!(get(&mut local, until)? == addr.as_bytes(), "设备不匹配");
    let purpose = get(&mut local, until)?;
    {
        let mut table = clients
            .lock()
            .map_err(|_| anyhow::anyhow!("本机连接中断"))?;
        ensure!(table.len() < CHANNELS, "通道已满");
        table.insert(id, Local(local.try_clone()?));
    }
    link.send(id, OPEN, &purpose)?;
    thread::spawn(move || {
        while let Ok(data) = get(&mut local, Instant::now() + VERIFY + SETUP) {
            if link.send(id, DATA, &data).is_err() {
                break;
            }
        }
        if let Ok(mut table) = clients.lock() {
            table.remove(&id);
        }
        let _ = link.send(id, CLOSE, &[]);
    });
    Ok(())
}
// The console displays only the first line of the CLI error. Classify the
// initial TCP connection here, before any pairing or approval takes place.
fn connect_error(addr: SocketAddrV4, error: io::Error) -> anyhow::Error {
    use io::ErrorKind::*;
    let detail = match error.kind() {
        TimedOut => "连接超时，请检查路由和 Windows「局域网」规则。跨网段时需允许此 Mac 的 IP",
        ConnectionRefused => "连接被拒绝，请在 Windows 端开启共享",
        NetworkUnreachable | HostUnreachable | NetworkDown => {
            "网络不可达，请检查设备地址和两端之间的路由"
        }
        PermissionDenied => "连接受限，请检查本机网络访问权限",
        _ => return error.into(),
    };
    anyhow::Error::new(error).context(format!("{addr} {detail}"))
}

pub fn broker(
    value: &str,
    id: &str,
    resume: bool,
    use_signal: bool,
    ssh: bool,
    continuity: Option<&str>,
) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "请从控制台连接");
    let token = path(id)?;
    let record = trust::selected().context("缺少设备记录")?;
    ensure!(!resume || record.is_file(), "请手动连接设备");
    let addr = address(value)?;
    let mut ssh = ssh;
    let mut target = addr;
    let coordinate = use_signal && record.is_file();
    let local_timeout = if coordinate {
        Duration::from_millis(1600)
    } else {
        SETUP
    };
    let direct = TcpStream::connect_timeout(&addr.into(), local_timeout)
        .map_err(|error| connect_error(addr, error))
        .and_then(|socket| {
            Session::device(socket, true, PURPOSE, record, |code, deadline| {
                prompt(code, deadline, "核对设备身份。")
            })
        });
    let s = match direct {
        Ok(session) => session,
        Err(_) if coordinate && record.is_file() => {
            eprintln!("正在协调直连");
            let (socket, candidate) = signal::dial(record, addr)?;
            let session = Session::device(socket, true, PURPOSE, record, |_, _| {
                bail!("跨网直连需要已有配对")
            })?;
            match candidate {
                Some(new) => {
                    target = new;
                    eprintln!("跨网地址 {new}");
                }
                None => {
                    ssh = false;
                    eprintln!("P2P 直连");
                }
            }
            session
        }
        Err(error) => return Err(error),
    };
    run_workspace(s, token, target, resume, ssh, continuity)
}

pub fn join_by_id(number: &str, id: &str, continuity: &str) -> Result<()> {
    let record = trust::selected().context("缺少设备记录")?;
    let token = path(id)?;
    ensure!(
        number.len() == 9
            && number.bytes().all(|b| b.is_ascii_digit())
            && window::valid(continuity),
        "设备 ID 或会话无效"
    );
    let mut password = String::new();
    io::stdin().lock().take(32).read_line(&mut password)?;
    eprintln!("正在协调直连");
    let (session, addr) = signal::join(record, number.parse()?, password.trim())?;
    eprintln!("跨网地址 {addr}");
    eprintln!("P2P 直连");
    run_workspace(session, token, addr, false, false, Some(continuity))
}

fn run_workspace(
    mut s: Session,
    token: PathBuf,
    addr: SocketAddrV4,
    resume: bool,
    ssh: bool,
    continuity: Option<&str>,
) -> Result<()> {
    let value = addr.to_string();
    let verb: &[u8] = match (resume, ssh) {
        (false, false) => b"connect",
        (true, false) => b"resume",
        (false, true) => b"connect-ssh",
        (true, true) => b"resume-ssh",
    };
    if let Some(id) = continuity {
        ensure!(window::valid(id), "调试编号无效");
        s.send(&[verb, b":", id.as_bytes()].concat())?;
    } else {
        s.send(verb)?;
    }
    let mut marker = s
        .recv()
        .context("请检查两端版本，调试恢复需要 0.13 或更新版")?;
    if marker == b"pending" {
        eprintln!("等待 Windows 审批");
        s.until = Instant::now() + VERIFY + SETUP;
        marker = s.recv()?;
    }
    let mode = match marker.as_slice() {
        b"ask" if !ssh => "审批授权",
        b"full" if !ssh => "完全授权",
        b"ask-ssh" if ssh => "审批授权",
        b"full-ssh" if ssh => "完全授权",
        b"manual" => bail!("设备需要审批，请手动连接"),
        b"denied" => bail!("Windows 已拒绝连接或审批超时"),
        _ => bail!("设备模式无效"),
    };
    let listener = UnixListener::bind(&token)?;
    let _cleanup = Cleanup(token);
    listener.set_nonblocking(true)?;
    let (link, r) = Link::split(s)?;
    let clients = Clients::default();
    let stop = link.clone();
    thread::spawn(move || {
        let mut line = String::new();
        if io::stdin().lock().take(16).read_line(&mut line).is_ok() && line.trim() == "end" {
            let _ = stop.send(0, PULSE, b"end");
        }
        stop.close()
    });
    let input = link.clone();
    let sinks = clients.clone();
    thread::spawn(move || {
        let _ = receive(&input, r, &sinks);
        input.close();
        if let Ok(mut table) = sinks.lock() {
            table.clear()
        }
    });
    eprintln!("设备通道就绪 {mode}");
    let mut next = 0u32;
    let mut pulse = Instant::now();
    while !link.closed.load(Ordering::Acquire) {
        if Instant::now() >= pulse {
            link.send(0, PULSE, &[])?;
            pulse = Instant::now() + Duration::from_secs(4);
        }
        match listener.accept() {
            Ok((local, _)) => {
                next = next.checked_add(1).context("请重新连接")?;
                let _ = forward(local, &value, next, link.clone(), clients.clone());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("设备已断开")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_lived_channel_delivers_buffered_frames_after_close() {
        let (mut client, mut broker) = UnixStream::pair().unwrap();
        let until = Instant::now() + SETUP;
        for data in [b"size".as_slice(), b"windows"] {
            put(&mut broker, data, until).unwrap();
        }
        broker.shutdown(Shutdown::Both).unwrap();
        drop(broker);
        assert_eq!(get(&mut client, until).unwrap(), b"size");
        assert_eq!(get(&mut client, until).unwrap(), b"windows");
        assert!(get(&mut client, until).is_err());
    }

    #[test]
    fn tcp_errors_include_endpoint_and_keep_the_io_cause() {
        use io::ErrorKind::*;
        let addr = address("127.0.0.1:47321").unwrap();
        for (kind, reason) in [
            (TimedOut, "连接超时"),
            (ConnectionRefused, "连接被拒绝"),
            (HostUnreachable, "网络不可达"),
            (NetworkUnreachable, "网络不可达"),
            (NetworkDown, "网络不可达"),
            (PermissionDenied, "连接受限"),
        ] {
            let error = connect_error(addr, kind.into());
            assert!(error.to_string().starts_with(&format!("{addr} {reason}")));
            assert_eq!(error.downcast_ref::<io::Error>().unwrap().kind(), kind);
        }
        let other = connect_error(addr, io::Error::other("original diagnostic"));
        assert_eq!(other.to_string(), "original diagnostic");
    }
}
