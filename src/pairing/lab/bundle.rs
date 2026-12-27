use super::*;
use crate::MAX_REPORT;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
pub(in crate::pairing) const SCOPE: &[u8] = b"device-lab/test-zip/v1";
const MAX: u64 = 8 * 1024 * 1024 * 1024;
const LIMIT: Duration = Duration::from_secs(3600);

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(in crate::pairing) struct Offer {
    bytes: u64,
    sha256: String,
}
impl Offer {
    fn validate(&self) -> Result<()> {
        ensure!(
            (22..=MAX).contains(&self.bytes)
                && self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "大小或 SHA-256 无效"
        );
        Ok(())
    }
    pub(in crate::pairing) fn describe(&self) -> String {
        format!("{} 字节\nSHA-256 {}", self.bytes, self.sha256)
    }
}

pub(super) fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn digest(file: &mut File) -> Result<Offer> {
    let bytes = file.metadata()?.len();
    ensure!((22..=MAX).contains(&bytes), "ZIP 大小应为 22 字节至 8 GiB");
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    let mut left = bytes;
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        if left == bytes {
            ensure!(
                buf.starts_with(b"PK\x03\x04") || buf.starts_with(b"PK\x05\x06"),
                "未识别 ZIP 文件头"
            );
        }
        sha.update(&buf[..n]);
        left -= n as u64;
    }
    file.rewind()?;
    Ok(Offer {
        bytes,
        sha256: hex(sha),
    })
}
struct Stage {
    dir: PathBuf,
    part: PathBuf,
    owns_part: bool,
}
impl Stage {
    fn open(dir: &Path) -> Result<Self> {
        let dir = dir.join(format!("lab-{}", super::super::window::identifier()?));
        let b = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(&dir)?;
        Ok(Self {
            part: dir.join("package.part"),
            owns_part: false,
            dir,
        })
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if self.owns_part && self.part.exists() && fs::remove_file(&self.part).is_err() {
            eprintln!("请检查未完成文件 {:?}", self.part);
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

fn progress(done: u64, total: u64, percent: &mut u64) {
    let next = done * 100 / total;
    if next >= *percent {
        eprintln!("传输 {next}%");
        *percent = next + 5;
    }
}
fn budget(s: &mut Session, end: Instant) {
    s.until = end.min(Instant::now() + Duration::from_secs(30));
}

pub fn send(addr: &str, path: &str) -> Result<()> {
    let path = Path::new(path);
    ensure!(
        path.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("zip"))
            && path.symlink_metadata()?.is_file(),
        "请选择常规 ZIP 文件"
    );
    let mut file = File::open(path)?;
    let offer = digest(&mut file)?;
    eprintln!("即将发送 {path:?}\n{}", offer.describe());
    let mut s = pair(addr, true, SCOPE, "仅发送这一个 ZIP，不启动程序。", "")?;
    s.send(&serde_json::to_vec(&offer)?)?;
    s.until += VERIFY;
    eprintln!("等待测试机核对大小和摘要。");
    super::super::cancellable(s, |mut s, _| {
        ensure!(s.recv()? == b"accept", "未获接收许可");
        let end = Instant::now() + LIMIT;
        let mut buf = [0; MAX_REPORT];
        let mut done = 0;
        let mut next = 5;
        while done < offer.bytes {
            let n = (offer.bytes - done).min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..n])?;
            budget(&mut s, end);
            s.send(&buf[..n])?;
            done += n as u64;
            progress(done, offer.bytes, &mut next);
        }
        budget(&mut s, end);
        ensure!(s.recv()? == b"verified", "接收端未确认完整性");
        s.send(b"finish")?;
        ensure!(s.recv()? == b"saved", "未收到保存确认，请在测试机核对");
        eprintln!("接收端 SHA-256 一致，ZIP 已保存。");
        Ok(())
    })
}

pub fn receive(addr: &str, folder: &str) -> Result<()> {
    let dir = root(folder)?;
    let mut s = pair(
        addr,
        false,
        SCOPE,
        "仅接收一份 ZIP，保存前还需核对摘要。",
        &format!("send {addr} 文件.zip"),
    )?;
    let offer = read_offer(&mut s)?;
    confirm_local(
        &format!(
            "保存到 {dir:?} 下的新目录，不自动解压或运行。请与发送方核对\n{}",
            offer.describe()
        ),
        "receive",
    )?;
    super::super::cancellable(s, |s, stop| store(s, &dir, offer, stop, |_| {}).map(drop))
}

pub(in crate::pairing) fn read_offer(s: &mut Session) -> Result<Offer> {
    let offer: Offer = serde_json::from_slice(&s.recv()?)?;
    offer.validate()?;
    Ok(offer)
}

pub(in crate::pairing) fn store(
    mut s: Session,
    dir: &Path,
    offer: Offer,
    stop: &AtomicBool,
    report: impl Fn(u64),
) -> Result<PathBuf> {
    let end = Instant::now() + LIMIT;
    budget(&mut s, end);
    let mut stage = Stage::open(dir)?;
    let mut out = create(&stage.part)?;
    stage.owns_part = true;
    s.send(b"accept")?;
    let mut next = 5;
    let mut done = 0;
    let mut sha = Sha256::new();
    while done < offer.bytes {
        budget(&mut s, end);
        let bytes = s.recv()?;
        ensure!(
            bytes.len() == (offer.bytes - done).min(MAX_REPORT as u64) as usize,
            "ZIP 分片长度错误"
        );
        if done == 0 {
            ensure!(
                bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06"),
                "文件头错误"
            );
        }
        out.write_all(&bytes)?;
        sha.update(&bytes);
        done += bytes.len() as u64;
        if done * 100 / offer.bytes >= next {
            report(done * 100 / offer.bytes);
        }
        progress(done, offer.bytes, &mut next);
    }
    out.sync_all()?;
    drop(out);
    verify(&offer, sha)?;
    budget(&mut s, end);
    s.send(b"verified")?;
    ensure!(s.recv()? == b"finish", "传输已中止");
    let dest = publish(&stage, stop)?;
    eprintln!("已保存 {dest:?}");
    s.send(b"saved")
        .with_context(|| format!("文件已保存到 {}，回执发送失败", dest.display()))?;
    Ok(dest)
}

fn verify(o: &Offer, h: Sha256) -> Result<()> {
    ensure!(hex(h) == o.sha256, "SHA-256 不一致");
    Ok(())
}
fn publish(stage: &Stage, stop: &AtomicBool) -> Result<PathBuf> {
    ensure!(!stop.load(Ordering::Acquire), "已取消");
    let dest = stage.dir.join("package.zip");
    // Atomic, no clobber. Both paths are on the same local volume.
    fs::hard_link(&stage.part, &dest).context("保存失败，需要支持硬链接的本地磁盘，例如 NTFS")?;
    Ok(dest)
}
