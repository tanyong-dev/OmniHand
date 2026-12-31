//! Persistent trust for the two graphical applications. Each saved record is a
//! pair of Noise static keys (our secret, their public key), never an IP grant.
use super::*;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(unix)]
static CONSOLE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(unix)]
pub fn console_path(id: &str) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "设备编号无效"
    );
    let dir = std::env::home_dir()
        .context("无法找到当前用户目录")?
        .join(".device-lab");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let m = dir.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.uid() == rustix::process::geteuid().as_raw() && m.mode() & 0o077 == 0,
        "~/.device-lab 必须是本用户独占的目录"
    );
    Ok(dir.join(format!("pair-{}.v1", id.to_ascii_lowercase())))
}

#[cfg(unix)]
pub fn select(id: &str) -> Result<()> {
    CONSOLE
        .set(console_path(id)?)
        .map_err(|_| anyhow::anyhow!("不可切换连接中的设备"))
}
#[cfg(unix)]
pub(super) fn selected() -> Option<&'static Path> {
    CONSOLE.get().map(PathBuf::as_path)
}

#[cfg(windows)]
pub fn host_path() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("未找到用户配置目录")?)
        .join("DeviceLab");
    ensure!(dir.is_absolute(), "用户目录无效");
    fs::create_dir_all(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "配对目录无效");
    Ok(dir.join("controller.v1"))
}

pub fn forget(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn load(path: &Path) -> Result<Option<[u8; 64]>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    ensure!(
        meta.is_file() && meta.len() <= 4096,
        "配对记录无效，请解除配对"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.uid() == rustix::process::geteuid().as_raw()
                && meta.mode() & 0o077 == 0
                && meta.nlink() == 1,
            "配对记录权限异常"
        );
    }
    let bytes = fs::read(path)?;
    #[cfg(windows)]
    let bytes = device_window::protect_record(&bytes, false)?;
    Ok(Some(bytes.try_into().map_err(|_| {
        anyhow::anyhow!("配对记录损坏，请解除配对")
    })?))
}

fn fingerprint(value: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// Discovery hints only select a candidate. Session::device still verifies
// the pinned identity and the host still enforces the current approval mode.
#[cfg(unix)]
pub fn discovery_hint(id: &str) -> Result<String> {
    let record = load(&console_path(id)?)?.context("设备未配对")?;
    Ok(fingerprint(&record[32..]))
}

#[cfg(any(windows, test))]
pub fn discovery_tag(path: &Path, instance: &str, addr: SocketAddrV4) -> Result<String> {
    use snow::{
        params::DHChoice,
        resolvers::{CryptoResolver, DefaultResolver},
    };
    let Some(record) = load(path)? else {
        return Ok("new".into());
    };
    let mut host = DefaultResolver
        .resolve_dh(&DHChoice::Curve25519)
        .context("本机身份不可用")?;
    host.set(&record[..32]);
    let hint = fingerprint(host.pubkey());
    Ok(fingerprint(format!("{hint}/{instance}/{addr}").as_bytes()))
}

pub(super) fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(windows)]
    let protected = device_window::protect_record(bytes, true)?;
    #[cfg(windows)]
    let bytes = &protected[..];
    // create_new prevents two concurrent first connections replacing each other.
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .create_new(true)
        .write(true)
        .open(path)
        .context("无法保存配对，请检查是否已配对")?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e.into());
    }
    Ok(())
}

impl Session {
    #[cfg(any(unix, test))]
    pub(super) fn device(
        stream: TcpStream,
        client: bool,
        purpose: &[u8],
        path: &Path,
        approve: impl FnOnce(&str, Instant) -> Result<()>,
    ) -> Result<Self> {
        Self::device_with_key(stream, client, purpose, path, None, approve)
    }
    pub(super) fn device_with_key(
        stream: TcpStream,
        client: bool,
        purpose: &[u8],
        path: &Path,
        psk: Option<&[u8; 32]>,
        approve: impl FnOnce(&str, Instant) -> Result<()>,
    ) -> Result<Self> {
        let record = load(path)?;
        ensure!(
            psk.is_none() || record.is_none(),
            "已有配对，不能用随机密码覆盖"
        );
        let private = match &record {
            Some(r) => r[..32].to_vec(),
            None => Builder::new(HANDSHAKE.parse()?).generate_keypair()?.private,
        };
        // A different prologue prevents either side silently dropping into the
        // one-shot CLI protocol or negotiating a higher-permission operation.
        let context = [b"device-lab/desktop/v1/".as_slice(), purpose].concat();
        let (mut s, code) = Self::handshake_with_key(stream, client, &context, &private, psk)?;
        let Transport::Direct(_, noise) = &s.io else {
            unreachable!()
        };
        let peer: [u8; 32] = noise
            .get_remote_static()
            .context("缺少设备身份")?
            .try_into()?;
        if let Some(r) = record {
            ensure!(r[32..] == peer, "对端身份已更改，拒绝连接。请核对设备地址");
            s.exchange(b"paired")?;
        } else {
            s.exchange(b"new")?;
            let deadline = Instant::now() + Duration::from_secs(5 * 60);
            approve(&code, deadline)?;
            ensure!(Instant::now() < deadline, "配对确认已过期");
            s.until = deadline + SETUP;
            s.exchange(b"approved")?;
            save(path, &[private.as_slice(), &peer].concat())?;
            s.until = Instant::now() + SETUP;
            if let Err(e) = s.exchange(b"saved") {
                let _ = forget(path);
                return Err(e);
            }
        }
        s.until = Instant::now() + SETUP;
        if client {
            eprintln!("设备身份已验证");
        }
        Ok(s)
    }
    fn exchange(&mut self, marker: &[u8]) -> Result<()> {
        self.send(marker)?;
        ensure!(self.recv()? == marker, "两端配对状态不一致，请解除旧配对");
        Ok(())
    }
}

// Never move a listener to a VPN or a different adapter just because it was
// enumerated first. Ambiguous addresses require an explicit host selection.
#[cfg(any(windows, test))]
pub fn adapter_address(
    adapter: &str,
    old: SocketAddrV4,
    addresses: &[(std::net::Ipv4Addr, String)],
) -> Option<std::net::Ipv4Addr> {
    if adapter.is_empty() || !old.ip().is_private() {
        return None;
    }
    let mut choices = addresses
        .iter()
        .filter(|(ip, id)| ip.is_private() && id == adapter)
        .map(|(ip, _)| *ip);
    if choices.clone().any(|ip| ip == *old.ip()) {
        return Some(*old.ip());
    }
    let next = choices.next()?;
    choices.next().is_none().then_some(next)
}
