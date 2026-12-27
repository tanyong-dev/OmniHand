//! One-shot inbound ZIP and outbound application logs are separately paired.
//! The optional launch command is strictly local and has no network input.
use super::{SETUP, Session, VERIFY, WAIT, accept_once, address, prompt};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, IsTerminal},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    time::Instant,
};

pub(super) mod bundle;
pub(super) mod logs;
pub use bundle::{receive, send};
pub use logs::{follow, share_logs};

pub(super) fn root(path: &str) -> Result<PathBuf> {
    let p = Path::new(path);
    ensure!(
        p.is_absolute() && fs::symlink_metadata(p)?.is_dir(),
        "请指定已有测试目录的绝对路径"
    );
    let dir = p.canonicalize()?;
    ensure!(dir.parent().is_some(), "不能使用磁盘根目录");
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(dir.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
            "请使用本地磁盘"
        );
    }
    Ok(dir)
}

pub(super) fn member(dir: &Path, name: &str, ext: &str) -> Result<PathBuf> {
    let p = Path::new(name);
    ensure!(
        matches!(p.components().next(),Some(Component::Normal(x)) if x==p.as_os_str())
            && !name.contains([':', '/', '\\'])
            && !name
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)),
        "只允许测试目录下的单个 .{ext} 文件名"
    );
    let path = dir.join(p);
    ensure!(
        fs::symlink_metadata(&path)?.is_file() && path.canonicalize()?.parent() == Some(dir),
        "文件须位于指定测试目录内，不能是链接"
    );
    Ok(path)
}

fn create(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    Ok(opts.create_new(true).write(true).open(path)?)
}

fn pair(addr: &str, initiator: bool, scope: &[u8], access: &str, usage: &str) -> Result<Session> {
    ensure!(io::stdin().is_terminal(), "请在本机终端确认");
    #[cfg(unix)]
    if initiator && let Some(s) = super::hub::mac::open(addr, scope)? {
        return Ok(s);
    }
    let addr = address(addr)?;
    let stream = if initiator {
        TcpStream::connect_timeout(&addr.into(), SETUP)?
    } else {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        eprintln!("等待 120 秒，控制端运行 device-lab {usage}");
        accept_once(listener, WAIT)?
    };
    eprintln!("对端 {}", stream.peer_addr()?);
    Session::scoped(stream, initiator, scope, |code, until| {
        prompt(code, until, access)
    })
}

fn confirm_local(message: &str, word: &'static str) -> Result<()> {
    eprintln!("{message}\n确认请输入 {word} 并回车，其他输入取消（90 秒）。");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut line = String::new();
        let ok = io::stdin().lock().take(32).read_line(&mut line);
        let _ = tx.send(ok.is_ok() && line.ends_with('\n') && line.trim() == word);
    });
    ensure!(rx.recv_timeout(VERIFY).context("确认超时")?, "已取消");
    Ok(())
}

fn fingerprint(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    let mut f = File::open(path)?;
    let mut buffer = [0; 65536];
    loop {
        let n = io::Read::read(&mut f, &mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
    }
    Ok(bundle::hex(sha))
}

pub fn launch(folder: &str, name: &str) -> Result<()> {
    use std::process::{Command, Stdio};
    ensure!(io::stdin().is_terminal(), "请在测试机终端启动");
    let dir = root(folder)?;
    let exe = member(&dir, name, "exe")?;
    let hash = fingerprint(&exe)?;
    let path = dir.join(format!("run-{}.log", super::window::identifier()?));
    let log = create(&path)?;
    let started = (|| -> Result<_> {
        confirm_local(
            &format!(
                "将以当前账户启动 {exe:?}，无附加参数。请先核对程序来源。\nSHA-256 {hash}\n标准输出和错误写入 {path:?}。如需首行日志，请先在另一终端配对日志会话。"
            ),
            "launch",
        )?;
        ensure!(
            member(&dir, name, "exe")? == exe && fingerprint(&exe)? == hash,
            "程序已变更"
        );
        Command::new(&exe)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .spawn()
            .context("启动失败")
    })();
    drop(log);
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            if path.metadata().is_ok_and(|m| m.len() == 0) {
                let _ = fs::remove_file(&path);
            }
            return Err(e);
        }
    };
    eprintln!("PID {} · 本地启动，断开日志不影响程序。", child.id());
    let status = child.wait()?;
    eprintln!("程序已退出 {status}");
    ensure!(status.success(), "被测程序异常退出");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_single_member() {
        let d = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(super::super::window::identifier().unwrap());
        fs::create_dir(&d).unwrap();
        fs::write(d.join("测试.log"), b"").unwrap();
        assert!(member(&d, "测试.log", "log").is_ok());
        for bad in [
            "../测试.log",
            "./测试.log",
            "dir/测试.log",
            "dir\\测试.log",
            "a.log:foo.log",
            "测试.log.exe",
            "/测试.log",
        ] {
            assert!(member(&d, bad, "log").is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("测试.log"), d.join("link.log")).unwrap();
            assert!(member(&d, "link.log", "log").is_err());
            fs::remove_file(d.join("link.log")).unwrap();
        }
        fs::remove_file(d.join("测试.log")).unwrap();
        fs::remove_dir(d).unwrap();
    }
}
