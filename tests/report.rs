use device_lab::{DeviceInfo, MAX_REPORT};
use std::process::{Command, Stdio};

const WINDOWS: &str = r#"{"os":"windows","arch":"amd64","logicalCpus":16}"#;

#[test]
fn reads_legacy_windows_report() {
    assert_eq!(
        DeviceInfo::read(WINDOWS.as_bytes()).unwrap().to_string(),
        "windows/amd64 · 16 个逻辑处理器"
    );
}

#[test]
fn invalid_reports() {
    for bad in [
        "",
        "bad",
        "{}",
        &WINDOWS.repeat(2),
        &WINDOWS.replace("16", "-1"),
        &WINDOWS.replace("16", "0"),
        &WINDOWS.replace("16", "3.5"),
        &WINDOWS.replace("amd64", ""),
        &WINDOWS.replace("windows", r"win\u001B[2J"),
        &WINDOWS.replace("windows", &"a".repeat(33)),
    ] {
        assert!(DeviceInfo::read(bad.as_bytes()).is_err(), "{bad}");
    }
    let mut padded = WINDOWS.to_string() + " ".repeat(MAX_REPORT - WINDOWS.len()).as_str();
    assert!(DeviceInfo::read(padded.as_bytes()).is_ok());
    padded.push(' ');
    assert!(DeviceInfo::read(padded.as_bytes()).is_err());
}

#[test]
fn local_binaries_preserve_json_and_display() {
    let mut agent = Command::new(env!("CARGO_BIN_EXE_device-agent"))
        .arg("info")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_device-lab"))
        .arg("inspect")
        .stdin(agent.stdout.take().unwrap())
        .output()
        .unwrap();
    assert!(agent.wait().unwrap().success());
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        DeviceInfo::local().unwrap().to_string()
    );
}

#[test]
fn non_interactive_pairing_is_rejected() {
    for (exe, cmd) in [
        (env!("CARGO_BIN_EXE_device-agent"), "share"),
        (env!("CARGO_BIN_EXE_device-agent"), "session"),
        #[cfg(unix)]
        (env!("CARGO_BIN_EXE_device-lab"), "session"),
        (env!("CARGO_BIN_EXE_device-lab"), "connect"),
    ] {
        let result = Command::new(exe)
            .args([cmd, "127.0.0.1:50001"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("终端确认")
        );
    }
}
