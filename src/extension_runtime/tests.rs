use super::*;
use package::digest;
struct TestRoot(std::path::PathBuf);
impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn staged(payload: &[u8], change: impl FnOnce(String) -> String) -> TestRoot {
    let temp = TestRoot(std::env::temp_dir().join(crate::pairing::window::identifier().unwrap()));
    let root = &temp.0;
    let p = &REGISTRY[0];
    let dir = root.join("catalog").join(p.id);
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(root.join("approved")).unwrap();
    let manifest = change(
        include_str!("../../extensions/browser/extension.toml")
            .replace("@DIGEST@", &digest(payload)),
    );
    fs::write(dir.join("extension.toml"), &manifest).unwrap();
    fs::write(dir.join(p.entry), payload).unwrap();
    fs::write(
        root.join("approved").join(p.id),
        digest(manifest.as_bytes()),
    )
    .unwrap();
    temp
}
fn request(root: &TestRoot, op: &str) -> Result<Value> {
    let mut value = json!({"op":op,"id":REGISTRY[0].id});
    if op == "call" {
        value["tool"] = json!("browser_probe")
    }
    dispatch(&root.0, serde_json::from_value(value)?, false, || Ok(()))
}
#[test]
fn package_policy_is_exact() {
    for (from, to) in [
        ("api_version = 1", "api_version = 2"),
        ("browser.exe", "../browser.exe"),
        ("browser.detect", "browser.debug"),
        ("browser_probe", "device_list"),
        ("windows", "macos"),
        ("on-demand", "always"),
    ] {
        let temp = staged(b"dummy", |s| s.replace(from, to));
        assert!(request(&temp, "install").is_err());
        assert!(!temp.0.join("installed").exists());
    }
}
#[test]
fn untrusted_cancelled_and_tampered_packages_do_not_run() {
    let p = &REGISTRY[0];
    let tmp = staged(b"dummy", |s| s);
    let install = || Request::Install { id: p.id.into() };
    assert!(dispatch(&tmp.0, install(), false, || anyhow::bail!("closed")).is_err());
    assert!(
        dispatch(&tmp.0, Request::Install { id: "..".into() }, false, || Ok(
            ()
        ))
        .is_err()
    );
    fs::write(tmp.0.join("approved").join(p.id), "0".repeat(64)).unwrap();
    assert!(request(&tmp, "install").is_err());
    let tmp = staged(b"dummy", |s| s);
    assert_eq!(request(&tmp, "install").unwrap()["state"], "disabled");
    assert!(request(&tmp, "install").is_err());
    assert!(request(&tmp, "call").is_err());
    assert_eq!(request(&tmp, "enable").unwrap()["state"], "ready");
    let dir = tmp.0.join("installed").join(p.id);
    fs::write(dir.join(p.entry), b"modified").unwrap();
    assert!(request(&tmp, "call").is_err());
    assert_eq!(describe(&tmp.0, p)["state"], "blocked");
    fs::write(dir.join("private.txt"), b"owned").unwrap();
    assert!(request(&tmp, "remove").is_err());
    assert!(dir.join("private.txt").is_file());
}
#[cfg(unix)]
#[test]
fn one_shot_process_and_failure_isolation() {
    for (body, ok) in [
        (r#"echo '{"api":1,"result":{"browsers":[]}}'"#, true),
        ("echo bad", false),
        ("exit 9", false),
        ("exec /bin/sleep 6", false),
    ] {
        let temp = staged(format!("#!/bin/sh\n{body}\n").as_bytes(), |s| s);
        request(&temp, "install").unwrap();
        request(&temp, "enable").unwrap();
        assert_eq!(request(&temp, "call").is_ok(), ok);
        assert_eq!(request(&temp, "disable").unwrap()["state"], "disabled");
        assert!(request(&temp, "call").is_err());
        assert_eq!(request(&temp, "remove").unwrap()["state"], "available");
    }
}
