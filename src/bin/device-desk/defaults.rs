//! Only enable app-owned storage. Received ZIPs are never a test catalog.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn folder(base: &Path, name: &str) -> Result<PathBuf> {
    ensure!(base.is_absolute(), "无效的本地目录");
    #[cfg(windows)]
    ensure!(
        matches!(base.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_))),
        "需要本地磁盘"
    );
    let mut path = base.to_owned();
    for component in ["OmniHand", name] {
        path.push(component);
        if !path.try_exists()? {
            fs::create_dir(&path)?;
        }
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_dir(), "目录不可用");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(meta.file_attributes() & 0x400 == 0, "目录不能为重解析点");
        }
    }
    Ok(path)
}

#[cfg(windows)]
pub fn downloads() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
    };
    let mut s = null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut s);
        if s.is_null() {
            return None;
        }
        let path = (hr >= 0).then(|| {
            let mut len = 0;
            while *s.add(len) != 0 {
                len += 1;
            }
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(s, len)))
        });
        CoTaskMemFree(s.cast());
        path
    }
}

fn fill(value: &mut String, path: Result<PathBuf>) -> Result<()> {
    let path = path?;
    *value = path.to_str().context("目录名无效")?.to_owned();
    Ok(())
}

pub fn configure(
    local: &Path,
    downloads: Option<&Path>,
    paths: &mut [String; 2],
    projects: &mut String,
    disabled: bool,
) -> Result<()> {
    let receive = if paths[0].is_empty() {
        fill(
            &mut paths[0],
            downloads
                .and_then(|base| folder(base, "Received").ok())
                .map_or_else(|| folder(local, "Received"), Ok),
        )
    } else {
        Ok(())
    };
    let catalog = if !disabled && projects.is_empty() {
        fill(projects, folder(local, "TestPackages"))
    } else {
        Ok(())
    };
    if paths[1].is_empty() {
        let file = folder(local, "Logs")?.join("OmniHand.log");
        if !file.try_exists()? {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file)?;
        }
        ensure!(file.symlink_metadata()?.is_file(), "默认日志不可用");
        fill(&mut paths[1], Ok(file))?;
    }
    receive.and(catalog)
}

// Do not append device details or user-supplied text to a selected application log.
pub fn event(local: &Path, selected: &str, kind: &'static str) {
    let path = local.join("OmniHand/Logs/OmniHand.log");
    if Path::new(selected) != path {
        return;
    }
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    if !meta.is_file() || meta.len() >= 1024 * 1024 {
        return;
    }
    if let Ok(mut out) = fs::OpenOptions::new().append(true).open(path) {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let _ = writeln!(out, "{} {kind}", time.as_secs());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_are_isolated_and_existing_choices_win() {
        let temp = std::env::temp_dir().join(format!("omni-folders-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let mut paths = Default::default();
        let mut catalog = String::new();
        configure(&temp, None, &mut paths, &mut catalog, false).unwrap();
        assert!(Path::new(&paths[0]).is_dir());
        assert!(Path::new(&catalog).is_dir());
        assert_ne!(paths[0], catalog);
        event(&temp, &paths[1], "test");
        assert!(fs::read_to_string(&paths[1]).unwrap().contains("test"));
        paths = ["custom".into(), "external.log".into()];
        catalog.clear();
        configure(&temp, None, &mut paths, &mut catalog, true).unwrap();
        assert!(catalog.is_empty());
        assert_eq!(paths, ["custom", "external.log"]);
        fs::remove_dir_all(temp).unwrap();
    }
}
