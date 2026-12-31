//! A fixed HTTPS origin and a pinned Ed25519 key. No network-provided path,
//! command line, redirects, installer scripts or elevation.
use anyhow::{Context, Result, bail, ensure};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

const ORIGIN: &str = "https://omnihand.tanyarc.com/updates";
const KEY: &str = include_str!("../../../platform/windows/release-public.hex");
const LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    release: String,
    signature: String,
}
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Release {
    product: String,
    pub version: String,
    size: u64,
    sha256: String,
}

fn hex<const N: usize>(s: &str) -> Result<[u8; N]> {
    ensure!(s.len() == N * 2 && s.is_ascii(), "摘要或签名长度无效");
    let mut out = [0u8; N];
    for (b, chunk) in out.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *b = u8::from_str_radix(std::str::from_utf8(chunk)?, 16)?;
    }
    Ok(out)
}

fn version(s: &str) -> Result<[u16; 3]> {
    let mut parts = s.split('.');
    let mut v = [0; 3];
    for item in &mut v {
        let part = parts.next().context("版本不完整")?;
        *item = part.parse()?;
        ensure!(item.to_string() == part, "版本格式无效");
    }
    ensure!(parts.next().is_none(), "版本格式无效");
    Ok(v)
}

fn parse(raw: &[u8], key: &[u8]) -> Result<Release> {
    ensure!(raw.len() <= 4096, "更新清单过大");
    let env: Envelope = serde_json::from_slice(raw)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(env.release.as_bytes(), &hex::<64>(&env.signature)?)
        .map_err(|_| anyhow::anyhow!("更新签名无效"))?;
    let r: Release = serde_json::from_str(&env.release)?;
    ensure!(
        r.product == "omnihand-windows-x64" && (1..=LIMIT).contains(&r.size),
        "更新包不匹配"
    );
    version(&r.version)?;
    hex::<32>(&r.sha256)?;
    Ok(r)
}

fn get(file: &str, limit: u64) -> Result<Vec<u8>> {
    #[allow(deprecated)] // Same ring backend as the signal client.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(if limit <= 4096 {
            15
        } else {
            180
        })))
        .user_agent("OmniHand-Update")
        .build()
        .new_agent();
    let mut response = agent
        .get(format!("{ORIGIN}/{file}"))
        .header("Cache-Control", "no-cache")
        .call()?;
    ensure!(response.status().as_u16() == 200, "更新服务器未返回文件");
    Ok(response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

pub fn check() -> Result<Option<Release>> {
    let release = parse(&get("windows-x64.json", 4096)?, &hex::<32>(KEY.trim())?)?;
    Ok((version(&release.version)? > version(env!("CARGO_PKG_VERSION"))?).then_some(release))
}

impl Release {
    fn verify(&self, data: &[u8]) -> Result<()> {
        ensure!(
            self.size == data.len() as u64 && Sha256::digest(data)[..] == hex::<32>(&self.sha256)?,
            "下载不完整或摘要不符"
        );
        Ok(())
    }
    pub fn download(&self) -> Result<Vec<u8>> {
        let data = get(&format!("{}/device-desk.exe", self.version), self.size)?;
        self.verify(&data)?;
        Ok(data)
    }
}

pub struct Swap {
    target: PathBuf,
    backup: PathBuf,
}
impl Swap {
    // The running image stays mapped until the dialog and its session stop.
    // Rename it on the same volume. A sharing violation leaves it untouched.
    pub fn install(target: &Path, release: &Release, data: &[u8]) -> Result<Self> {
        ensure!(
            version(&release.version)? > version(env!("CARGO_PKG_VERSION"))?,
            "不能安装旧版"
        );
        release.verify(data)?;
        ensure!(
            target.is_absolute() && target.symlink_metadata()?.is_file(),
            "程序路径无效"
        );
        let id = getrandom::u64().map_err(|_| anyhow::anyhow!("无法准备临时文件"))?;
        let backup = target.with_extension(format!("{}.{}.bak", env!("CARGO_PKG_VERSION"), id));
        let staged = target.with_extension(format!("{id}.new"));
        ensure!(!backup.try_exists()?, "备份文件已存在");
        let mut out = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staged)
            .context("安装目录不可写，请将程序移至当前用户的可写目录")?;
        let result = (|| -> Result<()> {
            out.write_all(data)?;
            out.sync_all()?;
            drop(out);
            release.verify(&fs::read(&staged)?)?;
            fs::rename(target, &backup).context("当前程序被占用，旧版未更改")?;
            if let Err(err) = fs::rename(&staged, target) {
                fs::rename(&backup, target)
                    .with_context(|| format!("请从 {} 恢复旧版", backup.display()))?;
                bail!("替换失败，已还原旧版：{err}");
            }
            Ok(())
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&staged);
            return Err(e);
        }
        Ok(Self {
            target: target.to_owned(),
            backup,
        })
    }
    pub fn restart(self, mut launch: impl FnMut(&Path) -> Result<()>) -> Result<()> {
        if let Err(err) = launch(&self.target) {
            fs::rename(&self.backup, &self.target)
                .with_context(|| format!("新版未启动，请从 {} 恢复", self.backup.display()))?;
            launch(&self.target).context("已恢复旧版，请重新打开")?;
            bail!("新版未启动，已回退到旧版：{err}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    fn sample() -> Release {
        Release {
            product: "omnihand-windows-x64".into(),
            version: "1.9.0".into(),
            size: 3,
            sha256: Sha256::digest(b"new")
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        }
    }
    #[test]
    fn only_signed_manifests_for_this_product() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let signed = |product: &str| {
            let r=serde_json::json!({"version":"0.20.1","size":3,"sha256":sample().sha256,"product":product}).to_string();
            let sig: String = key
                .sign(r.as_bytes())
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            serde_json::json!({"release":r,"signature":sig}).to_string()
        };
        let public = key.public_key().as_ref();
        let msg = signed("omnihand-windows-x64");
        assert!(parse(msg.as_bytes(), public).is_ok());
        assert!(parse(msg.replace("0.20.1", "0.20.2").as_bytes(), public).is_err());
        assert!(parse(signed("wrong").as_bytes(), public).is_err());
        assert!(parse(msg.as_bytes(), &hex::<32>(KEY.trim()).unwrap()).is_err());
        assert!(version("0.20.0").unwrap() > version("0.9.99").unwrap());
        for v in ["1.2", "1.2.3/../", "01.2.3", "1.2.3.4"] {
            assert!(version(v).is_err());
        }
    }
    #[test]
    fn verify_before_swap_and_restore_on_failed_launch() {
        let dir = std::env::temp_dir().join(format!("omni-update-{}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("device-desk.exe");
        fs::write(&file, b"old").unwrap();
        let mut r = sample();
        assert!(Swap::install(&file, &r, b"bad").is_err());
        r.version = "0.1.0".into();
        assert!(Swap::install(&file, &r, b"new").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"old");
        let swap = Swap::install(&file, &sample(), b"new").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(fs::read(&swap.backup).unwrap(), b"old");
        let mut calls = 0;
        assert!(
            swap.restart(|p| {
                calls += 1;
                ensure!(fs::read(p)? == b"old", "启动失败");
                Ok(())
            })
            .is_err()
        );
        assert_eq!(calls, 2);
        assert_eq!(fs::read(&file).unwrap(), b"old");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn running_windows_image_can_be_updated() {
        use std::process::Command;
        let exe = std::env::current_exe().unwrap();
        if let Some(dir) = std::env::var_os("OMNIHAND_TEST_CHILD") {
            // Operate only on the private copy created by the parent test.
            assert_eq!(exe, PathBuf::from(dir).join("test-host.exe"));
            let data = fs::read(&exe).unwrap();
            let mut r = sample();
            r.size = data.len() as u64;
            r.sha256 = Sha256::digest(&data)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let swap = Swap::install(&exe, &r, &data).unwrap();
            assert!(swap.backup.is_file());
            swap.restart(|p| {
                ensure!(
                    Command::new(p)
                        .args([
                            "--exact",
                            "update::tests::only_signed_manifests_for_this_product"
                        ])
                        .status()?
                        .success(),
                    "test child failed"
                );
                Ok(())
            })
            .unwrap();
            return;
        }
        let dir = std::env::temp_dir().join(format!("omni-swap-{}", getrandom::u64().unwrap()));
        fs::create_dir(&dir).unwrap();
        let copy = dir.join("test-host.exe");
        fs::copy(exe, &copy).unwrap();
        let result = Command::new(copy)
            .args([
                "--exact",
                "update::tests::running_windows_image_can_be_updated",
            ])
            .env("OMNIHAND_TEST_CHILD", &dir)
            .status()
            .unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(result.success());
    }
    #[test]
    #[ignore = "requires the public release site"]
    fn public_release() {
        let release = parse(
            &get("windows-x64.json", 4096).unwrap(),
            &hex::<32>(KEY.trim()).unwrap(),
        )
        .unwrap();
        assert_eq!(release.version, env!("CARGO_PKG_VERSION"));
        assert!(check().unwrap().is_none());
        assert!(release.download().unwrap().starts_with(b"MZ"));
    }
}
