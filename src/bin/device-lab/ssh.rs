//! The Mac launches the system OpenSSH client for a configured device.
//! No server, passwords, keys or local shell in OmniHand.
use anyhow::{Context, Result, bail, ensure};
use base64::prelude::*;
use std::{
    io::{self, Read, Write},
    net::Ipv4Addr,
    os::{fd::AsFd, unix::process::CommandExt},
    process::Command,
};

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    Default,
    Powershell,
    Cmd,
    Sh,
}

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Job {
    Exec {
        command: String,
        shell: Option<Shell>,
        cwd: Option<String>,
    },
    Terminal,
    Transfer {
        direction: Direction,
        local: String,
        remote: String,
        recursive: Option<bool>,
        resume: Option<bool>,
    },
}

fn remote_command(shell: Shell, command: &str, cwd: Option<&str>) -> Result<String> {
    ensure!(
        !command.trim().is_empty() && !command.contains('\0'),
        "命令为空或包含 NUL"
    );
    let cwd = cwd.filter(|p| !p.is_empty());
    if let Some(p) = cwd {
        ensure!(!p.chars().any(char::is_control), "工作目录无效");
    }
    Ok(match shell {
        Shell::Default => {
            ensure!(cwd.is_none(), "指定工作目录时请选择 powershell、cmd 或 sh");
            command.to_string()
        }
        Shell::Powershell => {
            let cd = cwd
                .map(|p| {
                    format!(
                        "Set-Location -LiteralPath '{}' -ErrorAction Stop\n",
                        p.replace('\'', "''")
                    )
                })
                .unwrap_or_default();
            let script = format!(
                "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\n{cd}{command}\nif (!$?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; exit 1 }}"
            );
            let encoded = BASE64_STANDARD.encode(
                script
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
            let text = format!(
                "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}"
            );
            ensure!(text.len() < 8000, "命令太长，请通过 SFTP 上传脚本再运行");
            text
        }
        Shell::Cmd => {
            let cd = if let Some(p) = cwd {
                ensure!(
                    !p.contains(['"', '%', '!']),
                    "CMD 目录含特殊字符，请使用 PowerShell"
                );
                format!("cd /d \"{p}\" && ")
            } else {
                String::new()
            };
            format!("cmd.exe /d /s /c \"{cd}{command}\"")
        }
        Shell::Sh => {
            let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
            let cd = cwd
                .map(|p| format!("cd {} && ", quote(p)))
                .unwrap_or_default();
            format!("sh -c {}", quote(&format!("{cd}{command}")))
        }
    })
}
fn location(p: &str) -> Result<String> {
    ensure!(
        !p.is_empty()
            && p.len() <= 1500
            && !p.starts_with(['-', '~'])
            && !p.chars().any(char::is_control)
            && !p.contains(['"', '\\', '*', '?', '[', ']', '{', '}']),
        "SFTP 请使用单一路径和正斜杠，不支持通配符、双引号或控制字符"
    );
    Ok(format!("\"{p}\""))
}
fn batch(
    direction: Direction,
    local: &str,
    remote: &str,
    recursive: bool,
    resume: bool,
) -> Result<String> {
    ensure!(
        std::path::Path::new(local).is_absolute(),
        "请选择 Mac 绝对路径"
    );
    let local = location(local)?;
    let mut remote = remote.replace('\\', "/");
    if remote
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && remote.get(1..3) == Some(":/")
    {
        remote.insert(0, '/');
    }
    let remote = location(&remote)?;
    let (op, src, dst) = match direction {
        Direction::Upload => ("put", local, remote),
        Direction::Download => ("get", remote, local),
    };
    let recursive = if recursive { " -R" } else { "" };
    let resume = if resume { " -a" } else { "" };
    Ok(format!("{op}{recursive}{resume} {src} {dst}\n"))
}

fn profile_args(ip: &str, profile: &str) -> Result<Vec<String>> {
    let addr: Ipv4Addr = ip.parse()?;
    ensure!(addr.is_private() || addr.is_loopback(), "设备地址无效");
    ensure!(
        profile
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && profile.len() <= 128
            && profile
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "请选择已有 SSH 配置别名"
    );
    let mut args = Vec::new();
    for setting in [
        "BatchMode=yes",
        "StrictHostKeyChecking=yes",
        "UpdateHostKeys=no",
        "ConnectTimeout=10",
        "ServerAliveInterval=10",
        "ServerAliveCountMax=3",
        "ControlMaster=no",
        "ControlPath=none",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "RemoteCommand=none",
        "ForkAfterAuthentication=no",
        "ProxyCommand=none",
        "CanonicalizeHostname=no",
    ] {
        args.push(format!("-o{setting}"));
    }
    Ok(args)
}
// On a verified move the route changes, but the SSH host pin must not.
// Leave the user's profile, key files, port and any explicit HostKeyAlias intact.
fn destination(config: &str, ip: &str, anchor: Option<&str>) -> Result<Vec<String>> {
    let host = config
        .lines()
        .find_map(|line| line.strip_prefix("hostname "));
    let mut options = vec![format!("-oHostname={ip}")];
    if host != Some(ip) {
        let original = anchor
            .filter(|value| Some(*value) == host)
            .context("SSH 别名与设备 IP 不一致，请检查 Mac 的 SSH 配置")?;
        let saved: Ipv4Addr = original.parse()?;
        ensure!(
            saved.is_private() && ip.parse::<Ipv4Addr>()?.is_private(),
            "SSH 地址无效"
        );
        if !config.lines().any(|line| line.starts_with("hostkeyalias ")) {
            options.push(format!("-oHostKeyAlias={saved}"));
        }
    }
    Ok(options)
}

pub fn start(ip: &str, profile: &str, anchor: Option<&str>) -> Result<()> {
    let args = profile_args(ip, profile)?;
    // Do not consume any terminal input queued after the initial JSON packet.
    let mut input = std::fs::File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut bytes = Vec::new();
    loop {
        let mut b = [0];
        input.read_exact(&mut b)?;
        if b[0] == b'\n' {
            break;
        }
        ensure!(bytes.len() < 65536, "SSH 请求太大");
        bytes.push(b[0]);
    }
    drop(input);
    let job: Job = serde_json::from_slice(&bytes)?;
    let resolved = Command::new("/usr/bin/ssh")
        .arg("-G")
        .args(&args)
        .args(["--", profile])
        .stdin(std::process::Stdio::null())
        .output()?;
    let config = String::from_utf8_lossy(&resolved.stdout);
    ensure!(resolved.status.success(), "无法读取 SSH 配置");
    let mut args = args;
    args.extend(destination(&config, ip, anchor)?);
    let mut client = Command::new("/usr/bin/ssh");
    client.args(&args).args(["-e", "none"]);
    match job {
        Job::Exec {
            command,
            shell,
            cwd,
        } => {
            let text = remote_command(shell.unwrap_or(Shell::Default), &command, cwd.as_deref())?;
            client.args(["-T", "--", profile, &text]);
        }
        Job::Terminal => {
            client
                .args(["-tt", "--", profile])
                .env("TERM", "xterm-256color");
        }
        Job::Transfer {
            direction,
            local,
            remote,
            recursive,
            resume,
        } => {
            let line = batch(
                direction,
                &local,
                &remote,
                recursive.unwrap_or(false),
                resume.unwrap_or(false),
            )?;
            let (read, mut write) = io::pipe()?;
            write.write_all(line.as_bytes())?;
            drop(write);
            client = Command::new("/usr/bin/sftp");
            client
                .args(&args)
                .args(["-b", "-", "--", profile])
                .stdin(read);
        }
    }
    let err = client.exec();
    bail!(
        "{}",
        anyhow::Error::from(err).context("启动系统 OpenSSH 失败")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_move_preserves_host_pin() {
        let old = "192.168.1.8";
        let new = "192.168.2.9";
        let cfg = format!("hostname {old}\n");
        assert!(destination(&cfg, new, None).is_err());
        assert!(destination(&cfg, new, Some("192.168.1.9")).is_err());
        assert_eq!(
            destination(&cfg, new, Some(old)).unwrap(),
            ["-oHostname=192.168.2.9", "-oHostKeyAlias=192.168.1.8"]
        );
        assert_eq!(
            destination(&(cfg + "hostkeyalias laptop\n"), new, Some(old))
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn host_options_are_not_remote_input() {
        for alias in ["", "-oProxyCommand=x", "me@host", "a:b", "a b", "a\nb"] {
            assert!(profile_args("127.0.0.1", alias).is_err());
        }
        assert!(profile_args("192.168.1.42", "lab-win").is_ok());
        assert!(profile_args("8.8.8.8", "demo").is_err());
    }
    #[test]
    fn one_sftp_operation_only() {
        for path in ["x\n!echo", "\"", "a*", "-r", "a\rtest"] {
            assert!(batch(Direction::Download, "/tmp/x", path, false, false).is_err());
        }
        assert_eq!(
            batch(Direction::Upload, "/tmp/demo a", "D:\\测试", true, true).unwrap(),
            "put -R -a \"/tmp/demo a\" \"/D:/测试\"\n"
        );
    }
    #[test]
    fn default_and_working_directory() {
        assert!(remote_command(Shell::Default, "echo ok", Some("d")).is_err());
        assert_eq!(
            remote_command(Shell::Default, "echo ok", None).unwrap(),
            "echo ok"
        );
        let cmd = remote_command(Shell::Sh, "pwd; printf '%s' 'hi'", Some("/tmp")).unwrap();
        let out = Command::new("sh").args(["-c", &cmd]).output().unwrap();
        assert!(out.status.success() && out.stdout.ends_with(b"hi"));
    }
}
