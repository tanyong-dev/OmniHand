//! Resolve a desktop application locally. Never execute a .lnk or forward its arguments.
use super::*;
use std::{
    ffi::OsString,
    fs,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{GUID, Interface, PCWSTR},
};

struct Apartment;
impl Apartment {
    fn init() -> Result<Self> {
        // A feature request runs on its own worker thread.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn known(folder: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(folder, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0.cast()));
        Some(path)
    }
}

fn local(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
}

fn shortcut(file: &Path) -> Result<PathBuf> {
    let name: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let mut target = vec![0u16; 32768];
    let mut args = [0u16; 512];
    // IPersistFile reads only the named shortcut. No Resolve, ShellExecute or search-path fallback.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        persist.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
        link.GetArguments(&mut args)?;
        ensure!(args[0] == 0, "快捷方式带有启动参数");
        link.GetPath(&mut target, null_mut(), 0)?;
    }
    let n = target
        .iter()
        .position(|c| *c == 0)
        .ok_or_else(|| anyhow::anyhow!("路径过长"))?;
    let path = PathBuf::from(OsString::from_wide(&target[..n]));
    ensure!(
        local(&path)
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && path.is_file(),
        "不是本机桌面程序"
    );
    Ok(path)
}

fn collect(
    root: &Path,
    depth: u8,
    name: &str,
    found: &mut Vec<PathBuf>,
    budget: &mut usize,
) -> Result<()> {
    if !local(root) {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        ensure!(*budget > 0, "菜单条目过多");
        *budget -= 1;
        let Ok(meta) = entry.metadata() else { continue };
        if meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() && depth > 0 {
            collect(&path, depth - 1, name, found, budget)?;
        } else if meta.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_lowercase() == name)
            && let Ok(target) = shortcut(&path)
            && !found.contains(&target)
        {
            found.push(target);
        }
    }
    Ok(())
}

pub struct Program(PathBuf);
impl Program {
    pub fn lookup(name: &str) -> Result<Option<Self>> {
        let _apt = Apartment::init()?;
        let mut found = vec![];
        let mut budget = 8192;
        let name = name.to_lowercase();
        if let Some(dir) = std::env::current_exe()?.parent() {
            collect(&dir.join("Applications"), 0, &name, &mut found, &mut budget)?;
        }
        for (folder, depth) in [
            (FOLDERID_Programs, 5),
            (FOLDERID_CommonPrograms, 5),
            (FOLDERID_Desktop, 0),
            (FOLDERID_PublicDesktop, 0),
        ] {
            if let Some(root) = known(&folder) {
                collect(&root, depth, &name, &mut found, &mut budget)?;
            }
        }
        ensure!(found.len() <= 1, "存在多个同名安装，请用更具体的应用名");
        Ok(found.pop().map(Self))
    }
    pub fn exe(&self) -> Result<&str> {
        self.0
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow::anyhow!("应用名称无效"))
    }
    pub fn matches(&self, s: &Selection) -> bool {
        s.image_matches(&self.0)
    }
    pub fn launch(&self, active: impl Fn() -> bool) -> Result<u32> {
        let parent = self
            .0
            .parent()
            .ok_or_else(|| anyhow::anyhow!("应用目录无效"))?;
        ensure!(interactive() && active(), "桌面或连接已不可用");
        Ok(Command::new(&self.0)
            .current_dir(parent)
            .spawn()
            .map_err(|_| anyhow::anyhow!("未能启动该桌面程序"))?
            .id())
    }
}
