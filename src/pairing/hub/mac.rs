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
    s.set_read_timeout(Some(until.saturating_duration_since(Instant::now())))?;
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
pub fn broker(
    value: &str,
    id: &str,
    resume: bool,
    ssh: bool,
    continuity: Option<&str>,
) -> Result<()> {
    ensure!(io::stdin().is_terminal(), "请从控制台连接");
    let token = path(id)?;
    let record = trust::selected().context("缺少设备记录")?;
    ensure!(!resume || record.is_file(), "请手动连接设备");
    let socket = TcpStream::connect_timeout(&address(value)?.into(), SETUP)?;
    let mut s = Session::device(socket, true, PURPOSE, record, |code, deadline| {
        prompt(code, deadline, "核对设备身份。")
    })?;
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
                let _ = forward(local, value, next, link.clone(), clients.clone());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("设备已断开")
}
