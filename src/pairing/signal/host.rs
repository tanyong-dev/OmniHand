use super::*;
use std::{collections::VecDeque, sync::Mutex};

const LIFETIME: Duration = Duration::from_secs(600);

struct Password {
    text: String,
    until: Instant,
}
impl Password {
    fn new() -> Result<Self> {
        let text = random::<16>()?
            .into_iter()
            .map(|v| ALPHABET[usize::from(v & 31)] as char)
            .collect();
        Ok(Self {
            text,
            until: Instant::now() + LIFETIME,
        })
    }
}
#[derive(Default)]
struct Identity {
    number: u32,
    password: Option<Password>,
}
impl Identity {
    fn active(&self) -> Option<&str> {
        self.password
            .as_ref()
            .filter(|p| p.until > Instant::now())
            .map(|p| p.text.as_str())
    }
}
struct State {
    record: std::path::PathBuf,
    guest: Option<assist::Secret>,
    installation: [u8; 32],
    identity: Mutex<Identity>,
    stop: Arc<AtomicBool>,
    online: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

pub(in crate::pairing) struct Host {
    state: Arc<State>,
    incoming: mpsc::Receiver<TcpStream>,
    pub(in crate::pairing) addr: SocketAddrV4,
}
impl Drop for Host {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        if let Some(s) = self.state.socket.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}
impl Host {
    #[cfg(any(windows, test))]
    pub(in crate::pairing) fn start(path: &Path, addr: SocketAddrV4) -> Result<Self> {
        Self::register(path, addr, None)
    }
    pub(super) fn register(
        path: &Path,
        addr: SocketAddrV4,
        guest: Option<assist::Secret>,
    ) -> Result<Self> {
        ensure!(addr.ip().is_private() && addr.port() != 0, "仅支持私网地址");
        let path_key = path.with_extension("installation");
        let key = match trust::load(&path_key)? {
            Some(key) => key,
            None => {
                let key = random::<64>()?;
                trust::save(&path_key, &key)?;
                key
            }
        };
        let mut identity = Identity::default();
        if guest.is_none() && !path.try_exists()? {
            identity.password = Some(Password::new()?);
        }
        let (tx, incoming) = mpsc::sync_channel(1);
        let state = Arc::new(State {
            record: path.to_owned(),
            guest,
            installation: key[..32].try_into()?,
            identity: Mutex::new(identity),
            stop: Arc::default(),
            online: AtomicBool::new(false),
            socket: Mutex::default(),
        });
        let host = Self {
            state: state.clone(),
            incoming,
            addr,
        };
        thread::Builder::new()
            .name("omnihand-signal".into())
            .spawn(move || {
                let mut recent = VecDeque::new();
                let mut delay = 1;
                while !state.stop.load(Ordering::Acquire) {
                    if state.guest.is_none()
                        && !state.record.exists()
                        && state.identity.lock().unwrap().active().is_none()
                    {
                        delay = 1;
                        thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    let _ = publish(&state, addr, &tx, &mut recent);
                    state.socket.lock().unwrap().take();
                    if state.online.swap(false, Ordering::AcqRel) {
                        delay = 1;
                    }
                    for _ in 0..delay * 4 {
                        if state.stop.load(Ordering::Acquire) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                    delay = (2 * delay).min(30);
                }
            })?;
        Ok(host)
    }
    pub(in crate::pairing) fn details(&self) -> (u32, Option<String>) {
        let id = self.state.identity.lock().unwrap();
        (id.number, id.active().map(str::to_owned))
    }
    #[cfg(any(windows, test))]
    pub(in crate::pairing) fn refresh(&self) -> Result<()> {
        ensure!(!self.state.record.try_exists()?, "设备已配对");
        self.state.identity.lock().unwrap().password = Some(Password::new()?);
        self.state.online.store(false, Ordering::Release);
        if let Some(s) = self.state.socket.lock().unwrap().as_ref() {
            let _ = s.shutdown(Shutdown::Both);
        }
        Ok(())
    }
    pub(in crate::pairing) fn take(&self) -> Option<(TcpStream, Option<[u8; 32]>)> {
        let stream = self.incoming.try_recv().ok()?;
        if let Some(secret) = &self.state.guest {
            let id = self.state.identity.lock().unwrap();
            return Some((stream, Some(secret.invite(id.number).ok()?.1)));
        }
        if self.state.record.try_exists().ok()? {
            return Some((stream, None));
        }
        let mut id = self.state.identity.lock().unwrap();
        let (_, psk) = invitation(id.number, id.active()?).ok()?;
        id.password = None;
        self.state.online.store(false, Ordering::Release);
        Some((stream, Some(psk)))
    }
    pub(in crate::pairing) fn online(&self) -> bool {
        self.state.online.load(Ordering::Acquire)
    }
}

fn publish(
    state: &State,
    addr: SocketAddrV4,
    tx: &mpsc::SyncSender<TcpStream>,
    recent: &mut VecDeque<[u8; 16]>,
) -> Result<()> {
    let dest = server()?;
    let (mut ws, tcp) = connect_ws(dest, Some(*addr.ip()))?;
    {
        let mut slot = state.socket.lock().unwrap();
        ensure!(!state.stop.load(Ordering::Acquire), "已暂停");
        *slot = Some(tcp);
    }
    ws.send(Message::binary([&b"N"[..], &state.installation].concat()))?;
    let reply = ws.read()?.into_data();
    let number = u32::from_be_bytes(reply.as_ref().try_into()?);
    ensure!(
        (100_000_000..1_000_000_000).contains(&number),
        "设备 ID 无效"
    );
    let enrollment = state.guest.is_some() || !state.record.try_exists()?;
    let pair = {
        let mut id = state.identity.lock().unwrap();
        id.number = number;
        if let Some(secret) = &state.guest {
            secret.invite(number)?.0
        } else if enrollment {
            invitation(number, id.active().context("随机密码已失效")?)?.0
        } else {
            id.password = None;
            Pair::load(&state.record)?
        }
    };
    let mut header = pair.header(if enrollment { b'E' } else { b'H' });
    if !enrollment {
        header.extend(seal(&pair.response, &number)?);
    }
    ws.send(Message::binary(header))?;
    ensure!(ws.read()?.into_data().as_ref() == [1], "服务暂不可用");
    state.online.store(true, Ordering::Release);
    while !state.stop.load(Ordering::Acquire) {
        let frame = ws.read()?;
        if enrollment
            && state.guest.is_none()
            && (state.record.exists() || state.identity.lock().unwrap().active().is_none())
        {
            break;
        }
        match frame {
            Message::Ping(_) => ws.flush()?,
            Message::Binary(msg) => {
                let response = respond(&msg, &pair, addr, dest, tx, state.stop.clone(), recent)
                    .unwrap_or_else(|_| vec![0]);
                ws.send(Message::binary(response))?;
            }
            _ => break,
        }
    }
    Ok(())
}

fn respond(
    msg: &[u8],
    pair: &Pair,
    addr: SocketAddrV4,
    dest: SocketAddrV4,
    tx: &mpsc::SyncSender<TcpStream>,
    stop: Arc<AtomicBool>,
    recent: &mut VecDeque<[u8; 16]>,
) -> Result<Vec<u8>> {
    let req: Request = open(&pair.request, msg)?;
    ensure!(
        req.time.abs_diff(now()?) <= 60 && !recent.contains(&req.id),
        "无效的协调请求"
    );
    recent.push_back(req.id);
    if recent.len() > 64 {
        recent.pop_front();
    }
    let mut response = Response {
        id: req.id,
        tcp: addr,
        udp: None,
        certificate: vec![],
    };
    if let Some(peer) = req.udp
        && let Ok((sock, candidates)) = direct::gather(*addr.ip(), dest)
        && !stop.load(Ordering::Acquire)
        && let Ok(cert) = direct::listen(sock, peer, req.id, stop, tx.clone())
    {
        response.udp = Some(candidates);
        response.certificate = cert;
    }
    let data = seal(&pair.response, &response)?;
    ensure!(data.len() <= 2048, "响应过长");
    Ok(data)
}
