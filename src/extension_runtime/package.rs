use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    extension: Identity,
    runtime: Runtime,
    permissions: Permissions,
    tools: Tools,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    id: String,
    name: String,
    version: String,
    api_version: u32,
    platforms: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Runtime {
    r#type: String,
    entry: String,
    startup: String,
    idle_timeout: u32,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permissions {
    capabilities: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tools {
    names: Vec<String>,
}

fn plain(path: &Path, dir: bool) -> Result<()> {
    let m = path.symlink_metadata()?;
    ensure!(
        if dir { m.is_dir() } else { m.is_file() },
        "扩展文件类型异常"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "不允许重解析点");
    }
    Ok(())
}
pub(super) fn directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    plain(path, true)
}
fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    plain(path, false)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= max,
        "扩展文件大小异常"
    );
    Ok(bytes)
}
pub(super) fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = fs::File::create_new(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}
pub(super) fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(super) struct Package {
    pub version: String,
    manifest: Vec<u8>,
    payload: Vec<u8>,
}
impl Package {
    pub fn load(root: &Path, store: &str, p: &Policy) -> Result<Self> {
        plain(root, true)?;
        plain(&root.join("approved"), true)?;
        let pin = read(&root.join("approved").join(p.id), 80)?;
        let folder = root.join(store).join(p.id);
        plain(&root.join(store), true)?;
        plain(&folder, true)?;
        let manifest = read(&folder.join("extension.toml"), 8192)?;
        ensure!(
            digest(&manifest) == std::str::from_utf8(&pin)?.trim(),
            "清单未获本机批准"
        );
        let m: Manifest = toml::from_str(std::str::from_utf8(&manifest)?)?;
        let (e, r) = (m.extension, m.runtime);
        ensure!(
            e.id == p.id
                && e.api_version == API
                && e.platforms == ["windows"]
                && !e.name.is_empty()
                && e.version.split('.').count() == 3
                && e.version.split('.').all(|n| !n.is_empty()
                    && n.bytes().all(|b| b.is_ascii_digit())
                    && n.len() <= 8),
            "扩展版本或平台不兼容"
        );
        ensure!(
            r.r#type == "process"
                && r.entry == p.entry
                && r.startup == "on-demand"
                && r.idle_timeout == 0
                && m.permissions.capabilities == [p.capability]
                && m.tools.names == [p.tool],
            "扩展权限或入口不匹配"
        );
        let payload = read(&folder.join(p.entry), 16 * 1024 * 1024)?;
        ensure!(digest(&payload) == r.sha256, "扩展摘要不匹配");
        Ok(Self {
            version: e.version,
            manifest,
            payload,
        })
    }
    pub fn install(self, base: &Path, p: &Policy, check: &impl Fn() -> Result<()>) -> Result<()> {
        directory(base)?;
        let staging = base.join(format!(".stage-{}", crate::pairing::window::identifier()?));
        fs::create_dir(&staging)?;
        let result = (|| {
            write(&staging.join("extension.toml"), &self.manifest)?;
            let exe = staging.join(p.entry);
            write(&exe, &self.payload)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(exe, fs::Permissions::from_mode(0o700))?;
            }
            check()?;
            fs::rename(&staging, base.join(p.id))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }
}
pub(super) fn remove(base: &Path, p: &Policy) -> Result<()> {
    plain(base, true)?;
    let dir = base.join(p.id);
    plain(&dir, true)?;
    for file in fs::read_dir(&dir)? {
        let file = file?;
        ensure!(
            ["extension.toml", "enabled", p.entry]
                .iter()
                .any(|s| file.file_name() == *s),
            "存在其他文件，保留目录"
        );
        plain(&file.path(), false)?;
    }
    for f in ["enabled", p.entry, "extension.toml"] {
        crate::pairing::trust::forget(&dir.join(f))?;
    }
    fs::remove_dir(dir)?;
    Ok(())
}
pub(super) fn enabled(path: &Path) -> bool {
    read(path, 8).is_ok_and(|v| v == b"1")
}
pub(super) fn verified_dir(base: &Path, dir: &Path) -> Result<()> {
    plain(base, true)?;
    plain(dir, true)
}
