//! Password-authenticated desktop sessions, independent of developer pairing.
use super::*;
use ring::pbkdf2;
use std::{num::NonZeroU32, path::PathBuf};

const PURPOSE: &[u8] = b"OmniHand/attended-desktop/v1";
pub const MAX_JPEG: usize = 3 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Policy {
    Timed,
    Daily,
    Fixed,
    Security,
}

#[derive(Clone)]
pub(super) struct Secret([u8; 32]);
impl Secret {
    fn from_password(text: &str) -> Result<Self> {
        let mut key = [0; 32];
        let code: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if code.len() == 16
            && code.bytes().all(|b| ALPHABET.contains(&b))
            && !text.bytes().any(|b| b.is_ascii_lowercase())
        {
            key[..16].copy_from_slice(code.as_bytes());
        } else {
            ensure!(
                (16..=64).contains(&text.len())
                    && text.bytes().all(|b| b.is_ascii_graphic())
                    && text.bytes().any(|b| b.is_ascii_lowercase())
                    && text.bytes().any(|b| b.is_ascii_uppercase())
                    && text.bytes().any(|b| b.is_ascii_digit()),
                "安全密码需 16–64 位，包含大小写字母和数字，不含空格"
            );
            pbkdf2::derive(
                pbkdf2::PBKDF2_HMAC_SHA256,
                NonZeroU32::new(600_000).unwrap(),
                b"OmniHand/attended/password/v1",
                text.as_bytes(),
                &mut key,
            );
        }
        Ok(Self(key))
    }
    pub(super) fn invite(&self, id: u32) -> Result<(Pair, [u8; 32])> {
        self.for_device(id)?.invite()
    }
    fn for_device(&self, id: u32) -> Result<DeviceKeys> {
        ensure!(
            (100_000_000..1_000_000_000).contains(&id),
            "请输入 9 位设备 ID"
        );
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(&id.to_be_bytes()), &self.0);
        let mut key = [0; 32];
        let mut psk = [0; 32];
        kdf.expand(b"OmniHand/attended/room/v1", &mut key)
            .expect("32 bytes");
        kdf.expand(b"OmniHand/attended/noise/v1", &mut psk)
            .expect("32 bytes");
        let mut material = [0; 64];
        material[..32].copy_from_slice(&key);
        material[32..].copy_from_slice(&psk);
        Ok(DeviceKeys(material))
    }
}

// Only the derived keys for this specific desktop ID can be reused.
// The password, the host's fixed seed and session keys are never cached here.
struct DeviceKeys([u8; 64]);
impl DeviceKeys {
    fn invite(&self) -> Result<(Pair, [u8; 32])> {
        Ok((
            Pair::keys(self.0[..32].try_into()?)?,
            self.0[32..].try_into()?,
        ))
    }
    fn resolve(path: &Path, number: u32, password: &str) -> Result<Self> {
        if password.is_empty() {
            return Ok(Self(trust::load(path)?.context("首次连接请输入对方密码")?));
        }
        Secret::from_password(password)?.for_device(number)
    }
}

fn remembered_path(base: &Path, number: u32) -> Result<PathBuf> {
    ensure!(
        (100_000_000..1_000_000_000).contains(&number),
        "请输入 9 位设备 ID"
    );
    Ok(base.with_file_name(format!("desktop-peer-{number}.v1")))
}
fn list_recent(base: &Path) -> Result<Vec<u32>> {
    let mut entries = Vec::new();
    for file in std::fs::read_dir(base.parent().context("设备目录无效")?)?.flatten() {
        let name = file.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|s| s.strip_prefix("desktop-peer-"))
            .and_then(|s| s.strip_suffix(".v1"))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if remembered_path(base, number).ok().as_ref() != Some(&file.path())
            || !file.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        if let Ok(modified) = file.metadata().and_then(|m| m.modified()) {
            entries.push((modified, number));
        }
    }
    entries.sort_unstable_by(|a, b| b.cmp(a));
    Ok(entries.into_iter().map(|(_, n)| n).collect())
}

fn record() -> Result<PathBuf> {
    #[cfg(windows)]
    return trust::host_path();
    #[cfg(unix)]
    Ok(trust::console_path("00000000000000000000000000000000")?.with_file_name("desktop.v1"))
}
fn store(path: &Path, bytes: &[u8; 64]) -> Result<()> {
    let tmp = path.with_extension(format!(
        "{}.new",
        getrandom::u64().map_err(|_| anyhow::anyhow!("无法写入设置"))?
    ));
    trust::save(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = trust::forget(&tmp);
        return Err(e.into());
    }
    Ok(())
}
struct Credentials {
    key: Secret,
    display: String,
    deadline: Option<Instant>,
}
impl Credentials {
    fn issue(record: &Path, policy: Policy, password: &str, refresh: bool) -> Result<Self> {
        let path = record.with_extension(if policy == Policy::Security {
            "security"
        } else {
            "fixed"
        });
        if policy == Policy::Security {
            let key = if password.is_empty() {
                Secret(trust::load(&path)?.context("请先设置安全密码")?[..32].try_into()?)
            } else {
                ensure!(
                    password.bytes().any(|b| b.is_ascii_lowercase()),
                    "安全密码必须包含小写字母"
                );
                let key = Secret::from_password(password)?;
                let mut saved = [0; 64];
                saved[..32].copy_from_slice(&key.0);
                store(&path, &saved)?;
                key
            };
            return Ok(Self {
                key,
                display: String::new(),
                deadline: None,
            });
        }
        // A disconnect or a change of direction must not rotate a timed password.
        // Keep the same expiry across restarts. A backwards clock invalidates it.
        let lifetime = match policy {
            Policy::Timed => Some(600_u64),
            Policy::Daily => Some(86400),
            _ => None,
        };
        let path = if lifetime.is_some() {
            record.with_extension("timed")
        } else {
            path
        };
        let current = now()?;
        let old = if refresh { None } else { trust::load(&path)? };
        let valid = old.filter(|seed| {
            lifetime.is_none_or(|seconds| {
                let created = u64::from_be_bytes(seed[16..24].try_into().unwrap());
                seed[24..32] == seconds.to_be_bytes()
                    && current >= created
                    && current - created < seconds
            })
        });
        let seed = if let Some(seed) = valid {
            seed
        } else {
            let mut seed = random::<64>()?;
            if let Some(seconds) = lifetime {
                seed[16..24].copy_from_slice(&current.to_be_bytes());
                seed[24..32].copy_from_slice(&seconds.to_be_bytes());
            }
            store(&path, &seed)?;
            seed
        };
        let deadline = lifetime.map(|seconds| {
            let created = u64::from_be_bytes(seed[16..24].try_into().unwrap());
            Instant::now() + Duration::from_secs(seconds - (current - created))
        });
        let display: String = seed[..16]
            .iter()
            .map(|v| ALPHABET[usize::from(v & 31)] as char)
            .collect();
        Ok(Self {
            key: Secret::from_password(&display)?,
            display,
            deadline,
        })
    }
}

pub struct Share {
    host: host::Host,
    credentials: Credentials,
    policy: Policy,
    record: PathBuf,
    number: u32,
}

impl Share {
    pub fn cached_number() -> Option<u32> {
        let path = record().ok()?;
        if !path.with_extension("installation").is_file() {
            return None;
        }
        let bytes = trust::load(&path.with_extension("desktop-number")).ok()??;
        let number = u32::from_be_bytes(bytes[..4].try_into().ok()?);
        (100_000_000..1_000_000_000)
            .contains(&number)
            .then_some(number)
    }
    #[cfg(windows)]
    pub fn paused() -> Result<bool> {
        record()?
            .with_extension("desktop-paused")
            .try_exists()
            .map_err(Into::into)
    }
    #[cfg(windows)]
    pub fn set_paused(paused: bool) -> Result<()> {
        let path = record()?.with_extension("desktop-paused");
        if paused {
            store(&path, &[1; 64])
        } else {
            trust::forget(&path)
        }
    }

    #[cfg(windows)]
    pub fn preference() -> usize {
        record()
            .ok()
            .and_then(|p| {
                trust::load(&p.with_extension("desktop-policy"))
                    .ok()
                    .flatten()
            })
            .map(|data| usize::from(data[0]))
            .filter(|i| *i <= 3)
            .unwrap_or(0)
    }
    #[cfg(windows)]
    pub fn save_preference(index: usize) -> Result<()> {
        ensure!(index <= 3, "密码设置无效");
        let mut bytes = [0; 64];
        bytes[0] = index as u8;
        store(&record()?.with_extension("desktop-policy"), &bytes)
    }
    pub fn start(policy: Policy, password: &str, refresh: bool) -> Result<Self> {
        let record = record()?;
        let credentials = Credentials::issue(&record, policy, password, refresh)?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        udp.connect(server()?)?;
        let SocketAddr::V4(mut addr) = udp.local_addr()? else {
            bail!("需要 IPv4 网络")
        };
        // No TCP listener is exposed for guest sessions.
        addr.set_port(47321);
        let host = host::Host::register(&record, addr, Some(credentials.key.clone()))?;
        Ok(Self {
            host,
            credentials,
            policy,
            record,
            number: Self::cached_number().unwrap_or_default(),
        })
    }
    pub fn details(&mut self) -> (u32, &str, bool) {
        let current = self.host.details().0;
        if current != 0 && current != self.number {
            self.number = current;
            let mut bytes = [0; 64];
            bytes[..4].copy_from_slice(&current.to_be_bytes());
            let _ = store(&self.record.with_extension("desktop-number"), &bytes);
        }
        (self.number, &self.credentials.display, self.host.online())
    }
    pub fn poll(&mut self) -> Result<Option<Pending>> {
        if self
            .credentials
            .deadline
            .is_some_and(|d| d <= Instant::now())
        {
            let next = Credentials::issue(&self.record, self.policy, "", true)?;
            self.host = host::Host::register(&self.record, self.host.addr, Some(next.key.clone()))?;
            self.credentials = next;
            return Ok(None);
        }
        let Some((stream, Some(psk))) = self.host.take() else {
            return Ok(None);
        };
        let mut session = wire(stream, false, &psk)?;
        ensure!(session.recv()? == b"desktop", "请求无效");
        ensure!(
            self.credentials.deadline.is_none_or(|d| d > Instant::now()),
            "密码已刷新"
        );
        session.send(b"pending")?;
        Ok(Some(Pending(
            session,
            Instant::now() + Duration::from_secs(60),
        )))
    }
}
fn wire(stream: TcpStream, client: bool, key: &[u8; 32]) -> Result<Session> {
    let ephemeral = Builder::new(HANDSHAKE.parse()?).generate_keypair()?;
    Ok(Session::handshake_with_key(stream, client, PURPOSE, &ephemeral.private, Some(key))?.0)
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Input {
    Click {
        x: u16,
        y: u16,
    },
    Right {
        x: u16,
        y: u16,
    },
    Move {
        x: u16,
        y: u16,
    },
    Drag {
        x: u16,
        y: u16,
        to_x: u16,
        to_y: u16,
    },
    Wheel {
        x: u16,
        y: u16,
        delta: i16,
    },
    Text {
        text: String,
    },
    Key {
        vk: u16,
        mods: u8,
    },
}
fn validate(input: &[Input]) -> Result<()> {
    ensure!(input.len() <= 24, "输入过多");
    for event in input {
        match event {
            Input::Text { text } => ensure!(
                text.len() <= 512 && !text.chars().any(char::is_control),
                "文本无效"
            ),
            Input::Wheel { delta, .. } => ensure!((-1200..=1200).contains(delta), "滚动量无效"),
            Input::Key { vk, mods } => ensure!(
                *mods <= 7 && matches!(*vk,8|9|13|27|32..=40|46|48..=57|65..=90|112..=123),
                "按键无效"
            ),
            _ => {}
        }
    }
    Ok(())
}
pub struct Pending(Session, Instant);
pub struct Desktop(Session, Option<(PathBuf, DeviceKeys)>);
impl Pending {
    pub fn approve(mut self) -> Result<Desktop> {
        ensure!(Instant::now() < self.1, "请求已过期");
        self.0.until = Instant::now() + SETUP;
        self.0.send(b"approved")?;
        Ok(Desktop(self.0, None))
    }
}
impl Desktop {
    pub fn recent() -> Result<Vec<u32>> {
        list_recent(&record()?)
    }
    pub fn forget(number: u32) -> Result<()> {
        trust::forget(&remembered_path(&record()?, number)?)
    }
    // Called by the viewer only after the approved peer delivered its first frame.
    pub fn remember(&mut self) -> Result<()> {
        if let Some((path, keys)) = self.1.take() {
            store(&path, &keys.0)?;
        }
        Ok(())
    }
    pub fn connect(number: u32, password: &str, waiting: impl FnOnce()) -> Result<Self> {
        let path = remembered_path(&record()?, number)?;
        let keys = DeviceKeys::resolve(&path, number, password)?;
        let (pair, key) = keys.invite()?;
        let (stream, _, _) = match invite(&pair, None, Some(number)) {
            Err(e) if e.is::<InvitationUnavailable>() => {
                if password.is_empty() {
                    bail!("对方暂未在线或已保存的密码失效。请等对方在线后重试，或输入新密码。");
                }
                bail!("请确认对方在线，并核对 ID 和当前密码。安全密码区分大小写。");
            }
            result => result?,
        };
        let mut session = wire(stream, true, &key)?;
        session.send(b"desktop")?;
        ensure!(session.recv()? == b"pending", "未收到确认");
        waiting();
        session.until = Instant::now() + Duration::from_secs(65);
        ensure!(
            session.recv()? == b"approved",
            "对方未能建立桌面，请检查本机权限"
        );
        Ok(Self(session, Some((path, keys))))
    }
    pub fn interrupt(&self) -> Result<impl Fn() + Send + 'static + use<>> {
        self.0.closer(Arc::default())
    }
    pub fn request(&mut self, events: &[Input]) -> Result<Vec<u8>> {
        validate(events)?;
        let msg = serde_json::to_vec(events)?;
        ensure!(msg.len() <= MAX_REPORT, "输入过长");
        self.0.until = Instant::now() + SETUP;
        self.0.send(&msg)?;
        let n = u32::from_be_bytes(self.0.recv()?.as_slice().try_into()?) as usize;
        ensure!((4..=MAX_JPEG).contains(&n), "帧大小无效");
        let mut data = Vec::with_capacity(n);
        while data.len() < n {
            let part = self.0.recv()?;
            ensure!(!part.is_empty() && part.len() <= n - data.len(), "分帧无效");
            data.extend(part);
        }
        ensure!(data.starts_with(&[255, 216]), "帧类型无效");
        Ok(data)
    }
    pub fn input(&mut self) -> Result<Vec<Input>> {
        self.0.until = Instant::now() + SETUP;
        let events: Vec<Input> = serde_json::from_slice(&self.0.recv()?)?;
        validate(&events)?;
        Ok(events)
    }
    pub fn frame(&mut self, jpeg: &[u8]) -> Result<()> {
        ensure!(
            (4..=MAX_JPEG).contains(&jpeg.len()) && jpeg.starts_with(&[255, 216]),
            "画面无效"
        );
        self.0.until = Instant::now() + SETUP;
        self.0.send(&(jpeg.len() as u32).to_be_bytes())?;
        for part in jpeg.chunks(MAX_REPORT) {
            self.0.send(part)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_lifetimes_and_storage() -> Result<()> {
        let base = std::env::temp_dir().join(format!("omni-access-{}", getrandom::u64().unwrap()));
        std::fs::create_dir(&base)?;
        let path = base.join("desktop.v1");
        let issue =
            |mode, password: &str, refresh| Credentials::issue(&path, mode, password, refresh);
        let timed = issue(Policy::Timed, "", false)?;
        assert_eq!(timed.display, issue(Policy::Timed, "", false)?.display);
        assert_ne!(timed.display, issue(Policy::Timed, "", true)?.display);
        let daily = issue(Policy::Daily, "", false)?;
        assert_eq!(daily.display, issue(Policy::Daily, "", false)?.display);
        let timed_path = path.with_extension("timed");
        let mut expired = trust::load(&timed_path)?.unwrap();
        expired[16..24].copy_from_slice(&(now()? - 86400).to_be_bytes());
        store(&timed_path, &expired)?;
        assert_ne!(daily.display, issue(Policy::Daily, "", false)?.display);
        assert!(
            (590..=600).contains(
                &timed
                    .deadline
                    .unwrap()
                    .saturating_duration_since(Instant::now())
                    .as_secs()
            )
        );
        assert!(
            (86390..=86400).contains(
                &daily
                    .deadline
                    .unwrap()
                    .saturating_duration_since(Instant::now())
                    .as_secs()
            )
        );
        let fixed = issue(Policy::Fixed, "", false)?;
        assert!(fixed.deadline.is_none() && fixed.display.len() == 16);
        assert!(fixed.display == issue(Policy::Fixed, "", false)?.display);
        assert!(fixed.display != issue(Policy::Fixed, "", true)?.display);
        assert!(issue(Policy::Security, "", false).is_err());
        assert!(issue(Policy::Security, "short", false).is_err());
        let pwd = "ExampleOnly-0123456";
        let secure = issue(Policy::Security, pwd, false)?;
        assert!(secure.display.is_empty() && secure.deadline.is_none());
        assert!(secure.key.0 == issue(Policy::Security, "", false)?.key.0);
        assert!(
            !std::fs::read(path.with_extension("security"))?
                .windows(pwd.len())
                .any(|w| w == pwd.as_bytes())
        );
        assert!(secure.key.invite(123456789)?.0.room != secure.key.invite(223456789)?.0.room);
        std::fs::remove_dir_all(base)?;
        Ok(())
    }

    #[test]
    fn expired_or_declined_request_never_opens_a_desktop() -> Result<()> {
        for expired in [false, true] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let addr = listener.local_addr()?;
            let key = random::<32>()?;
            let host = thread::spawn(move || -> Result<()> {
                let mut session = wire(listener.accept()?.0, false, &key)?;
                ensure!(session.recv()? == b"desktop");
                session.send(b"pending")?;
                let pending = Pending(session, Instant::now());
                if expired {
                    assert!(pending.approve().is_err());
                } else {
                    drop(pending);
                }
                Ok(())
            });
            let mut client = wire(TcpStream::connect(addr)?, true, &key)?;
            client.send(b"desktop")?;
            assert_eq!(client.recv()?, b"pending");
            host.join().unwrap()?;
            assert!(client.recv().is_err());
        }
        Ok(())
    }

    #[test]
    fn remembered_invites_are_per_device_and_only_replaced_on_success() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("desktop-recent-{}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let base = dir.join("desktop.v1");
        let number = 123456789;
        let path = remembered_path(&base, number)?;
        let other = remembered_path(&base, 923456789)?;
        let first = "ABCDEFGHJKLMNPQR";
        let future = "ExampleOnly-0123456";
        let keys = DeviceKeys::resolve(&path, number, first)?;
        assert!(!path.exists());
        assert!(DeviceKeys::resolve(&path, number, "").is_err());
        store(&path, &keys.0)?;
        assert_eq!(list_recent(&base)?, [number]);
        assert!(
            !std::fs::read(&path)?
                .windows(16)
                .any(|w| w == first.as_bytes())
        );
        assert!(DeviceKeys::resolve(&other, 923456789, "").is_err());
        let changed = DeviceKeys::resolve(&path, number, future)?;
        assert!(changed.0 != keys.0);
        assert!(DeviceKeys::resolve(&path, number, "")?.0 == keys.0);
        store(&path, &changed.0)?;
        assert!(DeviceKeys::resolve(&path, number, "")?.0 == changed.0);
        assert!(DeviceKeys::resolve(&path, number, "exampleOnly-0123456")?.0 != changed.0);
        assert!(remembered_path(&base, 42).is_err());
        trust::forget(&path)?;
        assert!(list_recent(&base)?.is_empty());
        assert!(DeviceKeys::resolve(&path, number, "").is_err());
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn attended_handshake_and_frame() -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let key = random::<32>()?;
        let host = thread::spawn(move || -> Result<()> {
            let mut session = wire(listener.accept()?.0, false, &key)?;
            ensure!(session.recv()? == b"desktop");
            session.send(b"pending")?;
            let mut screen = Pending(session, Instant::now() + SETUP).approve()?;
            assert!(screen.input()?.is_empty());
            let mut jpeg = vec![11; MAX_REPORT * 4 + 2];
            jpeg[..2].copy_from_slice(&[255, 216]);
            screen.frame(&jpeg)?;
            assert!(matches!(
                screen.input()?.as_slice(),
                [Input::Click { x: 500, y: 600 }]
            ));
            screen.frame(&[255, 216, 255, 217])?;
            Ok(())
        });
        let mut session = wire(TcpStream::connect(addr)?, true, &key)?;
        session.send(b"desktop")?;
        assert_eq!(session.recv()?, b"pending");
        assert_eq!(session.recv()?, b"approved");
        let mut viewer = Desktop(session, None);
        assert_eq!(viewer.request(&[])?.len(), MAX_REPORT * 4 + 2);
        assert_eq!(
            viewer.request(&[Input::Click { x: 500, y: 600 }])?,
            [255, 216, 255, 217]
        );
        host.join().unwrap()?;
        assert!(validate(&[Input::Key { vk: 0, mods: 0 }]).is_err());
        assert!(
            validate(&[Input::Text {
                text: "\n".to_owned()
            }])
            .is_err()
        );
        assert!(viewer.request(&[]).is_err());
        Ok(())
    }
}
