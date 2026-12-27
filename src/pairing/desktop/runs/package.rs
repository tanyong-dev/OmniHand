//! Catalog entries are local ZIPs or a pinned SHA-256 for a received build.
//! Rebuild a fresh working tree for each run. Never unpack into a live install.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Component, Path};

pub(super) struct Build {
    pub(super) root: PathBuf,
    source: PathBuf,
    digest: Option<String>,
}
pub(super) fn catalog(folder: &str, upload: Option<PathBuf>) -> Result<BTreeMap<String, Build>> {
    let dir = lab::root(folder)?;
    let mut entries = BTreeMap::new();
    for item in fs::read_dir(&dir)? {
        let item = item?;
        if !item.file_type()?.is_file() {
            continue;
        }
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || name.chars().any(char::is_control) {
            continue;
        }
        let ext = Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "zip" | "sha256") {
            continue;
        }
        ensure!(
            name.len() <= 150 && entries.len() < 32,
            "请将测试目录整理为至多 32 个短名称的测试包"
        );
        let source = lab::member(&dir, &name, &ext)?;
        let build = if ext == "sha256" {
            ensure!(source.metadata()?.len() <= 512, "测试包摘要文件过长");
            let text = fs::read_to_string(source)?;
            let hash = text.split_whitespace().next().unwrap_or("");
            ensure!(
                hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
                "测试包摘要无效"
            );
            Build {
                root: dir.clone(),
                source: upload.clone().unwrap_or_default(),
                digest: Some(hash.to_lowercase()),
            }
        } else {
            Build {
                root: dir.clone(),
                source,
                digest: None,
            }
        };
        entries.insert(name, build);
    }
    Ok(entries)
}
impl Build {
    pub(super) fn pin(&mut self, digest: String) -> Result<()> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "无效测试包摘要"
        );
        let digest = digest.to_ascii_lowercase();
        ensure!(
            self.digest.as_ref().is_none_or(|d| d == &digest),
            "登记的摘要与并行任务不一致"
        );
        self.digest = Some(digest);
        Ok(())
    }
    pub(super) fn describe(&self, name: &str) -> Value {
        json!({"app":name,"source":if self.digest.is_some(){"upload"}else{"local"},"sha256":self.digest})
    }
    pub(super) fn deploy(&self, run: &Run, dir: &Path) -> Result<PathBuf> {
        ensure!(
            !self.source.as_os_str().is_empty(),
            "请先在本次连接中传入对应的 ZIP"
        );
        ensure!(self.source.symlink_metadata()?.is_file(), "测试包已变化");
        let mut input = File::open(&self.source)?;
        let limit = 8u64 << 30;
        ensure!(
            (22..=limit).contains(&input.metadata()?.len()),
            "测试包大小无效"
        );
        let mut stored = fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(dir.join("build.zip"))?;
        let mut hash = Sha256::new();
        let mut bytes = [0; 65536];
        let mut copied = 0;
        loop {
            run.check()?;
            let n = input.read(&mut bytes)?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            ensure!(copied <= limit, "测试包过大");
            stored.write_all(&bytes[..n])?;
            hash.update(&bytes[..n]);
        }
        let hash = hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        ensure!(
            self.digest.as_ref().is_none_or(|d| d == &hash),
            "传入 ZIP 与测试目录中的摘要不一致"
        );
        run.data.lock().unwrap().digest = hash;
        stored.rewind()?;
        let mut zip = zip::ZipArchive::new(stored).context("无法读取 ZIP")?;
        ensure!(zip.len() <= 50000, "ZIP 条目过多");
        let base = dir.join("app");
        fs::create_dir(&base)?;
        let mut candidates = vec![];
        let mut total = 0u64;
        for i in 0..zip.len() {
            run.check()?;
            let mut entry = zip.by_index(i).context("无法读取 ZIP 条目")?;
            ensure!(
                !entry.is_symlink() && !entry.encrypted(),
                "不支持链接或加密条目"
            );
            let name = entry.name()?.into_owned();
            let path = valid_path(&name)?;
            if path.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .is_some_and(|s| s == "__MACOSX" || s.starts_with("._") || s == ".DS_Store")
            }) {
                continue;
            }
            let dest = base.join(&path);
            if entry.is_dir() {
                fs::create_dir_all(dest)?;
                continue;
            }
            ensure!(
                entry.is_file() && entry.size() <= (16u64 << 30) - total,
                "条目异常或解压后超过 16 GiB"
            );
            fs::create_dir_all(dest.parent().context("无效目录")?)?;
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)?;
            let mut count = 0;
            loop {
                run.check()?;
                let n = entry.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                ensure!(count <= entry.size(), "ZIP 文件长度不一致");
                f.write_all(&bytes[..n])?;
            }
            ensure!(count == entry.size(), "ZIP 文件不完整");
            total += count;
            if dest
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
            {
                candidates.push((path.components().count(), dest));
            }
        }
        candidates.sort_by_key(|c| c.0);
        let (depth, exe) = candidates.first().context("没有找到测试程序")?;
        ensure!(
            *depth <= 2 && candidates.get(1).is_none_or(|c| c.0 > *depth),
            "请在 ZIP 根目录或一级目录中放一个主程序"
        );
        Ok(exe.clone())
    }
}

fn valid_path(name: &str) -> Result<PathBuf> {
    let bare = name.strip_suffix('/').unwrap_or(name);
    ensure!(
        !bare.is_empty() && bare.len() <= 1024 && bare.split('/').count() <= 32,
        "ZIP 路径无效"
    );
    for part in bare.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':', '*', '?', '<', '>', '"', '|'])
                && !part.chars().any(char::is_control)
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !((stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.chars().count() == 4
                    && stem.ends_with(|c: char| c.is_numeric()))
                && matches!(
                    Path::new(part).components().next(),
                    Some(Component::Normal(_))
                ),
            "ZIP 含非法文件名"
        );
    }
    Ok(bare.into())
}

pub(super) struct Stage(pub PathBuf);
impl Stage {
    pub(super) fn new(root: &Path) -> Result<Self> {
        let path = root.join(format!("device-lab-{}", window::identifier()?));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    pub(super) fn clean(&mut self) -> std::io::Result<()> {
        for attempt in 0..=4 {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) if attempt == 4 => return Err(e),
                Err(_) => thread::sleep(Duration::from_millis(125)),
            }
        }
        self.0.clear();
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty()
            && let Err(e) = fs::remove_dir_all(&self.0)
        {
            eprintln!("清理本次工作目录失败 {:?}: {e}", self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths() {
        for path in [
            "../app.exe",
            "D:/app.exe",
            "//host/share",
            "a\\foo",
            "app.exe:extra",
            "dir/NUL.txt",
            "x/./y",
            "x/dir. /app",
            "COM1.exe",
            "LPT9",
        ] {
            assert!(valid_path(path).is_err(), "{path}");
        }
        assert!(valid_path("项目/测试程序.exe").is_ok());
    }
}
